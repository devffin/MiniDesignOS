//! Portable PS/2 scancode set 1 decoder and keyboard layout mapping.

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Layout {
    Azerty,
    Qwerty,
}

impl Layout {
    pub const fn label(self) -> &'static str {
        match self {
            Self::Azerty => "AZERTY",
            Self::Qwerty => "QWERTY",
        }
    }

    pub const fn toggle(self) -> Self {
        match self {
            Self::Azerty => Self::Qwerty,
            Self::Qwerty => Self::Azerty,
        }
    }

    pub fn from_str(s: &str) -> Self {
        if s.eq_ignore_ascii_case("qwerty") || s.eq_ignore_ascii_case("us") {
            Self::Qwerty
        } else {
            Self::Azerty
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum KeyCode {
    A, B, C, D, E, F, G, H, I, J, K, L, M, N, O, P, Q, R, S, T, U, V, W, X, Y, Z,
    Num0, Num1, Num2, Num3, Num4, Num5, Num6, Num7, Num8, Num9,
    Kp0, Kp1, Kp2, Kp3, Kp4, Kp5, Kp6, Kp7, Kp8, Kp9,
    KpDot, KpMultiply, KpPlus, KpMinus, KpDivide,
    Minus, Equal, BracketLeft, BracketRight, Backslash, IsoBackslash, Semicolon, Quote, Backquote,
    Comma, Dot, Slash,
    Enter, Escape, Backspace, Tab, Space,
    Up, Down, Left, Right, Home, End, PageUp, PageDown, Delete,
    F1, F2, F3, F4, F5, F6, F7, F8, F9, F10, F11, F12,
    Ctrl, Alt, Shift, AltGr,
    Unknown,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct KeyEvent {
    pub key: KeyCode,
    pub alt: bool,
    pub ctrl: bool,
    pub shift: bool,
    pub altgr: bool,
    pub pressed: bool,
}

impl KeyEvent {
    pub fn typed(self, layout: Layout) -> Option<char> {
        if !self.pressed || self.ctrl || self.alt {
            return None;
        }
        char_for_key(self.key, self.shift, self.altgr, layout)
    }
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct MouseButtons {
    pub left: bool,
    pub right: bool,
    pub middle: bool,
}

/// One decoded PS/2 mouse packet. `dx`/`dy` are relative screen deltas
/// (`dy > 0` moves the pointer down).
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct MousePacket {
    pub dx: i32,
    pub dy: i32,
    pub buttons: MouseButtons,
}

/// Three-byte PS/2 mouse packet assembler (standard streaming mode).
#[derive(Clone, Copy, Debug, Default)]
pub struct MouseDecoder {
    buf: [u8; 3],
    len: usize,
}

impl MouseDecoder {
    /// Feed one raw PS/2 byte. Returns a packet every third byte.
    pub fn feed(&mut self, byte: u8) -> Option<MousePacket> {
        if self.len == 0 && (byte & 0x08) == 0 {
            // First byte of a packet always has bit 3 set; drop until resynced.
            return None;
        }
        self.buf[self.len] = byte;
        self.len += 1;
        if self.len < 3 {
            return None;
        }
        self.len = 0;
        let flags = self.buf[0];
        let mut dx = self.buf[1] as i32;
        let mut dy = self.buf[2] as i32;
        if flags & 0x10 != 0 {
            dx -= 256;
        }
        if flags & 0x20 != 0 {
            dy -= 256;
        }
        Some(MousePacket {
            dx,
            // PS/2 Y grows upward, screen Y grows downward.
            dy: -dy,
            buttons: MouseButtons {
                left: flags & 0x01 != 0,
                right: flags & 0x02 != 0,
                middle: flags & 0x04 != 0,
            },
        })
    }
}

#[derive(Clone, Copy, Debug, Default)]
pub struct DecoderState {
    pub extended: bool,
    pub alt: bool,
    pub ctrl: bool,
    pub shift: bool,
    pub altgr: bool,
    release_expected: bool,
    release_extended: bool,
}

impl DecoderState {
    /// Decode one raw PS/2 byte into at most one key event.
    pub fn decode(&mut self, byte: u8, _layout: Layout) -> Option<KeyEvent> {
        if self.release_expected {
            self.release_expected = false;
            let is_ext = self.release_extended;
            self.release_extended = false;
            let code = byte & 0x7f;
            let ev = self.decode_pressed(code, is_ext);
            if let Some(mut e) = ev {
                e.pressed = false;
                update_modifiers(&mut self.alt, &mut self.ctrl, &mut self.shift, &mut self.altgr, e.key, false, is_ext);
                return Some(e);
            }
            return None;
        }

        if byte == 0xe0 {
            self.extended = true;
            return None;
        }
        if byte == 0xe1 {
            // Pause/BREAK sequence: ignore.
            return None;
        }

        let released = (byte & 0x80) != 0;
        let code = byte & 0x7f;
        let is_ext = self.extended;
        self.extended = false;

        if released {
            let ev = self.decode_pressed(code, is_ext);
            if let Some(mut e) = ev {
                e.pressed = false;
                update_modifiers(&mut self.alt, &mut self.ctrl, &mut self.shift, &mut self.altgr, e.key, false, is_ext);
                return Some(e);
            }
            return None;
        }

        let ev = self.decode_pressed(code, is_ext);
        if let Some(mut e) = ev {
            e.pressed = true;
            e.alt = self.alt;
            e.ctrl = self.ctrl;
            e.shift = self.shift;
            e.altgr = self.altgr;
            update_modifiers(&mut self.alt, &mut self.ctrl, &mut self.shift, &mut self.altgr, e.key, true, is_ext);
            return Some(e);
        }
        None
    }

    fn decode_pressed(&self, code: u8, ext: bool) -> Option<KeyEvent> {
        let key = if ext {
            match code {
                0x48 => KeyCode::Up,
                0x50 => KeyCode::Down,
                0x4b => KeyCode::Left,
                0x4d => KeyCode::Right,
                0x47 => KeyCode::Home,
                0x4f => KeyCode::End,
                0x49 => KeyCode::PageUp,
                0x51 => KeyCode::PageDown,
                0x53 => KeyCode::Delete,
                0x1c => KeyCode::Enter,
                0x1d => KeyCode::Ctrl,
                0x35 => KeyCode::KpDivide,
                0x38 => KeyCode::AltGr,
                _ => KeyCode::Unknown,
            }
        } else {
            match code {
                0x01 => KeyCode::Escape,
                0x02 => KeyCode::Num1, 0x03 => KeyCode::Num2, 0x04 => KeyCode::Num3,
                0x05 => KeyCode::Num4, 0x06 => KeyCode::Num5, 0x07 => KeyCode::Num6,
                0x08 => KeyCode::Num7, 0x09 => KeyCode::Num8, 0x0a => KeyCode::Num9,
                0x0b => KeyCode::Num0,
                0x0c => KeyCode::Minus, 0x0d => KeyCode::Equal,
                0x0e => KeyCode::Backspace, 0x0f => KeyCode::Tab,
                0x10 => KeyCode::Q, 0x11 => KeyCode::W, 0x12 => KeyCode::E,
                0x13 => KeyCode::R, 0x14 => KeyCode::T, 0x15 => KeyCode::Y,
                0x16 => KeyCode::U, 0x17 => KeyCode::I, 0x18 => KeyCode::O,
                0x19 => KeyCode::P, 0x1a => KeyCode::BracketLeft, 0x1b => KeyCode::BracketRight,
                0x1c => KeyCode::Enter, 0x1d => KeyCode::Ctrl,
                0x1e => KeyCode::A, 0x1f => KeyCode::S, 0x20 => KeyCode::D,
                0x21 => KeyCode::F, 0x22 => KeyCode::G, 0x23 => KeyCode::H,
                0x24 => KeyCode::J, 0x25 => KeyCode::K, 0x26 => KeyCode::L,
                0x27 => KeyCode::Semicolon, 0x28 => KeyCode::Quote, 0x29 => KeyCode::Backquote,
                0x2a => KeyCode::Shift, 0x2b => KeyCode::Backslash, 0x56 => KeyCode::IsoBackslash,
                0x2c => KeyCode::Z, 0x2d => KeyCode::X, 0x2e => KeyCode::C,
                0x2f => KeyCode::V, 0x30 => KeyCode::B, 0x31 => KeyCode::N,
                0x32 => KeyCode::M, 0x33 => KeyCode::Comma, 0x34 => KeyCode::Dot,
                0x35 => KeyCode::Slash, 0x36 => KeyCode::Shift,
                0x37 => KeyCode::KpMultiply, 0x38 => KeyCode::Alt, 0x39 => KeyCode::Space,
                0x3b => KeyCode::F1, 0x3c => KeyCode::F2, 0x3d => KeyCode::F3,
                0x3e => KeyCode::F4, 0x3f => KeyCode::F5, 0x40 => KeyCode::F6,
                0x41 => KeyCode::F7, 0x42 => KeyCode::F8, 0x43 => KeyCode::F9,
                0x44 => KeyCode::F10, 0x57 => KeyCode::F11, 0x58 => KeyCode::F12,
                // Numeric keypad (NumLock on): always emits digits/operators,
                // independent of the selected layout.
                0x47 => KeyCode::Kp7, 0x48 => KeyCode::Kp8, 0x49 => KeyCode::Kp9,
                0x4a => KeyCode::KpMinus, 0x4b => KeyCode::Kp4, 0x4c => KeyCode::Kp5,
                0x4d => KeyCode::Kp6, 0x4e => KeyCode::KpPlus, 0x4f => KeyCode::Kp1,
                0x50 => KeyCode::Kp2, 0x51 => KeyCode::Kp3, 0x52 => KeyCode::Kp0,
                0x53 => KeyCode::KpDot,
                _ => KeyCode::Unknown,
            }
        };
        if key == KeyCode::Unknown {
            return None;
        }
        Some(KeyEvent {
            key,
            alt: self.alt,
            ctrl: self.ctrl,
            shift: self.shift,
            altgr: self.altgr,
            pressed: true,
        })
    }
}

fn update_modifiers(
    alt: &mut bool, ctrl: &mut bool, shift: &mut bool, altgr: &mut bool,
    key: KeyCode, pressed: bool, ext: bool,
) {
    match key {
        KeyCode::Alt => *alt = pressed,
        KeyCode::AltGr => *altgr = pressed,
        KeyCode::Ctrl => *ctrl = pressed,
        KeyCode::Shift => *shift = pressed,
        _ => { let _ = ext; }
    }
}

/// Map a physical key to a printable character for the chosen layout.
///
/// The mappings follow the physical PC/AT scancode positions:
/// - AZERTY (French AFNOR): unshifted symbols on the number row, digits on
///   Shift, with AltGr symbols such as `@`, `#`, `[`, `]`, `{`, `}`.
/// - QWERTY (US): standard US layout (AltGr is unused).
pub fn char_for_key(key: KeyCode, shift: bool, altgr: bool, layout: Layout) -> Option<char> {
    // Numeric keypad is layout-independent.
    match key {
        KeyCode::Kp0 => return Some('0'),
        KeyCode::Kp1 => return Some('1'),
        KeyCode::Kp2 => return Some('2'),
        KeyCode::Kp3 => return Some('3'),
        KeyCode::Kp4 => return Some('4'),
        KeyCode::Kp5 => return Some('5'),
        KeyCode::Kp6 => return Some('6'),
        KeyCode::Kp7 => return Some('7'),
        KeyCode::Kp8 => return Some('8'),
        KeyCode::Kp9 => return Some('9'),
        KeyCode::KpDot => return Some('.'),
        KeyCode::KpMultiply => return Some('*'),
        KeyCode::KpPlus => return Some('+'),
        KeyCode::KpMinus => return Some('-'),
        KeyCode::KpDivide => return Some('/'),
        _ => {}
    }
    let upper = shift;
    let letter = |lower: char, upper_char: char| if upper { upper_char } else { lower };

    Some(match layout {
        Layout::Azerty => match key {
            KeyCode::A => letter('q', 'Q'),
            KeyCode::B => letter('b', 'B'),
            KeyCode::C => letter('c', 'C'),
            KeyCode::D => letter('d', 'D'),
            KeyCode::E => if altgr { '€' } else { letter('e', 'E') },
            KeyCode::F => letter('f', 'F'),
            KeyCode::G => letter('g', 'G'),
            KeyCode::H => letter('h', 'H'),
            KeyCode::I => letter('i', 'I'),
            KeyCode::J => letter('j', 'J'),
            KeyCode::K => letter('k', 'K'),
            KeyCode::L => letter('l', 'L'),
            // Physical US "M" key: , / ? on AZERTY.
            KeyCode::M => if altgr { return None } else if upper { '?' } else { ',' },
            KeyCode::N => letter('n', 'N'),
            KeyCode::O => letter('o', 'O'),
            KeyCode::P => letter('p', 'P'),
            KeyCode::Q => letter('a', 'A'),
            KeyCode::R => letter('r', 'R'),
            KeyCode::S => letter('s', 'S'),
            KeyCode::T => letter('t', 'T'),
            KeyCode::U => letter('u', 'U'),
            KeyCode::V => letter('v', 'V'),
            KeyCode::W => letter('z', 'Z'),
            KeyCode::X => letter('x', 'X'),
            KeyCode::Y => letter('y', 'Y'),
            KeyCode::Z => letter('w', 'W'),
            // Number row.
            KeyCode::Backquote => if altgr { '¬' } else if upper { '~' } else { '²' },
            KeyCode::Num1 => if altgr { return None } else if upper { '1' } else { '&' },
            KeyCode::Num2 => if altgr { '~' } else if upper { '2' } else { 'é' },
            KeyCode::Num3 => if altgr { '#' } else if upper { '3' } else { '"' },
            KeyCode::Num4 => if altgr { '{' } else if upper { '4' } else { '\'' },
            KeyCode::Num5 => if altgr { '[' } else if upper { '5' } else { '(' },
            KeyCode::Num6 => if altgr { '|' } else if upper { '6' } else { '-' },
            KeyCode::Num7 => if altgr { '`' } else if upper { '7' } else { 'è' },
            KeyCode::Num8 => if altgr { '\\' } else if upper { '8' } else { '_' },
            KeyCode::Num9 => if altgr { '^' } else if upper { '9' } else { 'ç' },
            KeyCode::Num0 => if altgr { '@' } else if upper { '0' } else { 'à' },
            KeyCode::Minus => if altgr { ']' } else if upper { '°' } else { ')' },
            KeyCode::Equal => if altgr { '}' } else if upper { '+' } else { '=' },
            // Punctuation and symbol keys.
            KeyCode::BracketLeft => if altgr { return None } else if upper { '¨' } else { '^' },
            KeyCode::BracketRight => if altgr { '¤' } else if upper { '£' } else { '$' },
            KeyCode::Semicolon => letter('m', 'M'),
            KeyCode::Quote => if altgr { return None } else if upper { '%' } else { 'ù' },
            KeyCode::Backslash => if altgr { '`' } else if upper { 'µ' } else { '*' },
            KeyCode::IsoBackslash => if altgr { '|' } else if upper { '>' } else { '<' },
            KeyCode::Comma => if altgr { return None } else if upper { '.' } else { ';' },
            KeyCode::Dot => if altgr { '·' } else if upper { '/' } else { ':' },
            KeyCode::Slash => if altgr { return None } else if upper { '§' } else { '!' },
            KeyCode::Space => ' ',
            _ => return None,
        },
        Layout::Qwerty => match key {
            KeyCode::A => letter('a', 'A'),
            KeyCode::B => letter('b', 'B'),
            KeyCode::C => letter('c', 'C'),
            KeyCode::D => letter('d', 'D'),
            KeyCode::E => letter('e', 'E'),
            KeyCode::F => letter('f', 'F'),
            KeyCode::G => letter('g', 'G'),
            KeyCode::H => letter('h', 'H'),
            KeyCode::I => letter('i', 'I'),
            KeyCode::J => letter('j', 'J'),
            KeyCode::K => letter('k', 'K'),
            KeyCode::L => letter('l', 'L'),
            KeyCode::M => letter('m', 'M'),
            KeyCode::N => letter('n', 'N'),
            KeyCode::O => letter('o', 'O'),
            KeyCode::P => letter('p', 'P'),
            KeyCode::Q => letter('q', 'Q'),
            KeyCode::R => letter('r', 'R'),
            KeyCode::S => letter('s', 'S'),
            KeyCode::T => letter('t', 'T'),
            KeyCode::U => letter('u', 'U'),
            KeyCode::V => letter('v', 'V'),
            KeyCode::W => letter('w', 'W'),
            KeyCode::X => letter('x', 'X'),
            KeyCode::Y => letter('y', 'Y'),
            KeyCode::Z => letter('z', 'Z'),
            KeyCode::Num0 => if shift { ')' } else { '0' },
            KeyCode::Num1 => if shift { '!' } else { '1' },
            KeyCode::Num2 => if shift { '@' } else { '2' },
            KeyCode::Num3 => if shift { '#' } else { '3' },
            KeyCode::Num4 => if shift { '$' } else { '4' },
            KeyCode::Num5 => if shift { '%' } else { '5' },
            KeyCode::Num6 => if shift { '^' } else { '6' },
            KeyCode::Num7 => if shift { '&' } else { '7' },
            KeyCode::Num8 => if shift { '*' } else { '8' },
            KeyCode::Num9 => if shift { '(' } else { '9' },
            KeyCode::Minus => if shift { '_' } else { '-' },
            KeyCode::Equal => if shift { '+' } else { '=' },
            KeyCode::BracketLeft => if shift { '{' } else { '[' },
            KeyCode::BracketRight => if shift { '}' } else { ']' },
            KeyCode::Backslash => if shift { '|' } else { '\\' },
            KeyCode::IsoBackslash => if shift { '|' } else { '\\' },
            KeyCode::Semicolon => if shift { ':' } else { ';' },
            KeyCode::Quote => if shift { '"' } else { '\'' },
            KeyCode::Backquote => if shift { '~' } else { '`' },
            KeyCode::Comma => if shift { '<' } else { ',' },
            KeyCode::Dot => if shift { '>' } else { '.' },
            KeyCode::Slash => if shift { '?' } else { '/' },
            KeyCode::Space => ' ',
            _ => return None,
        },
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    fn press(st: &mut DecoderState, byte: u8, layout: Layout) -> KeyEvent {
        st.decode(byte, layout).expect("expected event")
    }

    #[test]
    fn azerty_physical_positions() {
        let mut st = DecoderState::default();
        assert_eq!(press(&mut st, 0x10, Layout::Azerty).typed(Layout::Azerty), Some('a'));
        assert_eq!(press(&mut st, 0x1e, Layout::Azerty).typed(Layout::Azerty), Some('q'));
        assert_eq!(press(&mut st, 0x2c, Layout::Azerty).typed(Layout::Azerty), Some('w'));
        assert_eq!(press(&mut st, 0x11, Layout::Qwerty).typed(Layout::Qwerty), Some('w'));
    }

    #[test]
    fn azerty_digits_symbols_and_altgr() {
        // Number row: unshifted symbols, Shift-digits, AltGr symbols.
        assert_eq!(char_for_key(KeyCode::Num1, false, false, Layout::Azerty), Some('&'));
        assert_eq!(char_for_key(KeyCode::Num1, true, false, Layout::Azerty), Some('1'));
        assert_eq!(char_for_key(KeyCode::Num7, true, false, Layout::Azerty), Some('7'));
        assert_eq!(char_for_key(KeyCode::Num0, false, true, Layout::Azerty), Some('@'));
        assert_eq!(char_for_key(KeyCode::E, false, true, Layout::Azerty), Some('€'));
        assert_eq!(char_for_key(KeyCode::E, true, false, Layout::Azerty), Some('E'));
        // US QWERTY keeps digits unshifted and ignores AltGr symbols.
        assert_eq!(char_for_key(KeyCode::Num1, false, false, Layout::Qwerty), Some('1'));
        assert_eq!(char_for_key(KeyCode::E, false, true, Layout::Qwerty), Some('e'));
        // AltGr modifier from the extended right-Alt key is delivered to typed().
        let mut st = DecoderState::default();
        assert!(st.decode(0xe0, Layout::Azerty).is_none());
        assert_eq!(press(&mut st, 0x38, Layout::Azerty).key, KeyCode::AltGr);
        let at = press(&mut st, 0x0b, Layout::Azerty);
        assert!(at.altgr);
        assert_eq!(at.typed(Layout::Azerty), Some('@'));
    }

    #[test]
    fn keypad_is_layout_independent() {
        let mut st = DecoderState::default();
        assert_eq!(press(&mut st, 0x09, Layout::Azerty).typed(Layout::Azerty), Some('_'));
        assert_eq!(press(&mut st, 0x08, Layout::Azerty).typed(Layout::Azerty), Some('è'));
        assert_eq!(press(&mut st, 0x48, Layout::Azerty).typed(Layout::Azerty), Some('8'));
        assert_eq!(press(&mut st, 0x4e, Layout::Azerty).typed(Layout::Azerty), Some('+'));
        assert_eq!(press(&mut st, 0x4a, Layout::Qwerty).typed(Layout::Qwerty), Some('-'));
        assert!(st.decode(0xe0, Layout::Azerty).is_none());
        assert_eq!(press(&mut st, 0x35, Layout::Azerty).typed(Layout::Azerty), Some('/'));
    }

    #[test]
    fn extended_arrows_and_release() {
        let mut st = DecoderState::default();
        assert!(st.decode(0xe0, Layout::Azerty).is_none());
        assert_eq!(press(&mut st, 0x48, Layout::Azerty).key, KeyCode::Up);
        assert!(st.decode(0xe0, Layout::Azerty).is_none());
        let release = st.decode(0xc8, Layout::Azerty).expect("release event");
        assert_eq!(release.key, KeyCode::Up);
        assert!(!release.pressed);
    }

    #[test]
    fn alt_shortcut_modifiers() {
        let mut st = DecoderState::default();
        press(&mut st, 0x38, Layout::Azerty); // Alt down
        let f2 = press(&mut st, 0x3c, Layout::Azerty);
        assert!(f2.alt);
        assert_eq!(f2.key, KeyCode::F2);
        assert_eq!(f2.typed(Layout::Azerty), None);
    }

    #[test]
    fn mouse_packets_decode_signed_motion_and_buttons() {
        let mut dec = MouseDecoder::default();
        // Right 12, up 5, left button.
        assert!(dec.feed(0x09).is_none());
        assert!(dec.feed(12).is_none());
        let p = dec.feed(5).expect("packet");
        assert_eq!(p.dx, 12);
        assert_eq!(p.dy, -5);
        assert!(p.buttons.left && !p.buttons.right && !p.buttons.middle);

        // Negative X (-8 = 0xf8), down 3 (PS/2 -3 = 0xfd), right button.
        assert!(dec.feed(0x3a).is_none());
        assert!(dec.feed(0xf8).is_none());
        let p = dec.feed(0xfd).expect("packet");
        assert_eq!(p.dx, -8);
        assert_eq!(p.dy, 3);
        assert!(p.buttons.right && !p.buttons.left);

        // -128 (0x80) and -128 (0x80) with both sign bits set.
        let _ = dec.feed(0x3f);
        let _ = dec.feed(0x80);
        let p = dec.feed(0x80).expect("packet");
        assert_eq!(p.dx, -128);
        assert_eq!(p.dy, 128);
        assert!(p.buttons.left && p.buttons.right && p.buttons.middle);
    }

    #[test]
    fn mouse_decoder_resyncs_on_missing_sync_bit() {
        let mut dec = MouseDecoder::default();
        // Stray bytes without bit 3 are dropped until a valid packet header.
        assert!(dec.feed(0x00).is_none());
        assert!(dec.feed(0x07).is_none());
        assert!(dec.feed(0x08).is_none());
        assert!(dec.feed(1).is_none());
        let p = dec.feed(2).expect("packet");
        assert_eq!(p.dx, 1);
        assert_eq!(p.dy, -2);
        assert!(!p.buttons.left);
    }
}
