//! Fixed-point calculator using exact integer arithmetic (keyboard + mouse).
//!
//! No FPU dependency in the calculator path: values are scaled by 10_000.

use crate::gfx::canvas::Rect;
use crate::gfx::font::FontId;
use crate::gfx::widgets::{self, ButtonStyle, Widget};
use crate::input::{KeyCode, KeyEvent};
use crate::wm::{AppContext, Command};
use alloc::string::{String, ToString};
use alloc::vec::Vec;

const SCALE: i64 = 10_000;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Op {
    Add,
    Sub,
    Mul,
    Div,
}

impl Op {
    const fn symbol(self) -> &'static str {
        match self {
            Self::Add => "+",
            Self::Sub => "−",
            Self::Mul => "×",
            Self::Div => "÷",
        }
    }

    fn apply(self, a: i64, b: i64) -> Option<i64> {
        match self {
            Self::Add => a.checked_add(b),
            Self::Sub => a.checked_sub(b),
            Self::Mul => (a as i128 * b as i128 / SCALE as i128).try_into().ok(),
            Self::Div => {
                if b == 0 {
                    None
                } else {
                    ((a as i128 * SCALE as i128 + b as i128 / 2) / b as i128)
                        .try_into()
                        .ok()
                }
            }
        }
    }
}

fn parse_fixed(s: &str) -> Option<i64> {
    if s.is_empty() {
        return None;
    }
    let (neg, body) = match s.strip_prefix('-') {
        Some(rest) => (true, rest),
        None => (false, s),
    };
    let mut int_part: i64 = 0;
    let mut frac_part: i64 = 0;
    let mut frac_digits: i32 = 0;
    let mut seen_dot = false;
    for b in body.bytes() {
        match b {
            b'0'..=b'9' => {
                let d = (b - b'0') as i64;
                if seen_dot {
                    if frac_digits >= 4 {
                        continue;
                    }
                    frac_part = frac_part * 10 + d;
                    frac_digits += 1;
                } else {
                    int_part = int_part.checked_mul(10)?.checked_add(d)?;
                }
            }
            b'.' | b',' if !seen_dot => seen_dot = true,
            _ => return None,
        }
    }
    while frac_digits < 4 {
        frac_part *= 10;
        frac_digits += 1;
    }
    let mut v = int_part.checked_mul(SCALE)?.checked_add(frac_part)?;
    if neg {
        v = -v;
    }
    Some(v)
}

pub fn format_fixed(v: i64) -> String {
    let neg = v < 0;
    let abs = v.unsigned_abs();
    let int = abs / SCALE as u64;
    let frac = abs % SCALE as u64;
    if frac == 0 {
        return if neg { alloc::format!("-{}", int) } else { int.to_string() };
    }
    let mut frac_str = alloc::format!("{:04}", frac);
    while frac_str.ends_with('0') {
        frac_str.pop();
    }
    if neg {
        alloc::format!("-{}.{}", int, frac_str)
    } else {
        alloc::format!("{}.{}", int, frac_str)
    }
}

/// Evaluate a simple `+ - * /` expression with standard precedence.
pub fn eval_expr(expr: &str) -> Option<String> {
    // Tokenize
    let mut tokens: Vec<(Option<Op>, i64)> = Vec::new();
    let mut i = 0usize;
    let bytes = expr.as_bytes();
    let mut cur_op: Option<Op> = None;
    while i < bytes.len() {
        while i < bytes.len() && (bytes[i] as char).is_ascii_whitespace() { i += 1; }
        if i >= bytes.len() { break; }
        // unary minus at start or after operator
        let mut neg = false;
        if bytes[i] == b'-' && (tokens.is_empty() && cur_op.is_none() || !tokens.is_empty() && cur_op.is_some()) {
            // but be careful: "2 + -3" not supported; keep simple
        }
        let start = i;
        let mut saw_digit = false;
        if bytes[i] == b'-' && !saw_digit && (cur_op.is_some() || tokens.is_empty()) {
            // unary minus only if next is digit
            if i + 1 < bytes.len() && (bytes[i+1].is_ascii_digit() || bytes[i+1] == b'.' || bytes[i+1] == b',') {
                neg = true;
                i += 1;
            }
        }
        while i < bytes.len() && (bytes[i].is_ascii_digit() || bytes[i] == b'.' || bytes[i] == b',') {
            saw_digit = true;
            i += 1;
        }
        if !saw_digit { return None; }
        let mut num = parse_fixed(core::str::from_utf8(&bytes[start + if neg {1} else {0} .. i]).ok()?)?;
        if neg { num = -num; }
        tokens.push((cur_op, num));
        cur_op = None;
        while i < bytes.len() && (bytes[i] as char).is_ascii_whitespace() { i += 1; }
        if i >= bytes.len() { break; }
        cur_op = Some(match bytes[i] {
            b'+' => Op::Add,
            b'-' => Op::Sub,
            b'*' | b'x' | b'X' => Op::Mul,
            b'/' => Op::Div,
            _ => return None,
        });
        i += 1;
    }
    if tokens.is_empty() || cur_op.is_some() { return None; }
    // pass 1: * /
    let mut reduced: Vec<(Option<Op>, i64)> = Vec::new();
    for (op, val) in tokens {
        match op {
            Some(Op::Mul) | Some(Op::Div) => {
                let (prev_op, prev_val) = reduced.pop()?;
                let res = match op.unwrap() { Op::Mul => Op::Mul.apply(prev_val, val), Op::Div => Op::Div.apply(prev_val, val), _ => None }?;
                reduced.push((prev_op, res));
            }
            _ => reduced.push((op, val)),
        }
    }
    // pass 2: + -
    let mut acc = reduced[0].1;
    for (op, val) in reduced.into_iter().skip(1) {
        acc = match op.unwrap_or(Op::Add) { Op::Add => Op::Add.apply(acc, val), Op::Sub => Op::Sub.apply(acc, val), _ => None }?;
    }
    Some(format_fixed(acc))
}

const KEYS: [&str; 19] = [
    "C", "⌫", "±", "÷",
    "7", "8", "9", "×",
    "4", "5", "6", "−",
    "1", "2", "3", "+",
    "0", ".", "=",
];

pub struct CalculatorApp {
    acc: i64,
    entry: Option<String>,
    pending: Option<Op>,
    error: bool,
}

impl CalculatorApp {
    pub fn new() -> Self {
        Self {
            acc: 0,
            entry: None,
            pending: None,
            error: false,
        }
    }

    fn display(&self) -> String {
        if self.error {
            return "Erreur".to_string();
        }
        if let Some(ref e) = self.entry {
            return e.clone();
        }
        format_fixed(self.acc)
    }

    fn expression(&self) -> String {
        match self.pending {
            Some(op) => alloc::format!("{} {}", format_fixed(self.acc), op.symbol()),
            None => String::new(),
        }
    }

    pub fn press(&mut self, token: &str) {
        match token {
            "C" => {
                self.acc = 0;
                self.entry = None;
                self.pending = None;
                self.error = false;
            }
            "⌫" => {
                self.error = false;
                if let Some(ref mut e) = self.entry {
                    e.pop();
                    if e.is_empty() || e == "-" {
                        self.entry = None;
                    }
                }
            }
            "±" => {
                self.error = false;
                if let Some(ref mut e) = self.entry {
                    if let Some(rest) = e.strip_prefix('-') {
                        *e = rest.to_string();
                    } else if !e.is_empty() {
                        *e = alloc::format!("-{}", e);
                    }
                } else {
                    self.acc = -self.acc;
                }
            }
            "+" | "−" | "×" | "÷" => {
                if self.error {
                    return;
                }
                let op = match token {
                    "+" => Op::Add,
                    "−" => Op::Sub,
                    "×" => Op::Mul,
                    _ => Op::Div,
                };
                let rhs = match self.entry.as_deref() {
                    Some(e) => parse_fixed(e),
                    None => Some(self.acc),
                };
                let base = if self.entry.is_none() && self.pending.is_none() { 0 } else { self.acc };
                match rhs.and_then(|r| self.pending.unwrap_or(Op::Add).apply(base, r)) {
                    Some(v) => {
                        self.acc = v;
                        self.entry = None;
                        self.pending = Some(op);
                    }
                    None => self.error = true,
                }
            }
            "=" => {
                if self.error {
                    return;
                }
                if let Some(op) = self.pending {
                    let rhs = match self.entry.as_deref() {
                        Some(e) => parse_fixed(e),
                        None => Some(self.acc),
                    };
                    match rhs.and_then(|r| op.apply(self.acc, r)) {
                        Some(v) => {
                            self.acc = v;
                            self.entry = None;
                            self.pending = None;
                        }
                        None => self.error = true,
                    }
                } else {
                    self.entry = None;
                }
            }
            "." | "," => {
                self.error = false;
                match self.entry {
                    None => self.entry = Some("0.".to_string()),
                    Some(ref mut e) if !e.contains('.') => e.push('.'),
                    _ => {}
                }
            }
            c if c.len() == 1 && c.as_bytes()[0].is_ascii_digit() => {
                self.error = false;
                match self.entry {
                    None => self.entry = Some(c.to_string()),
                    Some(ref mut e) => {
                        if e == "0" {
                            *e = c.to_string();
                        } else if e.len() < 15 {
                            e.push_str(c);
                        }
                    }
                }
            }
            _ => {}
        }
    }

    pub fn view(&self, area: Rect, _theme: &crate::gfx::theme::Theme) -> Vec<Widget> {
        let mut out = Vec::new();
        let pad = 16;
        let x = area.x + pad;
        let w = area.w - 2 * pad;
        let expr = self.expression();
        if !expr.is_empty() {
            out.push(Widget::Label {
                text: expr,
                rect: Rect::new(x, area.y + 10, w, 20),
                font: FontId::Body,
                muted: true,
            });
        }
        out.push(Widget::Label {
            text: self.display(),
            rect: Rect::new(x, area.y + 34, w, 48),
            font: FontId::Title,
            muted: false,
        });
        out.push(Widget::Separator { rect: Rect::new(x, area.y + 92, w, 1) });

        let grid_top = area.y + 104;
        let gap = 8;
        // Five rows plus four gaps and a 16px bottom margin must fit in `area`.
        let row_h = ((area.bottom() - grid_top - 16 - 4 * gap) / 5).max(36);
        let cell_w = (w - 3 * gap) / 4;
        for (idx, &label) in KEYS.iter().enumerate() {
            let row = idx / 4;
            let col = idx % 4;
            let (rx, rw) = if idx == 16 {
                (x, cell_w * 2 + gap) // "0" spans two columns
            } else if idx == 17 {
                (x + cell_w * 2 + gap * 2, cell_w)
            } else if idx == 18 {
                (x + cell_w * 3 + gap * 3, cell_w)
            } else {
                (x + col as i32 * (cell_w + gap), cell_w)
            };
            let y = grid_top + row as i32 * (row_h + gap);
            let style = match label {
                "C" | "⌫" | "±" => ButtonStyle::Secondary,
                "+" | "−" | "×" | "÷" | "=" => ButtonStyle::Primary,
                _ => ButtonStyle::Secondary,
            };
            out.push(Widget::Button {
                id: (idx + 1) as u16,
                label: label.to_string(),
                rect: Rect::new(rx, y, rw, row_h),
                style,
            });
        }
        out
    }

    pub fn on_key(&mut self, ev: KeyEvent, ctx: &mut AppContext<'_>) -> Option<Command> {
        if !ev.pressed || ev.alt || ev.ctrl {
            return None;
        }
        let count = KEYS.len();
        let focus = &mut *ctx.focus_index;
        match ev.key {
            KeyCode::Up => { *focus = (*focus + count - 4) % count; return None; }
            KeyCode::Down => { *focus = (*focus + 4) % count; return None; }
            KeyCode::Left => { *focus = (*focus + count - 1) % count; return None; }
            KeyCode::Right => { *focus = (*focus + 1) % count; return None; }
            KeyCode::Enter => { self.press(KEYS[*focus % count]); return None; }
            KeyCode::Backspace => { self.press("⌫"); return None; }
            KeyCode::Escape => { self.press("C"); return None; }
            // Physical minus/slash positions differ per layout (AZERTY puts
            // `)` and `!` there), so typed() resolves '-' '+' '*' '/' '='
            // uniformly below for both layouts.
            _ => {}
        }
        if let Some(ch) = ev.typed(*ctx.layout) {
            match ch {
                '0'..='9' => self.press(&ch.to_string()),
                '.' | ',' => self.press("."),
                '+' => self.press("+"),
                '-' => self.press("−"),
                '*' | 'x' | 'X' => self.press("×"),
                '/' => self.press("÷"),
                '=' => self.press("="),
                'c' | 'C' => self.press("C"),
                _ => {}
            }
        }
        let _ = widgets::focus_ids;
        None
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn fixed_point_parse_and_format() {
        assert_eq!(parse_fixed("12.5"), Some(125_000));
        assert_eq!(parse_fixed("-3.001"), Some(-30_010));
        assert_eq!(format_fixed(125_000), "12.5");
        assert_eq!(format_fixed(-30_010), "-3.001");
        assert_eq!(format_fixed(0), "0");
    }

    #[test]
    fn calculator_sequence() {
        let mut c = CalculatorApp::new();
        for k in ["7", "×", "8", "="] { c.press(k); }
        assert_eq!(c.display(), "56");
        c.press("÷");
        c.press("4");
        c.press("=");
        assert_eq!(c.display(), "14");
        c.press("C");
        assert_eq!(c.display(), "0");
    }

    #[test]
    fn division_by_zero_sets_error() {
        let mut c = CalculatorApp::new();
        for k in ["5", "÷", "0", "="] { c.press(k); }
        assert_eq!(c.display(), "Erreur");
    }

    #[test]
    fn eval_expressions() {
        assert_eq!(eval_expr("2 + 3 * 4").as_deref(), Some("14"));
        assert_eq!(eval_expr("10 / 4").as_deref(), Some("2.5"));
        assert_eq!(eval_expr("1 / 3").as_deref(), Some("0.3333"));
        assert_eq!(eval_expr("1 / 0"), None);
    }

    #[test]
    fn arrow_keys_move_shared_focus() {
        let info = crate::wm::SystemInfo::default();
        let mut theme = crate::gfx::theme::Theme::default();
        let mut layout = crate::input::Layout::Azerty;
        let mut focus = 0usize;
        let mut net = crate::net::NetStack::new();
        let mut calc = CalculatorApp::new();
        let mut ctx = AppContext {
            theme: &mut theme,
            layout: &mut layout,
            info: &info,
            ticks: 0,
            focus_index: &mut focus,
            net: &mut net,
            log: |_| {},
        };
        let key = |key| KeyEvent { key, alt: false, ctrl: false, shift: false, altgr: false, pressed: true };
        // Focus starts on C; Down moves to the "7" key in the second row.
        calc.on_key(key(KeyCode::Down), &mut ctx);
        assert_eq!(*ctx.focus_index, 4);
        calc.on_key(key(KeyCode::Enter), &mut ctx);
        assert_eq!(calc.display(), "7");
    }
}
