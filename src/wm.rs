//! Keyboard-driven window manager and compositor.
//!
//! No mouse, no wallpaper: a flat canvas, a slim menu bar, rounded windows,
//! and predictable keyboard shortcuts.

use crate::apps::{AppKind, AppState};
use crate::gfx::canvas::{Canvas, Rect};
use crate::gfx::font::{self, FontId};
use crate::gfx::theme::{Accent, Theme, ThemeMode};
use crate::gfx::widgets::{self, ButtonStyle, Widget};
use crate::input::{KeyCode, KeyEvent, Layout};
use crate::util::{format_bytes, format_uptime, TextBuf};
use alloc::string::ToString;
use alloc::vec::Vec;

pub const MENU_H: i32 = 34;
pub const TITLE_H: i32 = 40;

#[derive(Clone, Copy, Debug)]
pub struct SystemInfo {
    pub version: &'static str,
    pub build: &'static str,
    pub cpu: &'static str,
    pub firmware: &'static str,
    pub memory_total: u64,
    pub memory_used: u64,
    pub width: i32,
    pub height: i32,
    pub boot_ticks: u64,
}

impl Default for SystemInfo {
    fn default() -> Self {
        Self {
            version: "0.1.0.0",
            build: "dev",
            cpu: "x86_64",
            firmware: "BIOS",
            memory_total: 0,
            memory_used: 0,
            width: 1280,
            height: 720,
            boot_ticks: 0,
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Command {
    OpenApp(AppKind),
    CloseFocused,
    ToggleTheme,
    ToggleLayout,
    SetAccent(Accent),
    Shutdown,
}

pub struct AppContext<'a> {
    pub theme: &'a mut Theme,
    pub layout: &'a mut Layout,
    pub info: &'a SystemInfo,
    pub ticks: u64,
    /// Zero-based index of the currently focused widget in the app's view.
    /// Apps may move it (e.g. calculator arrow-key grid) and the window
    /// manager reuses it to draw the focus ring.
    pub focus_index: &'a mut usize,
    pub log: fn(&str),
}

pub struct Window {
    pub state: AppState,
    pub rect: Rect,
    pub focus_index: usize,
}

impl Window {
    fn new(kind: AppKind, screen_w: i32, screen_h: i32) -> Self {
        Self {
            state: AppState::new(kind),
            rect: kind.default_rect(screen_w, screen_h),
            focus_index: 0,
        }
    }

    pub fn content_rect(&self) -> Rect {
        Rect::new(self.rect.x + 1, self.rect.y + TITLE_H, self.rect.w - 2, self.rect.h - TITLE_H - 1)
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum MenuItem {
    App(AppKind),
    ToggleTheme,
    ToggleLayout,
    Shutdown,
}

impl MenuItem {
    const fn label(self) -> &'static str {
        match self {
            Self::App(k) => k.short_title(),
            Self::ToggleTheme => "Basculer le thème",
            Self::ToggleLayout => "Disposition du clavier",
            Self::Shutdown => "Éteindre le système",
        }
    }
}

const MENU_ITEMS: [MenuItem; 7] = [
    MenuItem::App(AppKind::About),
    MenuItem::App(AppKind::Terminal),
    MenuItem::App(AppKind::Calculator),
    MenuItem::App(AppKind::Settings),
    MenuItem::ToggleTheme,
    MenuItem::ToggleLayout,
    MenuItem::Shutdown,
];

pub struct Desktop {
    pub windows: Vec<Window>,
    /// Indices into `windows`, back-to-front.
    pub z_order: Vec<usize>,
    pub focused: Option<usize>,
    pub theme: Theme,
    pub layout: Layout,
    pub menu_open: bool,
    pub menu_cursor: usize,
    pub screen_w: i32,
    pub screen_h: i32,
    pub log: fn(&str),
}

impl Desktop {
    pub fn new(width: i32, height: i32, theme: Theme, layout: Layout, log: fn(&str)) -> Self {
        Self {
            windows: Vec::new(),
            z_order: Vec::new(),
            focused: None,
            theme,
            layout,
            menu_open: false,
            menu_cursor: 0,
            screen_w: width,
            screen_h: height,
            log,
        }
    }

    /// Launch the default initial workspace (About + Terminal).
    pub fn init_workspace(&mut self, info: &SystemInfo, ticks: u64) {
        self.apply(Command::OpenApp(AppKind::About), info, ticks);
        self.apply(Command::OpenApp(AppKind::Terminal), info, ticks);
    }

    pub fn apply(&mut self, cmd: Command, info: &SystemInfo, ticks: u64) -> bool {
        let _ = (info, ticks);
        match cmd {
            Command::OpenApp(kind) => {
                if let Some(pos) = self.windows.iter().position(|w| w.state.kind() == kind) {
                    self.focus_window(pos);
                    (self.log)("MINIDESIGNOS_APP_FOCUS");
                } else {
                    let win = Window::new(kind, self.screen_w, self.screen_h);
                    let pos = self.windows.len();
                    self.windows.push(win);
                    self.z_order.push(pos);
                    self.focused = Some(pos);
                    (self.log)("MINIDESIGNOS_APP_OPEN");
                }
                true
            }
            Command::CloseFocused => {
                if let Some(pos) = self.focused {
                    self.close_window(pos);
                    true
                } else {
                    false
                }
            }
            Command::ToggleTheme => {
                let mode = self.theme.mode.toggle();
                // Rebuild all palette colors for the new mode while keeping
                // the currently selected accent.
                self.theme = Theme::new(mode, self.theme.accent);
                (self.log)(match mode {
                    ThemeMode::Dark => "MINIDESIGNOS_THEME_DARK",
                    ThemeMode::Light => "MINIDESIGNOS_THEME_LIGHT",
                });
                true
            }
            Command::ToggleLayout => {
                self.layout = self.layout.toggle();
                (self.log)("MINIDESIGNOS_LAYOUT_TOGGLED");
                true
            }
            Command::SetAccent(accent) => {
                self.theme = Theme::new(self.theme.mode, accent);
                (self.log)("MINIDESIGNOS_ACCENT_CHANGED");
                true
            }
            Command::Shutdown => {
                (self.log)("MINIDESIGNOS_SHUTDOWN");
                false
            }
        }
    }

    fn close_window(&mut self, pos: usize) {
        self.windows.remove(pos);
        self.z_order.retain(|&i| i != pos);
        for i in self.z_order.iter_mut() {
            if *i > pos {
                *i -= 1;
            }
        }
        self.focused = self.z_order.last().copied();
        (self.log)("MINIDESIGNOS_APP_CLOSE");
    }

    fn focus_window(&mut self, pos: usize) {
        self.z_order.retain(|&i| i != pos);
        self.z_order.push(pos);
        self.focused = Some(pos);
    }

    fn cycle_focus(&mut self, reverse: bool) {
        if self.z_order.is_empty() {
            return;
        }
        let cur = self.focused.and_then(|f| self.z_order.iter().position(|&i| i == f)).unwrap_or(0);
        let next = if reverse {
            (cur + self.z_order.len() - 1) % self.z_order.len()
        } else {
            (cur + 1) % self.z_order.len()
        };
        self.focused = Some(self.z_order[next]);
        (self.log)("MINIDESIGNOS_FOCUS_CYCLE");
    }

    fn active_widget_count(&self, info: &SystemInfo, ticks: u64) -> usize {
        let Some(pos) = self.focused else { return 0 };
        let win = &self.windows[pos];
        widgets::focus_ids(&win.state.view(win.content_rect(), &self.theme, info, self.layout, ticks)).len()
    }

    /// Handle a key press. Returns `false` if the system should shut down.
    pub fn handle_key(&mut self, ev: KeyEvent, info: &SystemInfo, ticks: u64) -> bool {
        if !ev.pressed {
            return true;
        }

        // Launcher menu takes priority for navigation keys.
        if self.menu_open {
            match ev.key {
                KeyCode::Escape | KeyCode::Space if !ev.alt || ev.key == KeyCode::Escape => {
                    self.menu_open = false;
                    return true;
                }
                KeyCode::Up => {
                    self.menu_cursor = (self.menu_cursor + MENU_ITEMS.len() - 1) % MENU_ITEMS.len();
                    return true;
                }
                KeyCode::Down => {
                    self.menu_cursor = (self.menu_cursor + 1) % MENU_ITEMS.len();
                    return true;
                }
                KeyCode::Enter => {
                    let item = MENU_ITEMS[self.menu_cursor];
                    self.menu_open = false;
                    return self.dispatch_menu_item(item, info, ticks);
                }
                _ => {}
            }
        }

        if ev.alt {
            match ev.key {
                KeyCode::F1 => return self.apply(Command::OpenApp(AppKind::About), info, ticks),
                KeyCode::F2 => return self.apply(Command::OpenApp(AppKind::Terminal), info, ticks),
                KeyCode::F3 => return self.apply(Command::OpenApp(AppKind::Calculator), info, ticks),
                KeyCode::F4 => return self.apply(Command::OpenApp(AppKind::Settings), info, ticks),
                KeyCode::Tab => { self.cycle_focus(ev.shift); return true; }
                KeyCode::Q => return self.apply(Command::CloseFocused, info, ticks),
                KeyCode::M => return self.apply(Command::ToggleTheme, info, ticks),
                KeyCode::L => return self.apply(Command::ToggleLayout, info, ticks),
                KeyCode::Space => {
                    self.menu_open = !self.menu_open;
                    self.menu_cursor = 0;
                    return true;
                }
                KeyCode::Delete => return self.apply(Command::Shutdown, info, ticks),
                KeyCode::Up | KeyCode::Down | KeyCode::Left | KeyCode::Right => {
                    if let Some(pos) = self.focused {
                        let step = 24;
                        let r = &mut self.windows[pos].rect;
                        match ev.key {
                            KeyCode::Up => r.y -= step,
                            KeyCode::Down => r.y += step,
                            KeyCode::Left => r.x -= step,
                            KeyCode::Right => r.x += step,
                            _ => {}
                        }
                        if ev.ctrl {
                            r.w = (r.w + if matches!(ev.key, KeyCode::Left) { -step } else { step }).max(280);
                            r.h = (r.h + if matches!(ev.key, KeyCode::Up) { -step } else { step }).max(220);
                        }
                        r.x = r.x.clamp(0, (self.screen_w - r.w).max(0));
                        r.y = r.y.clamp(MENU_H + 4, (self.screen_h - r.h - 12).max(MENU_H + 4));
                        return true;
                    }
                }
                _ => {}
            }
        }

        if ev.key == KeyCode::Tab && !ev.ctrl {
            if let Some(pos) = self.focused {
                let count = self.active_widget_count(info, ticks);
                if count > 0 {
                    let w = &mut self.windows[pos];
                    w.focus_index = if ev.shift {
                        (w.focus_index + count - 1) % count
                    } else {
                        (w.focus_index + 1) % count
                    };
                }
            }
            return true;
        }

        if ev.key == KeyCode::Escape {
            self.menu_open = false;
            if let Some(pos) = self.focused {
                self.windows[pos].focus_index = 0;
            }
            return true;
        }

        if let Some(pos) = self.focused {
            let win = &mut self.windows[pos];
            let mut ctx = AppContext {
                theme: &mut self.theme,
                layout: &mut self.layout,
                info,
                ticks,
                focus_index: &mut win.focus_index,
                log: self.log,
            };
            let cmd = win.state.on_key(ev, &mut ctx);
            if let Some(cmd) = cmd {
                return self.apply(cmd, info, ticks);
            }
        }
        true
    }

    fn dispatch_menu_item(&mut self, item: MenuItem, info: &SystemInfo, ticks: u64) -> bool {
        match item {
            MenuItem::App(kind) => self.apply(Command::OpenApp(kind), info, ticks),
            MenuItem::ToggleTheme => self.apply(Command::ToggleTheme, info, ticks),
            MenuItem::ToggleLayout => self.apply(Command::ToggleLayout, info, ticks),
            MenuItem::Shutdown => self.apply(Command::Shutdown, info, ticks),
        }
    }

    /// Compose the full desktop into the back buffer.
    pub fn render(&self, canvas: &mut Canvas<'_>, info: &SystemInfo, ticks: u64) {
        let t = &self.theme;
        // Flat canvas with an extremely subtle vertical shade (not a wallpaper).
        canvas.vertical_gradient(t.canvas, t.canvas_gradient);
        self.render_menu_bar(canvas, info, ticks);

        for (i, &pos) in self.z_order.iter().enumerate() {
            let win = &self.windows[pos];
            let focused = self.focused == Some(pos);
            let is_top = i + 1 == self.z_order.len();
            self.render_window(canvas, win, focused && is_top, info, ticks);
        }

        if self.menu_open {
            self.render_launcher(canvas);
        }
    }

    fn render_menu_bar(&self, canvas: &mut Canvas<'_>, info: &SystemInfo, ticks: u64) {
        let t = &self.theme;
        canvas.fill_rect(0, 0, self.screen_w, MENU_H, t.bar);
        canvas.fill_rect_alpha(0, MENU_H - 1, self.screen_w, 1, t.border, 255);

        // Mini emblem (scaled down version of the boot logo).
        canvas.draw_logo(19.0, MENU_H as f32 / 2.0, 18.0, t.accent_color, t.accent_text);
        canvas.draw_text("MiniDesignOS", 35, widgets::baseline(Rect::new(0, 0, 0, MENU_H), FontId::Small), FontId::Small, t.text);
        canvas.draw_text("Applications", 165, widgets::baseline(Rect::new(0, 0, 0, MENU_H), FontId::Body), FontId::Body, if self.menu_open { t.accent_color } else { t.text_muted });
        canvas.draw_text("Alt + Espace", 275, widgets::baseline(Rect::new(0, 0, 0, MENU_H), FontId::Tiny), FontId::Tiny, t.text_muted);

        // Right-aligned status cluster, laid out from measured text widths so
        // nothing overlaps regardless of label length.
        let baseline_body = widgets::baseline(Rect::new(0, 0, 0, MENU_H), FontId::Body);
        let baseline_small = widgets::baseline(Rect::new(0, 0, 0, MENU_H), FontId::Small);

        let mode_label = t.mode.label();
        let mode_x = self.screen_w - 16 - font::text_width(mode_label, FontId::Body);
        canvas.draw_text(mode_label, mode_x, baseline_body, FontId::Body, t.text_muted);

        let dot_x = mode_x - 12;
        canvas.fill_circle(dot_x as f32, MENU_H as f32 / 2.0, 4.0, t.accent_color);

        let layout_label = self.layout.label();
        let layout_x = dot_x - 14 - font::text_width(layout_label, FontId::Small);
        canvas.draw_text(layout_label, layout_x, baseline_small, FontId::Small, t.text_muted);

        let mut buf = TextBuf::<32>::new();
        let uptime = format_uptime(ticks.saturating_sub(info.boot_ticks), &mut buf);
        let up_x = layout_x - 18 - font::text_width(uptime, FontId::Body);
        canvas.draw_text(uptime, up_x, baseline_body, FontId::Body, t.text);
        let arrow_x = up_x - font::text_width("↑", FontId::Body) - 6;
        canvas.draw_text("↑", arrow_x, baseline_body, FontId::Body, t.text_muted);
    }

    fn render_window(&self, canvas: &mut Canvas<'_>, win: &Window, focused: bool, info: &SystemInfo, ticks: u64) {
        let t = &self.theme;
        let r = win.rect;

        // Layered soft shadow.
        let shadow_alpha = if t.mode == ThemeMode::Dark { 90 } else { 34 };
        for (offset, alpha) in [(14, 12), (9, 22), (5, 34)] {
            canvas.fill_rounded_rect_alpha(
                r.x + offset, r.y + offset + 2, r.w, r.h, 14,
                t.shadow, ((alpha * shadow_alpha) / 100) as u8,
            );
        }

        canvas.fill_rounded_rect(r.x, r.y, r.w, r.h, 12, t.surface);
        // Titlebar with rounded top corners.
        canvas.fill_rounded_rect(r.x, r.y, r.w, TITLE_H + 8, 12, t.titlebar);
        canvas.fill_rect(r.x, r.y + TITLE_H - 8, r.w, 8, t.titlebar);
        canvas.stroke_rounded_rect(r.x, r.y, r.w, r.h, 12, if focused { 1.2 } else { 1.0 }, if focused { t.border } else { t.separator });
        canvas.fill_rect_alpha(r.x + 1, r.y + TITLE_H, r.w - 2, 1, t.separator, 255);

        // Decorative traffic lights (no mouse interaction).
        let dots = t.traffic_dots();
        for (i, c) in dots.iter().enumerate() {
            let alpha = if focused { 255 } else { 110 };
            canvas.fill_circle_alpha((r.x + 18 + (i as i32) * 18) as f32, (r.y + TITLE_H / 2) as f32, 5.2, *c, alpha);
        }

        let title = win.state.kind().title();
        canvas.draw_text_centered(title, r.center_x(), widgets::baseline(Rect::new(0, r.y, 0, TITLE_H), FontId::Small), FontId::Small, if focused { t.text } else { t.text_muted });

        // Clip to content area and render the app's widgets.
        canvas.set_clip(win.content_rect());
        let view = win.state.view(win.content_rect(), t, info, self.layout, ticks);
        let focus_ids = widgets::focus_ids(&view);
        let active_id = focus_ids.get(win.focus_index).copied();
        for w in &view {
            let is_focused = focused && active_id.is_some() && w.focus_id() == active_id;
            widgets::render(canvas, t, w, is_focused);
        }
        canvas.reset_clip();
    }

    fn render_launcher(&self, canvas: &mut Canvas<'_>) {
        let t = &self.theme;
        let x = 8;
        let y = MENU_H + 6;
        let w = 262;
        let row_h = 32;
        // 32px header + one row per item + 8px bottom padding.
        let h = 32 + MENU_ITEMS.len() as i32 * row_h + 8;
        for (offset, alpha) in [(12, 12), (7, 26)] {
            canvas.fill_rounded_rect_alpha(x + offset, y + offset, w, h, 12, t.shadow, alpha);
        }
        canvas.fill_rounded_rect(x, y, w, h, 12, t.surface);
        canvas.stroke_rounded_rect(x, y, w, h, 12, 1.0, t.border);

        canvas.draw_text("Menu système", x + 14, y + 16, FontId::Small, t.text_muted);
        canvas.fill_rect_alpha(x + 12, y + 26, w - 24, 1, t.separator, 255);

        for (i, item) in MENU_ITEMS.iter().enumerate() {
            let ry = y + 32 + i as i32 * row_h;
            if i == self.menu_cursor {
                canvas.fill_rounded_rect(x + 8, ry, w - 16, row_h - 2, 8, t.accent_color);
                canvas.draw_text(item.label(), x + 18, widgets::baseline(Rect::new(0, ry, 0, row_h - 2), FontId::Body), FontId::Body, t.accent_text);
            } else {
                canvas.draw_text(item.label(), x + 18, widgets::baseline(Rect::new(0, ry, 0, row_h - 2), FontId::Body), FontId::Body, t.text);
            }
            let hint = match item {
                MenuItem::App(AppKind::About) => "Alt+F1",
                MenuItem::App(AppKind::Terminal) => "Alt+F2",
                MenuItem::App(AppKind::Calculator) => "Alt+F3",
                MenuItem::App(AppKind::Settings) => "Alt+F4",
                MenuItem::ToggleTheme => "Alt+M",
                MenuItem::ToggleLayout => "Alt+L",
                MenuItem::Shutdown => "Alt+Suppr",
            };
            canvas.draw_text_right(hint, x + w - 18, widgets::baseline(Rect::new(0, ry, 0, row_h - 2), FontId::Small), FontId::Small,
                if i == self.menu_cursor { t.accent_text } else { t.text_muted });
        }
        let _ = format_bytes;
    }
}

/// Helper for apps: build a row of buttons with uniform spacing.
pub fn button_row(ids: &[u16], labels: &[&str], styles: &[ButtonStyle], rect: Rect, gap: i32) -> Vec<Widget> {
    let count = labels.len().max(1) as i32;
    let bw = (rect.w - gap * (count - 1)) / count;
    let mut out = Vec::new();
    for i in 0..labels.len() {
        out.push(Widget::Button {
            id: ids[i],
            label: labels[i].to_string(),
            rect: Rect::new(rect.x + i as i32 * (bw + gap), rect.y, bw, rect.h),
            style: styles[i],
        });
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    fn key(k: KeyCode, alt: bool) -> KeyEvent {
        KeyEvent { key: k, alt, ctrl: false, shift: false, altgr: false, pressed: true }
    }

    #[test]
    fn shortcuts_launch_and_close() {
        let info = SystemInfo::default();
        let mut d = Desktop::new(1280, 720, Theme::default(), Layout::Azerty, |_| {});
        assert!(d.handle_key(key(KeyCode::F2, true), &info, 0));
        assert_eq!(d.windows.len(), 1);
        assert_eq!(d.windows[0].state.kind(), AppKind::Terminal);
        assert!(d.handle_key(key(KeyCode::F3, true), &info, 0));
        assert_eq!(d.windows.len(), 2);
        assert!(d.handle_key(key(KeyCode::Q, true), &info, 0));
        assert_eq!(d.windows.len(), 1);
        assert_eq!(d.windows[0].state.kind(), AppKind::Terminal);
    }

    #[test]
    fn theme_and_layout_toggle() {
        let info = SystemInfo::default();
        let mut d = Desktop::new(1280, 720, Theme::default(), Layout::Azerty, |_| {});
        assert_eq!(d.theme.mode, ThemeMode::Dark);
        d.handle_key(key(KeyCode::M, true), &info, 0);
        assert_eq!(d.theme.mode, ThemeMode::Light);
        // Toggling the mode must refresh the actual palette colors.
        let expected = Theme::new(ThemeMode::Light, Accent::Blue);
        assert_eq!(d.theme.canvas, expected.canvas);
        assert_eq!(d.theme.surface, expected.surface);
        assert_eq!(d.theme.text, expected.text);
        d.handle_key(key(KeyCode::L, true), &info, 0);
        assert_eq!(d.layout, Layout::Qwerty);
    }

    #[test]
    fn menu_navigation_and_shutdown() {
        let info = SystemInfo::default();
        let mut d = Desktop::new(1280, 720, Theme::default(), Layout::Azerty, |_| {});
        d.handle_key(key(KeyCode::Space, true), &info, 0);
        assert!(d.menu_open);
        assert_eq!(d.menu_cursor, 0);
        d.handle_key(key(KeyCode::Down, false), &info, 0);
        assert_eq!(d.menu_cursor, 1);
        for _ in 0..5 { d.handle_key(key(KeyCode::Down, false), &info, 0); }
        assert_eq!(d.menu_cursor, 6); // Éteindre
        assert!(!d.handle_key(key(KeyCode::Enter, false), &info, 0));
    }
}
