//! Built-in HTML/CSS rendering engine (no JavaScript, no external crates).
//!
//! Pipeline: tolerant HTML parser -> arena DOM -> CSS cascade -> box layout ->
//! flat software-painted display list. The browser app owns the parsed/layout
//! result and scrolls the display list inside its reading viewport.

pub mod cascade;
pub mod css;
pub mod dom;
pub mod layout;
pub mod paint;
pub mod style;

pub use layout::{build_layout, Layout, LinkRegion, PaintBox, PaintKind};
pub use paint::{link_at, paint};

use alloc::string::String;

/// Parse HTML, compute styles for the given viewport and lay the page out.
pub fn render_document(html: &str, viewport_w: i32, viewport_h: i32) -> Layout {
    let dom = dom::parse_html(html);
    let title = dom.title.clone();
    let styled = cascade::style_document(dom, viewport_w, viewport_h);
    let mut layout = build_layout(&styled);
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
