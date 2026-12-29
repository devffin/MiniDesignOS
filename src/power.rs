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
        let cx = w as f32 / 2.0;
        let cy = h as f32 / 2.0;
        let dark = theme.mode == ThemeMode::Dark;
        let restart = self.action == PowerAction::Restart;

        let top = if dark { Rgb::hex(0x07070a) } else { Rgb::hex(0xf4f4f8) };
        let bottom = if dark { Rgb::hex(0x111117) } else { Rgb::hex(0xe1e1e9) };
        let track = if dark { Rgb::hex(0x2d2d35) } else { Rgb::hex(0xd0d0da) };
        let text = theme.text;
        let muted = theme.text_muted;
        let accent = theme.accent_color;

        canvas.vertical_gradient(top, bottom);
        let glow_col = accent.mix(top, if dark { 58 } else { 74 });
        canvas.radial_glow(cx, cy - 58.0, 230.0, glow_col, if dark { 46 } else { 32 });

        // Emblem eases in during the first quarter of the transition.
        let p = self.progress(ticks);
        let scale = 0.94 + 0.06 * (p.min(64) as f32 / 64.0);
        canvas.draw_logo(cx, cy - 92.0, 82.0 * scale, accent, theme.accent_text);

        canvas.draw_text_centered("MiniDesignOS", cx as i32, (cy - 4.0) as i32, FontId::Hero, text);

        let heading = if restart { "Redémarrage en cours…" } else { "Extinction en cours…" };
        canvas.draw_text_centered(heading, cx as i32, (cy + 34.0) as i32, FontId::Title, text);

        let subtitle = if restart {
            "Fermeture de la session et préparation du redémarrage"
        } else {
            "Fermeture de la session et arrêt du système"
        };
        canvas.draw_text_centered(subtitle, cx as i32, (cy + 62.0) as i32, FontId::Body, muted);

        // Hairline progress bar.
        let bar_w = 300;
        let bx = cx as i32 - bar_w / 2;
        let by = (cy + 88.0) as i32;
        canvas.fill_rounded_rect(bx, by, bar_w, 4, 2, track);
        let filled = ((bar_w as u16 * p as u16) / 255).max(4) as i32;
        canvas.fill_rounded_rect(bx, by, filled, 4, 2, accent);

        canvas.draw_text_centered(self.step_label(ticks), cx as i32, (cy + 124.0) as i32, FontId::Small, muted);

        let footer = alloc::format!("Version {}  ·  {}", version, self.action.label());
        canvas.draw_text_centered(&footer, cx as i32, h - 30, FontId::Tiny, muted);
    }
}

/// Dimmed sleep screen with a slow breathing accent dot; any key press or
/// mouse click brings the desktop back.
pub fn render_sleep(canvas: &mut Canvas<'_>, ticks: u64, theme: &Theme, version: &str) {
    let (w, h) = canvas.size();
    let cx = w as f32 / 2.0;
    let cy = h as f32 / 2.0;

    canvas.vertical_gradient(Rgb::hex(0x020204), Rgb::hex(0x08080c));

    // Triangle wave (0..120..0 over 240 ticks) drives a calm pulse.
    let phase = (ticks % 240) as i32;
    let tri = if phase < 120 { phase } else { 240 - phase };
    let pulse = (tri * 255 / 120) as u8;

    let accent = theme.accent_color;
    let halo_col = accent.mix(Rgb::hex(0x020204), 40);
    canvas.radial_glow(cx, cy - 58.0, 190.0, halo_col, 8 + pulse / 12);

    let dim_accent = accent.mix(Rgb::hex(0x020204), 150);
    let dim_fg = Rgb::hex(0x8a8a94).mix(Rgb::hex(0x020204), 60);
    canvas.draw_logo(cx, cy - 72.0, 66.0, dim_accent, dim_fg);

    let dot_r = 2.6 + (pulse as f32 / 255.0) * 1.2;
    let dot_alpha = 70 + (pulse as u16 * 150 / 255) as u8;
    canvas.fill_circle_alpha(cx, cy - 8.0, dot_r, accent, dot_alpha);

    canvas.draw_text_centered("Veille", cx as i32, (cy + 32.0) as i32, FontId::Title, Rgb::hex(0xe8e8ee));
    canvas.draw_text_centered(
        "Appuyez sur une touche ou cliquez pour reprendre",
        cx as i32,
        (cy + 62.0) as i32,
        FontId::Body,
        Rgb::hex(0x8f8f99),
    );

    let footer = alloc::format!("MiniDesignOS {}  ·  Veille", version);
    canvas.draw_text_centered(&footer, cx as i32, h - 30, FontId::Tiny, Rgb::hex(0x5c5c66));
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
                PowerScreen::new(action, 0).render(&mut c, 100, &theme, "0.3.0.0");
                assert!(buf.iter().any(|&p| p != 0), "{action:?} rendered a blank frame");
            }
        }
    }

    #[test]
    fn sleep_pulse_animates() {
        let mut a = vec![0u32; 160 * 120];
        let mut b = vec![0u32; 160 * 120];
        let theme = Theme::default();
        render_sleep(&mut Canvas::new(&mut a, 160, 120, 160, 16, 8, 0), 0, &theme, "0.3.0.0");
        render_sleep(&mut Canvas::new(&mut b, 160, 120, 160, 16, 8, 0), 120, &theme, "0.3.0.0");
        assert_ne!(a, b, "breathing dot should change between pulse extremes");
    }
}
