//! Settings — theme, accent, keyboard layout, and keyboard shortcut reference.

use crate::gfx::canvas::Rect;
use crate::gfx::font::FontId;
use crate::gfx::theme::{Accent, Theme, ThemeMode};
use crate::gfx::widgets::{ButtonStyle, Widget};
use crate::input::{KeyCode, KeyEvent, Layout};
use crate::util::{format_bytes, TextBuf};
use crate::wm::{AppContext, Command, SystemInfo};
use alloc::string::ToString;
use alloc::vec::Vec;

#[derive(Default)]
pub struct SettingsApp;

const SHORTCUTS: [(&str, &str); 7] = [
    ("Alt + F1…F4", "Ouvrir une application"),
    ("Alt + Tab", "Changer de fenêtre"),
    ("Alt + Q", "Fermer la fenêtre"),
    ("Alt + Flèches", "Déplacer la fenêtre"),
    ("Alt + M / L", "Thème / Clavier"),
    ("Alt + Espace", "Menu système"),
    ("Tab / Entrée", "Naviguer / Valider"),
];

impl SettingsApp {
    pub const fn new() -> Self {
        Self
    }

    pub fn view(&self, area: Rect, theme: &Theme, info: &SystemInfo, layout: Layout) -> Vec<Widget> {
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
        out.push(Widget::Label { text: "Clavier (sans souris)".to_string(), rect: Rect::new(x, y, w, 20), font: FontId::Small, muted: true });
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
        out.push(Widget::Label {
            text: alloc::format!("{} {} · {} · {}", info.version, info.firmware, sys, info.cpu),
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
            return match ctx.focus_index {
                0 => Some(Command::ToggleTheme), // Sombre
                1 => Some(Command::ToggleTheme), // Clair
                2 => Some(Command::SetAccent(Accent::Blue)),
                3 => Some(Command::SetAccent(Accent::Purple)),
                4 => Some(Command::SetAccent(Accent::Green)),
                5 => Some(Command::SetAccent(Accent::Coral)),
                6 | 7 => Some(Command::ToggleLayout),
                8 => Some(Command::CloseFocused),
                _ => None,
            };
        }
        None
    }
}
