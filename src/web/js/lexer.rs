//! Tokenizer for the small JavaScript subset supported by MiniDesignOS.

use alloc::string::{String, ToString};
use alloc::vec::Vec;

#[derive(Clone, Debug, PartialEq)]
pub enum TokenKind {
    Number(f64),
    String(String),
    Ident(String),
    Punct(&'static str),
    Eof,
}

#[derive(Clone, Debug)]
pub struct Token {
    pub kind: TokenKind,
    /// True when at least one line terminator appeared before this token.
    pub newline_before: bool,
}

const PUNCTS: &[&str] = &[
    ">>>=", "===", "!==", ">>>", "**=", "<<=", ">>=", "&&=", "||=", "??=", "...", "=>",
    "==", "!=", "<=", ">=", "&&", "||", "??", "++", "--", "+=", "-=", "*=", "/=", "%=",
    "&=", "|=", "^=", "**", "<<", ">>",
    "(", ")", "{", "}", "[", "]", ".", ",", ";", ":", "?", "+", "-", "*", "/", "%",
    "=", "<", ">", "!", "~", "&", "|", "^",
];

fn is_ident_start(b: u8) -> bool {
    b.is_ascii_alphabetic() || b == b'_' || b == b'$'
}

fn is_ident_part(b: u8) -> bool {
    b.is_ascii_alphanumeric() || b == b'_' || b == b'$'
}

struct Lexer<'a> {
    src: &'a str,
    bytes: &'a [u8],
    pos: usize,
    newline: bool,
}

impl<'a> Lexer<'a> {
    fn peek(&self) -> Option<u8> {
        self.bytes.get(self.pos).copied()
    }

    fn peek_at(&self, n: usize) -> Option<u8> {
        self.bytes.get(self.pos + n).copied()
    }

    fn skip_trivia(&mut self) {
        loop {
            match self.peek() {
                Some(b' ') | Some(b'\t') | Some(b'\r') | Some(0x0b) | Some(0x0c) => {
                    self.pos += 1;
                }
                Some(b'\n') => {
                    self.pos += 1;
                    self.newline = true;
                }
                Some(b'/') if self.peek_at(1) == Some(b'/') => {
                    self.pos += 2;
                    while let Some(b) = self.peek() {
                        if b == b'\n' {
                            break;
                        }
                        self.pos += 1;
                    }
                }
                Some(b'/') if self.peek_at(1) == Some(b'*') => {
                    self.pos += 2;
                    while self.pos + 1 < self.bytes.len() {
                        if self.bytes[self.pos] == b'*' && self.bytes[self.pos + 1] == b'/' {
                            self.pos += 2;
                            break;
                        }
                        if self.bytes[self.pos] == b'\n' {
                            self.newline = true;
                        }
                        self.pos += 1;
                    }
                }
                _ => break,
            }
        }
    }

    fn lex_string(&mut self, quote: u8) -> Result<String, String> {
        self.pos += 1; // opening quote
        let mut out = String::new();
        while self.pos < self.bytes.len() {
            let b = self.bytes[self.pos];
            if b == quote {
                self.pos += 1;
                return Ok(out);
            }
            if b == b'\\' {
                self.pos += 1;
                let Some(esc) = self.peek() else {
                    return Err("unterminated string escape".to_string());
                };
                self.pos += 1;
                match esc {
                    b'n' => out.push('\n'),
                    b'r' => out.push('\r'),
                    b't' => out.push('\t'),
                    b'b' => out.push('\u{0008}'),
                    b'f' => out.push('\u{000c}'),
                    b'v' => out.push('\u{000b}'),
                    b'0' => out.push('\0'),
                    b'\\' => out.push('\\'),
                    b'\'' => out.push('\''),
                    b'"' => out.push('"'),
                    b'`' => out.push('`'),
                    b'\n' => {}
                    b'x' => {
                        let v = self.read_hex(2)?;
                        if let Some(c) = char::from_u32(v) {
                            out.push(c);
                        }
                    }
                    b'u' => {
                        if self.peek() == Some(b'{') {
                            self.pos += 1;
                            let start = self.pos;
                            while let Some(h) = self.peek() {
                                if h == b'}' {
                                    break;
                                }
                                self.pos += 1;
                            }
                            let hex = self.src.get(start..self.pos).unwrap_or("");
                            let v = u32::from_str_radix(hex, 16).map_err(|_| "bad unicode escape".to_string())?;
                            if self.peek() == Some(b'}') {
                                self.pos += 1;
                            }
                            if let Some(c) = char::from_u32(v) {
                                out.push(c);
                            }
                        } else {
                            let v = self.read_hex(4)?;
                            if let Some(c) = char::from_u32(v) {
                                out.push(c);
                            }
                        }
                    }
                    b'\r' => {}
                    other => {
                        // Unknown escape: keep the escaped character.
                        if other < 0x80 {
                            out.push(other as char);
                        } else {
                            self.push_utf8_char(&mut out, other);
                        }
                    }
                }
                continue;
            }
            if b < 0x80 {
                out.push(b as char);
                self.pos += 1;
            } else {
                let ch = self.src[self.pos..].chars().next().unwrap_or('\u{fffd}');
                out.push(ch);
                self.pos += ch.len_utf8();
            }
        }
        Err("unterminated string literal".to_string())
    }

    fn push_utf8_char(&mut self, out: &mut String, first: u8) {
        let width = if first & 0xe0 == 0xc0 {
            2
        } else if first & 0xf0 == 0xe0 {
            3
        } else {
            4
        };
        let end = (self.pos + width).min(self.bytes.len());
        if let Ok(s) = core::str::from_utf8(&self.bytes[self.pos..end]) {
            out.push_str(s);
        }
        self.pos = end;
    }

    fn read_hex(&mut self, digits: usize) -> Result<u32, String> {
        let start = self.pos;
        for _ in 0..digits {
            match self.peek() {
                Some(b) if b.is_ascii_hexdigit() => self.pos += 1,
                _ => break,
            }
        }
        let s = self.src.get(start..self.pos).unwrap_or("");
        u32::from_str_radix(s, 16).map_err(|_| "bad hex escape".to_string())
    }

    fn lex_number(&mut self) -> Result<f64, String> {
        let start = self.pos;
        if self.peek() == Some(b'0') {
            match self.peek_at(1) {
                Some(b'x') | Some(b'X') => {
                    self.pos += 2;
                    let dstart = self.pos;
                    while matches!(self.peek(), Some(b) if b.is_ascii_hexdigit() || b == b'_') {
                        self.pos += 1;
                    }
                    let raw: String = self.src[dstart..self.pos].chars().filter(|&c| c != '_').collect();
                    let v = u64::from_str_radix(&raw, 16).map_err(|_| "bad hex number".to_string())?;
                    return Ok(v as f64);
                }
                Some(b'b') | Some(b'B') => {
                    self.pos += 2;
                    let dstart = self.pos;
                    while matches!(self.peek(), Some(b'0') | Some(b'1') | Some(b'_')) {
                        self.pos += 1;
                    }
                    let raw: String = self.src[dstart..self.pos].chars().filter(|&c| c != '_').collect();
                    let v = u64::from_str_radix(&raw, 2).map_err(|_| "bad binary number".to_string())?;
                    return Ok(v as f64);
                }
                Some(b'o') | Some(b'O') => {
                    self.pos += 2;
                    let dstart = self.pos;
                    while matches!(self.peek(), Some(b) if (b'0'..=b'7').contains(&b) || b == b'_') {
                        self.pos += 1;
                    }
                    let raw: String = self.src[dstart..self.pos].chars().filter(|&c| c != '_').collect();
                    let v = u64::from_str_radix(&raw, 8).map_err(|_| "bad octal number".to_string())?;
                    return Ok(v as f64);
                }
                _ => {}
            }
        }
        while matches!(self.peek(), Some(b) if b.is_ascii_digit() || b == b'_') {
            self.pos += 1;
        }
        if self.peek() == Some(b'.') && self.peek_at(1) != Some(b'.') {
            self.pos += 1;
            while matches!(self.peek(), Some(b) if b.is_ascii_digit() || b == b'_') {
                self.pos += 1;
            }
        }
        if matches!(self.peek(), Some(b'e') | Some(b'E')) {
            let save = self.pos;
            self.pos += 1;
            if matches!(self.peek(), Some(b'+') | Some(b'-')) {
                self.pos += 1;
            }
            let digits_start = self.pos;
            while matches!(self.peek(), Some(b) if b.is_ascii_digit() || b == b'_') {
                self.pos += 1;
            }
            if self.pos == digits_start {
                self.pos = save;
            }
        }
        let raw: String = self.src[start..self.pos].chars().filter(|&c| c != '_').collect();
        raw.parse::<f64>().map_err(|_| "bad number literal".to_string())
    }
}

pub fn lex(src: &str) -> Result<Vec<Token>, String> {
    let mut lx = Lexer {
        src,
        bytes: src.as_bytes(),
        pos: 0,
        newline: false,
    };
    // Optional hashbang.
    if src.starts_with("#!") {
        while let Some(b) = lx.peek() {
            lx.pos += 1;
            if b == b'\n' {
                lx.newline = true;
                break;
            }
        }
    }
    let mut out = Vec::new();
    loop {
        lx.skip_trivia();
        let newline_before = lx.newline;
        lx.newline = false;
        let Some(b) = lx.peek() else {
            out.push(Token {
                kind: TokenKind::Eof,
                newline_before,
            });
            return Ok(out);
        };
        let kind = if b == b'"' || b == b'\'' || b == b'`' {
            // Template literals are treated as strings without interpolation.
            TokenKind::String(lx.lex_string(b)?)
        } else if b.is_ascii_digit() || (b == b'.' && matches!(lx.peek_at(1), Some(d) if d.is_ascii_digit())) {
            TokenKind::Number(lx.lex_number()?)
        } else if is_ident_start(b) {
            let start = lx.pos;
            lx.pos += 1;
            while matches!(lx.peek(), Some(c) if is_ident_part(c)) {
                lx.pos += 1;
            }
            TokenKind::Ident(src[start..lx.pos].to_string())
        } else {
            let mut found = None;
            for p in PUNCTS {
                if src[lx.pos..].starts_with(p) {
                    found = Some(*p);
                    break;
                }
            }
            match found {
                Some(p) => {
                    lx.pos += p.len();
                    TokenKind::Punct(p)
                }
                None => return Err(alloc::format!("unexpected character '{}'", b as char)),
            }
        };
        out.push(Token {
            kind,
            newline_before,
        });
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn lexes_literals_comments_and_operators() {
        let toks = lex("var x = 1 + 2.5e1; // comment\n s = 'a\\n' + `b`; x !== 0 && y => z").unwrap();
        assert!(matches!(toks[0].kind, TokenKind::Ident(ref s) if s == "var"));
        assert_eq!(toks[2].kind, TokenKind::Punct("="));
        assert_eq!(toks[3].kind, TokenKind::Number(1.0));
        assert_eq!(toks[5].kind, TokenKind::Number(25.0));
        assert!(toks.iter().any(|t| t.kind == TokenKind::String("a\n".to_string())));
        assert!(toks.iter().any(|t| t.kind == TokenKind::String("b".to_string())));
        assert!(toks.iter().any(|t| t.kind == TokenKind::Punct("!==")));
        assert!(toks.iter().any(|t| t.kind == TokenKind::Punct("=>")));
        assert!(toks.last().unwrap().newline_before == false);
    }
}
