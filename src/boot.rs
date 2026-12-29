//! Minimal, macOS-inspired boot screen drawn entirely by our kernel.
//!
//! Flat gradient, soft glow, geometric emblem, Inter wordmark, hairline progress
//! bar, and a smooth fade into the desktop. No wallpaper by design.

extern crate alloc;

use alloc::format;
use minidesignos::gfx::canvas::Canvas;
use minidesignos::gfx::color::Rgb;
use minidesignos::gfx::font::FontId;
use minidesignos::gfx::theme::{Theme, ThemeMode};

const STEPS: [&str; 6] = [
    "Initialisation de l'affichage",
    "Cartographie de la mémoire",
    "Interruptions et horloge",
    "Clavier et souris PS/2",
    "Compositeur graphique",
    "Chargement des applications",
];

pub struct BootScreen {
    pub start_tick: u64,
    pub duration_ticks: u64,
    pub fade_ticks: u64,
    pub selftest: bool,
}

impl BootScreen {
    pub fn new(start_tick: u64, selftest: bool) -> Self {
        Self {
            start_tick,
            duration_ticks: if selftest { 32 } else { 220 },
            fade_ticks: 24,
            selftest,
        }
    }

    /// Progress in 0..=255.
    pub fn progress(&self, ticks: u64) -> u8 {
        let elapsed = ticks.saturating_sub(self.start_tick);
        let t = (elapsed * 255 / self.duration_ticks.max(1)).min(255) as u8;
        // Smooth ease-out curve.
        let inv = 255 - t;
        255 - ((inv as u16 * inv as u16) / 255) as u8
    }

    /// Fraction of the crossfade already completed (0 = full boot, 255 = desktop).
    pub fn fade(&self, ticks: u64) -> u8 {
        let elapsed = ticks.saturating_sub(self.start_tick + self.duration_ticks + 8);
        ((elapsed * 255) / self.fade_ticks.max(1)).min(255) as u8
    }

    pub fn finished(&self, ticks: u64) -> bool {
        ticks >= self.start_tick + self.duration_ticks + 8 + self.fade_ticks
    }

    /// Draw the boot screen on top of an already-rendered desktop.
    pub fn render(&self, canvas: &mut Canvas<'_>, ticks: u64, theme: &Theme, version: &str) {
        let fade = self.fade(ticks);
        if fade >= 255 {
            return;
        }
        canvas.global_alpha = 255 - fade;

        let (w, h) = canvas.size();
        let cx = w as f32 / 2.0;
        let cy = h as f32 / 2.0;
        let dark = theme.mode == ThemeMode::Dark;
        let top = if dark { Rgb::hex(0x0d0d11) } else { Rgb::hex(0xf7f7fa) };
        let bottom = if dark { Rgb::hex(0x191920) } else { Rgb::hex(0xe5e5ec) };
        canvas.vertical_gradient(top, bottom);

        let glow_col = theme.accent_color.mix(top, if dark { 62 } else { 78 });
        canvas.radial_glow(cx, cy - 40.0, 260.0, glow_col, if dark { 52 } else { 36 });

        let p = self.progress(ticks);
        // Subtle scale-in for the emblem during the first 15% of boot.
        let scale = 0.88 + 0.12 * (p.min(38) as f32 / 38.0);
        let logo_size = 84.0 * scale;
        canvas.draw_logo(cx, cy - 78.0, logo_size, theme.accent_color, theme.accent_text);

        let text = theme.text;
        let muted = theme.text_muted;
        canvas.draw_text_centered("MiniDesignOS", cx as i32, (cy + 34.0) as i32, FontId::Hero, text);
        canvas.draw_text_centered(
            &format!("Version {}  ·  Noyau Rust maison", version),
            cx as i32,
            (cy + 62.0) as i32,
            FontId::Body,
            muted,
        );

        // Hairline progress bar.
        let bar_w = 280;
        let bx = cx as i32 - bar_w / 2;
        let by = (cy + 108.0) as i32;
        canvas.fill_rounded_rect(
            bx,
            by,
            bar_w,
            3,
            2,
            if dark { Rgb::hex(0x383840) } else { Rgb::hex(0xd2d2da) },
        );
        let filled = ((bar_w as u16 * p as u16) / 255).max(3) as i32;
        canvas.fill_rounded_rect(bx, by, filled, 3, 2, theme.accent_color);

        let step = ((p as usize) * STEPS.len()) / 256;
        let step = step.min(STEPS.len() - 1);
        canvas.draw_text_centered(STEPS[step], cx as i32, (cy + 138.0) as i32, FontId::Small, muted);

        canvas.draw_text_centered(
            "Un système minimal, pensé pour le design",
            cx as i32,
            h - 34,
            FontId::Tiny,
            muted,
        );
        if self.selftest {
            canvas.draw_text_centered("Mode auto-test", cx as i32, h - 16, FontId::Tiny, theme.accent_color);
        }

        canvas.global_alpha = 255;
    }
}
