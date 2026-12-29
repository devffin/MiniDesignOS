//! Editorial boot screen drawn entirely by our kernel.
//!
//! Left-anchored typographic layout on flat paper (light) or warm ink (dark):
//! masthead + hairline rule, a bottom-anchored step index and progress rule.
//! No glow, no wallpaper, no generic tagline.

extern crate alloc;

use alloc::format;
use minidesignos::gfx::canvas::Canvas;
use minidesignos::gfx::color::Rgb;
use minidesignos::gfx::font::{self, FontId};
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
        let w = w as i32;
        let h = h as i32;
        let dark = theme.mode == ThemeMode::Dark;
        let margin = if w < 760 { 32 } else { 64 };

        // Flat paper / warm ink surface.
        let bg = if dark { Rgb::hex(0x14120f) } else { Rgb::hex(0xece4d6) };
        canvas.fill_rect(0, 0, w, h, bg);
        let text = if dark { Rgb::hex(0xf2ebdf) } else { Rgb::hex(0x1f1b16) };
        let muted = if dark { Rgb::hex(0xa39887) } else { Rgb::hex(0x726758) };
        let rule = if dark { Rgb::hex(0x3a342b) } else { Rgb::hex(0xcfc5b5) };

        // Masthead: emblem + wordmark on the left, architecture note on the right.
        canvas.draw_logo((margin + 12) as f32, 45.0, 24.0, theme.accent_color, theme.accent_text);
        canvas.draw_text("MiniDesignOS", margin + 32, 50, FontId::Body, text);
        canvas.draw_text_right("x86_64  ·  Limine", w - margin, 50, FontId::Tiny, muted);
        canvas.fill_rect_alpha(margin, 78, w - 2 * margin, 1, rule, 255);

        let p = self.progress(ticks);
        let step = ((p as usize) * STEPS.len()) / 256;
        let step = step.min(STEPS.len() - 1);

        // Bottom-anchored progress block.
        let base_y = h - 104;
        let index = format!("{:02}", step + 1);
        canvas.draw_text(&index, margin, base_y - 4, FontId::Tiny, theme.accent_color);
        canvas.draw_text(STEPS[step], margin + 30, base_y - 2, FontId::Body, text);
        let pct = format!("{} %", (p as u32 * 100) / 255);
        canvas.draw_text_right(&pct, w - margin, base_y - 2, FontId::Small, muted);

        let bar_y = base_y + 22;
        let bar_w = w - 2 * margin;
        canvas.fill_rect_alpha(margin, bar_y, bar_w, 1, rule, 255);
        let filled = ((bar_w as u32 * p as u32) / 255).max(2) as i32;
        canvas.fill_rect_alpha(margin, bar_y - 1, filled, 3, theme.accent_color, 255);

        // Footer line.
        let footer_y = h - 48;
        canvas.draw_text(&format!("Version {}", version), margin, footer_y, FontId::Tiny, muted);
        if self.selftest {
            canvas.draw_text_right("Mode auto-test", w - margin, footer_y, FontId::Tiny, theme.accent_color);
        } else {
            canvas.draw_text_right("Noyau Rust autonome", w - margin, footer_y, FontId::Tiny, muted);
        }

        let _ = font::text_width;
        canvas.global_alpha = 255;
    }
}
