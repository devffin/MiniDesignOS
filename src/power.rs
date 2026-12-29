//! Power actions and their full-screen transition screens.
//!
//! Shutdown and restart show a short progress sequence before the kernel
//! asks the firmware to power off or reset; sleep dims the display until a
//! key press or mouse click wakes the desktop.

use crate::gfx::canvas::Canvas;
use crate::gfx::color::Rgb;
use crate::gfx::font::FontId;
use crate::gfx::theme::{Theme, ThemeMode};

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum PowerAction {
    Shutdown,
    Restart,
    Sleep,
}

impl PowerAction {
    pub const fn label(self) -> &'static str {
        match self {
            Self::Shutdown => "Extinction",
            Self::Restart => "Redémarrage",
            Self::Sleep => "Veille",
        }
    }
}

/// Duration of the shutdown/restart transition at 100 Hz PIT ticks (2 s).
pub const POWER_SCREEN_TICKS: u64 = 200;

const SHUTDOWN_STEPS: [&str; 3] = [
    "Fermeture de la session",
    "Arrêt des applications",
    "Extinction du système",
];

const RESTART_STEPS: [&str; 3] = [
    "Fermeture de la session",
    "Préparation du redémarrage",
    "Redémarrage du système",
];

/// Animated shutdown or restart screen.
pub struct PowerScreen {
    pub action: PowerAction,
    pub start_tick: u64,
    pub duration_ticks: u64,
}

impl PowerScreen {
    pub fn new(action: PowerAction, start_tick: u64) -> Self {
        Self {
            action,
            start_tick,
            duration_ticks: POWER_SCREEN_TICKS,
        }
    }

    fn raw_progress(&self, ticks: u64) -> u8 {
        let elapsed = ticks.saturating_sub(self.start_tick);
        ((elapsed * 255) / self.duration_ticks.max(1)).min(255) as u8
    }

    /// Eased progress in `0..=255` (smoothstep, so the bar accelerates then
    /// settles instead of stopping abruptly).
    pub fn progress(&self, ticks: u64) -> u8 {
        let t = self.raw_progress(ticks) as u32;
        let eased = (t * t * (3 * 255 - 2 * t)) / (255 * 255);
        eased.min(255) as u8
    }

    pub fn finished(&self, ticks: u64) -> bool {
        ticks.saturating_sub(self.start_tick) >= self.duration_ticks
    }

    pub fn step_label(&self, ticks: u64) -> &'static str {
        let raw = self.raw_progress(ticks) as usize;
        let steps: &[&str; 3] = match self.action {
            PowerAction::Restart => &RESTART_STEPS,
            _ => &SHUTDOWN_STEPS,
        };
        let idx = ((raw * steps.len()) / 256).min(steps.len() - 1);
        steps[idx]
    }

    pub fn render(&self, canvas: &mut Canvas<'_>, ticks: u64, theme: &Theme, version: &str) {
        match self.action {
            PowerAction::Sleep => render_sleep(canvas, ticks, theme, version),
            PowerAction::Shutdown | PowerAction::Restart => {
                self.render_transition(canvas, ticks, theme, version)
            }
        }
    }

    fn render_transition(&self, canvas: &mut Canvas<'_>, ticks: u64, theme: &Theme, version: &str) {
        let (w, h) = canvas.size();
        let w = w as i32;
        let h = h as i32;
        let dark = theme.mode == ThemeMode::Dark;
        let restart = self.action == PowerAction::Restart;
        let margin = if w < 760 { 32 } else { 64 };

        let bg = if dark { Rgb::hex(0x14120f) } else { Rgb::hex(0xece4d6) };
        let text = if dark { Rgb::hex(0xf2ebdf) } else { Rgb::hex(0x1f1b16) };
        let muted = if dark { Rgb::hex(0xa39887) } else { Rgb::hex(0x726758) };
        let rule = if dark { Rgb::hex(0x3a342b) } else { Rgb::hex(0xcfc5b5) };
        let accent = theme.accent_color;

        canvas.fill_rect(0, 0, w, h, bg);

        // Masthead, identical to the boot screen for continuity.
        canvas.draw_logo((margin + 12) as f32, 45.0, 24.0, accent, theme.accent_text);
        canvas.draw_text("MiniDesignOS", margin + 32, 50, FontId::Body, text);
        canvas.draw_text_right("Session en cours", w - margin, 50, FontId::Tiny, muted);
        canvas.fill_rect_alpha(margin, 78, w - 2 * margin, 1, rule, 255);

        let p = self.progress(ticks);

        // Main statement, anchored left in the lower half.
        let base_y = h - 104;
        let heading = if restart { "Redémarrage en cours…" } else { "Extinction en cours…" };
        canvas.draw_text(heading, margin, base_y - 68, FontId::Title, text);
        let subtitle = if restart {
            "Fermeture de la session et préparation du redémarrage"
        } else {
            "Fermeture de la session et arrêt du système"
        };
        canvas.draw_text(subtitle, margin, base_y - 40, FontId::Body, muted);

        // Step + percentage, then the hairline progress rule.
        canvas.draw_text(self.step_label(ticks), margin, base_y - 2, FontId::Body, text);
        let pct = alloc::format!("{} %", (p as u32 * 100) / 255);
        canvas.draw_text_right(&pct, w - margin, base_y - 2, FontId::Small, muted);
        let bar_y = base_y + 22;
        let bar_w = w - 2 * margin;
        canvas.fill_rect_alpha(margin, bar_y, bar_w, 1, rule, 255);
        let filled = ((bar_w as u32 * p as u32) / 255).max(2) as i32;
        canvas.fill_rect_alpha(margin, bar_y - 1, filled, 3, accent, 255);

        let footer = alloc::format!("Version {}  ·  {}", version, self.action.label());
        canvas.draw_text(&footer, margin, h - 48, FontId::Tiny, muted);
    }
}

/// Quiet sleep screen: flat warm black with a slow breathing accent dot and a
/// left-anchored prompt. Any key press or mouse click wakes the desktop.
pub fn render_sleep(canvas: &mut Canvas<'_>, ticks: u64, theme: &Theme, version: &str) {
    let (w, h) = canvas.size();
    let w = w as i32;
    let h = h as i32;
    let margin = if w < 760 { 32 } else { 64 };
    let bg = Rgb::hex(0x0e0d0b);
    canvas.fill_rect(0, 0, w, h, bg);

    // Triangle wave (0..120..0 over 240 ticks) drives a calm pulse.
    let phase = (ticks % 240) as i32;
    let tri = if phase < 120 { phase } else { 240 - phase };
    let pulse = (tri * 255 / 120) as u8;

    let accent = theme.accent_color;
    let dim_fg = Rgb::hex(0xe8e2d8).mix(bg, 40);
    let muted = Rgb::hex(0x9b9285);

    let dot_r = 3.0 + (pulse as f32 / 255.0) * 2.2;
    let dot_alpha = 90 + (pulse as u16 * 150 / 255) as u8;
    canvas.draw_logo((margin + 12) as f32, 45.0, 24.0, accent, Rgb::hex(0x1a130e));
    canvas.draw_text("MiniDesignOS", margin + 32, 50, FontId::Body, dim_fg);
    canvas.fill_rect_alpha(margin, 78, w - 2 * margin, 1, Rgb::hex(0x2f2b24), 255);

    let base_y = h - 104;
    canvas.fill_circle_alpha((margin + 5) as f32, (base_y - 8) as f32, dot_r, accent, dot_alpha);
    canvas.draw_text("Veille", margin + 24, base_y - 2, FontId::Title, dim_fg);
    canvas.draw_text(
        "Appuyez sur une touche ou cliquez pour reprendre",
        margin,
        base_y + 26,
        FontId::Body,
        muted,
    );

    let footer = alloc::format!("MiniDesignOS {}  ·  Veille", version);
    canvas.draw_text(&footer, margin, h - 48, FontId::Tiny, muted);
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::gfx::theme::Accent;
    use alloc::vec;

    #[test]
    fn progress_eases_and_finishes() {
        let s = PowerScreen::new(PowerAction::Shutdown, 100);
        assert_eq!(s.progress(100), 0);
        assert!(!s.finished(100 + 199));
        assert!(s.finished(100 + 200));
        let mid = s.progress(100 + 100);
        assert!(mid > 110 && mid < 140, "smoothstep midpoint: {mid}");
        assert_eq!(s.progress(100 + 200), 255);
        assert_eq!(s.progress(5000), 255);
    }

    #[test]
    fn steps_advance_to_final_label() {
        let restart = PowerScreen::new(PowerAction::Restart, 0);
        assert_eq!(restart.step_label(0), RESTART_STEPS[0]);
        assert_eq!(restart.step_label(POWER_SCREEN_TICKS), RESTART_STEPS[2]);
        let shutdown = PowerScreen::new(PowerAction::Shutdown, 0);
        assert_eq!(shutdown.step_label(0), SHUTDOWN_STEPS[0]);
        assert_eq!(shutdown.step_label(POWER_SCREEN_TICKS), SHUTDOWN_STEPS[2]);
    }

    #[test]
    fn power_and_sleep_screens_render() {
        for action in [PowerAction::Shutdown, PowerAction::Restart, PowerAction::Sleep] {
            for theme in [Theme::default(), Theme::new(ThemeMode::Light, Accent::Blue)] {
                let mut buf = vec![0u32; 320 * 200];
                let mut c = Canvas::new(&mut buf, 320, 200, 320, 16, 8, 0);
                PowerScreen::new(action, 0).render(&mut c, 100, &theme, "0.4.2.0");
                assert!(buf.iter().any(|&p| p != 0), "{action:?} rendered a blank frame");
            }
        }
    }

    #[test]
    fn sleep_pulse_animates() {
        let mut a = vec![0u32; 160 * 120];
        let mut b = vec![0u32; 160 * 120];
        let theme = Theme::default();
        render_sleep(&mut Canvas::new(&mut a, 160, 120, 160, 16, 8, 0), 0, &theme, "0.4.2.0");
        render_sleep(&mut Canvas::new(&mut b, 160, 120, 160, 16, 8, 0), 120, &theme, "0.4.2.0");
        assert_ne!(a, b, "breathing dot should change between pulse extremes");
    }
}
