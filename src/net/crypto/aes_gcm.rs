//! AES-128 (FIPS 197) and AES-128-GCM authenticated encryption (NIST SP 800-38D).
//! Only the forward AES cipher is needed: GCM uses it in counter mode.

use alloc::vec::Vec;

use super::ct_eq;

// Build the AES S-box at compile time from the GF(2^8) inverse + affine map.
const fn gf_xtime(x: u8) -> u8 {
    (x << 1) ^ if x & 0x80 != 0 { 0x1b } else { 0 }
}

const fn gf_mul(mut a: u8, mut b: u8) -> u8 {
    let mut p = 0u8;
    let mut i = 0;
    while i < 8 {
        if b & 1 != 0 {
            p ^= a;
        }
        a = gf_xtime(a);
        b >>= 1;
        i += 1;
    }
    p
}

const fn gf_inv(a: u8) -> u8 {
    // a^254 = a^-1 in GF(2^8); 0 maps to 0 as required by the S-box.
    if a == 0 {
        return 0;
    }
    let mut result = 1u8;
    let mut base = a;
    let mut exp = 254u8;
    while exp > 0 {
        if exp & 1 != 0 {
            result = gf_mul(result, base);
        }
        base = gf_mul(base, base);
        exp >>= 1;
    }
    result
}

const fn build_sbox() -> [u8; 256] {
    let mut table = [0u8; 256];
    let mut i = 0usize;
    while i < 256 {
        let inv = gf_inv(i as u8);
        let s = inv
            ^ inv.rotate_left(1)
            ^ inv.rotate_left(2)
            ^ inv.rotate_left(3)
            ^ inv.rotate_left(4)
            ^ 0x63;
        table[i] = s;
        i += 1;
    }
    table
}

const SBOX: [u8; 256] = build_sbox();

const RCON: [u8; 10] = [0x01, 0x02, 0x04, 0x08, 0x10, 0x20, 0x40, 0x80, 0x1b, 0x36];

#[derive(Clone)]
pub struct Aes128 {
    round_keys: [[u8; 16]; 11],
}

impl Aes128 {
    pub fn new(key: &[u8; 16]) -> Self {
        let mut w = [[0u8; 4]; 44];
        for i in 0..4 {
            w[i].copy_from_slice(&key[i * 4..i * 4 + 4]);
        }
        for i in 4..44 {
            let mut temp = w[i - 1];
            if i % 4 == 0 {
                // RotWord + SubWord + Rcon
                temp = [
                    SBOX[temp[1] as usize] ^ RCON[i / 4 - 1],
                    SBOX[temp[2] as usize],
                    SBOX[temp[3] as usize],
                    SBOX[temp[0] as usize],
                ];
            }
            for j in 0..4 {
                w[i][j] = w[i - 4][j] ^ temp[j];
            }
        }
        let mut round_keys = [[0u8; 16]; 11];
        for round in 0..11 {
            for col in 0..4 {
                round_keys[round][col * 4..col * 4 + 4].copy_from_slice(&w[round * 4 + col]);
            }
        }
        Self { round_keys }
    }

    pub fn encrypt_block(&self, block: &[u8; 16]) -> [u8; 16] {
        let mut s = *block;
        add_round_key(&mut s, &self.round_keys[0]);
        for round in 1..10 {
            sub_bytes(&mut s);
            shift_rows(&mut s);
            mix_columns(&mut s);
            add_round_key(&mut s, &self.round_keys[round]);
        }
        sub_bytes(&mut s);
        shift_rows(&mut s);
        add_round_key(&mut s, &self.round_keys[10]);
        s
    }
}

fn add_round_key(s: &mut [u8; 16], key: &[u8; 16]) {
    for i in 0..16 {
        s[i] ^= key[i];
    }
}

fn sub_bytes(s: &mut [u8; 16]) {
    for b in s.iter_mut() {
        *b = SBOX[*b as usize];
    }
}

fn shift_rows(s: &mut [u8; 16]) {
    let copy = *s;
    for r in 0..4 {
        for c in 0..4 {
            s[r + 4 * c] = copy[r + 4 * ((c + r) % 4)];
        }
    }
}

fn mix_columns(s: &mut [u8; 16]) {
    for c in 0..4 {
        let i = c * 4;
        let a0 = s[i];
        let a1 = s[i + 1];
        let a2 = s[i + 2];
        let a3 = s[i + 3];
        let t = a0 ^ a1 ^ a2 ^ a3;
        s[i] = a0 ^ t ^ gf_xtime(a0 ^ a1);
        s[i + 1] = a1 ^ t ^ gf_xtime(a1 ^ a2);
        s[i + 2] = a2 ^ t ^ gf_xtime(a2 ^ a3);
        s[i + 3] = a3 ^ t ^ gf_xtime(a3 ^ a0);
    }
}

/// AES-128-GCM with a 12-byte nonce and 16-byte tag.
pub struct Aes128Gcm {
    aes: Aes128,
    h: (u64, u64),
}

impl Aes128Gcm {
    pub fn new(key: &[u8; 16]) -> Self {
        let aes = Aes128::new(key);
        let hb = aes.encrypt_block(&[0u8; 16]);
        Self { aes, h: to_u128_pair(&hb) }
    }

    /// Encrypt and authenticate `plaintext`, returning `ciphertext || tag`.
    pub fn encrypt(&self, nonce: &[u8; 12], aad: &[u8], plaintext: &[u8]) -> Vec<u8> {
        let mut out = Vec::with_capacity(plaintext.len() + 16);
        let mut ghash_state = (0u64, 0u64);
        ghash_update(&mut ghash_state, self.h, aad, false);
        let mut counter = u128::from_be_bytes([
            nonce[0], nonce[1], nonce[2], nonce[3], nonce[4], nonce[5], nonce[6], nonce[7],
            nonce[8], nonce[9], nonce[10], nonce[11], 0, 0, 0, 1,
        ]);
        let mut ks_block = [0u8; 16];
        let mut ctr_bytes = [0u8; 16];
        let mut offset = 0usize;
        while offset < plaintext.len() {
            counter = inc32(counter);
            ctr_bytes.copy_from_slice(&counter.to_be_bytes());
            let ks = self.aes.encrypt_block(&ctr_bytes);
            ks_block.copy_from_slice(&ks);
            let take = (plaintext.len() - offset).min(16);
            let mut block = [0u8; 16];
            for i in 0..take {
                let c = plaintext[offset + i] ^ ks_block[i];
                out.push(c);
                block[i] = c;
            }
            ghash_block(&mut ghash_state, self.h, &block);
            offset += take;
        }
        // Length block: 64-bit bit lengths of AAD and ciphertext.
        let mut lens = [0u8; 16];
        lens[0..8].copy_from_slice(&((aad.len() as u64).wrapping_mul(8)).to_be_bytes());
        lens[8..16].copy_from_slice(&((plaintext.len() as u64).wrapping_mul(8)).to_be_bytes());
        ghash_block(&mut ghash_state, self.h, &lens);

        let mut j0 = [0u8; 16];
        j0[0..12].copy_from_slice(nonce);
        j0[15] = 1;
        let mask = self.aes.encrypt_block(&j0);
        let gh = from_u128_pair(ghash_state);
        for i in 0..16 {
            out.push(gh[i] ^ mask[i]);
        }
        out
    }

    /// Verify and decrypt `ciphertext || tag`. Returns `None` on tag mismatch.
    pub fn decrypt(&self, nonce: &[u8; 12], aad: &[u8], ciphertext_and_tag: &[u8]) -> Option<Vec<u8>> {
        if ciphertext_and_tag.len() < 16 {
            return None;
        }
        let ct_len = ciphertext_and_tag.len() - 16;
        let ciphertext = &ciphertext_and_tag[..ct_len];
        let tag = &ciphertext_and_tag[ct_len..];

        let mut ghash_state = (0u64, 0u64);
        ghash_update(&mut ghash_state, self.h, aad, false);
        for chunk in ciphertext.chunks(16) {
            let mut block = [0u8; 16];
            block[..chunk.len()].copy_from_slice(chunk);
            ghash_block(&mut ghash_state, self.h, &block);
        }
        let mut lens = [0u8; 16];
        lens[0..8].copy_from_slice(&((aad.len() as u64).wrapping_mul(8)).to_be_bytes());
        lens[8..16].copy_from_slice(&((ct_len as u64).wrapping_mul(8)).to_be_bytes());
        ghash_block(&mut ghash_state, self.h, &lens);

        let mut j0 = [0u8; 16];
        j0[0..12].copy_from_slice(nonce);
        j0[15] = 1;
        let mask = self.aes.encrypt_block(&j0);
        let gh = from_u128_pair(ghash_state);
        let mut expected = [0u8; 16];
        for i in 0..16 {
            expected[i] = gh[i] ^ mask[i];
        }
        if !ct_eq(&expected, tag) {
            return None;
        }

        let mut plaintext = Vec::with_capacity(ct_len);
        let mut counter = u128::from_be_bytes([
            nonce[0], nonce[1], nonce[2], nonce[3], nonce[4], nonce[5], nonce[6], nonce[7],
            nonce[8], nonce[9], nonce[10], nonce[11], 0, 0, 0, 1,
        ]);
        let mut offset = 0usize;
        while offset < ciphertext.len() {
            counter = inc32(counter);
            let ctr_bytes = counter.to_be_bytes();
            let ks = self.aes.encrypt_block(&ctr_bytes);
            let take = (ciphertext.len() - offset).min(16);
            for i in 0..take {
                plaintext.push(ciphertext[offset + i] ^ ks[i]);
            }
            offset += take;
        }
        Some(plaintext)
    }
}

fn inc32(counter: u128) -> u128 {
    let low = (counter as u32).wrapping_add(1);
    (counter & !0xffff_ffffu128) | low as u128
}

fn to_u128_pair(block: &[u8; 16]) -> (u64, u64) {
    (
        u64::from_be_bytes([block[0], block[1], block[2], block[3], block[4], block[5], block[6], block[7]]),
        u64::from_be_bytes([block[8], block[9], block[10], block[11], block[12], block[13], block[14], block[15]]),
    )
}

fn from_u128_pair(v: (u64, u64)) -> [u8; 16] {
    let mut out = [0u8; 16];
    out[0..8].copy_from_slice(&v.0.to_be_bytes());
    out[8..16].copy_from_slice(&v.1.to_be_bytes());
    out
}

/// GF(2^128) multiplication for GHASH (bit-reflected representation per SP 800-38D).
fn gf128_mul(x: (u64, u64), y: (u64, u64)) -> (u64, u64) {
    let mut z = (0u64, 0u64);
    let mut v = y;
    for i in 0..128 {
        let bit = if i < 64 {
            (x.0 >> (63 - i)) & 1
        } else {
            (x.1 >> (127 - i)) & 1
        };
        if bit != 0 {
            z.0 ^= v.0;
            z.1 ^= v.1;
        }
        let lsb = v.1 & 1;
        v.1 = (v.1 >> 1) | (v.0 << 63);
        v.0 >>= 1;
        if lsb != 0 {
            v.0 ^= 0xe100_0000_0000_0000;
        }
    }
    z
}

fn ghash_block(state: &mut (u64, u64), h: (u64, u64), block: &[u8; 16]) {
    let b = to_u128_pair(block);
    state.0 ^= b.0;
    state.1 ^= b.1;
    *state = gf128_mul(*state, h);
}

fn ghash_update(state: &mut (u64, u64), h: (u64, u64), data: &[u8], _pad: bool) {
    for chunk in data.chunks(16) {
        let mut block = [0u8; 16];
        block[..chunk.len()].copy_from_slice(chunk);
        ghash_block(state, h, &block);
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use alloc::vec;

    fn hex(bytes: &[u8]) -> alloc::string::String {
        use core::fmt::Write;
        let mut s = alloc::string::String::new();
        for b in bytes {
            let _ = write!(s, "{:02x}", b);
        }
        s
    }

    fn unhex(s: &str) -> Vec<u8> {
        let b = s.as_bytes();
        let mut out = Vec::new();
        let mut i = 0;
        while i + 1 < b.len() {
            let hi = (b[i] as char).to_digit(16).unwrap() as u8;
            let lo = (b[i + 1] as char).to_digit(16).unwrap() as u8;
            out.push((hi << 4) | lo);
            i += 2;
        }
        out
    }

    #[test]
    fn aes128_fips197_vector() {
        let key: [u8; 16] = unhex("000102030405060708090a0b0c0d0e0f").try_into().unwrap();
        let pt: [u8; 16] = unhex("00112233445566778899aabbccddeeff").try_into().unwrap();
        let ct = Aes128::new(&key).encrypt_block(&pt);
        assert_eq!(hex(&ct), "69c4e0d86a7b0430d8cdb78070b4c55a");
    }

    #[test]
    fn gcm_nist_vectors() {
        let key = [0u8; 16];
        let nonce = [0u8; 12];
        let gcm = Aes128Gcm::new(&key);
        let sealed = gcm.encrypt(&nonce, &[], &[]);
        assert_eq!(hex(&sealed), "58e2fccefa7e3061367f1d57a4e7455a");

        let sealed = gcm.encrypt(&nonce, &[], &[0u8; 16]);
        assert_eq!(hex(&sealed), "0388dace60b6a392f328c2b971b2fe78ab6e47d42cec13bdf53a67b21257bddf");
        let opened = gcm.decrypt(&nonce, &[], &sealed).unwrap();
        assert_eq!(opened, vec![0u8; 16]);

        let key: [u8; 16] = unhex("feffe9928665731c6d6a8f9467308308").try_into().unwrap();
        let nonce: [u8; 12] = unhex("cafebabefacedbaddecaf888").try_into().unwrap();
        let pt = unhex("d9313225f88406e5a55909c5aff5269a86a7a9531534f7da2e4c303d8a318a721c3c0c95956809532fcf0e2449a6b525b16aedf5aa0de657ba637b39");
        let aad = unhex("feedfacedeadbeeffeedfacedeadbeefabaddad2");
        let gcm = Aes128Gcm::new(&key);
        let sealed = gcm.encrypt(&nonce, &aad, &pt);
        assert_eq!(
            hex(&sealed),
            "42831ec2217774244b7221b784d0d49ce3aa212f2c02a4e035c17e2329aca12e21d514b25466931c7d8f6a5aac84aa051ba30b396a0aac973d58e0915bc94fbc3221a5db94fae95ae7121a47"
        );
        assert_eq!(gcm.decrypt(&nonce, &aad, &sealed).unwrap(), pt);
        // Flipping a tag bit must fail authentication.
        let mut tampered = sealed.clone();
        let last = tampered.len() - 1;
        tampered[last] ^= 0x01;
        assert!(gcm.decrypt(&nonce, &aad, &tampered).is_none());
        // Flipping AAD must fail too.
        let mut bad_aad = aad.clone();
        bad_aad[0] ^= 0x01;
        assert!(gcm.decrypt(&nonce, &bad_aad, &sealed).is_none());
    }
}
