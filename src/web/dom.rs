//! Tolerant HTML parser and arena DOM used by the built-in web renderer.
//!
//! The parser is deliberately small and forgiving: malformed markup, unclosed
//! paragraphs/list items/table cells and stray end tags are recovered the way
//! browsers do for content pages. Scripts and styles are not executed; style
//! sheets are collected for the CSS engine and scripts are discarded.

use alloc::rc::Rc;
use alloc::string::{String, ToString};
use alloc::vec::Vec;
use core::cell::{Cell, Ref, RefCell, RefMut};

pub type NodeId = usize;
pub type DomHandle = Rc<DomStore>;

/// Upper bound on live DOM nodes when scripts create elements/text.
pub const MAX_LIVE_DOM_NODES: usize = 16384;

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Attr {
    pub name: String,
    pub value: String,
}

#[derive(Clone, Debug)]
pub enum NodeKind {
    Document,
    Element(String),
    Text(String),
}

#[derive(Clone, Debug)]
pub struct Node {
    pub kind: NodeKind,
    pub attrs: Vec<Attr>,
    pub children: Vec<NodeId>,
    pub parent: Option<NodeId>,
}

impl Node {
    pub fn tag(&self) -> Option<&str> {
        match &self.kind {
            NodeKind::Element(tag) => Some(tag.as_str()),
            _ => None,
        }
    }

    pub fn attr(&self, name: &str) -> Option<&str> {
        self.attrs
            .iter()
            .find(|a| a.name == name)
            .map(|a| a.value.as_str())
    }

    pub fn has_class(&self, class: &str) -> bool {
        self.attr("class")
            .map(|value| value.split_whitespace().any(|c| c == class))
            .unwrap_or(false)
    }
}

/// Raw parsed document: DOM plus the CSS blocks found in `<style>` tags.
#[derive(Clone, Debug)]
pub struct Dom {
    pub nodes: Vec<Node>,
    pub root: NodeId,
    pub title: String,
    /// `(css_text, media_attribute)` pairs in document order (parse-time cache;
    /// the cascade rescans live `<style>` elements so JS style injection works).
    pub style_blocks: Vec<(String, Option<String>)>,
    /// Raw inline `<script>` sources keyed by their script element node.
    pub script_sources: Vec<(NodeId, String)>,
}

impl Dom {
    pub fn node(&self, id: NodeId) -> &Node {
        &self.nodes[id]
    }

    pub fn attr(&self, id: NodeId, name: &str) -> Option<&str> {
        self.nodes[id].attr(name)
    }

    pub fn find_first(&self, tag: &str) -> Option<NodeId> {
        self.nodes
            .iter()
            .position(|n| n.tag() == Some(tag))
    }

    /// First body element, falling back to the html element or the root.
    pub fn body(&self) -> NodeId {
        self.find_first("body")
            .or_else(|| self.find_first("html"))
            .unwrap_or(self.root)
    }

    pub fn tag_of(&self, id: NodeId) -> Option<&str> {
        self.nodes.get(id).and_then(|n| n.tag())
    }

    pub fn parent_of(&self, id: NodeId) -> Option<NodeId> {
        self.nodes.get(id).and_then(|n| n.parent)
    }

    /// Nearest Element ancestor (including `id` itself when it is an element).
    pub fn nearest_element(&self, id: NodeId) -> Option<NodeId> {
        let mut cur = Some(id);
        let mut guard = 0usize;
        while let Some(n) = cur {
            guard += 1;
            if guard > self.nodes.len() + 1 {
                return None;
            }
            let node = self.nodes.get(n)?;
            if matches!(node.kind, NodeKind::Element(_)) {
                return Some(n);
            }
            cur = node.parent;
        }
        None
    }

    /// Concatenated text of `id` and all descendants. Script elements expose
    /// their raw inline source when they have no child text node.
    pub fn text_content(&self, id: NodeId) -> String {
        let mut out = String::new();
        let mut stack = alloc::vec![id];
        while let Some(nid) = stack.pop() {
            let Some(node) = self.nodes.get(nid) else { continue };
            match &node.kind {
                NodeKind::Text(t) => out.push_str(t),
                NodeKind::Element(tag) => {
                    if tag == "script" && node.children.is_empty() {
                        if let Some((_, src)) = self.script_sources.iter().find(|(sid, _)| *sid == nid) {
                            out.push_str(src);
                        }
                    }
                    for &c in node.children.iter().rev() {
                        stack.push(c);
                    }
                }
                NodeKind::Document => {
                    for &c in node.children.iter().rev() {
                        stack.push(c);
                    }
                }
            }
        }
        out
    }

    /// Replace an element's children with a single text node (or clear it).
    pub fn set_text_content(&mut self, id: NodeId, text: &str) -> bool {
        if id >= self.nodes.len() {
            return false;
        }
        match &mut self.nodes[id].kind {
            NodeKind::Text(existing) => {
                *existing = text.to_string();
                return true;
            }
            NodeKind::Document => return false,
            NodeKind::Element(_) => {}
        }
        let children = core::mem::take(&mut self.nodes[id].children);
        for c in children {
            if let Some(n) = self.nodes.get_mut(c) {
                n.parent = None;
            }
        }
        if !text.is_empty() {
            let tid = self.nodes.len();
            if tid >= MAX_LIVE_DOM_NODES {
                return false;
            }
            self.nodes.push(Node {
                kind: NodeKind::Text(text.to_string()),
                attrs: Vec::new(),
                children: Vec::new(),
                parent: Some(id),
            });
            self.nodes[id].children.push(tid);
        }
        true
    }

    pub fn set_attribute(&mut self, id: NodeId, name: &str, value: &str) {
        let Some(node) = self.nodes.get_mut(id) else { return };
        let lower = name.to_ascii_lowercase();
        if let Some(attr) = node.attrs.iter_mut().find(|a| a.name == lower) {
            attr.value = value.to_string();
        } else {
            node.attrs.push(Attr {
                name: lower,
                value: value.to_string(),
            });
        }
    }

    pub fn remove_attribute(&mut self, id: NodeId, name: &str) -> bool {
        let Some(node) = self.nodes.get_mut(id) else { return false };
        let lower = name.to_ascii_lowercase();
        let before = node.attrs.len();
        node.attrs.retain(|a| a.name != lower);
        node.attrs.len() != before
    }

    pub fn has_attribute(&self, id: NodeId, name: &str) -> bool {
        self.nodes
            .get(id)
            .and_then(|n| n.attr(name))
            .is_some()
    }

    /// Depth-first search for an element with matching `id` attribute.
    pub fn get_element_by_id(&self, wanted: &str) -> Option<NodeId> {
        let mut stack: Vec<NodeId> = self.nodes.get(self.root)?.children.iter().rev().copied().collect();
        while let Some(id) = stack.pop() {
            let node = self.nodes.get(id)?;
            if let NodeKind::Element(_) = node.kind {
                if node.attr("id") == Some(wanted) {
                    return Some(id);
                }
            }
            for &c in node.children.iter().rev() {
                stack.push(c);
            }
        }
        None
    }

    fn walk_descendants(&self, root: NodeId, out: &mut Vec<NodeId>) {
        let Some(node) = self.nodes.get(root) else { return };
        let mut stack: Vec<NodeId> = node.children.iter().rev().copied().collect();
        while let Some(id) = stack.pop() {
            let Some(n) = self.nodes.get(id) else { continue };
            if matches!(n.kind, NodeKind::Element(_)) {
                out.push(id);
            }
            for &c in n.children.iter().rev() {
                stack.push(c);
            }
        }
    }

    pub fn query_selector(&self, root: NodeId, selector: &str) -> Option<NodeId> {
        let sels = super::css::parse_selector_list(selector);
        if sels.is_empty() {
            return None;
        }
        let mut ids = Vec::new();
        self.walk_descendants(root, &mut ids);
        for id in ids {
            if sels.iter().any(|s| super::css::selector_matches(self, id, s)) {
                return Some(id);
            }
        }
        None
    }

    pub fn query_selector_all(&self, root: NodeId, selector: &str) -> Vec<NodeId> {
        let sels = super::css::parse_selector_list(selector);
        if sels.is_empty() {
            return Vec::new();
        }
        let mut ids = Vec::new();
        self.walk_descendants(root, &mut ids);
        let mut out = Vec::new();
        for id in ids {
            if out.len() >= 2048 {
                break;
            }
            if sels.iter().any(|s| super::css::selector_matches(self, id, s)) {
                out.push(id);
            }
        }
        out
    }

    pub fn matches_selector(&self, id: NodeId, selector: &str) -> bool {
        if !matches!(self.nodes.get(id).map(|n| &n.kind), Some(NodeKind::Element(_))) {
            return false;
        }
        let sels = super::css::parse_selector_list(selector);
        sels.iter().any(|s| super::css::selector_matches(self, id, s))
    }

    pub fn elements_by_class(&self, class: &str) -> Vec<NodeId> {
        let mut ids = Vec::new();
        self.walk_descendants(self.root, &mut ids);
        ids.into_iter()
            .filter(|&id| self.nodes[id].has_class(class))
            .take(2048)
            .collect()
    }

    pub fn elements_by_tag(&self, tag: &str) -> Vec<NodeId> {
        let lower = tag.to_ascii_lowercase();
        let mut ids = Vec::new();
        self.walk_descendants(self.root, &mut ids);
        ids.into_iter()
            .filter(|&id| self.nodes[id].tag() == Some(lower.as_str()))
            .take(2048)
            .collect()
    }

    /// Live `<style>` elements in document order as `(css, media)`.
    pub fn live_style_blocks(&self) -> Vec<(String, Option<String>)> {
        let mut ids = Vec::new();
        self.walk_descendants(self.root, &mut ids);
        let mut out = Vec::new();
        for id in ids {
            if self.nodes[id].tag() == Some("style") {
                let media = self.nodes[id].attr("media").map(|s| s.to_string());
                out.push((self.text_content(id), media));
            }
        }
        out
    }

    pub fn is_ancestor(&self, ancestor: NodeId, node: NodeId) -> bool {
        let mut cur = Some(node);
        let mut guard = 0usize;
        while let Some(id) = cur {
            guard += 1;
            if guard > self.nodes.len() + 1 {
                return false;
            }
            if id == ancestor {
                return true;
            }
            cur = self.nodes.get(id).and_then(|n| n.parent);
        }
        false
    }

    pub fn detach_node(&mut self, node: NodeId) -> bool {
        let Some(parent) = self.nodes.get(node).and_then(|n| n.parent) else { return false };
        let changed = match self.nodes.get_mut(parent) {
            Some(p) => {
                let before = p.children.len();
                p.children.retain(|&c| c != node);
                p.children.len() != before
            }
            None => false,
        };
        if changed {
            if let Some(n) = self.nodes.get_mut(node) {
                n.parent = None;
            }
        }
        changed
    }

    pub fn create_element(&mut self, tag: &str) -> Option<NodeId> {
        if self.nodes.len() >= MAX_LIVE_DOM_NODES {
            return None;
        }
        let id = self.nodes.len();
        self.nodes.push(Node {
            kind: NodeKind::Element(tag.to_ascii_lowercase()),
            attrs: Vec::new(),
            children: Vec::new(),
            parent: None,
        });
        Some(id)
    }

    pub fn create_text_node(&mut self, text: &str) -> Option<NodeId> {
        if self.nodes.len() >= MAX_LIVE_DOM_NODES {
            return None;
        }
        let id = self.nodes.len();
        self.nodes.push(Node {
            kind: NodeKind::Text(text.to_string()),
            attrs: Vec::new(),
            children: Vec::new(),
            parent: None,
        });
        Some(id)
    }

    pub fn append_child(&mut self, parent: NodeId, child: NodeId) -> bool {
        let len = self.nodes.len();
        if parent >= len || child >= len || parent == child || child == 0 || parent == 0 {
            return false;
        }
        if matches!(self.nodes[parent].kind, NodeKind::Text(_)) {
            return false;
        }
        if self.is_ancestor(child, parent) {
            return false;
        }
        self.detach_node(child);
        self.nodes[child].parent = Some(parent);
        self.nodes[parent].children.push(child);
        true
    }

    pub fn insert_before(&mut self, parent: NodeId, new_child: NodeId, reference: NodeId) -> bool {
        let len = self.nodes.len();
        if parent >= len || new_child >= len || reference >= len || parent == new_child {
            return false;
        }
        let Some(initial_pos) = self.nodes[parent].children.iter().position(|&c| c == reference) else {
            return self.append_child(parent, new_child);
        };
        if matches!(self.nodes[parent].kind, NodeKind::Text(_)) || new_child == 0 {
            return false;
        }
        if new_child == reference {
            return true;
        }
        if self.is_ancestor(new_child, parent) {
            return false;
        }
        self.detach_node(new_child);
        let pos = self.nodes[parent]
            .children
            .iter()
            .position(|&c| c == reference)
            .unwrap_or(initial_pos);
        self.nodes[new_child].parent = Some(parent);
        let len = self.nodes[parent].children.len();
        self.nodes[parent].children.insert(pos.min(len), new_child);
        true
    }

    pub fn remove_child(&mut self, parent: NodeId, child: NodeId) -> bool {
        let Some(p) = self.nodes.get_mut(parent) else { return false };
        let before = p.children.len();
        p.children.retain(|&c| c != child);
        if p.children.len() == before {
            return false;
        }
        if let Some(n) = self.nodes.get_mut(child) {
            n.parent = None;
        }
        true
    }

    fn clone_subtree_from(&mut self, src: &Dom, src_id: NodeId, parent: NodeId, depth: u8) -> Option<NodeId> {
        if depth > 64 || self.nodes.len() >= MAX_LIVE_DOM_NODES {
            return None;
        }
        let node = src.nodes.get(src_id)?;
        if !matches!(node.kind, NodeKind::Element(_) | NodeKind::Text(_)) {
            return None;
        }
        let id = self.nodes.len();
        self.nodes.push(Node {
            kind: node.kind.clone(),
            attrs: node.attrs.clone(),
            children: Vec::new(),
            parent: Some(parent),
        });
        self.nodes[parent].children.push(id);
        for &c in &node.children {
            if self.clone_subtree_from(src, c, id, depth + 1).is_none() {
                break;
            }
        }
        Some(id)
    }

    /// Replace an element's children from an HTML fragment (innerHTML setter).
    pub fn set_inner_html(&mut self, id: NodeId, html: &str) -> bool {
        if id >= self.nodes.len() || matches!(self.nodes[id].kind, NodeKind::Text(_)) {
            return false;
        }
        let src = parse_html(html);
        let src_body = src.body();
        let src_children: Vec<NodeId> = src.nodes.get(src_body).map(|n| n.children.clone()).unwrap_or_default();
        let old = core::mem::take(&mut self.nodes[id].children);
        for c in old {
            if let Some(n) = self.nodes.get_mut(c) {
                n.parent = None;
            }
        }
        for c in src_children {
            if self.clone_subtree_from(&src, c, id, 0).is_none() {
                break;
            }
        }
        true
    }

    pub fn inner_html(&self, id: NodeId) -> String {
        let mut out = String::new();
        if let Some(node) = self.nodes.get(id) {
            for &c in &node.children {
                self.serialize_node(c, &mut out, 0);
            }
        }
        out
    }

    fn serialize_node(&self, id: NodeId, out: &mut String, depth: u8) {
        if depth > 64 {
            return;
        }
        let Some(node) = self.nodes.get(id) else { return };
        match &node.kind {
            NodeKind::Text(t) => escape_html_into(t, out),
            NodeKind::Element(tag) => {
                out.push('<');
                out.push_str(tag);
                for a in &node.attrs {
                    out.push(' ');
                    out.push_str(&a.name);
                    out.push_str("=\"");
                    escape_attr_into(&a.value, out);
                    out.push('"');
                }
                out.push('>');
                for &c in &node.children {
                    self.serialize_node(c, out, depth + 1);
                }
                if !VOID_TAGS.contains(&tag.as_str()) {
                    out.push_str("</");
                    out.push_str(tag);
                    out.push('>');
                }
            }
            NodeKind::Document => {}
        }
    }
}

fn escape_html_into(text: &str, out: &mut String) {
    for ch in text.chars() {
        match ch {
            '&' => out.push_str("&amp;"),
            '<' => out.push_str("&lt;"),
            '>' => out.push_str("&gt;"),
            _ => out.push(ch),
        }
    }
}

fn escape_attr_into(text: &str, out: &mut String) {
    for ch in text.chars() {
        match ch {
            '&' => out.push_str("&amp;"),
            '"' => out.push_str("&quot;"),
            '<' => out.push_str("&lt;"),
            '>' => out.push_str("&gt;"),
            _ => out.push(ch),
        }
    }
}

/// Shared, revision-tracked DOM handle used by the JS runtime, the browser
/// script cache and the layout cache. Every mutable borrow bumps `revision`
/// so the browser knows when to rebuild its display list.
#[derive(Debug)]
pub struct DomStore {
    inner: RefCell<Dom>,
    revision: Cell<u64>,
}

impl DomStore {
    pub fn new(dom: Dom) -> Rc<Self> {
        Rc::new(Self {
            inner: RefCell::new(dom),
            revision: Cell::new(0),
        })
    }

    pub fn borrow(&self) -> Ref<'_, Dom> {
        self.inner.borrow()
    }

    pub fn borrow_mut(&self) -> RefMut<'_, Dom> {
        self.revision.set(self.revision.get().wrapping_add(1));
        self.inner.borrow_mut()
    }

    pub fn revision(&self) -> u64 {
        self.revision.get()
    }

    pub fn touch(&self) {
        self.revision.set(self.revision.get().wrapping_add(1));
    }

    pub fn replace_dom(&self, dom: Dom) {
        *self.inner.borrow_mut() = dom;
        self.touch();
    }
}

const VOID_TAGS: &[&str] = &[
    "area", "base", "br", "col", "embed", "hr", "img", "input", "link", "meta", "param",
    "source", "track", "wbr",
];

const HEAD_ONLY_TAGS: &[&str] = &[
    "base", "basefont", "bgsound", "link", "meta", "title", "style", "script", "noscript",
    "template",
];

/// Tags that implicitly close an open `<p>` (HTML "closes a p element" list).
const P_CLOSERS: &[&str] = &[
    "address", "article", "aside", "blockquote", "center", "details", "dialog", "dir", "div",
    "dl", "fieldset", "figcaption", "figure", "footer", "form", "h1", "h2", "h3", "h4", "h5",
    "h6", "header", "hgroup", "hr", "main", "menu", "nav", "ol", "p", "pre", "search", "section",
    "summary", "table", "ul",
];

const RAW_TEXT_TAGS: &[&str] = &["script", "style", "title", "textarea", "xmp", "noembed"];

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
            if haystack[i + j].to_ascii_lowercase() != n {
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

/// Decode common HTML character references (`&amp;`, `&#233;`, `&#xE9;`,
/// French accents and typographic punctuation). Unknown references are copied
/// verbatim.
pub fn decode_entities(input: &str) -> String {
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
                    "nbsp" | "ensp" | "emsp" | "thinsp" | "zwnj" | "zwj" => Some(' '),
                    "eacute" => Some('é'),
                    "egrave" => Some('è'),
                    "ecirc" => Some('ê'),
                    "euml" => Some('ë'),
                    "agrave" => Some('à'),
                    "acirc" => Some('â'),
                    "auml" => Some('ä'),
                    "ccedil" => Some('ç'),
                    "icirc" => Some('î'),
                    "iuml" => Some('ï'),
                    "iacute" => Some('í'),
                    "igrave" => Some('ì'),
                    "ocirc" => Some('ô'),
                    "ouml" => Some('ö'),
                    "oacute" => Some('ó'),
                    "ograve" => Some('ò'),
                    "otilde" => Some('õ'),
                    "ugrave" => Some('ù'),
                    "ucirc" => Some('û'),
                    "uuml" => Some('ü'),
                    "uacute" => Some('ú'),
                    "ntilde" => Some('ñ'),
                    "yuml" => Some('ÿ'),
                    "yacute" => Some('ý'),
                    "szlig" => Some('ß'),
                    "aelig" => Some('æ'),
                    "AElig" => Some('Æ'),
                    "oeilg" | "oelig" => Some('œ'),
                    "OElig" => Some('Œ'),
                    "Agrave" => Some('À'),
                    "Acirc" => Some('Â'),
                    "Auml" => Some('Ä'),
                    "Ccedil" => Some('Ç'),
                    "Egrave" => Some('È'),
                    "Eacute" => Some('É'),
                    "Ecirc" => Some('Ê'),
                    "Euml" => Some('Ë'),
                    "Icirc" => Some('Î'),
                    "Iuml" => Some('Ï'),
                    "Ocirc" => Some('Ô'),
                    "Ouml" => Some('Ö'),
                    "Ugrave" => Some('Ù'),
                    "Ucirc" => Some('Û'),
                    "Uuml" => Some('Ü'),
                    "laquo" => Some('«'),
                    "raquo" => Some('»'),
                    "lsaquo" => Some('‹'),
                    "rsaquo" => Some('›'),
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
                    "pound" => Some('£'),
                    "yen" => Some('¥'),
                    "cent" => Some('¢'),
                    "curren" => Some('¤'),
                    "sect" => Some('§'),
                    "para" => Some('¶'),
                    "times" => Some('×'),
                    "divide" => Some('÷'),
                    "plusmn" => Some('±'),
                    "frac12" => Some('½'),
                    "frac14" => Some('¼'),
                    "frac34" => Some('¾'),
                    "sup1" => Some('¹'),
                    "sup2" => Some('²'),
                    "sup3" => Some('³'),
                    "micro" => Some('µ'),
                    "not" => Some('¬'),
                    "shy" => Some(' '),
                    "brvbar" => Some('¦'),
                    "uml" => Some('¨'),
                    "ordf" => Some('ª'),
                    "ordm" => Some('º'),
                    "macr" => Some('¯'),
                    "acute" => Some('´'),
                    "cedil" => Some('¸'),
                    "iquest" => Some('¿'),
                    "iexcl" => Some('¡'),
                    "larr" => Some('←'),
                    "uarr" => Some('↑'),
                    "rarr" => Some('→'),
                    "darr" => Some('↓'),
                    "harr" => Some('↔'),
                    "minus" => Some('−'),
                    "diamond" => Some('◆'),
                    "hearts" => Some('♥'),
                    "check" => Some('✓'),
                    "star" => Some('☆'),
                    _ => {
                        if let Some(hex) = entity.strip_prefix("#x").or_else(|| entity.strip_prefix("#X")) {
                            u32::from_str_radix(hex, 16).ok().and_then(decode_codepoint)
                        } else if let Some(dec) = entity.strip_prefix('#') {
                            dec.parse::<u32>().ok().and_then(decode_codepoint)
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
        let ch = input[i..].chars().next().unwrap();
        out.push(ch);
        i += ch.len_utf8();
    }
    out
}

fn decode_codepoint(code: u32) -> Option<char> {
    // Windows-1252 references in the 0x80..0x9F range are common in old pages.
    let mapped = match code {
        0x80 => 0x20ac,
        0x82 => 0x201a,
        0x83 => 0x0192,
        0x84 => 0x201e,
        0x85 => 0x2026,
        0x86 => 0x2020,
        0x87 => 0x2021,
        0x88 => 0x02c6,
        0x89 => 0x2030,
        0x8a => 0x0160,
        0x8b => 0x2039,
        0x8c => 0x0152,
        0x8e => 0x017d,
        0x91 => 0x2018,
        0x92 => 0x2019,
        0x93 => 0x201c,
        0x94 => 0x201d,
        0x95 => 0x2022,
        0x96 => 0x2013,
        0x97 => 0x2014,
        0x98 => 0x02dc,
        0x99 => 0x2122,
        0x9a => 0x0161,
        0x9b => 0x203a,
        0x9c => 0x0153,
        0x9e => 0x017e,
        0x9f => 0x0178,
        0xa0 => 0x20,
        0xad => 0x20,
        other => other,
    };
    char::from_u32(mapped).filter(|c| !c.is_control() || *c == '\n' || *c == '\t')
}

/// Normalize runs of whitespace to single spaces and trim the ends.
pub fn normalize_space(input: &str) -> String {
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

struct Parser<'a> {
    text: &'a str,
    bytes: &'a [u8],
    nodes: Vec<Node>,
    stack: Vec<NodeId>,
    title: String,
    style_blocks: Vec<(String, Option<String>)>,
    script_sources: Vec<(NodeId, String)>,
    body: Option<NodeId>,
    head: Option<NodeId>,
    html: Option<NodeId>,
    skip_to: Option<usize>,
}

impl<'a> Parser<'a> {
    fn new(text: &'a str) -> Self {
        let root = Node {
            kind: NodeKind::Document,
            attrs: Vec::new(),
            children: Vec::new(),
            parent: None,
        };
        Self {
            text,
            bytes: text.as_bytes(),
            nodes: alloc::vec![root],
            stack: alloc::vec![0],
            title: String::new(),
            style_blocks: Vec::new(),
            script_sources: Vec::new(),
            body: None,
            head: None,
            html: None,
            skip_to: None,
        }
    }

    fn push_node(&mut self, parent: Option<NodeId>, kind: NodeKind, attrs: Vec<Attr>) -> NodeId {
        let id = self.nodes.len();
        self.nodes.push(Node {
            kind,
            attrs,
            children: Vec::new(),
            parent,
        });
        if let Some(p) = parent {
            self.nodes[p].children.push(id);
        }
        id
    }

    fn current(&self) -> NodeId {
        *self.stack.last().unwrap_or(&0)
    }

    fn ensure_html(&mut self) -> NodeId {
        if let Some(id) = self.html {
            return id;
        }
        let id = self.push_node(Some(0), NodeKind::Element("html".to_string()), Vec::new());
        self.html = Some(id);
        if self.stack.len() <= 1 {
            self.stack.push(id);
        }
        id
    }

    fn ensure_head(&mut self) -> NodeId {
        if let Some(id) = self.head {
            return id;
        }
        self.ensure_html();
        let html = self.html.unwrap();
        let id = self.push_node(Some(html), NodeKind::Element("head".to_string()), Vec::new());
        self.head = Some(id);
        id
    }

    /// Make sure an open body exists and that `stack` ends at it (closing any
    /// stray head or root context).
    fn ensure_body(&mut self) -> NodeId {
        if let Some(body) = self.body {
            if !self.stack.contains(&body) {
                // Re-enter the body after a stray close tag.
                while self.stack.len() > 1 {
                    self.stack.pop();
                }
                self.stack.push(body);
            }
            return body;
        }
        self.ensure_html();
        self.ensure_head();
        let html = self.html.unwrap();
        let body = self.push_node(Some(html), NodeKind::Element("body".to_string()), Vec::new());
        self.body = Some(body);
        // Close head / any head-only descendants and open body under html.
        while self.stack.last().copied() != Some(html) {
            if self.stack.len() <= 1 {
                break;
            }
            self.stack.pop();
        }
        if self.stack.last().copied() != Some(html) {
            self.stack = alloc::vec![0, html];
        }
        self.stack.push(body);
        body
    }

    fn append_text(&mut self, parent: NodeId, text: &str) {
        if text.is_empty() {
            return;
        }
        if let Some(&last) = self.nodes[parent].children.last() {
            if let NodeKind::Text(existing) = &mut self.nodes[last].kind {
                existing.push_str(text);
                return;
            }
        }
        self.push_node(Some(parent), NodeKind::Text(text.to_string()), Vec::new());
    }

    fn add_element(&mut self, parent: NodeId, tag: &str, attrs: Vec<Attr>) -> NodeId {
        self.push_node(Some(parent), NodeKind::Element(tag.to_string()), attrs)
    }

    /// Pop the stack down to (and excluding) `idx`.
    fn pop_to(&mut self, idx: usize) {
        self.stack.truncate(idx);
    }

    fn close_tag(&mut self, tag: &str) {
        if tag == "html" || tag == "body" {
            // Keep html/body open for late content; just drop deeper elements.
            if let Some(body) = self.body {
                if let Some(pos) = self.stack.iter().position(|&id| id == body) {
                    self.stack.truncate(pos + 1);
                    return;
                }
            }
            return;
        }
        if let Some(pos) = self
            .stack
            .iter()
            .rposition(|&id| self.nodes[id].tag() == Some(tag))
        {
            // Never pop the root/html/body markers for stray end tags of
            // containers that still matter (except when actually closing them).
            if pos == 0 {
                return;
            }
            self.pop_to(pos);
        }
    }

    fn close_open_until(&mut self, tags: &[&str], stop: &[&str]) {
        for i in (1..self.stack.len()).rev() {
            let t = self.nodes[self.stack[i]].tag().unwrap_or("");
            if tags.contains(&t) {
                self.stack.truncate(i);
                return;
            }
            if stop.contains(&t) {
                return;
            }
        }
    }

    fn implicit_close(&mut self, tag: &str) {
        if P_CLOSERS.contains(&tag) {
            // Close an open <p> in the current scope.
            self.close_open_until(&["p"], &["html", "body", "table", "td", "th", "li"]);
        }
        match tag {
            "li" => self.close_open_until(&["li"], &["ul", "ol", "menu", "dir"]),
            "dt" | "dd" => self.close_open_until(&["dt", "dd"], &["dl"]),
            "tr" => self.close_open_until(&["tr"], &["table", "thead", "tbody", "tfoot"]),
            "td" | "th" => {
                self.close_open_until(&["td", "th"], &["tr", "table", "thead", "tbody", "tfoot"])
            }
            "thead" | "tbody" | "tfoot" => {
                self.close_open_until(
                    &["thead", "tbody", "tfoot", "tr", "td", "th"],
                    &["table"],
                )
            }
            "option" => self.close_open_until(&["option"], &["select", "optgroup"]),
            "optgroup" => self.close_open_until(&["option", "optgroup"], &["select"]),
            "a" => self.close_open_until(&["a"], &["body", "html"]),
            _ => {}
        }
    }

    fn start_tag(&mut self, tag: &str, attrs: Vec<Attr>, self_closing: bool, after: usize) {
        match tag {
            "html" => {
                let id = self.ensure_html();
                // Merge attributes such as lang/class on repeated <html>.
                for a in attrs {
                    if self.nodes[id].attr(&a.name).is_none() {
                        self.nodes[id].attrs.push(a);
                    }
                }
                if self.stack.len() <= 1 {
                    self.stack.push(id);
                }
                return;
            }
            "head" => {
                self.ensure_html();
                let head = self.ensure_head();
                if self.body.is_none() && self.stack.last().copied() != Some(head) {
                    self.stack.push(head);
                }
                return;
            }
            "body" => {
                self.ensure_html();
                let html = self.html.unwrap();
                if self.body.is_none() {
                    self.ensure_head();
                    let body = self.add_element(html, "body", attrs);
                    self.body = Some(body);
                    while self.stack.len() > 1 {
                        self.stack.pop();
                    }
                    if self.stack.last().copied() != Some(html) {
                        self.stack.push(html);
                    }
                    self.stack.push(body);
                } else if let Some(body) = self.body {
                    for a in attrs {
                        if self.nodes[body].attr(&a.name).is_none() {
                            self.nodes[body].attrs.push(a);
                        }
                    }
                }
                return;
            }
            _ => {}
        }

        let in_head = self.body.is_none();
        if in_head {
            if HEAD_ONLY_TAGS.contains(&tag) {
                self.ensure_html();
                let head = self.ensure_head();
                while self.stack.len() > 1 && self.stack.last().copied() != Some(head) {
                    let top = *self.stack.last().unwrap();
                    if top == self.html.unwrap() || top == 0 {
                        break;
                    }
                    self.stack.pop();
                }
                if self.stack.last().copied() != Some(head) {
                    if self.stack.last().copied() == Some(0) {
                        self.stack.push(self.html.unwrap());
                    }
                    self.stack.push(head);
                }
            } else {
                self.ensure_body();
            }
        } else if self.stack.last().copied() == Some(0) || !self.stack.contains(&self.body.unwrap_or(0)) {
            // Stray content after </body> or a malformed root context.
            if self.stack.last().copied() == Some(0) || self.stack.len() <= 1 {
                self.ensure_body();
            }
        }

        self.implicit_close(tag);

        let parent = self.current();
        // Styles/scripts encountered outside body/head are still meaningful for CSS.
        let id = self.add_element(parent, tag, attrs);
        if VOID_TAGS.contains(&tag) || self_closing {
            return;
        }
        if RAW_TEXT_TAGS.contains(&tag) {
            let closer = alloc::format!("</{}", tag);
            let rel = find_ascii_case_insensitive(&self.bytes[after..], closer.as_bytes());
            let (content_start, content_end, next_i) = match rel {
                Some(rel) => {
                    let cs = after + rel;
                    let close_end = self.bytes[cs..]
                        .iter()
                        .position(|&b| b == b'>')
                        .map(|p| cs + p + 1)
                        .unwrap_or(self.bytes.len());
                    (after, cs, close_end)
                }
                None => (after, self.bytes.len(), self.bytes.len()),
            };
            let raw = &self.text[content_start..content_end];
            match tag {
                "style" => {
                    let media = self.nodes[id].attr("media").map(|s| s.to_string());
                    self.style_blocks.push((raw.to_string(), media));
                    // Keep the CSS text on the style element so JS can read or
                    // mutate it and the cascade can rescan live style elements.
                    self.append_text(id, raw);
                }
                "script" => {
                    self.script_sources.push((id, raw.to_string()));
                }
                "title" => {
                    if self.title.is_empty() {
                        self.title = normalize_space(&decode_entities(raw));
                    }
                }
                "textarea" => {
                    let decoded = decode_entities(raw);
                    self.append_text(id, &decoded);
                }
                _ => {}
            }
            // Parser jumps past the closing tag; adjust the loop index via a
            // stored field. `start_tag` returns nothing, so raw content is
            // handled by the caller through `self.skip_to`.
            self.skip_to = Some(next_i);
            return;
        }
        if self.stack.len() < 64 {
            self.stack.push(id);
        }
    }

    fn ensure_document_skeleton(&mut self) {
        self.ensure_html();
        if self.head.is_none() {
            self.ensure_head();
        }
        if self.body.is_none() {
            self.ensure_body();
        }
    }
}

/// Upper bound on DOM nodes created from one response. Hostile or huge pages
/// are truncated instead of exhausting the kernel heap.
const MAX_DOM_NODES: usize = 8192;

/// Parse an HTML document into an arena DOM.
pub fn parse_html(html: &str) -> Dom {
    let mut p = Parser::new(html);
    let bytes = p.bytes;
    let mut i = 0usize;

    while i < bytes.len() && p.nodes.len() < MAX_DOM_NODES {
        if let Some(skip) = p.skip_to.take() {
            i = skip;
            continue;
        }
        if bytes[i] != b'<' {
            let start = i;
            while i < bytes.len() && bytes[i] != b'<' {
                i += 1;
            }
            let raw = &html[start..i];
            let decoded = decode_entities(raw);
            let parent = p.current();
            if parent == 0 {
                if decoded.chars().all(|c| c.is_whitespace()) {
                    continue;
                }
                p.ensure_body();
            } else if p.body.is_none() && p.current_is_head_like() {
                if decoded.chars().all(|c| c.is_whitespace()) {
                    continue;
                }
                p.ensure_body();
            }
            let parent = p.current();
            if parent != 0 {
                p.append_text(parent, &decoded);
            }
            continue;
        }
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
            if bytes[i..].starts_with(b"<![CDATA[") {
                if let Some(end) = find_subslice(&bytes[i + 9..], b"]]>") {
                    let text = &html[i + 9..i + 9 + end];
                    let parent = p.current();
                    if parent != 0 {
                        p.append_text(parent, text);
                    }
                    i = i + 9 + end + 3;
                    continue;
                }
            }
            if let Some(end) = bytes[i..].iter().position(|&b| b == b'>') {
                i += end + 1;
            } else {
                break;
            }
            continue;
        }
        // End tag.
        if i + 1 < bytes.len() && bytes[i + 1] == b'/' {
            let Some(rel_end) = bytes[i..].iter().position(|&b| b == b'>') else {
                break;
            };
            let end = i + rel_end;
            let inner = html[i + 2..end].trim();
            let name_end = inner
                .find(|c: char| c.is_ascii_whitespace() || c == '/')
                .unwrap_or(inner.len());
            let tag = ascii_lower(&inner[..name_end]);
            if !tag.is_empty() {
                p.close_tag(&tag);
            }
            i = end + 1;
            continue;
        }
        // Start tag.
        if i + 1 < bytes.len() && bytes[i + 1].is_ascii_alphabetic() {
            let (tag, attrs, self_closing, after) = parse_start_tag(html, i);
            if tag.is_empty() {
                // Not a valid tag: emit the '<' as text.
                let parent = p.current();
                if parent != 0 {
                    p.append_text(parent, "<");
                }
                i += 1;
                continue;
            }
            p.start_tag(&tag, attrs, self_closing, after);
            if let Some(skip) = p.skip_to.take() {
                i = skip;
            } else {
                i = after;
            }
            continue;
        }
        // Stray '<' in text.
        let parent = p.current();
        if parent != 0 {
            p.append_text(parent, "<");
        }
        i += 1;
    }

    p.ensure_document_skeleton();
    // Keep only the wanted metadata before dropping parser state.
    let mut nodes = core::mem::take(&mut p.nodes);
    // Remove unused nodes? None are discarded; every node remains reachable.
    if nodes.is_empty() {
        nodes.push(Node {
            kind: NodeKind::Document,
            attrs: Vec::new(),
            children: Vec::new(),
            parent: None,
        });
    }
    // Root document node is always index 0.
    if !matches!(nodes[0].kind, NodeKind::Document) {
        nodes.insert(
            0,
            Node {
                kind: NodeKind::Document,
                attrs: Vec::new(),
                children: Vec::new(),
                parent: None,
            },
        );
    }
    Dom {
        nodes,
        root: 0,
        title: core::mem::take(&mut p.title),
        style_blocks: core::mem::take(&mut p.style_blocks),
        script_sources: core::mem::take(&mut p.script_sources),
    }
}

fn parse_start_tag(html: &str, start: usize) -> (String, Vec<Attr>, bool, usize) {
    let bytes = html.as_bytes();
    let mut i = start + 1;
    let name_start = i;
    while i < bytes.len() {
        let b = bytes[i];
        if b.is_ascii_whitespace() || b == b'>' || b == b'/' {
            break;
        }
        i += 1;
    }
    let tag = ascii_lower(&html[name_start..i]);
    let mut attrs = Vec::new();
    let mut self_closing = false;
    loop {
        while i < bytes.len() && bytes[i].is_ascii_whitespace() {
            i += 1;
        }
        if i >= bytes.len() {
            break;
        }
        if bytes[i] == b'>' {
            i += 1;
            break;
        }
        if bytes[i] == b'/' {
            self_closing = true;
            i += 1;
            continue;
        }
        // Attribute name.
        let a_start = i;
        while i < bytes.len()
            && !bytes[i].is_ascii_whitespace()
            && bytes[i] != b'='
            && bytes[i] != b'>'
            && bytes[i] != b'/'
        {
            i += 1;
        }
        if i == a_start {
            i += 1;
            continue;
        }
        let name = ascii_lower(&html[a_start..i]);
        while i < bytes.len() && bytes[i].is_ascii_whitespace() {
            i += 1;
        }
        let mut value = String::new();
        if i < bytes.len() && bytes[i] == b'=' {
            i += 1;
            while i < bytes.len() && bytes[i].is_ascii_whitespace() {
                i += 1;
            }
            if i < bytes.len() && (bytes[i] == b'"' || bytes[i] == b'\'') {
                let quote = bytes[i];
                i += 1;
                let v_start = i;
                while i < bytes.len() && bytes[i] != quote {
                    i += 1;
                }
                value = decode_entities(&html[v_start..i]);
                if i < bytes.len() {
                    i += 1;
                }
            } else {
                let v_start = i;
                while i < bytes.len() && !bytes[i].is_ascii_whitespace() && bytes[i] != b'>' {
                    i += 1;
                }
                value = decode_entities(&html[v_start..i]);
            }
        }
        if !attrs.iter().any(|a: &Attr| a.name == name) {
            attrs.push(Attr { name, value });
        }
    }
    (tag, attrs, self_closing, i)
}

impl<'a> Parser<'a> {
    fn current_is_head_like(&self) -> bool {
        if let Some(&cur) = self.stack.last() {
            if let Some(t) = self.nodes[cur].tag() {
                return self.stack.iter().any(|&id| self.nodes[id].tag() == Some("head"))
                    || HEAD_ONLY_TAGS.contains(&t);
            }
        }
        false
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn text_of(dom: &Dom, id: NodeId) -> String {
        let mut out = String::new();
        fn walk(dom: &Dom, id: NodeId, out: &mut String) {
            match &dom.nodes[id].kind {
                NodeKind::Text(t) => out.push_str(t),
                _ => {
                    for &c in &dom.nodes[id].children {
                        walk(dom, c, out);
                    }
                }
            }
        }
        walk(dom, id, &mut out);
        out
    }

    #[test]
    fn parses_document_and_title() {
        let dom = parse_html(
            "<!doctype html><html lang=\"fr\"><head><title>Bonjour &amp; bienvenue</title>\
             <style>body { color: red; }</style><script>alert('x')</script></head>\
             <body><h1>Mini Design</h1><p>Un paragraphe <a href=\"/x\">avec un lien</a> &eacute;l&eacute;gant.</p>\
             <ul><li>Premier</li><li>Deuxi&egrave;me</li></ul></body></html>",
        );
        assert_eq!(dom.title, "Bonjour & bienvenue");
        assert_eq!(dom.style_blocks.len(), 1);
        assert!(dom.style_blocks[0].0.contains("color: red"));
        assert!(!text_of(&dom, dom.root).contains("alert"));
        let body = dom.body();
        let body_text = text_of(&dom, body);
        assert!(body_text.contains("Un paragraphe avec un lien élégant."));
        let lis: Vec<_> = dom
            .nodes
            .iter()
            .filter(|n| n.tag() == Some("li"))
            .collect();
        assert_eq!(lis.len(), 2);
    }

    #[test]
    fn recovers_implicit_closes_and_malformed_markup() {
        let dom = parse_html(
            "<html><body><p>Un<p>Deux<ul><li>a<li>b</ul>\
             <table><tr><td>x<td>y<tr><td>z<td>w</table>\
             <div>fin <b>gras</div>",
        );
        let tags = |tag: &str| dom.nodes.iter().filter(|n| n.tag() == Some(tag)).count();
        assert_eq!(tags("p"), 2);
        assert_eq!(tags("li"), 2);
        assert_eq!(tags("tr"), 2);
        assert_eq!(tags("td"), 4);
        let body = text_of(&dom, dom.body());
        for needle in ["Un", "Deux", "a", "b", "x", "y", "z", "w", "fin", "gras"] {
            assert!(body.contains(needle), "missing {needle} in {body}");
        }
    }

    #[test]
    fn raw_text_style_and_script_can_contain_angle_brackets() {
        let dom = parse_html(
            "<html><head><style>p > a { color: blue; } .x::before { content: \"<b>\"; }</style>\
             <script>if (a < b && c > d) { alert('<p>'); }</script></head>\
             <body><p class=\"x\">Texte</p></body></html>",
        );
        assert_eq!(dom.style_blocks.len(), 1);
        assert!(dom.style_blocks[0].0.contains("p > a"));
        let body = text_of(&dom, dom.body());
        assert!(body.contains("Texte"));
        assert!(!body.contains("alert"));
    }

    #[test]
    fn attributes_entities_and_void_elements() {
        let dom = parse_html(
            "<body><a class=\"nav primary\" href=\"/x?a=1&amp;b=2\" data-x='y'>Lien</a><br><img src=x alt=\"A &quot;B&quot;\"></body>",
        );
        let a = dom.find_first("a").unwrap();
        assert_eq!(dom.attr(a, "href"), Some("/x?a=1&b=2"));
        assert!(dom.node(a).has_class("primary"));
        assert!(dom.find_first("br").is_some());
        let img = dom.find_first("img").unwrap();
        assert_eq!(dom.attr(img, "alt"), Some("A \"B\""));
    }
}
