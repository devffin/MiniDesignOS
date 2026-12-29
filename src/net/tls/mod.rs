//! Minimal TLS 1.2 client used for `https://` requests.
//!
//! Supported profile: TLS 1.2 with `TLS_ECDHE_RSA_WITH_AES_128_GCM_SHA256`
//! (0xC02F), X25519 ephemeral key exchange, RSA server certificates validated
//! against the embedded root store, RSA PKCS#1 v1.5 / RSA-PSS handshake
//! signatures, extended master secret (RFC 7627) and AES-128-GCM records with
//! SHA-256 PRF. No resumption, renegotiation or client certificates.

pub mod roots;
pub mod x509;

use alloc::format;
use alloc::string::{String, ToString};
use alloc::vec::Vec;

use super::crypto::aes_gcm::Aes128Gcm;
use super::crypto::rsa::{verify_pkcs1v15, verify_pss, HashAlg};
use super::crypto::sha2::Sha256;
use super::crypto::x25519::{x25519_public, x25519_shared};
use super::crypto::{ct_eq, tls12_prf};
use x509::CertInfo;

/// Human-readable description of the negotiated parameters.
pub const TLS_PROFILE: &str = "TLS 1.2 · ECDHE-RSA-AES128-GCM-SHA256 · X25519";

const CIPHER_ECDHE_RSA_AES128_GCM_SHA256: u16 = 0xc02f;
const GROUP_X25519: u16 = 0x001d;

const CT_CHANGE_CIPHER_SPEC: u8 = 20;
const CT_ALERT: u8 = 21;
const CT_HANDSHAKE: u8 = 22;
const CT_APPLICATION_DATA: u8 = 23;

const HS_CLIENT_HELLO: u8 = 1;
const HS_SERVER_HELLO: u8 = 2;
const HS_NEW_SESSION_TICKET: u8 = 4;
const HS_CERTIFICATE: u8 = 11;
const HS_SERVER_KEY_EXCHANGE: u8 = 12;
const HS_CERTIFICATE_REQUEST: u8 = 13;
const HS_SERVER_HELLO_DONE: u8 = 14;
const HS_CLIENT_KEY_EXCHANGE: u8 = 16;
const HS_FINISHED: u8 = 20;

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

/// Portable TLS 1.2 client session driven by raw TCP bytes.
pub struct TlsClient {
    state: TlsState,
    host: String,
    is_ip: bool,
    now_unix: u64,
    client_random: [u8; 32],
    server_random: [u8; 32],
    private_key: [u8; 32],
    client_pub: [u8; 32],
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
    read_cipher: Option<Aes128Gcm>,
    read_iv: [u8; 4],
    read_seq: u64,
    read_encrypted: bool,
    write_cipher: Option<Aes128Gcm>,
    write_iv: [u8; 4],
    write_seq: u64,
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
            error: None,
            custom_roots: None,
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
            self.process_record(ctype, payload);
        }
    }

    /// Encrypt application data records (queued into the outgoing buffer).
    pub fn queue_application(&mut self, data: &[u8]) -> Result<(), String> {
        if self.state != TlsState::Established {
            return Err("TLS : connexion non établie".to_string());
        }
        for chunk in data.chunks(16384) {
            let rec = self.encrypt_record(CT_APPLICATION_DATA, chunk)?;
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
        let mut body = Vec::with_capacity(96);
        body.extend_from_slice(&[0x03, 0x03]);
        body.extend_from_slice(&self.client_random);
        body.push(0); // no session id
        body.extend_from_slice(&[0x00, 0x02]);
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
        // extended_master_secret (RFC 7627)
        push_ext(&mut exts, 0x0017, &[]);
        // renegotiation_info (empty, secure renegotiation)
        push_ext(&mut exts, 0xff01, &[0x00]);

        body.extend_from_slice(&(exts.len() as u16).to_be_bytes());
        body.extend_from_slice(&exts);
        handshake_message(HS_CLIENT_HELLO, &body)
    }

    fn process_record(&mut self, ctype: u8, payload: &[u8]) {
        if ctype == CT_CHANGE_CIPHER_SPEC {
            if payload != [1] {
                self.fail("TLS : ChangeCipherSpec invalide");
                return;
            }
            if self.read_encrypted || self.read_cipher.is_none() {
                self.fail("TLS : ChangeCipherSpec inattendu");
                return;
            }
            self.read_encrypted = true;
            self.read_seq = 0;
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

        match ctype {
            CT_HANDSHAKE => {
                self.hs_in.extend_from_slice(&plain);
                self.process_handshake();
            }
            CT_APPLICATION_DATA => {
                if self.state != TlsState::Established || !self.read_encrypted {
                    self.fail("TLS : données applicatives avant la fin de la poignée de main");
                    return;
                }
                if self.plaintext.len() + plain.len() > MAX_TLS_PLAINTEXT {
                    self.fail("TLS : réponse trop volumineuse");
                    return;
                }
                self.plaintext.extend_from_slice(&plain);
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
                HS_CERTIFICATE => {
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
                HS_SERVER_KEY_EXCHANGE => {
                    if !self.got_server_hello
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
                    if !self.got_server_hello || self.sent_client_flight {
                        self.fail("TLS : CertificateRequest inattendu");
                        return;
                    }
                    self.transcript.extend_from_slice(&msg);
                    self.cert_requested = true;
                }
                HS_SERVER_HELLO_DONE => {
                    if !self.got_server_hello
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
                    if !self.sent_client_flight || !self.read_encrypted || self.got_server_finished {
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
                HS_NEW_SESSION_TICKET => {
                    // We do not offer session tickets; ignore if sent anyway.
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
        let version = u16::from_be_bytes([body[0], body[1]]);
        if version != 0x0303 {
            return Err(format!(
                "TLS : version négociée non prise en charge (0x{:04x})",
                version
            ));
        }
        self.server_random.copy_from_slice(&body[2..34]);
        let mut pos = 34usize;
        let sid_len = body[pos] as usize;
        pos += 1;
        if body.len() < pos + sid_len + 3 {
            return Err("TLS : ServerHello tronqué".to_string());
        }
        pos += sid_len;
        let cipher = u16::from_be_bytes([body[pos], body[pos + 1]]);
        pos += 2;
        if cipher != CIPHER_ECDHE_RSA_AES128_GCM_SHA256 {
            return Err(format!(
                "TLS : suite cryptographique non prise en charge (0x{:04x})",
                cipher
            ));
        }
        if body[pos] != 0 {
            return Err("TLS : méthode de compression non prise en charge".to_string());
        }
        pos += 1;
        if pos < body.len() {
            if body.len() < pos + 2 {
                return Err("TLS : ServerHello tronqué".to_string());
            }
            let ext_len = u16::from_be_bytes([body[pos], body[pos + 1]]) as usize;
            pos += 2;
            if body.len() < pos + ext_len {
                return Err("TLS : extensions ServerHello tronquées".to_string());
            }
            let end = pos + ext_len;
            while pos + 4 <= end {
                let etype = u16::from_be_bytes([body[pos], body[pos + 1]]);
                let elen = u16::from_be_bytes([body[pos + 2], body[pos + 3]]) as usize;
                pos += 4;
                if pos + elen > end {
                    return Err("TLS : extension ServerHello invalide".to_string());
                }
                if etype == 0x0017 {
                    if elen != 0 {
                        return Err("TLS : extension extended_master_secret invalide".to_string());
                    }
                    self.use_ems = true;
                }
                pos += elen;
            }
        }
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
        let verified = x509::verify_chain(&chain, &self.host, self.now_unix, roots)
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
