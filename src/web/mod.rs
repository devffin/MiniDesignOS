//! Built-in HTML/CSS rendering engine and JavaScript runtime (no external crates).
//!
//! Pipeline: tolerant HTML parser -> arena DOM -> CSS cascade -> box layout ->
//! flat software-painted display list. The browser app owns the parsed/layout
//! result and scrolls the display list inside its reading viewport. Inline
//! scripts run against the same DOM through `js/` and invalidate the layout.

pub mod cascade;
pub mod css;
pub mod dom;
pub mod js;
pub mod layout;
pub mod paint;
pub mod style;

pub use dom::{DomHandle, DomStore};
pub use layout::{
    build_layout, build_layout_with_images, Layout, LinkRegion, PaintBox, PaintKind,
};
pub use paint::{element_at, link_at, link_node_at, paint};

use alloc::string::String;
use crate::image::ImageMap;

/// Parse HTML, compute styles for the given viewport and lay the page out.
pub fn render_document(html: &str, viewport_w: i32, viewport_h: i32) -> Layout {
    render_document_inner(html, viewport_w, viewport_h, None, "")
}

/// Like [`render_document`], resolving `<img src>` against `base_url` and
/// painting decoded images from `images` instead of placeholders.
pub fn render_document_with_images(
    html: &str,
    viewport_w: i32,
    viewport_h: i32,
    images: &ImageMap,
    base_url: &str,
) -> Layout {
    render_document_inner(html, viewport_w, viewport_h, Some(images), base_url)
}

fn render_document_inner(
    html: &str,
    viewport_w: i32,
    viewport_h: i32,
    images: Option<&ImageMap>,
    base_url: &str,
) -> Layout {
    let dom = dom::parse_html(html);
    let title = dom.title.clone();
    let styled = cascade::style_document(dom, viewport_w, viewport_h);
    let mut layout = match images {
        Some(map) => build_layout_with_images(&styled, map, base_url),
        None => build_layout(&styled),
    };
    if layout.title.is_empty() {
        layout.title = title;
    }
    layout
}

/// Lay out an already-parsed (and possibly script-mutated) DOM.
pub fn render_dom(dom: &dom::Dom, viewport_w: i32, viewport_h: i32) -> Layout {
    render_dom_inner(dom, viewport_w, viewport_h, None, "")
}

/// Like [`render_dom`], using decoded images keyed against `base_url`.
pub fn render_dom_with_images(
    dom: &dom::Dom,
    viewport_w: i32,
    viewport_h: i32,
    images: &ImageMap,
    base_url: &str,
) -> Layout {
    render_dom_inner(dom, viewport_w, viewport_h, Some(images), base_url)
}

fn render_dom_inner(
    dom: &dom::Dom,
    viewport_w: i32,
    viewport_h: i32,
    images: Option<&ImageMap>,
    base_url: &str,
) -> Layout {
    let title = dom.title.clone();
    let styled = cascade::style_document_ref(dom, viewport_w, viewport_h);
    let mut layout = match images {
        Some(map) => build_layout_with_images(&styled, map, base_url),
        None => build_layout(&styled),
    };
    if layout.title.is_empty() {
        layout.title = title;
    }
    layout
}

/// Extract the plain text content of a document (used by tests/fallbacks).
pub fn document_text(html: &str) -> String {
    let dom = dom::parse_html(html);
    let mut out = String::new();
    fn walk(dom: &dom::Dom, id: dom::NodeId, out: &mut String) {
        match &dom.nodes[id].kind {
            dom::NodeKind::Text(t) => out.push_str(t),
            _ => {
                for &c in &dom.nodes[id].children {
                    walk(dom, c, out);
                }
            }
        }
    }
    walk(&dom, dom.body(), &mut out);
    out
}
