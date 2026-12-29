//! "À propos" — system overview and shortcut entry point.

use crate::gfx::canvas::Rect;
use crate::gfx::font::FontId;
use crate::gfx::theme::Theme;
use crate::gfx::widgets::{ButtonStyle, Widget};
use crate::input::{KeyCode, KeyEvent};
use crate::net::{NetPhase, NetStack};
use crate::util::{format_bytes, format_uptime, format_utc_datetime, TextBuf};
use crate::wm::{AppContext, Command, SystemInfo};
use alloc::string::ToString;
use alloc::vec::Vec;

#[derive(Default)]
pub struct AboutApp;

impl AboutApp {
    pub const fn new() -> Self {
        Self
    }

    pub fn view(&self, area: Rect, theme: &Theme, info: &SystemInfo, ticks: u64, net: &NetStack) -> Vec<Widget> {
        let mut out = Vec::new();
        let pad = 24;
        let x = area.x + pad;
        let w = area.w - 2 * pad;

        out.push(Widget::logo(x, area.y + 12, 48));
        out.push(Widget::Label {
            text: "MiniDesignOS".to_string(),
            rect: Rect::new(x + 62, area.y + 14, w - 62, 34),
            font: FontId::Title,
            muted: false,
        });
        out.push(Widget::Label {
            text: "Noyau Rust autonome, interface dessinée à la main".to_string(),
            rect: Rect::new(x + 62, area.y + 48, w - 62, 22),
            font: FontId::Body,
            muted: true,
        });
        out.push(Widget::Separator {
            rect: Rect::new(x, area.y + 86, w, 1),
        });

        let mut mem = TextBuf::<32>::new();
        let uptime = format_uptime(ticks.saturating_sub(info.boot_ticks), &mut mem).to_string();
        let mem_str = format_bytes(info.memory_total, &mut TextBuf::<32>::new()).to_string();
        let mut screen = TextBuf::<48>::new();
        let _ = core::fmt::Write::write_fmt(&mut screen, format_args!("{} × {}", info.width, info.height));

        let net_status = net.status();
        let network = match net_status.phase {
            NetPhase::Online => {
                let mut ip = TextBuf::<20>::new();
                alloc::format!("En ligne · {}", net_status.ip.format(&mut ip))
            }
            NetPhase::Dhcp => "Connexion DHCP…".to_string(),
            NetPhase::Failed => "Indisponible".to_string(),
            NetPhase::Offline => {
                if net_status.present {
                    "Hors ligne".to_string()
                } else {
                    "Aucune carte réseau".to_string()
                }
            }
        };
        let utc_time = match net.current_unix(ticks) {
            Some(unix) => {
                let mut dt = TextBuf::<32>::new();
                alloc::format!("{} UTC", format_utc_datetime(unix, &mut dt))
            }
            None => "Indisponible".to_string(),
        };
        let ntp_row = alloc::format!(
            "{} · {}",
            net.ntp_status().state.label(),
            net.ntp_server()
        );
        let rows = [
            ("Version", info.version.to_string()),
            ("Build", info.build.to_string()),
            ("Architecture", "x86_64 (noyau Rust)".to_string()),
            ("Processeur", info.cpu.to_string()),
            ("Firmware", info.firmware.to_string()),
            ("Mémoire détectée", mem_str),
            ("Écran", screen.as_str().to_string()),
            ("Temps de session", uptime),
            ("Heure UTC", utc_time),
            ("NTP", ntp_row),
            ("Apparence", theme.mode.label().to_string()),
            ("Réseau", network),
        ];
        let mut y = area.y + 98;
        for (k, v) in rows {
            out.push(Widget::Row {
                key: k.to_string(),
                value: v,
                rect: Rect::new(x, y, w, 22),
            });
            y += 24;
        }

        let by = area.bottom() - 52;
        out.extend(crate::wm::button_row(
            &[1, 2],
            &["Réglages & raccourcis", "Fermer"],
            &[ButtonStyle::Primary, ButtonStyle::Secondary],
            Rect::new(x, by, w, 34),
            12,
        ));
        out
    }

    pub fn on_key(&mut self, ev: KeyEvent, ctx: &mut AppContext<'_>) -> Option<Command> {
        if !ev.pressed || ev.alt || ev.ctrl {
            return None;
        }
        match ev.key {
            KeyCode::Enter => match *ctx.focus_index {
                0 => Some(Command::OpenApp(crate::apps::AppKind::Settings)),
                1 => Some(Command::CloseFocused),
                _ => None,
            },
            _ => None,
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::apps::AppKind;

    #[test]
    fn layout_fits_without_button_overlap() {
        let info = SystemInfo::default();
        let theme = Theme::default();
        let r = AppKind::About.default_rect(1280, 720);
        let area = crate::gfx::canvas::Rect::new(r.x + 1, r.y + crate::wm::TITLE_H, r.w - 2, r.h - crate::wm::TITLE_H - 1);
        let view = AboutApp::new().view(area, &theme, &info, 0, &crate::net::NetStack::new());
        let mut row_bottom = 0;
        let mut button_top = i32::MAX;
        for w in &view {
            let wr = w.rect();
            assert!(wr.bottom() <= area.bottom(), "widget overflows content: {:?}", wr);
            if let Widget::Row { .. } = w {
                row_bottom = row_bottom.max(wr.bottom());
            }
            if let Widget::Button { .. } = w {
                button_top = button_top.min(wr.y);
            }
        }
        assert!(row_bottom + 8 <= button_top, "rows end at {row_bottom}, buttons start at {button_top}");
    }
}
