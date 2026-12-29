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
use crate::net::{NetPhase, NetStack};
use crate::power::PowerAction;
use crate::util::{format_uptime, format_utc_hm, TextBuf};
use alloc::string::ToString;
use alloc::vec::Vec;

pub const MENU_H: i32 = 34;
pub const TITLE_H: i32 = 38;
/// Window corner radius (also used for shadows and the focus outline).
/// Deliberately small: the redesign favours crisp editorial edges over
/// rounded cards.
pub const WINDOW_RADIUS: i32 = 5;

/// Launcher geometry (shared by rendering and mouse hit-testing).
const LAUNCHER_X: i32 = 8;
const LAUNCHER_Y: i32 = MENU_H + 6;
const LAUNCHER_W: i32 = 262;
const LAUNCHER_HEADER_H: i32 = 32;
const LAUNCHER_ROW_H: i32 = 32;
const LAUNCHER_PAD: i32 = 8;

/// Clickable hit radius of the monochrome window controls (close, minimize, maximize).
const TRAFFIC_HIT_R: i32 = 9;

/// Power submenu geometry (shared by rendering and mouse hit-testing). It
/// cascades to the right of the launcher and flips left on narrow screens.
const POWER_W: i32 = 238;
const POWER_HEADER_H: i32 = 32;
const POWER_ROW_H: i32 = 36;
const POWER_SEP_H: i32 = 9;
const POWER_PAD: i32 = 6;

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
    Restart,
    Sleep,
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
    pub net: &'a mut NetStack,
    pub log: fn(&str),
}

pub struct Window {
    pub state: AppState,
    pub rect: Rect,
    pub focus_index: usize,
    pub minimized: bool,
    /// Geometry saved before maximize (the `+` control), if maximized.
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
    Power,
}

impl MenuItem {
    const fn label(self) -> &'static str {
        match self {
            Self::App(k) => k.short_title(),
            Self::ToggleTheme => "Basculer le thème",
            Self::ToggleLayout => "Disposition du clavier",
            Self::Power => "Option d'alimentation",
        }
    }
}

const POWER_ITEM_INDEX: usize = 7;

const MENU_ITEMS: [MenuItem; 8] = [
    MenuItem::App(AppKind::About),
    MenuItem::App(AppKind::Terminal),
    MenuItem::App(AppKind::Calculator),
    MenuItem::App(AppKind::Settings),
    MenuItem::App(AppKind::Browser),
    MenuItem::ToggleTheme,
    MenuItem::ToggleLayout,
    MenuItem::Power,
];

/// Entries of the cascading power submenu.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum PowerItem {
    Shutdown,
    Restart,
    Sleep,
    Cancel,
}

impl PowerItem {
    const fn label(self) -> &'static str {
        match self {
            Self::Shutdown => "Éteindre",
            Self::Restart => "Redémarrer",
            Self::Sleep => "Mettre en veille",
            Self::Cancel => "Annuler",
        }
    }
}

const POWER_ITEMS: [PowerItem; 4] = [
    PowerItem::Shutdown,
    PowerItem::Restart,
    PowerItem::Sleep,
    PowerItem::Cancel,
];
const POWER_CANCEL_INDEX: usize = 3;

pub struct Desktop {
    pub windows: Vec<Window>,
    /// Indices into `windows`, back-to-front.
    pub z_order: Vec<usize>,
    pub focused: Option<usize>,
    pub theme: Theme,
    pub layout: Layout,
    pub menu_open: bool,
    pub menu_cursor: usize,
    /// Cascading power submenu; only meaningful while `menu_open` is true.
    pub power_open: bool,
    pub power_cursor: usize,
    pub screen_w: i32,
    pub screen_h: i32,
    pub mouse_x: i32,
    pub mouse_y: i32,
    pub mouse_buttons: MouseButtons,
    drag: Option<DragState>,
    /// Portable network stack owned by the desktop; the kernel pumps frames
    /// into it and apps read status / start HTTP requests through it.
    pub net: NetStack,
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
            power_open: false,
            power_cursor: 0,
            screen_w: width,
            screen_h: height,
            mouse_x: width / 2,
            mouse_y: height / 2,
            mouse_buttons: MouseButtons::default(),
            drag: None,
            net: NetStack::new(),
            log,
        }
    }

    /// Launch the default initial workspace (About + Terminal).
    pub fn init_workspace(&mut self, info: &SystemInfo, ticks: u64) {
        let _ = self.apply(Command::OpenApp(AppKind::About), info, ticks);
        let _ = self.apply(Command::OpenApp(AppKind::Terminal), info, ticks);
    }

    /// Apply a command; power commands return the requested transition so the
    /// kernel can drive the shutdown/restart/sleep screen.
    pub fn apply(&mut self, cmd: Command, info: &SystemInfo, ticks: u64) -> Option<PowerAction> {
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
                None
            }
            Command::CloseFocused => {
                if let Some(pos) = self.focused {
                    self.close_window(pos);
                }
                None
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
                None
            }
            Command::ToggleLayout => {
                self.layout = self.layout.toggle();
                (self.log)("MINIDESIGNOS_LAYOUT_TOGGLED");
                None
            }
            Command::SetAccent(accent) => {
                self.theme = Theme::new(self.theme.mode, accent);
                (self.log)("MINIDESIGNOS_ACCENT_CHANGED");
                None
            }
            Command::Shutdown => {
                (self.log)("MINIDESIGNOS_SHUTDOWN");
                Some(PowerAction::Shutdown)
            }
            Command::Restart => {
                (self.log)("MINIDESIGNOS_RESTART");
                Some(PowerAction::Restart)
            }
            Command::Sleep => {
                (self.log)("MINIDESIGNOS_SLEEP");
                Some(PowerAction::Sleep)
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
        widgets::focus_ids(&win.state.view(
            win.content_rect(),
            &self.theme,
            info,
            self.layout,
            ticks,
            &self.net,
        ))
        .len()
    }

    /// Handle a key press. Returns a power action when the user chose one.
    pub fn handle_key(&mut self, ev: KeyEvent, info: &SystemInfo, ticks: u64) -> Option<PowerAction> {
        if !ev.pressed {
            return None;
        }

        // Power submenu takes priority for navigation keys.
        if self.power_open {
            match ev.key {
                KeyCode::Up => {
                    self.power_cursor = (self.power_cursor + POWER_ITEMS.len() - 1) % POWER_ITEMS.len();
                    return None;
                }
                KeyCode::Down => {
                    self.power_cursor = (self.power_cursor + 1) % POWER_ITEMS.len();
                    return None;
                }
                KeyCode::Right => return None,
                KeyCode::Escape | KeyCode::Left => {
                    // Back out of the submenu; the launcher stays open on the
                    // power entry so a second Escape closes everything.
                    self.power_open = false;
                    self.menu_cursor = POWER_ITEM_INDEX;
                    return None;
                }
                KeyCode::Enter => {
                    let item = POWER_ITEMS[self.power_cursor];
                    if item == PowerItem::Cancel {
                        self.power_open = false;
                        self.menu_cursor = POWER_ITEM_INDEX;
                        return None;
                    }
                    self.close_menus();
                    return self.dispatch_power_item(item, info, ticks);
                }
                _ => {}
            }
        }

        // Launcher menu takes priority for navigation keys.
        if self.menu_open {
            match ev.key {
                KeyCode::Escape | KeyCode::Space if !ev.alt || ev.key == KeyCode::Escape => {
                    self.close_menus();
                    return None;
                }
                KeyCode::Up => {
                    self.menu_cursor = (self.menu_cursor + MENU_ITEMS.len() - 1) % MENU_ITEMS.len();
                    return None;
                }
                KeyCode::Down => {
                    self.menu_cursor = (self.menu_cursor + 1) % MENU_ITEMS.len();
                    return None;
                }
                KeyCode::Right if matches!(MENU_ITEMS[self.menu_cursor], MenuItem::Power) => {
                    self.power_open = true;
                    self.power_cursor = 0;
                    return None;
                }
                KeyCode::Enter => {
                    let item = MENU_ITEMS[self.menu_cursor];
                    if item == MenuItem::Power {
                        self.power_open = true;
                        self.power_cursor = 0;
                        return None;
                    }
                    self.close_menus();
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
                KeyCode::F5 => return self.apply(Command::OpenApp(AppKind::Browser), info, ticks),
                KeyCode::Tab => { self.cycle_focus(ev.shift); return None; }
                KeyCode::Q => return self.apply(Command::CloseFocused, info, ticks),
                KeyCode::M => return self.apply(Command::ToggleTheme, info, ticks),
                KeyCode::L => return self.apply(Command::ToggleLayout, info, ticks),
                KeyCode::Space => {
                    if self.menu_open {
                        self.close_menus();
                    } else {
                        self.menu_open = true;
                        self.power_open = false;
                        self.menu_cursor = 0;
                    }
                    return None;
                }
                KeyCode::Delete => {
                    self.open_power_menu();
                    return None;
                }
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
                        return None;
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
            return None;
        }

        if ev.key == KeyCode::Escape {
            self.close_menus();
            if let Some(pos) = self.focused {
                self.windows[pos].focus_index = 0;
            }
            return None;
        }

        if let Some(pos) = self.focused {
            let win = &mut self.windows[pos];
            let mut ctx = AppContext {
                theme: &mut self.theme,
                layout: &mut self.layout,
                info,
                ticks,
                focus_index: &mut win.focus_index,
                net: &mut self.net,
                log: self.log,
            };
            let cmd = win.state.on_key(ev, &mut ctx);
            if let Some(cmd) = cmd {
                return self.apply(cmd, info, ticks);
            }
        }
        None
    }

    /// Handle one decoded mouse packet. Returns a power action when clicked.
    pub fn handle_mouse(&mut self, packet: MousePacket, info: &SystemInfo, ticks: u64) -> Option<PowerAction> {
        let prev_left = self.mouse_buttons.left;
        let left_pressed = packet.buttons.left && !prev_left;
        self.mouse_buttons = packet.buttons;
        self.mouse_x = (self.mouse_x + packet.dx).clamp(0, (self.screen_w - 1).max(0));
        self.mouse_y = (self.mouse_y + packet.dy).clamp(0, (self.screen_h - 1).max(0));
        if self.power_open {
            if let Some(idx) = self.power_item_at(self.mouse_x, self.mouse_y) {
                self.power_cursor = idx;
            }
        }
        if self.menu_open {
            if let Some(idx) = self.launcher_item_at(self.mouse_x, self.mouse_y) {
                // While the submenu is open keep the power row highlighted
                // unless the pointer deliberately moves to another row.
                if !self.power_open || idx == POWER_ITEM_INDEX {
                    self.menu_cursor = idx;
                }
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
                return None;
            }
        } else {
            self.drag = None;
        }

        if left_pressed {
            return self.on_mouse_press(info, ticks);
        }
        None
    }

    fn close_menus(&mut self) {
        self.menu_open = false;
        self.power_open = false;
    }

    fn open_launcher(&mut self) {
        self.menu_open = true;
        self.power_open = false;
        self.menu_cursor = 0;
    }

    /// Open the launcher focused on "Option d'alimentation" and expand its
    /// cascading submenu (Alt+Suppr, or activating that launcher row).
    fn open_power_menu(&mut self) {
        self.menu_open = true;
        self.menu_cursor = POWER_ITEM_INDEX;
        self.power_open = true;
        self.power_cursor = 0;
        (self.log)("MINIDESIGNOS_POWER_MENU");
    }

    fn power_menu_rect(&self) -> Rect {
        let h = POWER_HEADER_H + POWER_ITEMS.len() as i32 * POWER_ROW_H + POWER_SEP_H + POWER_PAD;
        let x = if LAUNCHER_X + LAUNCHER_W + 6 + POWER_W + 8 <= self.screen_w {
            LAUNCHER_X + LAUNCHER_W + 6
        } else {
            (LAUNCHER_X - POWER_W - 6).max(8)
        };
        let anchor = LAUNCHER_Y + LAUNCHER_HEADER_H + POWER_ITEM_INDEX as i32 * LAUNCHER_ROW_H - 6;
        let top = MENU_H + 4;
        let max_y = (self.screen_h - h - 8).max(top);
        let y = anchor.clamp(top, max_y);
        Rect::new(x, y, POWER_W, h)
    }

    fn power_row_y(&self, i: usize) -> i32 {
        let extra = if i >= POWER_CANCEL_INDEX { POWER_SEP_H } else { 0 };
        self.power_menu_rect().y + POWER_HEADER_H + i as i32 * POWER_ROW_H + extra
    }

    fn power_item_at(&self, mx: i32, my: i32) -> Option<usize> {
        let r = self.power_menu_rect();
        if mx < r.x + 6 || mx >= r.right() - 6 {
            return None;
        }
        for i in 0..POWER_ITEMS.len() {
            let ry = self.power_row_y(i);
            if my >= ry && my < ry + POWER_ROW_H - 4 {
                return Some(i);
            }
        }
        None
    }

    fn applications_rect(&self) -> Rect {
        // Covers the "Applications" label in the menu bar.
        Rect::new(140, 0, 124, MENU_H)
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

    fn on_mouse_press(&mut self, info: &SystemInfo, ticks: u64) -> Option<PowerAction> {
        let mx = self.mouse_x;
        let my = self.mouse_y;

        // Menu bar: clicking "Applications" toggles the launcher.
        if my < MENU_H {
            if self.applications_rect().contains(mx, my) {
                if self.menu_open {
                    self.close_menus();
                } else {
                    self.open_launcher();
                }
            } else if self.menu_open || self.power_open {
                self.close_menus();
            }
            return None;
        }

        // The cascading power submenu is drawn above the launcher and captures
        // clicks first.
        if self.power_open {
            if let Some(idx) = self.power_item_at(mx, my) {
                let item = POWER_ITEMS[idx];
                self.power_cursor = idx;
                if item == PowerItem::Cancel {
                    self.power_open = false;
                    self.menu_cursor = POWER_ITEM_INDEX;
                    return None;
                }
                self.close_menus();
                return self.dispatch_power_item(item, info, ticks);
            }
            if self.launcher_item_at(mx, my).is_none() {
                // Clicking outside both menus dismisses them without clicking through.
                self.close_menus();
                return None;
            }
        }

        // An open launcher captures the click.
        if self.menu_open {
            if let Some(idx) = self.launcher_item_at(mx, my) {
                let item = MENU_ITEMS[idx];
                self.menu_cursor = idx;
                if item == MenuItem::Power {
                    if self.power_open {
                        self.power_open = false;
                    } else {
                        self.power_open = true;
                        self.power_cursor = 0;
                        (self.log)("MINIDESIGNOS_POWER_MENU");
                    }
                    return None;
                }
                self.close_menus();
                return self.dispatch_menu_item(item, info, ticks);
            }
            // Clicking outside dismisses the menu without clicking through.
            self.close_menus();
            return None;
        }

        let Some(pos) = self.window_at(mx, my) else {
            return None;
        };
        let r = self.windows[pos].rect;
        // Clicking anywhere in a window focuses and raises it.
        self.focus_window(pos);

        // Titlebar: monochrome controls first, then window drag.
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
                    return None;
                }
            }
            self.drag = Some(DragState {
                window: pos,
                grab_dx: mx - r.x,
                grab_dy: my - r.y,
            });
            return None;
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
    ) -> Option<PowerAction> {
        let content = self.windows[pos].content_rect();
        if !content.contains(mx, my) {
            return None;
        }
        // Give the app first refusal on content clicks (web page links).
        let handled = {
            let win = &mut self.windows[pos];
            let mut ctx = AppContext {
                theme: &mut self.theme,
                layout: &mut self.layout,
                info,
                ticks,
                focus_index: &mut win.focus_index,
                net: &mut self.net,
                log: self.log,
            };
            win.state.on_click(mx, my, &mut ctx)
        };
        if handled {
            return None;
        }
        // Build the current view to find the focusable widget under the pointer.
        let view = {
            let win = &self.windows[pos];
            win.state.view(win.content_rect(), &self.theme, info, self.layout, ticks, &self.net)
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
            return None;
        };
        self.windows[pos].focus_index = idx;
        if !is_button {
            return None;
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
                net: &mut self.net,
                log: self.log,
            };
            win.state.on_key(ev, &mut ctx)
        };
        match cmd {
            Some(cmd) => self.apply(cmd, info, ticks),
            None => None,
        }
    }

    fn dispatch_menu_item(&mut self, item: MenuItem, info: &SystemInfo, ticks: u64) -> Option<PowerAction> {
        match item {
            MenuItem::App(kind) => self.apply(Command::OpenApp(kind), info, ticks),
            MenuItem::ToggleTheme => self.apply(Command::ToggleTheme, info, ticks),
            MenuItem::ToggleLayout => self.apply(Command::ToggleLayout, info, ticks),
            MenuItem::Power => {
                self.open_power_menu();
                None
            }
        }
    }

    fn dispatch_power_item(&mut self, item: PowerItem, info: &SystemInfo, ticks: u64) -> Option<PowerAction> {
        match item {
            PowerItem::Shutdown => self.apply(Command::Shutdown, info, ticks),
            PowerItem::Restart => self.apply(Command::Restart, info, ticks),
            PowerItem::Sleep => self.apply(Command::Sleep, info, ticks),
            PowerItem::Cancel => None,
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
            if self.power_open {
                self.render_power_menu(canvas);
            }
        }
        self.render_cursor(canvas);
    }

    fn render_menu_bar(&self, canvas: &mut Canvas<'_>, info: &SystemInfo, ticks: u64) {
        let t = &self.theme;
        let base = Rect::new(0, 0, 0, MENU_H);
        let baseline_body = widgets::baseline(base, FontId::Body);
        let baseline_small = widgets::baseline(base, FontId::Small);
        let baseline_tiny = widgets::baseline(base, FontId::Tiny);

        canvas.fill_rect(0, 0, self.screen_w, MENU_H, t.bar);
        canvas.fill_rect_alpha(0, MENU_H - 1, self.screen_w, 1, t.border, 255);

        // Left: emblem + wordmark, hairline rule, Applications menu.
        canvas.draw_logo(17.0, MENU_H as f32 / 2.0, 17.0, t.accent_color, t.accent_text);
        canvas.draw_text("MiniDesignOS", 32, baseline_small, FontId::Small, t.text);
        let rule_x = 32 + font::text_width("MiniDesignOS", FontId::Small) + 14;
        canvas.fill_rect_alpha(rule_x, 9, 1, MENU_H - 18, t.separator, 255);
        let apps_x = rule_x + 14;
        canvas.draw_text(
            "Applications",
            apps_x,
            baseline_body,
            FontId::Body,
            if self.menu_open { t.accent_color } else { t.text },
        );
        if self.menu_open {
            let w = font::text_width("Applications", FontId::Body);
            canvas.fill_rect_alpha(apps_x, MENU_H - 5, w, 2, t.accent_color, 255);
        }

        // Right-aligned status cluster, laid out from measured text widths.
        let mode_label = t.mode.label();
        let mode_x = self.screen_w - 16 - font::text_width(mode_label, FontId::Small);
        canvas.draw_text(mode_label, mode_x, baseline_small, FontId::Small, t.text_muted);

        let status = self.net.status();
        let (net_label, net_color, has_dot) = match status.phase {
            NetPhase::Online => ("En ligne", t.accent_color, true),
            NetPhase::Dhcp => ("Connexion…", t.text_muted, true),
            NetPhase::Failed => ("Réseau indisponible", t.text_muted, false),
            NetPhase::Offline => {
                if status.present {
                    ("Hors ligne", t.text_muted, false)
                } else {
                    ("Sans réseau", t.text_muted, false)
                }
            }
        };
        let net_w = font::text_width(net_label, FontId::Small);
        let net_text_x = mode_x - 18 - net_w;
        canvas.draw_text(net_label, net_text_x, baseline_small, FontId::Small, if has_dot { net_color } else { t.text_muted });
        let separator_x = net_text_x - 12;
        if has_dot {
            canvas.fill_circle((separator_x - 6) as f32, MENU_H as f32 / 2.0, 2.6, net_color);
        }

        let layout_label = self.layout.label();
        let layout_x = separator_x - 14 - font::text_width(layout_label, FontId::Tiny);
        canvas.draw_text(layout_label, layout_x, baseline_tiny, FontId::Tiny, t.text_muted);

        let mut clock_buf = TextBuf::<16>::new();
        let (clock_text, clock_color) = match self.net.current_unix(ticks) {
            Some(unix) => {
                let hm = format_utc_hm(unix, &mut clock_buf);
                (alloc::format!("{} UTC", hm), t.text)
            }
            None => ("--:-- UTC".to_string(), t.text_muted),
        };
        let clock_x = layout_x - 14 - font::text_width(&clock_text, FontId::Small);
        canvas.draw_text(&clock_text, clock_x, baseline_small, FontId::Small, clock_color);

        let mut buf = TextBuf::<32>::new();
        let uptime = format_uptime(ticks.saturating_sub(info.boot_ticks), &mut buf);
        let up_x = clock_x - 14 - font::text_width(uptime, FontId::Small);
        canvas.draw_text(uptime, up_x, baseline_small, FontId::Small, t.text);
    }

    fn render_window(&self, canvas: &mut Canvas<'_>, win: &Window, focused: bool, info: &SystemInfo, ticks: u64) {
        let t = &self.theme;
        let r = win.rect;
        let radius = WINDOW_RADIUS;

        // Restrained shadow: a crisp offset edge rather than a milky glow.
        let shadow_col = if t.mode == ThemeMode::Dark {
            Rgb::hex(0x000000)
        } else {
            t.shadow
        };
        let layers = [
            (4, 2, if t.mode == ThemeMode::Dark { 26 } else { 16 }),
            (2, 1, if t.mode == ThemeMode::Dark { 20 } else { 12 }),
        ];
        draw_soft_shadow(canvas, r, radius, &layers, shadow_col);

        // Flat paper surface with a compact title strip.
        canvas.fill_rounded_rect(r.x, r.y, r.w, r.h, radius, t.surface);
        canvas.fill_rounded_rect(r.x, r.y, r.w, TITLE_H + radius, radius, t.titlebar);
        canvas.fill_rect(r.x, r.y + TITLE_H, r.w, radius, t.surface);

        // Monochrome window controls (close, minimize, maximize). Same hit
        // targets as before but drawn as small square buttons with glyphs.
        let cy = r.y + TITLE_H / 2;
        for i in 0..3 {
            let cx = r.x + 18 + i * 18;
            let dx = self.mouse_x - cx;
            let dy = self.mouse_y - cy;
            let hovered = focused && dx * dx + dy * dy <= TRAFFIC_HIT_R * TRAFFIC_HIT_R;
            if hovered {
                canvas.fill_rounded_rect(cx - 10, cy - 10, 20, 20, 3, t.button_hover);
            }
            let glyph = match i {
                0 => "×",
                1 => "−",
                _ => "+",
            };
            let glyph_col = if hovered {
                t.text
            } else if focused {
                t.control_glyph()
            } else {
                t.separator
            };
            canvas.draw_text_centered(glyph, cx, cy + 4, FontId::Small, glyph_col);
        }

        // Left-aligned editorial title, with a small kind marker.
        let title = win.state.kind().title();
        let title_x = r.x + 68;
        canvas.fill_rect_alpha(title_x - 10, cy - 5, 2, 10, if focused { t.accent_color } else { t.separator }, 255);
        canvas.draw_text(
            title,
            title_x,
            widgets::baseline(Rect::new(0, r.y, 0, TITLE_H), FontId::Small),
            FontId::Small,
            if focused { t.text } else { t.text_muted },
        );

        // Clip to content area and render the app's widgets.
        canvas.set_clip(win.content_rect());
        let view = win.state.view(win.content_rect(), t, info, self.layout, ticks, &self.net);
        let focus_ids = widgets::focus_ids(&view);
        let active_id = focus_ids.get(win.focus_index).copied();
        for w in &view {
            let is_focused = focused && active_id.is_some() && w.focus_id() == active_id;
            widgets::render(canvas, t, w, is_focused);
        }
        canvas.reset_clip();

        // Hairline title separator, outline, and an accent rule on the focused window.
        canvas.fill_rect_alpha(r.x + 1, r.y + TITLE_H, r.w - 2, 1, t.separator, 255);
        if focused {
            canvas.fill_rect_alpha(r.x + radius, r.y + 1, r.w - radius * 2, 2, t.accent_color, 255);
        }
        let (thickness, color) = if focused { (1.0, t.border) } else { (1.0, t.separator) };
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
        draw_soft_shadow(canvas, base, 5, &[(5, 1, 18), (2, 0, 14)], t.shadow);
        canvas.fill_rounded_rect(x, y, w, h, 5, t.surface);
        canvas.stroke_rounded_rect(x, y, w, h, 5, 1.0, t.border);

        canvas.draw_text("Applications", x + 14, y + 16, FontId::Small, t.text_muted);
        canvas.draw_text_right(
            "Échap pour fermer",
            x + w - 14,
            y + 16,
            FontId::Tiny,
            t.text_muted,
        );
        canvas.fill_rect_alpha(x + 12, y + 26, w - 24, 1, t.separator, 255);

        for (i, item) in MENU_ITEMS.iter().enumerate() {
            let ry = y + LAUNCHER_HEADER_H + i as i32 * row_h;
            let row_rect = Rect::new(0, ry, 0, row_h - 2);
            let active = i == self.menu_cursor || (self.power_open && i == POWER_ITEM_INDEX);
            if active {
                canvas.fill_rounded_rect(x + 6, ry, w - 12, row_h - 2, 3, t.accent_color);
            }
            let (label_col, hint_col) = if active {
                (t.accent_text, t.accent_text)
            } else {
                (t.text, t.text_muted)
            };
            canvas.draw_text(item.label(), x + 18, widgets::baseline(row_rect, FontId::Body), FontId::Body, label_col);
            let hint = match item {
                MenuItem::App(AppKind::About) => "Alt+F1",
                MenuItem::App(AppKind::Terminal) => "Alt+F2",
                MenuItem::App(AppKind::Calculator) => "Alt+F3",
                MenuItem::App(AppKind::Settings) => "Alt+F4",
                MenuItem::App(AppKind::Browser) => "Alt+F5",
                MenuItem::ToggleTheme => "Alt+M",
                MenuItem::ToggleLayout => "Alt+L",
                MenuItem::Power => "Alt+Suppr",
            };
            canvas.draw_text_right(hint, x + w - 18, widgets::baseline(row_rect, FontId::Small), FontId::Small, hint_col);
        }
    }

    /// Cascading power submenu: Éteindre, Redémarrer, Mettre en veille, Annuler.
    fn render_power_menu(&self, canvas: &mut Canvas<'_>) {
        let t = &self.theme;
        let r = self.power_menu_rect();
        draw_soft_shadow(canvas, r, 5, &[(5, 1, 18), (2, 0, 14)], t.shadow);
        canvas.fill_rounded_rect(r.x, r.y, r.w, r.h, 5, t.surface);
        canvas.stroke_rounded_rect(r.x, r.y, r.w, r.h, 5, 1.0, t.border);

        canvas.draw_text("Alimentation", r.x + 14, r.y + 21, FontId::Small, t.text_muted);
        canvas.fill_rect_alpha(r.x + 12, r.y + 28, r.w - 24, 1, t.separator, 255);

        for (i, item) in POWER_ITEMS.iter().enumerate() {
            let ry = self.power_row_y(i);
            let row = Rect::new(r.x + 6, ry, r.w - 12, POWER_ROW_H - 4);
            let active = i == self.power_cursor;
            if active {
                canvas.fill_rounded_rect(row.x, row.y, row.w, row.h, 3, t.accent_color);
            }
            if i == POWER_CANCEL_INDEX {
                // Hairline separator above "Annuler".
                let sep_y = ry - (POWER_SEP_H + 1) / 2;
                canvas.fill_rect_alpha(r.x + 12, sep_y, r.w - 24, 1, t.separator, 255);
            }
            let text_col = if active {
                t.accent_text
            } else if item == &PowerItem::Cancel {
                t.text_muted
            } else {
                t.text
            };
            let muted_col = if active { t.accent_text } else { t.text_muted };
            let baseline = widgets::baseline(row, FontId::Body);
            // Editorial numbering instead of coloured macOS-style dots.
            if i != POWER_CANCEL_INDEX {
                let mut num = TextBuf::<4>::new();
                let _ = core::fmt::Write::write_fmt(&mut num, format_args!("{}", i + 1));
                canvas.draw_text(num.as_str(), row.x + 12, baseline, FontId::Small, muted_col);
            }
            let label_x = if i == POWER_CANCEL_INDEX { row.x + 16 } else { row.x + 32 };
            canvas.draw_text(item.label(), label_x, baseline, FontId::Body, text_col);
        }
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

    fn buttons(left: bool) -> MouseButtons {
        MouseButtons { left, right: false, middle: false }
    }

    /// Press then release the left mouse button at `(x, y)`. Returns the
    /// power action produced by the press, if any.
    fn click(d: &mut Desktop, info: &SystemInfo, x: i32, y: i32) -> Option<PowerAction> {
        d.mouse_x = x;
        d.mouse_y = y;
        let action = d.handle_mouse(MousePacket { dx: 0, dy: 0, buttons: buttons(true) }, info, 0);
        assert_eq!(
            d.handle_mouse(MousePacket { dx: 0, dy: 0, buttons: buttons(false) }, info, 0),
            None
        );
        action
    }

    #[test]
    fn shortcuts_launch_and_close() {
        let info = SystemInfo::default();
        let mut d = Desktop::new(1280, 720, Theme::default(), Layout::Azerty, |_| {});
        assert_eq!(d.handle_key(key(KeyCode::F2, true), &info, 0), None);
        assert_eq!(d.windows.len(), 1);
        assert_eq!(d.windows[0].state.kind(), AppKind::Terminal);
        assert_eq!(d.handle_key(key(KeyCode::F3, true), &info, 0), None);
        assert_eq!(d.windows.len(), 2);
        assert_eq!(d.handle_key(key(KeyCode::Q, true), &info, 0), None);
        assert_eq!(d.windows.len(), 1);
        assert_eq!(d.windows[0].state.kind(), AppKind::Terminal);
        // Closing the last window then pressing Alt+Q again with no focused
        // window must not be mistaken for a shutdown.
        assert_eq!(d.handle_key(key(KeyCode::Q, true), &info, 0), None);
        assert!(d.windows.is_empty());
        assert_eq!(d.handle_key(key(KeyCode::Q, true), &info, 0), None);
    }

    #[test]
    fn theme_and_layout_toggle() {
        let info = SystemInfo::default();
        let mut d = Desktop::new(1280, 720, Theme::default(), Layout::Azerty, |_| {});
        assert_eq!(d.theme.mode, ThemeMode::Light);
        assert_eq!(d.theme.accent, Accent::Coral);
        assert_eq!(d.handle_key(key(KeyCode::M, true), &info, 0), None);
        assert_eq!(d.theme.mode, ThemeMode::Dark);
        // Toggling the mode must refresh the actual palette colors.
        let expected = Theme::new(ThemeMode::Dark, Accent::Coral);
        assert_eq!(d.theme.canvas, expected.canvas);
        assert_eq!(d.theme.surface, expected.surface);
        assert_eq!(d.theme.text, expected.text);
        assert_eq!(d.handle_key(key(KeyCode::L, true), &info, 0), None);
        assert_eq!(d.layout, Layout::Qwerty);
    }

    #[test]
    fn power_option_replaces_shutdown_in_launcher() {
        assert!(MENU_ITEMS.iter().any(|i| i.label() == "Option d'alimentation"));
        assert!(!MENU_ITEMS.iter().any(|i| i.label() == "Éteindre le système"));
        assert_eq!(MENU_ITEMS[POWER_ITEM_INDEX], MenuItem::Power);
        let labels: Vec<&str> = POWER_ITEMS.iter().map(|p| p.label()).collect();
        assert_eq!(labels, ["Éteindre", "Redémarrer", "Mettre en veille", "Annuler"]);
    }

    #[test]
    fn power_menu_keyboard_navigation_and_actions() {
        let info = SystemInfo::default();
        let mut d = Desktop::new(1280, 720, Theme::default(), Layout::Azerty, |_| {});

        // Launcher: navigating to the power row and pressing Enter expands
        // the submenu instead of shutting down immediately.
        assert_eq!(d.handle_key(key(KeyCode::Space, true), &info, 0), None);
        assert!(d.menu_open && !d.power_open);
        assert_eq!(d.menu_cursor, 0);
        assert_eq!(d.handle_key(key(KeyCode::Down, false), &info, 0), None);
        assert_eq!(d.menu_cursor, 1);
        for _ in 0..6 {
            assert_eq!(d.handle_key(key(KeyCode::Down, false), &info, 0), None);
        }
        assert_eq!(d.menu_cursor, POWER_ITEM_INDEX);
        assert_eq!(d.handle_key(key(KeyCode::Enter, false), &info, 0), None);
        assert!(d.menu_open && d.power_open);
        assert_eq!(d.power_cursor, 0);

        // Éteindre (index 0) returns Shutdown and closes both menus.
        assert_eq!(d.handle_key(key(KeyCode::Enter, false), &info, 0), Some(PowerAction::Shutdown));
        assert!(!d.menu_open && !d.power_open);

        // Alt+Suppr opens the power submenu directly.
        assert_eq!(d.handle_key(key(KeyCode::Delete, true), &info, 0), None);
        assert!(d.menu_open && d.power_open);
        assert_eq!((d.menu_cursor, d.power_cursor), (POWER_ITEM_INDEX, 0));

        // Down -> Redémarrer.
        assert_eq!(d.handle_key(key(KeyCode::Down, false), &info, 0), None);
        assert_eq!(d.power_cursor, 1);
        assert_eq!(d.handle_key(key(KeyCode::Enter, false), &info, 0), Some(PowerAction::Restart));
        assert!(!d.menu_open && !d.power_open);

        // Down x2 -> Mettre en veille.
        assert_eq!(d.handle_key(key(KeyCode::Delete, true), &info, 0), None);
        assert_eq!(d.handle_key(key(KeyCode::Down, false), &info, 0), None);
        assert_eq!(d.handle_key(key(KeyCode::Down, false), &info, 0), None);
        assert_eq!(d.power_cursor, 2);
        assert_eq!(d.handle_key(key(KeyCode::Enter, false), &info, 0), Some(PowerAction::Sleep));

        // Escape only closes the submenu; the launcher stays open on the power row.
        assert_eq!(d.handle_key(key(KeyCode::Delete, true), &info, 0), None);
        assert_eq!(d.power_cursor, 0);
        assert_eq!(d.handle_key(key(KeyCode::Escape, false), &info, 0), None);
        assert!(d.menu_open && !d.power_open);
        assert_eq!(d.menu_cursor, POWER_ITEM_INDEX);
        // Right arrow reopens the submenu from the power row.
        assert_eq!(d.handle_key(key(KeyCode::Right, false), &info, 0), None);
        assert!(d.power_open);
        // Left backs out again, second Escape closes the launcher.
        assert_eq!(d.handle_key(key(KeyCode::Left, false), &info, 0), None);
        assert!(d.menu_open && !d.power_open);
        assert_eq!(d.handle_key(key(KeyCode::Escape, false), &info, 0), None);
        assert!(!d.menu_open && !d.power_open);

        // Annuler (index 3) closes only the submenu.
        assert_eq!(d.handle_key(key(KeyCode::Delete, true), &info, 0), None);
        for _ in 0..3 {
            assert_eq!(d.handle_key(key(KeyCode::Down, false), &info, 0), None);
        }
        assert_eq!(d.power_cursor, 3);
        assert_eq!(d.handle_key(key(KeyCode::Enter, false), &info, 0), None);
        assert!(d.menu_open && !d.power_open);
        // Alt+Space closes the remaining launcher instead of leaving stale state.
        assert_eq!(d.handle_key(key(KeyCode::Space, true), &info, 0), None);
        assert!(!d.menu_open && !d.power_open);
    }

    #[test]
    fn power_menu_mouse_clicks_trigger_actions() {
        let info = SystemInfo::default();
        let mut d = Desktop::new(1280, 720, Theme::default(), Layout::Azerty, |_| {});
        let row_y = LAUNCHER_Y + LAUNCHER_HEADER_H + POWER_ITEM_INDEX as i32 * LAUNCHER_ROW_H + 12;
        let power_x = LAUNCHER_X + 40;
        let rect = d.power_menu_rect();
        // The submenu cascades to the right of the launcher on 1280x720.
        assert!(rect.x >= LAUNCHER_X + LAUNCHER_W);
        assert!(rect.right() <= 1280 && rect.y >= MENU_H);
        let sub_x = rect.x + 60;
        let y0 = d.power_row_y(0) + POWER_ROW_H / 2;
        let y1 = d.power_row_y(1) + POWER_ROW_H / 2;
        let y2 = d.power_row_y(2) + POWER_ROW_H / 2;
        let y3 = d.power_row_y(3) + POWER_ROW_H / 2;

        // Clicking "Option d'alimentation" opens the submenu and keeps the launcher.
        assert_eq!(click(&mut d, &info, 200, 16), None);
        assert!(d.menu_open && !d.power_open);
        assert_eq!(click(&mut d, &info, power_x, row_y), None);
        assert!(d.menu_open && d.power_open);
        assert_eq!(d.power_cursor, 0);

        // Éteindre.
        assert_eq!(click(&mut d, &info, sub_x, y0), Some(PowerAction::Shutdown));
        assert!(!d.menu_open && !d.power_open);

        // Redémarrer.
        click(&mut d, &info, 200, 16);
        click(&mut d, &info, power_x, row_y);
        assert_eq!(click(&mut d, &info, sub_x, y1), Some(PowerAction::Restart));
        assert!(!d.menu_open && !d.power_open);

        // Mettre en veille.
        click(&mut d, &info, 200, 16);
        click(&mut d, &info, power_x, row_y);
        assert_eq!(click(&mut d, &info, sub_x, y2), Some(PowerAction::Sleep));
        assert!(!d.menu_open && !d.power_open);

        // Annuler closes the submenu only.
        click(&mut d, &info, 200, 16);
        click(&mut d, &info, power_x, row_y);
        assert_eq!(click(&mut d, &info, sub_x, y3), None);
        assert!(d.menu_open && !d.power_open);

        // Clicking the power row toggles the submenu open and closed.
        click(&mut d, &info, power_x, row_y);
        assert!(d.power_open);
        click(&mut d, &info, power_x, row_y);
        assert!(!d.power_open);
        click(&mut d, &info, power_x, row_y);
        assert!(d.power_open);

        // Clicking outside both menus dismisses them without clicking through.
        click(&mut d, &info, 900, 650);
        assert!(!d.menu_open && !d.power_open);

        // The Applications button closes an open submenu too.
        click(&mut d, &info, 200, 16);
        click(&mut d, &info, power_x, row_y);
        assert!(d.power_open);
        click(&mut d, &info, 200, 16);
        assert!(!d.menu_open && !d.power_open);
    }

    #[test]
    fn alt_tab_raises_the_cycled_window() {
        let info = SystemInfo::default();
        let mut d = Desktop::new(1280, 720, Theme::default(), Layout::Azerty, |_| {});
        let _ = d.apply(Command::OpenApp(AppKind::Terminal), &info, 0);
        let _ = d.apply(Command::OpenApp(AppKind::Calculator), &info, 0);
        assert_eq!(d.focused, Some(1));
        assert_eq!(*d.z_order.last().unwrap(), 1);
        assert_eq!(d.handle_key(key(KeyCode::Tab, true), &info, 0), None);
        // Cycling focus must also raise the newly focused window.
        assert_eq!(d.focused, Some(0));
        assert_eq!(*d.z_order.last().unwrap(), 0);
    }

    #[test]
    fn mouse_click_titlebar_focuses_and_drags() {
        let info = SystemInfo::default();
        let mut d = Desktop::new(1280, 720, Theme::default(), Layout::Azerty, |_| {});
        let _ = d.apply(Command::OpenApp(AppKind::Terminal), &info, 0);
        let _ = d.apply(Command::OpenApp(AppKind::Calculator), &info, 0);
        let start = d.windows[0].rect;
        // Titlebar area of the back window not covered by the calculator.
        let px = start.x + start.w - 30;
        let py = start.y + 20;
        d.mouse_x = px;
        d.mouse_y = py;
        assert_eq!(
            d.handle_mouse(MousePacket { dx: 0, dy: 0, buttons: buttons(true) }, &info, 0),
            None
        );
        assert_eq!(d.focused, Some(0));
        assert_eq!(*d.z_order.last().unwrap(), 0);
        // Drag by (+40, +30) while holding the left button.
        assert_eq!(
            d.handle_mouse(MousePacket { dx: 40, dy: 30, buttons: buttons(true) }, &info, 0),
            None
        );
        let moved = d.windows[0].rect;
        assert_eq!((moved.x, moved.y), (start.x + 40, start.y + 30));
        // Release ends the drag.
        assert_eq!(
            d.handle_mouse(MousePacket { dx: 0, dy: 0, buttons: buttons(false) }, &info, 0),
            None
        );
        assert!(d.drag.is_none());
    }

    #[test]
    fn mouse_click_calculator_button_enters_digit() {
        let info = SystemInfo::default();
        let mut d = Desktop::new(1280, 720, Theme::default(), Layout::Azerty, |_| {});
        let _ = d.apply(Command::OpenApp(AppKind::Calculator), &info, 0);
        let win = &d.windows[0];
        let view = win.state.view(win.content_rect(), &d.theme, &info, d.layout, 0, &d.net);
        let seven = view
            .iter()
            .find_map(|w| match w {
                Widget::Button { label, rect, .. } if label == "7" => Some(*rect),
                _ => None,
            })
            .expect("calculator 7 button");
        assert_eq!(click(&mut d, &info, seven.center_x(), seven.center_y()), None);
        let view = d.windows[0].state.view(
            d.windows[0].content_rect(), &d.theme, &info, d.layout, 0, &d.net,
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
    fn window_controls_minimize_maximize_and_close() {
        let info = SystemInfo::default();
        let mut d = Desktop::new(1280, 720, Theme::default(), Layout::Azerty, |_| {});
        let _ = d.apply(Command::OpenApp(AppKind::Terminal), &info, 0);
        let _ = d.apply(Command::OpenApp(AppKind::Calculator), &info, 0);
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

    #[test]
    fn power_menu_stays_on_screen_on_narrow_displays() {
        let d = Desktop::new(640, 480, Theme::default(), Layout::Azerty, |_| {});
        let r = d.power_menu_rect();
        assert!(r.x >= 8 && r.right() <= 640, "narrow power menu: {r:?}");
        assert!(r.y >= MENU_H + 4 && r.bottom() <= 480 - 8, "tall power menu: {r:?}");
    }
}
