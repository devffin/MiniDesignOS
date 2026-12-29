//! RSA signature verification (PKCS#1 v1.5 and PSS) for X.509 certificates and
//! TLS 1.2 ServerKeyExchange signatures.

use alloc::vec;
use alloc::vec::Vec;

use super::bigint::BigUint;
use super::sha2::{Sha256, Sha384, Sha512};

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum HashAlg {
    Sha256,
    Sha384,
    Sha512,
}

impl HashAlg {
    /// DigestInfo prefix (DER-encoded AlgorithmIdentifier) for PKCS#1 v1.5.
    pub fn digest_info_prefix(self) -> &'static [u8] {
        match self {
            Self::Sha256 => &[
                0x30, 0x31, 0x30, 0x0d, 0x06, 0x09, 0x60, 0x86, 0x48, 0x01, 0x65, 0x03, 0x04, 0x02,
                0x01, 0x05, 0x00, 0x04, 0x20,
            ],
            Self::Sha384 => &[
                0x30, 0x41, 0x30, 0x0d, 0x06, 0x09, 0x60, 0x86, 0x48, 0x01, 0x65, 0x03, 0x04, 0x02,
                0x02, 0x05, 0x00, 0x04, 0x30,
            ],
            Self::Sha512 => &[
                0x30, 0x51, 0x30, 0x0d, 0x06, 0x09, 0x60, 0x86, 0x48, 0x01, 0x65, 0x03, 0x04, 0x02,
                0x03, 0x05, 0x00, 0x04, 0x40,
            ],
        }
    }

    pub fn digest(self, data: &[u8]) -> Vec<u8> {
        match self {
            Self::Sha256 => Sha256::digest(data).to_vec(),
            Self::Sha384 => Sha384::digest(data).to_vec(),
            Self::Sha512 => Sha512::digest(data).to_vec(),
        }
    }
}

/// Verify an RSASSA-PKCS1-v1_5 signature over `message` with the given
/// big-endian modulus and public exponent.
pub fn verify_pkcs1v15(
    n: &[u8],
    e: &[u8],
    hash: HashAlg,
    message: &[u8],
    signature: &[u8],
) -> bool {
    // Strip leading zeros from the modulus to get its byte length.
    let mut n_start = 0;
    while n_start < n.len() && n[n_start] == 0 {
        n_start += 1;
    }
    let n = &n[n_start..];
    if n.len() < 64 || n.len() > 512 {
        return false;
    }
    let k = n.len();
    if signature.len() != k {
        return false;
    }
    let modulus = BigUint::from_be_bytes(n);
    let sig = BigUint::from_be_bytes(signature);
    if sig.cmp_val(&modulus) != core::cmp::Ordering::Less {
        return false;
    }
    let exp = BigUint::from_be_bytes(e);
    let m = sig.modpow(&exp, &modulus);
    let em = m.to_be_bytes_fixed(k);

    let digest = hash.digest(message);
    let prefix = hash.digest_info_prefix();
    let t_len = prefix.len() + digest.len();
    // EM = 0x00 || 0x01 || PS (0xFF...) || 0x00 || T, with len >= 11.
    if k < t_len + 11 {
        return false;
    }
    let ps_len = k - t_len - 3;
    let mut expected = Vec::with_capacity(k);
    expected.push(0x00);
    expected.push(0x01);
    expected.extend(core::iter::repeat(0xffu8).take(ps_len));
    expected.push(0x00);
    expected.extend_from_slice(prefix);
    expected.extend_from_slice(&digest);
    super::ct_eq(&em, &expected)
}

/// MGF1 with the given hash.
fn mgf1(hash: HashAlg, seed: &[u8], out_len: usize) -> Vec<u8> {
    let mut out = Vec::with_capacity(out_len + 32);
    let mut counter: u32 = 0;
    while out.len() < out_len {
        let mut input = Vec::with_capacity(seed.len() + 4);
        input.extend_from_slice(seed);
        input.extend_from_slice(&counter.to_be_bytes());
        out.extend_from_slice(&hash.digest(&input));
        counter += 1;
    }
    out.truncate(out_len);
    out
}

/// Verify an RSASSA-PSS signature (RFC 8017 section 8.1.2) with SHA-256/384/512
/// as both message hash and MGF1 hash, salt length 32/48/64.
pub fn verify_pss(
    n: &[u8],
    e: &[u8],
    hash: HashAlg,
    message: &[u8],
    signature: &[u8],
) -> bool {
    let mut n_start = 0;
    while n_start < n.len() && n[n_start] == 0 {
        n_start += 1;
    }
    let n = &n[n_start..];
    if n.len() < 64 || n.len() > 512 || signature.len() != n.len() {
        return false;
    }
    let modulus = BigUint::from_be_bytes(n);
    let sig = BigUint::from_be_bytes(signature);
    if sig.cmp_val(&modulus) != core::cmp::Ordering::Less {
        return false;
    }
    let m = sig.modpow(&BigUint::from_be_bytes(e), &modulus);
    let em_bits = modulus.bit_len() - 1;
    let em_len = (em_bits + 7) / 8;
    let em_full = m.to_be_bytes_fixed(n.len());
    // Leftmost bits of the encoded message must be zero: use last em_len bytes.
    let em = &em_full[n.len() - em_len..];
    let h_len = hash.digest(&[]).len();
    let s_len = h_len;
    if em_len < h_len + s_len + 2 || em[em_len - 1] != 0xbc {
        return false;
    }
    let db_len = em_len - h_len - 1;
    let masked_db = &em[..db_len];
    let h = &em[db_len..db_len + h_len];
    // Check top bits of maskedDB are zero.
    let top_bits = 8 * em_len - em_bits;
    if top_bits > 0 {
        let mask = 0xffu8 << (8 - top_bits);
        if masked_db[0] & mask != 0 {
            return false;
        }
    }
    let db_mask = mgf1(hash, h, db_len);
    let mut db = vec![0u8; db_len];
    for i in 0..db_len {
        db[i] = masked_db[i] ^ db_mask[i];
    }
    if top_bits > 0 {
        db[0] &= 0xffu8 >> top_bits;
    }
    let ps_len = db_len - s_len - 1;
    if db[..ps_len].iter().any(|&b| b != 0) || db[ps_len] != 0x01 {
        return false;
    }
    let salt = &db[db_len - s_len..];
    // mHash = H(message); M' = 0x00*8 || mHash || salt
    let m_hash = hash.digest(message);
    let mut m_prime = Vec::with_capacity(8 + h_len + s_len);
    m_prime.extend_from_slice(&[0u8; 8]);
    m_prime.extend_from_slice(&m_hash);
    m_prime.extend_from_slice(salt);
    let h_prime = hash.digest(&m_prime);
    super::ct_eq(h_prime.as_slice(), h)
}

#[cfg(test)]
mod tests {
    use super::*;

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

    const N: &str = "93b6041cbbf2315c830c9327b977da9edc85a514c58d1ca3d8be58424c071d204b2ac66bdacecc7f0e67aa1ffe84db0b81ebdb827039380ebcab1f4740c43fffad4ae15f5f2ffaedf60e66a383fb105046749cc032379f6ee4577e668388aa402f2e45b11e033903ba4b221e5d0aaea585ae415df3bfd29f3db8aa8c3373c925ca39a073d59914433d1f9b6f36c78ad9162be8e0855eb20c9ae675b1a3a5691fa211a479eef6b095ae04f6ca74c45813e53185ab0aa5147eb038da56bb9ee383008d8c1bf38c44a101804ee4499c527018e4c3125d365f9670ebdc0b8f33bc51446be3e5974e0165e8c3aede060b4474daf0c3ffc0288e76fa667da08feec07f";
    const SIG_PKCS1_SHA256: &str = "6aff793a8bc4495f9900fc58f5e1efb180c4ff88b93b5308c0ec0462815ae52624107e55e1628bca72054f0c18b162e63f7593b9b4245fa1a3415dad48a460c195e552e888a8f3831977c67c355477bd1ed89cc0c7dcef499c70da43f5d822c7351928af9623304b71fb8ee354d2c85645d8bedf68f5c555edb86be6ee36439bd24ed2fa0bf8fc57ea162c2d9e88109aa2563531f35f96dc0f11576f827b68e82acb708d452af0150e679fe317623405daf00734b82e3cd902a6628e85003620c8637907842f2e2205fbb12f44b6bbad51697bc304ba0e533ab07e448a04018fc74b8080bdeadd7d04788e6207b45ad4fa9fc7328150d5e6f8da7a17739c6aac";
    const SIG_PSS_SHA256: &str = "1abdf56c9e61fcac9ff114a25940fc170a2b850a6be1d9a38e347f304f56c0da3412c5cdbc2c60bbefb5bf4fbeb29399c8ee978354bc34449449e07b48691341a25f270448e46768796bdec6404b7f2aa30e47fc933ca823dac9fd9199050ad85341567ded1bdf9a2f8a546e6e008932cdc6da68e0b7538d78cbb2a15a30c0a48a2e688d299909406bb455d7c558d6ec26094db9804cb1bc661c60ecdebe7d8f991f2a500f1fc313bf20c3d640fe9ea3c5942dcb66b8bc05b5901023a15a9d90f2064d363b1084b369065c54143c5d6ea347c2df373a00176641b052daed6e545ebf955f5d354671e6189d28952b78fe39188f675c29a8599a4eefb6cb6f243f";
    const SIG_PKCS1_SHA384: &str = "13a92ee5d5bec6ad9c7b66a2cac03f74e344913c1ee0e17cd5789319f734190b94db4549c445bcbe680e15baca51372635869da8b145330c429a57e807100f67b3a4e9f03984db3d61c05cb020f386b87e132c27e15cf5f9e4f9caf45476381cd829e114aea5ee84630a5c2ee5c18d8086bf097af36f84b044976d29bba1447e090faf94144831630a79d4e94602f6b8af31c16540570f809372a7c983999ad33e9f33f864fe0cad3ff7d8060b288c9dad0f7ba7c45c08fbb0e64c3e7c53e7a12b7e407f6fa57d0b5e1adb780014f084277d5c83d4785c0fb69e112d420544767186a6def335b0309872046ef29ee16e31956e8307d7d09a15d3c1e06b1652f8";

    #[test]
    fn rsa_pkcs1_vectors() {
        let n = unhex(N);
        let e = unhex("010001");
        let msg = b"mini-design-os tls";
        assert!(verify_pkcs1v15(&n, &e, HashAlg::Sha256, msg, &unhex(SIG_PKCS1_SHA256)));
        assert!(verify_pkcs1v15(&n, &e, HashAlg::Sha384, msg, &unhex(SIG_PKCS1_SHA384)));
        assert!(!verify_pkcs1v15(&n, &e, HashAlg::Sha256, b"other message", &unhex(SIG_PKCS1_SHA256)));
        let mut bad = unhex(SIG_PKCS1_SHA256);
        bad[0] ^= 1;
        assert!(!verify_pkcs1v15(&n, &e, HashAlg::Sha256, msg, &bad));
        // SHA-384 signature must not verify under SHA-256 parameters.
        assert!(!verify_pkcs1v15(&n, &e, HashAlg::Sha256, msg, &unhex(SIG_PKCS1_SHA384)));
    }

    #[test]
    fn rsa_pss_sha256_vector() {
        let n = unhex(N);
        let e = unhex("010001");
        let msg = b"mini-design-os tls";
        assert!(verify_pss(&n, &e, HashAlg::Sha256, msg, &unhex(SIG_PSS_SHA256)));
        assert!(!verify_pss(&n, &e, HashAlg::Sha256, b"other message", &unhex(SIG_PSS_SHA256)));
        let mut bad = unhex(SIG_PSS_SHA256);
        bad[10] ^= 0x80;
        assert!(!verify_pss(&n, &e, HashAlg::Sha256, msg, &bad));
    }
}
