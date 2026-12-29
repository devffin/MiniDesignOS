//! In-kernel sanity checks executed on every boot (also asserted by CI).

use crate::arch::port::log_info;
use minidesignos::apps::calculator::{eval_expr, format_fixed, CalculatorApp};
use minidesignos::apps::{AppKind, AppState};
use minidesignos::gfx::canvas::{Canvas, Rect};
use minidesignos::gfx::color::Rgb;
use minidesignos::gfx::font::FontId;
use minidesignos::gfx::theme::{Theme, ThemeMode};
use minidesignos::input::{DecoderState, KeyEvent, KeyCode, Layout, MouseDecoder};
use minidesignos::logging::{format_timestamp, parse_log_level, vector_name, Level};
use minidesignos::net::http::{parse_html_document, parse_url};
use minidesignos::net::{checksum, NetStack};
use minidesignos::util::{format_utc_datetime, TextBuf};
use minidesignos::wm::{Desktop, SystemInfo};
use alloc::vec;

pub fn run() -> usize {
    let mut checks = 0;

    // 1. Baked font atlas: ASCII + French accents.
    assert!(FontId::Body.set().glyph('?').is_some());
    assert!(FontId::Hero.set().glyph('A').is_some());
    checks += 1;

    // 1b. CPUID brand string must be clean printable ASCII (RBX clobber guard).
    let brand = crate::arch::cpu::cpu_brand();
    assert!(!brand.is_empty() && brand.bytes().all(|b| (0x20..0x7f).contains(&b)));
    checks += 1;

    // 2. Fixed-point calculator & expression evaluator.
    assert_eq!(eval_expr("2 + 3 * 4").as_deref(), Some("14"));
    assert_eq!(eval_expr("10 / 4").as_deref(), Some("2.5"));
    assert_eq!(format_fixed(125_000), "12.5");
    let mut calc = CalculatorApp::new();
    for k in ["7", "×", "8", "="] { calc.press(k); }
    assert_eq!(calc.view(Rect::new(0, 0, 300, 400), &Theme::default()).len() > 0, true);
    checks += 2;

    // 3. PS/2 decoders: AZERTY physical positions + mouse packet assembly.
    let mut dec = DecoderState::default();
    assert!(dec.decode(0xe0, Layout::Azerty).is_none());
    let up = dec.decode(0x48, Layout::Azerty).expect("arrow");
    assert_eq!(up.key, KeyCode::Up);
    assert_eq!(dec.decode(0x10, Layout::Azerty).unwrap().typed(Layout::Azerty), Some('a'));
    let mut mdec = MouseDecoder::default();
    assert!(mdec.feed(0x09).is_none());
    assert!(mdec.feed(12).is_none());
    let pkt = mdec.feed(5).expect("mouse packet");
    assert_eq!((pkt.dx, pkt.dy), (12, -5));
    assert!(pkt.buttons.left);
    checks += 1;

    // 3b. Portable network stack: checksums, URL parsing, HTML reader.
    assert_eq!(
        checksum(&[
            0x45, 0x00, 0x00, 0x73, 0x00, 0x00, 0x40, 0x00, 0x40, 0x11, 0x00, 0x00,
            0xc0, 0xa8, 0x00, 0x01, 0xc0, 0xa8, 0x00, 0xc7
        ]),
        0xb861
    );
    let parsed = parse_url("http://example.com/page?x=1").expect("url");
    assert_eq!((parsed.host.as_str(), parsed.port, parsed.path.as_str()), ("example.com", 80, "/page?x=1"));
    assert!(!parsed.tls);
    let secure = parse_url("https://example.com/page?x=1").expect("https url");
    assert_eq!((secure.host.as_str(), secure.port, secure.path.as_str()), ("example.com", 443, "/page?x=1"));
    assert!(secure.tls);
    let page = parse_html_document("<html><head><title>Test</title></head><body><h1>Titre</h1><p>Bonjour</p></body></html>");
    assert_eq!(page.title, "Test");
    assert!(page.blocks.len() >= 2);
    assert!(page.html.is_some());
    // HTML/CSS engine: parse, cascade, box layout and link hit regions.
    let layout = minidesignos::web::render_document(
        "<html><head><style>body{margin:0}.card{width:300px;margin:0 auto;padding:16px;background:#f0e0d0;border-radius:8px}</style></head><body><div class=\"card\"><h1>Titre</h1><p><a href=\"/suite\">Lien</a></p></div></body></html>",
        800,
        600,
    );
    assert!(layout.boxes.iter().any(|b| {
        b.style.background == minidesignos::web::style::Rgba::rgb(0xf0, 0xe0, 0xd0)
            && b.rect.w == 332
            && b.rect.x == (800 - 332) / 2
    }));
    assert!(!layout.links.is_empty());
    let link = layout.links[0].rect;
    assert_eq!(
        minidesignos::web::link_at(&layout, link.x + 2, link.y + 2),
        Some("/suite")
    );
    checks += 1;

    // 3b-bis. JavaScript runtime: inline script, DOM mutation, click event,
    // layout of the mutated DOM and recursion guard stack usage.
    {
        use minidesignos::web::dom::parse_html;
        use minidesignos::web::js::JsRuntime;
        use minidesignos::web::{render_dom, DomStore};
        let dom = DomStore::new(parse_html(
            "<html><body><div id=\"out\">0</div><button id=\"b\" onclick=\"inc()\">+</button>\
             <script>var n = 0; function inc() { n++; document.getElementById('out').textContent = 'Clicks: ' + n; }</script>\
             </body></html>",
        ));
        let mut rt = JsRuntime::new(dom.clone(), "http://localhost/");
        let report = rt.run_document_scripts();
        assert_eq!(report.scripts, 1);
        assert_eq!(report.errors, 0);
        let button = dom.borrow().get_element_by_id("b").expect("button");
        let res = rt.dispatch_event(button, "click", 0, 0);
        assert_eq!(res.invoked, 1);
        assert!(!res.default_prevented);
        let text = dom
            .borrow()
            .get_element_by_id("out")
            .map(|id| dom.borrow().text_content(id))
            .unwrap_or_default();
        assert_eq!(text.as_str(), "Clicks: 1");
        let layout = render_dom(&dom.borrow(), 400, 300);
        assert!(layout.boxes.iter().any(|b| matches!(
            &b.kind,
            minidesignos::web::layout::PaintKind::Text { text, .. } if text == "Clicks:"
        )));
        assert!(rt
            .run_source("function depth(n) { return n <= 0 ? 0 : depth(n - 1) + 1; } var ok = depth(40) === 40;")
            .is_ok());
        assert!(rt
            .run_source("function inf(n) { return inf(n + 1); } inf(0);")
            .is_err());
        checks += 1;
    }

    // 3c. TLS building blocks: SHA-256, X25519, AES-128-GCM and root store.
    {
        use minidesignos::net::crypto::aes_gcm::Aes128Gcm;
        use minidesignos::net::crypto::sha2::Sha256;
        use minidesignos::net::crypto::x25519::x25519_public;
        use minidesignos::net::tls::roots::root_count;

        let digest = Sha256::digest(b"abc");
        let expected = [
            0xba, 0x78, 0x16, 0xbf, 0x8f, 0x01, 0xcf, 0xea, 0x41, 0x41, 0x40, 0xde, 0x5d, 0xae,
            0x22, 0x23, 0xb0, 0x03, 0x61, 0xa3, 0x96, 0x17, 0x7a, 0x9c, 0xb4, 0x10, 0xff, 0x61,
            0xf2, 0x00, 0x15, 0xad,
        ];
        assert_eq!(digest, expected);

        let scalar = [
            0x77, 0x07, 0x6d, 0x0a, 0x73, 0x18, 0xa5, 0x7d, 0x3c, 0x16, 0xc1, 0x72, 0x51, 0xb2,
            0x66, 0x45, 0xdf, 0x4c, 0x2f, 0x87, 0xeb, 0xc0, 0x99, 0x2a, 0xb1, 0x77, 0xfb, 0xa5,
            0x1d, 0xb9, 0x2c, 0x2a,
        ];
        let public = x25519_public(&scalar);
        let expected_pub = [
            0x85, 0x20, 0xf0, 0x09, 0x89, 0x30, 0xa7, 0x54, 0x74, 0x8b, 0x7d, 0xdc, 0xb4, 0x3e,
            0xf7, 0x5a, 0x0d, 0xbf, 0x3a, 0x0d, 0x26, 0x38, 0x1a, 0xf4, 0xeb, 0xa4, 0xa9, 0x8e,
            0xaa, 0x9b, 0x4e, 0x6a,
        ];
        assert_eq!(public, expected_pub);

        let cipher = Aes128Gcm::new(&[0x11; 16]);
        let sealed = cipher.encrypt(&[0x22; 12], b"aad", b"selftest");
        assert_eq!(
            cipher.decrypt(&[0x22; 12], b"aad", &sealed).as_deref(),
            Some(&b"selftest"[..])
        );
        assert!(cipher.decrypt(&[0x22; 12], b"aad", &sealed[..sealed.len() - 1]).is_none());

        assert!(root_count() >= 80, "embedded root store is incomplete");
        checks += 1;
    }

    // 3d. NTP packet helpers, TLS 1.3 key schedule and UTC clock formatting.
    {
        use minidesignos::net::crypto::hkdf_extract;
        use minidesignos::net::crypto::sha2::Sha256;
        use minidesignos::net::crypto::{hkdf_expand_label, tls13_derive_secret};
        use minidesignos::net::ntp;

        let ts = ntp::unix_to_ntp(1_798_545_600, 0);
        let req = ntp::build_request(ts);
        assert_eq!(req[0], 0x23);
        assert_eq!(ntp::ntp_to_unix_secs(ts), 1_798_545_600);

        let zeros = [0u8; 32];
        let empty_hash = Sha256::digest(b"");
        let early = hkdf_extract(&zeros, &zeros);
        let derived = tls13_derive_secret(&early, b"derived", &empty_hash);
        assert_ne!(derived, zeros);
        let mut key = [0u8; 16];
        hkdf_expand_label(&derived, b"key", &[], &mut key);
        assert_ne!(key, [0u8; 16]);

        let mut dt = TextBuf::<32>::new();
        assert_eq!(
            format_utc_datetime(1_798_545_600, &mut dt),
            "2026-12-29 12:00:00"
        );
        checks += 1;
    }

    // 3e. Image decoders (PNG + native MDI) and image-aware web layout.
    {
        use minidesignos::image::{base64_decode, decode_with_format, mdi, Image, ImageFormat, ImageMap};
        use minidesignos::web::layout::PaintKind;
        let png = base64_decode(
            b"iVBORw0KGgoAAAANSUhEUgAAABAAAAAQCAYAAAAf8/9hAAAATElEQVR4nO2SMQoAIAwDT+iQsU+yL/dr4iB01E4ODoFycBlCG9AdDUekxCkzXANESsA5M7wur9tSwbWcC6Ii74KoyovZH5E/oh74xAntbj1WLgoAwAAAAABJRU5ErkJggg==",
            1024,
        )
        .expect("data URI base64");
        let (img, fmt) = decode_with_format(&png).expect("PNG decode");
        assert_eq!(fmt, ImageFormat::Png);
        assert_eq!((img.width, img.height), (16, 16));
        assert_eq!(img.pixel(3, 2), [48, 32, 40, 64]);
        let sample = Image::new(2, 1, vec![10, 20, 30, 255, 40, 50, 60, 128]).expect("image");
        let encoded = mdi::encode(&sample, mdi::MdiFormat::Rgba32).expect("MDI encode");
        let (decoded, mdi_fmt) = decode_with_format(&encoded).expect("MDI decode");
        assert_eq!(mdi_fmt, ImageFormat::Mdi);
        assert_eq!(decoded, sample);
        let mut map = ImageMap::new();
        map.insert(
            alloc::string::String::from("http://example.test/a.png"),
            alloc::rc::Rc::new(Image::new(4, 2, vec![255u8; 32]).expect("icon")),
        );
        let layout = minidesignos::web::render_document_with_images(
            "<html><head><style>body{margin:0}</style></head><body><img src=\"/a.png\" width=\"8\"></body></html>",
            200,
            100,
            &map,
            "http://example.test/index.html",
        );
        let b = layout
            .boxes
            .iter()
            .find(|b| matches!(b.kind, PaintKind::Image { .. }))
            .expect("decoded image box");
        assert_eq!((b.rect.w, b.rect.h), (8, 4));
        checks += 1;
    }

    // 4. App view generation for every built-in application.
    let info = SystemInfo::default();
    let theme = Theme::default();
    let net = NetStack::new();
    for kind in AppKind::ALL.iter().copied() {
        let state = AppState::new(kind);
        let widgets = state.view(Rect::new(0, 0, 600, 420), &theme, &info, Layout::Azerty, 0, &net);
        assert!(!widgets.is_empty());
    }
    checks += 1;

    // 5. Window manager: launch, focus, theme, close.
    let mut desktop = Desktop::new(1280, 720, Theme::default(), Layout::Azerty, |_| {});
    let ev = KeyEvent { key: KeyCode::F2, alt: true, ctrl: false, shift: false, altgr: false, pressed: true };
    assert!(desktop.handle_key(ev, &info, 0).is_none());
    assert_eq!(desktop.windows.len(), 1);
    let ev = KeyEvent { key: KeyCode::M, alt: true, ctrl: false, shift: false, altgr: false, pressed: true };
    assert!(desktop.handle_key(ev, &info, 0).is_none());
    assert_eq!(desktop.theme.mode, ThemeMode::Dark);
    checks += 1;

    // 5b. Power options submenu: Alt+Suppr opens it, menuing selects Restart.
    let mut pdesk = Desktop::new(1280, 720, Theme::default(), Layout::Azerty, |_| {});
    let alt = |key| KeyEvent { key, alt: true, ctrl: false, shift: false, altgr: false, pressed: true };
    let plain = |key| KeyEvent { key, alt: false, ctrl: false, shift: false, altgr: false, pressed: true };
    assert!(pdesk.handle_key(alt(KeyCode::Delete), &info, 0).is_none());
    assert!(pdesk.menu_open && pdesk.power_open);
    assert!(pdesk.handle_key(plain(KeyCode::Down), &info, 0).is_none());
    assert_eq!(pdesk.power_cursor, 1);
    assert_eq!(
        pdesk.handle_key(plain(KeyCode::Enter), &info, 0),
        Some(minidesignos::power::PowerAction::Restart)
    );
    assert!(!pdesk.menu_open && !pdesk.power_open);
    checks += 1;

    // 6. Framebuffer software renderer on a small off-screen surface.
    let mut buf = vec![0u32; 64 * 64];
    {
        let mut c = Canvas::new(&mut buf, 64, 64, 64, 16, 8, 0);
        c.vertical_gradient(Rgb::hex(0x101014), Rgb::hex(0x202028));
        c.fill_rounded_rect(4, 4, 56, 56, 12, Rgb::hex(0x2c2c30));
        c.stroke_rounded_rect(4, 4, 56, 56, 12, 1.0, Rgb::hex(0x424247));
        c.draw_logo(32.0, 32.0, 32.0, Rgb::hex(0x0a84ff), Rgb::hex(0xffffff));
        c.draw_text("OS", 8, 20, FontId::Body, Rgb::hex(0xffffff));
    }
    assert_ne!(buf[32 * 64 + 32], 0);
    checks += 1;

    // 7. Heap allocator round-trip.
    {
        let v = vec![0x5au8; 4096];
        assert_eq!(v.len(), 4096);
        assert_eq!(v[4095], 0x5a);
    }
    checks += 1;

    // 8. Serial log helpers: timestamps, levels and exception names.
    let mut ts = TextBuf::<24>::new();
    assert_eq!(format_timestamp(12345, 100, &mut ts), "  123.450");
    assert_eq!(parse_log_level("selftest loglevel=debug"), Some(Level::Debug));
    assert_eq!(vector_name(14), Some("#PF page fault"));
    checks += 1;

    log_info("test", "MINIDESIGNOS_SELFTEST_OK");
    checks
}
