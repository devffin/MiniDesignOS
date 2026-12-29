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
use minidesignos::util::TextBuf;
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
    assert!(parse_url("https://example.com").is_err());
    let page = parse_html_document("<html><head><title>Test</title></head><body><h1>Titre</h1><p>Bonjour</p></body></html>");
    assert_eq!(page.title, "Test");
    assert!(page.blocks.len() >= 2);
    checks += 1;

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
