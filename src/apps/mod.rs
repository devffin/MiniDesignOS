//! Built-in applications for MiniDesignOS.

pub mod about;
pub mod browser;
pub mod calculator;
pub mod settings;
pub mod terminal;

use crate::gfx::canvas::Rect;
use crate::gfx::theme::Theme;
use crate::gfx::widgets::Widget;
use crate::input::{KeyEvent, Layout};
use crate::net::NetStack;
use crate::wm::{AppContext, Command, SystemInfo};

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum AppKind {
    About,
    Terminal,
    Calculator,
    Settings,
    Browser,
}

impl AppKind {
    pub const ALL: [AppKind; 5] = [
        Self::About,
        Self::Terminal,
        Self::Calculator,
        Self::Settings,
        Self::Browser,
    ];

    pub const fn title(self) -> &'static str {
        match self {
            Self::About => "À propos de MiniDesignOS",
            Self::Terminal => "Terminal",
            Self::Calculator => "Calculateur",
            Self::Settings => "Paramètres",
            Self::Browser => "Navigateur",
        }
    }

    pub const fn short_title(self) -> &'static str {
        match self {
            Self::About => "À propos",
            Self::Terminal => "Terminal",
            Self::Calculator => "Calculateur",
            Self::Settings => "Paramètres",
            Self::Browser => "Navigateur",
        }
    }

    pub fn default_rect(self, screen_w: i32, screen_h: i32) -> Rect {
        match self {
            Self::About => centered(screen_w, screen_h, 570, 490),
            Self::Terminal => { let r = centered(screen_w, screen_h, 700, 430); Rect::new(r.x+42, r.y+20, r.w, r.h) },
            Self::Calculator => { let r = centered(screen_w, screen_h, 330, 440); Rect::new(r.x-64, r.y-8, r.w, r.h) },
            Self::Settings => { let r = centered(screen_w, screen_h, 620, 530); Rect::new(r.x+26, r.y+34, r.w, r.h) },
            Self::Browser => { let r = centered(screen_w, screen_h, 860, 560); Rect::new(r.x-20, r.y+8, r.w, r.h) },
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
    Browser(browser::BrowserApp),
}

impl AppState {
    pub fn new(kind: AppKind) -> Self {
        match kind {
            AppKind::About => Self::About(about::AboutApp::new()),
            AppKind::Terminal => Self::Terminal(terminal::TerminalApp::new()),
            AppKind::Calculator => Self::Calculator(calculator::CalculatorApp::new()),
            AppKind::Settings => Self::Settings(settings::SettingsApp::new()),
            AppKind::Browser => Self::Browser(browser::BrowserApp::new()),
        }
    }

    pub fn kind(&self) -> AppKind {
        match self {
            Self::About(_) => AppKind::About,
            Self::Terminal(_) => AppKind::Terminal,
            Self::Calculator(_) => AppKind::Calculator,
            Self::Settings(_) => AppKind::Settings,
            Self::Browser(_) => AppKind::Browser,
        }
    }

    pub fn view(
        &self,
        area: Rect,
        theme: &Theme,
        info: &SystemInfo,
        layout: Layout,
        ticks: u64,
        net: &NetStack,
    ) -> alloc::vec::Vec<Widget> {
        match self {
            Self::About(a) => a.view(area, theme, info, ticks, net),
            Self::Terminal(a) => a.view(area, theme, net),
            Self::Calculator(a) => a.view(area, theme),
            Self::Settings(a) => a.view(area, theme, info, layout, net),
            Self::Browser(a) => a.view(area, theme, net),
        }
    }

    pub fn on_key(&mut self, ev: KeyEvent, ctx: &mut AppContext<'_>) -> Option<Command> {
        match self {
            Self::About(a) => a.on_key(ev, ctx),
            Self::Terminal(a) => a.on_key(ev, ctx),
            Self::Calculator(a) => a.on_key(ev, ctx),
            Self::Settings(a) => a.on_key(ev, ctx),
            Self::Browser(a) => a.on_key(ev, ctx),
        }
    }

    /// Content-area click hook. Returns true when the app consumed the click
    /// (for example, following a hyperlink in the browser viewport).
    pub fn on_click(&mut self, mx: i32, my: i32, ctx: &mut AppContext<'_>) -> bool {
        match self {
            Self::Browser(a) => a.on_click(mx, my, ctx),
            _ => false,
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
