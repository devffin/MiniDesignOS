//! Interactive built-in terminal with French and English commands.

use crate::apps::calculator::eval_expr;
use crate::apps::AppKind;
use crate::gfx::canvas::Rect;
use crate::gfx::font::FontId;
use crate::gfx::theme::{Accent, ThemeMode};
use crate::gfx::widgets::Widget;
use crate::input::{KeyCode, KeyEvent, Layout};
use crate::net::{format_mac, NetStack};
use crate::util::{format_bytes, format_uptime, TextBuf};
use crate::wm::{AppContext, Command};
use alloc::string::{String, ToString};
use alloc::vec::Vec;

const MAX_LINES: usize = 128;
const LINE_H: i32 = 19;

pub struct TerminalApp {
    input: String,
    history: Vec<String>,
    history_idx: Option<usize>,
    lines: Vec<String>,
    scroll: usize,
}

impl TerminalApp {
    pub fn new() -> Self {
        let mut lines = Vec::new();
        lines.push(alloc::format!(
            "MiniDesignOS Terminal {} — noyau Rust maison",
            crate::version()
        ));
        lines.push("Tapez « aide » pour la liste des commandes.".to_string());
        Self {
            input: String::new(),
            history: Vec::new(),
            history_idx: None,
            lines,
            scroll: 0,
        }
    }

    fn push(&mut self, text: &str) {
        for line in text.split('\n') {
            self.lines.push(line.to_string());
        }
        if self.lines.len() > MAX_LINES {
            let excess = self.lines.len() - MAX_LINES;
            self.lines.drain(0..excess);
        }
        self.scroll = 0;
    }

    fn execute(&mut self, raw: &str, ctx: &mut AppContext<'_>) -> Option<Command> {
        let line = raw.trim();
        if line.is_empty() {
            return None;
        }
        self.push(&alloc::format!("> {}", line));
        let mut parts = line.splitn(2, char::is_whitespace);
        let cmd = parts.next().unwrap_or("").to_ascii_lowercase();
        let arg = parts.next().unwrap_or("").trim();

        match cmd.as_str() {
            "aide" | "help" | "?" => {
                self.push(
                    "Commandes : aide, effacer, infos, reseau, web [url], apps,\n\
                     ouvrir <app>, calc <expr>, theme sombre|clair,\n\
                     accent <couleur>, clavier azerty|qwerty, echo <texte>,\n\
                     tempo, quitter, eteindre, redemarrer, veille",
                );
            }
            "effacer" | "clear" | "cls" => self.lines.clear(),
            "infos" | "info" | "sysinfo" => {
                let mut mem = TextBuf::<32>::new();
                let total = format_bytes(ctx.info.memory_total, &mut mem).to_string();
                let mut up = TextBuf::<32>::new();
                let uptime = format_uptime(ctx.ticks.saturating_sub(ctx.info.boot_ticks), &mut up).to_string();
                self.push(&alloc::format!(
                    "MiniDesignOS {} ({})\nCPU : {}\nFirmware : {}\nMémoire : {}\nÉcran : {}×{}\nSession : {}",
                    ctx.info.version, ctx.info.build, ctx.info.cpu, ctx.info.firmware,
                    total, ctx.info.width, ctx.info.height, uptime
                ));
            }
            "apps" => self.push("1 À propos   2 Terminal   3 Calculateur   4 Paramètres   5 Navigateur"),
            "reseau" | "réseau" | "network" | "ip" => {
                let status = ctx.net.status();
                let mut ip = TextBuf::<20>::new();
                let mut gw = TextBuf::<20>::new();
                let mut dns = TextBuf::<20>::new();
                let mut mac = TextBuf::<24>::new();
                let ip_s = status.ip.format(&mut ip).to_string();
                let gw_s = status.gateway.format(&mut gw).to_string();
                let dns_s = status.dns.format(&mut dns).to_string();
                let mac_s = format_mac(status.mac, &mut mac).to_string();
                self.push(&alloc::format!(
                    "Réseau : {} ({})\nIP : {}   Passerelle : {}   DNS : {}\nMAC : {}\nWeb (HTTP/HTTPS) : {}   Trames : {} reçues / {} envoyées",
                    status.phase.label(),
                    if status.present { "carte e1000" } else { "aucune carte" },
                    ip_s,
                    gw_s,
                    dns_s,
                    mac_s,
                    ctx.net.http.state.label(),
                    ctx.net.rx_frames,
                    ctx.net.tx_frames
                ));
            }
            "web" | "navigateur" | "browser" | "http" | "fetch" => {
                if !arg.is_empty() {
                    ctx.net.request(arg, ctx.ticks);
                }
                return Some(Command::OpenApp(AppKind::Browser));
            }
            "ouvrir" | "open" => {
                let kind = match arg.to_ascii_lowercase().as_str() {
                    "apropos" | "à propos" | "about" | "1" => Some(AppKind::About),
                    "terminal" | "shell" | "2" => Some(AppKind::Terminal),
                    "calcul" | "calculateur" | "calc" | "3" => Some(AppKind::Calculator),
                    "reglages" | "réglages" | "parametres" | "paramètres" | "settings" | "4" => Some(AppKind::Settings),
                    "navigateur" | "web" | "browser" | "internet" | "5" => Some(AppKind::Browser),
                    _ => None,
                };
                match kind {
                    Some(k) => return Some(Command::OpenApp(k)),
                    None => self.push("Application inconnue. Essayez : ouvrir navigateur"),
                }
            }
            "calc" => match eval_expr(arg) {
                Some(v) => self.push(&v),
                None => self.push("Expression invalide (ex : calc 12.5 * 4)"),
            },
            "theme" => {
                let want = match arg.to_ascii_lowercase().as_str() {
                    "sombre" | "dark" => Some(ThemeMode::Dark),
                    "clair" | "light" => Some(ThemeMode::Light),
                    _ => None,
                };
                match want {
                    Some(mode) if mode != ctx.theme.mode => return Some(Command::ToggleTheme),
                    Some(_) => self.push("Thème déjà actif"),
                    None => self.push("Usage : theme sombre|clair"),
                }
            }
            "accent" => {
                let color = match arg.to_ascii_lowercase().as_str() {
                    "vermillon" | "corail" | "coral" => Some(Accent::Coral),
                    "encre" | "bleu" | "blue" => Some(Accent::Blue),
                    "prune" | "violet" | "purple" => Some(Accent::Purple),
                    "forêt" | "foret" | "vert" | "émeraude" | "emeraude" | "green" => Some(Accent::Green),
                    _ => None,
                };
                match color {
                    Some(c) if c != ctx.theme.accent => return Some(Command::SetAccent(c)),
                    Some(_) => self.push("Couleur déjà active"),
                    None => self.push("Usage : accent vermillon|encre|prune|forêt"),
                }
            }
            "clavier" | "layout" => {
                let want = match arg.to_ascii_lowercase().as_str() {
                    "azerty" => Some(Layout::Azerty),
                    "qwerty" => Some(Layout::Qwerty),
                    _ => None,
                };
                match want {
                    Some(l) if l != *ctx.layout => return Some(Command::ToggleLayout),
                    Some(_) => self.push("Disposition déjà active"),
                    None => self.push("Usage : clavier azerty|qwerty"),
                }
            }
            "echo" => self.push(arg),
            "tempo" | "uptime" => {
                let mut up = TextBuf::<32>::new();
                self.push(format_uptime(ctx.ticks.saturating_sub(ctx.info.boot_ticks), &mut up));
            }
            "quitter" | "exit" | "fermer" => return Some(Command::CloseFocused),
            "eteindre" | "éteindre" | "shutdown" | "poweroff" => return Some(Command::Shutdown),
            "redemarrer" | "redémarrer" | "reboot" | "restart" => return Some(Command::Restart),
            "veille" | "sleep" => return Some(Command::Sleep),
            _ => self.push(&alloc::format!("Commande inconnue : {}. Tapez « aide ».", cmd)),
        }
        None
    }

    pub fn view(&self, area: Rect, theme: &crate::gfx::theme::Theme, net: &NetStack) -> Vec<Widget> {
        let _ = theme;
        let mut out = Vec::new();
        let pad = 14;
        let input_h = 38;
        let avail_h = (area.h - input_h - 16).max(0);
        let visible = (avail_h / LINE_H).max(1) as usize;
        let start = self.lines.len().saturating_sub(visible + self.scroll);
        let end = (start + visible).min(self.lines.len());

        for (i, line) in self.lines[start..end].iter().enumerate() {
            out.push(Widget::Label {
                text: line.clone(),
                rect: Rect::new(area.x + pad, area.y + 8 + i as i32 * LINE_H, area.w - 2 * pad, LINE_H),
                font: FontId::Small,
                muted: !line.starts_with('>'),
            });
        }

        // Subtle network hint in the top-right corner of the terminal.
        let net_label = alloc::format!(
            "{} · {}",
            if net.status().present { "e1000" } else { "sans NIC" },
            net.status().phase.label()
        );
        let label_w = crate::gfx::font::text_width(&net_label, FontId::Tiny) + 4;
        out.push(Widget::Label {
            text: net_label,
            rect: Rect::new(area.right() - pad - label_w, area.y + 8, label_w, LINE_H),
            font: FontId::Tiny,
            muted: true,
        });

        let prompt = alloc::format!("> {}", self.input);
        out.push(Widget::Field {
            id: 1,
            text: prompt,
            rect: Rect::new(area.x + pad, area.bottom() - input_h - 8, area.w - 2 * pad, input_h),
            placeholder: String::new(),
        });
        out
    }

    pub fn on_key(&mut self, ev: KeyEvent, ctx: &mut AppContext<'_>) -> Option<Command> {
        if !ev.pressed || ev.alt || ev.ctrl {
            return None;
        }
        match ev.key {
            KeyCode::Up => {
                let len = self.history.len();
                if len > 0 {
                    self.history_idx = Some(match self.history_idx {
                        Some(i) => i.saturating_sub(1),
                        None => len - 1,
                    });
                    self.input = self.history[self.history_idx.unwrap()].clone();
                }
                return None;
            }
            KeyCode::Down => {
                if let Some(i) = self.history_idx {
                    if i + 1 < self.history.len() {
                        self.history_idx = Some(i + 1);
                        self.input = self.history[i + 1].clone();
                    } else {
                        self.history_idx = None;
                        self.input.clear();
                    }
                }
                return None;
            }
            KeyCode::PageUp => { self.scroll = (self.scroll + 5).min(MAX_LINES); return None; }
            KeyCode::PageDown => { self.scroll = self.scroll.saturating_sub(5); return None; }
            KeyCode::Backspace => { self.input.pop(); return None; }
            KeyCode::Enter => {
                let cmd = self.input.clone();
                self.input.clear();
                self.history_idx = None;
                if !cmd.trim().is_empty() {
                    if self.history.last() != Some(&cmd) {
                        self.history.push(cmd.clone());
                    }
                }
                return self.execute(&cmd, ctx);
            }
            _ => {}
        }
        if let Some(ch) = ev.typed(*ctx.layout) {
            if self.input.len() < 120 {
                self.input.push(ch);
            }
        }
        None
    }
}

#[cfg(test)]
mod tests {
    use crate::wm::SystemInfo;
    use super::*;

    fn run(cmd: &str) -> (TerminalApp, Vec<String>) {
        let info = SystemInfo::default();
        let mut theme = crate::gfx::theme::Theme::default();
        let mut layout = Layout::Azerty;
        let mut app = TerminalApp::new();
        let mut focus_index = 0usize;
        let mut net = NetStack::new();
        let mut ctx = AppContext { theme: &mut theme, layout: &mut layout, info: &info, ticks: 100, focus_index: &mut focus_index, net: &mut net, log: |_| {} };
        let command = app.execute(cmd, &mut ctx);
        if let Some(c) = command {
            app.push(&alloc::format!("CMD:{:?}", c));
        }
        let lines = app.lines.clone();
        (app, lines)
    }

    #[test]
    fn help_and_calc() {
        let (_, lines) = run("calc 6 * 7");
        assert!(lines.iter().any(|l| l == "42"));
        let (_, lines) = run("aide");
        assert!(lines.iter().any(|l| l.contains("theme")));
    }

    #[test]
    fn commands_return_actions() {
        let (_, lines) = run("ouvrir calcul");
        assert!(lines.iter().any(|l| l.contains("Calculator")));
        let (_, lines) = run("theme sombre");
        assert!(lines.iter().any(|l| l.contains("ToggleTheme")));
        let (_, lines) = run("eteindre");
        assert!(lines.iter().any(|l| l.contains("Shutdown")));
        let (_, lines) = run("redémarrer");
        assert!(lines.iter().any(|l| l.contains("Restart")));
        let (_, lines) = run("veille");
        assert!(lines.iter().any(|l| l.contains("Sleep")));
        let (_, lines) = run("aide");
        assert!(lines.iter().any(|l| l.contains("redemarrer") && l.contains("veille")));
    }
}
