//! Block / inline / flex / grid / table layout for the built-in HTML renderer.
//!
//! The engine turns a styled DOM into a flat, paint-ready display list
//! (`PaintBox`) plus clickable link regions. Coordinates are document
//! coordinates; the browser widget translates them by its viewport origin and
//! scroll offset when painting.

use alloc::format;
use alloc::rc::Rc;
use alloc::string::{String, ToString};
use alloc::vec;
use alloc::vec::Vec;

use super::cascade::StyledDocument;
use super::dom::{NodeId, NodeKind};
use super::style::*;
use crate::gfx::canvas::Rect;
use crate::gfx::font::{self, FontId};
use crate::image::{Image, ImageMap};

#[derive(Clone, Debug)]
pub struct LinkRegion {
    pub rect: Rect,
    pub href: String,
    /// Element that produced this link (used as JS event target).
    pub node: NodeId,
}

#[derive(Clone, Debug)]
pub enum PaintKind {
    Box,
    Text {
        text: String,
        font: FontId,
        color: Rgba,
        underline: bool,
        line_through: bool,
        baseline_off: i32,
    },
    Placeholder {
        label: String,
        font: FontId,
        color: Rgba,
    },
    /// Decoded image painted inside the element's content box.
    Image {
        image: Rc<Image>,
        /// Content box in document coordinates (translated with the box).
        content: Rect,
    },
}

#[derive(Clone, Debug)]
pub struct PaintBox {
    pub rect: Rect,
    pub style: ComputedStyle,
    pub kind: PaintKind,
    /// DOM element targeted by pointer hit-testing (0 = document root).
    pub node: NodeId,
}

#[derive(Clone, Debug)]
pub struct Layout {
    pub boxes: Vec<PaintBox>,
    pub links: Vec<LinkRegion>,
    pub width: i32,
    pub height: i32,
    pub background: Rgba,
    pub title: String,
}

#[derive(Clone, Debug, Default)]
struct Fragment {
    boxes: Vec<PaintBox>,
    links: Vec<LinkRegion>,
}

impl Fragment {
    fn translate(&mut self, dx: i32, dy: i32) {
        if dx == 0 && dy == 0 {
            return;
        }
        for b in &mut self.boxes {
            b.rect.x += dx;
            b.rect.y += dy;
            if let PaintKind::Image { content, .. } = &mut b.kind {
                content.x += dx;
                content.y += dy;
            }
        }
        for l in &mut self.links {
            l.rect.x += dx;
            l.rect.y += dy;
        }
    }

}

#[derive(Clone, Debug)]
struct BlockResult {
    fragment: Fragment,
    /// Resolved margins (top, right, bottom, left). Auto margins are resolved.
    margin: [i32; 4],
    border_w: i32,
    border_h: i32,
    content_x: i32,
    content_y: i32,
    content_h: i32,
}

#[derive(Clone, Copy, Debug)]
struct BoxModel {
    padding: [i32; 4],
    border: [i32; 4],
    margin: [i32; 4],
    auto_left: bool,
    auto_right: bool,
    extra_x: i32,
    extra_y: i32,
}

fn resolve_len(size: Size, base: i32) -> i32 {
    match size {
        Size::Auto => 0,
        Size::Px(v) => v,
        Size::Percent(p) => ((base as i64 * p as i64) / 100) as i32,
    }
}

fn resolve_len_opt(size: Size, base: i32) -> Option<i32> {
    match size {
        Size::Auto => None,
        Size::Px(v) => Some(v),
        Size::Percent(p) => {
            if base > 0 {
                Some(((base as i64 * p as i64) / 100) as i32)
            } else {
                None
            }
        }
    }
}

fn resolve_padding(size: Size, base: i32) -> i32 {
    resolve_len(size, base).max(0)
}

fn visual_style(style: &ComputedStyle) -> ComputedStyle {
    let mut s = *style;
    for i in 0..4 {
        if s.border_style[i] == BorderStyle::None {
            s.border_width[i] = 0;
        } else {
            s.border_width[i] = s.border_width[i].max(0);
            if s.border_color[i].a == 0 {
                s.border_color[i] = s.color;
            }
        }
    }
    s.border_radius = s.border_radius.max(0);
    s
}

fn resolve_box_model(style: &ComputedStyle, cb_w: i32) -> BoxModel {
    let padding = [
        resolve_padding(style.padding[0], cb_w),
        resolve_padding(style.padding[1], cb_w),
        resolve_padding(style.padding[2], cb_w),
        resolve_padding(style.padding[3], cb_w),
    ];
    let mut border = [0i32; 4];
    for i in 0..4 {
        if style.border_style[i] != BorderStyle::None {
            border[i] = style.border_width[i].max(0);
        }
    }
    let auto_left = style.margin[3].is_auto();
    let auto_right = style.margin[1].is_auto();
    let margin = [
        resolve_len(style.margin[0], cb_w),
        if auto_right { 0 } else { resolve_len(style.margin[1], cb_w) },
        resolve_len(style.margin[2], cb_w),
        if auto_left { 0 } else { resolve_len(style.margin[3], cb_w) },
    ];
    let extra_x = padding[1] + padding[3] + border[1] + border[3];
    let extra_y = padding[0] + padding[2] + border[0] + border[2];
    BoxModel {
        padding,
        border,
        margin,
        auto_left,
        auto_right,
        extra_x,
        extra_y,
    }
}

fn collapse_margins(a: i32, b: i32) -> i32 {
    if a >= 0 && b >= 0 {
        a.max(b)
    } else if a <= 0 && b <= 0 {
        a.min(b)
    } else {
        a + b
    }
}

fn compose_over_white(c: Rgba) -> Rgba {
    if c.a >= 255 {
        Rgba { a: 255, ..c }
    } else if c.a == 0 {
        Rgba::WHITE
    } else {
        let a = c.a as u16;
        let inv = 255 - a;
        Rgba::rgb(
            ((c.r as u16 * a + 255 * inv + 127) / 255) as u8,
            ((c.g as u16 * a + 255 * inv + 127) / 255) as u8,
            ((c.b as u16 * a + 255 * inv + 127) / 255) as u8,
        )
    }
}

fn is_replaced_tag(tag: &str) -> bool {
    matches!(tag, "img" | "input" | "textarea" | "select")
}

fn parse_attr_dim(node: &super::dom::Node, name: &str) -> Option<i32> {
    let raw = node.attr(name)?.trim();
    let digits: String = raw.chars().take_while(|c| c.is_ascii_digit()).collect();
    digits.parse::<i32>().ok().filter(|v| *v > 0)
}

fn element_href<'a>(doc: &'a StyledDocument, node: NodeId) -> Option<&'a str> {
    let n = &doc.dom.nodes[node];
    if n.tag() == Some("a") {
        if let Some(href) = n.attr("href") {
            let h = href.trim();
            if !h.is_empty() {
                return Some(h);
            }
        }
    }
    None
}

/// Build the layout tree for a styled document (images stay placeholders).
pub fn build_layout(doc: &StyledDocument) -> Layout {
    build_layout_inner(doc, None, "")
}

/// Build the layout tree using decoded images from `images`. `<img src>` values
/// are resolved against `base_url` into the same canonical keys as the map
/// (or matched verbatim for `data:` URIs and when `base_url` is empty).
pub fn build_layout_with_images(doc: &StyledDocument, images: &ImageMap, base_url: &str) -> Layout {
    build_layout_inner(doc, Some(images), base_url)
}

fn build_layout_inner(doc: &StyledDocument, images: Option<&ImageMap>, base_url: &str) -> Layout {
    let engine = Engine { doc, images, base_url };
    let vw = doc.viewport_w.max(1);
    let vh = doc.viewport_h.max(1);
    let html = doc.dom.find_first("html").unwrap_or(doc.dom.root);
    let mut ropts = LayoutOpts::new(vw);
    ropts.cb_h = Some(vh);
    ropts.auto_center = true;
    let root = engine.layout_block(html, ropts);

    let dom = &doc.dom;
    let html_style = *doc.styles.get(html).unwrap_or(&ComputedStyle::default());
    let body = dom.body();
    let body_style = *doc.styles.get(body).unwrap_or(&ComputedStyle::default());

    // Propagate the body (then html) background to the page canvas so short
    // pages with a dark body still paint the whole viewport.
    let pick_bg = |s: &ComputedStyle| -> Option<Rgba> {
        let c = if s.background.a > 0 {
            Some(s.background)
        } else if let Some((g, _, _)) = s.gradient {
            Some(g)
        } else {
            None
        };
        c
    };
    let background = if body != html {
        pick_bg(&body_style)
            .or_else(|| pick_bg(&html_style))
            .map(compose_over_white)
            .unwrap_or(Rgba::WHITE)
    } else {
        pick_bg(&html_style)
            .map(compose_over_white)
            .unwrap_or(Rgba::WHITE)
    };

    // The document can be taller than the root box when fixed heights or
    // explicitly positioned content overflow; include all painted boxes.
    let mut content_bottom = root.border_h + root.margin[2].max(0);
    for b in &root.fragment.boxes {
        let bottom = b.rect.bottom();
        if bottom > content_bottom {
            content_bottom = bottom;
        }
    }
    let height = content_bottom.max(1);

    Layout {
        boxes: root.fragment.boxes,
        links: root.fragment.links,
        width: vw,
        height,
        background,
        title: dom.title.clone(),
    }
}

struct Engine<'a> {
    doc: &'a StyledDocument,
    images: Option<&'a ImageMap>,
    base_url: &'a str,
}

// ---------------------------------------------------------------------------
// Text shaping helpers (character-subset fallback + CSS text-transform)
// ---------------------------------------------------------------------------

fn fallback_glyph(ch: char) -> Option<char> {
    match ch {
        '\u{2018}' | '\u{2019}' => Some('\''),
        '\u{201c}' | '\u{201d}' => Some('"'),
        '\u{2013}' | '\u{2014}' => Some('-'),
        '\u{2026}' => Some('.'),
        '\u{00a0}' | '\u{2007}' | '\u{202f}' => Some(' '),
        '\u{2022}' => Some('*'),
        '\u{00b7}' => Some('-'),
        '\u{00ab}' | '\u{00bb}' => Some('"'),
        '\u{2039}' | '\u{203a}' => Some('\''),
        '\u{2212}' => Some('-'),
        '\u{00d7}' => Some('x'),
        '\u{00f7}' => Some('/'),
        '\u{00a9}' => Some('c'),
        '\u{00ae}' => Some('R'),
        '\u{2122}' => Some('T'),
        '\u{0152}' => Some('O'),
        '\u{0153}' => Some('o'),
        '\u{20ac}' => Some('E'),
        '\u{00a3}' => Some('L'),
        '\u{00a5}' => Some('Y'),
        '\u{00a2}' => Some('c'),
        '\u{2190}' => Some('<'),
        '\u{2192}' => Some('>'),
        '\u{2191}' => Some('^'),
        '\u{2193}' => Some('v'),
        '\u{2713}' => Some('v'),
        '\u{00b0}' => Some('o'),
        '\u{00bd}' => Some('1'),
        '\u{00bc}' => Some('1'),
        '\u{00be}' => Some('3'),
        '\u{00b1}' => Some('+'),
        '\u{00d8}' => Some('O'),
        '\u{00f8}' => Some('o'),
        '\u{00df}' => Some('B'),
        '\u{00c6}' => Some('A'),
        '\u{00e6}' => Some('a'),
        _ => None,
    }
}

fn map_char_for_font(ch: char, font: FontId) -> Option<char> {
    let set = font.set();
    if set.glyph(ch).is_some() {
        return Some(ch);
    }
    if let Some(f) = fallback_glyph(ch) {
        if set.glyph(f).is_some() {
            return Some(f);
        }
    }
    if ch.is_control() {
        return None;
    }
    Some('?')
}

/// Map text to glyphs available in the baked Inter subsets, applying
/// `text-transform`. Whitespace and newlines are preserved for the tokenizer.
pub fn shape_text(raw: &str, style: &ComputedStyle) -> String {
    let font = style.font_id();
    let mut out = String::with_capacity(raw.len());
    let mut capitalize_next = true;
    for ch in raw.chars() {
        if ch == '\r' {
            continue;
        }
        if ch == '\n' {
            out.push('\n');
            capitalize_next = true;
            continue;
        }
        if ch == '\t' {
            if style.white_space.preserves_spaces() {
                for _ in 0..4 {
                    if map_char_for_font(' ', font).is_some() {
                        out.push(' ');
                    }
                }
            } else {
                out.push(' ');
            }
            capitalize_next = true;
            continue;
        }
        if ch.is_whitespace() {
            out.push(' ');
            capitalize_next = true;
            continue;
        }
        let transformed = match style.text_transform {
            TextTransform::None => Some(ch),
            TextTransform::Uppercase => {
                let mut it = ch.to_uppercase();
                let first = it.next();
                for extra in it {
                    for c in extra.to_lowercase() {
                        if let Some(m) = map_char_for_font(c, font) {
                            out.push(m);
                        }
                    }
                }
                first
            }
            TextTransform::Lowercase => {
                let mut it = ch.to_lowercase();
                let first = it.next();
                for extra in it {
                    if let Some(m) = map_char_for_font(extra, font) {
                        out.push(m);
                    }
                }
                first
            }
            TextTransform::Capitalize => {
                if capitalize_next {
                    capitalize_next = false;
                    let mut it = ch.to_uppercase();
                    let first = it.next();
                    for extra in it {
                        if let Some(m) = map_char_for_font(extra, font) {
                            out.push(m);
                        }
                    }
                    first
                } else {
                    Some(ch)
                }
            }
        };
        if let Some(c) = transformed {
            if let Some(m) = map_char_for_font(c, font) {
                out.push(m);
            }
        }
    }
    out
}

fn measure_collapsed(text: &str, font: FontId) -> i32 {
    let mut out = String::with_capacity(text.len());
    let mut pending_space = false;
    for ch in text.chars() {
        if ch == '\n' || ch.is_whitespace() {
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
    font::text_width(&out, font)
}

fn measure_text_content(raw: &str, style: &ComputedStyle) -> i32 {
    let shaped = shape_text(raw, style);
    let font = style.font_id();
    if style.white_space.preserves_newlines() {
        let mut max_w = 0;
        for line in shaped.split('\n') {
            let w = if style.white_space.preserves_spaces() {
                font::text_width(line, font)
            } else {
                measure_collapsed(line, font)
            };
            if w > max_w {
                max_w = w;
            }
        }
        max_w
    } else {
        measure_collapsed(&shaped, font)
    }
}

fn box_limits(style: &ComputedStyle, cb_w: i32, extra: i32) -> (i32, Option<i32>) {
    let conv = |v: i32| -> i32 {
        let raw = v.max(0);
        if style.border_box {
            raw.max(extra)
        } else {
            raw + extra
        }
    };
    let min_b = resolve_len_opt(style.min_width, cb_w)
        .map(conv)
        .unwrap_or(extra)
        .max(extra);
    let max_b = resolve_len_opt(style.max_width, cb_w).map(conv);
    (min_b, max_b)
}

fn clamp_border_width(b: i32, min_b: i32, max_b: Option<i32>, extra: i32) -> i32 {
    let mut v = b.max(extra).max(min_b);
    if let Some(mx) = max_b {
        v = v.min(mx.max(extra));
    }
    v.max(0)
}

// ---------------------------------------------------------------------------
// Intrinsic (max-content) measurement
// ---------------------------------------------------------------------------

impl<'a> Engine<'a> {
    fn preferred_border_width(&self, node: NodeId, cb_w: i32) -> i32 {
        let n = &self.doc.dom.nodes[node];
        let style = self.doc.styles[node];
        if style.display == Display::None {
            return 0;
        }
        if let NodeKind::Text(raw) = &n.kind {
            return measure_text_content(raw, &style);
        }
        let bm = resolve_box_model(&style, cb_w);
        let extra = bm.extra_x;
        let min_b;
        let max_b;
        {
            let (mn, mx) = box_limits(&style, cb_w, extra);
            min_b = mn;
            max_b = mx;
        }
        if let Some(w) = resolve_len_opt(style.width, cb_w) {
            let border_raw = if style.border_box { w.max(extra) } else { w.max(0) + extra };
            return clamp_border_width(border_raw, min_b, max_b, extra);
        }
        let tag = n.tag().unwrap_or("");
        let content = match tag {
            "img" => self.image_intrinsic_size(node, &style, cb_w).0,
            "input" => 180,
            "textarea" => 200,
            "select" => 120,
            "br" => 0,
            _ => self.preferred_content_width(node, &style, cb_w),
        };
        clamp_border_width(content + extra, min_b, max_b, extra)
    }

    /// Preferred content width of an element (excluding its own padding,
    /// border and margins), including inline children and block maxima.
    fn preferred_content_width(&self, node: NodeId, style: &ComputedStyle, cb_w: i32) -> i32 {
        let n = &self.doc.dom.nodes[node];
        let tag = n.tag().unwrap_or("");
        if tag == "img" {
            return self.image_intrinsic_size(node, style, cb_w).0;
        }
        if tag == "input" {
            return 180;
        }
        if tag == "textarea" {
            return 200;
        }
        if tag == "select" {
            return 120;
        }
        let mut inline_sum = 0i32;
        let mut block_max = 0i32;
        let mut any_inline = false;
        if style.display.is_flex()
            && style.flex_direction.is_row()
            && matches!(style.display, Display::Flex | Display::InlineFlex)
        {
            let mut sum = 0i32;
            let mut count = 0i32;
            for &c in &n.children {
                let cs = self.doc.styles[c];
                if cs.display == Display::None {
                    continue;
                }
                if count > 0 {
                    sum += style.col_gap.max(0);
                }
                let cbm = resolve_box_model(&cs, cb_w);
                sum += cbm.margin[3] + self.preferred_border_width(c, cb_w) + cbm.margin[1];
                count += 1;
            }
            return sum;
        }
        for &child in &n.children {
            let cn = &self.doc.dom.nodes[child];
            let cs = self.doc.styles[child];
            if cs.display == Display::None {
                continue;
            }
            let is_inline = match &cn.kind {
                NodeKind::Text(_) => true,
                NodeKind::Element(_) => cs.display.is_inline_level() || cn.tag() == Some("br"),
                NodeKind::Document => false,
            };
            if is_inline {
                any_inline = true;
                if let NodeKind::Text(raw) = &cn.kind {
                    inline_sum += measure_text_content(raw, &cs);
                } else {
                    let cbm = resolve_box_model(&cs, cb_w);
                    inline_sum += cbm.margin[3] + self.preferred_border_width(child, cb_w) + cbm.margin[1];
                }
            } else {
                let cbm = resolve_box_model(&cs, cb_w);
                let w = cbm.margin[3] + self.preferred_border_width(child, cb_w) + cbm.margin[1];
                if w > block_max {
                    block_max = w;
                }
            }
        }
        let inner = if any_inline { inline_sum } else { 0 };
        inner.max(block_max)
    }

    fn lookup_image(&self, node: NodeId) -> Option<Rc<Image>> {
        let images = self.images?;
        let n = &self.doc.dom.nodes[node];
        let src = n.attr("src")?.trim();
        if src.is_empty() {
            return None;
        }
        let key = if crate::image::starts_with_data_scheme(src) || self.base_url.is_empty() {
            src.to_string()
        } else {
            crate::image::resolve_image_key(self.base_url, src)?
        };
        images.get(&key).cloned()
    }

    fn image_natural_size(&self, node: NodeId) -> Option<(i64, i64)> {
        self.lookup_image(node)
            .map(|img| (img.width.max(1) as i64, img.height.max(1) as i64))
    }

    fn image_intrinsic_size(&self, node: NodeId, style: &ComputedStyle, cb_w: i32) -> (i32, i32) {
        let n = &self.doc.dom.nodes[node];
        let bm = resolve_box_model(style, cb_w);
        let extra_x = bm.extra_x;
        let extra_y = bm.extra_y;
        let natural = self.image_natural_size(node);
        let css_w = resolve_len_opt(style.width, cb_w);
        let css_h = resolve_len_opt(style.height, 0);
        let attr_w = parse_attr_dim(n, "width");
        let attr_h = parse_attr_dim(n, "height");
        let req_w = css_w
            .map(|v| if style.border_box { (v - extra_x).max(0) } else { v.max(0) })
            .or(attr_w);
        let req_h = css_h
            .map(|v| if style.border_box { (v - extra_y).max(0) } else { v.max(0) })
            .or(attr_h);
        let explicit_w = css_w.is_some() || attr_w.is_some();
        let explicit_h = css_h.is_some() || attr_h.is_some();
        let (content_w, content_h) = if let Some((nw, nh)) = natural {
            match (req_w, req_h) {
                (Some(w), Some(h)) => (w.max(1), h.max(1)),
                (Some(w), None) => {
                    let w = w.max(1) as i64;
                    (w as i32, (((w * nh + nw / 2) / nw).max(1)) as i32)
                }
                (None, Some(h)) => {
                    let h = h.max(1) as i64;
                    ((((h * nw + nh / 2) / nh).max(1)) as i32, h as i32)
                }
                (None, None) => (nw as i32, nh as i32),
            }
        } else {
            (req_w.unwrap_or(140).max(1), req_h.unwrap_or(90).max(1))
        };
        let mut w = (content_w + extra_x).max(2);
        let mut h = (content_h + extra_y).max(2);
        let (min_w, max_w) = box_limits(style, cb_w, extra_x);
        let clamped_w = clamp_border_width(w, min_w, max_w, extra_x);
        if let Some((nw, nh)) = natural {
            if clamped_w != w && !explicit_h {
                let cw = (clamped_w - extra_x).max(1) as i64;
                let ch = (((cw * nh + nw / 2) / nw).max(1)) as i32;
                h = (ch + extra_y).max(2);
            }
        }
        w = clamped_w;
        if let Some(mh) = resolve_len_opt(style.max_height, 0) {
            let mx = if style.border_box { mh.max(extra_y) } else { mh.max(0) + extra_y };
            let new_h = h.min(mx);
            if let Some((nw, nh)) = natural {
                if new_h != h && !explicit_w {
                    let ch = (new_h - extra_y).max(1) as i64;
                    let cw = (((ch * nw + nh / 2) / nh).max(1)) as i32;
                    w = clamp_border_width(cw + extra_x, min_w, max_w, extra_x);
                }
            }
            h = new_h;
        }
        if let Some(mh) = resolve_len_opt(style.min_height, 0) {
            let mn = if style.border_box { mh.max(extra_y) } else { mh.max(0) + extra_y };
            h = h.max(mn);
        }
        (w.clamp(2, 4000), h.clamp(2, 4000))
    }

    /// Resolve used content/border width and horizontal margins for a box.
    /// `assigned` forces a border-box width (flex/grid/table stretch).
    fn resolve_widths(
        &self,
        node: NodeId,
        style: &ComputedStyle,
        cb_w: i32,
        assigned: Option<i32>,
        shrink: bool,
        allow_auto_center: bool,
        bm: &mut BoxModel,
    ) -> (i32, i32) {
        let extra = bm.extra_x;
        let (min_b, max_b) = box_limits(style, cb_w, extra);
        let to_border = |v: i32| -> i32 {
            let raw = v.max(0);
            if style.border_box { raw } else { raw + extra }
        };
        let _ = allow_auto_center;
        let distribute_auto = |border_w: i32, bm: &mut BoxModel| {
            if !bm.auto_left && !bm.auto_right {
                return;
            }
            let fixed_l = if bm.auto_left { 0 } else { bm.margin[3] };
            let fixed_r = if bm.auto_right { 0 } else { bm.margin[1] };
            let free = (cb_w - fixed_l - fixed_r - border_w).max(0);
            match (bm.auto_left, bm.auto_right) {
                (true, true) => {
                    bm.margin[3] = free / 2;
                    bm.margin[1] = free - bm.margin[3];
                }
                (true, false) => bm.margin[3] = free,
                (false, true) => bm.margin[1] = free,
                _ => {}
            }
        };

        let border_w = if let Some(a) = assigned {
            clamp_border_width(a, min_b, max_b, extra)
        } else if let Some(w) = resolve_len_opt(style.width, cb_w) {
            let bw = clamp_border_width(to_border(w), min_b, max_b, extra);
            distribute_auto(bw, bm);
            bw
        } else if shrink {
            let pref = self.preferred_border_width(node, cb_w);
            let fixed = bm.margin[1] + bm.margin[3];
            let avail = (cb_w - fixed).max(extra);
            let bw = clamp_border_width(pref.min(avail), min_b, max_b, extra);
            distribute_auto(bw, bm);
            bw
        } else {
            let fixed = bm.margin[1] + bm.margin[3];
            let target = (cb_w - fixed).max(extra);
            let bw = clamp_border_width(target, min_b, max_b, extra);
            distribute_auto(bw, bm);
            bw
        };
        let content_w = (border_w - extra).max(0);
        (content_w, border_w)
    }
}

// ---------------------------------------------------------------------------
// Block layout
// ---------------------------------------------------------------------------

#[derive(Clone, Copy)]
struct LayoutOpts<'h> {
    cb_w: i32,
    cb_h: Option<i32>,
    assigned_w: Option<i32>,
    forced_h: Option<i32>,
    shrink: bool,
    auto_center: bool,
    href: Option<&'h str>,
}

impl<'h> LayoutOpts<'h> {
    fn new(cb_w: i32) -> Self {
        Self {
            cb_w,
            cb_h: None,
            assigned_w: None,
            forced_h: None,
            shrink: false,
            auto_center: false,
            href: None,
        }
    }
}

fn marker_text(style: ListStyle, index: usize) -> String {
    match style {
        ListStyle::Disc => "•".to_string(),
        ListStyle::Circle => "◦".to_string(),
        ListStyle::Square => "▪".to_string(),
        ListStyle::Decimal => format!("{}.", index),
        ListStyle::None => String::new(),
    }
}

impl<'a> Engine<'a> {
    fn height_limits(
        &self,
        style: &ComputedStyle,
        cb_h: Option<i32>,
        extra_y: i32,
    ) -> (Option<i32>, i32, Option<i32>) {
        let base = cb_h.unwrap_or(0);
        let conv = |v: i32| -> i32 {
            let raw = v.max(0);
            if style.border_box { raw } else { raw + extra_y }
        };
        let explicit = resolve_len_opt(style.height, base).map(conv);
        let min_b = resolve_len_opt(style.min_height, base)
            .map(conv)
            .unwrap_or(extra_y)
            .max(extra_y);
        let max_b = resolve_len_opt(style.max_height, base).map(conv);
        (explicit, min_b, max_b)
    }

    fn layout_image_block(
        &self,
        node: NodeId,
        style: &ComputedStyle,
        bm: &BoxModel,
        border_w: i32,
        content_x: i32,
        content_y: i32,
        href: Option<&str>,
    ) -> BlockResult {
        let n = &self.doc.dom.nodes[node];
        let extra_x = bm.extra_x;
        let extra_y = bm.extra_y;
        let image = self.lookup_image(node);
        let natural = image
            .as_ref()
            .map(|img| (img.width.max(1) as i64, img.height.max(1) as i64));
        let content_w = (border_w - extra_x).max(0);
        let attr_h = parse_attr_dim(n, "height");
        let css_h = resolve_len_opt(style.height, 0);
        let req_h = css_h
            .map(|v| if style.border_box { (v - extra_y).max(0) } else { v.max(0) })
            .or(attr_h);
        let mut content_h = if let (Some(_), Some(h)) = (natural, req_h) {
            h.max(1)
        } else if let Some((nw, nh)) = natural {
            // Derive the height from the final used width so images keep their
            // natural aspect ratio (width:100%, max-width, flex/grid stretch).
            let cw = content_w.max(1) as i64;
            (((cw * nh + nw / 2) / nw).max(1)) as i32
        } else {
            let (_, natural_h) = self.image_intrinsic_size(node, style, extra_x + border_w);
            (natural_h - extra_y).max(0)
        };
        let mut border_h = content_h + extra_y;
        // Explicit CSS height and min/max apply directly for replaced boxes.
        let (explicit, min_b, max_b) = self.height_limits(style, None, extra_y);
        if let Some(hb) = explicit {
            border_h = border_h.max(hb);
            content_h = (border_h - extra_y).max(0);
        }
        if min_b > extra_y {
            border_h = border_h.max(min_b);
            content_h = (border_h - extra_y).max(0);
        }
        if let Some(mx) = max_b {
            border_h = border_h.min(mx.max(extra_y).max(2));
            content_h = (border_h - extra_y).max(0);
        }

        let kind = if let Some(img) = image {
            PaintKind::Image {
                image: img,
                content: Rect::new(content_x, content_y, content_w, content_h.max(0)),
            }
        } else {
            let alt = n.attr("alt").or_else(|| n.attr("title")).unwrap_or("").trim();
            let label = shape_text(alt, style);
            let font = if border_h < 40 { FontId::Tiny } else { style.font_id() };
            let color = Rgba::rgb(0x7d, 0x75, 0x68);
            PaintKind::Placeholder { label, font, color }
        };
        let mut visual = visual_style(style);
        if matches!(kind, PaintKind::Placeholder { .. }) {
            // Missing or undecoded image: draw the beige caption card.
            if visual.background.a == 0 && visual.gradient.is_none() {
                visual.background = Rgba::rgb(0xe9, 0xe4, 0xdb);
            }
            for i in 0..4 {
                if visual.border_width[i] == 0 {
                    visual.border_width[i] = 1;
                    visual.border_style[i] = BorderStyle::Solid;
                    visual.border_color[i] = Rgba::rgb(0xcf, 0xc7, 0xb9);
                }
            }
            if visual.border_radius == 0 {
                visual.border_radius = 6;
            }
        }
        let box_paint = PaintBox {
            rect: Rect::new(0, 0, border_w, border_h),
            style: visual,
            kind,
            node,
        };
        let mut fragment = Fragment { boxes: vec![box_paint], links: Vec::new() };
        if let Some(h) = element_href(self.doc, node).or(href) {
            if element_href(self.doc, node).is_some() {
                fragment.links.push(LinkRegion {
                    rect: Rect::new(0, 0, border_w, border_h),
                    href: h.to_string(),
                    node,
                });
            }
        }
        BlockResult {
            fragment,
            margin: bm.margin,
            border_w,
            border_h,
            content_x,
            content_y,
            content_h,
        }
    }

    fn layout_block(
        &self,
        node: NodeId,
        opts: LayoutOpts<'_>,
    ) -> BlockResult {
        let n = &self.doc.dom.nodes[node];
        let style = self.doc.styles[node];
        let tag = n.tag().unwrap_or("");

        let mut bm = resolve_box_model(&style, opts.cb_w);
        let forced_h = opts.forced_h;
        let effective_shrink = opts.shrink || (tag == "img" && style.width.is_auto());
        let auto_center = opts.auto_center;
        let (content_w, border_w) = self.resolve_widths(
            node,
            &style,
            opts.cb_w,
            opts.assigned_w,
            effective_shrink,
            auto_center,
            &mut bm,
        );
        let content_x = bm.border[3] + bm.padding[3];
        let content_y = bm.border[0] + bm.padding[0];
        let own_href = element_href(self.doc, node);
        let active_href = own_href.or(opts.href);

        if tag == "img" {
            let mut res = self.layout_image_block(node, &style, &bm, border_w, content_x, content_y, active_href);
            if let Some(fh) = forced_h {
                let border_h = fh.max(res.border_h);
                if border_h != res.border_h {
                    res.border_h = border_h;
                    res.content_h = (border_h - bm.extra_y).max(0);
                    if let Some(b) = res.fragment.boxes.first_mut() {
                        b.rect.h = border_h;
                        if let PaintKind::Image { content, .. } = &mut b.kind {
                            content.h = res.content_h;
                        }
                    }
                }
            }
            if style.position == Position::Relative {
                let dx = resolve_len_opt(style.left, opts.cb_w).unwrap_or(0);
                let dy = resolve_len_opt(style.top, opts.cb_h.unwrap_or(0)).unwrap_or(0);
                res.fragment.translate(dx, dy);
            }
            return res;
        }

        let extra_y = bm.extra_y;
        let (explicit_hb, min_hb, max_hb) = self.height_limits(&style, opts.cb_h, extra_y);
        let definite_content_h = if style.display.is_flex() || style.display.is_grid() {
            explicit_hb
                .map(|b| (b - extra_y).max(0))
                .or_else(|| if min_hb > extra_y { Some((min_hb - extra_y).max(0)) } else { None })
        } else {
            None
        };

        let (child_fragment, natural_h) = if style.display.is_flex() {
            self.layout_flex(
                node,
                &style,
                &bm,
                content_w,
                content_x,
                content_y,
                active_href,
                definite_content_h,
                opts.cb_h,
            )
        } else if style.display.is_grid() {
            self.layout_grid(
                node,
                &style,
                &bm,
                content_w,
                content_x,
                content_y,
                active_href,
                definite_content_h,
                opts.cb_h,
            )
        } else if style.display.is_table() {
            self.layout_table(node, &style, content_w, content_x, content_y, active_href, opts.cb_h)
        } else {
            self.layout_flow(node, &style, content_w, content_x, content_y, active_href, opts.cb_h)
        };

        let mut natural_h = natural_h;
        if natural_h <= 0 && style.height.is_auto() {
            natural_h = match tag {
                "input" => (26 - extra_y).max(0),
                "textarea" => (64 - extra_y).max(0),
                "select" => (24 - extra_y).max(0),
                _ => 0,
            };
        }
        let mut content_h = natural_h.max(0);
        if let Some(hb) = explicit_hb {
            content_h = content_h.max((hb - extra_y).max(0));
        }
        if min_hb > extra_y {
            content_h = content_h.max((min_hb - extra_y).max(0));
        }
        if let Some(mh) = max_hb {
            content_h = content_h.min((mh - extra_y).max(0));
        }
        if let Some(fh) = forced_h {
            content_h = content_h.max((fh - extra_y).max(0));
        }
        let border_h = content_h + extra_y;

        // Own background/border box at index 0, then descendants in paint order.
        let visual = visual_style(&style);
        let own = PaintBox {
            rect: Rect::new(0, 0, border_w, border_h),
            style: visual,
            kind: PaintKind::Box,
            node,
        };
        let mut boxes = Vec::with_capacity(child_fragment.boxes.len() + 1);
        boxes.push(own);
        boxes.extend(child_fragment.boxes);
        let mut links = child_fragment.links;
        // A block-level <a> makes its whole area clickable.
        if let Some(h) = own_href {
            if !style.display.is_inline_level() {
                links.push(LinkRegion {
                    rect: Rect::new(0, 0, border_w, border_h),
                    href: h.to_string(),
                    node,
                });
            }
        }
        let mut fragment = Fragment { boxes, links };
        if style.position == Position::Relative {
            let dx = resolve_len_opt(style.left, opts.cb_w).unwrap_or(0);
            let dy = resolve_len_opt(style.top, opts.cb_h.unwrap_or(0)).unwrap_or(0);
            fragment.translate(dx, dy);
        }

        BlockResult {
            fragment,
            margin: bm.margin,
            border_w,
            border_h,
            content_x,
            content_y,
            content_h,
        }
    }

    fn is_inline_child(&self, id: NodeId) -> bool {
        let n = &self.doc.dom.nodes[id];
        match &n.kind {
            NodeKind::Text(_) => true,
            NodeKind::Document => false,
            NodeKind::Element(_) => {
                let st = self.doc.styles[id];
                if st.display == Display::None {
                    return true;
                }
                if n.tag() == Some("br") {
                    return true;
                }
                st.display.is_inline_level()
            }
        }
    }

    fn layout_flow(
        &self,
        node: NodeId,
        style: &ComputedStyle,
        content_w: i32,
        content_x: i32,
        content_y: i32,
        active_href: Option<&str>,
        cb_h: Option<i32>,
    ) -> (Fragment, i32) {
        let children = self.doc.dom.nodes[node].children.clone();
        let mut boxes: Vec<PaintBox> = Vec::new();
        let mut links: Vec<LinkRegion> = Vec::new();
        let rel_y = |abs_y: i32| abs_y - content_y;
        let _ = rel_y;

        // Vertical positions are tracked relative to the parent's border box.
        let mut cur_y = content_y;
        let mut pending_mb = 0i32;
        let mut has_flow = false;
        let mut list_index = 0usize;
        let mut i = 0usize;

        while i < children.len() {
            let child = children[i];
            if self.is_inline_child(child) {
                let start = i;
                while i < children.len() && self.is_inline_child(children[i]) {
                    i += 1;
                }
                let group = &children[start..i];
                let has_visible = group.iter().any(|&id| {
                    !matches!(self.doc.dom.nodes[id].kind, NodeKind::Document)
                        && self.doc.styles[id].display != Display::None
                });
                if !has_visible {
                    continue;
                }
                let inline = self.layout_inline_group(group, *style, content_w, active_href, cb_h);
                if inline.height <= 0 && inline.fragment.boxes.is_empty() {
                    continue;
                }
                if has_flow {
                    cur_y += pending_mb;
                }
                pending_mb = 0;
                let gap = 0;
                let _ = gap;
                let mut frag = inline.fragment;
                frag.translate(content_x, cur_y);
                boxes.extend(frag.boxes);
                links.extend(frag.links);
                cur_y += inline.height;
                has_flow = true;
                continue;
            }
            i += 1;
            let child_style = self.doc.styles[child];
            if child_style.display == Display::None {
                continue;
            }
            let child_tag = self.doc.dom.nodes[child].tag().unwrap_or("");
            if child_tag == "br" {
                continue;
            }

            let mut copts = LayoutOpts::new(content_w);
            copts.href = active_href;
            copts.cb_h = None;
            let res = self.layout_block(child, copts);

            let gap = if has_flow {
                collapse_margins(pending_mb, res.margin[0])
            } else {
                res.margin[0]
            };
            let child_abs_x = content_x + res.margin[3];
            let child_abs_y = cur_y + gap;
            let mut frag = res.fragment.clone();
            frag.translate(child_abs_x, child_abs_y);
            boxes.extend(frag.boxes);
            links.extend(frag.links);

            // List markers sit in the parent's padding area before the item.
            if child_style.display == Display::ListItem {
                list_index += 1;
                let marker = marker_text(child_style.list_style, list_index);
                if !marker.is_empty() {
                    let font = child_style.font_id();
                    let shown = shape_text(&marker, &child_style);
                    let mw = font::text_width(&shown, font);
                    let lh = child_style.line_height_px();
                    let mx = child_abs_x + res.content_x - 6 - mw;
                    let my = child_abs_y + res.content_y;
                    let mstyle = ComputedStyle {
                        background: Rgba::TRANSPARENT,
                        gradient: None,
                        border_width: [0; 4],
                        border_style: [BorderStyle::None; 4],
                        border_radius: 0,
                        ..child_style
                    };
                    boxes.push(PaintBox {
                        rect: Rect::new(mx, my, mw, lh),
                        style: mstyle,
                        kind: PaintKind::Text {
                            text: shown,
                            font,
                            color: child_style.color,
                            underline: false,
                            line_through: false,
                            baseline_off: font.baseline_offset(lh),
                        },
                        node: child,
                    });
                }
            }

            cur_y = child_abs_y + res.border_h;
            pending_mb = res.margin[2];
            has_flow = true;
        }

        let mut content_h = if has_flow {
            cur_y + pending_mb - content_y
        } else {
            0
        };
        if content_h < 0 {
            content_h = 0;
        }
        (Fragment { boxes, links }, content_h)
    }

    // -----------------------------------------------------------------------
    // Tables
    // -----------------------------------------------------------------------

    fn collect_table_rows(&self, node: NodeId, rows: &mut Vec<NodeId>, captions: &mut Vec<NodeId>, depth: u8) {
        if depth > 4 {
            return;
        }
        for &c in &self.doc.dom.nodes[node].children {
            let Some(tag) = self.doc.dom.nodes[c].tag() else { continue };
            match tag {
                "tr" => rows.push(c),
                "thead" | "tbody" | "tfoot" => self.collect_table_rows(c, rows, captions, depth + 1),
                "caption" => captions.push(c),
                _ => {}
            }
        }
    }

    fn layout_table(
        &self,
        node: NodeId,
        style: &ComputedStyle,
        content_w: i32,
        content_x: i32,
        content_y: i32,
        active_href: Option<&str>,
        cb_h: Option<i32>,
    ) -> (Fragment, i32) {
        let mut row_nodes = Vec::new();
        let mut captions = Vec::new();
        self.collect_table_rows(node, &mut row_nodes, &mut captions, 0);
        if row_nodes.is_empty() {
            return self.layout_flow(node, style, content_w, content_x, content_y, active_href, cb_h);
        }
        let mut rows: Vec<Vec<NodeId>> = Vec::new();
        for r in row_nodes {
            let mut cells = Vec::new();
            for &c in &self.doc.dom.nodes[r].children {
                if let Some(tag) = self.doc.dom.nodes[c].tag() {
                    if tag == "td" || tag == "th" {
                        cells.push(c);
                    }
                }
            }
            if !cells.is_empty() {
                rows.push(cells);
            }
        }
        if rows.is_empty() {
            return self.layout_flow(node, style, content_w, content_x, content_y, active_href, cb_h);
        }
        let ncols = rows.iter().map(|r| r.len()).max().unwrap_or(1).min(32);
        let gap = if style.border_collapse { 0 } else { style.border_spacing.max(0) };
        let usable = (content_w - gap * (ncols as i32 - 1)).max(ncols as i32 * 8);

        let mut col_pref = vec![0i32; ncols];
        for row in &rows {
            for (c, &cell) in row.iter().enumerate() {
                if c >= ncols {
                    break;
                }
                let cs = self.doc.styles[cell];
                let cbm = resolve_box_model(&cs, usable);
                let pref = cbm.margin[3] + self.preferred_border_width(cell, usable) + cbm.margin[1];
                if pref > col_pref[c] {
                    col_pref[c] = pref;
                }
            }
        }
        // Distribute the usable width according to preferred column widths.
        let mut col_w = vec![0i32; ncols];
        let weights: Vec<i32> = col_pref.iter().map(|&w| w.max(24)).collect();
        let total_w: i32 = weights.iter().sum();
        if total_w <= usable {
            let extra = usable - total_w;
            let mut given = 0;
            for c in 0..ncols {
                let add = if c + 1 == ncols {
                    extra - given
                } else {
                    extra * weights[c] / total_w.max(1)
                };
                col_w[c] = weights[c] + add;
                given += add;
            }
        } else {
            let mut given = 0;
            let mut used = 0;
            for c in 0..ncols {
                if c + 1 == ncols {
                    col_w[c] = (usable - given).max(8);
                } else {
                    let w = (usable as i64 * weights[c] as i64 / total_w.max(1) as i64) as i32;
                    col_w[c] = w.max(8);
                    used += w;
                }
                given += col_w[c];
                let _ = used;
            }
        }
        let mut col_x = vec![0i32; ncols];
        let mut x = 0i32;
        for c in 0..ncols {
            col_x[c] = x;
            x += col_w[c] + gap;
        }

        let mut boxes: Vec<PaintBox> = Vec::new();
        let mut links: Vec<LinkRegion> = Vec::new();
        let mut row_y = content_y;

        // Captions above the grid, full width.
        for cap in captions {
            let mut copt = LayoutOpts::new(content_w);
            copt.href = active_href;
            let r = self.layout_block(cap, copt);
            let mut frag = r.fragment;
            frag.translate(content_x + r.margin[3], row_y + r.margin[0]);
            boxes.extend(frag.boxes);
            links.extend(frag.links);
            row_y += r.margin[0] + r.border_h + r.margin[2];
        }

        for row in &rows {
            let mut results: Vec<Option<BlockResult>> = Vec::with_capacity(ncols);
            let mut row_h = 0i32;
            for c in 0..ncols {
                let Some(&cell) = row.get(c) else {
                    results.push(None);
                    continue;
                };
                let cs = self.doc.styles[cell];
                let cbm = resolve_box_model(&cs, usable);
                let fixed_m = cbm.margin[1] + cbm.margin[3];
                let mut copt = LayoutOpts::new(usable);
                copt.cb_h = cb_h;
                copt.href = active_href;
                copt.assigned_w = Some((col_w[c] - fixed_m).max(cbm.extra_x));
                let r = self.layout_block(cell, copt);
                let outer_h = r.margin[0] + r.border_h + r.margin[2];
                if outer_h > row_h {
                    row_h = outer_h;
                }
                results.push(Some(r));
            }
            if row_h <= 0 {
                row_h = style.line_height_px();
            }
            for (c, item) in results.into_iter().enumerate() {
                let Some(mut r) = item else { continue };
                let cell = row[c];
                let cs = self.doc.styles[cell];
                // Stretch auto-height cells to the row height for even card rows.
                if cs.height.is_auto() && cs.display == Display::TableCell {
                    let target = (row_h - r.margin[0] - r.margin[2]).max(r.border_h);
                    if target > r.border_h + 1 {
                        let cbm = resolve_box_model(&cs, usable);
                        let fixed_m = cbm.margin[1] + cbm.margin[3];
                        let mut copt = LayoutOpts::new(usable);
                        copt.cb_h = cb_h;
                        copt.href = active_href;
                        copt.assigned_w = Some((col_w[c] - fixed_m).max(cbm.extra_x));
                        copt.forced_h = Some(target);
                        let stretched = self.layout_block(cell, copt);
                        if stretched.border_h >= r.border_h {
                            r = stretched;
                        }
                    }
                }
                let mut frag = r.fragment;
                frag.translate(
                    content_x + col_x[c] + r.margin[3],
                    row_y + r.margin[0],
                );
                boxes.extend(frag.boxes);
                links.extend(frag.links);
            }
            row_y += row_h + gap;
        }
        let content_h = (row_y - gap - content_y).max(0);
        (Fragment { boxes, links }, content_h)
    }
}

// ---------------------------------------------------------------------------
// Flexbox
// ---------------------------------------------------------------------------

#[derive(Clone, Copy, Debug)]
enum FlexChild {
    El(NodeId),
    Text(NodeId),
}

struct LaidItem {
    fragment: Fragment,
    border_w: i32,
    border_h: i32,
    margin: [i32; 4],
    stretchable: bool,
    align: AlignItems,
    grow: u16,
}

impl<'a> Engine<'a> {
    fn collect_flex_items(&self, node: NodeId) -> Vec<FlexChild> {
        let mut items = Vec::new();
        for &c in &self.doc.dom.nodes[node].children {
            match &self.doc.dom.nodes[c].kind {
                NodeKind::Text(raw) => {
                    if !raw.trim().is_empty() {
                        items.push(FlexChild::Text(c));
                    }
                }
                NodeKind::Element(_) => {
                    if self.doc.styles[c].display != Display::None {
                        items.push(FlexChild::El(c));
                    }
                }
                NodeKind::Document => {}
            }
        }
        items.sort_by_key(|it| match it {
            FlexChild::El(id) => self.doc.styles[*id].order,
            FlexChild::Text(_) => 0,
        });
        items
    }

    fn flex_item_style(&self, it: FlexChild, container: &ComputedStyle) -> ComputedStyle {
        match it {
            FlexChild::El(id) => self.doc.styles[id],
            FlexChild::Text(_) => {
                let mut s = *container;
                s.flex_grow = 0;
                s.flex_shrink = 0;
                s.flex_basis = Size::Auto;
                s.width = Size::Auto;
                s.order = 0;
                s
            }
        }
    }

    fn flex_margins(&self, it: FlexChild, container: &ComputedStyle, cb_w: i32) -> [i32; 4] {
        match it {
            FlexChild::El(id) => resolve_box_model(&self.doc.styles[id], cb_w).margin,
            FlexChild::Text(_) => {
                let _ = container;
                [0; 4]
            }
        }
    }

    fn flex_base_border_width(
        &self,
        it: FlexChild,
        style: &ComputedStyle,
        container: &ComputedStyle,
        content_w: i32,
    ) -> i32 {
        let _ = container;
        match it {
            FlexChild::Text(t) => {
                if let NodeKind::Text(raw) = &self.doc.dom.nodes[t].kind {
                    self.preferred_border_width(t, content_w).max(measure_text_content(raw, style))
                } else {
                    0
                }
            }
            FlexChild::El(id) => {
                let bm = resolve_box_model(style, content_w);
                let extra = bm.extra_x;
                let (min_b, max_b) = box_limits(style, content_w, extra);
                let conv = |v: i32| -> i32 {
                    let raw = v.max(0);
                    if style.border_box { raw.max(extra) } else { raw + extra }
                };
                let base = if let Some(v) = resolve_len_opt(style.flex_basis, content_w) {
                    conv(v)
                } else if let Some(v) = resolve_len_opt(style.width, content_w) {
                    conv(v)
                } else {
                    self.preferred_border_width(id, content_w)
                };
                clamp_border_width(base, min_b, max_b, extra)
            }
        }
    }

    fn layout_text_flex_item(
        &self,
        text_node: NodeId,
        container: &ComputedStyle,
        width: i32,
        href: Option<&str>,
    ) -> Fragment {
        let inline = self.layout_inline_group(&[text_node], *container, width.max(1), href, None);
        inline.fragment
    }

    #[allow(clippy::too_many_arguments)]
    fn layout_flex(
        &self,
        node: NodeId,
        style: &ComputedStyle,
        _bm: &BoxModel,
        content_w: i32,
        content_x: i32,
        content_y: i32,
        active_href: Option<&str>,
        definite_h: Option<i32>,
        cb_h: Option<i32>,
    ) -> (Fragment, i32) {
        let items = self.collect_flex_items(node);
        if items.is_empty() {
            return (Fragment::default(), 0);
        }
        let is_row = style.flex_direction.is_row();
        let reverse_main = style.flex_direction.is_reverse();
        let row_gap = style.col_gap.max(0);
        let col_gap = style.row_gap.max(0);
        let mut boxes: Vec<PaintBox> = Vec::new();
        let mut links: Vec<LinkRegion> = Vec::new();

        if is_row {
            let main_gap = row_gap;
            let cross_gap = col_gap;
            let count = items.len();
            let mut base_w = vec![0i32; count];
            let mut margins = vec![[0i32; 4]; count];
            let mut styles = vec![ComputedStyle::default(); count];
            for i in 0..count {
                let st = self.flex_item_style(items[i], style);
                styles[i] = st;
                margins[i] = self.flex_margins(items[i], style, content_w);
                base_w[i] = self.flex_base_border_width(items[i], &st, style, content_w);
            }

            // Split into flex lines.
            let mut lines: Vec<Vec<usize>> = Vec::new();
            let wrap = !matches!(style.flex_wrap, FlexWrap::NoWrap);
            let mut cur: Vec<usize> = Vec::new();
            let mut cur_w = 0i32;
            for i in 0..count {
                let outer = margins[i][3] + base_w[i] + margins[i][1];
                if wrap && !cur.is_empty() && cur_w + main_gap + outer > content_w {
                    lines.push(core::mem::take(&mut cur));
                    cur_w = 0;
                }
                if !cur.is_empty() {
                    cur_w += main_gap;
                }
                cur.push(i);
                cur_w += outer;
            }
            if !cur.is_empty() {
                lines.push(cur);
            }
            if reverse_main {
                // Reversing main order inside each line is equivalent to
                // reversing the items; cross lines keep document order.
                for line in &mut lines {
                    line.reverse();
                }
            }

            let single_line = lines.len() == 1;
            let mut cursor_y = content_y;
            for (line_idx, line) in lines.iter().enumerate() {
                let n = line.len();
                if n == 0 {
                    continue;
                }
                let gaps = main_gap * (n as i32 - 1);
                let base_total: i32 = line
                    .iter()
                    .map(|&i| margins[i][3] + base_w[i] + margins[i][1])
                    .sum::<i32>()
                    + gaps;
                let free = content_w - base_total;
                let mut final_w = line.iter().map(|&i| base_w[i]).collect::<Vec<i32>>();

                if free > 0 {
                    let total_grow: i32 = line.iter().map(|&i| styles[i].flex_grow as i32).sum();
                    if total_grow > 0 {
                        let mut given = 0i32;
                        let mut last_grow = None;
                        for (k, &i) in line.iter().enumerate() {
                            let g = styles[i].flex_grow as i32;
                            if g > 0 {
                                let add = free * g / total_grow;
                                final_w[k] += add;
                                given += add;
                                last_grow = Some(k);
                            }
                        }
                        if let Some(k) = last_grow {
                            final_w[k] += free - given;
                        }
                    }
                } else if free < 0 {
                    let need = -free;
                    let weights: Vec<i64> = line
                        .iter()
                        .enumerate()
                        .map(|(k, &i)| {
                            let extra = resolve_box_model(&styles[i], content_w).extra_x;
                            let floor = extra.max(0);
                            let sh = (final_w[k] - floor).max(0) as i64;
                            sh * styles[i].flex_shrink.max(1) as i64
                        })
                        .collect();
                    let total: i64 = weights.iter().sum();
                    if total > 0 {
                        for (k, &i) in line.iter().enumerate() {
                            let extra = resolve_box_model(&styles[i], content_w).extra_x;
                            let floor = extra.max(0);
                            let sh = (final_w[k] - floor).max(0);
                            let cut = (((need as i64) * weights[k] / total) as i32).min(sh);
                            final_w[k] -= cut;
                        }
                    }
                }

                // Layout every item at its final main-axis size.
                let mut laid: Vec<LaidItem> = Vec::with_capacity(n);
                for (k, &i) in line.iter().enumerate() {
                    let st = styles[i];
                    let align = st.align_self.unwrap_or(style.align_items);
                    match items[i] {
                        FlexChild::El(id) => {
                            let mut o = LayoutOpts::new(content_w);
                            o.cb_h = cb_h;
                            o.assigned_w = Some(final_w[k]);
                            o.href = active_href;
                            let r = self.layout_block(id, o);
                            laid.push(LaidItem {
                                fragment: r.fragment,
                                border_w: r.border_w,
                                border_h: r.border_h,
                                margin: r.margin,
                                stretchable: st.height.is_auto() && align == AlignItems::Stretch,
                                align,
                                grow: st.flex_grow,
                            });
                        }
                        FlexChild::Text(t) => {
                            let frag = self.layout_text_flex_item(t, style, final_w[k], active_href);
                            let lh = stage_text_height(&frag, style.line_height_px());
                            laid.push(LaidItem {
                                fragment: frag,
                                border_w: final_w[k],
                                border_h: lh,
                                margin: [0; 4],
                                stretchable: false,
                                align,
                                grow: 0,
                            });
                        }
                    }
                }

                let mut line_cross = 0i32;
                for it in &laid {
                    let outer_h = it.margin[0] + it.border_h + it.margin[2];
                    if outer_h > line_cross {
                        line_cross = outer_h;
                    }
                }
                if single_line {
                    if let Some(dh) = definite_h {
                        if dh > line_cross {
                            line_cross = dh;
                        }
                    }
                } else if let Some(dh) = definite_h {
                    // A little breathing room: if the container has a fixed
                    // height, spread extra cross size across lines evenly.
                    let total_gap = cross_gap * (lines.len() as i32 - 1);
                    let target = ((dh - total_gap) / lines.len() as i32).max(0);
                    if target > line_cross {
                        line_cross = target;
                    }
                }

                // Stretch items with auto height to the line cross size.
                for (k, &i) in line.iter().enumerate() {
                    if laid[k].stretchable {
                        let m = laid[k].margin;
                        let target_outer = line_cross - m[0] - m[2];
                        if target_outer > laid[k].border_h {
                            if let FlexChild::El(id) = items[i] {
                                let mut o = LayoutOpts::new(content_w);
                                o.cb_h = cb_h;
                                o.assigned_w = Some(final_w[k]);
                                o.href = active_href;
                                o.forced_h = Some(target_outer);
                                let r = self.layout_block(id, o);
                                laid[k].fragment = r.fragment;
                                laid[k].border_w = r.border_w;
                                laid[k].border_h = r.border_h;
                                laid[k].margin = r.margin;
                            }
                        }
                    }
                }

                // Justify-content along the main axis.
                let used: i32 = laid
                    .iter()
                    .map(|it| it.margin[3] + it.border_w + it.margin[1])
                    .sum::<i32>()
                    + gaps;
                let leftover = content_w - used;
                let (start_off, extra_gap) = match style.justify {
                    Justify::Start => (0, 0),
                    Justify::Center => (leftover / 2, 0),
                    Justify::End => (leftover, 0),
                    Justify::SpaceBetween => {
                        if n > 1 && leftover > 0 {
                            (0, leftover / (n as i32 - 1))
                        } else {
                            (0, 0)
                        }
                    }
                    Justify::SpaceAround => {
                        if leftover > 0 {
                            let s = leftover / n as i32;
                            (s / 2, s)
                        } else {
                            (0, 0)
                        }
                    }
                    Justify::SpaceEvenly => {
                        if leftover > 0 {
                            let s = leftover / (n as i32 + 1);
                            (s, s)
                        } else {
                            (0, 0)
                        }
                    }
                };
                let mut cursor_x = content_x + start_off;
                for (k, it) in laid.iter().enumerate() {
                    let outer_w = it.margin[3] + it.border_w + it.margin[1];
                    let outer_h = it.margin[0] + it.border_h + it.margin[2];
                    let y_off = match it.align {
                        AlignItems::Start | AlignItems::Baseline | AlignItems::Stretch => 0,
                        AlignItems::Center => (line_cross - outer_h) / 2,
                        AlignItems::End => line_cross - outer_h,
                    };
                    let fx = cursor_x + it.margin[3];
                    let fy = cursor_y + y_off.max(0) + it.margin[0];
                    let mut frag = it.fragment.clone();
                    frag.translate(fx, fy);
                    boxes.extend(frag.boxes);
                    links.extend(frag.links);
                    cursor_x += outer_w + main_gap + extra_gap;
                    let _ = k;
                }
                cursor_y += line_cross;
                if line_idx + 1 < lines.len() {
                    cursor_y += cross_gap;
                }
            }
            let natural_h = (cursor_y - content_y).max(0);
            let _ = reverse_main;
            return (Fragment { boxes, links }, natural_h);
        }

        // Column flex container.
        let main_gap = col_gap;
        let cross_gap = row_gap;
        let _ = cross_gap;
        let count = items.len();
        let mut widths = vec![0i32; count];
        let mut margins = vec![[0i32; 4]; count];
        let mut styles = vec![ComputedStyle::default(); count];
        let mut shrink_flags = vec![false; count];
        for i in 0..count {
            let st = self.flex_item_style(items[i], style);
            styles[i] = st;
            margins[i] = self.flex_margins(items[i], style, content_w);
            let align = st.align_self.unwrap_or(style.align_items);
            let auto_w = st.width.is_auto() && st.flex_basis.is_auto();
            shrink_flags[i] = match items[i] {
                FlexChild::El(_) if align != AlignItems::Stretch && auto_w => true,
                FlexChild::Text(_) => align != AlignItems::Stretch,
                _ => false,
            };
            if matches!(items[i], FlexChild::Text(_)) && align == AlignItems::Stretch {
                widths[i] = (content_w - margins[i][1] - margins[i][3]).max(0);
            }
        }

        // First pass layouts to obtain natural heights.
        let mut laid: Vec<LaidItem> = Vec::with_capacity(count);
        let mut base_total = 0i32;
        for i in 0..count {
            let st = styles[i];
            let align = st.align_self.unwrap_or(style.align_items);
            match items[i] {
                FlexChild::El(id) => {
                    let mut o = LayoutOpts::new(content_w);
                    o.cb_h = cb_h;
                    o.href = active_href;
                    if shrink_flags[i] {
                        o.shrink = true;
                    } else if align == AlignItems::Stretch && st.width.is_auto() {
                        let m = margins[i];
                        o.assigned_w = Some((content_w - m[1] - m[3]).max(0));
                    }
                    let r = self.layout_block(id, o);
                    base_total += r.margin[0] + r.border_h + r.margin[2];
                    laid.push(LaidItem {
                        fragment: r.fragment,
                        border_w: r.border_w,
                        border_h: r.border_h,
                        margin: r.margin,
                        stretchable: false,
                        align,
                        grow: st.flex_grow,
                    });
                }
                FlexChild::Text(t) => {
                    let w = if widths[i] > 0 {
                        widths[i]
                    } else {
                        self.preferred_border_width(t, content_w).max(1)
                    };
                    widths[i] = w;
                    let frag = self.layout_text_flex_item(t, style, w, active_href);
                    let lh = stage_text_height(&frag, style.line_height_px());
                    base_total += lh;
                    laid.push(LaidItem {
                        fragment: frag,
                        border_w: w,
                        border_h: lh,
                        margin: [0; 4],
                        stretchable: false,
                        align,
                        grow: 0,
                    });
                }
            }
        }
        let gaps = main_gap * (count as i32 - 1);
        base_total += gaps;
        if let Some(dh) = definite_h {
            let free = dh - base_total;
            if free > 0 {
                let total_grow: i32 = laid.iter().map(|it| it.grow as i32).sum();
                if total_grow > 0 {
                    for (k, it) in laid.iter_mut().enumerate() {
                        let g = it.grow as i32;
                        if g > 0 {
                            let add = free * g / total_grow;
                            let target = it.border_h + add;
                            if let FlexChild::El(id) = items[k] {
                                let mut o = LayoutOpts::new(content_w);
                                o.cb_h = cb_h;
                                o.href = active_href;
                                let st = styles[k];
                                let align = it.align;
                                if align == AlignItems::Stretch && st.width.is_auto() {
                                    let m = it.margin;
                                    o.assigned_w = Some((content_w - m[1] - m[3]).max(0));
                                } else if shrink_flags[k] {
                                    o.shrink = true;
                                }
                                o.forced_h = Some(target);
                                let r = self.layout_block(id, o);
                                it.fragment = r.fragment;
                                it.border_w = r.border_w;
                                it.border_h = r.border_h;
                                it.margin = r.margin;
                            }
                        }
                    }
                }
            }
        }

        let mut cursor_y = content_y;
        for (k, it) in laid.iter_mut().enumerate() {
            let outer_w = it.margin[3] + it.border_w + it.margin[1];
            let x_off = match it.align {
                AlignItems::Center => ((content_w - outer_w) / 2).max(0),
                AlignItems::End => (content_w - outer_w).max(0),
                _ => 0,
            };
            let fx = content_x + x_off + it.margin[3];
            let fy = cursor_y + it.margin[0];
            let frag = &mut it.fragment;
            frag.translate(fx, fy);
            boxes.append(&mut frag.boxes);
            links.append(&mut frag.links);
            cursor_y += it.margin[0] + it.border_h + it.margin[2] + main_gap;
            let _ = k;
        }
        let natural_h = (cursor_y - main_gap - content_y).max(0);
        let _ = reverse_main;
        (Fragment { boxes, links }, natural_h)
    }
}

fn stage_text_height(frag: &Fragment, fallback: i32) -> i32 {
    let mut h = 0i32;
    for b in &frag.boxes {
        let bottom = b.rect.bottom();
        if bottom > h {
            h = bottom;
        }
    }
    if h <= 0 { fallback } else { h }
}

// ---------------------------------------------------------------------------
// Grid
// ---------------------------------------------------------------------------

impl<'a> Engine<'a> {
    fn grid_tracks(&self, style: &ComputedStyle, content_w: i32, col_gap: i32) -> Vec<i32> {
        let gap = col_gap.max(0);
        match style.grid_cols {
            GridCols::None => vec![content_w.max(0)],
            GridCols::AutoFit { min_px } => {
                let min_px = min_px.max(40);
                let cols = ((content_w + gap) / (min_px + gap).max(1)).clamp(1, 12) as usize;
                let w = ((content_w - gap * (cols as i32 - 1)) / cols as i32).max(1);
                vec![w; cols]
            }
            GridCols::Tracks { count, tracks } => {
                let n = (count as usize).clamp(1, 6);
                let mut fixed = vec![0i32; n];
                let mut weight = vec![0i32; n];
                let mut fixed_total = 0i32;
                let mut weight_total = 0i32;
                for i in 0..n {
                    match tracks[i] {
                        GridTrack::Px(v) => {
                            fixed[i] = v.max(0);
                            fixed_total += fixed[i];
                        }
                        GridTrack::Percent(p) => {
                            fixed[i] = ((content_w as i64 * p as i64) / 100).max(0) as i32;
                            fixed_total += fixed[i];
                        }
                        GridTrack::Fr(fr) => {
                            weight[i] = (fr as i32).max(1);
                            weight_total += weight[i];
                        }
                        GridTrack::Auto => {
                            weight[i] = 100;
                            weight_total += 100;
                        }
                    }
                }
                let remaining = (content_w - fixed_total - gap * (n as i32 - 1)).max(0);
                let mut out = vec![0i32; n];
                let mut given = 0i32;
                let mut last_weighted = None;
                for i in 0..n {
                    if weight[i] > 0 && weight_total > 0 {
                        out[i] = fixed[i] + (remaining as i64 * weight[i] as i64 / weight_total as i64) as i32;
                        given += out[i];
                        last_weighted = Some(i);
                    } else {
                        out[i] = fixed[i];
                        given += out[i];
                    }
                }
                // Rounding remainder goes to the last flexible track.
                if let Some(i) = last_weighted {
                    let target = fixed_total + remaining;
                    if given < target {
                        out[i] += target - given;
                    }
                }
                for t in &mut out {
                    if *t < 8 {
                        *t = 8;
                    }
                }
                out
            }
        }
    }

    #[allow(clippy::too_many_arguments)]
    fn layout_grid(
        &self,
        node: NodeId,
        style: &ComputedStyle,
        _bm: &BoxModel,
        content_w: i32,
        content_x: i32,
        content_y: i32,
        active_href: Option<&str>,
        definite_h: Option<i32>,
        cb_h: Option<i32>,
    ) -> (Fragment, i32) {
        let items: Vec<NodeId> = self.doc.dom.nodes[node]
            .children
            .iter()
            .copied()
            .filter(|&c| {
                self.doc.dom.nodes[c].tag().is_some() && self.doc.styles[c].display != Display::None
            })
            .collect();
        if items.is_empty() {
            return (Fragment::default(), 0);
        }
        let col_gap = style.col_gap.max(0);
        let row_gap = style.row_gap.max(0);
        let tracks = self.grid_tracks(style, content_w, col_gap);
        let ncols = tracks.len().max(1);
        let mut track_x = Vec::with_capacity(ncols);
        let mut x = 0i32;
        for t in &tracks {
            track_x.push(x);
            x += *t + col_gap;
        }

        let mut boxes: Vec<PaintBox> = Vec::new();
        let mut links: Vec<LinkRegion> = Vec::new();
        let mut cursor_y = content_y;
        let mut idx = 0usize;
        while idx < items.len() {
            let end = (idx + ncols).min(items.len());
            let row = &items[idx..end];
            let mut laid: Vec<Option<BlockResult>> = Vec::with_capacity(row.len());
            let mut row_h = 0i32;
            for (c, &child) in row.iter().enumerate() {
                let cs = self.doc.styles[child];
                let track_w = tracks[c.min(ncols - 1)];
                let _ = track_w;
                let cbm = resolve_box_model(&cs, tracks[c.min(ncols - 1)]);
                let tw = tracks[c.min(ncols - 1)];
                let fixed_m = cbm.margin[1] + cbm.margin[3];
                let mut o = LayoutOpts::new(tw);
                o.cb_h = cb_h;
                o.href = active_href;
                o.assigned_w = Some((tw - fixed_m).max(cbm.extra_x));
                let r = self.layout_block(child, o);
                let outer_h = r.margin[0] + r.border_h + r.margin[2];
                if outer_h > row_h {
                    row_h = outer_h;
                }
                laid.push(Some(r));
            }
            if row_h <= 0 {
                row_h = style.line_height_px();
            }
            // Stretch auto-height cells to equal row height (grid default).
            for (c, &child) in row.iter().enumerate() {
                let cs = self.doc.styles[child];
                let align = cs.align_self.unwrap_or(style.align_items);
                if align == AlignItems::Stretch && cs.height.is_auto() {
                    if let Some(r) = laid[c].take() {
                        let outer_h = r.margin[0] + r.border_h + r.margin[2];
                        if row_h > outer_h + 1 {
                            let tw = tracks[c.min(ncols - 1)];
                            let cbm = resolve_box_model(&cs, tw);
                            let fixed_m = cbm.margin[1] + cbm.margin[3];
                            let mut o = LayoutOpts::new(tw);
                            o.cb_h = cb_h;
                            o.href = active_href;
                            o.assigned_w = Some((tw - fixed_m).max(cbm.extra_x));
                            o.forced_h = Some((row_h - r.margin[0] - r.margin[2]).max(r.border_h));
                            let stretched = self.layout_block(child, o);
                            laid[c] = Some(if stretched.border_h >= r.border_h { stretched } else { r });
                        } else {
                            laid[c] = Some(r);
                        }
                    }
                }
            }
            for (c, &child) in row.iter().enumerate() {
                let Some(mut r) = laid[c].take() else { continue };
                let cs = self.doc.styles[child];
                let align = cs.align_self.unwrap_or(style.align_items);
                let outer_h = r.margin[0] + r.border_h + r.margin[2];
                let y_off = match align {
                    AlignItems::Center => ((row_h - outer_h) / 2).max(0),
                    AlignItems::End => (row_h - outer_h).max(0),
                    _ => 0,
                };
                let track_w = tracks[c.min(ncols - 1)];
                let cbm = resolve_box_model(&cs, track_w);
                if (cbm.margin[1] + cbm.margin[3]) > 0 && cbm.auto_left && cbm.auto_right {
                    // Recompute auto margins by re-laying out with centered flag
                    // is unnecessary: grid auto margins split remaining space.
                    let free = (track_w - r.margin[3] - r.margin[1] - r.border_w).max(0);
                    r.margin[3] = free / 2;
                    r.margin[1] = free - r.margin[3];
                } else if cbm.auto_left {
                    r.margin[3] = (track_w - r.margin[1] - r.border_w).max(0);
                } else if cbm.auto_right {
                    r.margin[1] = (track_w - r.margin[3] - r.border_w).max(0);
                }
                let fx = content_x + track_x[c.min(ncols - 1)] + r.margin[3];
                let fy = cursor_y + y_off + r.margin[0];
                let mut frag = r.fragment;
                frag.translate(fx, fy);
                boxes.extend(frag.boxes);
                links.extend(frag.links);
            }
            cursor_y += row_h;
            if end < items.len() {
                cursor_y += row_gap;
            }
            idx = end;
        }
        let natural_h = (cursor_y - content_y).max(0);
        let _ = definite_h;
        (Fragment { boxes, links }, natural_h)
    }
}

// ---------------------------------------------------------------------------
// Inline formatting context
// ---------------------------------------------------------------------------

struct InlineAtomic {
    fragment: Fragment,
    border_w: i32,
    border_h: i32,
    margin: [i32; 4],
    node: NodeId,
}

impl InlineAtomic {
    fn outer_w(&self) -> i32 {
        self.margin[3] + self.border_w + self.margin[1]
    }
    fn outer_h(&self) -> i32 {
        self.margin[0] + self.border_h + self.margin[2]
    }
}

enum Piece {
    Word {
        text: String,
        w: i32,
        style: ComputedStyle,
        href: Option<String>,
        node: NodeId,
    },
    Space {
        w: i32,
        normal: bool,
        href: Option<String>,
        node: NodeId,
    },
    Break,
    Atomic {
        atom: InlineAtomic,
        href: Option<String>,
    },
}

struct InlineResult {
    fragment: Fragment,
    height: i32,
}

fn char_advance(ch: char, font: FontId) -> i32 {
    let mut buf = [0u8; 4];
    let s = ch.encode_utf8(&mut buf);
    font::text_width(s, font)
}

impl<'a> Engine<'a> {
    fn tokenize_text(
        &self,
        raw: &str,
        style: &ComputedStyle,
        href: Option<&str>,
        node: NodeId,
        pieces: &mut Vec<Piece>,
    ) {
        if raw.is_empty() {
            return;
        }
        let shaped = shape_text(raw, style);
        let font = style.font_id();
        let space_w = font::text_width(" ", font);
        // Collapse collapsible whitespace at tokenization time; line breaking
        // trims leading/trailing spaces per line.
        let mut word = String::new();
        let mut word_w = 0i32;
        let mut pending_normal_space = false;
        let flush = |word: &mut String, word_w: &mut i32, pieces: &mut Vec<Piece>| {
            if !word.is_empty() {
                pieces.push(Piece::Word {
                    text: core::mem::take(word),
                    w: *word_w,
                    style: *style,
                    href: href.map(str::to_string),
                    node,
                });
                *word_w = 0;
            }
        };
        for ch in shaped.chars() {
            if ch == '\n' {
                flush(&mut word, &mut word_w, pieces);
                if style.white_space.preserves_newlines() {
                    pieces.push(Piece::Break);
                    pending_normal_space = false;
                } else if !pending_normal_space {
                    pieces.push(Piece::Space {
                        w: space_w,
                        normal: true,
                        href: href.map(str::to_string),
                        node,
                    });
                    pending_normal_space = true;
                }
                continue;
            }
            if ch == ' ' {
                flush(&mut word, &mut word_w, pieces);
                if style.white_space.preserves_spaces() {
                    pieces.push(Piece::Space {
                        w: space_w,
                        normal: false,
                        href: href.map(str::to_string),
                        node,
                    });
                    pending_normal_space = false;
                } else if !pending_normal_space {
                    pieces.push(Piece::Space {
                        w: space_w,
                        normal: true,
                        href: href.map(str::to_string),
                        node,
                    });
                    pending_normal_space = true;
                }
                continue;
            }
            pending_normal_space = false;
            word.push(ch);
            word_w += char_advance(ch, font);
        }
        if !word.is_empty() {
            flush(&mut word, &mut word_w, pieces);
        }
    }

    fn collect_inline_node(
        &self,
        id: NodeId,
        inherited_href: Option<&str>,
        cb_w: i32,
        cb_h: Option<i32>,
        pieces: &mut Vec<Piece>,
    ) {
        let n = &self.doc.dom.nodes[id];
        let style = self.doc.styles[id];
        match &n.kind {
            NodeKind::Text(raw) => {
                if style.display == Display::None {
                    return;
                }
                let click_node = self.doc.dom.nearest_element(id).unwrap_or(id);
                self.tokenize_text(raw, &style, inherited_href, click_node, pieces);
            }
            NodeKind::Document => {}
            NodeKind::Element(_) => {
                if style.display == Display::None {
                    return;
                }
                let tag = n.tag().unwrap_or("");
                let own_href = element_href(self.doc, id);
                let href_string: Option<String> = own_href
                    .map(str::to_string)
                    .or_else(|| inherited_href.map(str::to_string));
                if tag == "br" {
                    pieces.push(Piece::Break);
                    return;
                }
                let replaced = is_replaced_tag(tag);
                if style.display == Display::Inline && !replaced {
                    // Inline element: recurse into children with inherited
                    // anchor target. Block children found inside become atomic
                    // inline blocks rather than being dropped.
                    let children = n.children.clone();
                    for child in children {
                        self.collect_inline_node(child, href_string.as_deref(), cb_w, cb_h, pieces);
                    }
                    return;
                }
                // Inline-block / inline-flex / inline-grid / replaced element.
                let mut o = LayoutOpts::new(cb_w);
                o.cb_h = cb_h;
                o.shrink = true;
                o.auto_center = false;
                o.href = inherited_href;
                let r = self.layout_block(id, o);
                let atom = InlineAtomic {
                    fragment: r.fragment,
                    border_w: r.border_w,
                    border_h: r.border_h,
                    margin: r.margin,
                    node: id,
                };
                let outer_href = if element_href(self.doc, id).is_some() {
                    href_string.clone()
                } else {
                    href_string
                };
                pieces.push(Piece::Atomic { atom, href: outer_href });
            }
        }
    }

    fn layout_inline_group(
        &self,
        nodes: &[NodeId],
        paragraph_style: ComputedStyle,
        content_w: i32,
        active_href: Option<&str>,
        cb_h: Option<i32>,
    ) -> InlineResult {
        let mut pieces: Vec<Piece> = Vec::new();
        for &id in nodes {
            self.collect_inline_node(id, active_href, content_w, cb_h, &mut pieces);
        }
        self.layout_inline_pieces(pieces, &paragraph_style, content_w)
    }
}

enum LineItem {
    Text {
        text: String,
        w: i32,
        style: ComputedStyle,
        href: Option<String>,
        node: NodeId,
    },
    Space {
        w: i32,
        normal: bool,
        href: Option<String>,
        node: NodeId,
    },
    Atomic {
        atom: InlineAtomic,
        href: Option<String>,
    },
}

struct BuiltLine {
    items: Vec<LineItem>,
    used_w: i32,
    line_h: i32,
}

fn flush_built_line(
    lines: &mut Vec<BuiltLine>,
    cur: &mut Vec<LineItem>,
    cur_w: &mut i32,
    has_content: &mut bool,
    para_style: &ComputedStyle,
    force_empty: bool,
    content_w: i32,
) {
    // Trailing collapsible/preserved spaces hang outside the line box.
    while matches!(cur.last(), Some(LineItem::Space { .. })) {
        if let Some(LineItem::Space { w, .. }) = cur.pop() {
            *cur_w = (*cur_w - w).max(0);
        }
    }
    if cur.is_empty() && !force_empty {
        *cur_w = 0;
        *has_content = false;
        return;
    }
    let used_w = cur.iter().map(|it| match it {
        LineItem::Text { w, .. } => *w,
        LineItem::Space { w, .. } => *w,
        LineItem::Atomic { atom, .. } => atom.outer_w(),
    }).sum::<i32>();
    let mut line_h = para_style.line_height_px();
    for it in cur.iter() {
        let h = match it {
            LineItem::Text { style, .. } => style.line_height_px(),
            LineItem::Space { .. } => 0,
            LineItem::Atomic { atom, .. } => atom.outer_h(),
        };
        if h > line_h {
            line_h = h;
        }
    }
    if cur.is_empty() {
        line_h = para_style.line_height_px();
    }
    if used_w > content_w + 2000 {
        // Defensive clamp for absurdly long unbreakable content.
    }
    lines.push(BuiltLine {
        items: core::mem::take(cur),
        used_w,
        line_h,
    });
    *cur_w = 0;
    *has_content = false;
}

impl<'a> Engine<'a> {
    fn layout_inline_pieces(
        &self,
        pieces: Vec<Piece>,
        para_style: &ComputedStyle,
        content_w: i32,
    ) -> InlineResult {
        let max_w = content_w.max(8);
        let mut lines: Vec<BuiltLine> = Vec::new();
        let mut cur: Vec<LineItem> = Vec::new();
        let mut cur_w = 0i32;
        let mut has_content = false;

        for piece in pieces {
            match piece {
                Piece::Word { text, w, style, href, node } => {
                    let wrap = style.white_space.allows_wrap();
                    if wrap && has_content && cur_w + w > max_w {
                        flush_built_line(&mut lines, &mut cur, &mut cur_w, &mut has_content, para_style, false, max_w);
                    }
                    if wrap && w > max_w {
                        if has_content {
                            flush_built_line(&mut lines, &mut cur, &mut cur_w, &mut has_content, para_style, false, max_w);
                        }
                        let font = style.font_id();
                        let mut chunk = String::new();
                        let mut chunk_w = 0i32;
                        for ch in text.chars() {
                            let adv = char_advance(ch, font);
                            if !chunk.is_empty() && chunk_w + adv > max_w {
                                cur.push(LineItem::Text {
                                    text: core::mem::take(&mut chunk),
                                    w: chunk_w,
                                    style,
                                    href: href.clone(),
                                    node,
                                });
                                cur_w = chunk_w;
                                has_content = true;
                                flush_built_line(&mut lines, &mut cur, &mut cur_w, &mut has_content, para_style, false, max_w);
                                chunk_w = 0;
                            }
                            chunk.push(ch);
                            chunk_w += adv;
                        }
                        if !chunk.is_empty() {
                            cur.push(LineItem::Text { text: chunk, w: chunk_w, style, href, node });
                            cur_w += chunk_w;
                            has_content = true;
                        }
                    } else {
                        cur.push(LineItem::Text { text, w, style, href, node });
                        cur_w += w;
                        has_content = true;
                    }
                }
                Piece::Space { w, normal, href, node } => {
                    if normal {
                        // Leading and duplicate collapsible spaces are dropped.
                        if !has_content {
                            continue;
                        }
                        if matches!(cur.last(), Some(LineItem::Space { normal: true, .. })) {
                            continue;
                        }
                    }
                    cur.push(LineItem::Space { w, normal, href, node });
                    cur_w += w;
                }
                Piece::Break => {
                    flush_built_line(&mut lines, &mut cur, &mut cur_w, &mut has_content, para_style, true, max_w);
                }
                Piece::Atomic { atom, href } => {
                    let aw = atom.outer_w();
                    let wrap = para_style.white_space.allows_wrap();
                    if wrap && has_content && cur_w + aw > max_w {
                        flush_built_line(&mut lines, &mut cur, &mut cur_w, &mut has_content, para_style, false, max_w);
                    }
                    cur_w += aw;
                    has_content = true;
                    cur.push(LineItem::Atomic { atom, href });
                }
            }
        }
        flush_built_line(&mut lines, &mut cur, &mut cur_w, &mut has_content, para_style, false, max_w);

        let mut boxes: Vec<PaintBox> = Vec::new();
        let mut links: Vec<LinkRegion> = Vec::new();
        let mut y = 0i32;
        struct ActiveLink {
            href: String,
            node: NodeId,
            left: i32,
            right: i32,
            top: i32,
            bottom: i32,
        }
        fn flush_link(links: &mut Vec<LinkRegion>, active: &mut Option<ActiveLink>) {
            if let Some(a) = active.take() {
                let w = (a.right - a.left).max(1);
                let h = (a.bottom - a.top).max(1);
                links.push(LinkRegion {
                    rect: Rect::new(a.left, a.top, w, h),
                    href: a.href,
                    node: a.node,
                });
            }
        }
        fn extend_link(
            links: &mut Vec<LinkRegion>,
            active: &mut Option<ActiveLink>,
            href: Option<String>,
            node: NodeId,
            left: i32,
            right: i32,
            top: i32,
            bottom: i32,
        ) {
            let Some(h) = href else {
                flush_link(links, active);
                return;
            };
            if let Some(a) = active.as_mut() {
                if a.href == h {
                    a.right = a.right.max(right);
                    a.left = a.left.min(left);
                    a.top = a.top.min(top);
                    a.bottom = a.bottom.max(bottom);
                    return;
                }
            }
            flush_link(links, active);
            *active = Some(ActiveLink {
                href: h,
                node,
                left,
                right,
                top,
                bottom,
            });
        }
        for line in lines {
            let offset = match para_style.text_align {
                TextAlign::Left => 0,
                TextAlign::Center => ((content_w - line.used_w) / 2).max(0),
                TextAlign::Right => (content_w - line.used_w).max(0),
            };
            let mut x = offset;
            let line_h = line.line_h.max(1);
            let mut active_link: Option<ActiveLink> = None;
            for item in line.items {
                match item {
                    LineItem::Text { text, w, style, href, node } => {
                        if w > 0 && !text.is_empty() {
                            let font = style.font_id();
                            boxes.push(PaintBox {
                                rect: Rect::new(x, y, w, line_h),
                                style,
                                kind: PaintKind::Text {
                                    text: text.clone(),
                                    font,
                                    color: style.color,
                                    underline: style.underline,
                                    line_through: style.line_through,
                                    baseline_off: font.baseline_offset(line_h),
                                },
                                node,
                            });
                            extend_link(&mut links, &mut active_link, href, node, x, x + w, y, y + line_h);
                        }
                        x += w;
                    }
                    LineItem::Space { w, href, node, .. } => {
                        extend_link(&mut links, &mut active_link, href, node, x, x + w, y, y + line_h);
                        x += w;
                    }
                    LineItem::Atomic { mut atom, href } => {
                        let outer_w = atom.outer_w();
                        let outer_h = atom.outer_h();
                        let oy = y + ((line_h - outer_h) / 2).max(0);
                        let fx = x + atom.margin[3];
                        let fy = oy + atom.margin[0];
                        atom.fragment.translate(fx, fy);
                        boxes.extend(atom.fragment.boxes);
                        let atom_node = atom.node;
                        links.extend(atom.fragment.links);
                        extend_link(
                            &mut links,
                            &mut active_link,
                            href,
                            atom_node,
                            x,
                            x + outer_w,
                            oy,
                            oy + outer_h,
                        );
                        x += outer_w;
                    }
                }
            }
            flush_link(&mut links, &mut active_link);
            y += line_h;
        }
        InlineResult {
            fragment: Fragment { boxes, links },
            height: y,
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::web::paint::link_at;
    use crate::web::{render_document, render_document_with_images};

    fn texts(layout: &Layout) -> Vec<String> {
        layout
            .boxes
            .iter()
            .filter_map(|b| match &b.kind {
                PaintKind::Text { text, .. } => Some(text.clone()),
                _ => None,
            })
            .collect()
    }

    fn all_text(layout: &Layout) -> String {
        texts(layout).join(" ")
    }

    #[test]
    fn lays_out_headings_paragraphs_and_lists() {
        let html = "<html><body><h1>Mini Design</h1><p>Un paragraphe <a href=\"/x\">avec un lien</a> élégant.</p>\
                    <ul><li>Premier</li><li>Deuxième</li></ul><blockquote>Citation</blockquote></body></html>";
        let layout = render_document(html, 800, 600);
        let text = all_text(&layout);
        for needle in ["Mini Design", "Un paragraphe", "avec un lien", "élégant.", "Premier", "Deuxième", "Citation", "•"] {
            assert!(text.contains(needle), "missing {needle:?} in {text:?}");
        }
        assert!(layout.height > 120, "height {}", layout.height);
        assert_eq!(layout.links.len(), 1);
        assert_eq!(layout.links[0].href, "/x");
        // Link hit testing uses document coordinates.
        let r = layout.links[0].rect;
        assert_eq!(link_at(&layout, r.x + 2, r.y + 2), Some("/x"));
        assert!(layout.boxes.iter().any(|b| matches!(b.kind, PaintKind::Box) && b.rect.w > 700));
    }

    #[test]
    fn applies_css_box_model_background_and_centering() {
        let html = "<html><head><style>\
            body { margin: 0; color: #202020; }\
            .card { width: 300px; margin: 0 auto; padding: 20px; background: #f0e0d0; border: 2px solid #333333; border-radius: 8px; }\
            .card h2 { font-size: 24px; margin: 0 0 10px 0; color: #aa3300; }\
            </style></head><body><div class=\"card\"><h2>Titre</h2><p>Texte de la carte</p></div></body></html>";
        let layout = render_document(html, 800, 600);
        let card = layout.boxes.iter().find(|b| matches!(b.kind, PaintKind::Box) && b.style.background == Rgba::rgb(0xf0, 0xe0, 0xd0)).expect("card background box");
        // Content-box width 300 + 2*20 padding + 2*2 border = 344, centered.
        assert_eq!(card.rect.w, 344, "card rect {:?}", card.rect);
        assert_eq!(card.rect.x, (800 - 344) / 2);
        assert_eq!(card.style.border_width, [2, 2, 2, 2]);
        assert_eq!(card.style.border_radius, 8);
        let h2 = layout.boxes.iter().find(|b| matches!(&b.kind, PaintKind::Text { text, .. } if text == "Titre")).unwrap();
        assert_eq!(h2.style.color, Rgba::rgb(0xaa, 0x33, 0x00));
        assert!(h2.style.font_size == 24);
        assert!(all_text(&layout).contains("Texte de la carte"));
        // Text inside the card is horizontally within the card bounds.
        assert!(h2.rect.x >= card.rect.x + 20);
    }

    #[test]
    fn flex_row_grows_items_and_justifies() {
        let html = "<html><head><style>\
            body { margin: 0; } .row { display: flex; gap: 10px; width: 400px; }\
            .a { flex: 1; background: #ff0000; } .b { flex: 1; background: #00ff00; }\
            </style></head><body><div class=\"row\"><div class=\"a\">A</div><div class=\"b\">B</div></div></body></html>";
        let layout = render_document(html, 800, 600);
        let a = layout.boxes.iter().find(|b| matches!(b.kind, PaintKind::Box) && b.style.background == Rgba::rgb(255, 0, 0)).unwrap();
        let b = layout.boxes.iter().find(|b| matches!(b.kind, PaintKind::Box) && b.style.background == Rgba::rgb(0, 255, 0)).unwrap();
        assert_eq!(a.rect.w, 195, "a: {:?}", a.rect);
        assert_eq!(b.rect.w, 195, "b: {:?}", b.rect);
        assert_eq!(a.rect.x, 0);
        assert_eq!(b.rect.x, 205);
        assert_eq!(a.rect.y, b.rect.y);
    }

    #[test]
    fn flex_centers_content_in_fixed_height_hero() {
        let html = "<html><head><style>\
            body { margin: 0; } .hero { display: flex; align-items: center; justify-content: center; height: 300px; background: #101820; }\
            .hero h1 { margin: 0; color: #ffffff; font-size: 40px; }\
            </style></head><body><div class=\"hero\"><h1>Hero</h1></div></body></html>";
        let layout = render_document(html, 800, 600);
        let hero = layout.boxes.iter().find(|b| matches!(b.kind, PaintKind::Box) && b.style.background == Rgba::rgb(0x10, 0x18, 0x20)).unwrap();
        assert_eq!(hero.rect.h, 300);
        let title = layout.boxes.iter().find(|b| matches!(&b.kind, PaintKind::Text { text, .. } if text == "Hero")).unwrap();
        assert!(title.rect.y > 100 && title.rect.y < 180, "title at {:?}", title.rect);
        assert!(title.rect.x > 250 && title.rect.x < 450, "title at {:?}", title.rect);
    }

    #[test]
    fn grid_places_cards_in_columns() {
        let html = "<html><head><style>\
            body { margin: 0; } .grid { display: grid; grid-template-columns: repeat(2, 1fr); gap: 10px; width: 300px; }\
            .card { background: #eeeeee; padding: 8px; }\
            </style></head><body><div class=\"grid\"><div class=\"card\">Un</div><div class=\"card\">Deux</div><div class=\"card\">Trois</div></div></body></html>";
        let layout = render_document(html, 800, 600);
        let cards: Vec<_> = layout.boxes.iter().filter(|b| matches!(b.kind, PaintKind::Box) && b.style.background == Rgba::rgb(0xee, 0xee, 0xee)).collect();
        assert_eq!(cards.len(), 3);
        assert_eq!(cards[0].rect.x, 0);
        assert_eq!(cards[0].rect.w, 145);
        assert_eq!(cards[1].rect.x, 155);
        assert_eq!(cards[2].rect.x, 0);
        assert!(cards[2].rect.y > cards[0].rect.y);
    }

    #[test]
    fn table_cells_align_in_columns() {
        let html = "<html><head><style>body{margin:0} table{width:300px;border-collapse:collapse} td{padding:4px;border:1px solid #999}</style></head>\
                    <body><table><tr><td>Nom</td><td>Valeur</td></tr><tr><td>Alpha</td><td>12</td></tr></table></body></html>";
        let layout = render_document(html, 800, 600);
        let text = all_text(&layout);
        for n in ["Nom", "Valeur", "Alpha", "12"] {
            assert!(text.contains(n), "missing {n}: {text}");
        }
        let cell_boxes: Vec<_> = layout.boxes.iter().filter(|b| matches!(b.kind, PaintKind::Box) && b.style.border_width == [1, 1, 1, 1]).collect();
        assert!(cell_boxes.len() >= 4);
        let alpha = layout.boxes.iter().find(|b| matches!(&b.kind, PaintKind::Text { text, .. } if text == "Alpha")).unwrap();
        let nom = layout.boxes.iter().find(|b| matches!(&b.kind, PaintKind::Text { text, .. } if text == "Nom")).unwrap();
        assert!(alpha.rect.y > nom.rect.y);
    }

    #[test]
    fn inline_wraps_long_text_and_respects_styles() {
        let html = "<html><head><style>body{margin:0;width:200px;font-size:16px} p{margin:0} a{color:#0000ff;text-decoration:underline} b{font-weight:bold}</style></head>\
                    <body><p>Un texte suffisamment long pour passer sur plusieurs lignes avec <a href=\"/lien\">un lien</a> et <b>du gras</b>.</p></body></html>";
        let layout = render_document(html, 200, 400);
        let unterminated: Vec<_> = layout.boxes.iter().filter(|b| matches!(b.kind, PaintKind::Text { .. })).collect();
        assert!(unterminated.len() > 4, "expected wrapped runs");
        let link_boxes: Vec<_> = unterminated.iter().filter(|b| matches!(&b.kind, PaintKind::Text { color, .. } if *color == Rgba::rgb(0, 0, 255))).collect();
        assert!(!link_boxes.is_empty());
        assert!(link_boxes.iter().all(|b| matches!(&b.kind, PaintKind::Text { underline: true, .. })));
        assert!(unterminated.iter().any(|b| b.style.bold));
        assert!(!layout.links.is_empty());
        // Every line run must stay within the 200px viewport width (plus a few px).
        for b in &unterminated {
            assert!(b.rect.right() <= 204, "run overflow: {:?}", b.rect);
            assert!(b.rect.x >= 0);
        }
    }

    #[test]
    fn images_render_as_alt_placeholders() {
        let html = "<html><head><style>body{margin:0}</style></head><body><p>Avant <img src=\"x.png\" alt=\"Logo\" width=\"120\" height=\"60\"> après</p></body></html>";
        let layout = render_document(html, 600, 400);
        let ph = layout.boxes.iter().find_map(|b| match &b.kind {
            PaintKind::Placeholder { label, .. } => Some((b, label.clone())),
            _ => None,
        }).expect("placeholder");
        assert_eq!(ph.1, "Logo");
        assert_eq!(ph.0.rect.w, 120, "declared attr width: {:?}", ph.0.rect);
        assert_eq!(ph.0.rect.h, 60);
        assert!(all_text(&layout).contains("Avant"));
    }

    fn solid_image(w: u32, h: u32, rgba: [u8; 4]) -> Rc<Image> {
        let mut pixels = Vec::with_capacity((w * h * 4) as usize);
        for _ in 0..w * h {
            pixels.extend_from_slice(&rgba);
        }
        Rc::new(Image::new(w, h, pixels).unwrap())
    }

    fn find_image_box(layout: &Layout) -> &PaintBox {
        layout
            .boxes
            .iter()
            .find(|b| matches!(b.kind, PaintKind::Image { .. }))
            .expect("painted image box")
    }

    #[test]
    fn decoded_images_use_natural_size_and_keep_aspect_ratio() {
        let mut map = ImageMap::new();
        map.insert(
            "http://example.test/gallery/assets/pic.png".to_string(),
            solid_image(320, 180, [200, 100, 50, 255]),
        );
        let base = "http://example.test/gallery/index.html";

        // No dimensions: natural 320x180, no placeholder label.
        let html = "<html><head><style>body{margin:0}</style></head><body><img src=\"assets/pic.png\" alt=\"Photo\"></body></html>";
        let layout = render_document_with_images(html, 800, 600, &map, base);
        let b = find_image_box(&layout);
        assert_eq!((b.rect.w, b.rect.h), (320, 180), "rect {:?}", b.rect);
        assert!(all_text(&layout).is_empty(), "real image must not draw a caption");
        match &b.kind {
            PaintKind::Image { image, content } => {
                assert_eq!((image.width, image.height), (320, 180));
                assert_eq!(content.w, 320);
                assert_eq!(content.h, 180);
                assert_eq!((content.x, content.y), (b.rect.x, b.rect.y));
            }
            _ => unreachable!(),
        }

        // Width attribute only: height scales proportionally (160 -> 90).
        let html = "<html><head><style>body{margin:0}</style></head><body><img src=\"assets/pic.png\" width=\"160\"></body></html>";
        let layout = render_document_with_images(html, 800, 600, &map, base);
        let b = find_image_box(&layout);
        assert_eq!((b.rect.w, b.rect.h), (160, 90), "rect {:?}", b.rect);

        // CSS width only: height scales proportionally (300 -> 169).
        let html = "<html><head><style>body{margin:0} img{width:300px}</style></head><body><img src=\"assets/pic.png\"></body></html>";
        let layout = render_document_with_images(html, 800, 600, &map, base);
        let b = find_image_box(&layout);
        assert_eq!(b.rect.w, 300);
        assert!((b.rect.h - 169).abs() <= 1, "height {} should be ~169", b.rect.h);

        // CSS height only: width scales proportionally (40 -> 71).
        let html = "<html><head><style>body{margin:0} img{height:40px}</style></head><body><img src=\"assets/pic.png\"></body></html>";
        let layout = render_document_with_images(html, 800, 600, &map, base);
        let b = find_image_box(&layout);
        assert_eq!(b.rect.h, 40);
        assert!((b.rect.w - 71).abs() <= 1, "width {} should be ~71", b.rect.w);

        // max-width:100% shrinks a fixed-width container and keeps the ratio.
        let html = "<html><head><style>body{margin:0}.box{width:200px}img{max-width:100%}</style></head><body><div class=\"box\"><img src=\"assets/pic.png\"></div></body></html>";
        let layout = render_document_with_images(html, 800, 600, &map, base);
        let b = find_image_box(&layout);
        assert_eq!((b.rect.w, b.rect.h), (200, 113), "rect {:?}", b.rect);

        // Both dimensions: exact box, no ratio adjustment.
        let html = "<html><head><style>body{margin:0}</style></head><body><img src=\"assets/pic.png\" width=\"120\" height=\"60\"></body></html>";
        let layout = render_document_with_images(html, 800, 600, &map, base);
        let b = find_image_box(&layout);
        assert_eq!((b.rect.w, b.rect.h), (120, 60));

        // Inline image: the content rect follows the box when moved to its line.
        let html = "<html><head><style>body{margin:0}</style></head><body><p>Texte <img src=\"assets/pic.png\" width=\"64\"> suite</p></body></html>";
        let layout = render_document_with_images(html, 800, 600, &map, base);
        let b = find_image_box(&layout);
        assert_eq!((b.rect.w, b.rect.h), (64, 36));
        match &b.kind {
            PaintKind::Image { content, .. } => {
                assert_eq!((content.x, content.y), (b.rect.x, b.rect.y));
                assert_eq!((content.w, content.h), (64, 36));
            }
            _ => unreachable!(),
        }
        assert!(all_text(&layout).contains("Texte") && all_text(&layout).contains("suite"));

        // Unresolvable or unknown image keeps the placeholder caption.
        let html = "<html><head><style>body{margin:0}</style></head><body><img src=\"assets/missing.png\" alt=\"Absent\"></body></html>";
        let layout = render_document_with_images(html, 800, 600, &map, base);
        assert!(layout.boxes.iter().any(|b| matches!(&b.kind, PaintKind::Placeholder { label, .. } if label == "Absent")));
        assert!(!layout.boxes.iter().any(|b| matches!(b.kind, PaintKind::Image { .. })));

        // data: URIs are matched verbatim against the map.
        let data_uri = "data:image/png;base64,AAAA";
        let mut data_map = ImageMap::new();
        data_map.insert(data_uri.to_string(), solid_image(24, 24, [10, 20, 30, 255]));
        let html = format!("<html><head><style>body{{margin:0}}</style></head><body><img src=\"{}\"></body></html>", data_uri);
        let layout = render_document_with_images(&html, 400, 300, &data_map, base);
        let b = find_image_box(&layout);
        assert_eq!((b.rect.w, b.rect.h), (24, 24));
    }

    #[test]
    fn local_example_page_renders_sections_and_links() {
        let html = include_str!("../../examples/nettest/index.html");
        let layout = render_document(html, 826, 409);
        let text = all_text(&layout);
        for needle in ["MiniDesignOS lit le Web", "HTML tolérant", "Mise en page", "Ce qui fonctionne", "RACCOURCIS"] {
            assert!(text.contains(needle), "missing {needle:?}");
        }
        assert!(layout.height > 409);
        assert_eq!(layout.links.len(), 2, "link wrapped over two lines");
        for link in &layout.links {
            assert_eq!(link.href, "page2.html");
            let r = link.rect;
            assert_eq!(link_at(&layout, r.x + 2, r.y + 2), Some("page2.html"));
        }
        // The three-column card grid stays inside the 720px page column.
        let cards: Vec<_> = layout
            .boxes
            .iter()
            .filter(|b| matches!(b.kind, PaintKind::Box) && b.style.background == Rgba::rgb(0xff, 0xfd, 0xf8) && b.rect.w > 180 && b.rect.w < 250 && b.rect.h < 160)
            .collect();
        assert!(cards.len() >= 3, "card boxes: {:?}", cards.len());
    }

    #[test]
    fn example_gallery_renders_demo_images_at_aspect_ratio() {
        let html = include_str!("../../examples/nettest/index.html");
        let base = "http://10.0.2.2:8000/index.html";
        let mut images = ImageMap::new();
        for src in crate::net::assets::extract_image_srcs(html) {
            let Some(key) = crate::image::resolve_image_key(base, &src) else {
                continue;
            };
            let bytes: Option<Vec<u8>> = if crate::image::starts_with_data_scheme(&src) {
                crate::image::decode_data_uri(&src).ok().map(|(b, _)| b)
            } else {
                let name = src.rsplit('/').next().unwrap_or("");
                match name {
                    "logo.png" => Some(include_bytes!("../../examples/nettest/assets/logo.png").to_vec()),
                    "photo.jpg" => Some(include_bytes!("../../examples/nettest/assets/photo.jpg").to_vec()),
                    "anim.gif" => Some(include_bytes!("../../examples/nettest/assets/anim.gif").to_vec()),
                    "icon.bmp" => Some(include_bytes!("../../examples/nettest/assets/icon.bmp").to_vec()),
                    "favicon.ico" => Some(include_bytes!("../../examples/nettest/assets/favicon.ico").to_vec()),
                    "badge.mdi" => Some(include_bytes!("../../examples/nettest/assets/badge.mdi").to_vec()),
                    _ => None,
                }
            };
            if let Some(bytes) = bytes {
                let (image, _) = crate::image::decode_with_format(&bytes).expect("decode demo asset");
                images.insert(key, Rc::new(image));
            }
        }
        assert_eq!(images.len(), 7, "6 files + data URI");
        let layout = render_document_with_images(html, 826, 409, &images, base);
        let image_boxes: Vec<&PaintBox> = layout
            .boxes
            .iter()
            .filter(|b| matches!(b.kind, PaintKind::Image { .. }))
            .collect();
        assert_eq!(image_boxes.len(), 7, "every demo image painted");
        assert!(layout.boxes.iter().any(
            |b| matches!(&b.kind, PaintKind::Placeholder { label, .. } if label == "Image absente")
        ));
        let photo = image_boxes
            .iter()
            .find(|b| matches!(&b.kind, PaintKind::Image { image, .. } if (image.width, image.height) == (320, 180)))
            .expect("photo.jpg box");
        match &photo.kind {
            PaintKind::Image { content, .. } => {
                assert!(content.w <= 305 && content.w > 260, "photo content {:?}", content);
                let expected_h = (content.w as i64 * 180 + 160) / 320;
                assert!(
                    (content.h as i64 - expected_h).abs() <= 1,
                    "photo content {:?} expected height {}",
                    content,
                    expected_h
                );
            }
            _ => unreachable!(),
        }
        // The 16x16 data URI is scaled to the width attribute 48x48.
        assert!(image_boxes.iter().any(|b| matches!(
            &b.kind,
            PaintKind::Image { image, content }
                if (image.width, image.height) == (16, 16) && (content.w, content.h) == (48, 48)
        )));
    }

    #[test]
    fn example_com_style_page() {
        let html = "<!doctype html><html><head><title>Example Domain</title><style>\
            body { background-color: #f0f0f2; margin: 0; padding: 1em; font-family: system-ui, sans-serif; }\
            div { width: 600px; margin: 5em auto; padding: 2em; background-color: #fdfdff; border-radius: 0.5em; box-shadow: 2px 3px 7px 2px rgba(0,0,0,0.02); }\
            a:link, a:visited { color: #38488f; text-decoration: none; }\
            @media (max-width: 700px) { div { margin: 0 auto; width: auto; } }\
            </style></head><body><div><h1>Example Domain</h1><p>This domain is for use in illustrative examples in documents.</p>\
            <p><a href=\"https://www.iana.org/domains/example\">More information...</a></p></div></body></html>";
        let layout = render_document(html, 800, 600);
        let text = all_text(&layout);
        assert!(text.contains("Example Domain"));
        assert!(text.contains("More information"));
        let card = layout.boxes.iter().find(|b| matches!(b.kind, PaintKind::Box) && b.style.background == Rgba::rgb(0xfd, 0xfd, 0xff)).unwrap();
        // 600 content + 2em (32px) padding each side = 664, centered.
        assert_eq!(card.rect.w, 664, "card {:?}", card.rect);
        assert_eq!(card.rect.x, 68);
        assert_eq!(layout.background, Rgba::rgb(0xf0, 0xf0, 0xf2));
        assert_eq!(layout.links.len(), 1);
        // Narrow viewport triggers the @media rule: width auto -> fills minus margins/padding.
        let narrow = render_document(html, 500, 600);
        let card_n = narrow.boxes.iter().find(|b| matches!(b.kind, PaintKind::Box) && b.style.background == Rgba::rgb(0xfd, 0xfd, 0xff)).unwrap();
        assert!(card_n.rect.w <= 500, "narrow card {:?}", card_n.rect);
        assert_eq!(narrow.background, Rgba::rgb(0xf0, 0xf0, 0xf2));
    }

    #[test]
    fn custom_properties_media_and_forms() {
        let html = "<html><head><style>\
            :root { --brand: #204060; } body { margin: 0; color: var(--brand); }\
            .btn { display: inline-block; padding: 6px 12px; background: var(--brand); color: #ffffff; border-radius: 4px; }\
            @media (max-width: 400px) { .btn { background: #ff0000; } }\
            </style></head><body><button class=\"btn\">Valider</button> <input type=\"text\" placeholder=\"Nom\"><input type=\"hidden\" value=\"x\"></body></html>";
        let layout = render_document(html, 800, 600);
        let btn = layout.boxes.iter().find(|b| matches!(b.kind, PaintKind::Box) && b.style.background == Rgba::rgb(0x20, 0x40, 0x60)).expect("button bg");
        assert!(btn.rect.w > 40 && btn.rect.h >= 24);
        assert!(all_text(&layout).contains("Valider"));
        // Hidden input does not create a box.
        let hidden_layout = render_document("<html><body><input type=\"hidden\"><p>Visible</p></body></html>", 400, 300);
        assert_eq!(all_text(&hidden_layout), "Visible");
        let narrow = render_document(html, 350, 600);
        assert!(narrow.boxes.iter().any(|b| matches!(b.kind, PaintKind::Box) && b.style.background == Rgba::rgb(255, 0, 0)));
    }
}
