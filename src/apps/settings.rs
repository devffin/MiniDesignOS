//! Settings — theme, accent, keyboard layout, and keyboard shortcut reference.

use crate::gfx::canvas::Rect;
use crate::gfx::font::FontId;
use crate::gfx::theme::{Accent, Theme, ThemeMode};
use crate::gfx::widgets::{ButtonStyle, Widget};
use crate::input::{KeyCode, KeyEvent, Layout};
use crate::net::NetStack;
use crate::util::{format_bytes, TextBuf};
use crate::wm::{AppContext, Command, SystemInfo};
use alloc::string::ToString;
use alloc::vec::Vec;

#[derive(Default)]
pub struct SettingsApp;

const SHORTCUTS: [(&str, &str); 8] = [
    ("Alt + F1…F5", "À propos, Terminal, Calcul, Réglages, Web"),
    ("Alt + Tab / Q", "Changer / fermer une fenêtre"),
    ("Alt + Flèches", "Déplacer la fenêtre"),
    ("Alt + M / L", "Thème / clavier"),
    ("Alt + Espace", "Menu système"),
    ("Alt + Suppr", "Options d'alimentation"),
    ("Souris", "Cliquer, glisser, fenêtres"),
    ("Tab / Entrée", "Naviguer / valider"),
];

impl SettingsApp {
    pub const fn new() -> Self {
        Self
    }

    pub fn view(&self, area: Rect, theme: &Theme, info: &SystemInfo, layout: Layout, net: &NetStack) -> Vec<Widget> {
        let mut out = Vec::new();
        let pad = 20;
        let x = area.x + pad;
        let w = area.w - 2 * pad;
        let mut y = area.y + 12;

        out.push(Widget::Label { text: "Apparence".to_string(), rect: Rect::new(x, y, w, 20), font: FontId::Small, muted: true });
        y += 24;
        out.extend(crate::wm::button_row(
            &[1, 2],
            &[ThemeMode::Dark.label(), ThemeMode::Light.label()],
            &[ButtonStyle::Toggle(theme.mode == ThemeMode::Dark), ButtonStyle::Toggle(theme.mode == ThemeMode::Light)],
            Rect::new(x, y, w, 32), 10,
        ));
        y += 44;

        out.push(Widget::Label { text: "Couleur d’accent".to_string(), rect: Rect::new(x, y, w, 20), font: FontId::Small, muted: true });
        y += 24;
        let mut swatch_styles = Vec::new();
        let mut swatch_labels = Vec::new();
        for a in Accent::ALL {
            swatch_styles.push(ButtonStyle::Swatch(a.color(theme.mode)));
            swatch_labels.push(a.label());
        }
        out.extend(crate::wm::button_row(
            &[3, 4, 5, 6], &swatch_labels, &swatch_styles, Rect::new(x, y, w, 30), 10,
        ));
        y += 44;

        out.push(Widget::Separator { rect: Rect::new(x, y, w, 1) });
        y += 10;
        out.push(Widget::Label { text: "Clavier et souris".to_string(), rect: Rect::new(x, y, w, 20), font: FontId::Small, muted: true });
        y += 24;
        out.extend(crate::wm::button_row(
            &[7, 8],
            &[Layout::Azerty.label(), Layout::Qwerty.label()],
            &[ButtonStyle::Toggle(layout == Layout::Azerty), ButtonStyle::Toggle(layout == Layout::Qwerty)],
            Rect::new(x, y, w, 32), 10,
        ));
        y += 46;

        out.push(Widget::Separator { rect: Rect::new(x, y, w, 1) });
        y += 10;
        out.push(Widget::Label { text: "Raccourcis".to_string(), rect: Rect::new(x, y, w, 20), font: FontId::Small, muted: true });
        y += 22;
        for (key, desc) in SHORTCUTS {
            out.push(Widget::Row {
                key: key.to_string(),
                value: desc.to_string(),
                rect: Rect::new(x, y, w, 19),
            });
            y += 19;
        }

        let sys = format_bytes(info.memory_total, &mut TextBuf::<32>::new()).to_string();
        let net_status = net.status();
        let net_label = match net_status.phase {
            crate::net::NetPhase::Online => {
                let mut ip = TextBuf::<20>::new();
                alloc::format!("en ligne {}", net_status.ip.format(&mut ip))
            }
            other => other.label().to_ascii_lowercase(),
        };
        out.push(Widget::Label {
            text: alloc::format!("{} {} · {} · réseau {}", info.version, info.firmware, sys, net_label),
            rect: Rect::new(x, area.bottom() - 52, w, 18),
            font: FontId::Tiny,
            muted: true,
        });
        out.extend(crate::wm::button_row(
            &[9], &["Fermer"], &[ButtonStyle::Primary],
            Rect::new(x + w - 110, area.bottom() - 34, 110, 28), 0,
        ));
        out
    }

    pub fn on_key(&mut self, ev: KeyEvent, ctx: &mut AppContext<'_>) -> Option<Command> {
        if !ev.pressed || ev.alt || ev.ctrl {
            return None;
        }
        if ev.key == KeyCode::Enter {
            return match *ctx.focus_index {
                // Apply the explicit choice rather than blindly toggling, so
                // activating the already-selected option is a no-op.
                0 if ctx.theme.mode != ThemeMode::Dark => Some(Command::ToggleTheme),
                1 if ctx.theme.mode != ThemeMode::Light => Some(Command::ToggleTheme),
                2 if ctx.theme.accent != Accent::Blue => Some(Command::SetAccent(Accent::Blue)),
                3 if ctx.theme.accent != Accent::Purple => Some(Command::SetAccent(Accent::Purple)),
                4 if ctx.theme.accent != Accent::Green => Some(Command::SetAccent(Accent::Green)),
                5 if ctx.theme.accent != Accent::Coral => Some(Command::SetAccent(Accent::Coral)),
                6 if *ctx.layout != Layout::Azerty => Some(Command::ToggleLayout),
                7 if *ctx.layout != Layout::Qwerty => Some(Command::ToggleLayout),
                8 => Some(Command::CloseFocused),
                _ => None,
            };
        }
        None
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::apps::AppKind;

    #[test]
    fn layout_fits_without_footer_overlap() {
        let info = SystemInfo::default();
        let theme = Theme::default();
        let r = AppKind::Settings.default_rect(1280, 720);
        let area = crate::gfx::canvas::Rect::new(r.x + 1, r.y + crate::wm::TITLE_H, r.w - 2, r.h - crate::wm::TITLE_H - 1);
        let view = SettingsApp::new().view(area, &theme, &info, Layout::Azerty, &NetStack::new());
        let mut row_bottom = 0;
        let mut footer_top = i32::MAX;
        for w in &view {
            let wr = w.rect();
            assert!(wr.bottom() <= area.bottom(), "widget overflows content: {:?}", wr);
            assert!(wr.right() <= area.right(), "widget overflows horizontally: {:?}", wr);
            if let Widget::Row { .. } = w {
                row_bottom = row_bottom.max(wr.bottom());
            }
            if let Widget::Label { font: FontId::Tiny, .. } = w {
                footer_top = footer_top.min(wr.y);
            }
        }
        assert!(row_bottom + 8 <= footer_top, "shortcut rows end at {row_bottom}, footer starts at {footer_top}");
    }
}
