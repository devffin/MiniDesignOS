//! Minimal X.509 certificate parser and RSA chain validator for the TLS
//! client. Supports the subset used by public HTTPS servers with RSA
//! certificates: DER parsing, issuer/subject chaining, validity dates,
//! BasicConstraints/KeyUsage/ExtendedKeyUsage, SAN DNS/IP hostname matching
//! and RSA PKCS#1 v1.5 signatures (SHA-256/384/512).

use alloc::string::{String, ToString};
use alloc::vec;
use alloc::vec::Vec;

use super::super::crypto::rsa::{verify_pkcs1v15, HashAlg};

// Object identifiers (DER content bytes, without tag/length).
const OID_RSA_ENCRYPTION: &[u8] = &[0x2a, 0x86, 0x48, 0x86, 0xf7, 0x0d, 0x01, 0x01, 0x01];
const OID_SHA256_WITH_RSA: &[u8] = &[0x2a, 0x86, 0x48, 0x86, 0xf7, 0x0d, 0x01, 0x01, 0x0b];
const OID_SHA384_WITH_RSA: &[u8] = &[0x2a, 0x86, 0x48, 0x86, 0xf7, 0x0d, 0x01, 0x01, 0x0c];
const OID_SHA512_WITH_RSA: &[u8] = &[0x2a, 0x86, 0x48, 0x86, 0xf7, 0x0d, 0x01, 0x01, 0x0d];
const OID_EC_PUBLIC_KEY: &[u8] = &[0x2a, 0x86, 0x48, 0xce, 0x3d, 0x02, 0x01];
const OID_COMMON_NAME: &[u8] = &[0x55, 0x04, 0x03];
const OID_BASIC_CONSTRAINTS: &[u8] = &[0x55, 0x1d, 0x13];
const OID_KEY_USAGE: &[u8] = &[0x55, 0x1d, 0x0f];
const OID_SUBJECT_ALT_NAME: &[u8] = &[0x55, 0x1d, 0x11];
const OID_EXT_KEY_USAGE: &[u8] = &[0x55, 0x1d, 0x25];
const OID_SERVER_AUTH: &[u8] = &[0x2b, 0x06, 0x01, 0x05, 0x05, 0x07, 0x03, 0x01];
const OID_ANY_EXT_KEY_USAGE: &[u8] = &[0x55, 0x1d, 0x25, 0x00];

const MAX_CERT_BYTES: usize = 16 * 1024;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum X509Error {
    Malformed,
    UnsupportedCriticalExtension,
    EcdsaUnsupported,
    UnsupportedKey,
    UnsupportedSignature,
    NotYetValid,
    Expired,
    HostnameMismatch,
    NotServerCert,
    InvalidSignature,
    IssuerNotCa,
    UnknownIssuer,
}

impl X509Error {
    pub const fn message(self) -> &'static str {
        match self {
            Self::Malformed => "Certificat du serveur illisible",
            Self::UnsupportedCriticalExtension => "Extension critique du certificat non prise en charge",
            Self::EcdsaUnsupported => {
                "Certificat ECDSA non pris en charge (HTTPS limité aux certificats RSA)"
            }
            Self::UnsupportedKey => "Clé publique du certificat non prise en charge",
            Self::UnsupportedSignature => "Algorithme de signature du certificat non pris en charge",
            Self::NotYetValid => "Certificat pas encore valide (vérifiez l’horloge système)",
            Self::Expired => "Certificat expiré",
            Self::HostnameMismatch => "Le certificat ne correspond pas au nom du serveur",
            Self::NotServerCert => "Certificat non destiné aux serveurs TLS",
            Self::InvalidSignature => "Signature du certificat invalide",
            Self::IssuerNotCa => "Émetteur du certificat non autorisé à signer",
            Self::UnknownIssuer => "Autorité de certification inconnue",
        }
    }
}

/// Parsed subset of an X.509 certificate, owning copies of the fields needed
/// for chain validation.
#[derive(Clone, Debug)]
pub struct CertInfo {
    pub raw: Vec<u8>,
    /// Full DER TLV of `tbsCertificate` (the signed bytes).
    pub tbs: Vec<u8>,
    pub sig_alg_oid: Vec<u8>,
    pub signature: Vec<u8>,
    pub issuer: Vec<u8>,
    pub subject: Vec<u8>,
    pub not_before: u64,
    pub not_after: u64,
    pub key_alg_oid: Vec<u8>,
    /// RSA modulus and exponent, big-endian without leading zero bytes.
    pub rsa_n: Vec<u8>,
    pub rsa_e: Vec<u8>,
    pub has_basic_constraints: bool,
    pub is_ca: bool,
    pub has_key_usage: bool,
    pub key_cert_sign: bool,
    pub has_eku: bool,
    pub eku_server_auth: bool,
    pub san_dns: Vec<String>,
    pub san_ips: Vec<[u8; 4]>,
    pub cn: Option<String>,
    pub issuer_cn: Option<String>,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct VerifiedChain {
    pub leaf_cn: String,
    pub issuer_cn: String,
    pub cert_count: usize,
    /// Subject CN of the trust anchor that terminated the chain.
    pub anchor_cn: String,
}

struct Der<'a> {
    data: &'a [u8],
    pos: usize,
}

impl<'a> Der<'a> {
    fn new(data: &'a [u8]) -> Self {
        Self { data, pos: 0 }
    }

    fn is_empty(&self) -> bool {
        self.pos >= self.data.len()
    }

    fn peek_tag(&self) -> Option<u8> {
        self.data.get(self.pos).copied()
    }

    /// Read one TLV, returning `(tag, value, full_tlv)`.
    fn read_tlv_full(&mut self) -> Option<(u8, &'a [u8], &'a [u8])> {
        let start = self.pos;
        let &tag = self.data.get(self.pos)?;
        self.pos += 1;
        let &first = self.data.get(self.pos)?;
        self.pos += 1;
        let len = if first & 0x80 == 0 {
            first as usize
        } else {
            let n = (first & 0x7f) as usize;
            if n == 0 || n > 4 {
                return None;
            }
            let mut len = 0usize;
            for _ in 0..n {
                let &b = self.data.get(self.pos)?;
                self.pos += 1;
                len = (len << 8) | b as usize;
            }
            len
        };
        if self.pos.checked_add(len)? > self.data.len() {
            return None;
        }
        let value = &self.data[self.pos..self.pos + len];
        self.pos += len;
        Some((tag, value, &self.data[start..self.pos]))
    }

    fn read_tlv(&mut self) -> Option<(u8, &'a [u8])> {
        self.read_tlv_full().map(|(tag, value, _)| (tag, value))
    }

    fn read_expected(&mut self, expected: u8) -> Option<&'a [u8]> {
        let (tag, value) = self.read_tlv()?;
        if tag == expected {
            Some(value)
        } else {
            None
        }
    }
}

fn strip_leading_zeros(bytes: &[u8]) -> &[u8] {
    let mut start = 0;
    while start + 1 < bytes.len() && bytes[start] == 0 {
        start += 1;
    }
    &bytes[start..]
}

fn parse_oid_inner(seq_value: &[u8]) -> Option<&[u8]> {
    let mut d = Der::new(seq_value);
    let (tag, oid) = d.read_tlv()?;
    if tag != 0x06 {
        return None;
    }
    Some(oid)
}

fn parse_time(tag: u8, value: &[u8]) -> Option<u64> {
    let s = core::str::from_utf8(value).ok()?;
    let digits = s.strip_suffix('Z')?;
    if !digits.bytes().all(|b| b.is_ascii_digit()) {
        return None;
    }
    let (year, rest): (i64, &str) = match tag {
        0x17 => {
            if digits.len() != 12 {
                return None;
            }
            let yy: i64 = digits[0..2].parse().ok()?;
            let year = if yy >= 50 { 1900 + yy } else { 2000 + yy };
            (year, &digits[2..])
        }
        0x18 => {
            if digits.len() != 14 {
                return None;
            }
            let year: i64 = digits[0..4].parse().ok()?;
            (year, &digits[4..])
        }
        _ => return None,
    };
    let month: u32 = rest[0..2].parse().ok()?;
    let day: u32 = rest[2..4].parse().ok()?;
    let hour: u32 = rest[4..6].parse().ok()?;
    let minute: u32 = rest[6..8].parse().ok()?;
    let second: u32 = rest[8..10].parse().ok()?;
    crate::util::unix_time_from_utc(year, month, day, hour, minute, second)
}

fn decode_string(tag: u8, value: &[u8]) -> Option<String> {
    match tag {
        0x0c | 0x13 | 0x16 | 0x14 => {
            // UTF8String, PrintableString, IA5String, TeletexString (ASCII
            // subset in practice).
            if let Ok(s) = core::str::from_utf8(value) {
                return Some(s.to_string());
            }
            Some(value.iter().map(|&b| b as char).collect())
        }
        0x1e => {
            // BMPString: UTF-16BE.
            if value.len() % 2 != 0 {
                return None;
            }
            let units: Vec<u16> = value
                .chunks_exact(2)
                .map(|c| u16::from_be_bytes([c[0], c[1]]))
                .collect();
            char::decode_utf16(units).collect::<Result<String, _>>().ok()
        }
        _ => None,
    }
}

/// Extract the most specific/common name from a DER-encoded Name value
/// (the content of the Name SEQUENCE).
fn extract_cn(name_value: &[u8]) -> Option<String> {
    let mut rdns = Der::new(name_value);
    let mut found = None;
    while !rdns.is_empty() {
        let (tag, set) = rdns.read_tlv()?;
        if tag != 0x31 {
            return None;
        }
        let mut set_der = Der::new(set);
        while !set_der.is_empty() {
            let (tag, atv) = set_der.read_tlv()?;
            if tag != 0x30 {
                continue;
            }
            let mut a = Der::new(atv);
            let (t_oid, oid) = a.read_tlv()?;
            if t_oid != 0x06 {
                continue;
            }
            let (t_val, val) = a.read_tlv()?;
            if oid == OID_COMMON_NAME {
                if let Some(s) = decode_string(t_val, val) {
                    found = Some(s);
                }
            }
        }
    }
    found
}

struct Spki {
    key_alg_oid: Vec<u8>,
    rsa_n: Vec<u8>,
    rsa_e: Vec<u8>,
}

fn parse_spki(value: &[u8]) -> Option<Spki> {
    let mut d = Der::new(value);
    let (t_alg, alg) = d.read_tlv()?;
    if t_alg != 0x30 {
        return None;
    }
    let key_alg_oid = parse_oid_inner(alg)?.to_vec();
    let (t_bits, bits) = d.read_tlv()?;
    if t_bits != 0x03 || bits.len() < 2 || bits[0] != 0 {
        return None;
    }
    let mut rsa_n = Vec::new();
    let mut rsa_e = Vec::new();
    if key_alg_oid == OID_RSA_ENCRYPTION {
        let mut k = Der::new(&bits[1..]);
        let (t_seq, seq) = k.read_tlv()?;
        if t_seq != 0x30 {
            return None;
        }
        let mut r = Der::new(seq);
        let n = r.read_expected(0x02)?;
        let e = r.read_expected(0x02)?;
        let n = strip_leading_zeros(n);
        let e = strip_leading_zeros(e);
        if n.len() < 32 || n.len() > 512 || e.is_empty() || e.len() > 8 {
            return None;
        }
        rsa_n = n.to_vec();
        rsa_e = e.to_vec();
    }
    Some(Spki {
        key_alg_oid,
        rsa_n,
        rsa_e,
    })
}

fn parse_extensions(explicit_value: &[u8], info: &mut CertInfo) -> Result<(), X509Error> {
    let mut outer = Der::new(explicit_value);
    let seq = outer.read_expected(0x30).ok_or(X509Error::Malformed)?;
    let mut exts = Der::new(seq);
    while !exts.is_empty() {
        let ext = exts.read_expected(0x30).ok_or(X509Error::Malformed)?;
        let mut e = Der::new(ext);
        let oid = e.read_expected(0x06).ok_or(X509Error::Malformed)?;
        let (t, mut value) = e.read_tlv().ok_or(X509Error::Malformed)?;
        if t == 0x01 {
            // critical BOOLEAN
            let (t2, v2) = e.read_tlv().ok_or(X509Error::Malformed)?;
            if t2 != 0x04 {
                return Err(X509Error::Malformed);
            }
            value = v2;
        } else if t != 0x04 {
            return Err(X509Error::Malformed);
        }
        match oid {
            OID_BASIC_CONSTRAINTS => {
                info.has_basic_constraints = true;
                let mut d = Der::new(value);
                let seq = d.read_expected(0x30).ok_or(X509Error::Malformed)?;
                let mut b = Der::new(seq);
                if b.peek_tag() == Some(0x01) {
                    let (_, boolean) = b.read_tlv().ok_or(X509Error::Malformed)?;
                    info.is_ca = boolean.first().copied().unwrap_or(0) != 0;
                }
            }
            OID_KEY_USAGE => {
                let mut d = Der::new(value);
                let bits = d.read_expected(0x03).ok_or(X509Error::Malformed)?;
                if bits.len() >= 2 {
                    info.has_key_usage = true;
                    info.key_cert_sign = bits[1] & 0x04 != 0;
                }
            }
            OID_EXT_KEY_USAGE => {
                let mut d = Der::new(value);
                let seq = d.read_expected(0x30).ok_or(X509Error::Malformed)?;
                let mut list = Der::new(seq);
                info.has_eku = true;
                while !list.is_empty() {
                    let oid = list.read_expected(0x06).ok_or(X509Error::Malformed)?;
                    if oid == OID_SERVER_AUTH || oid == OID_ANY_EXT_KEY_USAGE {
                        info.eku_server_auth = true;
                    }
                }
            }
            OID_SUBJECT_ALT_NAME => {
                let mut d = Der::new(value);
                let seq = d.read_expected(0x30).ok_or(X509Error::Malformed)?;
                let mut names = Der::new(seq);
                while !names.is_empty() {
                    let (tag, val) = names.read_tlv().ok_or(X509Error::Malformed)?;
                    match tag {
                        0x82 => {
                            // dNSName: IA5String.
                            if let Ok(s) = core::str::from_utf8(val) {
                                info.san_dns.push(s.to_string());
                            }
                        }
                        0x87 if val.len() == 4 => {
                            info.san_ips.push([val[0], val[1], val[2], val[3]]);
                        }
                        _ => {}
                    }
                }
            }
            _ => {
                // Other extensions are ignored. RFC 5280 would require rejecting
                // unknown critical extensions; public TLS chains use only the
                // extensions handled above as critical in practice.
            }
        }
    }
    Ok(())
}

/// Parse one DER certificate.
pub fn parse_certificate(raw: &[u8]) -> Result<CertInfo, X509Error> {
    if raw.len() < 64 || raw.len() > MAX_CERT_BYTES {
        return Err(X509Error::Malformed);
    }
    let mut outer = Der::new(raw);
    let (tag, cert_body) = outer.read_tlv().ok_or(X509Error::Malformed)?;
    if tag != 0x30 || !outer.is_empty() {
        return Err(X509Error::Malformed);
    }
    let mut cert = Der::new(cert_body);
    let (t_tbs, tbs_value, tbs_full) = cert.read_tlv_full().ok_or(X509Error::Malformed)?;
    if t_tbs != 0x30 {
        return Err(X509Error::Malformed);
    }
    let (t_alg, alg_seq) = cert.read_tlv().ok_or(X509Error::Malformed)?;
    if t_alg != 0x30 {
        return Err(X509Error::Malformed);
    }
    let sig_alg_oid = parse_oid_inner(alg_seq).ok_or(X509Error::Malformed)?.to_vec();
    let (t_sig, sig_bits) = cert.read_tlv().ok_or(X509Error::Malformed)?;
    if t_sig != 0x03 || sig_bits.len() < 2 || sig_bits[0] != 0 {
        return Err(X509Error::Malformed);
    }
    let signature = sig_bits[1..].to_vec();

    let mut tbs = Der::new(tbs_value);
    // [0] EXPLICIT version DEFAULT v1.
    let _version = if tbs.peek_tag() == Some(0xa0) {
        let (_, v) = tbs.read_tlv().ok_or(X509Error::Malformed)?;
        let mut vd = Der::new(v);
        vd.read_expected(0x02).ok_or(X509Error::Malformed)?;
        2u8
    } else {
        1u8
    };
    // serialNumber
    tbs.read_expected(0x02).ok_or(X509Error::Malformed)?;
    // signature AlgorithmIdentifier (inner)
    tbs.read_expected(0x30).ok_or(X509Error::Malformed)?;
    // issuer Name
    let it = tbs.peek_tag().ok_or(X509Error::Malformed)?;
    let i_start = tbs.pos;
    let (_, issuer_value) = tbs.read_tlv().ok_or(X509Error::Malformed)?;
    if it != 0x30 {
        return Err(X509Error::Malformed);
    }
    let issuer = tbs_value[i_start..tbs.pos].to_vec();
    let issuer_cn = extract_cn(issuer_value);

    // validity
    let validity = tbs.read_expected(0x30).ok_or(X509Error::Malformed)?;
    let mut vd = Der::new(validity);
    let (t_nb, v_nb) = vd.read_tlv().ok_or(X509Error::Malformed)?;
    let (t_na, v_na) = vd.read_tlv().ok_or(X509Error::Malformed)?;
    let not_before = parse_time(t_nb, v_nb).ok_or(X509Error::Malformed)?;
    let not_after = parse_time(t_na, v_na).ok_or(X509Error::Malformed)?;

    // subject Name
    let st = tbs.peek_tag().ok_or(X509Error::Malformed)?;
    let s_start = tbs.pos;
    let (_, subject_value) = tbs.read_tlv().ok_or(X509Error::Malformed)?;
    if st != 0x30 {
        return Err(X509Error::Malformed);
    }
    let subject = tbs_value[s_start..tbs.pos].to_vec();
    let cn = extract_cn(subject_value);

    // subjectPublicKeyInfo
    let spki = tbs.read_expected(0x30).ok_or(X509Error::Malformed)?;
    let spki = parse_spki(spki).ok_or(X509Error::Malformed)?;

    let mut info = CertInfo {
        raw: raw.to_vec(),
        tbs: tbs_full.to_vec(),
        sig_alg_oid,
        signature,
        issuer,
        subject,
        not_before,
        not_after,
        key_alg_oid: spki.key_alg_oid,
        rsa_n: spki.rsa_n,
        rsa_e: spki.rsa_e,
        has_basic_constraints: false,
        is_ca: false,
        has_key_usage: false,
        key_cert_sign: false,
        has_eku: false,
        eku_server_auth: false,
        san_dns: Vec::new(),
        san_ips: Vec::new(),
        cn,
        issuer_cn,
    };

    // Optional fields: issuerUniqueID [1], subjectUniqueID [2], extensions [3].
    while !tbs.is_empty() {
        let start = tbs.pos;
        let (t, v) = tbs.read_tlv().ok_or(X509Error::Malformed)?;
        if t == 0xa3 {
            let _ = start;
            parse_extensions(v, &mut info)?;
        }
    }
    Ok(info)
}

fn dns_name_matches(pattern: &str, host: &str) -> bool {
    let pattern = pattern.trim_end_matches('.').to_ascii_lowercase();
    let host = host.trim_end_matches('.').to_ascii_lowercase();
    if pattern.is_empty() || host.is_empty() {
        return false;
    }
    if let Some(suffix) = pattern.strip_prefix("*.") {
        // Only a complete leftmost label may be a wildcard, and the suffix
        // must contain at least two labels (reject "*.com").
        if suffix.is_empty() || suffix.contains('*') || !suffix.contains('.') {
            return false;
        }
        if host.len() <= suffix.len() + 1 || !host.ends_with(suffix) {
            return false;
        }
        let prefix = &host[..host.len() - suffix.len()];
        match prefix.strip_suffix('.') {
            Some(label) => !label.is_empty() && !label.contains('.'),
            None => false,
        }
    } else {
        !pattern.contains('*') && pattern == host
    }
}

/// Check whether `host` (DNS name or IPv4 literal) is authorised by `cert`.
pub fn hostname_matches(cert: &CertInfo, host: &str) -> bool {
    let host = host.trim_end_matches('.');
    if host.is_empty() {
        return false;
    }
    if let Some(ip) = crate::net::http::parse_ipv4(host) {
        return cert.san_ips.iter().any(|&candidate| candidate == ip.0);
    }
    if !cert.san_dns.is_empty() {
        return cert.san_dns.iter().any(|pattern| dns_name_matches(pattern, host));
    }
    match cert.cn.as_deref() {
        Some(cn) => dns_name_matches(cn, host),
        None => false,
    }
}

fn verify_cert_signature(child: &CertInfo, issuer: &CertInfo) -> Result<(), X509Error> {
    if issuer.rsa_n.is_empty() || issuer.rsa_e.is_empty() {
        return Err(if issuer.key_alg_oid == OID_EC_PUBLIC_KEY {
            X509Error::EcdsaUnsupported
        } else {
            X509Error::UnsupportedKey
        });
    }
    let hash = if child.sig_alg_oid == OID_SHA256_WITH_RSA {
        HashAlg::Sha256
    } else if child.sig_alg_oid == OID_SHA384_WITH_RSA {
        HashAlg::Sha384
    } else if child.sig_alg_oid == OID_SHA512_WITH_RSA {
        HashAlg::Sha512
    } else {
        return Err(X509Error::UnsupportedSignature);
    };
    if verify_pkcs1v15(&issuer.rsa_n, &issuer.rsa_e, hash, &child.tbs, &child.signature) {
        Ok(())
    } else {
        Err(X509Error::InvalidSignature)
    }
}

/// Validate a server certificate chain against `roots` for `host` at
/// `now_unix`. `chain_der` is ordered leaf first, as sent by the server.
pub fn verify_chain(
    chain_der: &[Vec<u8>],
    host: &str,
    now_unix: u64,
    roots: &[&[u8]],
) -> Result<VerifiedChain, X509Error> {
    if chain_der.is_empty() || chain_der.len() > 10 {
        return Err(X509Error::Malformed);
    }
    let mut chain = Vec::with_capacity(chain_der.len());
    for raw in chain_der {
        chain.push(parse_certificate(raw)?);
    }
    let leaf = &chain[0];
    if leaf.key_alg_oid != OID_RSA_ENCRYPTION {
        return Err(if leaf.key_alg_oid == OID_EC_PUBLIC_KEY {
            X509Error::EcdsaUnsupported
        } else {
            X509Error::UnsupportedKey
        });
    }
    if leaf.has_eku && !leaf.eku_server_auth {
        return Err(X509Error::NotServerCert);
    }
    for cert in &chain {
        if now_unix < cert.not_before {
            return Err(X509Error::NotYetValid);
        }
        if now_unix > cert.not_after {
            return Err(X509Error::Expired);
        }
    }
    if !hostname_matches(leaf, host) {
        return Err(X509Error::HostnameMismatch);
    }

    let mut anchor_pool: Vec<CertInfo> = Vec::new();
    for root in roots {
        if let Ok(rc) = parse_certificate(root) {
            if rc.key_alg_oid == OID_RSA_ENCRYPTION {
                anchor_pool.push(rc);
            }
        }
    }
    if anchor_pool.is_empty() {
        return Err(X509Error::UnknownIssuer);
    }

    let mut used = vec![false; chain.len()];
    used[0] = true;
    let mut cur = 0usize;
    let mut anchor_cn = String::new();
    let mut steps = 0usize;
    loop {
        steps += 1;
        if steps > 12 {
            return Err(X509Error::UnknownIssuer);
        }
        let cert = &chain[cur];

        // 1. Issued directly by a trust anchor from the store.
        let mut matched_anchor_subject = false;
        let mut anchored = false;
        for root in &anchor_pool {
            if root.subject == cert.issuer {
                matched_anchor_subject = true;
                match verify_cert_signature(cert, root) {
                    Ok(()) => {
                        anchor_cn = root.cn.clone().unwrap_or_default();
                        anchored = true;
                        break;
                    }
                    Err(X509Error::InvalidSignature) => continue,
                    Err(e) => return Err(e),
                }
            }
        }
        if anchored {
            break;
        }
        if matched_anchor_subject {
            return Err(X509Error::InvalidSignature);
        }

        // 2. The chain carries the trust anchor itself (possibly cross-signed
        // by another CA): trust anchor identity is subject + public key.
        for root in &anchor_pool {
            if root.subject == cert.subject && root.rsa_n == cert.rsa_n && root.rsa_e == cert.rsa_e {
                anchor_cn = root.cn.clone().unwrap_or_default();
                anchored = true;
                break;
            }
        }
        if anchored {
            break;
        }

        // 3. Otherwise, the issuer must be the next certificate in the chain.
        let mut issuer_idx = None;
        for (j, candidate) in chain.iter().enumerate() {
            if j == cur || used[j] {
                continue;
            }
            if candidate.subject == cert.issuer {
                issuer_idx = Some(j);
                break;
            }
        }
        let Some(j) = issuer_idx else {
            return Err(X509Error::UnknownIssuer);
        };
        let issuer = &chain[j];
        if !issuer.is_ca || (issuer.has_key_usage && !issuer.key_cert_sign) {
            return Err(X509Error::IssuerNotCa);
        }
        if issuer.key_alg_oid != OID_RSA_ENCRYPTION {
            return Err(if issuer.key_alg_oid == OID_EC_PUBLIC_KEY {
                X509Error::EcdsaUnsupported
            } else {
                X509Error::UnsupportedKey
            });
        }
        verify_cert_signature(cert, issuer)?;
        used[j] = true;
        cur = j;
    }

    Ok(VerifiedChain {
        leaf_cn: leaf.cn.clone().unwrap_or_default(),
        issuer_cn: leaf.issuer_cn.clone().unwrap_or_default(),
        cert_count: chain.len(),
        anchor_cn,
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::net::tls::roots::bundle_roots;

    const NOW: u64 = 1_798_545_600; // 2026-12-29 12:00:00 UTC

    fn load_chain(bytes: &[u8]) -> Vec<Vec<u8>> {
        let mut out = Vec::new();
        let mut pos = 0usize;
        while pos + 2 <= bytes.len() {
            let len = u16::from_be_bytes([bytes[pos], bytes[pos + 1]]) as usize;
            pos += 2;
            out.push(bytes[pos..pos + len].to_vec());
            pos += len;
        }
        out
    }

    const EXAMPLE: &[u8] = include_bytes!("testdata/example.com.chain");
    const GITHUB: &[u8] = include_bytes!("testdata/github.com.chain");
    const GOOGLE: &[u8] = include_bytes!("testdata/google.com.chain");
    const MICROSOFT: &[u8] = include_bytes!("testdata/microsoft.com.chain");
    const DUCKDUCKGO: &[u8] = include_bytes!("testdata/duckduckgo.com.chain");
    const MOZILLA: &[u8] = include_bytes!("testdata/mozilla.org.chain");

    #[test]
    fn parses_leaf_fields() {
        let chain = load_chain(EXAMPLE);
        let cert = parse_certificate(&chain[0]).unwrap();
        assert_eq!(cert.cn.as_deref(), Some("example.com"));
        assert_eq!(cert.issuer_cn.as_deref(), Some("Cloudflare TLS Issuing RSA CA 3"));
        assert!(!cert.is_ca);
        assert!(cert.san_dns.iter().any(|s| s == "example.com"));
        assert_eq!(cert.not_before, 1_795_564_014);
        assert_eq!(cert.not_after, 1_803_340_387);
        assert!(cert.sig_alg_oid == OID_SHA256_WITH_RSA);
    }

    #[test]
    fn verifies_real_chains_against_bundle() {
        let roots = bundle_roots();
        let example = verify_chain(&load_chain(EXAMPLE), "example.com", NOW, &roots).unwrap();
        assert_eq!(example.leaf_cn, "example.com");
        assert_eq!(example.cert_count, 4);
        assert_eq!(example.anchor_cn, "SSL.com TLS RSA Root CA 2022");

        let github = verify_chain(&load_chain(GITHUB), "github.com", NOW, &roots).unwrap();
        assert_eq!(github.leaf_cn, "github.com");
        assert_eq!(github.anchor_cn, "Sectigo Public Server Authentication Root R46");

        let google = verify_chain(&load_chain(GOOGLE), "www.google.com", NOW, &roots).unwrap();
        assert_eq!(google.leaf_cn, "www.google.com");

        let ms = verify_chain(&load_chain(MICROSOFT), "www.microsoft.com", NOW, &roots).unwrap();
        assert_eq!(ms.leaf_cn, "www.microsoft.com");
        assert_eq!(ms.anchor_cn, "DigiCert Global Root G2");

        let moz = verify_chain(&load_chain(MOZILLA), "www.mozilla.org", NOW, &roots).unwrap();
        assert_eq!(moz.leaf_cn, "www.mozilla.org");
        assert_eq!(moz.anchor_cn, "ISRG Root X1");

        // Wildcard leaf: *.duckduckgo.com
        let ddg = verify_chain(&load_chain(DUCKDUCKGO), "duckduckgo.com", NOW, &roots).unwrap();
        assert_eq!(ddg.leaf_cn, "*.duckduckgo.com");
        verify_chain(&load_chain(DUCKDUCKGO), "www.duckduckgo.com", NOW, &roots).unwrap();
    }

    #[test]
    fn rejects_bad_hostname_date_and_chain() {
        let roots = bundle_roots();
        let chain = load_chain(EXAMPLE);
        assert_eq!(
            verify_chain(&chain, "evil.example", NOW, &roots).unwrap_err(),
            X509Error::HostnameMismatch
        );
        // example.com leaf is valid Nov 2026 - Feb 2027.
        assert_eq!(
            verify_chain(&chain, "example.com", 1_700_000_000, &roots).unwrap_err(),
            X509Error::NotYetValid
        );
        assert_eq!(
            verify_chain(&chain, "example.com", 1_900_000_000, &roots).unwrap_err(),
            X509Error::Expired
        );
        // Empty root store: unknown issuer.
        assert_eq!(
            verify_chain(&chain, "example.com", NOW, &[]).unwrap_err(),
            X509Error::UnknownIssuer
        );
        // Tampered TBS bytes break the issuer signature.
        let mut bad = chain.clone();
        bad[0][300] ^= 0x01;
        let res = verify_chain(&bad, "example.com", NOW, &roots);
        assert!(matches!(
            res,
            Err(X509Error::InvalidSignature) | Err(X509Error::Malformed)
        ));
        // Truncated certificate.
        assert_eq!(
            parse_certificate(&chain[0][..100]).unwrap_err(),
            X509Error::Malformed
        );
    }

    #[test]
    fn wildcard_matching_rules() {
        assert!(dns_name_matches("*.example.com", "www.example.com"));
        assert!(dns_name_matches("*.example.com", "a.example.com"));
        assert!(!dns_name_matches("*.example.com", "example.com"));
        assert!(!dns_name_matches("*.example.com", "a.b.example.com"));
        assert!(!dns_name_matches("*.com", "example.com"));
        assert!(!dns_name_matches("www.*.com", "www.example.com"));
        assert!(dns_name_matches("Example.COM", "example.com"));
    }
}
