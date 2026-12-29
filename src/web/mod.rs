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
pub use layout::{build_layout, Layout, LinkRegion, PaintBox, PaintKind};
pub use paint::{element_at, link_at, link_node_at, paint};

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

/// Lay out an already-parsed (and possibly script-mutated) DOM.
pub fn render_dom(dom: &dom::Dom, viewport_w: i32, viewport_h: i32) -> Layout {
    let title = dom.title.clone();
    let styled = cascade::style_document_ref(dom, viewport_w, viewport_h);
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
