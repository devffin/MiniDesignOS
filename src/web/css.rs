//! Small CSS parser, selector matcher and declaration applier for the web
//! renderer. Supports the widely used subset of CSS needed by content pages:
//! type/class/id/attribute/descendant/child/sibling selectors, `:root`,
//! `:first-child` / `:last-child` / `:nth-child()` / `:not()`, `@media` width
//! queries, custom properties (`var()`), shorthands for the box model, borders,
//! backgrounds, fonts, flexbox and basic grids.

use alloc::boxed::Box;
use alloc::string::{String, ToString};
use alloc::vec;
use alloc::vec::Vec;

use super::dom::{Dom, NodeId};
use super::style::*;

pub const UA_CSS: &str = r#"
html { display: block; }
head, title, meta, link, style, script, template, base, noscript, svg, canvas, video, audio, iframe, object, embed { display: none; }
body { display: block; margin: 8px; }
div, p, section, article, aside, header, footer, main, nav, figure, figcaption, form, fieldset, address, details, summary, hgroup, search, center, dialog, legend { display: block; }
p { margin-top: 16px; margin-bottom: 16px; }
h1 { display: block; font-size: 31px; font-weight: bold; margin-top: 20px; margin-bottom: 20px; }
h2 { display: block; font-size: 24px; font-weight: bold; margin-top: 19px; margin-bottom: 19px; }
h3 { display: block; font-size: 19px; font-weight: bold; margin-top: 18px; margin-bottom: 18px; }
h4 { display: block; font-size: 16px; font-weight: bold; margin-top: 18px; margin-bottom: 18px; }
h5 { display: block; font-size: 13px; font-weight: bold; margin-top: 18px; margin-bottom: 18px; }
h6 { display: block; font-size: 11px; font-weight: bold; margin-top: 18px; margin-bottom: 18px; }
ul, ol { display: block; margin-top: 16px; margin-bottom: 16px; padding-left: 40px; }
ul { list-style-type: disc; }
ol { list-style-type: decimal; }
li { display: list-item; }
dl { display: block; margin-top: 16px; margin-bottom: 16px; }
dt { display: block; font-weight: bold; }
dd { display: block; margin-left: 40px; }
blockquote { display: block; margin-top: 16px; margin-bottom: 16px; margin-left: 40px; margin-right: 40px; }
figure { margin-top: 16px; margin-bottom: 16px; margin-left: 40px; margin-right: 40px; }
pre { display: block; font-family: monospace; font-size: 13px; white-space: pre; margin-top: 16px; margin-bottom: 16px; }
code, kbd, samp, tt { font-family: monospace; font-size: 13px; }
b, strong { font-weight: bold; }
i, em, cite, var, dfn, address { font-weight: normal; }
small { font-size: 13px; }
big { font-size: 20px; }
sub, sup { font-size: 11px; }
hr { display: block; margin-top: 8px; margin-bottom: 8px; border-top: 1px solid #8f8a82; }
a[href] { color: #1a4fa0; text-decoration: underline; }
table { display: table; border-collapse: separate; border-spacing: 2px; }
thead { display: table-header-group; }
tbody { display: table-row-group; }
tfoot { display: table-footer-group; }
tr { display: table-row; }
td, th { display: table-cell; padding: 1px; }
th { font-weight: bold; text-align: center; }
caption { display: block; text-align: center; }
img { display: inline-block; }
input, button, select, textarea { display: inline-block; font-family: sans-serif; font-size: 14px; padding: 4px 8px; border: 1px solid #9a9287; background-color: #f3f0ea; color: #1c1c1c; border-radius: 2px; }
input { background-color: #ffffff; padding: 3px 6px; }
input[type="hidden"] { display: none; }
textarea { white-space: pre-wrap; }
button { text-align: center; padding: 5px 12px; }
fieldset { border: 1px solid #b8b0a4; padding: 8px; margin-left: 2px; margin-right: 2px; }
legend { font-weight: bold; padding-left: 4px; padding-right: 4px; }
[hidden] { display: none; }
"#;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Origin {
    UserAgent,
    Author,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Combinator {
    Descendant,
    Child,
    Adjacent,
    GeneralSibling,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum AttrOp {
    Exists,
    Equals,
    Includes,
    DashMatch,
    Prefix,
    Suffix,
    Substring,
}

#[derive(Clone, Debug)]
pub struct AttrSel {
    pub name: String,
    pub op: AttrOp,
    pub value: String,
}

#[derive(Clone, Debug)]
pub enum Pseudo {
    Root,
    FirstChild,
    LastChild,
    OnlyChild,
    FirstOfType,
    LastOfType,
    NthChild(i32, i32),
    NthLastChild(i32, i32),
    Empty,
    Link,
    Not(Box<Compound>),
}

#[derive(Clone, Debug, Default)]
pub struct Compound {
    pub tag: Option<String>,
    pub id: Option<String>,
    pub classes: Vec<String>,
    pub attrs: Vec<AttrSel>,
    pub pseudos: Vec<Pseudo>,
}

#[derive(Clone, Debug)]
pub struct Selector {
    pub parts: Vec<Compound>,
    pub combinators: Vec<Combinator>,
    pub specificity: (u16, u16, u16),
}

#[derive(Clone, Debug)]
pub struct Declaration {
    pub prop: String,
    pub value: String,
    pub important: bool,
}

#[derive(Clone, Debug)]
pub enum MediaCond {
    MinWidth(i32),
    MaxWidth(i32),
    MinHeight(i32),
    MaxHeight(i32),
}

#[derive(Clone, Debug)]
pub struct MediaQuery {
    /// OR list of condition lists.
    pub queries: Vec<Vec<MediaCond>>,
}

impl MediaQuery {
    pub fn matches(&self, vw: i32, vh: i32) -> bool {
        self.queries.iter().any(|conds| {
            conds.iter().all(|c| match *c {
                MediaCond::MinWidth(w) => vw >= w,
                MediaCond::MaxWidth(w) => vw <= w,
                MediaCond::MinHeight(h) => vh >= h,
                MediaCond::MaxHeight(h) => vh <= h,
            })
        })
    }
}

#[derive(Clone, Debug)]
pub struct Rule {
    pub selectors: Vec<Selector>,
    pub decls: Vec<Declaration>,
    pub origin: Origin,
    pub order: u32,
    pub media: Option<MediaQuery>,
}

impl Rule {
    pub fn applies_to_viewport(&self, vw: i32, vh: i32) -> bool {
        match &self.media {
            Some(m) => m.matches(vw, vh),
            None => true,
        }
    }
}

// ---------------------------------------------------------------------------
// Stylesheet parsing
// ---------------------------------------------------------------------------

pub fn strip_comments(css: &str) -> String {
    let b = css.as_bytes();
    let mut out = String::with_capacity(css.len());
    let mut i = 0usize;
    while i < b.len() {
        if b[i] == b'/' && i + 1 < b.len() && b[i + 1] == b'*' {
            if let Some(end) = b[i + 2..].windows(2).position(|w| w == b"*/") {
                i = i + 2 + end + 2;
                out.push(' ');
                continue;
            } else {
                break;
            }
        }
        if b[i] == b'"' || b[i] == b'\'' {
            let quote = b[i];
            out.push(quote as char);
            i += 1;
            while i < b.len() {
                let c = b[i] as char;
                out.push(c);
                if c == '\\' && i + 1 < b.len() {
                    out.push(b[i + 1] as char);
                    i += 2;
                    continue;
                }
                i += 1;
                if b[i - 1] == quote {
                    break;
                }
            }
            continue;
        }
        let ch = css[i..].chars().next().unwrap();
        out.push(ch);
        i += ch.len_utf8();
    }
    out
}

pub fn parse_stylesheet(css: &str, origin: Origin, order_start: u32) -> Vec<Rule> {
    let clean = strip_comments(css);
    let mut rules = Vec::new();
    let mut order = order_start;
    parse_rules_into(&clean, origin, None, &mut rules, &mut order, 0);
    rules
}

fn parse_rules_into(
    css: &str,
    origin: Origin,
    inherited_media: Option<MediaQuery>,
    rules: &mut Vec<Rule>,
    order: &mut u32,
    depth: u8,
) {
    if depth > 4 {
        return;
    }
    let b = css.as_bytes();
    let mut i = 0usize;
    while i < b.len() && rules.len() < 2048 {
        while i < b.len() && b[i].is_ascii_whitespace() {
            i += 1;
        }
        if i >= b.len() {
            break;
        }
        // Find the end of the prelude (up to '{' or ';' at top level).
        let start = i;
        let mut paren = 0i32;
        let mut bracket = 0i32;
        let mut quote = 0u8;
        let mut prelude_end = b.len();
        let mut block_start = None;
        while i < b.len() {
            let c = b[i];
            if quote != 0 {
                if c == b'\\' {
                    i += 2;
                    continue;
                }
                if c == quote {
                    quote = 0;
                }
                i += 1;
                continue;
            }
            match c {
                b'"' | b'\'' => quote = c,
                b'(' => paren += 1,
                b')' => paren -= 1,
                b'[' => bracket += 1,
                b']' => bracket -= 1,
                b'{' if paren <= 0 && bracket <= 0 => {
                    prelude_end = i;
                    block_start = Some(i + 1);
                    break;
                }
                b';' if paren <= 0 && bracket <= 0 => {
                    prelude_end = i;
                    break;
                }
                _ => {}
            }
            i += 1;
        }
        if i >= b.len() && block_start.is_none() {
            break;
        }
        let prelude = css[start..prelude_end].trim();
        if block_start.is_none() {
            // Statement at-rule such as @import/@charset/@layer: skip.
            i += 1; // ';'
            continue;
        }
        // Find the matching closing brace.
        let content_start = block_start.unwrap();
        let mut j = content_start;
        let mut level = 1i32;
        let mut q2 = 0u8;
        while j < b.len() && level > 0 {
            let c = b[j];
            if q2 != 0 {
                if c == b'\\' {
                    j += 2;
                    continue;
                }
                if c == q2 {
                    q2 = 0;
                }
                j += 1;
                continue;
            }
            match c {
                b'"' | b'\'' => q2 = c,
                b'{' => level += 1,
                b'}' => level -= 1,
                _ => {}
            }
            j += 1;
        }
        let content_end = if level == 0 { j - 1 } else { j };
        let content = &css[content_start..content_end.min(css.len())];
        i = j;

        if prelude.is_empty() {
            continue;
        }
        if prelude.starts_with('@') {
            let lower = prelude.to_ascii_lowercase();
            let at_name = lower[1..]
                .split(|c: char| c.is_ascii_whitespace() || c == '(')
                .next()
                .unwrap_or("");
            match at_name {
                "media" => {
                    if let Some(mut mq) = parse_media_query_list(prelude[1 + at_name.len()..].trim()) {
                        if let Some(outer) = &inherited_media {
                            mq = media_and(outer, &mq);
                        }
                        parse_rules_into(content, origin, Some(mq), rules, order, depth + 1);
                    }
                }
                "layer" => {
                    parse_rules_into(content, origin, inherited_media.clone(), rules, order, depth + 1);
                }
                _ => {
                    // @keyframes, @font-face, @supports, @container, @page: skip.
                }
            }
            continue;
        }

        let selectors = parse_selector_list(prelude);
        if selectors.is_empty() {
            continue;
        }
        let decls = parse_declarations(content);
        if decls.is_empty() {
            continue;
        }
        rules.push(Rule {
            selectors,
            decls,
            origin,
            order: *order,
            media: inherited_media.clone(),
        });
        *order += 1;
    }
}

fn media_and(a: &MediaQuery, b: &MediaQuery) -> MediaQuery {
    let mut queries = Vec::new();
    for qa in &a.queries {
        for qb in &b.queries {
            let mut v = qa.clone();
            v.extend(qb.iter().cloned());
            queries.push(v);
        }
    }
    MediaQuery { queries }
}

fn parse_px_value(s: &str) -> Option<i32> {
    let s = s.trim().to_ascii_lowercase();
    if let Some(v) = s.strip_suffix("px") {
        return parse_whole(v.trim());
    }
    if let Some(v) = s.strip_suffix("em").or_else(|| s.strip_suffix("rem")) {
        return parse_whole(v.trim()).map(|n| n * 16);
    }
    parse_whole(&s)
}

fn parse_whole(s: &str) -> Option<i32> {
    let s = s.trim();
    if s.is_empty() {
        return None;
    }
    let mut neg = false;
    let mut t = s;
    if let Some(rest) = t.strip_prefix('-') {
        neg = true;
        t = rest;
    } else if let Some(rest) = t.strip_prefix('+') {
        t = rest;
    }
    if t.is_empty() || !t.bytes().all(|b| b.is_ascii_digit()) {
        // Accept decimal pixel values by truncating.
        let (whole, frac) = t.split_once('.')?;
        if whole.is_empty() && frac.is_empty() {
            return None;
        }
        if !whole.bytes().all(|b| b.is_ascii_digit()) || !frac.bytes().all(|b| b.is_ascii_digit()) {
            return None;
        }
        // Only integer part matters for width media features.
        let n: i32 = if whole.is_empty() { 0 } else { whole.parse().ok()? };
        return Some(if neg { -n } else { n });
    }
    let n: i32 = t.parse().ok()?;
    Some(if neg { -n } else { n })
}

pub fn parse_media_query_list(text: &str) -> Option<MediaQuery> {
    let mut queries = Vec::new();
    for part in split_top_level(text, ',') {
        let q = part.trim().to_ascii_lowercase();
        if q.is_empty() {
            continue;
        }
        if q.contains("print") || q.contains("speech") {
            continue;
        }
        if q.starts_with("not ") {
            // Conservative: skip negated media queries.
            continue;
        }
        let mut conds = Vec::new();
        let mut impossible = false;
        let bytes = q.as_bytes();
        let mut i = 0usize;
        while i < bytes.len() {
            if bytes[i] == b'(' {
                let mut depth = 1i32;
                let mut j = i + 1;
                while j < bytes.len() && depth > 0 {
                    if bytes[j] == b'(' {
                        depth += 1;
                    } else if bytes[j] == b')' {
                        depth -= 1;
                    }
                    j += 1;
                }
                let feat = &q[i + 1..j.saturating_sub(1)];
                if let Some((name, value)) = feat.split_once(':') {
                    let name = name.trim();
                    let value = value.trim();
                    match name {
                        "min-width" | "max-width" | "min-height" | "max-height" => {
                            if let Some(px) = parse_px_value(value) {
                                conds.push(match name {
                                    "min-width" => MediaCond::MinWidth(px),
                                    "max-width" => MediaCond::MaxWidth(px),
                                    "min-height" => MediaCond::MinHeight(px),
                                    _ => MediaCond::MaxHeight(px),
                                });
                            } else {
                                impossible = true;
                            }
                        }
                        "orientation" => {
                            // Evaluated as always-true landscape-ish fallback;
                            // content pages are laid out in a landscape window.
                            let _ = value;
                        }
                        _ => impossible = true,
                    }
                } else if feat.trim() == "screen" || feat.trim() == "all" {
                    // fine
                } else {
                    impossible = true;
                }
                i = j;
            } else {
                i += 1;
            }
        }
        if !impossible {
            queries.push(conds);
        }
    }
    if queries.is_empty() {
        None
    } else {
        Some(MediaQuery { queries })
    }
}

// ---------------------------------------------------------------------------
// Declaration parsing
// ---------------------------------------------------------------------------

pub fn parse_declarations(text: &str) -> Vec<Declaration> {
    let mut out = Vec::new();
    for piece in split_top_level(text, ';') {
        let piece = piece.trim();
        if piece.is_empty() {
            continue;
        }
        let Some((prop, value)) = split_first_colon(piece) else {
            continue;
        };
        let prop = prop.trim().to_ascii_lowercase();
        if prop.is_empty() {
            continue;
        }
        let mut value = value.trim().to_string();
        let mut important = false;
        let lower = value.to_ascii_lowercase();
        if let Some(pos) = lower.rfind("!important") {
            if lower[pos + 10..].trim().is_empty() {
                important = true;
                value = value[..pos].trim().to_string();
            }
        }
        if value.is_empty() {
            continue;
        }
        out.push(Declaration { prop, value, important });
    }
    out
}

fn split_first_colon(s: &str) -> Option<(&str, &str)> {
    let b = s.as_bytes();
    let mut paren = 0i32;
    let mut quote = 0u8;
    let mut i = 0usize;
    while i < b.len() {
        let c = b[i];
        if quote != 0 {
            if c == b'\\' {
                i += 2;
                continue;
            }
            if c == quote {
                quote = 0;
            }
            i += 1;
            continue;
        }
        match c {
            b'"' | b'\'' => quote = c,
            b'(' => paren += 1,
            b')' => paren -= 1,
            b':' if paren == 0 => return Some((&s[..i], &s[i + 1..])),
            _ => {}
        }
        i += 1;
    }
    None
}

pub fn split_top_level(s: &str, sep: char) -> Vec<&str> {
    let mut out = Vec::new();
    let b = s.as_bytes();
    let sepb = sep as u8;
    let mut paren = 0i32;
    let mut bracket = 0i32;
    let mut quote = 0u8;
    let mut start = 0usize;
    let mut i = 0usize;
    while i < b.len() {
        let c = b[i];
        if quote != 0 {
            if c == b'\\' {
                i += 2;
                continue;
            }
            if c == quote {
                quote = 0;
            }
            i += 1;
            continue;
        }
        match c {
            b'"' | b'\'' => quote = c,
            b'(' => paren += 1,
            b')' => paren -= 1,
            b'[' => bracket += 1,
            b']' => bracket -= 1,
            x if x == sepb && paren <= 0 && bracket <= 0 => {
                out.push(&s[start..i]);
                start = i + 1;
            }
            _ => {}
        }
        i += 1;
    }
    out.push(&s[start..]);
    out
}

/// Split on ASCII whitespace, keeping function calls and quoted strings intact.
pub fn split_tokens(s: &str) -> Vec<String> {
    let b = s.as_bytes();
    let mut out = Vec::new();
    let mut paren = 0i32;
    let mut quote = 0u8;
    let mut start: Option<usize> = None;
    let mut i = 0usize;
    while i < b.len() {
        let c = b[i];
        if quote != 0 {
            if c == b'\\' {
                i += 2;
                continue;
            }
            if c == quote {
                quote = 0;
            }
            i += 1;
            continue;
        }
        match c {
            b'"' | b'\'' => {
                if start.is_none() {
                    start = Some(i);
                }
                quote = c;
            }
            b'(' => {
                if start.is_none() {
                    start = Some(i);
                }
                paren += 1;
            }
            b')' => paren -= 1,
            x if x.is_ascii_whitespace() && paren <= 0 => {
                if let Some(st) = start.take() {
                    if st < i {
                        out.push(s[st..i].to_string());
                    }
                }
            }
            _ => {
                if start.is_none() {
                    start = Some(i);
                }
            }
        }
        i += 1;
    }
    if let Some(st) = start {
        if st < b.len() {
            out.push(s[st..].to_string());
        }
    }
    out
}

// ---------------------------------------------------------------------------
// Selector parsing and matching
// ---------------------------------------------------------------------------

fn hex_val(b: u8) -> Option<u32> {
    match b {
        b'0'..=b'9' => Some((b - b'0') as u32),
        b'a'..=b'f' => Some((b - b'a' + 10) as u32),
        b'A'..=b'F' => Some((b - b'A' + 10) as u32),
        _ => None,
    }
}

struct SelParser<'a> {
    s: &'a str,
    b: &'a [u8],
    pos: usize,
}

impl<'a> SelParser<'a> {
    fn new(s: &'a str) -> Self {
        Self { s, b: s.as_bytes(), pos: 0 }
    }

    fn eof(&self) -> bool {
        self.pos >= self.b.len()
    }

    fn peek(&self) -> u8 {
        if self.pos < self.b.len() { self.b[self.pos] } else { 0 }
    }

    fn bump(&mut self) -> u8 {
        let c = self.peek();
        if self.pos < self.b.len() {
            self.pos += 1;
        }
        c
    }

    fn skip_ws(&mut self) -> bool {
        let start = self.pos;
        while self.pos < self.b.len() && self.b[self.pos].is_ascii_whitespace() {
            self.pos += 1;
        }
        self.pos > start
    }

    fn is_ident_char(c: u8) -> bool {
        c.is_ascii_alphanumeric() || c == b'-' || c == b'_' || c >= 0x80
    }

    fn parse_ident(&mut self) -> Option<String> {
        let mut out = String::new();
        while self.pos < self.b.len() {
            let c = self.b[self.pos];
            if c == b'\\' && self.pos + 1 < self.b.len() {
                self.pos += 1;
                // Hex escape (up to 6 digits) or literal escaped char.
                let mut val = 0u32;
                let mut count = 0;
                while self.pos < self.b.len() && count < 6 {
                    if let Some(h) = hex_val(self.b[self.pos]) {
                        val = val * 16 + h;
                        self.pos += 1;
                        count += 1;
                    } else {
                        break;
                    }
                }
                if count > 0 {
                    if self.pos < self.b.len() && self.b[self.pos].is_ascii_whitespace() {
                        self.pos += 1;
                    }
                    if let Some(ch) = char::from_u32(val) {
                        out.push(ch);
                    }
                } else if self.pos < self.b.len() {
                    let ch = self.s[self.pos..].chars().next()?;
                    out.push(ch);
                    self.pos += ch.len_utf8();
                }
                continue;
            }
            if Self::is_ident_char(c) {
                let ch = self.s[self.pos..].chars().next()?;
                out.push(ch);
                self.pos += ch.len_utf8();
            } else {
                break;
            }
        }
        if out.is_empty() { None } else { Some(out) }
    }

    fn parse_string(&mut self) -> Option<String> {
        if self.pos >= self.b.len() || (self.b[self.pos] != b'"' && self.b[self.pos] != b'\'') {
            return None;
        }
        let quote = self.b[self.pos];
        self.pos += 1;
        let mut out = String::new();
        while self.pos < self.b.len() {
            let c = self.b[self.pos];
            if c == b'\\' && self.pos + 1 < self.b.len() {
                self.pos += 1;
                let ch = self.s[self.pos..].chars().next()?;
                out.push(ch);
                self.pos += ch.len_utf8();
                continue;
            }
            if c == quote {
                self.pos += 1;
                return Some(out);
            }
            let ch = self.s[self.pos..].chars().next()?;
            out.push(ch);
            self.pos += ch.len_utf8();
        }
        None
    }

    fn skip_parens(&mut self) {
        let mut depth = 1i32;
        while self.pos < self.b.len() && depth > 0 {
            match self.b[self.pos] {
                b'(' => depth += 1,
                b')' => depth -= 1,
                _ => {}
            }
            self.pos += 1;
        }
    }

    fn parse_attr(&mut self) -> Option<AttrSel> {
        self.skip_ws();
        let name = self.parse_ident()?.to_ascii_lowercase();
        self.skip_ws();
        if self.peek() == b']' {
            self.bump();
            return Some(AttrSel { name, op: AttrOp::Exists, value: String::new() });
        }
        let op = match (self.peek(), self.b.get(self.pos + 1).copied().unwrap_or(0)) {
            (b'=', _) => {
                self.pos += 1;
                AttrOp::Equals
            }
            (b'~', b'=') => {
                self.pos += 2;
                AttrOp::Includes
            }
            (b'|', b'=') => {
                self.pos += 2;
                AttrOp::DashMatch
            }
            (b'^', b'=') => {
                self.pos += 2;
                AttrOp::Prefix
            }
            (b'$', b'=') => {
                self.pos += 2;
                AttrOp::Suffix
            }
            (b'*', b'=') => {
                self.pos += 2;
                AttrOp::Substring
            }
            _ => return None,
        };
        self.skip_ws();
        let value = if self.peek() == b'"' || self.peek() == b'\'' {
            self.parse_string()?
        } else {
            self.parse_ident()?
        };
        self.skip_ws();
        // Optional case-sensitivity flag.
        if self.peek() == b'i' || self.peek() == b'I' || self.peek() == b's' || self.peek() == b'S' {
            self.bump();
            self.skip_ws();
        }
        if self.peek() != b']' {
            return None;
        }
        self.bump();
        Some(AttrSel { name, op, value })
    }

    fn parse_nth(arg: &str) -> Option<(i32, i32)> {
        let t = arg.trim().to_ascii_lowercase().replace(' ', "");
        match t.as_str() {
            "odd" => return Some((2, 1)),
            "even" => return Some((2, 0)),
            _ => {}
        }
        if let Ok(n) = t.parse::<i32>() {
            return Some((0, n));
        }
        let (a_part, b_part) = if let Some(pos) = t.find('n') {
            let a = &t[..pos];
            let b = &t[pos + 1..];
            (a.to_string(), b.to_string())
        } else {
            return None;
        };
        let a = match a_part.as_str() {
            "" | "+" => 1,
            "-" => -1,
            other => other.parse::<i32>().ok()?,
        };
        let b = if b_part.is_empty() {
            0
        } else {
            b_part.parse::<i32>().ok()?
        };
        Some((a, b))
    }

    fn parse_pseudo(&mut self) -> Option<Option<Pseudo>> {
        // Returns Some(None) for a valid pseudo that must never match.
        if self.peek() == b':' {
            // Pseudo-element (::before etc.): never matches.
            self.bump();
            let _ = self.parse_ident();
            if self.peek() == b'(' {
                self.bump();
                self.skip_parens();
            }
            return Some(None);
        }
        let name = self.parse_ident()?.to_ascii_lowercase();
        let mut arg = String::new();
        if self.peek() == b'(' {
            self.bump();
            let start = self.pos;
            self.skip_parens();
            let end = self.pos.saturating_sub(1).min(self.b.len());
            arg = self.s[start.min(end)..end].to_string();
        }
        let p = match name.as_str() {
            "root" => Pseudo::Root,
            "first-child" => Pseudo::FirstChild,
            "last-child" => Pseudo::LastChild,
            "only-child" => Pseudo::OnlyChild,
            "first-of-type" => Pseudo::FirstOfType,
            "last-of-type" => Pseudo::LastOfType,
            "empty" => Pseudo::Empty,
            "link" | "any-link" => Pseudo::Link,
            "nth-child" => {
                let (a, b) = Self::parse_nth(&arg)?;
                Pseudo::NthChild(a, b)
            }
            "nth-last-child" => {
                let (a, b) = Self::parse_nth(&arg)?;
                Pseudo::NthLastChild(a, b)
            }
            "not" => {
                let mut inner = SelParser::new(&arg);
                let compound = inner.parse_compound()?;
                inner.skip_ws();
                if !inner.eof() {
                    return Some(None);
                }
                Pseudo::Not(Box::new(compound))
            }
            // Dynamic/stateful or unsupported pseudo-classes never match.
            _ => return Some(None),
        };
        Some(Some(p))
    }

    fn parse_compound(&mut self) -> Option<Compound> {
        let mut c = Compound::default();
        let mut any = false;
        loop {
            if self.eof() {
                break;
            }
            match self.peek() {
                b'*' => {
                    self.bump();
                    any = true;
                }
                b'#' => {
                    self.bump();
                    let id = self.parse_ident()?;
                    c.id = Some(id);
                    any = true;
                }
                b'.' => {
                    self.bump();
                    let class = self.parse_ident()?;
                    c.classes.push(class);
                    any = true;
                }
                b'[' => {
                    self.bump();
                    c.attrs.push(self.parse_attr()?);
                    any = true;
                }
                b':' => {
                    self.bump();
                    match self.parse_pseudo()? {
                        Some(p) => c.pseudos.push(p),
                        None => return None,
                    }
                    any = true;
                }
                b if b.is_ascii_alphabetic() || b == b'_' || b == b'-' || b >= 0x80 || b == b'\\' => {
                    if c.tag.is_some() || !c.classes.is_empty() || c.id.is_some() || !c.attrs.is_empty() || !c.pseudos.is_empty() {
                        break;
                    }
                    let tag = self.parse_ident()?;
                    c.tag = Some(tag.to_ascii_lowercase());
                    any = true;
                }
                _ => break,
            }
        }
        if any { Some(c) } else { None }
    }

    fn parse_selector(&mut self) -> Option<Selector> {
        self.skip_ws();
        let first = self.parse_compound()?;
        let mut parts = vec![first];
        let mut combinators = Vec::new();
        loop {
            let had_ws = self.skip_ws();
            if self.eof() {
                break;
            }
            let comb = match self.peek() {
                b'>' => {
                    self.bump();
                    self.skip_ws();
                    Combinator::Child
                }
                b'+' => {
                    self.bump();
                    self.skip_ws();
                    Combinator::Adjacent
                }
                b'~' => {
                    self.bump();
                    self.skip_ws();
                    Combinator::GeneralSibling
                }
                _ if had_ws => Combinator::Descendant,
                _ => return None,
            };
            let next = self.parse_compound()?;
            combinators.push(comb);
            parts.push(next);
        }
        let mut spec = (0u16, 0u16, 0u16);
        for p in &parts {
            add_compound_specificity(p, &mut spec);
        }
        Some(Selector { parts, combinators, specificity: spec })
    }
}

fn add_compound_specificity(c: &Compound, spec: &mut (u16, u16, u16)) {
    if c.id.is_some() {
        spec.0 = spec.0.saturating_add(1);
    }
    spec.1 = spec
        .1
        .saturating_add(c.classes.len() as u16)
        .saturating_add(c.attrs.len() as u16);
    for p in &c.pseudos {
        match p {
            Pseudo::Not(inner) => add_compound_specificity(inner, spec),
            _ => spec.1 = spec.1.saturating_add(1),
        }
    }
    if c.tag.is_some() {
        spec.2 = spec.2.saturating_add(1);
    }
}

pub fn parse_selector_list(text: &str) -> Vec<Selector> {
    let mut out = Vec::new();
    for piece in split_top_level(text, ',') {
        let piece = piece.trim();
        if piece.is_empty() {
            continue;
        }
        let mut p = SelParser::new(piece);
        if let Some(sel) = p.parse_selector() {
            p.skip_ws();
            if p.eof() {
                out.push(sel);
            }
        }
    }
    out
}

fn element_siblings(dom: &Dom, node: NodeId) -> (Vec<NodeId>, usize) {
    let parent = dom.nodes[node].parent;
    let mut sibs = Vec::new();
    let mut idx = 0usize;
    if let Some(p) = parent {
        for &c in &dom.nodes[p].children {
            if matches!(dom.nodes[c].kind, super::dom::NodeKind::Element(_)) {
                if c == node {
                    idx = sibs.len();
                }
                sibs.push(c);
            }
        }
    }
    (sibs, idx)
}

fn nth_matches(a: i32, b: i32, index1: i32) -> bool {
    if a == 0 {
        return index1 == b;
    }
    let diff = index1 - b;
    diff % a == 0 && diff / a >= 0
}

fn attr_matches(node: &super::dom::Node, sel: &AttrSel) -> bool {
    let Some(val) = node.attr(&sel.name) else {
        return false;
    };
    let expected = sel.value.as_str();
    match sel.op {
        AttrOp::Exists => true,
        AttrOp::Equals => val == expected,
        AttrOp::Includes => val.split_whitespace().any(|w| w == expected),
        AttrOp::DashMatch => val == expected || val.strip_prefix(expected).map(|r| r.starts_with('-')).unwrap_or(false),
        AttrOp::Prefix => !expected.is_empty() && val.starts_with(expected),
        AttrOp::Suffix => !expected.is_empty() && val.ends_with(expected),
        AttrOp::Substring => !expected.is_empty() && val.contains(expected),
    }
}

fn pseudo_matches(dom: &Dom, node: NodeId, p: &Pseudo) -> bool {
    let n = &dom.nodes[node];
    match p {
        Pseudo::Root => n.tag() == Some("html") && n.parent.map(|p| p == dom.root).unwrap_or(true),
        Pseudo::FirstChild => {
            let (s, i) = element_siblings(dom, node);
            !s.is_empty() && i == 0
        }
        Pseudo::LastChild => {
            let (s, i) = element_siblings(dom, node);
            !s.is_empty() && i + 1 == s.len()
        }
        Pseudo::OnlyChild => {
            let (s, i) = element_siblings(dom, node);
            s.len() == 1 && i == 0
        }
        Pseudo::FirstOfType => {
            let (s, i) = element_siblings(dom, node);
            let tag = n.tag();
            s.iter().take(i + 1).all(|&id| dom.nodes[id].tag() == tag)
        }
        Pseudo::LastOfType => {
            let (s, i) = element_siblings(dom, node);
            let tag = n.tag();
            s.iter().skip(i).all(|&id| dom.nodes[id].tag() == tag)
        }
        Pseudo::NthChild(a, b) => {
            let (_, i) = element_siblings(dom, node);
            nth_matches(*a, *b, i as i32 + 1)
        }
        Pseudo::NthLastChild(a, b) => {
            let (s, i) = element_siblings(dom, node);
            nth_matches(*a, *b, (s.len() - i) as i32)
        }
        Pseudo::Empty => n.children.iter().all(|&c| match &dom.nodes[c].kind {
            super::dom::NodeKind::Text(t) => t.is_empty(),
            _ => false,
        }),
        Pseudo::Link => matches!(n.tag(), Some("a") | Some("area")) && n.attr("href").is_some(),
        Pseudo::Not(inner) => !compound_matches(dom, node, inner),
    }
}

fn compound_matches(dom: &Dom, node: NodeId, c: &Compound) -> bool {
    let n = &dom.nodes[node];
    let Some(tag) = n.tag() else {
        return false;
    };
    if let Some(t) = &c.tag {
        if !tag.eq_ignore_ascii_case(t) {
            return false;
        }
    }
    if let Some(id) = &c.id {
        if n.attr("id") != Some(id.as_str()) {
            return false;
        }
    }
    for class in &c.classes {
        if !n.has_class(class) {
            return false;
        }
    }
    for a in &c.attrs {
        if !attr_matches(n, a) {
            return false;
        }
    }
    for p in &c.pseudos {
        if !pseudo_matches(dom, node, p) {
            return false;
        }
    }
    true
}

fn matches_from(dom: &Dom, node: NodeId, sel: &Selector, part_idx: usize) -> bool {
    if !compound_matches(dom, node, &sel.parts[part_idx]) {
        return false;
    }
    if part_idx == 0 {
        return true;
    }
    let comb = sel.combinators[part_idx - 1];
    match comb {
        Combinator::Child => match dom.nodes[node].parent {
            Some(p) if p != dom.root => matches_from(dom, p, sel, part_idx - 1),
            _ => false,
        },
        Combinator::Descendant => {
            let mut cur = dom.nodes[node].parent;
            while let Some(p) = cur {
                if p == dom.root {
                    break;
                }
                if matches_from(dom, p, sel, part_idx - 1) {
                    return true;
                }
                cur = dom.nodes[p].parent;
            }
            false
        }
        Combinator::Adjacent => {
            let (sibs, idx) = element_siblings(dom, node);
            idx > 0 && matches_from(dom, sibs[idx - 1], sel, part_idx - 1)
        }
        Combinator::GeneralSibling => {
            let (sibs, idx) = element_siblings(dom, node);
            for &s in sibs[..idx].iter().rev() {
                if matches_from(dom, s, sel, part_idx - 1) {
                    return true;
                }
            }
            false
        }
    }
}

pub fn selector_matches(dom: &Dom, node: NodeId, sel: &Selector) -> bool {
    if sel.parts.is_empty() {
        return false;
    }
    matches_from(dom, node, sel, sel.parts.len() - 1)
}

// ---------------------------------------------------------------------------
// Colors and values
// ---------------------------------------------------------------------------

pub fn parse_num(s: &str) -> Option<f32> {
    let s = s.trim();
    if s.is_empty() {
        return None;
    }
    let b = s.as_bytes();
    let mut i = 0usize;
    let mut neg = false;
    if b[i] == b'-' {
        neg = true;
        i += 1;
    } else if b[i] == b'+' {
        i += 1;
    }
    let mut int_part = 0f32;
    let mut any = false;
    while i < b.len() && b[i].is_ascii_digit() {
        int_part = int_part * 10.0 + (b[i] - b'0') as f32;
        i += 1;
        any = true;
    }
    let mut frac_part = 0f32;
    let mut scale = 0.1f32;
    if i < b.len() && b[i] == b'.' {
        i += 1;
        while i < b.len() && b[i].is_ascii_digit() {
            frac_part += (b[i] - b'0') as f32 * scale;
            scale *= 0.1;
            i += 1;
            any = true;
        }
    }
    if !any || i != b.len() {
        return None;
    }
    let v = int_part + frac_part;
    Some(if neg { -v } else { v })
}

fn clamp_byte(v: f32) -> u8 {
    if v <= 0.0 {
        0
    } else if v >= 255.0 {
        255
    } else {
        (v + 0.5) as u8
    }
}

pub fn parse_color(value: &str) -> Option<Rgba> {
    let t = value.trim().to_ascii_lowercase();
    if t.is_empty() {
        return None;
    }
    if t == "transparent" {
        return Some(Rgba::TRANSPARENT);
    }
    if let Some(hex) = t.strip_prefix('#') {
        let hb = hex.as_bytes();
        let h = |i: usize| -> Option<u8> { hex_val(hb[i]).map(|v| v as u8) };
        return match hb.len() {
            3 => Some(Rgba::rgb(h(0)? * 17, h(1)? * 17, h(2)? * 17)),
            4 => Some(Rgba::rgba(h(0)? * 17, h(1)? * 17, h(2)? * 17, h(3)? * 17)),
            6 => Some(Rgba::rgb(h(0)? * 16 + h(1)?, h(2)? * 16 + h(3)?, h(4)? * 16 + h(5)?)),
            8 => Some(Rgba::rgba(
                h(0)? * 16 + h(1)?,
                h(2)? * 16 + h(3)?,
                h(4)? * 16 + h(5)?,
                h(6)? * 16 + h(7)?,
            )),
            _ => None,
        };
    }
    if let Some(open) = t.find('(') {
        if !t.ends_with(')') {
            return None;
        }
        let name = t[..open].trim();
        let args = &t[open + 1..t.len() - 1];
        let parts: Vec<&str> = if args.contains(',') {
            args.split(|c: char| c == ',' || c.is_ascii_whitespace()).filter(|p| !p.is_empty()).collect()
        } else {
            args.split(|c: char| c.is_ascii_whitespace() || c == '/').filter(|p| !p.is_empty()).collect()
        };
        // Space syntax with a slash merges alpha in; commas are already handled.
        let mut comps: Vec<String> = parts.iter().map(|s| s.to_string()).collect();
        if args.contains('/') && comps.len() == 3 && parts.len() == 3 {
            // "r g b / a" splits into 4; handled normally.
        }
        if args.contains(',') {
            comps = args.split(',').map(|s| s.trim().to_string()).filter(|s| !s.is_empty()).collect();
        }
        let parse_channel = |s: &str| -> Option<f32> {
            if let Some(p) = s.strip_suffix('%') {
                parse_num(p).map(|v| v * 255.0 / 100.0)
            } else {
                parse_num(s)
            }
        };
        let parse_alpha = |s: &str| -> Option<u8> {
            if let Some(p) = s.strip_suffix('%') {
                parse_num(p).map(|v| clamp_byte(v * 255.0 / 100.0))
            } else {
                parse_num(s).map(|v| clamp_byte(v * 255.0))
            }
        };
        match name {
            "rgb" | "rgba" => {
                if comps.len() < 3 {
                    return None;
                }
                let r = clamp_byte(parse_channel(&comps[0])?);
                let g = clamp_byte(parse_channel(&comps[1])?);
                let b = clamp_byte(parse_channel(&comps[2])?);
                let a = if comps.len() >= 4 { parse_alpha(&comps[3])? } else { 255 };
                return Some(Rgba::rgba(r, g, b, a));
            }
            "hsl" | "hsla" => {
                if comps.len() < 3 {
                    return None;
                }
                let mut h = parse_num(comps[0].trim_end_matches("deg"))?;
                if comps[0].ends_with("turn") {
                    h *= 360.0;
                } else if comps[0].ends_with("rad") {
                    h *= 57.2958;
                }
                h = h - 360.0 * truncf(h / 360.0);
                if h < 0.0 {
                    h += 360.0;
                }
                let s = parse_num(comps[1].trim_end_matches('%'))? / 100.0;
                let l = parse_num(comps[2].trim_end_matches('%'))? / 100.0;
                let a = if comps.len() >= 4 { parse_alpha(&comps[3])? } else { 255 };
                let c = (1.0 - absf(2.0 * l - 1.0)) * s;
                let hp = h / 60.0;
                let x = c * (1.0 - absf(hp - 2.0 * truncf(hp / 2.0) - 1.0));
                let (r1, g1, b1) = if hp < 1.0 {
                    (c, x, 0.0)
                } else if hp < 2.0 {
                    (x, c, 0.0)
                } else if hp < 3.0 {
                    (0.0, c, x)
                } else if hp < 4.0 {
                    (0.0, x, c)
                } else if hp < 5.0 {
                    (x, 0.0, c)
                } else {
                    (c, 0.0, x)
                };
                let m = l - c / 2.0;
                return Some(Rgba::rgba(
                    clamp_byte((r1 + m) * 255.0),
                    clamp_byte((g1 + m) * 255.0),
                    clamp_byte((b1 + m) * 255.0),
                    a,
                ));
            }
            _ => {}
        }
        return None;
    }
    named_color(&t)
}

fn absf(v: f32) -> f32 {
    if v < 0.0 { -v } else { v }
}

fn truncf(v: f32) -> f32 {
    if v >= 0.0 { (v as i32) as f32 } else { -((-v) as i32) as f32 }
}

pub fn named_color(name: &str) -> Option<Rgba> {
    const COLORS: &[(&str, u32)] = &[
        ("aliceblue", 0xf0f8ff), ("antiquewhite", 0xfaebd7), ("aqua", 0x00ffff),
        ("aquamarine", 0x7fffd4), ("azure", 0xf0ffff), ("beige", 0xf5f5dc),
        ("bisque", 0xffe4c4), ("black", 0x000000), ("blanchedalmond", 0xffebcd),
        ("blue", 0x0000ff), ("blueviolet", 0x8a2be2), ("brown", 0xa52a2a),
        ("burlywood", 0xdeb887), ("cadetblue", 0x5f9ea0), ("chartreuse", 0x7fff00),
        ("chocolate", 0xd2691e), ("coral", 0xff7f50), ("cornflowerblue", 0x6495ed),
        ("cornsilk", 0xfff8dc), ("crimson", 0xdc143c), ("cyan", 0x00ffff),
        ("darkblue", 0x00008b), ("darkcyan", 0x008b8b), ("darkgoldenrod", 0xb8860b),
        ("darkgray", 0xa9a9a9), ("darkgrey", 0xa9a9a9), ("darkgreen", 0x006400),
        ("darkkhaki", 0xbdb76b), ("darkmagenta", 0x8b008b), ("darkolivegreen", 0x556b2f),
        ("darkorange", 0xff8c00), ("darkorchid", 0x9932cc), ("darkred", 0x8b0000),
        ("darksalmon", 0xe9967a), ("darkseagreen", 0x8fbc8f), ("darkslateblue", 0x483d8b),
        ("darkslategray", 0x2f4f4f), ("darkslategrey", 0x2f4f4f), ("darkturquoise", 0x00ced1),
        ("darkviolet", 0x9400d3), ("deeppink", 0xff1493), ("deepskyblue", 0x00bfff),
        ("dimgray", 0x696969), ("dimgrey", 0x696969), ("dodgerblue", 0x1e90ff),
        ("firebrick", 0xb22222), ("floralwhite", 0xfffaf0), ("forestgreen", 0x228b22),
        ("fuchsia", 0xff00ff), ("gainsboro", 0xdcdcdc), ("ghostwhite", 0xf8f8ff),
        ("gold", 0xffd700), ("goldenrod", 0xdaa520), ("gray", 0x808080), ("grey", 0x808080),
        ("green", 0x008000), ("greenyellow", 0xadff2f), ("honeydew", 0xf0fff0),
        ("hotpink", 0xff69b4), ("indianred", 0xcd5c5c), ("indigo", 0x4b0082),
        ("ivory", 0xfffff0), ("khaki", 0xf0e68c), ("lavender", 0xe6e6fa),
        ("lavenderblush", 0xfff0f5), ("lawngreen", 0x7cfc00), ("lemonchiffon", 0xfffacd),
        ("lightblue", 0xadd8e6), ("lightcoral", 0xf08080), ("lightcyan", 0xe0ffff),
        ("lightgoldenrodyellow", 0xfafad2), ("lightgray", 0xd3d3d3), ("lightgrey", 0xd3d3d3),
        ("lightgreen", 0x90ee90), ("lightpink", 0xffb6c1), ("lightsalmon", 0xffa07a),
        ("lightseagreen", 0x20b2aa), ("lightskyblue", 0x87cefa), ("lightslategray", 0x778899),
        ("lightslategrey", 0x778899), ("lightsteelblue", 0xb0c4de), ("lightyellow", 0xffffe0),
        ("lime", 0x00ff00), ("limegreen", 0x32cd32), ("linen", 0xfaf0e6),
        ("magenta", 0xff00ff), ("maroon", 0x800000), ("mediumaquamarine", 0x66cdaa),
        ("mediumblue", 0x0000cd), ("mediumorchid", 0xba55d3), ("mediumpurple", 0x9370db),
        ("mediumseagreen", 0x3cb371), ("mediumslateblue", 0x7b68ee), ("mediumspringgreen", 0x00fa9a),
        ("mediumturquoise", 0x48d1cc), ("mediumvioletred", 0xc71585), ("midnightblue", 0x191970),
        ("mintcream", 0xf5fffa), ("mistyrose", 0xffe4e1), ("moccasin", 0xffe4b5),
        ("navajowhite", 0xffdead), ("navy", 0x000080), ("oldlace", 0xfdf5e6),
        ("olive", 0x808000), ("olivedrab", 0x6b8e23), ("orange", 0xffa500),
        ("orangered", 0xff4500), ("orchid", 0xda70d6), ("palegoldenrod", 0xeee8aa),
        ("palegreen", 0x98fb98), ("paleturquoise", 0xafeeee), ("palevioletred", 0xdb7093),
        ("papayawhip", 0xffefd5), ("peachpuff", 0xffdab9), ("peru", 0xcd853f),
        ("pink", 0xffc0cb), ("plum", 0xdda0dd), ("powderblue", 0xb0e0e6),
        ("purple", 0x800080), ("rebeccapurple", 0x663399), ("red", 0xff0000),
        ("rosybrown", 0xbc8f8f), ("royalblue", 0x4169e1), ("saddlebrown", 0x8b4513),
        ("salmon", 0xfa8072), ("sandybrown", 0xf4a460), ("seagreen", 0x2e8b57),
        ("seashell", 0xfff5ee), ("sienna", 0xa0522d), ("silver", 0xc0c0c0),
        ("skyblue", 0x87ceeb), ("slateblue", 0x6a5acd), ("slategray", 0x708090),
        ("slategrey", 0x708090), ("snow", 0xfffafa), ("springgreen", 0x00ff7f),
        ("steelblue", 0x4682b4), ("tan", 0xd2b48c), ("teal", 0x008080),
        ("thistle", 0xd8bfd8), ("tomato", 0xff6347), ("turquoise", 0x40e0d0),
        ("violet", 0xee82ee), ("wheat", 0xf5deb3), ("white", 0xffffff),
        ("whitesmoke", 0xf5f5f5), ("yellow", 0xffff00), ("yellowgreen", 0x9acd32),
    ];
    COLORS
        .iter()
        .find(|(n, _)| *n == name)
        .map(|(_, v)| Rgba::opaque_hex(*v))
}

impl Rgba {
    pub const fn opaque_hex(v: u32) -> Self {
        Self {
            r: ((v >> 16) & 0xff) as u8,
            g: ((v >> 8) & 0xff) as u8,
            b: (v & 0xff) as u8,
            a: 255,
        }
    }
}

/// Parse a CSS length to pixels. `em_base` is the font size for `em`, `root`
/// is used for `rem`; viewport units use `vw`/`vh`.
pub fn parse_length(value: &str, em_base: i32, root: i32, vw: i32, vh: i32) -> Option<i32> {
    let t = value.trim().to_ascii_lowercase();
    if t == "0" {
        return Some(0);
    }
    // Clamp CSS lengths so hostile or extreme values cannot overflow layout.
    let clamp_px = |n: f32| -> i32 { (n as i32).clamp(-100_000, 100_000) };
    if let Some(v) = t.strip_suffix("px") {
        return parse_num(v).map(clamp_px);
    }
    if let Some(v) = t.strip_suffix("rem") {
        return parse_num(v).map(|n| clamp_px(n * root as f32));
    }
    if let Some(v) = t.strip_suffix("em") {
        return parse_num(v).map(|n| clamp_px(n * em_base as f32));
    }
    if let Some(v) = t.strip_suffix("pt") {
        return parse_num(v).map(|n| clamp_px(n * 1.3333));
    }
    if let Some(v) = t.strip_suffix("pc") {
        return parse_num(v).map(|n| clamp_px(n * 16.0));
    }
    if let Some(v) = t.strip_suffix("in") {
        return parse_num(v).map(|n| clamp_px(n * 96.0));
    }
    if let Some(v) = t.strip_suffix("cm") {
        return parse_num(v).map(|n| clamp_px(n * 37.8));
    }
    if let Some(v) = t.strip_suffix("mm") {
        return parse_num(v).map(|n| clamp_px(n * 3.78));
    }
    if let Some(v) = t.strip_suffix("vw") {
        return parse_num(v).map(|n| clamp_px(n * vw as f32 / 100.0));
    }
    if let Some(v) = t.strip_suffix("vh") {
        return parse_num(v).map(|n| clamp_px(n * vh as f32 / 100.0));
    }
    if let Some(v) = t.strip_suffix("vmin") {
        return parse_num(v).map(|n| clamp_px(n * vw.min(vh) as f32 / 100.0));
    }
    if let Some(v) = t.strip_suffix("vmax") {
        return parse_num(v).map(|n| clamp_px(n * vw.max(vh) as f32 / 100.0));
    }
    parse_num(&t).map(clamp_px)
}

pub fn parse_size(value: &str, em_base: i32, root: i32, vw: i32, vh: i32) -> Option<Size> {
    let t = value.trim().to_ascii_lowercase();
    match t.as_str() {
        "auto" | "none" | "fit-content" | "max-content" | "min-content" | "content" => {
            return Some(Size::Auto)
        }
        _ => {}
    }
    if let Some(v) = t.strip_suffix('%') {
        return parse_num(v).map(|n| Size::Percent((n as i32).clamp(-10_000, 10_000)));
    }
    parse_length(&t, em_base, root, vw, vh).map(Size::Px)
}

pub fn parse_gradient(value: &str) -> Option<(Rgba, Rgba, bool)> {
    let lower = value.to_ascii_lowercase();
    let start = lower.find("linear-gradient(")?;
    let open = start + "linear-gradient".len();
    let b = value.as_bytes();
    let mut depth = 0i32;
    let mut end = None;
    for i in open..b.len() {
        match b[i] {
            b'(' => depth += 1,
            b')' => {
                depth -= 1;
                if depth == 0 {
                    end = Some(i);
                    break;
                }
            }
            _ => {}
        }
    }
    let end = end?;
    let inner = &value[open + 1..end];
    let parts = split_top_level(inner, ',');
    let mut colors: Vec<Rgba> = Vec::new();
    let mut horizontal = false;
    for part in parts {
        let p = part.trim();
        let pl = p.to_ascii_lowercase();
        if colors.is_empty() && (pl.starts_with("to ") || pl.contains("deg") || pl.contains("turn") || pl.contains("rad")) {
            horizontal = pl.contains("right") || pl.contains("left") || pl.contains("90deg") || pl.contains("270deg") || pl.contains("0.25turn") || pl.contains("0.75turn");
            continue;
        }
        // A colour stop may have a trailing position ("#fff 20%").
        let toks = split_tokens(p);
        if let Some(first) = toks.first() {
            if let Some(c) = parse_color(first) {
                colors.push(c);
            } else if let Some(c) = parse_color(p) {
                colors.push(c);
            }
        }
    }
    if colors.is_empty() {
        return None;
    }
    let first = colors[0];
    let last = *colors.last().unwrap_or(&first);
    Some((first, last, horizontal))
}

// ---------------------------------------------------------------------------
// Declaration application
// ---------------------------------------------------------------------------

#[derive(Clone, Debug)]
pub struct ApplyCtx {
    pub root_font: i32,
    pub vw: i32,
    pub vh: i32,
    pub parent: ComputedStyle,
}

fn four_sides(tokens: &[String]) -> Option<[String; 4]> {
    match tokens.len() {
        1 => Some([tokens[0].clone(), tokens[0].clone(), tokens[0].clone(), tokens[0].clone()]),
        2 => Some([
            tokens[0].clone(),
            tokens[1].clone(),
            tokens[0].clone(),
            tokens[1].clone(),
        ]),
        3 => Some([
            tokens[0].clone(),
            tokens[1].clone(),
            tokens[2].clone(),
            tokens[1].clone(),
        ]),
        4 => Some([
            tokens[0].clone(),
            tokens[1].clone(),
            tokens[2].clone(),
            tokens[3].clone(),
        ]),
        _ => None,
    }
}

fn parse_four_sizes(
    value: &str,
    allow_auto: bool,
    em: i32,
    ctx: &ApplyCtx,
) -> Option<[Size; 4]> {
    let tokens = split_tokens(value);
    let sides = four_sides(&tokens)?;
    let mut out = [Size::Px(0); 4];
    for i in 0..4 {
        let sz = parse_size(&sides[i], em, ctx.root_font, ctx.vw, ctx.vh)?;
        out[i] = if !allow_auto && sz.is_auto() { Size::Px(0) } else { sz };
    }
    Some(out)
}

fn parse_border_width_token(tok: &str, em: i32, ctx: &ApplyCtx) -> Option<i32> {
    match tok.trim().to_ascii_lowercase().as_str() {
        "thin" => Some(1),
        "medium" => Some(3),
        "thick" => Some(5),
        _ => parse_length(tok, em, ctx.root_font, ctx.vw, ctx.vh).map(|v| v.max(0)),
    }
}

fn parse_border_style_token(tok: &str) -> Option<BorderStyle> {
    match tok.trim().to_ascii_lowercase().as_str() {
        "none" | "hidden" => Some(BorderStyle::None),
        "solid" => Some(BorderStyle::Solid),
        "dashed" => Some(BorderStyle::Dashed),
        "dotted" => Some(BorderStyle::Dotted),
        // Double/ridge/groove/inset/outset approximated as solid.
        "double" | "ridge" | "groove" | "inset" | "outset" => Some(BorderStyle::Solid),
        _ => None,
    }
}

fn apply_border_side(s: &mut ComputedStyle, side: usize, value: &str, ctx: &ApplyCtx) {
    let tokens = split_tokens(value);
    if tokens.is_empty() {
        return;
    }
    if tokens.len() == 1 && tokens[0].eq_ignore_ascii_case("inherit") {
        s.border_width[side] = ctx.parent.border_width[side];
        s.border_style[side] = ctx.parent.border_style[side];
        s.border_color[side] = ctx.parent.border_color[side];
        return;
    }
    let mut width: Option<i32> = None;
    let mut style: Option<BorderStyle> = None;
    let mut color: Option<Rgba> = None;
    for tok in &tokens {
        if let Some(st) = parse_border_style_token(tok) {
            style = Some(st);
        } else if let Some(w) = parse_border_width_token(tok, s.font_size, ctx) {
            width = Some(w);
        } else if tok.eq_ignore_ascii_case("currentcolor") {
            color = Some(s.color);
        } else if let Some(c) = parse_color(tok) {
            color = Some(c);
        }
    }
    if let Some(w) = width {
        s.border_width[side] = w;
    }
    if let Some(st) = style {
        s.border_style[side] = st;
    }
    if let Some(c) = color {
        s.border_color[side] = c;
    }
    if width.is_none() && style.is_none() && color.is_none() {
        return;
    }
    // CSS defaults when omitted: medium width, currentColor colour.
    if s.border_style[side] != BorderStyle::None {
        if s.border_width[side] == 0 {
            s.border_width[side] = 3;
        }
        if s.border_color[side].is_transparent() {
            s.border_color[side] = s.color;
        }
    }
}

fn parse_grid_track(tok: &str, ctx: &ApplyCtx) -> GridTrack {
    let t = tok.trim().to_ascii_lowercase();
    if t == "auto" || t == "min-content" || t == "max-content" || t == "subgrid" {
        return GridTrack::Auto;
    }
    if let Some(v) = t.strip_suffix("fr") {
        return parse_num(v).map(|n| GridTrack::Fr((n * 100.0) as u16)).unwrap_or(GridTrack::Auto);
    }
    if let Some(v) = t.strip_suffix('%') {
        return parse_num(v).map(|n| GridTrack::Percent(n as i32)).unwrap_or(GridTrack::Auto);
    }
    if t.starts_with("minmax(") && t.ends_with(')') {
        let inner = &t[7..t.len() - 1];
        let parts = split_top_level(inner, ',');
        if parts.len() == 2 {
            let b = parse_grid_track(parts[1], ctx);
            if !matches!(b, GridTrack::Auto) {
                return b;
            }
            return parse_grid_track(parts[0], ctx);
        }
    }
    if t.starts_with("min(") || t.starts_with("max(") || t.starts_with("clamp(") {
        return GridTrack::Auto;
    }
    parse_length(&t, 16, ctx.root_font, ctx.vw, ctx.vh)
        .map(|v| GridTrack::Px(v.max(0)))
        .unwrap_or(GridTrack::Auto)
}

fn parse_grid_cols(value: &str, ctx: &ApplyCtx) -> GridCols {
    let mut tracks = [GridTrack::Auto; 6];
    let mut count = 0usize;
    for tok in split_tokens(value) {
        let lower = tok.to_ascii_lowercase();
        if let Some(inner) = lower.strip_prefix("repeat(").and_then(|s| s.strip_suffix(')')) {
            let parts = split_top_level(inner, ',');
            if parts.len() != 2 {
                return GridCols::None;
            }
            let count_tok = parts[0].trim();
            let track_tok = parts[1].trim();
            if count_tok == "auto-fit" || count_tok == "auto-fill" {
                let min_px = if track_tok.starts_with("minmax(") && track_tok.ends_with(')') {
                    let mp = split_top_level(&track_tok[7..track_tok.len() - 1], ',');
                    mp.first()
                        .and_then(|v| parse_length(v.trim(), 16, ctx.root_font, ctx.vw, ctx.vh))
                        .unwrap_or(200)
                } else {
                    parse_length(track_tok, 16, ctx.root_font, ctx.vw, ctx.vh).unwrap_or(200)
                };
                return GridCols::AutoFit { min_px: min_px.max(40) };
            }
            let n: usize = match count_tok.parse() {
                Ok(v) => v,
                Err(_) => continue,
            };
            let tr = parse_grid_track(track_tok, ctx);
            for _ in 0..n.min(6) {
                if count < 6 {
                    tracks[count] = tr;
                    count += 1;
                }
            }
        } else {
            if count < 6 {
                tracks[count] = parse_grid_track(&tok, ctx);
                count += 1;
            }
        }
    }
    if count == 0 {
        GridCols::None
    } else {
        GridCols::Tracks { count: count as u8, tracks }
    }
}

fn parse_flex_shorthand(s: &mut ComputedStyle, value: &str, ctx: &ApplyCtx) {
    let lower = value.trim().to_ascii_lowercase();
    match lower.as_str() {
        "none" => {
            s.flex_grow = 0;
            s.flex_shrink = 0;
            s.flex_basis = Size::Auto;
            return;
        }
        "auto" => {
            s.flex_grow = 100;
            s.flex_shrink = 100;
            s.flex_basis = Size::Auto;
            return;
        }
        "initial" => {
            s.flex_grow = 0;
            s.flex_shrink = 100;
            s.flex_basis = Size::Auto;
            return;
        }
        _ => {}
    }
    let tokens = split_tokens(value);
    if tokens.is_empty() {
        return;
    }
    let mut grow: Option<u16> = None;
    let mut shrink: Option<u16> = None;
    let mut basis: Option<Size> = None;
    for tok in &tokens {
        let t = tok.trim();
        if t.eq_ignore_ascii_case("auto") || t.eq_ignore_ascii_case("content") {
            basis = Some(Size::Auto);
            continue;
        }
        if let Some(n) = parse_num(t) {
            if grow.is_none() {
                grow = Some((n.max(0.0) * 100.0).min(1000.0) as u16);
            } else if shrink.is_none() {
                shrink = Some((n.max(0.0) * 100.0).min(1000.0) as u16);
            }
            continue;
        }
        if let Some(sz) = parse_size(t, s.font_size, ctx.root_font, ctx.vw, ctx.vh) {
            basis = Some(sz);
        }
    }
    if let Some(g) = grow {
        s.flex_grow = g;
    }
    if let Some(sh) = shrink {
        s.flex_shrink = sh;
    } else {
        s.flex_shrink = 100;
    }
    if let Some(b) = basis {
        s.flex_basis = b;
    } else if grow.is_some() || s.flex_basis.is_auto() {
        // `flex: 1` means `1 1 0%`; a pure basis value keeps its grow/shrink.
        if grow.is_some() {
            s.flex_basis = Size::Px(0);
        }
    }
}

fn parse_font_shorthand(s: &mut ComputedStyle, value: &str, ctx: &ApplyCtx) {
    let lower = value.trim().to_ascii_lowercase();
    if lower == "inherit" {
        s.font_size = ctx.parent.font_size;
        s.bold = ctx.parent.bold;
        s.mono = ctx.parent.mono;
        s.line_height = ctx.parent.line_height;
        return;
    }
    let tokens = split_tokens(value);
    let mut i = 0usize;
    let mut new_size: Option<i32> = None;
    let mut new_weight: Option<bool> = None;
    let mut new_lh: Option<LineHeight> = None;
    while i < tokens.len() {
        let t = tokens[i].trim();
        let tl = t.to_ascii_lowercase();
        match tl.as_str() {
            "bold" | "bolder" => {
                new_weight = Some(true);
                i += 1;
                continue;
            }
            "normal" | "italic" | "oblique" | "small-caps" => {
                i += 1;
                continue;
            }
            _ => {}
        }
        if let Some(n) = parse_num(&tl) {
            // Numeric weight before the size token.
            if new_size.is_none() {
                new_weight = Some(n >= 600.0);
                i += 1;
                continue;
            }
        }
        // Try `size` or `size/line-height`.
        let (size_part, lh_part) = match t.split_once('/') {
            Some((a, b)) => (a, Some(b)),
            None => (t, None),
        };
        let parsed_size = parse_font_size_value(size_part, s.font_size, ctx);
        if let Some(px) = parsed_size {
            new_size = Some(px);
            if let Some(lh) = lh_part {
                new_lh = parse_line_height(lh, px, ctx);
            }
            i += 1;
            break;
        }
        i += 1;
    }
    if let Some(px) = new_size {
        s.font_size = px;
        if let Some(b) = new_weight {
            s.bold = b;
        }
        if let Some(lh) = new_lh {
            s.line_height = lh;
        }
        // Remaining tokens are the font family list.
        let mut mono = false;
        for tok in &tokens[i..] {
            let tl = tok.to_ascii_lowercase();
            if tl.contains("mono") || tl.contains("courier") || tl.contains("consolas") || tl.contains("menlo") || tl.contains("monaco") {
                mono = true;
            }
        }
        if i < tokens.len() {
            s.mono = mono;
        }
    }
}

fn parse_font_size_value(value: &str, em: i32, ctx: &ApplyCtx) -> Option<i32> {
    let t = value.trim().to_ascii_lowercase();
    let kw = match t.as_str() {
        "xx-small" => Some(9),
        "x-small" => Some(10),
        "small" => Some(13),
        "medium" => Some(16),
        "large" => Some(20),
        "x-large" => Some(26),
        "xx-large" => Some(32),
        "xxx-large" => Some(40),
        "smaller" => Some(((em as f32) * 0.83) as i32),
        "larger" => Some(((em as f32) * 1.2) as i32),
        _ => None,
    };
    if let Some(v) = kw {
        return Some(v);
    }
    if let Some(p) = t.strip_suffix('%') {
        return parse_num(p).map(|n| ((em as f32) * n / 100.0) as i32);
    }
    parse_length(&t, em, ctx.root_font, ctx.vw, ctx.vh)
}

fn parse_line_height(value: &str, font_size: i32, ctx: &ApplyCtx) -> Option<LineHeight> {
    let t = value.trim().to_ascii_lowercase();
    if t == "normal" {
        return Some(LineHeight::Normal);
    }
    if let Some(p) = t.strip_suffix('%') {
        return parse_num(p).map(|n| LineHeight::Percent(n as i32));
    }
    // Unitless number.
    if let Some(n) = parse_num(&t) {
        if n > 0.0 && n < 20.0 {
            return Some(LineHeight::Percent((n * 100.0) as i32));
        }
    }
    parse_length(&t, font_size, ctx.root_font, ctx.vw, ctx.vh)
        .map(|v| LineHeight::Px(v.clamp(8, 400)))
}

fn apply_inherit(s: &mut ComputedStyle, prop: &str, ctx: &ApplyCtx) -> bool {
    let p = &ctx.parent;
    match prop {
        "color" => s.color = p.color,
        "background-color" | "background" | "background-image" => {
            s.background = p.background;
            s.gradient = p.gradient;
        }
        "font-size" => s.font_size = p.font_size,
        "font-weight" => s.bold = p.bold,
        "font-family" => s.mono = p.mono,
        "line-height" => s.line_height = p.line_height,
        "text-align" => s.text_align = p.text_align,
        "white-space" => s.white_space = p.white_space,
        "text-transform" => s.text_transform = p.text_transform,
        "text-decoration" | "text-decoration-line" => {
            s.underline = p.underline;
            s.line_through = p.line_through;
        }
        "display" => s.display = p.display,
        "position" => s.position = p.position,
        "width" => s.width = p.width,
        "height" => s.height = p.height,
        "min-width" => s.min_width = p.min_width,
        "max-width" => s.max_width = p.max_width,
        "min-height" => s.min_height = p.min_height,
        "max-height" => s.max_height = p.max_height,
        "margin" | "margin-top" | "margin-right" | "margin-bottom" | "margin-left" => {
            s.margin = p.margin;
        }
        "padding" | "padding-top" | "padding-right" | "padding-bottom" | "padding-left" => {
            s.padding = p.padding;
        }
        "border" | "border-top" | "border-right" | "border-bottom" | "border-left" => {
            s.border_width = p.border_width;
            s.border_style = p.border_style;
            s.border_color = p.border_color;
        }
        "border-radius" => s.border_radius = p.border_radius,
        "gap" | "row-gap" | "column-gap" => {
            s.row_gap = p.row_gap;
            s.col_gap = p.col_gap;
        }
        "list-style" | "list-style-type" => s.list_style = p.list_style,
        _ => return false,
    }
    true
}

fn initial_only(s: &mut ComputedStyle, prop: &str) {
    let def = ComputedStyle::default();
    match prop {
        "color" => s.color = def.color,
        "background-color" | "background" | "background-image" => {
            s.background = Rgba::TRANSPARENT;
            s.gradient = None;
        }
        "display" => s.display = def.display,
        "width" => s.width = Size::Auto,
        "height" => s.height = Size::Auto,
        "margin" | "margin-top" | "margin-right" | "margin-bottom" | "margin-left" => {
            s.margin = def.margin;
        }
        "padding" | "padding-top" | "padding-right" | "padding-bottom" | "padding-left" => {
            s.padding = def.padding;
        }
        "border" | "border-top" | "border-right" | "border-bottom" | "border-left" => {
            s.border_width = def.border_width;
            s.border_style = def.border_style;
            s.border_color = def.border_color;
        }
        "font-size" => s.font_size = def.font_size,
        "font-weight" => s.bold = false,
        "text-align" => s.text_align = TextAlign::Left,
        "text-transform" => s.text_transform = TextTransform::None,
        "text-decoration" | "text-decoration-line" => {
            s.underline = false;
            s.line_through = false;
        }
        "white-space" => s.white_space = WhiteSpace::Normal,
        "position" => s.position = Position::Static,
        _ => {}
    }
}

/// Apply one CSS declaration to a computed style. Returns true when the
/// property was recognised.
pub fn apply_declaration(s: &mut ComputedStyle, prop: &str, value: &str, ctx: &ApplyCtx) -> bool {
    let value = value.trim();
    if value.is_empty() {
        return false;
    }
    let vl = value.to_ascii_lowercase();
    if vl == "inherit" {
        if apply_inherit(s, prop, ctx) {
            return true;
        }
    } else if vl == "initial" {
        initial_only(s, prop);
        return true;
    } else if vl == "unset" {
        if apply_inherit(s, prop, ctx) {
            return true;
        }
        initial_only(s, prop);
        return true;
    }

    let em = s.font_size;
    let root = ctx.root_font;
    let vw = ctx.vw;
    let vh = ctx.vh;

    match prop {
        "display" => {
            s.display = match vl.as_str() {
                "none" => Display::None,
                "block" | "flow-root" => Display::Block,
                "inline" => Display::Inline,
                "inline-block" => Display::InlineBlock,
                "flex" | "-webkit-flex" | "-ms-flexbox" => Display::Flex,
                "inline-flex" | "-webkit-inline-flex" | "-ms-inline-flexbox" => Display::InlineFlex,
                "grid" | "-ms-grid" => Display::Grid,
                "inline-grid" => Display::InlineGrid,
                "table" => Display::Table,
                "inline-table" => Display::InlineTable,
                "table-row-group" => Display::TableRowGroup,
                "table-header-group" => Display::TableHeaderGroup,
                "table-footer-group" => Display::TableFooterGroup,
                "table-row" => Display::TableRow,
                "table-cell" => Display::TableCell,
                "list-item" => Display::ListItem,
                "table-caption" | "table-column" | "table-column-group" => Display::Block,
                _ => return false,
            };
            true
        }
        "position" => {
            s.position = match vl.as_str() {
                "static" => Position::Static,
                "relative" | "sticky" => Position::Relative,
                "absolute" => Position::Absolute,
                "fixed" => Position::Fixed,
                _ => return false,
            };
            true
        }
        "color" => {
            if let Some(c) = parse_color(value) {
                s.color = c;
                true
            } else {
                false
            }
        }
        "background-color" => {
            if let Some(c) = parse_color(value) {
                s.background = c;
                true
            } else if vl == "none" {
                s.background = Rgba::TRANSPARENT;
                true
            } else {
                false
            }
        }
        "background-image" => {
            if vl == "none" {
                s.gradient = None;
                true
            } else if let Some(g) = parse_gradient(value) {
                s.gradient = Some(g);
                true
            } else {
                true
            }
        }
        "background" => {
            s.background = Rgba::TRANSPARENT;
            s.gradient = parse_gradient(value);
            let tokens = split_tokens(value);
            let mut any = false;
            for tok in &tokens {
                if let Some(c) = parse_color(tok) {
                    s.background = c;
                    any = true;
                }
                if tok.eq_ignore_ascii_case("none") {
                    s.background = Rgba::TRANSPARENT;
                    s.gradient = None;
                    any = true;
                }
            }
            any || s.gradient.is_some() || !tokens.is_empty()
        }
        "font-size" => {
            if let Some(px) = parse_font_size_value(value, em, ctx) {
                s.font_size = px.clamp(8, 96);
                true
            } else {
                false
            }
        }
        "font-weight" => {
            s.bold = match vl.as_str() {
                "normal" | "lighter" => false,
                "bold" | "bolder" => true,
                _ => parse_num(&vl).map(|n| n >= 600.0).unwrap_or(s.bold),
            };
            true
        }
        "font-family" => {
            s.mono = vl.contains("mono")
                || vl.contains("courier")
                || vl.contains("consolas")
                || vl.contains("menlo")
                || vl.contains("monaco");
            true
        }
        "font-style" | "font-variant" | "font-stretch" => true,
        "line-height" => {
            if let Some(lh) = parse_line_height(value, s.font_size, ctx) {
                s.line_height = lh;
                true
            } else {
                false
            }
        }
        "font" => {
            parse_font_shorthand(s, value, ctx);
            true
        }
        "text-align" => {
            s.text_align = match vl.as_str() {
                "left" | "start" | "justify" => TextAlign::Left,
                "center" | "-webkit-center" => TextAlign::Center,
                "right" | "end" | "-webkit-right" => TextAlign::Right,
                _ => return false,
            };
            true
        }
        "text-decoration" | "text-decoration-line" => {
            if vl == "none" {
                s.underline = false;
                s.line_through = false;
            } else {
                if vl.contains("underline") {
                    s.underline = true;
                }
                if vl.contains("line-through") {
                    s.line_through = true;
                }
            }
            true
        }
        "white-space" => {
            s.white_space = match vl.as_str() {
                "normal" => WhiteSpace::Normal,
                "nowrap" => WhiteSpace::NoWrap,
                "pre" => WhiteSpace::Pre,
                "pre-wrap" | "break-spaces" => WhiteSpace::PreWrap,
                "pre-line" => WhiteSpace::PreLine,
                _ => return false,
            };
            true
        }
        "text-transform" => {
            s.text_transform = match vl.as_str() {
                "uppercase" => TextTransform::Uppercase,
                "lowercase" => TextTransform::Lowercase,
                "capitalize" => TextTransform::Capitalize,
                "none" => TextTransform::None,
                _ => return false,
            };
            true
        }
        "width" | "height" | "min-width" | "max-width" | "min-height" | "max-height" => {
            let explicit_none = vl == "none";
            let Some(sz) = parse_size(value, em, root, vw, vh) else {
                return false;
            };
            match prop {
                "width" => s.width = sz,
                "height" => s.height = sz,
                "min-width" => s.min_width = if sz.is_auto() { Size::Px(0) } else { sz },
                "min-height" => s.min_height = if sz.is_auto() { Size::Px(0) } else { sz },
                "max-width" => s.max_width = if explicit_none { Size::Auto } else { sz },
                "max-height" => s.max_height = if explicit_none { Size::Auto } else { sz },
                _ => {}
            }
            true
        }
        "box-sizing" => {
            s.border_box = vl == "border-box";
            true
        }
        "margin" => {
            if let Some(v) = parse_four_sizes(value, true, em, ctx) {
                s.margin = v;
                true
            } else {
                false
            }
        }
        "margin-top" | "margin-right" | "margin-bottom" | "margin-left" => {
            let side = match prop {
                "margin-top" => 0,
                "margin-right" => 1,
                "margin-bottom" => 2,
                _ => 3,
            };
            if let Some(sz) = parse_size(value, em, root, vw, vh) {
                s.margin[side] = sz;
                true
            } else {
                false
            }
        }
        "margin-inline" | "margin-block" => {
            let tokens = split_tokens(value);
            if tokens.is_empty() || tokens.len() > 2 {
                return false;
            }
            let a = parse_size(&tokens[0], em, root, vw, vh);
            let b = if tokens.len() == 2 { parse_size(&tokens[1], em, root, vw, vh) } else { a };
            let (Some(a), Some(b)) = (a, b) else { return false };
            if prop == "margin-inline" {
                s.margin[3] = a;
                s.margin[1] = b;
            } else {
                s.margin[0] = a;
                s.margin[2] = b;
            }
            true
        }
        "padding" => {
            if let Some(v) = parse_four_sizes(value, false, em, ctx) {
                s.padding = v;
                true
            } else {
                false
            }
        }
        "padding-top" | "padding-right" | "padding-bottom" | "padding-left" => {
            let side = match prop {
                "padding-top" => 0,
                "padding-right" => 1,
                "padding-bottom" => 2,
                _ => 3,
            };
            if let Some(sz) = parse_size(value, em, root, vw, vh) {
                s.padding[side] = if sz.is_auto() { Size::Px(0) } else { sz };
                true
            } else {
                false
            }
        }
        "padding-inline" | "padding-block" => {
            let tokens = split_tokens(value);
            if tokens.is_empty() || tokens.len() > 2 {
                return false;
            }
            let a = parse_size(&tokens[0], em, root, vw, vh).map(|s| if s.is_auto() { Size::Px(0) } else { s });
            let b = if tokens.len() == 2 {
                parse_size(&tokens[1], em, root, vw, vh).map(|s| if s.is_auto() { Size::Px(0) } else { s })
            } else {
                a
            };
            let (Some(a), Some(b)) = (a, b) else { return false };
            if prop == "padding-inline" {
                s.padding[3] = a;
                s.padding[1] = b;
            } else {
                s.padding[0] = a;
                s.padding[2] = b;
            }
            true
        }
        "border" => {
            for side in 0..4 {
                s.border_style[side] = BorderStyle::None;
                s.border_width[side] = 0;
                s.border_color[side] = s.color;
                apply_border_side(s, side, value, ctx);
            }
            true
        }
        "border-top" | "border-right" | "border-bottom" | "border-left" => {
            let side = match prop {
                "border-top" => 0,
                "border-right" => 1,
                "border-bottom" => 2,
                _ => 3,
            };
            s.border_style[side] = BorderStyle::None;
            s.border_width[side] = 0;
            s.border_color[side] = s.color;
            apply_border_side(s, side, value, ctx);
            true
        }
        "border-width" => {
            let tokens = split_tokens(value);
            let Some(sides) = four_sides(&tokens) else { return false };
            for i in 0..4 {
                if let Some(w) = parse_border_width_token(&sides[i], em, ctx) {
                    s.border_width[i] = w;
                }
            }
            true
        }
        "border-style" => {
            let tokens = split_tokens(value);
            let Some(sides) = four_sides(&tokens) else { return false };
            for i in 0..4 {
                if let Some(st) = parse_border_style_token(&sides[i]) {
                    s.border_style[i] = st;
                }
            }
            true
        }
        "border-color" => {
            let tokens = split_tokens(value);
            let Some(sides) = four_sides(&tokens) else { return false };
            for i in 0..4 {
                match parse_color(&sides[i]) {
                    Some(c) => s.border_color[i] = c,
                    None if sides[i].eq_ignore_ascii_case("currentcolor") => s.border_color[i] = s.color,
                    None => {}
                }
            }
            true
        }
        "border-top-width" | "border-right-width" | "border-bottom-width" | "border-left-width" => {
            let side = if prop.starts_with("border-top") { 0 } else if prop.starts_with("border-right") { 1 } else if prop.starts_with("border-bottom") { 2 } else { 3 };
            if let Some(w) = parse_border_width_token(value, em, ctx) {
                s.border_width[side] = w;
                true
            } else {
                false
            }
        }
        "border-top-style" | "border-right-style" | "border-bottom-style" | "border-left-style" => {
            let side = if prop.starts_with("border-top") { 0 } else if prop.starts_with("border-right") { 1 } else if prop.starts_with("border-bottom") { 2 } else { 3 };
            if let Some(st) = parse_border_style_token(value) {
                s.border_style[side] = st;
                true
            } else {
                false
            }
        }
        "border-top-color" | "border-right-color" | "border-bottom-color" | "border-left-color" => {
            let side = if prop.starts_with("border-top") { 0 } else if prop.starts_with("border-right") { 1 } else if prop.starts_with("border-bottom") { 2 } else { 3 };
            if vl == "currentcolor" {
                s.border_color[side] = s.color;
                true
            } else if let Some(c) = parse_color(value) {
                s.border_color[side] = c;
                true
            } else {
                false
            }
        }
        "border-radius" => {
            let first = split_top_level(value, '/').first().copied().unwrap_or(value);
            let tok = split_tokens(first).into_iter().next().unwrap_or_default();
            if let Some(px) = parse_length(&tok, em, root, vw, vh) {
                s.border_radius = px.max(0);
                true
            } else if let Some(p) = tok.strip_suffix('%') {
                let n = parse_num(p).unwrap_or(0.0);
                s.border_radius = if n >= 50.0 { 999 } else { (n as i32) / 4 };
                true
            } else {
                false
            }
        }
        "border-collapse" => {
            s.border_collapse = vl == "collapse";
            true
        }
        "border-spacing" => {
            if let Some(px) = parse_length(&split_tokens(value).into_iter().next().unwrap_or_default(), em, root, vw, vh) {
                s.border_spacing = px.max(0);
                true
            } else {
                false
            }
        }
        "overflow" | "overflow-x" | "overflow-y" => {
            if vl.contains("hidden") || vl.contains("clip") {
                s.overflow_hidden = true;
            } else if vl.contains("visible") {
                s.overflow_hidden = false;
            }
            true
        }
        "flex-direction" => {
            s.flex_direction = match vl.as_str() {
                "row" => FlexDirection::Row,
                "row-reverse" => FlexDirection::RowReverse,
                "column" => FlexDirection::Column,
                "column-reverse" => FlexDirection::ColumnReverse,
                _ => return false,
            };
            true
        }
        "flex-wrap" => {
            s.flex_wrap = match vl.as_str() {
                "nowrap" => FlexWrap::NoWrap,
                "wrap" => FlexWrap::Wrap,
                "wrap-reverse" => FlexWrap::WrapReverse,
                _ => return false,
            };
            true
        }
        "flex-flow" => {
            for tok in vl.split_whitespace() {
                match tok {
                    "row" => s.flex_direction = FlexDirection::Row,
                    "row-reverse" => s.flex_direction = FlexDirection::RowReverse,
                    "column" => s.flex_direction = FlexDirection::Column,
                    "column-reverse" => s.flex_direction = FlexDirection::ColumnReverse,
                    "nowrap" => s.flex_wrap = FlexWrap::NoWrap,
                    "wrap" => s.flex_wrap = FlexWrap::Wrap,
                    "wrap-reverse" => s.flex_wrap = FlexWrap::WrapReverse,
                    _ => {}
                }
            }
            true
        }
        "justify-content" => {
            s.justify = match vl.as_str() {
                "flex-start" | "start" | "left" | "normal" => Justify::Start,
                "center" => Justify::Center,
                "flex-end" | "end" | "right" => Justify::End,
                "space-between" => Justify::SpaceBetween,
                "space-around" => Justify::SpaceAround,
                "space-evenly" => Justify::SpaceEvenly,
                _ => return false,
            };
            true
        }
        "align-items" => {
            s.align_items = match vl.as_str() {
                "stretch" | "normal" => AlignItems::Stretch,
                "flex-start" | "start" | "self-start" => AlignItems::Start,
                "center" => AlignItems::Center,
                "flex-end" | "end" | "self-end" => AlignItems::End,
                "baseline" => AlignItems::Baseline,
                _ => return false,
            };
            true
        }
        "align-self" => {
            s.align_self = match vl.as_str() {
                "auto" => None,
                "stretch" | "normal" => Some(AlignItems::Stretch),
                "flex-start" | "start" | "self-start" => Some(AlignItems::Start),
                "center" => Some(AlignItems::Center),
                "flex-end" | "end" | "self-end" => Some(AlignItems::End),
                "baseline" => Some(AlignItems::Baseline),
                _ => return false,
            };
            true
        }
        "flex-grow" => {
            s.flex_grow = parse_num(&vl).map(|n| (n.max(0.0) * 100.0).min(1000.0) as u16).unwrap_or(s.flex_grow);
            true
        }
        "flex-shrink" => {
            s.flex_shrink = parse_num(&vl).map(|n| (n.max(0.0) * 100.0).min(1000.0) as u16).unwrap_or(s.flex_shrink);
            true
        }
        "flex-basis" => {
            if let Some(sz) = parse_size(value, em, root, vw, vh) {
                s.flex_basis = sz;
                true
            } else {
                false
            }
        }
        "flex" => {
            parse_flex_shorthand(s, value, ctx);
            true
        }
        "order" => {
            if let Ok(n) = vl.parse::<i32>() {
                s.order = n;
                true
            } else {
                false
            }
        }
        "gap" | "grid-gap" | "grid-row-gap" | "grid-column-gap" | "row-gap" | "column-gap" => {
            let tokens = split_tokens(value);
            if tokens.is_empty() || tokens.len() > 2 {
                return false;
            }
            let a = parse_length(&tokens[0], em, root, vw, vh);
            let b = if tokens.len() == 2 { parse_length(&tokens[1], em, root, vw, vh) } else { a };
            let (Some(a), Some(b)) = (a, b) else { return false };
            match prop {
                "row-gap" | "grid-row-gap" => s.row_gap = a.clamp(0, 10_000),
                "column-gap" | "grid-column-gap" => s.col_gap = a.clamp(0, 10_000),
                _ => {
                    s.row_gap = a.clamp(0, 10_000);
                    s.col_gap = b.clamp(0, 10_000);
                }
            }
            true
        }
        "grid-template-columns" | "grid-template" | "-ms-grid-columns" => {
            if vl == "none" {
                s.grid_cols = GridCols::None;
            } else {
                s.grid_cols = parse_grid_cols(value, ctx);
            }
            true
        }
        "grid-template-rows" | "grid-auto-flow" | "align-content" | "justify-items" | "justify-self" | "place-items" | "place-content" | "grid-column" | "grid-row" | "grid-area" | "grid-column-start" | "grid-column-end" => true,
        "list-style-type" => {
            s.list_style = match vl.as_str() {
                "none" => ListStyle::None,
                "disc" => ListStyle::Disc,
                "circle" => ListStyle::Circle,
                "square" => ListStyle::Square,
                "decimal" | "decimal-leading-zero" | "lower-alpha" | "upper-alpha" | "lower-roman" | "upper-roman" => ListStyle::Decimal,
                _ => return false,
            };
            true
        }
        "list-style" => {
            let mut style = None;
            for tok in split_tokens(value) {
                let tl = tok.to_ascii_lowercase();
                match tl.as_str() {
                    "none" => style = Some(ListStyle::None),
                    "disc" => style = Some(ListStyle::Disc),
                    "circle" => style = Some(ListStyle::Circle),
                    "square" => style = Some(ListStyle::Square),
                    "decimal" | "decimal-leading-zero" | "lower-alpha" | "upper-alpha" | "lower-roman" | "upper-roman" => style = Some(ListStyle::Decimal),
                    _ => {}
                }
            }
            if let Some(st) = style {
                s.list_style = st;
            }
            true
        }
        "list-style-image" => true,
        "top" | "right" | "bottom" | "left" => {
            if prop == "top" || prop == "left" {
                if let Some(sz) = parse_size(value, em, root, vw, vh) {
                    if prop == "top" { s.top = sz; } else { s.left = sz; }
                }
            }
            true
        }
        // Accepted but intentionally ignored properties.
        "opacity" | "z-index" | "float" | "clear" | "vertical-align" | "visibility" | "cursor"
        | "letter-spacing" | "word-spacing" | "text-indent" | "text-shadow" | "box-shadow"
        | "outline" | "outline-color" | "outline-style" | "outline-width" | "outline-offset"
        | "transition" | "transition-duration" | "transition-property" | "transform"
        | "transform-origin" | "animation" | "background-position" | "background-repeat"
        | "background-size" | "background-attachment" | "background-clip" | "background-origin"
        | "white-space-collapse" | "text-wrap" | "text-wrap-mode" | "text-wrap-style"
        | "pointer-events" | "user-select" | "appearance" | "-webkit-appearance" | "resize"
        | "object-fit" | "object-position" | "aspect-ratio" | "isolation" | "mix-blend-mode"
        | "filter" | "backdrop-filter" | "clip" | "clip-path" | "will-change" | "contain"
        | "content-visibility" | "direction" | "unicode-bidi" | "writing-mode" | "overflow-wrap"
        | "word-break" | "hyphens" | "tab-size" | "caret-color" | "accent-color" | "scroll-behavior"
        | "overscroll-behavior" | "touch-action" | "inset" | "inset-inline" | "inset-block"
        | "border-top-left-radius" | "border-top-right-radius" | "border-bottom-left-radius"
        | "border-bottom-right-radius" | "text-overflow" | "text-decoration-color"
        | "text-decoration-style" | "text-decoration-thickness" | "text-underline-offset"
        | "column-count" | "column-width" | "columns" | "break-inside"
        | "page-break-inside" | "flex-flow-wrap" | "inline-size" | "block-size" | "min-inline-size"
        | "max-inline-size" | "min-block-size" | "max-block-size" | "margin-trim"
        | "-webkit-line-clamp" | "-webkit-box-orient" | "-webkit-box-pack" | "-webkit-box-align"
        | "scroll-margin" | "scroll-margin-top" | "scroll-padding" | "scroll-snap-type" => true,
        _ => false,
    }
}

/// Replace `var(--name[, fallback])` references with custom property values.
pub fn substitute_vars(
    value: &str,
    vars: &alloc::collections::BTreeMap<String, String>,
) -> Option<String> {
    substitute_vars_depth(value, vars, 0)
}

fn substitute_vars_depth(
    value: &str,
    vars: &alloc::collections::BTreeMap<String, String>,
    depth: u8,
) -> Option<String> {
    if depth > 6 {
        return Some(value.to_string());
    }
    let mut out = String::with_capacity(value.len());
    let b = value.as_bytes();
    let mut i = 0usize;
    while i < b.len() {
        if b[i] == b'v' && i + 4 <= b.len() && value[i..].starts_with("var(") {
            // Find the matching close parenthesis.
            let open = i + 3;
            let mut level = 1i32;
            let mut j = open + 1;
            while j < b.len() && level > 0 {
                match b[j] {
                    b'(' => level += 1,
                    b')' => level -= 1,
                    _ => {}
                }
                j += 1;
            }
            if level != 0 {
                return None;
            }
            let inner = &value[open + 1..j - 1];
            let parts = split_top_level(inner, ',');
            let name = parts[0].trim();
            let replacement = if let Some(v) = vars.get(name) {
                let resolved = substitute_vars_depth(v, vars, depth + 1)?;
                resolved
            } else if parts.len() > 1 {
                let fallback = inner[parts[0].len() + 1..].trim();
                substitute_vars_depth(fallback, vars, depth + 1)?
            } else {
                return None;
            };
            out.push_str(&replacement);
            i = j;
        } else {
            let ch = value[i..].chars().next()?;
            out.push(ch);
            i += ch.len_utf8();
        }
    }
    Some(out)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::web::dom::parse_html;

    #[test]
    fn parses_rules_media_and_colors() {
        let css = r#"
            /* comment */ body { color: #333; background: rgb(250, 251, 252); }
            .card > h2, #main .lead:hover { color: rgba(255, 0, 0, 0.5) !important; }
            @media (max-width: 700px) { .card { display: block; } }
            @keyframes spin { from { transform: rotate(0deg); } to { transform: rotate(360deg); } }
            .x { color: hsl(120, 100%, 25%); background: linear-gradient(180deg, #111 0%, #333 100%); }
        "#;
        let rules = parse_stylesheet(css, Origin::Author, 0);
        assert_eq!(rules.len(), 4, "rules: {rules:?}");
        assert!(rules[1].selectors.len() == 1, "hover selector must be dropped");
        assert!(rules[2].media.as_ref().unwrap().matches(600, 400));
        assert!(!rules[2].media.as_ref().unwrap().matches(900, 400));
        assert_eq!(parse_color("#abc"), Some(Rgba::rgb(0xaa, 0xbb, 0xcc)));
        assert_eq!(parse_color("rgb(250, 251, 252)"), Some(Rgba::rgb(250, 251, 252)));
        assert_eq!(parse_color("hsl(120, 100%, 25%)"), Some(Rgba::rgb(0, 128, 0)));
        assert_eq!(parse_color("rebeccapurple"), Some(Rgba::rgb(0x66, 0x33, 0x99)));
        let grad = parse_gradient("linear-gradient(180deg, #111 0%, #333 100%)").unwrap();
        assert_eq!(grad.0, Rgba::rgb(0x11, 0x11, 0x11));
        assert_eq!(grad.1, Rgba::rgb(0x33, 0x33, 0x33));
        assert!(!grad.2);
    }

    #[test]
    fn selector_matching_handles_combinators_and_pseudos() {
        let dom = parse_html(
            "<div id=\"main\"><section class=\"card lead\"><h2>Titre</h2><p class=\"a\">Un</p><p>Deux</p></section></div>",
        );
        let find = |tag: &str| dom.find_first(tag).unwrap();
        let h2 = find("h2");
        let p1 = find("p");
        let sel = parse_selector_list("#main .card > h2").pop().unwrap();
        assert!(selector_matches(&dom, h2, &sel));
        let sel2 = parse_selector_list(".lead p:nth-child(2)").pop().unwrap();
        assert!(selector_matches(&dom, p1, &sel2));
        let not_first = parse_selector_list(".lead p:first-child").pop().unwrap();
        assert!(!selector_matches(&dom, p1, &not_first));
        let sel3 = parse_selector_list("h2 + p").pop().unwrap();
        // h2 is followed by p1 as next element sibling.
        assert!(selector_matches(&dom, p1, &sel3));
        let sel4 = parse_selector_list(".card p:nth-child(3)").pop().unwrap();
        let p2 = dom.nodes.iter().enumerate().filter(|(_, n)| n.tag() == Some("p")).nth(1).unwrap().0;
        assert!(selector_matches(&dom, p2, &sel4));
        let never = parse_selector_list("a:hover, p::before");
        assert!(never.is_empty());
    }

    #[test]
    fn declarations_shorthands_and_vars() {
        let parent = ComputedStyle::default();
        let ctx = ApplyCtx { root_font: 16, vw: 800, vh: 600, parent };
        let mut s = ComputedStyle::default();
        apply_declaration(&mut s, "margin", "10px 20px 5px", &ctx);
        assert_eq!(s.margin, [Size::Px(10), Size::Px(20), Size::Px(5), Size::Px(20)]);
        apply_declaration(&mut s, "padding", "1em 0.5em", &ctx);
        assert_eq!(s.padding, [Size::Px(16), Size::Px(8), Size::Px(16), Size::Px(8)]);
        apply_declaration(&mut s, "border", "1px solid #ddd", &ctx);
        assert_eq!(s.border_width, [1, 1, 1, 1]);
        assert_eq!(s.border_style[0], BorderStyle::Solid);
        apply_declaration(&mut s, "border-bottom", "2px solid red", &ctx);
        assert_eq!(s.border_width, [1, 1, 2, 1]);
        apply_declaration(&mut s, "border-radius", "8px", &ctx);
        assert_eq!(s.border_radius, 8);
        apply_declaration(&mut s, "display", "flex", &ctx);
        assert_eq!(s.display, Display::Flex);
        apply_declaration(&mut s, "justify-content", "space-between", &ctx);
        assert_eq!(s.justify, Justify::SpaceBetween);
        apply_declaration(&mut s, "flex", "1 0 220px", &ctx);
        assert_eq!((s.flex_grow, s.flex_shrink, s.flex_basis), (100, 0, Size::Px(220)));
        apply_declaration(&mut s, "grid-template-columns", "repeat(3, 1fr)", &ctx);
        match s.grid_cols {
            GridCols::Tracks { count, tracks } => {
                assert_eq!(count, 3);
                assert_eq!(tracks[0], GridTrack::Fr(100));
            }
            _ => panic!("grid tracks expected"),
        }
        let mut vars = alloc::collections::BTreeMap::new();
        vars.insert("--accent".to_string(), "#123456".to_string());
        let v = substitute_vars("1px solid var(--accent, red)", &vars).unwrap();
        assert_eq!(v, "1px solid #123456");
        assert_eq!(substitute_vars("var(--missing, 12px)", &vars).unwrap(), "12px");
    }
}
