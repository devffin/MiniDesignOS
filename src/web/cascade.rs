//! Style cascade: combines the user-agent stylesheet, page `<style>` blocks
//! and inline `style` attributes into one computed style per DOM node.

use alloc::collections::BTreeMap;
use alloc::string::String;
use alloc::vec::Vec;

use super::css::{
    apply_declaration, parse_declarations, parse_stylesheet, selector_matches, substitute_vars,
    ApplyCtx, Origin, Rule, UA_CSS,
};
use super::dom::{Dom, NodeId, NodeKind};
use super::style::ComputedStyle;

pub const DEFAULT_FONT_SIZE: i32 = 16;

#[derive(Clone, Debug)]
pub struct StyledDocument {
    pub dom: Dom,
    pub styles: Vec<ComputedStyle>,
    pub root_font: i32,
    pub viewport_w: i32,
    pub viewport_h: i32,
}

#[derive(Clone, Debug)]
struct MatchedDecl {
    priority: (u8, u8, u8, u16, u16, u16, u32, u32),
    prop: String,
    value: String,
}

fn media_attr_allows(attr: Option<&str>, vw: i32, vh: i32) -> bool {
    let Some(attr) = attr else { return true };
    let lower = attr.trim().to_ascii_lowercase();
    if lower.is_empty() {
        return true;
    }
    if lower.starts_with("print") || lower.starts_with("speech") {
        return false;
    }
    // Parse simple `(max-width: 700px)` media attribute for style/link tags.
    if let Some(m) = super::css::parse_media_query_list(&lower) {
        return m.matches(vw, vh);
    }
    true
}

fn collect_matched<'a>(
    dom: &Dom,
    node: NodeId,
    rules: &'a [Rule],
    out: &mut Vec<MatchedDecl>,
) {
    let el = &dom.nodes[node];
    if el.tag().is_none() {
        return;
    }
    for rule in rules {
        let mut best: Option<(u16, u16, u16)> = None;
        for sel in &rule.selectors {
            if selector_matches(dom, node, sel) {
                let spec = sel.specificity;
                if best.map(|b| spec > b).unwrap_or(true) {
                    best = Some(spec);
                }
            }
        }
        let Some(spec) = best else { continue };
        let origin_rank = match rule.origin {
            Origin::UserAgent => 0u8,
            Origin::Author => 1u8,
        };
        for (idx, decl) in rule.decls.iter().enumerate() {
            out.push(MatchedDecl {
                priority: (
                    decl.important as u8,
                    origin_rank,
                    0,
                    spec.0,
                    spec.1,
                    spec.2,
                    rule.order,
                    idx as u32,
                ),
                prop: decl.prop.clone(),
                value: decl.value.clone(),
            });
        }
    }
    if let Some(style) = el.attr("style") {
        for (idx, decl) in parse_declarations(style).into_iter().enumerate() {
            out.push(MatchedDecl {
                priority: (
                    decl.important as u8,
                    1,
                    1,
                    0,
                    0,
                    0,
                    u32::MAX,
                    idx as u32,
                ),
                prop: decl.prop,
                value: decl.value,
            });
        }
    }
}

fn compute_node_style(
    dom: &Dom,
    node: NodeId,
    parent: &ComputedStyle,
    parent_vars: &BTreeMap<String, String>,
    root_font_in: i32,
    rules: &[Rule],
    vw: i32,
    vh: i32,
) -> (ComputedStyle, BTreeMap<String, String>) {
    let el = &dom.nodes[node];
    let is_html = el.tag() == Some("html");
    // The rem base for the root element itself is the initial 16px.
    let root_font = if is_html { DEFAULT_FONT_SIZE } else { root_font_in };

    let mut matched = Vec::new();
    collect_matched(dom, node, rules, &mut matched);
    matched.sort_by(|a, b| a.priority.cmp(&b.priority));

    // Custom properties cascade first and are inherited.
    let mut vars = parent_vars.clone();
    for m in &matched {
        if m.prop.starts_with("--") {
            vars.insert(m.prop.clone(), m.value.clone());
        }
    }

    let parent_ctx = ApplyCtx {
        root_font,
        vw,
        vh,
        parent: *parent,
    };

    // Resolve font-size before other properties so `em` lengths in the same
    // declaration block use the element's final font size, not the inherited
    // one. The main pass skips font-size declarations to avoid applying twice.
    let mut s = ComputedStyle::inherit_from(parent);
    for m in &matched {
        if m.prop == "font-size" {
            if let Some(value) = substitute_vars(&m.value, &vars) {
                apply_declaration(&mut s, "font-size", &value, &parent_ctx);
            }
        }
    }
    let computed_font = s.font_size;

    // Main pass: reset and replay in cascade order.
    s = ComputedStyle::inherit_from(parent);
    s.font_size = computed_font;
    for m in &matched {
        if m.prop.starts_with("--") || m.prop == "font-size" {
            continue;
        }
        let Some(value) = substitute_vars(&m.value, &vars) else {
            continue;
        };
        let ctx = ApplyCtx {
            root_font,
            vw,
            vh,
            parent: *parent,
        };
        apply_declaration(&mut s, &m.prop, &value, &ctx);
    }

    (s, vars)
}

fn walk(
    dom: &Dom,
    node: NodeId,
    parent_style: &ComputedStyle,
    parent_vars: &BTreeMap<String, String>,
    root_font_in: i32,
    rules: &[Rule],
    vw: i32,
    vh: i32,
    out_styles: &mut Vec<ComputedStyle>,
    out_vars: &mut Vec<BTreeMap<String, String>>,
    out_root_font: &mut i32,
) {
    let (style, vars) = if matches!(dom.nodes[node].kind, NodeKind::Document) {
        (ComputedStyle::default(), BTreeMap::new())
    } else if matches!(dom.nodes[node].kind, NodeKind::Text(_)) {
        (*parent_style, parent_vars.clone())
    } else {
        compute_node_style(dom, node, parent_style, parent_vars, root_font_in, rules, vw, vh)
    };
    if dom.nodes[node].tag() == Some("html") {
        *out_root_font = style.font_size;
    }
    out_styles[node] = style;
    out_vars[node] = vars.clone();

    // The root font for descendants of <html> is the computed root font-size;
    // for everything else it is simply inherited from the parent walk.
    let child_root_font = if dom.nodes[node].tag() == Some("html") {
        style.font_size
    } else {
        root_font_in
    };
    for &child in &dom.nodes[node].children {
        walk(
            dom,
            child,
            &style,
            &vars,
            child_root_font,
            rules,
            vw,
            vh,
            out_styles,
            out_vars,
            out_root_font,
        );
    }
}

/// Compute styles for the document at the given layout viewport.
pub fn style_document(dom: Dom, vw: i32, vh: i32) -> StyledDocument {
    let vw = vw.max(1);
    let vh = vh.max(1);

    let mut rules = parse_stylesheet(UA_CSS, Origin::UserAgent, 0);
    let mut order = rules.len() as u32;
    // Scan live `<style>` elements so styles injected or edited by JavaScript
    // are picked up on the next layout pass.
    for (css, media) in &dom.live_style_blocks() {
        if !media_attr_allows(media.as_deref(), vw, vh) {
            continue;
        }
        let mut extra = parse_stylesheet(css, Origin::Author, order);
        order += extra.len() as u32;
        rules.append(&mut extra);
    }
    // Pre-filter rules whose @media query cannot match this viewport.
    rules.retain(|r| r.applies_to_viewport(vw, vh));

    let count = dom.nodes.len();
    let mut styles = alloc::vec![ComputedStyle::default(); count];
    let mut vars: Vec<BTreeMap<String, String>> = alloc::vec![BTreeMap::new(); count];
    let mut root_font = DEFAULT_FONT_SIZE;
    let root = dom.root;
    let doc_style = ComputedStyle::default();
    let empty_vars = BTreeMap::new();
    styles[root] = doc_style;
    for &child in &dom.nodes[root].children {
        walk(
            &dom,
            child,
            &doc_style,
            &empty_vars,
            DEFAULT_FONT_SIZE,
            &rules,
            vw,
            vh,
            &mut styles,
            &mut vars,
            &mut root_font,
        );
    }
    // Ensure html style exists even for an empty document.
    if dom.find_first("html").is_none() {
        styles[root] = doc_style;
    }

    StyledDocument {
        dom,
        styles,
        root_font,
        viewport_w: vw,
        viewport_h: vh,
    }
}

/// Compute styles from a borrowed DOM (used when scripts share the live DOM).
/// The DOM is cloned into the returned [`StyledDocument`] for layout.
pub fn style_document_ref(dom: &Dom, vw: i32, vh: i32) -> StyledDocument {
    style_document(dom.clone(), vw, vh)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::web::dom::parse_html;
    use crate::web::style::{Display, Rgba, Size, TextAlign};

    #[test]
    fn cascade_merges_ua_author_and_inline() {
        let dom = parse_html(
            "<html><head><style>body { color: #222; } .lead { color: rgb(10, 20, 30); } \
             #main p { margin: 10px 0; } @media (max-width: 500px) { .lead { text-align: center; } }</style></head>\
             <body><div id=\"main\"><p class=\"lead\" style=\"font-size: 20px; color: red\">Hi <b>there</b></p></div></body></html>",
        );
        let styled = style_document(dom, 800, 600);
        let p = styled.dom.find_first("p").unwrap();
        let s = styled.styles[p];
        assert_eq!(s.color, Rgba::rgb(255, 0, 0));
        assert_eq!(s.font_size, 20);
        assert_eq!(s.margin[0], Size::Px(10));
        assert_eq!(s.text_align, TextAlign::Left);
        let body = styled.dom.find_first("body").unwrap();
        assert_eq!(styled.styles[body].color, Rgba::rgb(0x22, 0x22, 0x22));
        assert_eq!(styled.styles[body].display, Display::Block);
        let b = styled.dom.find_first("b").unwrap();
        assert!(styled.styles[b].bold);
        // Text nodes inherit their parent's style.
        let text_node = styled.dom.nodes[p].children[0];
        assert_eq!(styled.styles[text_node].color, Rgba::rgb(255, 0, 0));
    }

    #[test]
    fn media_queries_and_custom_properties() {
        let dom = parse_html(
            "<html><head><style>:root { --ink: #123456; } body { color: var(--ink); }\
             @media (max-width: 500px) { body { background-color: #000; } }</style></head><body>x</body></html>",
        );
        let narrow = style_document(dom.clone(), 400, 600);
        let body = narrow.dom.find_first("body").unwrap();
        assert_eq!(narrow.styles[body].color, Rgba::rgb(0x12, 0x34, 0x56));
        assert_eq!(narrow.styles[body].background, Rgba::rgb(0, 0, 0));
        let wide = style_document(dom, 900, 600);
        let body = wide.dom.find_first("body").unwrap();
        assert_eq!(wide.styles[body].background, Rgba::TRANSPARENT);
    }

    #[test]
    fn display_none_and_head_hidden() {
        let styled = style_document(
            parse_html("<html><head><title>x</title></head><body><p hidden>no</p><p>yes</p></body></html>"),
            800,
            600,
        );
        let head = styled.dom.find_first("head").unwrap();
        assert_eq!(styled.styles[head].display, Display::None);
        let hidden = styled.dom.find_first("p").unwrap();
        assert_eq!(styled.styles[hidden].display, Display::None);
    }
}
