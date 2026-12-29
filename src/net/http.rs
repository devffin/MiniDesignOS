//! HTTP client session state, URL parsing and the small HTML reader used by
//! the built-in browser. Everything here is portable and host-testable.

use alloc::string::{String, ToString};
use alloc::vec::Vec;

use super::Ipv4Addr;

pub const MAX_URL_LEN: usize = 220;
pub const MAX_BODY_BYTES: usize = 128 * 1024;
const MAX_REDIRECTS: u8 = 3;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum HttpState {
    Idle,
    Resolving,
    Connecting,
    Securing,
    Receiving,
    Done,
    Failed,
}

impl HttpState {
    pub const fn label(self) -> &'static str {
        match self {
            Self::Idle => "Prêt",
            Self::Resolving => "Résolution DNS…",
            Self::Connecting => "Connexion…",
            Self::Securing => "Négociation TLS…",
            Self::Receiving => "Lecture de la réponse…",
            Self::Done => "Page chargée",
            Self::Failed => "Échec",
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum BlockKind {
    Heading,
    Paragraph,
    Bullet,
    Quote,
    Code,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Block {
    pub kind: BlockKind,
    pub text: String,
}

#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Page {
    /// Document title from `<title>` (may be empty).
    pub title: String,
    pub blocks: Vec<Block>,
    /// Original HTML source for the styled renderer (None for plain text).
    pub html: Option<String>,
    pub truncated: bool,
}

#[derive(Clone, Debug)]
pub struct HttpSession {
    pub state: HttpState,
    /// Monotonic id bumped for each user navigation, so the UI can reset
    /// scroll position when a new page arrives.
    pub generation: u64,
    /// Current URL being loaded (may change after an HTTP redirect).
    pub url: String,
    pub host: String,
    pub port: u16,
    pub path: String,
    /// Whether the current request uses HTTPS (TLS).
    pub tls: bool,
    /// Trust anchor / certificate summary shown once TLS is established.
    pub tls_summary: Option<String>,
    pub resolved_ip: Option<Ipv4Addr>,
    pub status_code: Option<u16>,
    pub content_type: String,
    pub received: usize,
    pub page: Option<Page>,
    pub error: Option<String>,
    pub redirects: u8,
    /// Raw response bytes while receiving (headers + body).
    pub(crate) raw: Vec<u8>,
    pub(crate) headers_done: bool,
    pub(crate) content_length: Option<usize>,
    pub(crate) chunked: bool,
    pub(crate) truncated_body: bool,
    pub(crate) started_tick: u64,
    pub(crate) last_activity_tick: u64,
}

impl Default for HttpSession {
    fn default() -> Self {
        Self::new()
    }
}

impl HttpSession {
    pub const fn new() -> Self {
        Self {
            state: HttpState::Idle,
            generation: 0,
            url: String::new(),
            host: String::new(),
            port: 80,
            path: String::new(),
            tls: false,
            tls_summary: None,
            resolved_ip: None,
            status_code: None,
            content_type: String::new(),
            received: 0,
            page: None,
            error: None,
            redirects: 0,
            raw: Vec::new(),
            headers_done: false,
            content_length: None,
            chunked: false,
            truncated_body: false,
            started_tick: 0,
            last_activity_tick: 0,
        }
    }

    pub(crate) fn reset_transfer(&mut self) {
        self.raw.clear();
        self.headers_done = false;
        self.content_length = None;
        self.chunked = false;
        self.truncated_body = false;
        self.status_code = None;
        self.content_type.clear();
        self.page = None;
        self.error = None;
        self.received = 0;
        self.resolved_ip = None;
        self.tls = false;
        self.tls_summary = None;
    }

    pub fn is_busy(&self) -> bool {
        matches!(
            self.state,
            HttpState::Resolving | HttpState::Connecting | HttpState::Securing | HttpState::Receiving
        )
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum UrlError {
    Empty,
    TooLong,
    UnsupportedScheme,
    Invalid,
}

impl UrlError {
    pub const fn message(self) -> &'static str {
        match self {
            Self::Empty => "Adresse vide",
            Self::TooLong => "Adresse trop longue",
            Self::UnsupportedScheme => "Seuls HTTP et HTTPS sont pris en charge",
            Self::Invalid => "Adresse invalide",
        }
    }
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ParsedUrl {
    pub host: String,
    pub port: u16,
    pub path: String,
    pub tls: bool,
    pub ipv4: Option<Ipv4Addr>,
}

impl ParsedUrl {
    pub fn scheme(&self) -> &'static str {
        if self.tls {
            "https"
        } else {
            "http"
        }
    }

    pub fn authority(&self) -> String {
        let default_port = if self.tls { 443 } else { 80 };
        if self.port == default_port {
            self.host.clone()
        } else {
            alloc::format!("{}:{}", self.host, self.port)
        }
    }

    pub fn full_url(&self) -> String {
        alloc::format!("{}://{}{}", self.scheme(), self.authority(), self.path)
    }
}

pub fn parse_ipv4(host: &str) -> Option<Ipv4Addr> {
    let mut parts = [0u8; 4];
    let mut count = 0usize;
    for piece in host.split('.') {
        if count >= 4 || piece.is_empty() || piece.len() > 3 {
            return None;
        }
        if !piece.bytes().all(|b| b.is_ascii_digit()) {
            return None;
        }
        let value: u16 = piece.parse().ok()?;
        if value > 255 {
            return None;
        }
        parts[count] = value as u8;
        count += 1;
    }
    if count == 4 {
        Some(Ipv4Addr(parts))
    } else {
        None
    }
}

/// Accepts `http://` and `https://` URLs as well as bare `host[:port]/path`
/// (prefixed with `http://`). HTTPS uses port 443 by default.
pub fn parse_url(input: &str) -> Result<ParsedUrl, UrlError> {
    let trimmed = input.trim();
    if trimmed.is_empty() {
        return Err(UrlError::Empty);
    }
    if trimmed.len() + 8 > MAX_URL_LEN {
        return Err(UrlError::TooLong);
    }
    if trimmed.bytes().any(|b| b.is_ascii_whitespace() || b < 0x20) {
        return Err(UrlError::Invalid);
    }
    let lower = trimmed.to_ascii_lowercase();
    let (rest, tls, default_port) = if lower.starts_with("https://") {
        (&trimmed[8..], true, 443u16)
    } else if lower.starts_with("http://") {
        (&trimmed[7..], false, 80u16)
    } else if trimmed.contains("://") {
        return Err(UrlError::UnsupportedScheme);
    } else {
        (trimmed, false, 80u16)
    };

    // Drop any fragment.
    let rest = rest.split('#').next().unwrap_or(rest);
    let (authority, path) = match rest.find(['/', '?']) {
        Some(i) => {
            let (a, p) = rest.split_at(i);
            let path = if p.starts_with('?') {
                alloc::format!("/{}", p)
            } else {
                p.to_string()
            };
            (a, path)
        }
        None => (rest, "/".to_string()),
    };
    if authority.is_empty() || authority.contains('@') {
        return Err(UrlError::Invalid);
    }
    let (host_raw, port) = match authority.rsplit_once(':') {
        Some((h, p)) => {
            if p.is_empty() || !p.bytes().all(|b| b.is_ascii_digit()) {
                return Err(UrlError::Invalid);
            }
            let port: u16 = p.parse().map_err(|_| UrlError::Invalid)?;
            if port == 0 {
                return Err(UrlError::Invalid);
            }
            (h, port)
        }
        None => (authority, default_port),
    };
    if host_raw.is_empty() || host_raw.starts_with('.') || host_raw.ends_with("..") {
        return Err(UrlError::Invalid);
    }
    let host = host_raw.to_ascii_lowercase();
    if host.len() > 253 {
        return Err(UrlError::Invalid);
    }
    let ipv4 = parse_ipv4(&host);
    if ipv4.is_none() {
        // Basic hostname sanity: labels of [a-z0-9-], no empty label.
        for label in host.trim_end_matches('.').split('.') {
            if label.is_empty()
                || label.len() > 63
                || label.starts_with('-')
                || label.ends_with('-')
                || !label.bytes().all(|b| b.is_ascii_alphanumeric() || b == b'-')
            {
                return Err(UrlError::Invalid);
            }
        }
    }
    Ok(ParsedUrl {
        host,
        port,
        path,
        tls,
        ipv4,
    })
}

/// Resolve a `Location` header against the current request URL. Absolute
/// URLs keep their own scheme; network-path and relative references inherit
/// the current URL's scheme (HTTP or HTTPS).
pub fn resolve_location(base: &ParsedUrl, location: &str) -> Result<String, String> {
    let loc = location.trim();
    if loc.is_empty() {
        return Err("Redirection sans adresse".to_string());
    }
    let lower = loc.to_ascii_lowercase();
    if lower.starts_with("https://") || lower.starts_with("http://") {
        return Ok(loc.to_string());
    }
    let scheme = base.scheme();
    if let Some(rest) = loc.strip_prefix("//") {
        return Ok(alloc::format!("{}://{}", scheme, rest));
    }
    if loc.starts_with('/') {
        return Ok(alloc::format!("{}://{}{}", scheme, base.authority(), loc));
    }
    // Relative path: replace the last segment of the current path.
    let directory = match base.path.rfind('/') {
        Some(i) => &base.path[..=i],
        None => "/",
    };
    Ok(alloc::format!("{}://{}{}{}", scheme, base.authority(), directory, loc))
}

/// Normalize `.` and `..` segments in a URL path (query string preserved).
fn normalize_path(path: &str) -> String {
    let (raw_path, query) = match path.find('?') {
        Some(i) => (&path[..i], Some(&path[i + 1..])),
        None => (path, None),
    };
    let trailing_slash = raw_path.ends_with('/');
    let mut segments: Vec<&str> = Vec::new();
    for seg in raw_path.split('/') {
        match seg {
            "" | "." => {}
            ".." => {
                segments.pop();
            }
            s => segments.push(s),
        }
    }
    let mut out = String::from("/");
    for (i, seg) in segments.iter().enumerate() {
        if i > 0 {
            out.push('/');
        }
        out.push_str(seg);
    }
    if trailing_slash && !out.ends_with('/') && !segments.is_empty() {
        out.push('/');
    }
    if let Some(q) = query {
        out.push('?');
        out.push_str(q);
    }
    out
}

/// Resolve an `<a href>` against the current page URL. Supports absolute URLs,
/// network-path references, root-relative, relative, query-only and dot-segment
/// paths. Non-HTTP schemes (`mailto:`, `javascript:`, ...) and same-page
/// fragments return None so the browser ignores them.
pub fn resolve_href(base: &ParsedUrl, href: &str) -> Option<String> {
    let href = href.trim();
    if href.is_empty() || href.starts_with('#') {
        return None;
    }
    let lower = href.to_ascii_lowercase();
    if lower.starts_with("https://") || lower.starts_with("http://") {
        return Some(href.to_string());
    }
    if let Some(rest) = href.strip_prefix("//") {
        return Some(alloc::format!("{}://{}", base.scheme(), rest));
    }
    // Any other explicit scheme (mailto:, tel:, javascript:, data:, ...).
    if let Some(colon) = href.find(':') {
        let before = &href[..colon];
        if !before.is_empty()
            && !before.contains('/')
            && !before.contains('?')
            && !before.contains('#')
            && before.bytes().all(|b| b.is_ascii_alphanumeric() || b == b'+' || b == b'-' || b == b'.')
        {
            return None;
        }
    }
    let target = href.split('#').next().unwrap_or(href);
    if target.is_empty() {
        return None;
    }
    let base_no_query = base.path.split('?').next().unwrap_or("/");
    let combined = if target.starts_with('?') {
        alloc::format!("{}{}", base_no_query, target)
    } else if target.starts_with('/') {
        target.to_string()
    } else {
        let dir = match base_no_query.rfind('/') {
            Some(i) => &base_no_query[..=i],
            None => "/",
        };
        alloc::format!("{}{}", dir, target)
    };
    let path = if combined.starts_with('/') {
        normalize_path(&combined)
    } else {
        normalize_path(&alloc::format!("/{}", combined))
    };
    Some(alloc::format!("{}://{}{}", base.scheme(), base.authority(), path))
}

/// Decode a byte buffer to a string: UTF-8 when valid, Latin-1 fallback for
/// common legacy pages, replacing invalid control characters with spaces.
pub fn decode_text(bytes: &[u8]) -> String {
    if let Ok(s) = core::str::from_utf8(bytes) {
        return s.to_string();
    }
    let mut out = String::with_capacity(bytes.len());
    for &b in bytes {
        let ch = match b {
            b'\t' | b'\n' | b'\r' => b as char,
            0x20..=0x7e => b as char,
            0xa0 => ' ',
            0xa1..=0xff => char::from_u32(b as u32).unwrap_or(' '),
            _ => ' ',
        };
        out.push(ch);
    }
    out
}

fn ascii_lower(s: &str) -> String {
    let mut out = String::with_capacity(s.len());
    for c in s.chars() {
        if c.is_ascii_uppercase() {
            out.push(c.to_ascii_lowercase());
        } else {
            out.push(c);
        }
    }
    out
}

fn find_subslice(haystack: &[u8], needle: &[u8]) -> Option<usize> {
    if needle.is_empty() || haystack.len() < needle.len() {
        return None;
    }
    haystack.windows(needle.len()).position(|w| w == needle)
}

fn find_ascii_case_insensitive(haystack: &[u8], needle_lower: &[u8]) -> Option<usize> {
    if needle_lower.is_empty() || haystack.len() < needle_lower.len() {
        return None;
    }
    for i in 0..=haystack.len() - needle_lower.len() {
        let mut ok = true;
        for (j, &n) in needle_lower.iter().enumerate() {
            let b = haystack[i + j].to_ascii_lowercase();
            if b != n {
                ok = false;
                break;
            }
        }
        if ok {
            return Some(i);
        }
    }
    None
}

/// Decode HTML character references (`&amp;`, `&#233;`, `&#xE9;`, common
/// French and typographic named entities). Unknown references are kept.
fn decode_entities(input: &str) -> String {
    let bytes = input.as_bytes();
    let mut out = String::with_capacity(input.len());
    let mut i = 0usize;
    while i < bytes.len() {
        if bytes[i] == b'&' {
            if let Some(semi_rel) = bytes[i + 1..].iter().take(12).position(|&b| b == b';') {
                let semi = i + 1 + semi_rel;
                let entity = &input[i + 1..semi];
                let decoded = match entity {
                    "amp" => Some('&'),
                    "lt" => Some('<'),
                    "gt" => Some('>'),
                    "quot" => Some('"'),
                    "apos" => Some('\''),
                    "nbsp" => Some(' '),
                    "eacute" => Some('é'),
                    "egrave" => Some('è'),
                    "ecirc" => Some('ê'),
                    "euml" => Some('ë'),
                    "agrave" => Some('à'),
                    "acirc" => Some('â'),
                    "ccedil" => Some('ç'),
                    "icirc" => Some('î'),
                    "iuml" => Some('ï'),
                    "ocirc" => Some('ô'),
                    "ugrave" => Some('ù'),
                    "ucirc" => Some('û'),
                    "uuml" => Some('ü'),
                    "oeilg" | "oelig" => Some('œ'),
                    "OElig" => Some('Œ'),
                    "laquo" => Some('«'),
                    "raquo" => Some('»'),
                    "rsquo" => Some('’'),
                    "lsquo" => Some('‘'),
                    "ldquo" => Some('“'),
                    "rdquo" => Some('”'),
                    "mdash" => Some('—'),
                    "ndash" => Some('–'),
                    "hellip" => Some('…'),
                    "middot" => Some('·'),
                    "bull" => Some('•'),
                    "copy" => Some('©'),
                    "reg" => Some('®'),
                    "trade" => Some('™'),
                    "deg" => Some('°'),
                    "euro" => Some('€'),
                    "times" => Some('×'),
                    "divide" => Some('÷'),
                    "plusmn" => Some('±'),
                    "frac12" => Some('½'),
                    _ => {
                        if let Some(hex) = entity.strip_prefix("#x").or_else(|| entity.strip_prefix("#X")) {
                            u32::from_str_radix(hex, 16).ok().and_then(char::from_u32).filter(|c| !c.is_control())
                        } else if let Some(dec) = entity.strip_prefix('#') {
                            dec.parse::<u32>().ok().and_then(char::from_u32).filter(|c| !c.is_control())
                        } else {
                            None
                        }
                    }
                };
                if let Some(ch) = decoded {
                    out.push(ch);
                    i = semi + 1;
                    continue;
                }
            }
        }
        // Copy one UTF-8 char.
        let ch = input[i..].chars().next().unwrap();
        out.push(ch);
        i += ch.len_utf8();
    }
    out
}

fn normalize_space(input: &str) -> String {
    let mut out = String::with_capacity(input.len());
    let mut pending_space = false;
    for ch in input.chars() {
        if ch.is_whitespace() {
            if !out.is_empty() {
                pending_space = true;
            }
        } else {
            if pending_space {
                out.push(' ');
                pending_space = false;
            }
            out.push(ch);
        }
    }
    out
}

fn push_block(blocks: &mut Vec<Block>, kind: BlockKind, text: &str) {
    let clean = normalize_space(text);
    if clean.is_empty() {
        return;
    }
    let text = match kind {
        BlockKind::Bullet => alloc::format!("• {}", clean),
        _ => clean,
    };
    blocks.push(Block { kind, text });
}

fn is_block_tag(tag: &str) -> bool {
    matches!(
        tag,
        "p" | "div" | "section" | "article" | "header" | "footer" | "main" | "aside"
            | "nav" | "ul" | "ol" | "li" | "h1" | "h2" | "h3" | "h4" | "h5" | "h6"
            | "table" | "tr" | "blockquote" | "pre" | "hr" | "br" | "form" | "fieldset"
    )
}

fn kind_for_tag(tag: &str) -> BlockKind {
    match tag {
        "h1" | "h2" | "h3" | "h4" | "h5" | "h6" => BlockKind::Heading,
        "li" => BlockKind::Bullet,
        "blockquote" => BlockKind::Quote,
        "pre" => BlockKind::Code,
        _ => BlockKind::Paragraph,
    }
}

/// Convert HTML to the reader's small block model: title, headings, paragraphs,
/// bullets, quotes and preformatted text. Scripts, styles and tags are dropped.
pub fn parse_html_document(html: &str) -> Page {
    let bytes = html.as_bytes();
    let mut page = Page::default();
    let mut blocks: Vec<Block> = Vec::new();
    let mut kind = BlockKind::Paragraph;
    let mut buffer = String::new();
    let mut title_buf = String::new();
    let mut in_title = false;
    let mut i = 0usize;

    let flush = |blocks: &mut Vec<Block>, kind: BlockKind, buffer: &mut String| {
        if !buffer.is_empty() {
            let decoded = decode_entities(buffer);
            push_block(blocks, kind, &decoded);
            buffer.clear();
        }
    };

    while i < bytes.len() {
        if bytes[i] == b'<' {
            // Comment.
            if bytes[i..].starts_with(b"<!--") {
                if let Some(end) = find_subslice(&bytes[i + 4..], b"-->") {
                    i = i + 4 + end + 3;
                } else {
                    break;
                }
                continue;
            }
            // Doctype / declarations / processing instructions.
            if i + 1 < bytes.len() && (bytes[i + 1] == b'!' || bytes[i + 1] == b'?') {
                if let Some(end) = bytes[i..].iter().position(|&b| b == b'>') {
                    i += end + 1;
                } else {
                    break;
                }
                continue;
            }
            // Find end of tag (naive, enough for content pages).
            let Some(rel_end) = bytes[i..].iter().position(|&b| b == b'>') else {
                break;
            };
            let end = i + rel_end;
            let tag_slice = &html[i + 1..end];
            let trimmed = tag_slice.trim();
            let closing = trimmed.starts_with('/');
            let inner = if closing { &trimmed[1..] } else { trimmed };
            let name_end = inner
                .find(|c: char| c.is_ascii_whitespace() || c == '/')
                .unwrap_or(inner.len());
            let tag = ascii_lower(&inner[..name_end]);
            let self_closing = trimmed.ends_with('/');

            if tag == "title" {
                if closing {
                    if in_title {
                        page.title = normalize_space(&decode_entities(&title_buf));
                        title_buf.clear();
                        in_title = false;
                    }
                } else {
                    flush(&mut blocks, kind, &mut buffer);
                    in_title = true;
                }
                i = end + 1;
                continue;
            }
            if tag == "script" || tag == "style" {
                if !closing {
                    flush(&mut blocks, kind, &mut buffer);
                    let closer = alloc::format!("</{}", tag);
                    if let Some(rel) = find_ascii_case_insensitive(&bytes[end + 1..], closer.as_bytes()) {
                        let close_start = end + 1 + rel;
                        if let Some(gt_rel) = bytes[close_start..].iter().position(|&b| b == b'>') {
                            i = close_start + gt_rel + 1;
                            continue;
                        }
                    }
                    break;
                }
                i = end + 1;
                continue;
            }

            if is_block_tag(&tag) {
                if tag == "br" || tag == "hr" {
                    flush(&mut blocks, kind, &mut buffer);
                    if kind == BlockKind::Bullet && tag == "br" {
                        // Keep the bullet kind for the next line of a list item.
                    } else if closing || tag == "hr" {
                        kind = BlockKind::Paragraph;
                    }
                    i = end + 1;
                    continue;
                }
                if closing {
                    flush(&mut blocks, kind, &mut buffer);
                    kind = BlockKind::Paragraph;
                } else {
                    flush(&mut blocks, kind, &mut buffer);
                    if !self_closing && matches!(tag.as_str(), "ul" | "ol" | "table" | "div" | "section" | "p" | "article" | "header" | "footer" | "main" | "aside" | "nav") {
                        kind = BlockKind::Paragraph;
                    } else if !self_closing {
                        kind = kind_for_tag(&tag);
                    } else {
                        kind = BlockKind::Paragraph;
                    }
                }
            }
            i = end + 1;
            continue;
        }

        // Text run until the next tag.
        let start = i;
        while i < bytes.len() && bytes[i] != b'<' {
            i += 1;
        }
        let raw_text = &html[start..i];
        if in_title {
            title_buf.push_str(raw_text);
        } else {
            buffer.push_str(raw_text);
        }
    }
    if in_title {
        page.title = normalize_space(&decode_entities(&title_buf));
    }
    if !buffer.is_empty() {
        flush(&mut blocks, kind, &mut buffer);
    }
    // Drop leading empty navigation/branding noise? Keep the page faithful.
    page.blocks = blocks;
    page.html = Some(html.to_string());
    page
}

/// Turn an HTTP response body into a reader page. HTML is parsed into blocks;
/// text/plain becomes paragraphs separated by blank lines.
pub fn parse_page(body: &[u8], content_type: &str, truncated: bool) -> Page {
    let text = decode_text(body);
    let ct = ascii_lower(content_type);
    let looks_html = ct.contains("html")
        || ct.contains("xml")
        || text.trim_start().starts_with('<');
    let mut page = if looks_html {
        parse_html_document(&text)
    } else {
        let mut page = Page::default();
        let mut paragraph = String::new();
        for line in text.lines() {
            let line = line.trim_end_matches('\r');
            if line.trim().is_empty() {
                if !paragraph.trim().is_empty() {
                    push_block(&mut page.blocks, BlockKind::Paragraph, &paragraph);
                    paragraph.clear();
                }
            } else {
                if !paragraph.is_empty() {
                    paragraph.push('\n');
                }
                paragraph.push_str(line);
            }
        }
        if !paragraph.trim().is_empty() {
            push_block(&mut page.blocks, BlockKind::Paragraph, &paragraph);
        }
        page
    };
    page.truncated = truncated;
    page
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ResponseHead {
    pub status: u16,
    pub content_type: String,
    pub content_length: Option<usize>,
    pub chunked: bool,
    pub location: Option<String>,
}

/// Parse the status line and headers once the full header block is available.
pub fn parse_response_head(head_bytes: &[u8]) -> Option<ResponseHead> {
    let head = decode_text(head_bytes);
    let mut lines = head.split("\r\n").flat_map(|l| l.split('\n'));
    let status_line = lines.next()?.trim();
    let mut parts = status_line.split_whitespace();
    let version = parts.next()?;
    if !version.to_ascii_uppercase().starts_with("HTTP/") {
        return None;
    }
    let status: u16 = parts.next()?.parse().ok()?;
    if !(100..=599).contains(&status) {
        return None;
    }
    let mut content_type = String::new();
    let mut content_length = None;
    let mut chunked = false;
    let mut location = None;
    for line in lines {
        let line = line.trim();
        if line.is_empty() {
            continue;
        }
        let Some((name, value)) = line.split_once(':') else {
            continue;
        };
        let name = name.trim().to_ascii_lowercase();
        let value = value.trim();
        match name.as_str() {
            "content-type" => content_type = value.to_string(),
            "content-length" => content_length = value.parse::<usize>().ok(),
            "transfer-encoding" => {
                if ascii_lower(value).contains("chunked") {
                    chunked = true;
                }
            }
            "location" => location = Some(value.to_string()),
            _ => {}
        }
    }
    Some(ResponseHead {
        status,
        content_type,
        content_length,
        chunked,
        location,
    })
}

/// Find the end of the HTTP header block: returns `(header_len_including_separator, body_start)`.
pub fn find_header_end(data: &[u8]) -> Option<(usize, usize)> {
    if let Some(i) = find_subslice(data, b"\r\n\r\n") {
        Some((i + 4, i + 4))
    } else if let Some(i) = find_subslice(data, b"\n\n") {
        Some((i + 2, i + 2))
    } else {
        None
    }
}

/// Decode a `Transfer-Encoding: chunked` body. Returns None when malformed.
pub fn decode_chunked(data: &[u8]) -> Option<Vec<u8>> {
    let mut out = Vec::new();
    let mut pos = 0usize;
    loop {
        let line_end = find_subslice(&data[pos..], b"\r\n").map(|i| pos + i)?;
        let line = decode_text(&data[pos..line_end]);
        let size_str = line.split(';').next().unwrap_or("").trim();
        let size = usize::from_str_radix(size_str, 16).ok()?;
        pos = line_end + 2;
        if size == 0 {
            break;
        }
        if pos + size > data.len() {
            return None;
        }
        out.extend_from_slice(&data[pos..pos + size]);
        pos += size;
        if data.get(pos..pos + 2) != Some(b"\r\n") {
            return None;
        }
        pos += 2;
    }
    Some(out)
}

pub const MAX_REDIRECT_COUNT: u8 = MAX_REDIRECTS;

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parse_url_forms() {
        let p = parse_url("example.com").unwrap();
        assert_eq!(p.host, "example.com");
        assert_eq!(p.port, 80);
        assert_eq!(p.path, "/");
        assert!(!p.tls);
        assert_eq!(p.full_url(), "http://example.com/");

        let p = parse_url("http://10.0.2.2:8000/test/page.html?x=1#frag").unwrap();
        assert_eq!(p.host, "10.0.2.2");
        assert_eq!(p.port, 8000);
        assert_eq!(p.path, "/test/page.html?x=1");
        assert_eq!(p.ipv4, Some(Ipv4Addr([10, 0, 2, 2])));

        let p = parse_url("https://Example.com/page?x=1#top").unwrap();
        assert_eq!(p.host, "example.com");
        assert_eq!(p.port, 443);
        assert_eq!(p.path, "/page?x=1");
        assert!(p.tls);
        assert_eq!(p.full_url(), "https://example.com/page?x=1");

        let p = parse_url("HTTPS://example.com:8443/").unwrap();
        assert_eq!(p.port, 8443);
        assert_eq!(p.full_url(), "https://example.com:8443/");

        assert_eq!(parse_url("ftp://example.com"), Err(UrlError::UnsupportedScheme));
        assert_eq!(parse_url("   "), Err(UrlError::Empty));
        assert_eq!(parse_url("http://"), Err(UrlError::Invalid));
        assert_eq!(parse_url("http://bad host/"), Err(UrlError::Invalid));
    }

    #[test]
    fn resolve_relative_locations() {
        let base = parse_url("http://example.com/docs/page.html").unwrap();
        assert_eq!(resolve_location(&base, "/next").unwrap(), "http://example.com/next");
        assert_eq!(resolve_location(&base, "other.html").unwrap(), "http://example.com/docs/other.html");
        assert_eq!(resolve_location(&base, "https://x.fr/").unwrap(), "https://x.fr/");
        let secure = parse_url("https://example.com/docs/page.html").unwrap();
        assert_eq!(resolve_location(&secure, "/next").unwrap(), "https://example.com/next");
        assert_eq!(resolve_location(&secure, "//cdn.example.com/a").unwrap(), "https://cdn.example.com/a");
        assert_eq!(resolve_location(&secure, "other.html").unwrap(), "https://example.com/docs/other.html");
        let insecure = parse_url("http://example.com/a").unwrap();
        assert_eq!(resolve_location(&insecure, "https://example.com/b").unwrap(), "https://example.com/b");
    }

    #[test]
    fn resolve_href_handles_relative_dot_segments_and_schemes() {
        let base = parse_url("https://example.com/docs/guide/page.html?x=1").unwrap();
        assert_eq!(resolve_href(&base, "other.html").unwrap(), "https://example.com/docs/guide/other.html");
        assert_eq!(resolve_href(&base, "../index.html").unwrap(), "https://example.com/docs/index.html");
        assert_eq!(resolve_href(&base, "./a/./b.html").unwrap(), "https://example.com/docs/guide/a/b.html");
        assert_eq!(resolve_href(&base, "/root?q=1#frag").unwrap(), "https://example.com/root?q=1");
        assert_eq!(resolve_href(&base, "?page=2").unwrap(), "https://example.com/docs/guide/page.html?page=2");
        assert_eq!(resolve_href(&base, "//cdn.example.com/a.js").unwrap(), "https://cdn.example.com/a.js");
        assert_eq!(resolve_href(&base, "http://plain.fr/x").unwrap(), "http://plain.fr/x");
        assert_eq!(resolve_href(&base, "#section"), None);
        assert_eq!(resolve_href(&base, "mailto:a@b.fr"), None);
        assert_eq!(resolve_href(&base, "javascript:alert(1)"), None);
        assert_eq!(resolve_href(&base, "  "), None);
    }

    #[test]
    fn html_reader_extracts_structure() {
        let html = r#"<!doctype html><html><head><title>Bonjour &amp; bienvenue</title>
            <style>body { color: red; }</style><script>alert('x')</script></head>
            <body><h1>Mini Design</h1><p>Un paragraphe <a href="/x">avec un lien</a> &eacute;l&eacute;gant.</p>
            <ul><li>Premier</li><li>Deuxi&egrave;me</li></ul><blockquote>Citation</blockquote></body></html>"#;
        let page = parse_html_document(html);
        assert_eq!(page.title, "Bonjour & bienvenue");
        assert!(page.blocks.iter().any(|b| b.kind == BlockKind::Heading && b.text == "Mini Design"));
        assert!(page.blocks.iter().any(|b| b.kind == BlockKind::Paragraph && b.text == "Un paragraphe avec un lien élégant."));
        assert!(page.blocks.iter().any(|b| b.kind == BlockKind::Bullet && b.text == "• Premier"));
        assert!(page.blocks.iter().any(|b| b.kind == BlockKind::Quote && b.text == "Citation"));
        assert!(!page.blocks.iter().any(|b| b.text.contains("color: red") || b.text.contains("alert")));
        assert_eq!(page.html.as_deref(), Some(html));
    }

    #[test]
    fn response_head_and_chunked() {
        let head = b"HTTP/1.1 301 Moved\r\nContent-Type: text/html; charset=utf-8\r\nLocation: http://example.com/a\r\nTransfer-Encoding: chunked\r\n\r\n";
        let (hlen, body) = find_header_end(head).unwrap();
        assert_eq!(hlen, body);
        let parsed = parse_response_head(&head[..hlen]).unwrap();
        assert_eq!(parsed.status, 301);
        assert_eq!(parsed.location.as_deref(), Some("http://example.com/a"));
        assert!(parsed.chunked);
        assert_eq!(parsed.content_type, "text/html; charset=utf-8");
        assert_eq!(decode_chunked(b"5\r\nhello\r\n6\r\n world\r\n0\r\n\r\n").unwrap(), b"hello world");
    }

    #[test]
    fn plain_text_page_groups_paragraphs() {
        let page = parse_page("Bonjour\nle monde\n\nDeuxième\n".as_bytes(), "text/plain", false);
        assert_eq!(page.blocks.len(), 2);
        assert_eq!(page.blocks[0].text, "Bonjour le monde");
        assert!(page.html.is_none());
    }
}
