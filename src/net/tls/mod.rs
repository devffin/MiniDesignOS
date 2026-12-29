//! Minimal TLS client used for `https://` requests.
//!
//! Prefers TLS 1.3 (`TLS_AES_128_GCM_SHA256`, X25519 key share, RSA-PSS
//! `CertificateVerify`, HKDF-SHA256 key schedule) and falls back to TLS 1.2
//! (`TLS_ECDHE_RSA_WITH_AES_128_GCM_SHA256` 0xC02F, X25519, RSA PKCS#1 v1.5 /
//! PSS handshake signatures, extended master secret RFC 7627) when a server
//! does not negotiate TLS 1.3. Certificates are RSA and validated against the
//! embedded root store in both versions. No resumption, renegotiation, 0-RTT
//! or client certificates.

pub mod roots;
pub mod x509;

use alloc::format;
use alloc::string::{String, ToString};
use alloc::vec::Vec;

use super::crypto::aes_gcm::Aes128Gcm;
use super::crypto::rsa::{verify_pkcs1v15, verify_pss, HashAlg};
use super::crypto::sha2::Sha256;
use super::crypto::x25519::{x25519_public, x25519_shared};
use super::crypto::{
    ct_eq, hkdf_expand_label, hkdf_extract, tls12_prf, tls13_derive_secret, tls13_verify_data,
};
use x509::CertInfo;

/// Human-readable description of the TLS 1.2 fallback profile.
pub const TLS12_PROFILE: &str = "TLS 1.2 · ECDHE-RSA-AES128-GCM-SHA256 · X25519";
/// Human-readable description of the preferred TLS 1.3 profile.
pub const TLS13_PROFILE: &str = "TLS 1.3 · AES-128-GCM-SHA256 · X25519";
/// Preferred profile name (kept for callers that display a static label).
pub const TLS_PROFILE: &str = TLS13_PROFILE;

const CIPHER_AES_128_GCM_SHA256: u16 = 0x1301;
const CIPHER_ECDHE_RSA_AES128_GCM_SHA256: u16 = 0xc02f;
const GROUP_X25519: u16 = 0x001d;

const CT_CHANGE_CIPHER_SPEC: u8 = 20;
const CT_ALERT: u8 = 21;
const CT_HANDSHAKE: u8 = 22;
const CT_APPLICATION_DATA: u8 = 23;

const HS_CLIENT_HELLO: u8 = 1;
const HS_SERVER_HELLO: u8 = 2;
const HS_NEW_SESSION_TICKET: u8 = 4;
const HS_ENCRYPTED_EXTENSIONS: u8 = 8;
const HS_CERTIFICATE: u8 = 11;
const HS_SERVER_KEY_EXCHANGE: u8 = 12;
const HS_CERTIFICATE_REQUEST: u8 = 13;
const HS_SERVER_HELLO_DONE: u8 = 14;
const HS_CERTIFICATE_VERIFY: u8 = 15;
const HS_CLIENT_KEY_EXCHANGE: u8 = 16;
const HS_FINISHED: u8 = 20;

/// SHA-256("HelloRetryRequest"): special ServerHello.random value (RFC 8446).
const HELLO_RETRY_REQUEST_RANDOM: [u8; 32] = [
    0xcf, 0x21, 0xad, 0x74, 0xe5, 0x9a, 0x61, 0x11, 0xbe, 0x1d, 0x8c, 0x02, 0x1e, 0x65, 0xb8, 0x91,
    0xc2, 0xa2, 0x11, 0x16, 0x7a, 0xbb, 0x8c, 0x5e, 0x07, 0x9e, 0x09, 0xe2, 0xc8, 0xa8, 0x33, 0x9c,
];

const MAX_RECORD_LEN: usize = 16 * 1024 + 2048;
const MAX_HANDSHAKE_LEN: usize = 48 * 1024;
const MAX_CHAIN_CERTS: usize = 10;
const MAX_CERT_BYTES: usize = 16 * 1024;
const MAX_TLS_PLAINTEXT: usize = 160 * 1024;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum TlsState {
    Idle,
    Handshaking,
    Established,
    Closed,
    Failed,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum TlsVersion {
    Tls12,
    Tls13,
}

/// Portable TLS client session driven by raw TCP bytes.
pub struct TlsClient {
    state: TlsState,
    host: String,
    is_ip: bool,
    now_unix: u64,
    client_random: [u8; 32],
    server_random: [u8; 32],
    private_key: [u8; 32],
    client_pub: [u8; 32],
    legacy_session_id: [u8; 32],
    version: Option<TlsVersion>,
    master_secret: [u8; 48],
    transcript: Vec<u8>,
    hs_in: Vec<u8>,
    raw_in: Vec<u8>,
    plaintext: Vec<u8>,
    outgoing: Vec<u8>,
    leaf: Option<CertInfo>,
    verified: Option<x509::VerifiedChain>,
    server_pub: Option<[u8; 32]>,
    use_ems: bool,
    cert_requested: bool,
    got_server_hello: bool,
    got_certificate: bool,
    got_ske: bool,
    sent_client_flight: bool,
    got_server_finished: bool,
    // TLS 1.2 record protection (after ChangeCipherSpec).
    read_cipher: Option<Aes128Gcm>,
    read_iv: [u8; 4],
    read_seq: u64,
    read_encrypted: bool,
    write_cipher: Option<Aes128Gcm>,
    write_iv: [u8; 4],
    write_seq: u64,
    // TLS 1.3 key schedule and record protection.
    t13_handshake_secret: [u8; 32],
    t13_server_finished_key: [u8; 32],
    t13_client_finished_key: [u8; 32],
    t13_read_cipher: Option<Aes128Gcm>,
    t13_read_iv: [u8; 12],
    t13_read_seq: u64,
    t13_read_ready: bool,
    t13_write_cipher: Option<Aes128Gcm>,
    t13_write_iv: [u8; 12],
    t13_write_seq: u64,
    t13_got_ee: bool,
    t13_got_cert: bool,
    t13_got_cv: bool,
    t13_compat_ccs: bool,
    t13_sent_finished: bool,
    error: Option<String>,
    /// Test hook: when set, these roots replace the embedded bundle.
    custom_roots: Option<Vec<Vec<u8>>>,
}

impl Default for TlsClient {
    fn default() -> Self {
        Self::new()
    }
}

impl TlsClient {
    pub fn new() -> Self {
        Self {
            state: TlsState::Idle,
            host: String::new(),
            is_ip: false,
            now_unix: 0,
            client_random: [0u8; 32],
            server_random: [0u8; 32],
            private_key: [0u8; 32],
            client_pub: [0u8; 32],
            legacy_session_id: [0u8; 32],
            version: None,
            master_secret: [0u8; 48],
            transcript: Vec::new(),
            hs_in: Vec::new(),
            raw_in: Vec::new(),
            plaintext: Vec::new(),
            outgoing: Vec::new(),
            leaf: None,
            verified: None,
            server_pub: None,
            use_ems: false,
            cert_requested: false,
            got_server_hello: false,
            got_certificate: false,
            got_ske: false,
            sent_client_flight: false,
            got_server_finished: false,
            read_cipher: None,
            read_iv: [0u8; 4],
            read_seq: 0,
            read_encrypted: false,
            write_cipher: None,
            write_iv: [0u8; 4],
            write_seq: 0,
            t13_handshake_secret: [0u8; 32],
            t13_server_finished_key: [0u8; 32],
            t13_client_finished_key: [0u8; 32],
            t13_read_cipher: None,
            t13_read_iv: [0u8; 12],
            t13_read_seq: 0,
            t13_read_ready: false,
            t13_write_cipher: None,
            t13_write_iv: [0u8; 12],
            t13_write_seq: 0,
            t13_got_ee: false,
            t13_got_cert: false,
            t13_got_cv: false,
            t13_compat_ccs: false,
            t13_sent_finished: false,
            error: None,
            custom_roots: None,
        }
    }

    /// Negotiated TLS version once the ServerHello has been processed.
    pub fn version(&self) -> Option<TlsVersion> {
        self.version
    }

    /// Human-readable description of the negotiated (or preferred) profile.
    pub fn profile(&self) -> &'static str {
        match self.version {
            Some(TlsVersion::Tls13) => TLS13_PROFILE,
            Some(TlsVersion::Tls12) => TLS12_PROFILE,
            None => TLS_PROFILE,
        }
    }

    pub fn state(&self) -> TlsState {
        self.state
    }

    pub fn is_established(&self) -> bool {
        self.state == TlsState::Established
    }

    pub fn is_failed(&self) -> bool {
        self.state == TlsState::Failed
    }

    pub fn is_closed(&self) -> bool {
        self.state == TlsState::Closed
    }

    pub fn is_active(&self) -> bool {
        !matches!(self.state, TlsState::Idle | TlsState::Failed)
    }

    pub fn error(&self) -> Option<&str> {
        self.error.as_deref()
    }

    pub fn verified_chain(&self) -> Option<&x509::VerifiedChain> {
        self.verified.as_ref()
    }

    /// Begin a handshake and queue the ClientHello in the outgoing buffer.
    pub fn start(&mut self, host: &str, is_ip: bool, now_unix: u64, entropy: &[u8; 64]) {
        *self = Self::new();
        self.start_inner(host, is_ip, now_unix, entropy);
    }

    /// Same as [`start`] but validates certificates against `roots` instead of
    /// the embedded bundle (used by host tests with a local test CA).
    pub fn start_with_roots(
        &mut self,
        host: &str,
        is_ip: bool,
        now_unix: u64,
        entropy: &[u8; 64],
        roots: &[Vec<u8>],
    ) {
        *self = Self::new();
        self.custom_roots = Some(roots.to_vec());
        self.start_inner(host, is_ip, now_unix, entropy);
    }

    fn start_inner(&mut self, host: &str, is_ip: bool, now_unix: u64, entropy: &[u8; 64]) {
        self.host = host.to_string();
        self.is_ip = is_ip;
        self.now_unix = now_unix;

        let mut h = Sha256::new();
        h.update(&entropy[..32]);
        h.update(b"MiniDesignOS TLS 1.2 client random");
        h.update(&entropy[32..]);
        self.client_random = h.finalize();

        let mut h = Sha256::new();
        h.update(&entropy[32..]);
        h.update(b"MiniDesignOS TLS 1.2 X25519 ephemeral key");
        h.update(&entropy[..32]);
        h.update(&self.client_random);
        self.private_key = h.finalize();
        self.client_pub = x25519_public(&self.private_key);

        // 32-byte legacy session id for TLS 1.3 middlebox compatibility.
        let mut h = Sha256::new();
        h.update(&entropy[..32]);
        h.update(b"MiniDesignOS TLS 1.3 legacy session id");
        h.update(&entropy[32..]);
        self.legacy_session_id = h.finalize();

        let hello = self.build_client_hello();
        self.transcript.extend_from_slice(&hello);
        let record = plain_record(CT_HANDSHAKE, [0x03, 0x01], &hello);
        self.outgoing.extend_from_slice(&record);
        self.state = TlsState::Handshaking;
    }

    /// Raw TLS bytes to hand to TCP (drained).
    pub fn take_outgoing(&mut self) -> Vec<u8> {
        core::mem::take(&mut self.outgoing)
    }

    /// Decrypted application data received from the server (drained).
    pub fn take_plaintext(&mut self) -> Vec<u8> {
        core::mem::take(&mut self.plaintext)
    }

    /// Feed raw bytes received from TCP. Handles partial records and multiple
    /// records per call.
    pub fn feed_tcp(&mut self, data: &[u8]) {
        if matches!(self.state, TlsState::Idle | TlsState::Failed | TlsState::Closed) {
            return;
        }
        self.raw_in.extend_from_slice(data);
        loop {
            if matches!(self.state, TlsState::Failed | TlsState::Closed) {
                break;
            }
            if self.raw_in.len() < 5 {
                break;
            }
            let ctype = self.raw_in[0];
            let version = u16::from_be_bytes([self.raw_in[1], self.raw_in[2]]);
            let len = u16::from_be_bytes([self.raw_in[3], self.raw_in[4]]) as usize;
            if version >> 8 != 3 || len == 0 || len > MAX_RECORD_LEN {
                self.fail("TLS : enregistrement invalide");
                break;
            }
            if self.raw_in.len() < 5 + len {
                break;
            }
            let record: Vec<u8> = self.raw_in[..5 + len].to_vec();
            self.raw_in.drain(..5 + len);
            let payload = &record[5..];
            self.process_record(ctype, version, payload);
        }
    }

    /// Encrypt application data records (queued into the outgoing buffer).
    pub fn queue_application(&mut self, data: &[u8]) -> Result<(), String> {
        if self.state != TlsState::Established {
            return Err("TLS : connexion non établie".to_string());
        }
        for chunk in data.chunks(16384) {
            let rec = if self.version == Some(TlsVersion::Tls13) {
                self.encrypt_tls13_record(CT_APPLICATION_DATA, chunk)?
            } else {
                self.encrypt_record(CT_APPLICATION_DATA, chunk)?
            };
            self.outgoing.extend_from_slice(&rec);
        }
        Ok(())
    }

    fn fail(&mut self, msg: impl Into<String>) {
        if self.state != TlsState::Failed {
            self.state = TlsState::Failed;
            self.error = Some(msg.into());
        }
    }

    fn build_client_hello(&self) -> Vec<u8> {
        let mut body = Vec::with_capacity(160);
        body.extend_from_slice(&[0x03, 0x03]);
        body.extend_from_slice(&self.client_random);
        // Legacy session id (32 bytes) required for TLS 1.3 compatibility mode.
        body.push(self.legacy_session_id.len() as u8);
        body.extend_from_slice(&self.legacy_session_id);
        // Cipher suites: TLS 1.3 AES-128-GCM-SHA256 preferred, TLS 1.2 ECDHE-RSA fallback.
        body.extend_from_slice(&4u16.to_be_bytes());
        body.extend_from_slice(&CIPHER_AES_128_GCM_SHA256.to_be_bytes());
        body.extend_from_slice(&CIPHER_ECDHE_RSA_AES128_GCM_SHA256.to_be_bytes());
        body.extend_from_slice(&[0x01, 0x00]); // compression: null

        let mut exts = Vec::new();
        if !self.is_ip && !self.host.is_empty() {
            let host = self.host.trim_end_matches('.');
            let hb = host.as_bytes();
            if hb.len() <= 255 {
                let mut sni = Vec::with_capacity(hb.len() + 5);
                sni.extend_from_slice(&((hb.len() + 3) as u16).to_be_bytes());
                sni.push(0); // host_name
                sni.extend_from_slice(&(hb.len() as u16).to_be_bytes());
                sni.extend_from_slice(hb);
                push_ext(&mut exts, 0x0000, &sni);
            }
        }
        // supported_groups: x25519
        push_ext(&mut exts, 0x000a, &[0x00, 0x02, 0x00, 0x1d]);
        // ec_point_formats: uncompressed
        push_ext(&mut exts, 0x000b, &[0x01, 0x00]);
        // signature_algorithms: RSA PKCS#1 and RSA-PSS, SHA-256/384/512
        let sigalgs: [u16; 6] = [0x0401, 0x0501, 0x0601, 0x0804, 0x0805, 0x0806];
        let mut sa = Vec::with_capacity(14);
        sa.extend_from_slice(&12u16.to_be_bytes());
        for alg in sigalgs {
            sa.extend_from_slice(&alg.to_be_bytes());
        }
        push_ext(&mut exts, 0x000d, &sa);
        // supported_versions: TLS 1.3 and TLS 1.2.
        push_ext(&mut exts, 0x002b, &[0x04, 0x03, 0x04, 0x03, 0x03]);
        // key_share: one x25519 ephemeral share.
        let mut share = Vec::with_capacity(36);
        share.extend_from_slice(&GROUP_X25519.to_be_bytes());
        share.extend_from_slice(&32u16.to_be_bytes());
        share.extend_from_slice(&self.client_pub);
        let mut ks = Vec::with_capacity(2 + share.len());
        ks.extend_from_slice(&(share.len() as u16).to_be_bytes());
        ks.extend_from_slice(&share);
        push_ext(&mut exts, 0x0033, &ks);
        // extended_master_secret (RFC 7627, TLS 1.2 fallback only)
        push_ext(&mut exts, 0x0017, &[]);
        // renegotiation_info (empty, secure renegotiation, TLS 1.2 only)
        push_ext(&mut exts, 0xff01, &[0x00]);

        body.extend_from_slice(&(exts.len() as u16).to_be_bytes());
        body.extend_from_slice(&exts);
        handshake_message(HS_CLIENT_HELLO, &body)
    }

    fn process_record(&mut self, ctype: u8, version: u16, payload: &[u8]) {
        if ctype == CT_CHANGE_CIPHER_SPEC {
            if payload != [1] {
                self.fail("TLS : ChangeCipherSpec invalide");
                return;
            }
            match self.version {
                Some(TlsVersion::Tls12) => {
                    if self.read_encrypted || self.read_cipher.is_none() {
                        self.fail("TLS : ChangeCipherSpec inattendu");
                        return;
                    }
                    self.read_encrypted = true;
                    self.read_seq = 0;
                }
                Some(TlsVersion::Tls13) => {
                    // Middlebox compatibility: the server may send a single
                    // dummy CCS after its ServerHello; it carries no keys.
                    if self.t13_compat_ccs || self.t13_sent_finished {
                        self.fail("TLS : ChangeCipherSpec inattendu");
                        return;
                    }
                    self.t13_compat_ccs = true;
                }
                None => {
                    // A compatibility CCS before the ServerHello; ignore it.
                }
            }
            return;
        }

        if self.version == Some(TlsVersion::Tls13) {
            self.process_tls13_record(ctype, version, payload);
            return;
        }

        let plain: Vec<u8> = if self.read_encrypted {
            let Some(cipher) = self.read_cipher.as_ref() else {
                self.fail("TLS : chiffrement non initialisé");
                return;
            };
            if payload.len() < 8 + 16 {
                self.fail("TLS : enregistrement chiffré tronqué");
                return;
            }
            let plain_len = payload.len() - 8 - 16;
            if plain_len > MAX_RECORD_LEN {
                self.fail("TLS : enregistrement trop grand");
                return;
            }
            let mut nonce = [0u8; 12];
            nonce[0..4].copy_from_slice(&self.read_iv);
            nonce[4..12].copy_from_slice(&payload[0..8]);
            let mut aad = [0u8; 13];
            aad[0..8].copy_from_slice(&self.read_seq.to_be_bytes());
            aad[8] = ctype;
            aad[9] = 0x03;
            aad[10] = 0x03;
            aad[11..13].copy_from_slice(&(plain_len as u16).to_be_bytes());
            let Some(opened) = cipher.decrypt(&nonce, &aad, &payload[8..]) else {
                self.fail("TLS : déchiffrement impossible");
                return;
            };
            self.read_seq = self.read_seq.wrapping_add(1);
            opened
        } else {
            payload.to_vec()
        };

        self.dispatch_plain(ctype, &plain);
    }

    /// TLS 1.3 record layer: after the plaintext ServerHello every record is
    /// an encrypted `application_data` record whose decrypted TLSInnerPlaintext
    /// ends with the real content type (RFC 8446 section 5.2/5.4).
    fn process_tls13_record(&mut self, ctype: u8, version: u16, payload: &[u8]) {
        if !self.t13_read_ready {
            self.fail("TLS : chiffrement non initialisé");
            return;
        }
        if ctype != CT_APPLICATION_DATA {
            self.fail("TLS : enregistrement chiffré attendu");
            return;
        }
        if version != 0x0303 {
            self.fail("TLS : version d’enregistrement invalide");
            return;
        }
        if payload.len() < 17 || payload.len() > MAX_RECORD_LEN {
            self.fail("TLS : enregistrement chiffré invalide");
            return;
        }
        let Some(cipher) = self.t13_read_cipher.as_ref() else {
            self.fail("TLS : chiffrement non initialisé");
            return;
        };
        let mut nonce = self.t13_read_iv;
        let seq_bytes = self.t13_read_seq.to_be_bytes();
        for i in 0..8 {
            nonce[4 + i] ^= seq_bytes[i];
        }
        let mut aad = [0u8; 5];
        aad[0] = CT_APPLICATION_DATA;
        aad[1] = 0x03;
        aad[2] = 0x03;
        aad[3..5].copy_from_slice(&(payload.len() as u16).to_be_bytes());
        let Some(opened) = cipher.decrypt(&nonce, &aad, payload) else {
            self.fail("TLS : déchiffrement impossible");
            return;
        };
        self.t13_read_seq = self.t13_read_seq.wrapping_add(1);
        // Strip zero padding; the last non-zero byte is the inner content type.
        let mut end = opened.len();
        while end > 0 && opened[end - 1] == 0 {
            end -= 1;
        }
        if end == 0 {
            self.fail("TLS : enregistrement vide");
            return;
        }
        let inner_type = opened[end - 1];
        let plain = opened[..end - 1].to_vec();
        self.dispatch_plain(inner_type, &plain);
    }

    fn dispatch_plain(&mut self, ctype: u8, plain: &[u8]) {
        match ctype {
            CT_HANDSHAKE => {
                self.hs_in.extend_from_slice(plain);
                self.process_handshake();
            }
            CT_APPLICATION_DATA => {
                let secured =
                    self.read_encrypted || self.version == Some(TlsVersion::Tls13);
                if self.state != TlsState::Established || !secured {
                    self.fail("TLS : données applicatives avant la fin de la poignée de main");
                    return;
                }
                if self.plaintext.len() + plain.len() > MAX_TLS_PLAINTEXT {
                    self.fail("TLS : réponse trop volumineuse");
                    return;
                }
                self.plaintext.extend_from_slice(plain);
            }
            CT_ALERT => {
                if plain.len() < 2 {
                    self.fail("TLS : alerte invalide");
                    return;
                }
                let desc = plain[1];
                match desc {
                    0 => {
                        if self.state == TlsState::Established {
                            self.state = TlsState::Closed;
                        } else {
                            self.fail("TLS : connexion fermée pendant la poignée de main");
                        }
                    }
                    90 => {} // user_canceled
                    _ => {
                        let msg = match desc {
                            10 => "TLS : message inattendu",
                            20 => "TLS : enregistrement incorrect",
                            22 => "TLS : erreur de décodage",
                            40 => "TLS : poignée de main refusée par le serveur",
                            42 => "TLS : certificat refusé par le serveur",
                            46 => "TLS : certificat serveur refusé",
                            47 => "TLS : paramètre invalide",
                            48 => "TLS : autorité de certification refusée",
                            49 => "TLS : accès refusé",
                            50 => "TLS : erreur de décodage du certificat",
                            51 => "TLS : échec du déchiffrement",
                            70 => "TLS : protocole non pris en charge",
                            71 => "TLS : version non prise en charge",
                            80 => "TLS : suite cryptographique refusée",
                            109 => "TLS : extension manquante",
                            112 => "TLS : nom du serveur non reconnu",
                            116 => "TLS : certificat requis",
                            _ => "TLS : alerte fatale du serveur",
                        };
                        self.fail(msg);
                    }
                }
            }
            _ => self.fail("TLS : type d’enregistrement inconnu"),
        }
    }

    fn process_handshake(&mut self) {
        loop {
            if self.state == TlsState::Failed {
                return;
            }
            if self.hs_in.len() < 4 {
                return;
            }
            let ty = self.hs_in[0];
            let len = ((self.hs_in[1] as usize) << 16)
                | ((self.hs_in[2] as usize) << 8)
                | self.hs_in[3] as usize;
            if len > MAX_HANDSHAKE_LEN {
                self.fail("TLS : message de poignée de main trop grand");
                return;
            }
            if self.hs_in.len() < 4 + len {
                return;
            }
            let msg: Vec<u8> = self.hs_in[..4 + len].to_vec();
            self.hs_in.drain(..4 + len);

            // After the handshake, ignore post-handshake messages such as
            // NewSessionTicket (encrypted handshake records).
            if self.state == TlsState::Established {
                continue;
            }
            let body = &msg[4..];
            let is13 = self.version == Some(TlsVersion::Tls13);
            match ty {
                HS_SERVER_HELLO => {
                    if self.got_server_hello || self.sent_client_flight {
                        self.fail("TLS : ServerHello inattendu");
                        return;
                    }
                    self.transcript.extend_from_slice(&msg);
                    if let Err(e) = self.on_server_hello(body) {
                        self.fail(e);
                        return;
                    }
                    self.got_server_hello = true;
                }
                HS_ENCRYPTED_EXTENSIONS => {
                    if !is13
                        || !self.got_server_hello
                        || self.t13_got_ee
                        || self.t13_sent_finished
                    {
                        self.fail("TLS : EncryptedExtensions inattendu");
                        return;
                    }
                    if let Err(e) = self.on_encrypted_extensions(body) {
                        self.fail(e);
                        return;
                    }
                    self.transcript.extend_from_slice(&msg);
                    self.t13_got_ee = true;
                }
                HS_CERTIFICATE => {
                    if is13 {
                        if !self.t13_got_ee || self.t13_got_cert || self.t13_sent_finished {
                            self.fail("TLS : message Certificate inattendu");
                            return;
                        }
                        self.transcript.extend_from_slice(&msg);
                        if let Err(e) = self.on_certificate_tls13(body) {
                            self.fail(e);
                            return;
                        }
                        self.t13_got_cert = true;
                    } else {
                        if !self.got_server_hello || self.got_certificate || self.sent_client_flight {
                            self.fail("TLS : message Certificate inattendu");
                            return;
                        }
                        self.transcript.extend_from_slice(&msg);
                        if let Err(e) = self.on_certificate(body) {
                            self.fail(e);
                            return;
                        }
                        self.got_certificate = true;
                    }
                }
                HS_CERTIFICATE_VERIFY => {
                    if !is13
                        || !self.t13_got_cert
                        || self.t13_got_cv
                        || self.t13_sent_finished
                    {
                        self.fail("TLS : CertificateVerify inattendu");
                        return;
                    }
                    if let Err(e) = self.on_certificate_verify(body) {
                        self.fail(e);
                        return;
                    }
                    self.transcript.extend_from_slice(&msg);
                    self.t13_got_cv = true;
                }
                HS_SERVER_KEY_EXCHANGE => {
                    if is13
                        || !self.got_server_hello
                        || !self.got_certificate
                        || self.got_ske
                        || self.sent_client_flight
                    {
                        self.fail("TLS : ServerKeyExchange inattendu");
                        return;
                    }
                    self.transcript.extend_from_slice(&msg);
                    if let Err(e) = self.on_server_key_exchange(body) {
                        self.fail(e);
                        return;
                    }
                    self.got_ske = true;
                }
                HS_CERTIFICATE_REQUEST => {
                    if is13 {
                        self.fail("TLS : authentification client non prise en charge");
                        return;
                    }
                    if !self.got_server_hello || self.sent_client_flight {
                        self.fail("TLS : CertificateRequest inattendu");
                        return;
                    }
                    self.transcript.extend_from_slice(&msg);
                    self.cert_requested = true;
                }
                HS_SERVER_HELLO_DONE => {
                    if is13
                        || !self.got_server_hello
                        || !self.got_certificate
                        || !self.got_ske
                        || self.sent_client_flight
                    {
                        self.fail("TLS : ServerHelloDone inattendu");
                        return;
                    }
                    self.transcript.extend_from_slice(&msg);
                    if let Err(e) = self.send_client_flight() {
                        self.fail(e);
                        return;
                    }
                }
                HS_FINISHED => {
                    if is13 {
                        if let Err(e) = self.on_server_finished_tls13(&msg, body) {
                            self.fail(e);
                            return;
                        }
                    } else {
                        if !self.sent_client_flight
                            || !self.read_encrypted
                            || self.got_server_finished
                        {
                            self.fail("TLS : Finished inattendu");
                            return;
                        }
                        if body.len() != 12 {
                            self.fail("TLS : Finished invalide");
                            return;
                        }
                        let hash = Sha256::digest(&self.transcript);
                        let mut expected = [0u8; 12];
                        tls12_prf(&self.master_secret, b"server finished", &hash, &mut expected);
                        if !ct_eq(body, &expected) {
                            self.fail("TLS : vérification du serveur échouée (Finished)");
                            return;
                        }
                        self.transcript.extend_from_slice(&msg);
                        self.got_server_finished = true;
                        self.state = TlsState::Established;
                    }
                }
                HS_NEW_SESSION_TICKET => {
                    // We do not offer session tickets; ignore a stray one in
                    // TLS 1.2. In TLS 1.3 it is only valid after Finished
                    // (handled above as a post-handshake message).
                    if is13 {
                        self.fail("TLS : NewSessionTicket inattendu");
                        return;
                    }
                }
                _ => {
                    self.fail(format!("TLS : message de poignée de main inconnu ({})", ty));
                    return;
                }
            }
        }
    }

    fn on_server_hello(&mut self, body: &[u8]) -> Result<(), String> {
        if body.len() < 38 {
            return Err("TLS : ServerHello tronqué".to_string());
        }
        let legacy_version = u16::from_be_bytes([body[0], body[1]]);
        if legacy_version != 0x0303 {
            return Err(format!(
                "TLS : version négociée non prise en charge (0x{:04x})",
                legacy_version
            ));
        }
        self.server_random.copy_from_slice(&body[2..34]);
        let mut pos = 34usize;
        let sid_len = body[pos] as usize;
        pos += 1;
        if sid_len > 32 || body.len() < pos + sid_len + 3 {
            return Err("TLS : ServerHello tronqué".to_string());
        }
        let sid_start = pos;
        pos += sid_len;
        let cipher = u16::from_be_bytes([body[pos], body[pos + 1]]);
        pos += 2;
        if body[pos] != 0 {
            return Err("TLS : méthode de compression non prise en charge".to_string());
        }
        pos += 1;

        let mut selected_version: Option<u16> = None;
        let mut key_share: Option<(u16, Vec<u8>)> = None;
        let mut use_ems = false;
        if pos < body.len() {
            if body.len() < pos + 2 {
                return Err("TLS : ServerHello tronqué".to_string());
            }
            let ext_len = u16::from_be_bytes([body[pos], body[pos + 1]]) as usize;
            pos += 2;
            if body.len() != pos + ext_len {
                return Err("TLS : extensions ServerHello tronquées".to_string());
            }
            let end = pos + ext_len;
            while pos < end {
                if pos + 4 > end {
                    return Err("TLS : extension ServerHello invalide".to_string());
                }
                let etype = u16::from_be_bytes([body[pos], body[pos + 1]]);
                let elen = u16::from_be_bytes([body[pos + 2], body[pos + 3]]) as usize;
                pos += 4;
                if pos + elen > end {
                    return Err("TLS : extension ServerHello invalide".to_string());
                }
                let data = &body[pos..pos + elen];
                match etype {
                    0x002b => {
                        if elen != 2 {
                            return Err("TLS : extension supported_versions invalide".to_string());
                        }
                        selected_version = Some(u16::from_be_bytes([data[0], data[1]]));
                    }
                    0x0033 => {
                        if elen < 4 {
                            return Err("TLS : extension key_share invalide".to_string());
                        }
                        let group = u16::from_be_bytes([data[0], data[1]]);
                        let klen = u16::from_be_bytes([data[2], data[3]]) as usize;
                        if klen == 0 || klen != elen - 4 {
                            return Err("TLS : extension key_share invalide".to_string());
                        }
                        key_share = Some((group, data[4..].to_vec()));
                    }
                    0x0017 => {
                        if elen != 0 {
                            return Err(
                                "TLS : extension extended_master_secret invalide".to_string()
                            );
                        }
                        use_ems = true;
                    }
                    _ => {}
                }
                pos += elen;
            }
        }

        if self.server_random == HELLO_RETRY_REQUEST_RANDOM {
            return Err("TLS : HelloRetryRequest non pris en charge".to_string());
        }
        let tls13 = match selected_version {
            Some(0x0304) => true,
            Some(0x0303) | None => false,
            Some(v) => {
                return Err(format!(
                    "TLS : version négociée non prise en charge (0x{:04x})",
                    v
                ))
            }
        };
        if !tls13 {
            if cipher != CIPHER_ECDHE_RSA_AES128_GCM_SHA256 {
                return Err(format!(
                    "TLS : suite cryptographique non prise en charge (0x{:04x})",
                    cipher
                ));
            }
            // RFC 8446 section 4.1.3 downgrade sentinels.
            if self.server_random[24..32] == *b"DOWNGRD\x01"
                || self.server_random[24..32] == *b"DOWNGRD\x00"
            {
                return Err("TLS : tentative de rétrogradation TLS détectée".to_string());
            }
            self.version = Some(TlsVersion::Tls12);
            self.use_ems = use_ems;
            return Ok(());
        }

        if cipher != CIPHER_AES_128_GCM_SHA256 {
            return Err(format!(
                "TLS : suite cryptographique non prise en charge (0x{:04x})",
                cipher
            ));
        }
        if body[sid_start..sid_start + sid_len] != self.legacy_session_id[..] {
            return Err("TLS : écho de session TLS 1.3 invalide".to_string());
        }
        let Some((group, share)) = key_share else {
            return Err("TLS : extension key_share manquante".to_string());
        };
        if group != GROUP_X25519 {
            return Err("TLS : groupe key_share non pris en charge".to_string());
        }
        if share.len() != 32 {
            return Err("TLS : clé publique key_share invalide".to_string());
        }
        let mut server_pub = [0u8; 32];
        server_pub.copy_from_slice(&share);
        if server_pub.iter().all(|&b| b == 0) {
            return Err("TLS : clé publique key_share invalide".to_string());
        }
        let shared = x25519_shared(&self.private_key, &server_pub)
            .ok_or_else(|| "TLS : échange de clés X25519 invalide".to_string())?;

        self.version = Some(TlsVersion::Tls13);
        // No-PSK key schedule (RFC 8446 section 7.1).
        let zeros = [0u8; 32];
        let empty_hash = Sha256::digest(b"");
        let early = hkdf_extract(&zeros, &zeros);
        let derived = tls13_derive_secret(&early, b"derived", &empty_hash);
        let hs_secret = hkdf_extract(&derived, &shared);
        let th = Sha256::digest(&self.transcript);
        let c_hs = tls13_derive_secret(&hs_secret, b"c hs traffic", &th);
        let s_hs = tls13_derive_secret(&hs_secret, b"s hs traffic", &th);
        self.t13_handshake_secret = hs_secret;
        hkdf_expand_label(&c_hs, b"finished", &[], &mut self.t13_client_finished_key);
        hkdf_expand_label(&s_hs, b"finished", &[], &mut self.t13_server_finished_key);
        let (c_key, c_iv) = tls13_traffic_keys(&c_hs);
        let (s_key, s_iv) = tls13_traffic_keys(&s_hs);
        self.t13_read_cipher = Some(Aes128Gcm::new(&s_key));
        self.t13_read_iv = s_iv;
        self.t13_read_seq = 0;
        self.t13_read_ready = true;
        self.t13_write_cipher = Some(Aes128Gcm::new(&c_key));
        self.t13_write_iv = c_iv;
        self.t13_write_seq = 0;
        Ok(())
    }

    fn on_encrypted_extensions(&mut self, body: &[u8]) -> Result<(), String> {
        if body.len() < 2 {
            return Err("TLS : EncryptedExtensions tronqué".to_string());
        }
        let ext_len = u16::from_be_bytes([body[0], body[1]]) as usize;
        if body.len() != 2 + ext_len {
            return Err("TLS : EncryptedExtensions invalide".to_string());
        }
        let mut pos = 2usize;
        let end = body.len();
        while pos < end {
            if pos + 4 > end {
                return Err("TLS : extension EncryptedExtensions invalide".to_string());
            }
            let etype = u16::from_be_bytes([body[pos], body[pos + 1]]);
            let elen = u16::from_be_bytes([body[pos + 2], body[pos + 3]]) as usize;
            pos += 4;
            if pos + elen > end {
                return Err("TLS : extension EncryptedExtensions invalide".to_string());
            }
            match etype {
                // server_name acknowledgement (always empty).
                0x0000 => {
                    if elen != 0 {
                        return Err("TLS : extension server_name invalide".to_string());
                    }
                }
                // supported_groups may be echoed by servers to advertise the
                // groups they accept for post-handshake authentication
                // (RFC 8446 section 4.2.7). Some servers (for example
                // www.microsoft.com) send it; validate the vector shape.
                0x000a => {
                    let data = &body[pos..pos + elen];
                    if data.len() < 2 {
                        return Err("TLS : extension supported_groups invalide".to_string());
                    }
                    let list_len = u16::from_be_bytes([data[0], data[1]]) as usize;
                    if list_len == 0 || list_len % 2 != 0 || list_len + 2 != data.len() {
                        return Err("TLS : extension supported_groups invalide".to_string());
                    }
                }
                _ => {
                    return Err(format!(
                        "TLS : extension EncryptedExtensions non prise en charge (0x{:04x})",
                        etype
                    ))
                }
            }
            pos += elen;
        }
        Ok(())
    }

    fn on_certificate_tls13(&mut self, body: &[u8]) -> Result<(), String> {
        if body.len() < 4 {
            return Err("TLS : message Certificate tronqué".to_string());
        }
        let ctx_len = body[0] as usize;
        let mut pos = 1usize;
        if pos + ctx_len + 3 > body.len() {
            return Err("TLS : message Certificate tronqué".to_string());
        }
        if ctx_len != 0 {
            return Err("TLS : contexte de certificat serveur inattendu".to_string());
        }
        pos += ctx_len;
        let list_len = u24_be(body, pos);
        pos += 3;
        if pos + list_len != body.len() {
            return Err("TLS : message Certificate invalide".to_string());
        }
        let mut chain: Vec<Vec<u8>> = Vec::new();
        while pos < body.len() {
            if pos + 3 > body.len() {
                return Err("TLS : message Certificate invalide".to_string());
            }
            let len = u24_be(body, pos);
            pos += 3;
            if len == 0 || len > MAX_CERT_BYTES || pos + len > body.len() {
                return Err("TLS : certificat serveur invalide".to_string());
            }
            chain.push(body[pos..pos + len].to_vec());
            pos += len;
            if pos + 2 > body.len() {
                return Err("TLS : message Certificate invalide".to_string());
            }
            let ext_len = u16::from_be_bytes([body[pos], body[pos + 1]]) as usize;
            pos += 2;
            if pos + ext_len > body.len() {
                return Err("TLS : extensions de certificat invalides".to_string());
            }
            pos += ext_len;
            if chain.len() > MAX_CHAIN_CERTS {
                return Err("TLS : chaîne de certificats trop longue".to_string());
            }
        }
        if chain.is_empty() {
            return Err("TLS : aucun certificat serveur".to_string());
        }
        self.verify_server_chain(&chain)
    }

    fn on_certificate_verify(&mut self, body: &[u8]) -> Result<(), String> {
        if body.len() < 4 {
            return Err("TLS : CertificateVerify tronqué".to_string());
        }
        let scheme = u16::from_be_bytes([body[0], body[1]]);
        let sig_len = u16::from_be_bytes([body[2], body[3]]) as usize;
        if sig_len == 0 || body.len() != 4 + sig_len {
            return Err("TLS : CertificateVerify invalide".to_string());
        }
        let sig = &body[4..];
        let leaf = self
            .leaf
            .as_ref()
            .ok_or_else(|| "TLS : certificat serveur manquant".to_string())?;
        let transcript_hash = Sha256::digest(&self.transcript);
        let mut content = Vec::with_capacity(64 + 33 + 1 + 32);
        content.extend_from_slice(&[0x20u8; 64]);
        content.extend_from_slice(b"TLS 1.3, server CertificateVerify");
        content.push(0x00);
        content.extend_from_slice(&transcript_hash);
        let ok = match scheme {
            0x0804 => verify_pss(&leaf.rsa_n, &leaf.rsa_e, HashAlg::Sha256, &content, sig),
            0x0805 => verify_pss(&leaf.rsa_n, &leaf.rsa_e, HashAlg::Sha384, &content, sig),
            0x0806 => verify_pss(&leaf.rsa_n, &leaf.rsa_e, HashAlg::Sha512, &content, sig),
            _ => {
                return Err(format!(
                    "TLS : algorithme de signature du serveur non pris en charge (0x{:04x})",
                    scheme
                ))
            }
        };
        if !ok {
            return Err("TLS : signature CertificateVerify invalide".to_string());
        }
        Ok(())
    }

    fn on_server_finished_tls13(&mut self, msg: &[u8], body: &[u8]) -> Result<(), String> {
        if !self.t13_got_cert || !self.t13_got_cv || self.t13_sent_finished {
            return Err("TLS : Finished inattendu".to_string());
        }
        if body.len() != 32 {
            return Err("TLS : Finished invalide".to_string());
        }
        let transcript_hash = Sha256::digest(&self.transcript);
        let expected = tls13_verify_data(&self.t13_server_finished_key, &transcript_hash);
        if !ct_eq(body, &expected) {
            return Err("TLS : vérification du serveur échouée (Finished)".to_string());
        }
        self.transcript.extend_from_slice(msg);
        let th_sf = Sha256::digest(&self.transcript);

        // Derive the master secret and application traffic secrets.
        let empty_hash = Sha256::digest(b"");
        let derived = tls13_derive_secret(&self.t13_handshake_secret, b"derived", &empty_hash);
        let zeros = [0u8; 32];
        let master = hkdf_extract(&derived, &zeros);
        let c_ap = tls13_derive_secret(&master, b"c ap traffic", &th_sf);
        let s_ap = tls13_derive_secret(&master, b"s ap traffic", &th_sf);
        let (s_key, s_iv) = tls13_traffic_keys(&s_ap);
        let (c_key, c_iv) = tls13_traffic_keys(&c_ap);
        self.t13_read_cipher = Some(Aes128Gcm::new(&s_key));
        self.t13_read_iv = s_iv;
        self.t13_read_seq = 0;
        self.t13_read_ready = true;

        // Client Finished is encrypted with the client handshake traffic keys,
        // preceded by a compatibility ChangeCipherSpec.
        let verify = tls13_verify_data(&self.t13_client_finished_key, &th_sf);
        let finished = handshake_message(HS_FINISHED, &verify);
        let ccs = plain_record(CT_CHANGE_CIPHER_SPEC, [0x03, 0x03], &[1]);
        let encrypted = self.encrypt_tls13_record(CT_HANDSHAKE, &finished)?;
        self.t13_write_cipher = Some(Aes128Gcm::new(&c_key));
        self.t13_write_iv = c_iv;
        self.t13_write_seq = 0;
        self.outgoing.extend_from_slice(&ccs);
        self.outgoing.extend_from_slice(&encrypted);
        self.t13_sent_finished = true;
        self.state = TlsState::Established;
        Ok(())
    }

    fn on_certificate(&mut self, body: &[u8]) -> Result<(), String> {
        if body.len() < 3 {
            return Err("TLS : message Certificate tronqué".to_string());
        }
        let list_len = ((body[0] as usize) << 16) | ((body[1] as usize) << 8) | body[2] as usize;
        if list_len + 3 != body.len() {
            return Err("TLS : message Certificate invalide".to_string());
        }
        let mut pos = 3usize;
        let mut chain: Vec<Vec<u8>> = Vec::new();
        while pos < body.len() {
            if pos + 3 > body.len() {
                return Err("TLS : message Certificate invalide".to_string());
            }
            let len = ((body[pos] as usize) << 16)
                | ((body[pos + 1] as usize) << 8)
                | body[pos + 2] as usize;
            pos += 3;
            if len == 0 || len > MAX_CERT_BYTES || pos + len > body.len() {
                return Err("TLS : certificat serveur invalide".to_string());
            }
            chain.push(body[pos..pos + len].to_vec());
            pos += len;
            if chain.len() > MAX_CHAIN_CERTS {
                return Err("TLS : chaîne de certificats trop longue".to_string());
            }
        }
        if chain.is_empty() {
            return Err("TLS : aucun certificat serveur".to_string());
        }
        self.verify_server_chain(&chain)
    }

    /// Validate a server certificate chain against the embedded (or test)
    /// roots and remember the leaf and trust anchor for the handshake.
    fn verify_server_chain(&mut self, chain: &[Vec<u8>]) -> Result<(), String> {
        let custom = self.custom_roots.as_ref();
        let bundle;
        let roots: &[&[u8]] = match custom {
            Some(custom) => {
                bundle = custom.iter().map(|v| v.as_slice()).collect::<Vec<_>>();
                &bundle
            }
            None => {
                bundle = roots::bundle_roots();
                &bundle
            }
        };
        let verified = x509::verify_chain(chain, &self.host, self.now_unix, roots)
            .map_err(|e| format!("HTTPS : {}", e.message()))?;
        let leaf = x509::parse_certificate(&chain[0])
            .map_err(|e| format!("HTTPS : {}", e.message()))?;
        self.leaf = Some(leaf);
        self.verified = Some(verified);
        Ok(())
    }

    fn on_server_key_exchange(&mut self, body: &[u8]) -> Result<(), String> {
        if body.len() < 8 {
            return Err("TLS : ServerKeyExchange tronqué".to_string());
        }
        if body[0] != 3 {
            return Err("TLS : type de courbe ECDHE non pris en charge".to_string());
        }
        let curve = u16::from_be_bytes([body[1], body[2]]);
        if curve != GROUP_X25519 {
            return Err("TLS : courbe ECDHE non prise en charge".to_string());
        }
        let pub_len = body[3] as usize;
        if pub_len != 32 {
            return Err("TLS : clé publique ECDHE invalide".to_string());
        }
        let params_len = 4 + pub_len;
        if body.len() < params_len + 4 {
            return Err("TLS : ServerKeyExchange tronqué".to_string());
        }
        let sig_alg = u16::from_be_bytes([body[params_len], body[params_len + 1]]);
        let sig_len = u16::from_be_bytes([body[params_len + 2], body[params_len + 3]]) as usize;
        if body.len() != params_len + 4 + sig_len || sig_len == 0 {
            return Err("TLS : ServerKeyExchange invalide".to_string());
        }
        let sig = &body[params_len + 4..];

        let leaf = self
            .leaf
            .as_ref()
            .ok_or_else(|| "TLS : certificat serveur manquant".to_string())?;
        let mut signed = Vec::with_capacity(64 + params_len);
        signed.extend_from_slice(&self.client_random);
        signed.extend_from_slice(&self.server_random);
        signed.extend_from_slice(&body[..params_len]);

        let ok = match sig_alg {
            0x0401 => verify_pkcs1v15(&leaf.rsa_n, &leaf.rsa_e, HashAlg::Sha256, &signed, sig),
            0x0501 => verify_pkcs1v15(&leaf.rsa_n, &leaf.rsa_e, HashAlg::Sha384, &signed, sig),
            0x0601 => verify_pkcs1v15(&leaf.rsa_n, &leaf.rsa_e, HashAlg::Sha512, &signed, sig),
            0x0804 => verify_pss(&leaf.rsa_n, &leaf.rsa_e, HashAlg::Sha256, &signed, sig),
            0x0805 => verify_pss(&leaf.rsa_n, &leaf.rsa_e, HashAlg::Sha384, &signed, sig),
            0x0806 => verify_pss(&leaf.rsa_n, &leaf.rsa_e, HashAlg::Sha512, &signed, sig),
            _ => {
                return Err(format!(
                    "TLS : algorithme de signature du serveur non pris en charge (0x{:04x})",
                    sig_alg
                ))
            }
        };
        if !ok {
            return Err("TLS : signature ServerKeyExchange invalide".to_string());
        }

        let mut server_pub = [0u8; 32];
        server_pub.copy_from_slice(&body[4..4 + pub_len]);
        if server_pub.iter().all(|&b| b == 0) {
            return Err("TLS : clé publique ECDHE invalide".to_string());
        }
        self.server_pub = Some(server_pub);
        Ok(())
    }

    fn send_client_flight(&mut self) -> Result<(), String> {
        let server_pub = self
            .server_pub
            .ok_or_else(|| "TLS : clé éphémère du serveur manquante".to_string())?;
        let shared = x25519_shared(&self.private_key, &server_pub)
            .ok_or_else(|| "TLS : échange de clés ECDHE invalide".to_string())?;

        let mut flight = Vec::new();
        if self.cert_requested {
            let empty_cert = handshake_message(HS_CERTIFICATE, &[0, 0, 0]);
            self.transcript.extend_from_slice(&empty_cert);
            flight.extend_from_slice(&plain_record(CT_HANDSHAKE, [0x03, 0x03], &empty_cert));
        }

        let mut cke_body = Vec::with_capacity(33);
        cke_body.push(32);
        cke_body.extend_from_slice(&self.client_pub);
        let cke = handshake_message(HS_CLIENT_KEY_EXCHANGE, &cke_body);
        self.transcript.extend_from_slice(&cke);
        flight.extend_from_slice(&plain_record(CT_HANDSHAKE, [0x03, 0x03], &cke));

        let mut master = [0u8; 48];
        if self.use_ems {
            let session_hash = Sha256::digest(&self.transcript);
            tls12_prf(&shared, b"extended master secret", &session_hash, &mut master);
        } else {
            let mut seed = [0u8; 64];
            seed[..32].copy_from_slice(&self.client_random);
            seed[32..].copy_from_slice(&self.server_random);
            tls12_prf(&shared, b"master secret", &seed, &mut master);
        }
        self.master_secret = master;

        let mut key_seed = [0u8; 64];
        key_seed[..32].copy_from_slice(&self.server_random);
        key_seed[32..].copy_from_slice(&self.client_random);
        let mut key_block = [0u8; 40];
        tls12_prf(&master, b"key expansion", &key_seed, &mut key_block);
        let mut client_key = [0u8; 16];
        let mut server_key = [0u8; 16];
        client_key.copy_from_slice(&key_block[0..16]);
        server_key.copy_from_slice(&key_block[16..32]);
        self.write_iv.copy_from_slice(&key_block[32..36]);
        self.read_iv.copy_from_slice(&key_block[36..40]);
        self.write_cipher = Some(Aes128Gcm::new(&client_key));
        self.read_cipher = Some(Aes128Gcm::new(&server_key));
        self.write_seq = 0;
        self.read_seq = 0;

        let transcript_hash = Sha256::digest(&self.transcript);
        let mut verify = [0u8; 12];
        tls12_prf(&master, b"client finished", &transcript_hash, &mut verify);
        let finished = handshake_message(HS_FINISHED, &verify);
        self.transcript.extend_from_slice(&finished);

        flight.extend_from_slice(&plain_record(CT_CHANGE_CIPHER_SPEC, [0x03, 0x03], &[1]));
        let encrypted = self.encrypt_record(CT_HANDSHAKE, &finished)?;
        flight.extend_from_slice(&encrypted);
        self.sent_client_flight = true;
        self.outgoing.extend_from_slice(&flight);
        Ok(())
    }

    fn encrypt_record(&mut self, ctype: u8, plaintext: &[u8]) -> Result<Vec<u8>, String> {
        let cipher = self
            .write_cipher
            .as_ref()
            .ok_or_else(|| "TLS : chiffrement non initialisé".to_string())?;
        let seq = self.write_seq;
        let mut nonce = [0u8; 12];
        nonce[0..4].copy_from_slice(&self.write_iv);
        nonce[4..12].copy_from_slice(&seq.to_be_bytes());
        let mut aad = [0u8; 13];
        aad[0..8].copy_from_slice(&seq.to_be_bytes());
        aad[8] = ctype;
        aad[9] = 0x03;
        aad[10] = 0x03;
        aad[11..13].copy_from_slice(&(plaintext.len() as u16).to_be_bytes());
        let sealed = cipher.encrypt(&nonce, &aad, plaintext);
        self.write_seq = seq.wrapping_add(1);
        let payload_len = 8 + sealed.len();
        let mut rec = Vec::with_capacity(5 + payload_len);
        rec.push(ctype);
        rec.extend_from_slice(&[0x03, 0x03]);
        rec.extend_from_slice(&(payload_len as u16).to_be_bytes());
        rec.extend_from_slice(&seq.to_be_bytes());
        rec.extend_from_slice(&sealed);
        Ok(rec)
    }

    /// TLS 1.3 record encryption: TLSCiphertext with outer type
    /// `application_data`, nonce = iv XOR sequence number and the inner
    /// plaintext = content || content_type (RFC 8446 section 5.2).
    fn encrypt_tls13_record(&mut self, inner_type: u8, content: &[u8]) -> Result<Vec<u8>, String> {
        let cipher = self
            .t13_write_cipher
            .as_ref()
            .ok_or_else(|| "TLS : chiffrement non initialisé".to_string())?;
        let seq = self.t13_write_seq;
        let mut nonce = self.t13_write_iv;
        let seq_bytes = seq.to_be_bytes();
        for i in 0..8 {
            nonce[4 + i] ^= seq_bytes[i];
        }
        let mut inner = Vec::with_capacity(content.len() + 1);
        inner.extend_from_slice(content);
        inner.push(inner_type);
        let ct_len = inner.len() + 16;
        if ct_len > MAX_RECORD_LEN {
            return Err("TLS : enregistrement trop grand".to_string());
        }
        let mut aad = [0u8; 5];
        aad[0] = CT_APPLICATION_DATA;
        aad[1] = 0x03;
        aad[2] = 0x03;
        aad[3..5].copy_from_slice(&(ct_len as u16).to_be_bytes());
        let sealed = cipher.encrypt(&nonce, &aad, &inner);
        self.t13_write_seq = seq.wrapping_add(1);
        let mut rec = Vec::with_capacity(5 + sealed.len());
        rec.extend_from_slice(&aad);
        rec.extend_from_slice(&sealed);
        Ok(rec)
    }
}

/// Derive the AES-128-GCM key and 12-byte IV from a TLS 1.3 traffic secret.
fn tls13_traffic_keys(secret: &[u8]) -> ([u8; 16], [u8; 12]) {
    let mut key = [0u8; 16];
    let mut iv = [0u8; 12];
    hkdf_expand_label(secret, b"key", &[], &mut key);
    hkdf_expand_label(secret, b"iv", &[], &mut iv);
    (key, iv)
}

fn u24_be(data: &[u8], pos: usize) -> usize {
    ((data[pos] as usize) << 16) | ((data[pos + 1] as usize) << 8) | data[pos + 2] as usize
}

fn push_ext(out: &mut Vec<u8>, ext_type: u16, data: &[u8]) {
    out.extend_from_slice(&ext_type.to_be_bytes());
    out.extend_from_slice(&(data.len() as u16).to_be_bytes());
    out.extend_from_slice(data);
}

fn handshake_message(ty: u8, body: &[u8]) -> Vec<u8> {
    let mut out = Vec::with_capacity(4 + body.len());
    out.push(ty);
    out.push((body.len() >> 16) as u8);
    out.push((body.len() >> 8) as u8);
    out.push(body.len() as u8);
    out.extend_from_slice(body);
    out
}

fn plain_record(ctype: u8, version: [u8; 2], payload: &[u8]) -> Vec<u8> {
    let mut out = Vec::with_capacity(5 + payload.len());
    out.push(ctype);
    out.extend_from_slice(&version);
    out.extend_from_slice(&(payload.len() as u16).to_be_bytes());
    out.extend_from_slice(payload);
    out
}

#[cfg(test)]
mod tests;
