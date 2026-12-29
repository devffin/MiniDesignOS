use super::*;

const TEST_NOW: u64 = 1_798_545_600; // 2026-12-29 12:00:00 UTC
const ROOT: &[u8] = include_bytes!("testdata/tls_test_root.der");

fn entropy() -> [u8; 64] {
    let mut e = [0u8; 64];
    for (i, b) in e.iter_mut().enumerate() {
        *b = i as u8;
    }
    e
}

fn roots() -> Vec<Vec<u8>> {
    alloc::vec![ROOT.to_vec()]
}

fn run_vector(name_server: &[u8], name_client: &[u8], name_hello: &[u8], name_http: &[u8]) -> TlsClient {
    let mut client = TlsClient::new();
    client.start_with_roots("tls.test", false, TEST_NOW, &entropy(), &roots());
    assert_eq!(client.state(), TlsState::Handshaking);
    assert_eq!(client.take_outgoing(), name_hello);

    // Feed the server flight in awkward chunks to exercise TCP/record
    // reassembly (headers, record lengths, handshake messages).
    for chunk in name_server.chunks(7) {
        client.feed_tcp(chunk);
    }
    assert!(!client.is_failed(), "handshake failed: {:?}", client.error());
    assert!(client.is_closed(), "expected close_notify to close the session");
    assert_eq!(client.take_outgoing(), name_client);
    assert_eq!(client.take_plaintext(), name_http);
    assert_eq!(client.version(), Some(TlsVersion::Tls12));
    assert_eq!(client.profile(), TLS12_PROFILE);
    let chain = client.verified_chain().expect("verified chain");
    assert_eq!(chain.leaf_cn, "tls.test");
    assert_eq!(chain.issuer_cn, "MiniDesignOS Test Root");
    assert_eq!(chain.anchor_cn, "MiniDesignOS Test Root");
    client
}

fn run_tls13_vector() -> TlsClient {
    let server = include_bytes!("testdata/tls13_server.bin");
    let client_flight = include_bytes!("testdata/tls13_client.bin");
    let hello = include_bytes!("testdata/tls13_hello.bin");
    let http = include_bytes!("testdata/tls13_http.bin");
    let client_app = include_bytes!("testdata/tls13_client_app.bin");

    let mut client = TlsClient::new();
    client.start_with_roots("tls.test", false, TEST_NOW, &entropy(), &roots());
    assert_eq!(client.state(), TlsState::Handshaking);
    assert_eq!(client.take_outgoing(), hello);

    // Leave out the trailing encrypted close_notify (24 bytes) so the session
    // is still established when we queue the HTTP request.
    let without_close = &server[..server.len() - 24];
    for chunk in without_close.chunks(7) {
        client.feed_tcp(chunk);
    }
    assert!(!client.is_failed(), "handshake failed: {:?}", client.error());
    assert!(client.is_established(), "state={:?} err={:?}", client.state(), client.error());
    assert_eq!(client.version(), Some(TlsVersion::Tls13));
    assert_eq!(client.profile(), TLS13_PROFILE);
    assert_eq!(client.take_outgoing(), client_flight);
    assert_eq!(client.take_plaintext(), http);
    let chain = client.verified_chain().expect("verified chain");
    assert_eq!(chain.leaf_cn, "tls.test");
    assert_eq!(chain.anchor_cn, "MiniDesignOS Test Root");
    assert_eq!(client.queue_application(b"GET / HTTP/1.0\r\n\r\n"), Ok(()));
    assert_eq!(client.take_outgoing(), client_app);
    // Feeding the encrypted close_notify closes the session cleanly.
    client.feed_tcp(&server[server.len() - 24..]);
    assert!(client.is_closed(), "state={:?} err={:?}", client.state(), client.error());
    client
}

#[test]
fn full_tls13_handshake_vector() {
    run_tls13_vector();
}

#[test]
fn tls13_rejects_unexpected_cipher_suite_in_server_hello() {
    let mut server = include_bytes!("testdata/tls13_server.bin").to_vec();
    // Cipher suite in ServerHello: record(5) + handshake(4) + legacy_version(2)
    // + random(32) + session_id_len(1) + session_id(32) = offset 76.
    assert_eq!(&server[76..78], &[0x13, 0x01]);
    server[76..78].copy_from_slice(&[0xc0, 0x2f]);
    let mut client = TlsClient::new();
    client.start_with_roots("tls.test", false, TEST_NOW, &entropy(), &roots());
    client.take_outgoing();
    client.feed_tcp(&server);
    assert!(client.is_failed());
    assert!(
        client.error().unwrap().contains("suite cryptographique"),
        "unexpected error: {:?}",
        client.error()
    );
}

#[test]
fn tls13_encrypted_extensions_accepts_supported_groups_and_rejects_unknown() {
    // Exact layout sent by www.microsoft.com: empty server_name followed by
    // supported_groups (X25519MLKEM768, X25519, P-256).
    let microsoft_ee = [
        0x00, 0x10, 0x00, 0x00, 0x00, 0x00, 0x00, 0x0a, 0x00, 0x08, 0x00, 0x06, 0x11, 0xec,
        0x00, 0x1d, 0x00, 0x17,
    ];
    let mut client = TlsClient::new();
    assert_eq!(client.on_encrypted_extensions(&microsoft_ee), Ok(()));

    // Malformed supported_groups vector.
    let bad_groups = [
        0x00, 0x08, 0x00, 0x0a, 0x00, 0x04, 0x00, 0x03, 0x00, 0x1d,
    ];
    assert!(client.on_encrypted_extensions(&bad_groups).is_err());

    // Extension that was not offered and is not allowed in EE.
    let alpn = [0x00, 0x06, 0x00, 0x10, 0x00, 0x02, 0x00, 0x00];
    let err = client.on_encrypted_extensions(&alpn).unwrap_err();
    assert!(err.contains("non prise en charge"), "err={err}");
}

#[test]
fn tls13_tampered_application_record_fails_authentication() {
    let mut server = include_bytes!("testdata/tls13_server.bin").to_vec();
    // Flip a bit in the last byte of the first post-handshake application
    // record (the first type-23 record after the server's encrypted handshake
    // record). The handshake record is also type 23, so skip the one carrying
    // the encrypted flight (whose ciphertext is longer than 200 bytes).
    let mut pos = 0usize;
    let mut target = None;
    while pos + 5 <= server.len() {
        let ctype = server[pos];
        let len = u16::from_be_bytes([server[pos + 3], server[pos + 4]]) as usize;
        if ctype == CT_APPLICATION_DATA && len < 200 && target.is_none() {
            target = Some(pos + 5 + len - 1);
        }
        pos += 5 + len;
    }
    let idx = target.expect("application record");
    server[idx] ^= 0x01;
    let mut client = TlsClient::new();
    client.start_with_roots("tls.test", false, TEST_NOW, &entropy(), &roots());
    client.take_outgoing();
    client.feed_tcp(&server);
    assert!(client.is_failed());
    assert!(client.error().unwrap().contains("déchiffrement"), "err={:?}", client.error());
}

#[test]
fn full_handshake_vector_without_ems() {
    let server = include_bytes!("testdata/tls_plain_server.bin");
    let client = include_bytes!("testdata/tls_plain_client.bin");
    let hello = include_bytes!("testdata/tls_plain_hello.bin");
    let http = include_bytes!("testdata/tls_plain_http.bin");
    run_vector(server, client, hello, http);
}

#[test]
fn full_handshake_vector_with_ems() {
    let server = include_bytes!("testdata/tls_ems_server.bin");
    let client = include_bytes!("testdata/tls_ems_client.bin");
    let hello = include_bytes!("testdata/tls_ems_hello.bin");
    let http = include_bytes!("testdata/tls_ems_http.bin");
    run_vector(server, client, hello, http);
}

#[test]
fn full_handshake_vector_with_pss_signature() {
    let server = include_bytes!("testdata/tls_pss_server.bin");
    let client = include_bytes!("testdata/tls_pss_client.bin");
    let hello = include_bytes!("testdata/tls_pss_hello.bin");
    let http = include_bytes!("testdata/tls_pss_http.bin");
    run_vector(server, client, hello, http);
}

#[test]
fn ecdsa_certificate_is_rejected_with_specific_message() {
    let mut client = TlsClient::new();
    client.start_with_roots("ecdsa.test", false, TEST_NOW, &entropy(), &roots());
    client.take_outgoing();
    client.feed_tcp(include_bytes!("testdata/tls_ecdsa_server.bin"));
    assert!(client.is_failed());
    assert!(
        client.error().unwrap().contains("ECDSA"),
        "unexpected error: {:?}",
        client.error()
    );
}

#[test]
fn client_hello_has_sni_cipher_and_signature_algorithms() {
    let mut client = TlsClient::new();
    client.start_with_roots("tls.test", false, TEST_NOW, &entropy(), &roots());
    let hello = client.take_outgoing();
    assert_eq!(&hello[..5], &[22, 3, 1, 0, hello.len() as u8 - 5]);
    let body = &hello[5..];
    // Handshake type ClientHello.
    assert_eq!(body[0], 1);
    // TLS 1.3 (0x1301) and TLS 1.2 (0xC02F) cipher suites, the six RSA
    // signature algorithms, supported_versions, an X25519 key share and the
    // TLS 1.2 extensions are present.
    let find = |needle: &[u8]| body.windows(needle.len()).any(|w| w == needle);
    assert!(find(&[0x03, 0x03]));
    assert!(find(&[0x00, 0x04, 0x13, 0x01, 0xc0, 0x2f]));
    assert!(find(b"tls.test"));
    assert!(find(&[0x04, 0x01, 0x05, 0x01, 0x06, 0x01, 0x08, 0x04, 0x08, 0x05, 0x08, 0x06]));
    assert!(find(&[0x00, 0x2b, 0x00, 0x05, 0x04, 0x03, 0x04, 0x03, 0x03]));
    assert!(find(&[0x00, 0x33, 0x00, 0x26, 0x00, 0x24, 0x00, 0x1d, 0x00, 0x20]));
    assert!(find(&[0xff, 0x01]));
}

#[test]
fn established_session_can_queue_encrypted_application_data() {
    let mut client = TlsClient::new();
    client.start_with_roots("tls.test", false, TEST_NOW, &entropy(), &roots());
    let hello = include_bytes!("testdata/tls_plain_hello.bin");
    assert_eq!(client.take_outgoing(), hello);
    let server = include_bytes!("testdata/tls_plain_server.bin");
    let client_flight = include_bytes!("testdata/tls_plain_client.bin");
    let http = include_bytes!("testdata/tls_plain_http.bin");
    // The last record is an encrypted close_notify (5 header + 8 nonce + 2 + 16 tag = 31 bytes).
    let without_close = &server[..server.len() - 31];
    client.feed_tcp(without_close);
    assert!(client.is_established(), "state={:?} err={:?}", client.state(), client.error());
    assert_eq!(client.take_outgoing(), client_flight);
    assert_eq!(client.take_plaintext(), http);
    assert_eq!(client.queue_application(b"GET / HTTP/1.0\r\n\r\n"), Ok(()));
    let out = client.take_outgoing();
    // Encrypted application record: type 23, version 0x0303, explicit nonce + ciphertext + tag.
    assert_eq!(out[0], CT_APPLICATION_DATA);
    assert_eq!(&out[1..3], &[0x03, 0x03]);
    let len = u16::from_be_bytes([out[3], out[4]]) as usize;
    assert_eq!(len, 8 + 18 + 16);
    assert_eq!(out.len(), 5 + len);
    // Feeding the close_notify afterwards closes the session cleanly.
    client.feed_tcp(&server[server.len() - 31..]);
    assert!(client.is_closed());
}

#[test]
fn rejects_wrong_hostname_unknown_root_and_expired_certificate() {
    let server = include_bytes!("testdata/tls_plain_server.bin");

    let mut wrong_host = TlsClient::new();
    wrong_host.start_with_roots("other.test", false, TEST_NOW, &entropy(), &roots());
    wrong_host.take_outgoing();
    wrong_host.feed_tcp(server);
    assert!(wrong_host.is_failed());
    assert!(wrong_host.error().unwrap().contains("nom du serveur"));

    let mut no_root = TlsClient::new();
    no_root.start_with_roots("tls.test", false, TEST_NOW, &entropy(), &[]);
    no_root.take_outgoing();
    no_root.feed_tcp(server);
    assert!(no_root.is_failed());
    assert!(no_root.error().unwrap().contains("Autorité de certification inconnue"));

    let mut expired = TlsClient::new();
    // Test certificate is valid until 2035 (unix ~2051222400).
    expired.start_with_roots("tls.test", false, 2_200_000_000, &entropy(), &roots());
    expired.take_outgoing();
    expired.feed_tcp(server);
    assert!(expired.is_failed());
    assert!(expired.error().unwrap().contains("expiré"));
}

#[test]
fn tampered_application_record_fails_authentication() {
    let mut client = TlsClient::new();
    client.start_with_roots("tls.test", false, TEST_NOW, &entropy(), &roots());
    client.take_outgoing();
    let server = include_bytes!("testdata/tls_plain_server.bin");
    let mut tampered = server.to_vec();
    // Flip a bit in the last byte of the first application data record
    // (find it by looking for a type-23 record after the handshake).
    let mut pos = 0usize;
    let mut target = None;
    while pos + 5 <= tampered.len() {
        let ctype = tampered[pos];
        let len = u16::from_be_bytes([tampered[pos + 3], tampered[pos + 4]]) as usize;
        if ctype == CT_APPLICATION_DATA && target.is_none() {
            target = Some(pos + 5 + len - 1);
        }
        pos += 5 + len;
    }
    let idx = target.expect("application record");
    tampered[idx] ^= 0x01;
    client.feed_tcp(&tampered);
    assert!(client.is_failed());
    assert!(client.error().unwrap().contains("déchiffrement"));
}
