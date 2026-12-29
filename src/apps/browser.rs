//! Navigateur — a small web browser built on the kernel's portable network
//! stack. It accepts `http://` and `https://` URLs (or bare host names),
//! follows simple redirects and renders HTML/CSS with the built-in web engine.
//! Plain-text responses keep the readable typographic column.

use crate::gfx::canvas::Rect;
use crate::gfx::font::FontId;
use crate::gfx::theme::Theme;
use crate::gfx::widgets::{self, ButtonStyle, Widget};
// (Theme is part of the view signature so the reader can follow future tokens.)
use crate::input::{KeyCode, KeyEvent};
use crate::net::http::{parse_url, resolve_href, BlockKind, HttpState};
use crate::net::{NetPhase, NetStack};
use crate::web;
use crate::web::js::JsRuntime;
use crate::wm::{AppContext, Command};
use alloc::format;
use alloc::rc::Rc;
use alloc::string::{String, ToString};
use alloc::vec::Vec;
use core::cell::{Cell, RefCell};

const QUICK_URL: &str = "https://example.com/";
const PAGE_MARGIN: i32 = 16;

struct CachedLayout {
    /// `(page generation, DOM revision, image cache revision, width, height)`.
    key: (u64, u64, u64, i32, i32),
    layout: Rc<web::Layout>,
}

/// Per-document JavaScript state: the shared DOM handle (mutated by scripts)
/// and the runtime that keeps globals and event listeners alive across clicks.
struct PageScripts {
    generation: u64,
    dom: web::DomHandle,
    runtime: JsRuntime,
}

pub struct BrowserApp {
    input: RefCell<String>,
    scroll: Cell<i32>,
    max_scroll: Cell<i32>,
    seen_generation: Cell<u64>,
    layout_cache: RefCell<Option<CachedLayout>>,
    /// Reading viewport in the coordinates passed to `view` (updated on paint).
    reading_rect: Cell<Rect>,
    scripts: RefCell<Option<PageScripts>>,
    /// Serial markers queued from `view` (which has no logging callback) and
    /// flushed on the next key or click event.
    pending_logs: RefCell<Vec<String>>,
}

impl BrowserApp {
    pub fn new() -> Self {
        Self {
            input: RefCell::new(String::new()),
            scroll: Cell::new(0),
            max_scroll: Cell::new(0),
            seen_generation: Cell::new(0),
            layout_cache: RefCell::new(None),
            reading_rect: Cell::new(Rect::new(0, 0, 0, 0)),
            scripts: RefCell::new(None),
            pending_logs: RefCell::new(Vec::new()),
        }
    }

    fn queue_log(&self, line: &str) {
        let mut logs = self.pending_logs.borrow_mut();
        if logs.len() < 24 {
            logs.push(line.to_string());
        }
    }

    fn flush_pending_logs(&self, log: fn(&str)) {
        let logs: Vec<String> = core::mem::take(&mut *self.pending_logs.borrow_mut());
        for line in logs {
            log(&line);
        }
    }

    /// Create the DOM + JS runtime for a freshly loaded HTML page and execute
    /// its inline scripts once. Subsequent frames reuse the same runtime so
    /// variables and event listeners survive between clicks.
    fn ensure_scripts(&self, net: &NetStack, viewport_w: i32, viewport_h: i32) {
        let http = net.display_http();
        let Some(html) = http.page.as_ref().and_then(|p| p.html.as_ref()) else {
            return;
        };
        let current = {
            let st = self.scripts.borrow();
            match st.as_ref() {
                Some(s) => Some(s.generation),
                None => None,
            }
        };
        if current == Some(http.generation) {
            if let Some(s) = self.scripts.borrow_mut().as_mut() {
                s.runtime.set_viewport(viewport_w, viewport_h);
            }
            return;
        }
        let dom = web::DomStore::new(web::dom::parse_html(html));
        let mut runtime = JsRuntime::new(dom.clone(), &http.url);
        runtime.set_viewport(viewport_w, viewport_h);
        let report = runtime.run_document_scripts();
        if report.scripts > 0 {
            self.queue_log("MINIDESIGNOS_JS_READY");
        }
        if report.errors > 0 || !runtime.errors().is_empty() {
            self.queue_log("MINIDESIGNOS_JS_ERROR");
        }
        *self.scripts.borrow_mut() = Some(PageScripts {
            generation: http.generation,
            dom,
            runtime,
        });
    }

    fn layout_for(&self, net: &NetStack, html: &str, generation: u64, w: i32, h: i32) -> Rc<web::Layout> {
        let live = {
            let st = self.scripts.borrow();
            match st.as_ref() {
                Some(s) if s.generation == generation => Some((s.dom.clone(), s.dom.revision())),
                _ => None,
            }
        };
        let images = net.images();
        let image_revision = net.image_revision();
        let base_url = net.display_http().url.as_str();
        let width = w.max(1);
        let height = h.max(1);
        let (key, layout) = match live {
            Some((dom, revision)) => {
                let key = (generation, revision, image_revision, width, height);
                if let Some(cached) = self.layout_cache.borrow().as_ref() {
                    if cached.key == key {
                        return cached.layout.clone();
                    }
                }
                let layout = Rc::new(web::render_dom_with_images(
                    &dom.borrow(),
                    width,
                    height,
                    images,
                    base_url,
                ));
                (key, layout)
            }
            None => {
                let key = (generation, 0, image_revision, width, height);
                if let Some(cached) = self.layout_cache.borrow().as_ref() {
                    if cached.key == key {
                        return cached.layout.clone();
                    }
                }
                let layout = Rc::new(web::render_document_with_images(
                    html,
                    width,
                    height,
                    images,
                    base_url,
                ));
                (key, layout)
            }
        };
        *self.layout_cache.borrow_mut() = Some(CachedLayout {
            key,
            layout: layout.clone(),
        });
        layout
    }

    fn follow_href(&mut self, href: &str, ctx: &mut AppContext<'_>, marker: &str) -> bool {
        let Ok(base) = parse_url(&ctx.net.display_http().url) else {
            return false;
        };
        let Some(target) = resolve_href(&base, href) else {
            return false;
        };
        self.navigate(&target, ctx);
        (ctx.log)(marker);
        true
    }

    /// Follow a pending `location.href = ...` / `window.location` assignment
    /// made by a script. Returns true when navigation started.
    fn flush_pending_navigation(&mut self, ctx: &mut AppContext<'_>) -> bool {
        let displayed_generation = ctx.net.display_http().generation;
        let pending = {
            let mut st = self.scripts.borrow_mut();
            match st.as_mut() {
                Some(s) if s.generation == displayed_generation => {
                    s.runtime.take_pending_navigation()
                }
                _ => None,
            }
        };
        match pending {
            Some(target) => self.follow_href(&target, ctx, "MINIDESIGNOS_JS_NAV"),
            None => false,
        }
    }

    /// Handle a click in content-local coordinates (same origin as `view`).
    /// Dispatches DOM click events to inline handlers / listeners and follows
    /// links unless JavaScript called `preventDefault()`. Returns true when the
    /// click was consumed (handler ran, link followed or navigation started).
    pub fn on_click(&mut self, mx: i32, my: i32, ctx: &mut AppContext<'_>) -> bool {
        self.flush_pending_logs(ctx.log);
        if self.flush_pending_navigation(ctx) {
            return true;
        }
        if ctx.net.display_http().page.as_ref().and_then(|p| p.html.as_ref()).is_none() {
            return false;
        }
        let reading = self.reading_rect.get();
        if reading.w <= 0 || reading.h <= 0 || !reading.contains(mx, my) {
            return false;
        }
        self.ensure_scripts(&ctx.net, reading.w, reading.h);
        let generation = ctx.net.display_http().generation;
        let cached = self.layout_cache.borrow().as_ref().and_then(|c| {
            if c.key.0 == generation {
                Some(c.layout.clone())
            } else {
                None
            }
        });
        let Some(layout) = cached else {
            return false;
        };
        let doc_x = mx - reading.x;
        let doc_y = my - reading.y + self.scroll.get();
        let link_node = web::link_node_at(&layout, doc_x, doc_y);
        let target = link_node.or_else(|| web::element_at(&layout, doc_x, doc_y));
        let mut invoked = 0usize;
        let mut prevented = false;
        let mut had_errors = false;
        let mut pending_nav = None;
        if let Some(target) = target {
            let mut st = self.scripts.borrow_mut();
            if let Some(state) = st.as_mut() {
                if state.generation == generation {
                    let res = state.runtime.dispatch_event(target, "click", doc_x, doc_y);
                    invoked = res.invoked;
                    prevented = res.default_prevented;
                    had_errors = res.errors > 0;
                    pending_nav = state.runtime.take_pending_navigation();
                }
            }
        }
        if invoked > 0 {
            (ctx.log)("MINIDESIGNOS_JS_CLICK");
        }
        if had_errors {
            (ctx.log)("MINIDESIGNOS_JS_ERROR");
        }
        if prevented {
            (ctx.log)("MINIDESIGNOS_JS_PREVENT");
        }
        if let Some(target_url) = pending_nav {
            if self.follow_href(&target_url, ctx, "MINIDESIGNOS_JS_NAV") {
                return true;
            }
        }
        if prevented {
            return true;
        }
        if let Some(href) = web::link_at(&layout, doc_x, doc_y) {
            let href = href.to_string();
            if self.follow_href(&href, ctx, "MINIDESIGNOS_WEB_LINK") {
                return true;
            }
        }
        invoked > 0
    }

    fn navigate(&mut self, url: &str, ctx: &mut AppContext<'_>) {
        ctx.net.request(url, ctx.ticks);
        *self.input.borrow_mut() = url.trim().to_string();
        self.scroll.set(0);
        self.seen_generation.set(ctx.net.display_http().generation);
        // A new request always starts at the top of the reader.
        self.max_scroll.set(0);
    }

    fn scroll_by(&self, delta: i32) {
        let max = self.max_scroll.get();
        let next = (self.scroll.get() + delta).clamp(0, max.max(0));
        self.scroll.set(next);
    }

    fn online_prefix(net: &NetStack) -> String {
        let status = net.status();
        match status.phase {
            NetPhase::Online => {
                let mut ip = crate::util::TextBuf::<20>::new();
                format!("En ligne · {}", status.ip.format(&mut ip))
            }
            NetPhase::Dhcp => "Connexion · configuration DHCP…".to_string(),
            NetPhase::Failed => "Réseau indisponible".to_string(),
            NetPhase::Offline => {
                if status.present {
                    "Hors ligne".to_string()
                } else {
                    "Hors ligne · aucune carte réseau".to_string()
                }
            }
        }
    }

    pub fn view(&self, area: Rect, _theme: &Theme, net: &NetStack) -> Vec<Widget> {
        let mut out = Vec::new();
        let pad = PAGE_MARGIN;
        let x = area.x + pad;
        let w = area.w - 2 * pad;
        let top = area.y + 12;
        let field_h = 34;
        let go_w = 78;
        let gap = 8;

        // While image assets are fetched in the background, `display_http()`
        // keeps showing the page session instead of the asset request.
        let http = net.display_http();
        // A request started elsewhere (Terminal `web`, `nettest=`, another
        // window) bumps the generation: reset the reader and mirror the URL.
        if http.generation != self.seen_generation.get() {
            self.seen_generation.set(http.generation);
            self.scroll.set(0);
            self.max_scroll.set(0);
            if !http.url.is_empty() {
                *self.input.borrow_mut() = http.url.clone();
            }
        }

        out.push(Widget::Field {
            id: 1,
            text: self.input.borrow().clone(),
            rect: Rect::new(x, top, w - go_w - gap, field_h),
            placeholder: "https://exemple.fr".to_string(),
        });
        out.push(Widget::Button {
            id: 2,
            label: "Aller".to_string(),
            rect: Rect::new(x + w - go_w, top, go_w, field_h),
            style: ButtonStyle::Primary,
        });

        // Status / toolbar row.
        let row_y = top + field_h + 10;
        let row_h = 26;
        let scroll_btn_w = 58;
        let up_rect = Rect::new(x + w - scroll_btn_w * 2 - 6, row_y, scroll_btn_w, row_h);
        let down_rect = Rect::new(x + w - scroll_btn_w, row_y, scroll_btn_w, row_h);
        out.push(Widget::Button {
            id: 3,
            label: "↑ Haut".to_string(),
            rect: up_rect,
            style: ButtonStyle::Secondary,
        });
        out.push(Widget::Button {
            id: 4,
            label: "↓ Bas".to_string(),
            rect: down_rect,
            style: ButtonStyle::Secondary,
        });

        let mut status_text = Self::online_prefix(net);
        let pending_images = net.images_pending();
        if pending_images > 0 {
            status_text = format!("{} · {} image(s)…", status_text, pending_images);
        }
        let status_rect = Rect::new(x, row_y, w - scroll_btn_w * 2 - 18, row_h);
        if http.state == HttpState::Failed || net.status().phase == NetPhase::Failed {
            out.push(Widget::Accent {
                text: status_text,
                rect: status_rect,
                font: FontId::Small,
            });
        } else {
            out.push(Widget::Label {
                text: status_text,
                rect: status_rect,
                font: FontId::Small,
                muted: true,
            });
        }

        let sep_y = row_y + row_h + 10;
        out.push(Widget::Separator {
            rect: Rect::new(x, sep_y, w, 1),
        });

        let reading = Rect::new(x, sep_y + 12, w, (area.bottom() - 8 - (sep_y + 12)).max(40));
        self.reading_rect.set(reading);

        let mut y = reading.y - self.scroll.get();
        let mut total_h = 0i32;

        let push_wrapped = |out: &mut Vec<Widget>,
                                y: &mut i32,
                                total_h: &mut i32,
                                text: String,
                                font: FontId,
                                muted: bool,
                                line_height: i32,
                                gap_after: i32| {
            let h = widgets::wrapped_height(&text, font, reading.w, line_height);
            let rect = Rect::new(reading.x, *y, reading.w, h);
            out.push(Widget::Wrapped {
                text,
                rect,
                font,
                muted,
                line_height,
                clip: reading,
            });
            *y += h + gap_after;
            *total_h += h + gap_after;
        };

        if let Some(page) = &http.page {
            if let Some(html) = &page.html {
                // Real HTML/CSS rendering: run inline scripts once, then lay
                // out the live DOM for the current reading viewport.
                self.ensure_scripts(net, reading.w, reading.h);
                let layout = self.layout_for(net, html, http.generation, reading.w, reading.h);
                let max_scroll = (layout.height - reading.h).max(0);
                let scroll = self.scroll.get().clamp(0, max_scroll);
                self.scroll.set(scroll);
                self.max_scroll.set(max_scroll);
                total_h = layout.height;
                out.push(Widget::WebPage {
                    layout,
                    viewport: reading,
                    scroll,
                });
            } else {
                if !page.title.is_empty() {
                    push_wrapped(
                        &mut out,
                        &mut y,
                        &mut total_h,
                        page.title.clone(),
                        FontId::Title,
                        false,
                        32,
                        8,
                    );
                } else if !http.host.is_empty() {
                    push_wrapped(
                        &mut out,
                        &mut y,
                        &mut total_h,
                        http.host.clone(),
                        FontId::Title,
                        false,
                        32,
                        8,
                    );
                }
                push_wrapped(
                    &mut out,
                    &mut y,
                    &mut total_h,
                    format!(
                        "{} · {} octets reçus{}{}",
                        http.url,
                        http.received,
                        if http.truncated_body { " · tronqué" } else { "" },
                        match &http.tls_summary {
                            Some(summary) => format!(" · {}", summary),
                            None => String::new(),
                        }
                    ),
                    FontId::Tiny,
                    true,
                    18,
                    14,
                );
                for block in &page.blocks {
                    let (font, muted, line_h, gap_after, text) = match block.kind {
                        BlockKind::Heading => (FontId::Title, false, 30, 8, block.text.clone()),
                        BlockKind::Paragraph => (FontId::Body, false, 23, 13, block.text.clone()),
                        BlockKind::Bullet => (FontId::Body, false, 23, 6, block.text.clone()),
                        BlockKind::Quote => (FontId::Body, true, 23, 13, block.text.clone()),
                        BlockKind::Code => (FontId::Small, false, 18, 12, block.text.clone()),
                    };
                    push_wrapped(&mut out, &mut y, &mut total_h, text, font, muted, line_h, gap_after);
                }
                if page.blocks.is_empty() {
                    push_wrapped(
                        &mut out,
                        &mut y,
                        &mut total_h,
                        "Cette page ne contient aucun texte lisible.".to_string(),
                        FontId::Body,
                        true,
                        23,
                        12,
                    );
                }
            }
        } else if http.is_busy() {
            let heading = match http.state {
                HttpState::Resolving => "Résolution du nom…",
                HttpState::Connecting => "Connexion au serveur…",
                HttpState::Securing => "Négociation TLS…",
                _ => "Lecture de la réponse…",
            };
            push_wrapped(
                &mut out,
                &mut y,
                &mut total_h,
                heading.to_string(),
                FontId::Title,
                false,
                32,
                8,
            );
            let detail = if !http.url.is_empty() {
                format!("{} · {} octets reçus", http.url, http.received)
            } else {
                http.state.label().to_string()
            };
            push_wrapped(&mut out, &mut y, &mut total_h, detail, FontId::Body, true, 22, 12);
        } else if http.state == HttpState::Failed {
            push_wrapped(
                &mut out,
                &mut y,
                &mut total_h,
                "Impossible de charger la page".to_string(),
                FontId::Title,
                false,
                32,
                8,
            );
            if !http.url.is_empty() {
                push_wrapped(
                    &mut out,
                    &mut y,
                    &mut total_h,
                    http.url.clone(),
                    FontId::Small,
                    true,
                    19,
                    8,
                );
            }
            let msg = http
                .error
                .clone()
                .unwrap_or_else(|| "Erreur inconnue".to_string());
            out.push(Widget::Wrapped {
                text: msg,
                rect: Rect::new(reading.x, y, reading.w, 24),
                font: FontId::Body,
                muted: false,
                line_height: 23,
                clip: reading,
            });
            y += 23 + 14;
            total_h += 23 + 14;
            // Quick example link as a focusable button near the error text.
            let quick_y = y;
            out.push(Widget::Button {
                id: 5,
                label: QUICK_URL.to_string(),
                rect: Rect::new(reading.x, quick_y, 220.min(reading.w), 30),
                style: ButtonStyle::Secondary,
            });
            total_h += 30 + 12;
        } else {
            // Idle: editorial welcome + quick link.
            push_wrapped(
                &mut out,
                &mut y,
                &mut total_h,
                "Lecteur web".to_string(),
                FontId::Title,
                false,
                32,
                8,
            );
            push_wrapped(
                &mut out,
                &mut y,
                &mut total_h,
                "Saisissez une adresse HTTP ou HTTPS puis validez avec Entrée ou « Aller ». MiniDesignOS rend les pages HTML, CSS et JavaScript : titres, cartes, colonnes, tableaux, liens cliquables et scripts intégrés.".to_string(),
                FontId::Body,
                false,
                23,
                12,
            );
            push_wrapped(
                &mut out,
                &mut y,
                &mut total_h,
                "HTTPS : TLS 1.3 · TLS 1.2 · RSA · X25519 · certificats vérifiés. JavaScript intégré : DOM, événements, fonctions, boucles, JSON et Math ; sans minuterie, fetch, modules ni scripts externes. Images prises en charge : PNG, JPEG, GIF, BMP, ICO, MDI et data URI ; les autres formats restent en légende.".to_string(),
                FontId::Small,
                true,
                19,
                16,
            );
            out.push(Widget::Button {
                id: 5,
                label: QUICK_URL.to_string(),
                rect: Rect::new(reading.x, y, 220.min(reading.w), 30),
                style: ButtonStyle::Secondary,
            });
            total_h += 30;
        }

        let max_scroll = (total_h - reading.h).max(0);
        self.max_scroll.set(max_scroll);
        let scroll = self.scroll.get().clamp(0, max_scroll);
        if scroll != self.scroll.get() {
            self.scroll.set(scroll);
        }
        out
    }

    pub fn on_key(&mut self, ev: KeyEvent, ctx: &mut AppContext<'_>) -> Option<Command> {
        self.flush_pending_logs(ctx.log);
        if !ev.pressed || ev.alt || ev.ctrl {
            return None;
        }
        if self.flush_pending_navigation(ctx) {
            return None;
        }
        match ev.key {
            KeyCode::Backspace => {
                if *ctx.focus_index == 0 {
                    self.input.borrow_mut().pop();
                }
                return None;
            }
            KeyCode::PageUp => {
                self.scroll_by(-140);
                return None;
            }
            KeyCode::PageDown => {
                self.scroll_by(140);
                return None;
            }
            KeyCode::Home => {
                self.scroll.set(0);
                return None;
            }
            KeyCode::End => {
                self.scroll.set(self.max_scroll.get());
                return None;
            }
            KeyCode::Enter => {
                match *ctx.focus_index {
                    0 | 1 => {
                        let url = self.input.borrow().clone();
                        self.navigate(&url, ctx);
                    }
                    2 => self.scroll_by(-140),
                    3 => self.scroll_by(140),
                    4 => {
                        *self.input.borrow_mut() = QUICK_URL.to_string();
                        self.navigate(QUICK_URL, ctx);
                    }
                    _ => {}
                }
                return None;
            }
            _ => {}
        }
        if *ctx.focus_index == 0 {
            if let Some(ch) = ev.typed(*ctx.layout) {
                let mut input = self.input.borrow_mut();
                if input.len() < 220 && !ch.is_control() {
                    input.push(ch);
                }
            }
        }
        None
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::gfx::canvas::Rect;
    use crate::gfx::theme::Theme;
    use crate::input::Layout;
    use crate::net::NetStack;
    use crate::wm::SystemInfo;

    #[test]
    fn offline_browser_has_field_and_status() {
        let theme = Theme::default();
        let net = NetStack::new();
        let area = Rect::new(0, 0, 600, 400);
        let view = BrowserApp::new().view(area, &theme, &net);
        assert!(view.iter().any(|w| matches!(w, Widget::Field { id: 1, .. })));
        assert!(view.iter().any(|w| matches!(w, Widget::Wrapped { text, .. } if text == "Lecteur web")));
    }

    #[test]
    fn view_mirrors_url_started_elsewhere() {
        let theme = Theme::default();
        let mut net = NetStack::new();
        net.request("http://example.com/page", 0);
        let view = BrowserApp::new().view(Rect::new(0, 0, 600, 400), &theme, &net);
        assert!(view.iter().any(|w| matches!(w, Widget::Field { id: 1, text, .. } if text == "http://example.com/page")));
    }

    #[test]
    fn typing_and_enter_requests_url() {
        let info = SystemInfo::default();
        let mut theme = Theme::default();
        let mut layout = Layout::Qwerty;
        let mut net = NetStack::new();
        let mut focus = 0usize;
        let mut ctx = AppContext {
            theme: &mut theme,
            layout: &mut layout,
            info: &info,
            ticks: 100,
            focus_index: &mut focus,
            net: &mut net,
            log: |_| {},
        };
        let mut app = BrowserApp::new();
        *app.input.borrow_mut() = "http://10.0.2.2:8000/".to_string();
        let ev = KeyEvent { key: KeyCode::Enter, alt: false, ctrl: false, shift: false, altgr: false, pressed: true };
        app.on_key(ev, &mut ctx);
        assert_eq!(net.http.generation, 1);
        assert_eq!(net.http.state, HttpState::Failed); // offline stack
        assert!(net.http.error.is_some());
    }

    fn loaded_html_page(mut net: NetStack, html: &str, url: &str) -> NetStack {
        net.http.generation = 1;
        net.http.url = url.to_string();
        net.http.state = HttpState::Done;
        net.http.page = Some(crate::net::http::parse_html_document(html));
        net
    }

    #[test]
    fn html_page_renders_as_web_widget_and_is_cached() {
        let theme = Theme::default();
        let html = "<html><head><style>body{margin:0;background:#f0f0f2}.card{width:300px;margin:20px auto;padding:16px;background:#fdfdff;border-radius:8px}</style></head>\
                    <body><div class=\"card\"><h1>Bonjour</h1><p>Un <a href=\"/suite\">lien</a> ici.</p></div></body></html>";
        let net = loaded_html_page(NetStack::new(), html, "https://example.com/");
        let app = BrowserApp::new();
        let area = Rect::new(0, 0, 700, 500);
        let view = app.view(area, &theme, &net);
        let (layout, viewport) = view
            .iter()
            .find_map(|w| match w {
                Widget::WebPage { layout, viewport, .. } => Some((layout.clone(), *viewport)),
                _ => None,
            })
            .expect("web page widget");
        assert!(layout.height > 50);
        assert!(!layout.links.is_empty());
        // No legacy reader text for HTML pages.
        assert!(!view.iter().any(|w| matches!(w, Widget::Wrapped { .. })));
        // A second view with the same geometry and generation reuses the Rc.
        let view2 = app.view(area, &theme, &net);
        let layout2 = view2
            .iter()
            .find_map(|w| match w {
                Widget::WebPage { layout, .. } => Some(layout.clone()),
                _ => None,
            })
            .unwrap();
        assert!(Rc::ptr_eq(&layout, &layout2));
        // A viewport width change triggers a fresh responsive layout.
        app.view(Rect::new(0, 0, 520, 500), &theme, &net);
        let layout3 = app
            .layout_cache
            .borrow()
            .as_ref()
            .map(|c| c.layout.clone())
            .unwrap();
        assert!(!Rc::ptr_eq(&layout, &layout3));
        // Link region maps to content-local coordinates (use the layout that
        // matches the current reading viewport after the resize above).
        let _ = viewport;
        let link = layout3.links[0].rect;
        let reading = app.reading_rect.get();
        let mx = reading.x + link.x + 2;
        let my = reading.y + link.y + 2;
        let info = SystemInfo::default();
        let mut theme2 = Theme::default();
        let mut input_layout = Layout::Qwerty;
        let mut focus = 0usize;
        let mut net_mut = net;
        let mut ctx = AppContext {
            theme: &mut theme2,
            layout: &mut input_layout,
            info: &info,
            ticks: 42,
            focus_index: &mut focus,
            net: &mut net_mut,
            log: |_| {},
        };
        let mut app = app;
        assert!(app.on_click(mx, my, &mut ctx));
        assert_eq!(net_mut.http.generation, 2);
        assert_eq!(net_mut.http.url, "https://example.com/suite");
        assert!(app.input.borrow().ends_with("/suite"));
    }

    #[test]
    fn plain_text_page_keeps_legacy_reader_column() {
        let theme = Theme::default();
        let mut net = NetStack::new();
        net.http.generation = 1;
        net.http.url = "http://example.com/notes.txt".to_string();
        net.http.state = HttpState::Done;
        net.http.page = Some(crate::net::http::parse_page(b"Bonjour\n\nMonde", "text/plain", false));
        let view = BrowserApp::new().view(Rect::new(0, 0, 700, 500), &theme, &net);
        assert!(!view.iter().any(|w| matches!(w, Widget::WebPage { .. })));
        assert!(view.iter().any(|w| matches!(w, Widget::Wrapped { text, .. } if text == "Bonjour")));
    }

    fn page_text(view: &[Widget]) -> String {
        let mut out = String::new();
        for w in view {
            if let Widget::WebPage { layout, .. } = w {
                for b in &layout.boxes {
                    if let web::PaintKind::Text { text, .. } = &b.kind {
                        out.push_str(text);
                        out.push(' ');
                    }
                }
            }
        }
        out
    }

    fn node_id(app: &BrowserApp, id: &str) -> crate::web::dom::NodeId {
        let st = app.scripts.borrow();
        let dom = st.as_ref().expect("scripts initialized").dom.clone();
        let found = dom.borrow().get_element_by_id(id);
        found.expect("element exists")
    }

    fn node_click_point(app: &BrowserApp, node: crate::web::dom::NodeId) -> (i32, i32) {
        let layout = app
            .layout_cache
            .borrow()
            .as_ref()
            .expect("layout cached")
            .layout
            .clone();
        let rect = layout
            .boxes
            .iter()
            .find(|b| b.node == node && matches!(b.kind, web::PaintKind::Box))
            .map(|b| b.rect)
            .or_else(|| layout.links.iter().find(|l| l.node == node).map(|l| l.rect))
            .or_else(|| layout.boxes.iter().find(|b| b.node == node).map(|b| b.rect))
            .expect("node has geometry");
        let reading = app.reading_rect.get();
        (
            reading.x + rect.x + (rect.w / 2).max(1),
            reading.y + rect.y + rect.h / 2 - app.scroll.get(),
        )
    }

    fn ctx_for<'a>(
        theme: &'a mut Theme,
        layout: &'a mut Layout,
        info: &'a SystemInfo,
        focus: &'a mut usize,
        net: &'a mut NetStack,
        ticks: u64,
    ) -> AppContext<'a> {
        AppContext {
            theme,
            layout,
            info,
            ticks,
            focus_index: focus,
            net,
            log: |_| {},
        }
    }

    #[test]
    fn javascript_click_mutates_dom_and_rerenders() {
        let theme = Theme::default();
        let html = r##"<html><head><style>#count{color:#111}</style></head><body>
            <div id="count">0</div>
            <button id="inc">+</button>
            <script>
              var n = 0;
              document.getElementById("inc").addEventListener("click", function () {
                n++;
                var c = document.getElementById("count");
                c.textContent = "Clicks: " + n;
                c.style.color = "#ff0000";
              });
            </script>
            </body></html>"##;
        let net = loaded_html_page(NetStack::new(), html, "https://example.com/");
        let mut app = BrowserApp::new();
        let area = Rect::new(0, 0, 700, 500);
        let view = app.view(area, &theme, &net);
        assert!(page_text(&view).contains("0"));
        assert!(!page_text(&view).contains("Clicks"));
        let btn = node_id(&app, "inc");
        let (mx, my) = node_click_point(&app, btn);
        let info = SystemInfo::default();
        let mut theme2 = Theme::default();
        let mut input_layout = Layout::Qwerty;
        let mut focus = 0usize;
        let mut net_mut = net;
        {
            let mut ctx = ctx_for(&mut theme2, &mut input_layout, &info, &mut focus, &mut net_mut, 5);
            assert!(app.on_click(mx, my, &mut ctx));
        }
        assert_eq!(net_mut.http.generation, 1, "listener must not reload the page");
        // The DOM mutation bumps the revision so the next view rebuilds the layout.
        let view2 = app.view(area, &theme, &net_mut);
        let text = page_text(&view2);
        assert!(text.contains("Clicks:") && text.contains('1'), "text: {}", text);
        // Second click sees the same JS closure state.
        let (mx, my) = node_click_point(&app, btn);
        {
            let mut ctx = ctx_for(&mut theme2, &mut input_layout, &info, &mut focus, &mut net_mut, 5);
            assert!(app.on_click(mx, my, &mut ctx));
        }
        let view3 = app.view(area, &theme, &net_mut);
        assert!(page_text(&view3).contains('2'));
    }

    #[test]
    fn javascript_prevent_default_and_location_navigation() {
        let theme = Theme::default();
        let html = r#"<html><body>
            <p><a id="blocked" href="/blocked" onclick="return false;">Blocked</a></p>
            <p><a id="jsnav" href="/fallback">JS nav</a></p>
            <script>
              document.getElementById("jsnav").addEventListener("click", function (e) {
                location.href = "/via-js";
              });
            </script>
            </body></html>"#;
        let net = loaded_html_page(NetStack::new(), html, "https://example.com/page");
        let mut app = BrowserApp::new();
        let area = Rect::new(0, 0, 700, 500);
        app.view(area, &theme, &net);
        let info = SystemInfo::default();
        let mut theme2 = Theme::default();
        let mut input_layout = Layout::Qwerty;
        let mut focus = 0usize;
        let mut net_mut = net;

        let blocked = node_id(&app, "blocked");
        let (mx, my) = node_click_point(&app, blocked);
        {
            let mut ctx = ctx_for(&mut theme2, &mut input_layout, &info, &mut focus, &mut net_mut, 5);
            assert!(app.on_click(mx, my, &mut ctx));
        }
        assert_eq!(net_mut.http.generation, 1);
        assert_eq!(net_mut.http.url, "https://example.com/page");

        let jsnav = node_id(&app, "jsnav");
        let (mx, my) = node_click_point(&app, jsnav);
        {
            let mut ctx = ctx_for(&mut theme2, &mut input_layout, &info, &mut focus, &mut net_mut, 5);
            assert!(app.on_click(mx, my, &mut ctx));
        }
        assert_eq!(net_mut.http.generation, 2);
        assert_eq!(net_mut.http.url, "https://example.com/via-js");
        assert_eq!(*app.input.borrow(), "https://example.com/via-js");
    }

    #[test]
    fn javascript_errors_and_runaway_loops_are_contained() {
        let theme = Theme::default();
        let html = "<html><body><p>Avant</p><script>while (true) { }</script><p>Apres</p></body></html>";
        let net = loaded_html_page(NetStack::new(), html, "https://example.com/");
        let app = BrowserApp::new();
        let view = app.view(Rect::new(0, 0, 700, 500), &theme, &net);
        assert!(view.iter().any(|w| matches!(w, Widget::WebPage { .. })));
        let text = page_text(&view);
        assert!(text.contains("Avant") && text.contains("Apres"), "text: {}", text);
        let logs = app.pending_logs.borrow();
        assert!(logs.iter().any(|l| l == "MINIDESIGNOS_JS_ERROR"));
        assert!(logs.iter().any(|l| l == "MINIDESIGNOS_JS_READY"));
    }

    #[test]
    fn javascript_location_at_load_navigates_on_next_key() {
        let theme = Theme::default();
        let html = r#"<html><body><script>location.href = "page2.html";</script><p>Loading</p></body></html>"#;
        let net = loaded_html_page(NetStack::new(), html, "https://example.com/dir/demo.html");
        let mut app = BrowserApp::new();
        app.view(Rect::new(0, 0, 700, 500), &theme, &net);
        let info = SystemInfo::default();
        let mut theme2 = Theme::default();
        let mut input_layout = Layout::Qwerty;
        let mut focus = 1usize;
        let mut net_mut = net;
        let mut ctx = ctx_for(&mut theme2, &mut input_layout, &info, &mut focus, &mut net_mut, 5);
        let ev = KeyEvent {
            key: KeyCode::PageDown,
            alt: false,
            ctrl: false,
            shift: false,
            altgr: false,
            pressed: true,
        };
        app.on_key(ev, &mut ctx);
        assert_eq!(net_mut.http.generation, 2);
        assert_eq!(net_mut.http.url, "https://example.com/dir/page2.html");
        assert!(!app.scripts.borrow().as_ref().map(|s| s.runtime.has_pending_navigation()).unwrap_or(false));
    }

    #[test]
    fn decoded_images_rebuild_cached_layout_and_render_as_images() {
        let theme = Theme::default();
        let html = "<html><head><style>body{margin:0}</style></head><body><img src=\"assets/pic.png\" alt=\"Photo\"></body></html>";
        let mut net = loaded_html_page(NetStack::new(), html, "https://example.com/dir/page.html");
        let app = BrowserApp::new();
        let area = Rect::new(0, 0, 700, 500);

        // Before the asset arrives the image is the alt placeholder card.
        let view = app.view(area, &theme, &net);
        let layout = view
            .iter()
            .find_map(|w| match w {
                Widget::WebPage { layout, .. } => Some(layout.clone()),
                _ => None,
            })
            .expect("web page widget");
        assert!(layout.boxes.iter().any(|b| matches!(b.kind, web::PaintKind::Placeholder { .. })));
        assert!(!layout.boxes.iter().any(|b| matches!(b.kind, web::PaintKind::Image { .. })));

        // A cached image bumps the revision and replaces the placeholder on
        // the very next view without changing the page generation.
        let pixels = alloc::vec![200u8; 24 * 12 * 4];
        net.test_store_image(
            "https://example.com/dir/assets/pic.png",
            crate::image::Image::new(24, 12, pixels).unwrap(),
        );
        let view2 = app.view(area, &theme, &net);
        let layout2 = view2
            .iter()
            .find_map(|w| match w {
                Widget::WebPage { layout, .. } => Some(layout.clone()),
                _ => None,
            })
            .unwrap();
        assert!(!Rc::ptr_eq(&layout, &layout2), "image arrival must invalidate the layout");
        let img = layout2
            .boxes
            .iter()
            .find(|b| matches!(b.kind, web::PaintKind::Image { .. }))
            .expect("decoded image box");
        assert_eq!((img.rect.w, img.rect.h), (24, 12));
        assert!(!layout2
            .boxes
            .iter()
            .any(|b| matches!(b.kind, web::PaintKind::Placeholder { .. })));

        // Same revision + geometry reuses the cached Rc.
        let view3 = app.view(area, &theme, &net);
        let layout3 = view3
            .iter()
            .find_map(|w| match w {
                Widget::WebPage { layout, .. } => Some(layout.clone()),
                _ => None,
            })
            .unwrap();
        assert!(Rc::ptr_eq(&layout2, &layout3));
    }

    #[test]
    fn click_outside_link_does_not_navigate() {
        let theme = Theme::default();
        let net = loaded_html_page(
            NetStack::new(),
            "<html><body><p>Texte <a href=\"/x\">lien</a></p></body></html>",
            "https://example.com/page",
        );
        let mut app = BrowserApp::new();
        app.view(Rect::new(0, 0, 700, 500), &theme, &net);
        let reading = app.reading_rect.get();
        let info = SystemInfo::default();
        let mut theme2 = Theme::default();
        let mut input_layout = Layout::Qwerty;
        let mut focus = 0usize;
        let mut net_mut = net;
        let mut ctx = AppContext {
            theme: &mut theme2,
            layout: &mut input_layout,
            info: &info,
            ticks: 42,
            focus_index: &mut focus,
            net: &mut net_mut,
            log: |_| {},
        };
        assert!(!app.on_click(reading.x + 2, reading.y + 2, &mut ctx));
        assert_eq!(net_mut.http.generation, 1);
    }
}
