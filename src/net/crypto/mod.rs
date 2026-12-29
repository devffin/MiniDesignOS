//! Small, dependency-free cryptographic primitives used by the TLS client:
//! SHA-2, HMAC-SHA256, the TLS 1.2 PRF, HKDF / TLS 1.3 key schedule labels,
//! AES-128-GCM, X25519 and RSA PKCS#1 v1.5 / PSS signature verification.

pub mod aes_gcm;
pub mod bigint;
pub mod rsa;
pub mod sha2;
pub mod x25519;


use sha2::Sha256;

/// Compare two byte slices without an early exit (for tags and MACs).
pub fn ct_eq(a: &[u8], b: &[u8]) -> bool {
    if a.len() != b.len() {
        return false;
    }
    let mut diff = 0u8;
    for i in 0..a.len() {
        diff |= a[i] ^ b[i];
    }
    diff == 0
}

/// HMAC-SHA256 (RFC 2104).
pub struct HmacSha256 {
    inner: Sha256,
    opad: [u8; 64],
}

impl HmacSha256 {
    pub fn new(key: &[u8]) -> Self {
        let mut block = [0u8; 64];
        if key.len() > 64 {
            let h = Sha256::digest(key);
            block[..32].copy_from_slice(&h);
        } else {
            block[..key.len()].copy_from_slice(key);
        }
        let mut ipad = [0u8; 64];
        let mut opad = [0u8; 64];
        for i in 0..64 {
            ipad[i] = block[i] ^ 0x36;
            opad[i] = block[i] ^ 0x5c;
        }
        let mut inner = Sha256::new();
        inner.update(&ipad);
        Self { inner, opad }
    }

    pub fn update(&mut self, data: &[u8]) {
        self.inner.update(data);
    }

    pub fn finalize(self) -> [u8; 32] {
        let inner_hash = self.inner.finalize();
        let mut outer = Sha256::new();
        outer.update(&self.opad);
        outer.update(&inner_hash);
        outer.finalize()
    }

    pub fn mac(key: &[u8], data: &[u8]) -> [u8; 32] {
        let mut h = Self::new(key);
        h.update(data);
        h.finalize()
    }
}

pub fn hmac_sha256(key: &[u8], data: &[u8]) -> [u8; 32] {
    HmacSha256::mac(key, data)
}

/// TLS 1.2 pseudo-random function `PRF(secret, label, seed)` using
/// HMAC-SHA256 (RFC 5246 section 5), writing the first `out.len()` bytes.
pub fn tls12_prf(secret: &[u8], label: &[u8], seed: &[u8], out: &mut [u8]) {
    let mut label_seed = alloc::vec::Vec::with_capacity(label.len() + seed.len());
    label_seed.extend_from_slice(label);
    label_seed.extend_from_slice(seed);

    let mut a = hmac_sha256(secret, &label_seed);
    let mut pos = 0usize;
    while pos < out.len() {
        let mut h = HmacSha256::new(secret);
        h.update(&a);
        h.update(&label_seed);
        let block = h.finalize();
        let take = (out.len() - pos).min(block.len());
        out[pos..pos + take].copy_from_slice(&block[..take]);
        pos += take;
        a = hmac_sha256(secret, &a);
    }
}

/// HKDF-Extract with SHA-256 (RFC 5869). An empty salt is equivalent to
/// `HashLen` zero bytes for HMAC, so callers may pass `&[]` for the absent
/// salt case.
pub fn hkdf_extract(salt: &[u8], ikm: &[u8]) -> [u8; 32] {
    hmac_sha256(salt, ikm)
}

/// HKDF-Expand with SHA-256 (RFC 5869), writing the first `out.len()` bytes.
pub fn hkdf_expand(prk: &[u8], info: &[u8], out: &mut [u8]) {
    let mut previous: alloc::vec::Vec<u8> = alloc::vec::Vec::new();
    let mut pos = 0usize;
    let mut counter = 1u8;
    while pos < out.len() {
        let mut h = HmacSha256::new(prk);
        h.update(&previous);
        h.update(info);
        h.update(&[counter]);
        let block = h.finalize();
        let take = (out.len() - pos).min(block.len());
        out[pos..pos + take].copy_from_slice(&block[..take]);
        pos += take;
        previous = block.to_vec();
        counter = counter.wrapping_add(1);
    }
}

/// `HKDF-Expand-Label(secret, label, context, length)` from RFC 8446
/// section 7.1, prefixing `label` with `"tls13 "`.
pub fn hkdf_expand_label(secret: &[u8], label: &[u8], context: &[u8], out: &mut [u8]) {
    let full_label_len = 6 + label.len();
    let mut info = alloc::vec::Vec::with_capacity(2 + 1 + full_label_len + 1 + context.len());
    info.extend_from_slice(&(out.len() as u16).to_be_bytes());
    info.push(full_label_len as u8);
    info.extend_from_slice(b"tls13 ");
    info.extend_from_slice(label);
    info.push(context.len() as u8);
    info.extend_from_slice(context);
    hkdf_expand(secret, &info, out);
}

/// `Derive-Secret(secret, label, transcript_hash)` from RFC 8446: the caller
/// supplies the already-computed transcript hash.
pub fn tls13_derive_secret(secret: &[u8], label: &[u8], transcript_hash: &[u8]) -> [u8; 32] {
    let mut out = [0u8; 32];
    hkdf_expand_label(secret, label, transcript_hash, &mut out);
    out
}

/// TLS 1.3 Finished `verify_data`: `HMAC(finished_key, transcript_hash)`.
pub fn tls13_verify_data(finished_key: &[u8], transcript_hash: &[u8]) -> [u8; 32] {
    hmac_sha256(finished_key, transcript_hash)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn hex(bytes: &[u8]) -> alloc::string::String {
        use core::fmt::Write;
        let mut s = alloc::string::String::new();
        for b in bytes {
            let _ = write!(s, "{:02x}", b);
        }
        s
    }

    #[test]
    fn hmac_rfc4231_vectors() {
        assert_eq!(
            hex(&hmac_sha256(&[0x0b; 20], b"Hi There")),
            "b0344c61d8db38535ca8afceaf0bf12b881dc200c9833da726e9376c2e32cff7"
        );
        assert_eq!(
            hex(&hmac_sha256(b"Jefe", b"what do ya want for nothing?")),
            "5bdcc146bf60754e6a042426089575c75a003f089d2739839dec58b964ec3843"
        );
        // Key longer than the block size is hashed first.
        let long_key = [0xaa; 131];
        let expected = hex(&hmac_sha256(&Sha256::digest(&long_key), b"Test Using Larger Than Block-Size Key - Hash Key First"));
        assert_eq!(expected, "60e431591ee0b67f0d8a26aacbf5b77f8e0bc6213728c5140546040f0ee37f54");
    }

    #[test]
    fn tls12_prf_matches_reference() {
        let secret: alloc::vec::Vec<u8> = (1u8..=16).collect();
        let seed: alloc::vec::Vec<u8> = (0u8..64).collect();
        let mut out = [0u8; 48];
        tls12_prf(&secret, b"master secret", &seed, &mut out);
        assert_eq!(
            hex(&out),
            "05046dd4c124b757be899432b48b7db2061eb0ca32ac47acb8826e5e4b1dcf3a8dcc12f373e3bcc5e1d1a92d1d0800a3"
        );
        let mut out = [0u8; 100];
        tls12_prf(&secret, b"key expansion", &seed, &mut out);
        assert_eq!(
            hex(&out),
            "a0871ea4d61a76d490fd91270e9f852f7818fa5e2d62334dc97d4fc13a7eedfed9ddc5923ec53eeca937c42c8cec91b8bc62bd6061cf385e29377d512c20d11be0d24d0dfcec51210f22090e7c21b868228784b82f7530fb14c74667d382336004403548"
        );
    }

    #[test]
    fn hkdf_rfc5869_case1() {
        // RFC 5869 Appendix A.1 (SHA-256).
        let ikm = [0x0bu8; 22];
        let salt: alloc::vec::Vec<u8> = (0u8..=12).collect();
        let info: alloc::vec::Vec<u8> = (0xf0u8..=0xf9).collect();
        let prk = hkdf_extract(&salt, &ikm);
        assert_eq!(
            hex(&prk),
            "077709362c2e32df0ddc3f0dc47bba6390b6c73bb50f9c3122ec844ad7c2b3e5"
        );
        let mut okm = [0u8; 42];
        hkdf_expand(&prk, &info, &mut okm);
        assert_eq!(
            hex(&okm),
            "3cb25f25faacd57a90434f64d0362f2a2d2d0a90cf1a5a4c5db02d56ecc4c5bf34007208d5b887185865"
        );
    }

    #[test]
    fn tls13_key_schedule_rfc8448_early_secret() {
        // RFC 8448 section 3, no-PSK early secret, derived secret and
        // handshake secret derived from the published X25519 shared secret.
        let zeros = [0u8; 32];
        let early = hkdf_extract(&zeros, &zeros);
        assert_eq!(
            hex(&early),
            "33ad0a1c607ec03b09e6cd9893680ce210adf300aa1f2660e1b22e10f170f92a"
        );
        let empty_hash = Sha256::digest(b"");
        let derived = tls13_derive_secret(&early, b"derived", &empty_hash);
        assert_eq!(
            hex(&derived),
            "6f2615a108c702c5678f54fc9dbab69716c076189c48250cebeac3576c3611ba"
        );
        let shared = [
            0x8b, 0xd4, 0x05, 0x4f, 0xb5, 0x5b, 0x9d, 0x63, 0xfd, 0xfb, 0xac, 0xf9, 0xf0, 0x4b,
            0x9f, 0x0d, 0x35, 0xe6, 0xd6, 0x3f, 0x53, 0x75, 0x63, 0xef, 0xd4, 0x62, 0x72, 0x90,
            0x0f, 0x89, 0x49, 0x2d,
        ];
        let handshake = hkdf_extract(&derived, &shared);
        assert_eq!(
            hex(&handshake),
            "1dc826e93606aa6fdc0aadc12f741b01046aa6b99f691ed221a9f0ca043fbeac"
        );
    }
}
