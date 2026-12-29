//! Window manager and compositor with keyboard + mouse input.
//!
//! No wallpaper: a flat canvas, a slim menu bar, smoothly rounded windows,
//! keyboard shortcuts, and a PS/2 mouse pointer.

use crate::apps::{AppKind, AppState};
use crate::gfx::canvas::{Canvas, Rect};
use crate::gfx::color::Rgb;
use crate::gfx::font::{self, FontId};
use crate::gfx::theme::{Accent, Theme, ThemeMode};
use crate::gfx::widgets::{self, ButtonStyle, Widget};
use crate::input::{KeyCode, KeyEvent, Layout, MouseButtons, MousePacket};
use crate::util::{format_bytes, format_uptime, TextBuf};
use alloc::string::ToString;
use alloc::vec::Vec;

pub const MENU_H: i32 = 34;
pub const TITLE_H: i32 = 40;
/// Window corner radius (also used for shadows and the focus outline).
pub const WINDOW_RADIUS: i32 = 14;

/// Launcher geometry (shared by rendering and mouse hit-testing).
const LAUNCHER_X: i32 = 8;
const LAUNCHER_Y: i32 = MENU_H + 6;
const LAUNCHER_W: i32 = 262;
const LAUNCHER_HEADER_H: i32 = 32;
const LAUNCHER_ROW_H: i32 = 32;
const LAUNCHER_PAD: i32 = 8;

/// Clickable traffic-light hit radius (drawn dot radius is smaller).
const TRAFFIC_HIT_R: i32 = 9;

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
            version: crate::version(),
            // `VERSION` is the single source of truth (4-part pre-1.0 scheme).
            build: alloc::boxed::Box::leak(
                alloc::format!("v{}-base", crate::version()).into_boxed_str(),
            ),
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
    pub minimized: bool,
    /// Geometry saved before maximize (green traffic light), if maximized.
    pub restore_rect: Option<Rect>,
}

impl Window {
    fn new(kind: AppKind, screen_w: i32, screen_h: i32) -> Self {
        let rect = clamp_to_work_area(kind.default_rect(screen_w, screen_h), screen_w, screen_h);
        Self {
            state: AppState::new(kind),
            rect,
            focus_index: 0,
            minimized: false,
            restore_rect: None,
        }
    }

    pub fn content_rect(&self) -> Rect {
        Rect::new(self.rect.x + 1, self.rect.y + TITLE_H, self.rect.w - 2, self.rect.h - TITLE_H - 1)
    }
}

fn clamp_to_work_area(mut r: Rect, screen_w: i32, screen_h: i32) -> Rect {
    r.x = r.x.clamp(0, (screen_w - r.w).max(0));
    let top = MENU_H + 4;
    let bottom = (screen_h - r.h - 4).max(top);
    r.y = r.y.clamp(top, bottom);
    r
}

/// Soft drop shadow without blending the large hidden area underneath the
/// window. Only the right, bottom and top-left rounded-corner strips can show
/// outside the opaque surface drawn on top, so each clipped SDF pass touches
/// a few thousand pixels instead of the whole window rectangle.
fn draw_soft_shadow(
    canvas: &mut Canvas<'_>,
    r: Rect,
    radius: i32,
    layers: &[(i32, i32, u8)],
    color: Rgb,
) {
    let saved = canvas.clip;
    let split_x = (r.right() - radius).max(r.x);
    for &(offset, extra_y, alpha) in layers {
        let sx = r.x + offset;
        let sy = r.y + offset + extra_y;
        let sw = r.w;
        let sh = r.h;

        // Right band, including the top-right and bottom-right corner cutouts.
        let right = saved.intersect(Rect::new(split_x, sy, sx + sw - split_x, sh));
        if !right.is_empty() {
            canvas.clip = right;
            canvas.fill_rounded_rect_alpha(sx, sy, sw, sh, radius, color, alpha);
        }
        // Bottom band, left of the right band to avoid double blending.
        let by = (r.bottom() - radius).max(sy);
        let bottom = saved.intersect(Rect::new(sx, by, split_x - sx, sy + sh - by));
        if !bottom.is_empty() {
            canvas.clip = bottom;
            canvas.fill_rounded_rect_alpha(sx, sy, sw, sh, radius, color, alpha);
        }
        // Small crescent visible through the window's top-left rounded corner.
        let tl = saved.intersect(Rect::new(sx, sy, r.x + radius - sx, r.y + radius - sy));
        if !tl.is_empty() {
            canvas.clip = tl;
            canvas.fill_rounded_rect_alpha(sx, sy, sw, sh, radius, color, alpha);
        }
    }
    canvas.clip = saved;
}

/// Active window drag: cursor offset from the window's top-left corner.
#[derive(Clone, Copy, Debug)]
struct DragState {
    window: usize,
    grab_dx: i32,
    grab_dy: i32,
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
    pub mouse_x: i32,
    pub mouse_y: i32,
    pub mouse_buttons: MouseButtons,
    drag: Option<DragState>,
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
            mouse_x: width / 2,
            mouse_y: height / 2,
            mouse_buttons: MouseButtons::default(),
            drag: None,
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
                    // Re-opening a minimized app restores and raises it.
                    self.windows[pos].minimized = false;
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

    fn topmost_visible(&self) -> Option<usize> {
        self.z_order
            .iter()
            .rev()
            .copied()
            .find(|&p| p < self.windows.len() && !self.windows[p].minimized)
    }

    fn close_window(&mut self, pos: usize) {
        self.drag = None;
        self.windows.remove(pos);
        self.z_order.retain(|&i| i != pos);
        for i in self.z_order.iter_mut() {
            if *i > pos {
                *i -= 1;
            }
        }
        self.focused = self.topmost_visible();
        (self.log)("MINIDESIGNOS_APP_CLOSE");
    }

    /// Raise and focus a window. The focused window is always the topmost
    /// visible one, so keyboard focus and the visible focus ring never diverge.
    fn focus_window(&mut self, pos: usize) {
        if pos >= self.windows.len() {
            return;
        }
        self.windows[pos].minimized = false;
        self.z_order.retain(|&i| i != pos);
        self.z_order.push(pos);
        self.focused = Some(pos);
    }

    fn minimize_window(&mut self, pos: usize) {
        if let Some(w) = self.windows.get_mut(pos) {
            w.minimized = true;
        }
        self.drag = None;
        if self.focused == Some(pos) {
            self.focused = self.topmost_visible();
        }
        (self.log)("MINIDESIGNOS_APP_MINIMIZE");
    }

    fn work_area(&self) -> Rect {
        Rect::new(6, MENU_H + 6, (self.screen_w - 12).max(280), (self.screen_h - MENU_H - 12).max(220))
    }

    fn toggle_maximize(&mut self, pos: usize) {
        if pos >= self.windows.len() {
            return;
        }
        let work = self.work_area();
        let screen_w = self.screen_w;
        let screen_h = self.screen_h;
        let w = &mut self.windows[pos];
        match w.restore_rect.take() {
            Some(prev) => {
                w.rect = clamp_to_work_area(prev, screen_w, screen_h);
                (self.log)("MINIDESIGNOS_APP_RESTORE");
            }
            None => {
                w.restore_rect = Some(w.rect);
                w.rect = clamp_to_work_area(work, screen_w, screen_h);
                (self.log)("MINIDESIGNOS_APP_MAXIMIZE");
            }
        }
    }

    fn cycle_focus(&mut self, reverse: bool) {
        let visible: Vec<usize> = self
            .z_order
            .iter()
            .copied()
            .filter(|&p| p < self.windows.len() && !self.windows[p].minimized)
            .collect();
        if visible.is_empty() {
            self.focused = None;
            return;
        }
        let cur = self.focused.and_then(|f| visible.iter().position(|&i| i == f));
        let next = match cur {
            Some(c) => {
                if reverse {
                    (c + visible.len() - 1) % visible.len()
                } else {
                    (c + 1) % visible.len()
                }
            }
            None => if reverse { visible.len() - 1 } else { 0 },
        };
        // Raise the chosen window as well as focusing it, otherwise the focus
        // ring and typing target would stay hidden behind the top window.
        self.focus_window(visible[next]);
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
                        let screen_w = self.screen_w;
                        let screen_h = self.screen_h;
                        let win = &mut self.windows[pos];
                        // Manual geometry changes leave maximize mode.
                        if let Some(prev) = win.restore_rect.take() {
                            win.rect = clamp_to_work_area(prev, screen_w, screen_h);
                        }
                        if ev.ctrl {
                            match ev.key {
                                KeyCode::Left => win.rect.w = (win.rect.w - step).max(280),
                                KeyCode::Right => {
                                    let max_w = (screen_w - win.rect.x).max(280);
                                    win.rect.w = (win.rect.w + step).min(max_w);
                                }
                                KeyCode::Up => win.rect.h = (win.rect.h - step).max(220),
                                KeyCode::Down => {
                                    let max_h = (screen_h - win.rect.y - 4).max(220);
                                    win.rect.h = (win.rect.h + step).min(max_h);
                                }
                                _ => {}
                            }
                        } else {
                            match ev.key {
                                KeyCode::Up => win.rect.y -= step,
                                KeyCode::Down => win.rect.y += step,
                                KeyCode::Left => win.rect.x -= step,
                                KeyCode::Right => win.rect.x += step,
                                _ => {}
                            }
                        }
                        let max_x = (screen_w - win.rect.w).max(0);
                        win.rect.x = win.rect.x.clamp(0, max_x);
                        let top = MENU_H + 4;
                        let max_y = (screen_h - win.rect.h - 4).max(top);
                        win.rect.y = win.rect.y.clamp(top, max_y);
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

    /// Handle one decoded mouse packet. Returns `false` if the system should shut down.
    pub fn handle_mouse(&mut self, packet: MousePacket, info: &SystemInfo, ticks: u64) -> bool {
        let prev_left = self.mouse_buttons.left;
        let left_pressed = packet.buttons.left && !prev_left;
        self.mouse_buttons = packet.buttons;
        self.mouse_x = (self.mouse_x + packet.dx).clamp(0, (self.screen_w - 1).max(0));
        self.mouse_y = (self.mouse_y + packet.dy).clamp(0, (self.screen_h - 1).max(0));
        if self.menu_open {
            if let Some(idx) = self.launcher_item_at(self.mouse_x, self.mouse_y) {
                self.menu_cursor = idx;
            }
        }

        if packet.buttons.left {
            if let Some(drag) = self.drag {
                if drag.window < self.windows.len() && !self.windows[drag.window].minimized {
                    let screen_w = self.screen_w;
                    let screen_h = self.screen_h;
                    let r = &mut self.windows[drag.window].rect;
                    let max_x = (screen_w - r.w).max(0);
                    let top = MENU_H + 4;
                    let max_y = (screen_h - r.h).max(top);
                    r.x = (self.mouse_x - drag.grab_dx).clamp(0, max_x);
                    r.y = (self.mouse_y - drag.grab_dy).clamp(top, max_y.max(top));
                }
                return true;
            }
        } else {
            self.drag = None;
        }

        if left_pressed {
            return self.on_mouse_press(info, ticks);
        }
        true
    }

    fn applications_rect(&self) -> Rect {
        // Covers the "Applications" label and its "Alt + Espace" hint.
        Rect::new(152, 0, 200, MENU_H)
    }

    fn launcher_item_at(&self, mx: i32, my: i32) -> Option<usize> {
        if mx < LAUNCHER_X || mx >= LAUNCHER_X + LAUNCHER_W {
            return None;
        }
        let rows_top = LAUNCHER_Y + LAUNCHER_HEADER_H;
        for i in 0..MENU_ITEMS.len() {
            let ry = rows_top + i as i32 * LAUNCHER_ROW_H;
            if my >= ry && my < ry + LAUNCHER_ROW_H - 2 {
                return Some(i);
            }
        }
        None
    }

    fn window_at(&self, mx: i32, my: i32) -> Option<usize> {
        self.z_order.iter().rev().copied().find(|&pos| {
            pos < self.windows.len()
                && !self.windows[pos].minimized
                && self.windows[pos].rect.contains(mx, my)
        })
    }

    fn on_mouse_press(&mut self, info: &SystemInfo, ticks: u64) -> bool {
        let mx = self.mouse_x;
        let my = self.mouse_y;

        // Menu bar: clicking "Applications" toggles the launcher.
        if my < MENU_H {
            if self.applications_rect().contains(mx, my) {
                self.menu_open = !self.menu_open;
                self.menu_cursor = 0;
            } else if self.menu_open {
                self.menu_open = false;
            }
            return true;
        }

        // An open launcher captures the click.
        if self.menu_open {
            if let Some(idx) = self.launcher_item_at(mx, my) {
                self.menu_open = false;
                let item = MENU_ITEMS[idx];
                return self.dispatch_menu_item(item, info, ticks);
            }
            // Clicking outside dismisses the menu without clicking through.
            self.menu_open = false;
            return true;
        }

        let Some(pos) = self.window_at(mx, my) else {
            return true;
        };
        let r = self.windows[pos].rect;
        // Clicking anywhere in a window focuses and raises it.
        self.focus_window(pos);

        // Titlebar: traffic lights first, then window drag.
        if my < r.y + TITLE_H {
            let cy = r.y + TITLE_H / 2;
            for i in 0..3 {
                let cx = r.x + 18 + i as i32 * 18;
                let dx = mx - cx;
                let dy = my - cy;
                if dx * dx + dy * dy <= TRAFFIC_HIT_R * TRAFFIC_HIT_R {
                    match i {
                        0 => self.close_window(pos),
                        1 => self.minimize_window(pos),
                        2 => self.toggle_maximize(pos),
                        _ => {}
                    }
                    return true;
                }
            }
            self.drag = Some(DragState {
                window: pos,
                grab_dx: mx - r.x,
                grab_dy: my - r.y,
            });
            return true;
        }

        self.click_window_content(pos, mx, my, info, ticks)
    }

    fn click_window_content(
        &mut self,
        pos: usize,
        mx: i32,
        my: i32,
        info: &SystemInfo,
        ticks: u64,
    ) -> bool {
        let content = self.windows[pos].content_rect();
        if !content.contains(mx, my) {
            return true;
        }
        // Build the current view to find the focusable widget under the pointer.
        let view = {
            let win = &self.windows[pos];
            win.state.view(win.content_rect(), &self.theme, info, self.layout, ticks)
        };
        let mut hit: Option<(usize, bool)> = None;
        let mut focus_idx = 0usize;
        for w in &view {
            if w.focus_id().is_some() {
                if w.rect().contains(mx, my) {
                    hit = Some((focus_idx, matches!(w, Widget::Button { .. })));
                    break;
                }
                focus_idx += 1;
            }
        }
        let Some((idx, is_button)) = hit else {
            return true;
        };
        self.windows[pos].focus_index = idx;
        if !is_button {
            return true;
        }
        // Buttons behave exactly like pressing Enter on the focused widget.
        let ev = KeyEvent {
            key: KeyCode::Enter,
            alt: false,
            ctrl: false,
            shift: false,
            altgr: false,
            pressed: true,
        };
        let cmd = {
            let win = &mut self.windows[pos];
            let mut ctx = AppContext {
                theme: &mut self.theme,
                layout: &mut self.layout,
                info,
                ticks,
                focus_index: &mut win.focus_index,
                log: self.log,
            };
            win.state.on_key(ev, &mut ctx)
        };
        match cmd {
            Some(cmd) => self.apply(cmd, info, ticks),
            None => true,
        }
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

        for &pos in &self.z_order {
            let win = &self.windows[pos];
            if win.minimized {
                continue;
            }
            self.render_window(canvas, win, self.focused == Some(pos), info, ticks);
        }

        if self.menu_open {
            self.render_launcher(canvas);
        }
        self.render_cursor(canvas);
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
        let radius = WINDOW_RADIUS;

        // Layered soft shadow, clipped to the visible strips around the window.
        let shadow_alpha = if t.mode == ThemeMode::Dark { 90 } else { 34 };
        let layers = [
            (14, 2, ((12 * shadow_alpha) / 100) as u8),
            (9, 2, ((22 * shadow_alpha) / 100) as u8),
            (5, 2, ((34 * shadow_alpha) / 100) as u8),
        ];
        draw_soft_shadow(canvas, r, radius, &layers, t.shadow);

        // Outer surface, then titlebar with rounded top corners only: draw a
        // taller rounded rect and restore the surface underneath the titlebar.
        canvas.fill_rounded_rect(r.x, r.y, r.w, r.h, radius, t.surface);
        canvas.fill_rounded_rect(r.x, r.y, r.w, TITLE_H + radius, radius, t.titlebar);
        canvas.fill_rect(r.x, r.y + TITLE_H, r.w, radius, t.surface);

        // Traffic lights: red closes, yellow minimizes, green maximizes.
        let dots = t.traffic_dots();
        let cy = r.y + TITLE_H / 2;
        for (i, c) in dots.iter().enumerate() {
            let cx = r.x + 18 + (i as i32) * 18;
            let alpha = if focused { 255 } else { 120 };
            canvas.fill_circle_alpha(cx as f32, cy as f32, 5.2, *c, alpha);
            if focused {
                let dx = self.mouse_x - cx;
                let dy = self.mouse_y - cy;
                if dx * dx + dy * dy <= TRAFFIC_HIT_R * TRAFFIC_HIT_R {
                    let glyph = match i {
                        0 => "×",
                        1 => "−",
                        _ => "+",
                    };
                    canvas.draw_text_centered(glyph, cx, cy + 4, FontId::Tiny, Rgb::hex(0x1b1b1f));
                }
            }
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

        // Separator and rounded outline go last so widgets can never cover them.
        canvas.fill_rect_alpha(r.x + 2, r.y + TITLE_H, r.w - 4, 1, t.separator, 255);
        let (thickness, color) = if focused { (1.5, t.border) } else { (1.0, t.separator) };
        canvas.stroke_rounded_rect(r.x, r.y, r.w, r.h, radius, thickness, color);
    }

    fn render_launcher(&self, canvas: &mut Canvas<'_>) {
        let t = &self.theme;
        let x = LAUNCHER_X;
        let y = LAUNCHER_Y;
        let w = LAUNCHER_W;
        let row_h = LAUNCHER_ROW_H;
        // Header + one row per item + bottom padding.
        let h = LAUNCHER_HEADER_H + MENU_ITEMS.len() as i32 * row_h + LAUNCHER_PAD;
        let base = Rect::new(x, y, w, h);
        draw_soft_shadow(canvas, base, 12, &[(12, 0, 12), (7, 0, 26)], t.shadow);
        canvas.fill_rounded_rect(x, y, w, h, 12, t.surface);
        canvas.stroke_rounded_rect(x, y, w, h, 12, 1.0, t.border);

        canvas.draw_text("Menu système", x + 14, y + 16, FontId::Small, t.text_muted);
        canvas.fill_rect_alpha(x + 12, y + 26, w - 24, 1, t.separator, 255);

        for (i, item) in MENU_ITEMS.iter().enumerate() {
            let ry = y + LAUNCHER_HEADER_H + i as i32 * row_h;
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

    /// Draw the mouse pointer on top of everything, with a soft outline + shadow.
    fn render_cursor(&self, canvas: &mut Canvas<'_>) {
        // Solid white arrowhead + diagonal tail. Every pixel inside the
        // silhouette is filled; the dark outline and soft shadow are derived
        // from this mask below so the pointer stays crisp at 1x.
        const FILL: [&str; 19] = [
            "F...........",
            "FF..........",
            "FFF.........",
            "FFFF........",
            "FFFFF.......",
            "FFFFFF......",
            "FFFFFFF.....",
            "FFFFFFFF....",
            "FFFFFFFFF...",
            "FFFFFFFFFF..",
            "FFFFFFFFFFF.",
            "FFFFFFF.....",
            "FFF..FFF....",
            "FF...FFF....",
            "F....FFFF...",
            "......FFF...",
            "......FFFF..",
            ".......FFF..",
            ".......FF...",
        ];
        let is_fill = |col: i32, row: i32| -> bool {
            if row < 0 || row >= FILL.len() as i32 || col < 0 || col >= 12 {
                return false;
            }
            FILL[row as usize].as_bytes()[col as usize] == b'F'
        };
        let is_outline = |col: i32, row: i32| -> bool {
            if is_fill(col, row) {
                return false;
            }
            for dy in -1..=1 {
                for dx in -1..=1 {
                    if (dx != 0 || dy != 0) && is_fill(col + dx, row + dy) {
                        return true;
                    }
                }
            }
            false
        };
        let x = self.mouse_x;
        let y = self.mouse_y;
        let fill_col = Rgb::hex(0xffffff);
        let outline_col = Rgb::hex(0x141418);
        for row in -1..=19 {
            for col in -1..=12 {
                if is_fill(col, row) || is_outline(col, row) {
                    canvas.blend(x + col + 1, y + row + 1, Rgb::hex(0x000000), 70);
                }
            }
        }
        for row in -1..=19 {
            for col in -1..=12 {
                if is_fill(col, row) {
                    canvas.blend(x + col, y + row, fill_col, 255);
                } else if is_outline(col, row) {
                    canvas.blend(x + col, y + row, outline_col, 255);
                }
            }
        }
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

    fn buttons(left: bool) -> MouseButtons {
        MouseButtons { left, right: false, middle: false }
    }

    fn click(d: &mut Desktop, info: &SystemInfo, x: i32, y: i32) {
        d.mouse_x = x;
        d.mouse_y = y;
        assert!(d.handle_mouse(MousePacket { dx: 0, dy: 0, buttons: buttons(true) }, info, 0));
        assert!(d.handle_mouse(MousePacket { dx: 0, dy: 0, buttons: buttons(false) }, info, 0));
    }

    #[test]
    fn alt_tab_raises_the_cycled_window() {
        let info = SystemInfo::default();
        let mut d = Desktop::new(1280, 720, Theme::default(), Layout::Azerty, |_| {});
        d.apply(Command::OpenApp(AppKind::Terminal), &info, 0);
        d.apply(Command::OpenApp(AppKind::Calculator), &info, 0);
        assert_eq!(d.focused, Some(1));
        assert_eq!(*d.z_order.last().unwrap(), 1);
        d.handle_key(key(KeyCode::Tab, true), &info, 0);
        // Cycling focus must also raise the newly focused window.
        assert_eq!(d.focused, Some(0));
        assert_eq!(*d.z_order.last().unwrap(), 0);
    }

    #[test]
    fn mouse_click_titlebar_focuses_and_drags() {
        let info = SystemInfo::default();
        let mut d = Desktop::new(1280, 720, Theme::default(), Layout::Azerty, |_| {});
        d.apply(Command::OpenApp(AppKind::Terminal), &info, 0);
        d.apply(Command::OpenApp(AppKind::Calculator), &info, 0);
        let start = d.windows[0].rect;
        // Titlebar area of the back window not covered by the calculator.
        let px = start.x + start.w - 30;
        let py = start.y + 20;
        d.mouse_x = px;
        d.mouse_y = py;
        assert!(d.handle_mouse(MousePacket { dx: 0, dy: 0, buttons: buttons(true) }, &info, 0));
        assert_eq!(d.focused, Some(0));
        assert_eq!(*d.z_order.last().unwrap(), 0);
        // Drag by (+40, +30) while holding the left button.
        assert!(d.handle_mouse(MousePacket { dx: 40, dy: 30, buttons: buttons(true) }, &info, 0));
        let moved = d.windows[0].rect;
        assert_eq!((moved.x, moved.y), (start.x + 40, start.y + 30));
        // Release ends the drag.
        assert!(d.handle_mouse(MousePacket { dx: 0, dy: 0, buttons: buttons(false) }, &info, 0));
        assert!(d.drag.is_none());
    }

    #[test]
    fn mouse_click_calculator_button_enters_digit() {
        let info = SystemInfo::default();
        let mut d = Desktop::new(1280, 720, Theme::default(), Layout::Azerty, |_| {});
        d.apply(Command::OpenApp(AppKind::Calculator), &info, 0);
        let win = &d.windows[0];
        let view = win.state.view(win.content_rect(), &d.theme, &info, d.layout, 0);
        let seven = view
            .iter()
            .find_map(|w| match w {
                Widget::Button { label, rect, .. } if label == "7" => Some(*rect),
                _ => None,
            })
            .expect("calculator 7 button");
        click(&mut d, &info, seven.center_x(), seven.center_y());
        let view = d.windows[0].state.view(
            d.windows[0].content_rect(), &d.theme, &info, d.layout, 0,
        );
        assert!(view.iter().any(|w| matches!(
            w,
            Widget::Label { text, font: FontId::Title, .. } if text == "7"
        )));
    }

    #[test]
    fn mouse_launcher_opens_apps() {
        let info = SystemInfo::default();
        let mut d = Desktop::new(1280, 720, Theme::default(), Layout::Azerty, |_| {});
        click(&mut d, &info, 200, 16); // "Applications"
        assert!(d.menu_open);
        // Row 2 is Calculateur (header 32 + 2 * 32).
        let y = LAUNCHER_Y + LAUNCHER_HEADER_H + 2 * LAUNCHER_ROW_H + 12;
        click(&mut d, &info, LAUNCHER_X + 40, y);
        assert!(!d.menu_open);
        assert_eq!(d.windows.len(), 1);
        assert_eq!(d.windows[0].state.kind(), AppKind::Calculator);
    }

    #[test]
    fn traffic_lights_minimize_maximize_and_close() {
        let info = SystemInfo::default();
        let mut d = Desktop::new(1280, 720, Theme::default(), Layout::Azerty, |_| {});
        d.apply(Command::OpenApp(AppKind::Terminal), &info, 0);
        d.apply(Command::OpenApp(AppKind::Calculator), &info, 0);
        let r = d.windows[1].rect;
        let cy = r.y + TITLE_H / 2;

        // Yellow: minimize the calculator; terminal becomes focused and visible.
        click(&mut d, &info, r.x + 18 + 18, cy);
        assert!(d.windows[1].minimized);
        assert_eq!(d.focused, Some(0));

        // Alt+F3 restores a minimized app and raises it.
        d.handle_key(key(KeyCode::F3, true), &info, 0);
        assert!(!d.windows[1].minimized);
        assert_eq!(d.focused, Some(1));
        assert_eq!(*d.z_order.last().unwrap(), 1);

        // Green: maximize to the work area, then restore previous geometry.
        let before = d.windows[1].rect;
        let r = d.windows[1].rect;
        let cy = r.y + TITLE_H / 2;
        click(&mut d, &info, r.x + 18 + 36, cy);
        assert_eq!(d.windows[1].rect, d.work_area());
        let r = d.windows[1].rect;
        click(&mut d, &info, r.x + 18 + 36, r.y + TITLE_H / 2);
        assert_eq!(d.windows[1].rect, before);

        // Red: closes the focused window and focuses the next visible one.
        let r = d.windows[1].rect;
        click(&mut d, &info, r.x + 18, r.y + TITLE_H / 2);
        assert_eq!(d.windows.len(), 1);
        assert_eq!(d.focused, Some(0));
        assert_eq!(d.windows[0].state.kind(), AppKind::Terminal);
    }

    #[test]
    fn new_windows_are_clamped_to_small_screens() {
        let r = Window::new(AppKind::Settings, 800, 600).rect;
        assert!(r.x >= 0 && r.right() <= 800);
        assert!(r.y >= MENU_H + 4 && r.bottom() <= 600 - 4);
    }
}
