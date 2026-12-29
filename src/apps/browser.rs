//! Navigateur — a small web reader built on the kernel's portable network
//! stack. It accepts `http://` and `https://` URLs (or bare host names),
//! follows simple redirects and renders HTML as a readable typographic column.

use crate::gfx::canvas::Rect;
use crate::gfx::font::FontId;
use crate::gfx::theme::Theme;
use crate::gfx::widgets::{self, ButtonStyle, Widget};
// (Theme is part of the view signature so the reader can follow future tokens.)
use crate::input::{KeyCode, KeyEvent};
use crate::net::http::{BlockKind, HttpState};
use crate::net::{NetPhase, NetStack};
use crate::wm::{AppContext, Command};
use alloc::format;
use alloc::string::{String, ToString};
use alloc::vec::Vec;
use core::cell::{Cell, RefCell};

const QUICK_URL: &str = "https://example.com/";
const PAGE_MARGIN: i32 = 16;

pub struct BrowserApp {
    input: RefCell<String>,
    scroll: Cell<i32>,
    max_scroll: Cell<i32>,
    seen_generation: Cell<u64>,
}

impl BrowserApp {
    pub fn new() -> Self {
        Self {
            input: RefCell::new(String::new()),
            scroll: Cell::new(0),
            max_scroll: Cell::new(0),
            seen_generation: Cell::new(0),
        }
    }

    fn navigate(&mut self, url: &str, ctx: &mut AppContext<'_>) {
        ctx.net.request(url, ctx.ticks);
        *self.input.borrow_mut() = url.trim().to_string();
        self.scroll.set(0);
        self.seen_generation.set(ctx.net.http.generation);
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

        let http = &net.http;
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

        let status_text = Self::online_prefix(net);
        let status_rect = Rect::new(x, row_y, w - scroll_btn_w * 2 - 18, row_h);
        if net.http.state == HttpState::Failed || net.status().phase == NetPhase::Failed {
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
                "Saisissez une adresse HTTP ou HTTPS puis validez avec Entrée ou « Aller ». MiniDesignOS affiche les pages en texte lisible : titres, paragraphes, listes et citations.".to_string(),
                FontId::Body,
                false,
                23,
                12,
            );
            push_wrapped(
                &mut out,
                &mut y,
                &mut total_h,
                "HTTPS : TLS 1.3 · TLS 1.2 · RSA · X25519 · certificats vérifiés. JavaScript et CSS ne sont pas pris en charge.".to_string(),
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
        if !ev.pressed || ev.alt || ev.ctrl {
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
}
