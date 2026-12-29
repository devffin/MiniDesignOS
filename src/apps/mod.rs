//! Built-in applications for MiniDesignOS v0.1.

pub mod about;
pub mod calculator;
pub mod settings;
pub mod terminal;

use crate::gfx::canvas::Rect;
use crate::gfx::widgets::Widget;
use crate::input::{KeyEvent, Layout};
use crate::wm::{AppContext, Command, SystemInfo};

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum AppKind {
    About,
    Terminal,
    Calculator,
    Settings,
}

impl AppKind {
    pub const ALL: [AppKind; 4] = [Self::About, Self::Terminal, Self::Calculator, Self::Settings];

    pub const fn title(self) -> &'static str {
        match self {
            Self::About => "À propos de MiniDesignOS",
            Self::Terminal => "Terminal",
            Self::Calculator => "Calculateur",
            Self::Settings => "Paramètres",
        }
    }

    pub const fn short_title(self) -> &'static str {
        match self {
            Self::About => "À propos",
            Self::Terminal => "Terminal",
            Self::Calculator => "Calculateur",
            Self::Settings => "Paramètres",
        }
    }

    pub fn default_rect(self, screen_w: i32, screen_h: i32) -> Rect {
        match self {
            Self::About => centered(screen_w, screen_h, 560, 450),
            Self::Terminal => { let r = centered(screen_w, screen_h, 680, 420); Rect::new(r.x+48, r.y+24, r.w, r.h) },
            Self::Calculator => { let r = centered(screen_w, screen_h, 320, 430); Rect::new(r.x-60, r.y-10, r.w, r.h) },
            Self::Settings => { let r = centered(screen_w, screen_h, 600, 520); Rect::new(r.x+30, r.y+40, r.w, r.h) },
        }
    }

    pub const fn index(self) -> usize {
        self as usize
    }
}

const fn centered(screen_w: i32, screen_h: i32, w: i32, h: i32) -> Rect {
    Rect::new((screen_w - w) / 2, (screen_h - h) / 2 + 12, w, h)
}


pub enum AppState {
    About(about::AboutApp),
    Terminal(terminal::TerminalApp),
    Calculator(calculator::CalculatorApp),
    Settings(settings::SettingsApp),
}

impl AppState {
    pub fn new(kind: AppKind) -> Self {
        match kind {
            AppKind::About => Self::About(about::AboutApp::new()),
            AppKind::Terminal => Self::Terminal(terminal::TerminalApp::new()),
            AppKind::Calculator => Self::Calculator(calculator::CalculatorApp::new()),
            AppKind::Settings => Self::Settings(settings::SettingsApp::new()),
        }
    }

    pub fn kind(&self) -> AppKind {
        match self {
            Self::About(_) => AppKind::About,
            Self::Terminal(_) => AppKind::Terminal,
            Self::Calculator(_) => AppKind::Calculator,
            Self::Settings(_) => AppKind::Settings,
        }
    }

    pub fn view(&self, area: Rect, theme: &crate::gfx::theme::Theme, info: &SystemInfo, layout: Layout, ticks: u64) -> alloc::vec::Vec<Widget> {
        match self {
            Self::About(a) => a.view(area, theme, info, ticks),
            Self::Terminal(a) => a.view(area),
            Self::Calculator(a) => a.view(area, theme),
            Self::Settings(a) => a.view(area, theme, info, layout),
        }
    }

    pub fn on_key(&mut self, ev: KeyEvent, ctx: &mut AppContext<'_>) -> Option<Command> {
        match self {
            Self::About(a) => a.on_key(ev, ctx),
            Self::Terminal(a) => a.on_key(ev, ctx),
            Self::Calculator(a) => a.on_key(ev, ctx),
            Self::Settings(a) => a.on_key(ev, ctx),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn default_windows_fit_on_screen() {
        for kind in AppKind::ALL {
            let r = kind.default_rect(1280, 720);
            assert!(r.x >= 0 && r.right() <= 1280, "{:?} horizontally off-screen: {:?}", kind, r);
            assert!(r.y >= crate::wm::MENU_H && r.bottom() <= 720 - 12, "{:?} vertically off-screen: {:?}", kind, r);
        }
    }
}
