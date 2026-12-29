//! Software framebuffer compositor with anti-aliased primitives.
//!
//! All drawing happens on a back buffer which is copied to Limine's framebuffer
//! once per frame to avoid tearing/flicker.

use super::color::Rgb;
use super::font::{self, FontId};
use crate::util::{clamp, clampf};

fn floorf(v: f32) -> f32 {
    let i = v as i32;
    let f = i as f32;
    if f > v { (i - 1) as f32 } else { f }
}
fn ceilf(v: f32) -> f32 {
    let i = v as i32;
    let f = i as f32;
    if f < v { (i + 1) as f32 } else { f }
}
/// Hardware square root on x86_64 (`sqrtss`, baseline SSE2). The previous
/// 12-iteration Newton loop ran for every rounded-edge pixel and made the
/// software renderer crawl under QEMU/TCG.
#[inline(always)]
fn sqrtf(v: f32) -> f32 {
    #[cfg(target_arch = "x86_64")]
    {
        use core::arch::x86_64::{_mm_cvtss_f32, _mm_set_ss, _mm_sqrt_ss};
        unsafe { _mm_cvtss_f32(_mm_sqrt_ss(_mm_set_ss(v.max(0.0)))) }
    }
    #[cfg(not(target_arch = "x86_64"))]
    {
        if v <= 0.0 { return 0.0; }
        let mut x = v;
        let mut i = 0;
        while i < 12 {
            x = 0.5 * (x + v / x);
            i += 1;
        }
        x
    }
}
fn absf(v: f32) -> f32 { if v < 0.0 { -v } else { v } }

use core::cmp::min;

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct Rect {
    pub x: i32,
    pub y: i32,
    pub w: i32,
    pub h: i32,
}

impl Rect {
    pub const fn new(x: i32, y: i32, w: i32, h: i32) -> Self {
        Self { x, y, w, h }
    }

    pub const fn right(self) -> i32 {
        self.x + self.w
    }

    pub const fn bottom(self) -> i32 {
        self.y + self.h
    }

    pub const fn contains(self, px: i32, py: i32) -> bool {
        px >= self.x && px < self.right() && py >= self.y && py < self.bottom()
    }

    pub const fn inset(self, d: i32) -> Self {
        Self {
            x: self.x + d,
            y: self.y + d,
            w: self.w - 2 * d,
            h: self.h - 2 * d,
        }
    }

    pub const fn center_x(self) -> i32 {
        self.x + self.w / 2
    }

    pub const fn center_y(self) -> i32 {
        self.y + self.h / 2
    }

    pub const fn intersect(self, other: Self) -> Self {
        let x0 = if self.x > other.x { self.x } else { other.x };
        let y0 = if self.y > other.y { self.y } else { other.y };
        let x1 = if self.right() < other.right() { self.right() } else { other.right() };
        let y1 = if self.bottom() < other.bottom() { self.bottom() } else { other.bottom() };
        let w = x1 - x0;
        let h = y1 - y0;
        Self::new(x0, y0, if w > 0 { w } else { 0 }, if h > 0 { h } else { 0 })
    }

    pub const fn is_empty(self) -> bool {
        self.w <= 0 || self.h <= 0
    }
}

pub struct Canvas<'a> {
    pub pixels: &'a mut [u32],
    pub width: i32,
    pub height: i32,
    pub stride: i32,
    pub red_shift: u32,
    pub green_shift: u32,
    pub blue_shift: u32,
    pub clip: Rect,
    /// Global opacity multiplier used for the boot → desktop crossfade.
    pub global_alpha: u8,
}

impl<'a> Canvas<'a> {
    pub fn new(
        pixels: &'a mut [u32],
        width: i32,
        height: i32,
        stride: i32,
        red_shift: u32,
        green_shift: u32,
        blue_shift: u32,
    ) -> Self {
        let clip = Rect::new(0, 0, width, height);
        Self {
            pixels,
            width,
            height,
            stride,
            red_shift,
            green_shift,
            blue_shift,
            clip,
            global_alpha: 255,
        }
    }

    pub fn reset_clip(&mut self) {
        self.clip = Rect::new(0, 0, self.width, self.height);
    }

    pub fn set_clip(&mut self, rect: Rect) {
        let x0 = clamp(rect.x, 0, self.width);
        let y0 = clamp(rect.y, 0, self.height);
        let x1 = clamp(rect.right(), 0, self.width);
        let y1 = clamp(rect.bottom(), 0, self.height);
        self.clip = Rect::new(x0, y0, x1 - x0, y1 - y0);
    }

    /// Alpha-blend a single pixel (`alpha`: 0 = untouched, 255 = opaque).
    #[inline]
    pub fn blend(&mut self, x: i32, y: i32, color: Rgb, alpha: u8) {
        if alpha == 0 || self.global_alpha == 0 || !self.clip.contains(x, y) {
            return;
        }
        let alpha = ((alpha as u16 * self.global_alpha as u16 + 127) / 255) as u8;
        let idx = (y as usize) * (self.stride as usize) + (x as usize);
        let dst = self.pixels[idx];
        let out = if alpha >= 255 {
            color.pack(self.red_shift, self.green_shift, self.blue_shift)
        } else {
            let a = alpha as u16;
            let inv = 255 - a;
            let r = ((color.r as u16 * a + ((dst >> self.red_shift) & 0xff) as u16 * inv + 127) / 255) as u32;
            let g = ((color.g as u16 * a + ((dst >> self.green_shift) & 0xff) as u16 * inv + 127) / 255) as u32;
            let b = ((color.b as u16 * a + ((dst >> self.blue_shift) & 0xff) as u16 * inv + 127) / 255) as u32;
            (r << self.red_shift) | (g << self.green_shift) | (b << self.blue_shift)
        };
        self.pixels[idx] = out;
    }

    pub fn fill_rect(&mut self, x: i32, y: i32, w: i32, h: i32, color: Rgb) {
        self.fill_rect_alpha(x, y, w, h, color, 255);
    }

    pub fn fill_rect_alpha(&mut self, x: i32, y: i32, w: i32, h: i32, color: Rgb, alpha: u8) {
        if w <= 0 || h <= 0 || alpha == 0 || self.global_alpha == 0 {
            return;
        }
        let alpha = ((alpha as u16 * self.global_alpha as u16 + 127) / 255) as u8;
        let x0 = clamp(x, self.clip.x, self.clip.right());
        let y0 = clamp(y, self.clip.y, self.clip.bottom());
        let x1 = clamp(x + w, self.clip.x, self.clip.right());
        let y1 = clamp(y + h, self.clip.y, self.clip.bottom());
        let packed = color.pack(self.red_shift, self.green_shift, self.blue_shift);
        for py in y0..y1 {
            let start = (py as usize) * (self.stride as usize) + (x0 as usize);
            let end = start + (x1 - x0) as usize;
            if alpha == 255 {
                self.pixels[start..end].fill(packed);
            } else {
                let a = alpha as u16;
                let inv = 255 - a;
                let cr = color.r as u16 * a;
                let cg = color.g as u16 * a;
                let cb = color.b as u16 * a;
                for px in start..end {
                    let dst = self.pixels[px];
                    let r = ((cr + ((dst >> self.red_shift) & 0xff) as u16 * inv + 127) / 255) as u32;
                    let g = ((cg + ((dst >> self.green_shift) & 0xff) as u16 * inv + 127) / 255) as u32;
                    let b = ((cb + ((dst >> self.blue_shift) & 0xff) as u16 * inv + 127) / 255) as u32;
                    self.pixels[px] = (r << self.red_shift) | (g << self.green_shift) | (b << self.blue_shift);
                }
            }
        }
    }

    pub fn clear(&mut self, color: Rgb) {
        let packed = color.pack(self.red_shift, self.green_shift, self.blue_shift);
        self.pixels.fill(packed);
    }

    /// Alpha-blend a pixel already known to be inside the current clip.
    #[inline(always)]
    fn blend_unclipped(&mut self, x: i32, y: i32, color: Rgb, alpha: u8) {
        if alpha == 0 || self.global_alpha == 0 {
            return;
        }
        let alpha = ((alpha as u16 * self.global_alpha as u16 + 127) / 255) as u8;
        if alpha == 0 {
            return;
        }
        let idx = (y as usize) * (self.stride as usize) + (x as usize);
        let dst = self.pixels[idx];
        let out = if alpha >= 255 {
            color.pack(self.red_shift, self.green_shift, self.blue_shift)
        } else {
            let a = alpha as u16;
            let inv = 255 - a;
            let r = ((color.r as u16 * a + ((dst >> self.red_shift) & 0xff) as u16 * inv + 127) / 255) as u32;
            let g = ((color.g as u16 * a + ((dst >> self.green_shift) & 0xff) as u16 * inv + 127) / 255) as u32;
            let b = ((color.b as u16 * a + ((dst >> self.blue_shift) & 0xff) as u16 * inv + 127) / 255) as u32;
            (r << self.red_shift) | (g << self.green_shift) | (b << self.blue_shift)
        };
        self.pixels[idx] = out;
    }

    /// One corner tile of a filled rounded rectangle. Only the `r x r`
    /// corner needs the signed-distance evaluation; the rest of the shape is
    /// drawn with fast rectangular spans.
    fn fill_round_corner(
        &mut self,
        tx0: i32,
        tx1: i32,
        ty0: i32,
        ty1: i32,
        cx: f32,
        cy: f32,
        half_w: f32,
        half_h: f32,
        r: f32,
        color: Rgb,
        alpha: u8,
    ) {
        let x0 = clamp(tx0, self.clip.x, self.clip.right());
        let y0 = clamp(ty0, self.clip.y, self.clip.bottom());
        let x1 = clamp(tx1, self.clip.x, self.clip.right());
        let y1 = clamp(ty1, self.clip.y, self.clip.bottom());
        if x0 >= x1 || y0 >= y1 {
            return;
        }
        for py in y0..y1 {
            let dy = ((py as f32 + 0.5) - cy).abs() - half_h;
            let oy = dy.max(0.0);
            for px in x0..x1 {
                let dx = ((px as f32 + 0.5) - cx).abs() - half_w;
                let dist = if dx > 0.0 || dy > 0.0 {
                    let ox = dx.max(0.0);
                    sqrtf(ox * ox + oy * oy) + dx.max(dy).min(0.0) - r
                } else {
                    dx.max(dy) - r
                };
                let cov = clampf((0.5 - dist) * 255.0, 0.0, 255.0) as u8;
                if cov > 0 {
                    let a = ((cov as u16 * alpha as u16 + 127) / 255) as u8;
                    self.blend_unclipped(px, py, color, a);
                }
            }
        }
    }

    /// One corner tile of a rounded-rectangle outline.
    fn stroke_round_corner(
        &mut self,
        tx0: i32,
        tx1: i32,
        ty0: i32,
        ty1: i32,
        cx: f32,
        cy: f32,
        half_w: f32,
        half_h: f32,
        r: f32,
        half_t: f32,
        color: Rgb,
    ) {
        let x0 = clamp(tx0, self.clip.x, self.clip.right());
        let y0 = clamp(ty0, self.clip.y, self.clip.bottom());
        let x1 = clamp(tx1, self.clip.x, self.clip.right());
        let y1 = clamp(ty1, self.clip.y, self.clip.bottom());
        if x0 >= x1 || y0 >= y1 {
            return;
        }
        for py in y0..y1 {
            let dy = ((py as f32 + 0.5) - cy).abs() - half_h;
            let oy = dy.max(0.0);
            for px in x0..x1 {
                let dx = ((px as f32 + 0.5) - cx).abs() - half_w;
                let dist = if dx > 0.0 || dy > 0.0 {
                    let ox = dx.max(0.0);
                    sqrtf(ox * ox + oy * oy) + dx.max(dy).min(0.0) - r
                } else {
                    dx.max(dy) - r
                };
                let cov = clampf((half_t + 0.5 - absf(dist)) * 255.0, 0.0, 255.0) as u8;
                if cov > 0 {
                    self.blend_unclipped(px, py, color, cov);
                }
            }
        }
    }

    pub fn vertical_gradient(&mut self, top: Rgb, bottom: Rgb) {
        let h = self.height.max(1) as u16;
        for y in 0..self.height {
            let t = ((y as u32 * 255) / h as u32) as u8;
            let c = top.mix(bottom, t);
            self.fill_rect(0, y, self.width, 1, c);
        }
    }

    /// Anti-aliased filled rounded rectangle using a signed distance field.
    pub fn fill_rounded_rect(&mut self, x: i32, y: i32, w: i32, h: i32, radius: i32, color: Rgb) {
        self.fill_rounded_rect_alpha(x, y, w, h, radius, color, 255);
    }

    pub fn fill_rounded_rect_alpha(
        &mut self,
        x: i32,
        y: i32,
        w: i32,
        h: i32,
        radius: i32,
        color: Rgb,
        alpha: u8,
    ) {
        if w <= 0 || h <= 0 || alpha == 0 || self.global_alpha == 0 {
            return;
        }
        let ri = radius.min(w / 2).min(h / 2).max(0);
        if ri == 0 {
            self.fill_rect_alpha(x, y, w, h, color, alpha);
            return;
        }
        let r = ri as f32;
        let cx = x as f32 + w as f32 / 2.0;
        let cy = y as f32 + h as f32 / 2.0;
        let half_w = w as f32 / 2.0 - r;
        let half_h = h as f32 / 2.0 - r;

        // Fast rectangular spans cover the whole interior; only the four
        // r x r corner tiles need signed-distance anti-aliasing.
        self.fill_rect_alpha(x, y + ri, w, h - 2 * ri, color, alpha);
        self.fill_rect_alpha(x + ri, y, w - 2 * ri, ri, color, alpha);
        self.fill_rect_alpha(x + ri, y + h - ri, w - 2 * ri, ri, color, alpha);
        self.fill_round_corner(x, x + ri, y, y + ri, cx, cy, half_w, half_h, r, color, alpha);
        self.fill_round_corner(x + w - ri, x + w, y, y + ri, cx, cy, half_w, half_h, r, color, alpha);
        self.fill_round_corner(x, x + ri, y + h - ri, y + h, cx, cy, half_w, half_h, r, color, alpha);
        self.fill_round_corner(x + w - ri, x + w, y + h - ri, y + h, cx, cy, half_w, half_h, r, color, alpha);
    }

    /// Anti-aliased rounded rectangle outline.
    pub fn stroke_rounded_rect(
        &mut self,
        x: i32,
        y: i32,
        w: i32,
        h: i32,
        radius: i32,
        thickness: f32,
        color: Rgb,
    ) {
        if w <= 0 || h <= 0 || thickness <= 0.0 || self.global_alpha == 0 {
            return;
        }
        let ri = radius.min(w / 2).min(h / 2).max(0);
        let r = ri as f32;
        let cx = x as f32 + w as f32 / 2.0;
        let cy = y as f32 + h as f32 / 2.0;
        let half_w = w as f32 / 2.0 - r;
        let half_h = h as f32 / 2.0 - r;
        let half_t = thickness / 2.0;
        let pad = ceilf(half_t + 2.0) as i32;

        // Straight edges are axis-aligned: evaluate coverage per row/column
        // and fill spans instead of running the SDF over whole bands.
        for py in (y - pad)..(y + pad + 1) {
            let d = absf((py as f32 + 0.5) - y as f32);
            let cov = clampf((half_t + 0.5 - d) * 255.0, 0.0, 255.0) as u8;
            if cov > 0 {
                self.fill_rect_alpha(x + ri, py, w - 2 * ri, 1, color, cov);
            }
            let d = absf((py as f32 + 0.5) - (y + h) as f32);
            let cov = clampf((half_t + 0.5 - d) * 255.0, 0.0, 255.0) as u8;
            if cov > 0 {
                self.fill_rect_alpha(x + ri, py, w - 2 * ri, 1, color, cov);
            }
        }
        for px in (x - pad)..(x + pad + 1) {
            let d = absf((px as f32 + 0.5) - x as f32);
            let cov = clampf((half_t + 0.5 - d) * 255.0, 0.0, 255.0) as u8;
            if cov > 0 {
                self.fill_rect_alpha(px, y + ri, 1, h - 2 * ri, color, cov);
            }
            let d = absf((px as f32 + 0.5) - (x + w) as f32);
            let cov = clampf((half_t + 0.5 - d) * 255.0, 0.0, 255.0) as u8;
            if cov > 0 {
                self.fill_rect_alpha(px, y + ri, 1, h - 2 * ri, color, cov);
            }
        }

        // Only the four corner tiles need the rounded SDF.
        self.stroke_round_corner(x - pad, x + ri, y - pad, y + ri, cx, cy, half_w, half_h, r, half_t, color);
        self.stroke_round_corner(x + w - ri, x + w + pad, y - pad, y + ri, cx, cy, half_w, half_h, r, half_t, color);
        self.stroke_round_corner(x - pad, x + ri, y + h - ri, y + h + pad, cx, cy, half_w, half_h, r, half_t, color);
        self.stroke_round_corner(x + w - ri, x + w + pad, y + h - ri, y + h + pad, cx, cy, half_w, half_h, r, half_t, color);
    }

    pub fn fill_circle(&mut self, cx: f32, cy: f32, r: f32, color: Rgb) {
        self.fill_circle_alpha(cx, cy, r, color, 255);
    }

    pub fn fill_circle_alpha(&mut self, cx: f32, cy: f32, r: f32, color: Rgb, alpha: u8) {
        if r <= 0.0 || alpha == 0 {
            return;
        }
        let x0 = clamp(floorf(cx - r - 1.0) as i32, self.clip.x, self.clip.right());
        let y0 = clamp(floorf(cy - r - 1.0) as i32, self.clip.y, self.clip.bottom());
        let x1 = clamp(ceilf(cx + r + 1.0) as i32, self.clip.x, self.clip.right());
        let y1 = clamp(ceilf(cy + r + 1.0) as i32, self.clip.y, self.clip.bottom());
        for py in y0..y1 {
            let dy = py as f32 + 0.5 - cy;
            for px in x0..x1 {
                let dx = px as f32 + 0.5 - cx;
                let dist = sqrtf(dx * dx + dy * dy) - r;
                let cov = clampf((0.5 - dist) * 255.0, 0.0, 255.0) as u8;
                if cov > 0 {
                    let a = ((cov as u16 * alpha as u16 + 127) / 255) as u8;
                    self.blend_unclipped(px, py, color, a);
                }
            }
        }
    }

    /// Anti-aliased capsule (thick line with rounded ends), used by the logo.
    pub fn fill_capsule(&mut self, ax: f32, ay: f32, bx: f32, by: f32, r: f32, color: Rgb) {
        let pad = r + 1.0;
        let x0 = clamp(floorf(ax.min(bx) - pad) as i32, self.clip.x, self.clip.right());
        let y0 = clamp(floorf(ay.min(by) - pad) as i32, self.clip.y, self.clip.bottom());
        let x1 = clamp(ceilf(ax.max(bx) + pad) as i32, self.clip.x, self.clip.right());
        let y1 = clamp(ceilf(ay.max(by) + pad) as i32, self.clip.y, self.clip.bottom());
        let vx = bx - ax;
        let vy = by - ay;
        let len2 = vx * vx + vy * vy;
        for py in y0..y1 {
            let pdy = py as f32 + 0.5 - ay;
            for px in x0..x1 {
                let pdx = px as f32 + 0.5 - ax;
                let t = if len2 > 0.0 {
                    clamp(((pdx * vx + pdy * vy) / len2 * 1000.0) as i32, 0, 1000) as f32 / 1000.0
                } else {
                    0.0
                };
                let dx = pdx - vx * t;
                let dy = pdy - vy * t;
                let dist = sqrtf(dx * dx + dy * dy) - r;
                let cov = clampf((0.5 - dist) * 255.0, 0.0, 255.0) as u8;
                if cov > 0 {
                    self.blend_unclipped(px, py, color, cov);
                }
            }
        }
    }

    /// Soft radial glow, used sparingly behind the boot emblem.
    pub fn radial_glow(&mut self, cx: f32, cy: f32, radius: f32, color: Rgb, max_alpha: u8) {
        let x0 = clamp(floorf(cx - radius) as i32, self.clip.x, self.clip.right());
        let y0 = clamp(floorf(cy - radius) as i32, self.clip.y, self.clip.bottom());
        let x1 = clamp(ceilf(cx + radius) as i32, self.clip.x, self.clip.right());
        let y1 = clamp(ceilf(cy + radius) as i32, self.clip.y, self.clip.bottom());
        let r2 = radius * radius;
        let inv_r = 1.0 / radius.max(0.001);
        for py in y0..y1 {
            let dy = py as f32 + 0.5 - cy;
            let dy2 = dy * dy;
            for px in x0..x1 {
                let dx = px as f32 + 0.5 - cx;
                let d2 = dx * dx + dy2;
                if d2 >= r2 {
                    continue;
                }
                let d = sqrtf(d2) * inv_r;
                let falloff = (1.0 - d) * (1.0 - d);
                let a = (falloff * max_alpha as f32) as u8;
                if a > 0 {
                    self.blend_unclipped(px, py, color, a);
                }
            }
        }
    }

    /// Rounded rectangle with a smooth vertical color gradient and AA corners.
    pub fn fill_rounded_gradient(
        &mut self,
        x: i32,
        y: i32,
        w: i32,
        h: i32,
        radius: i32,
        top: Rgb,
        bottom: Rgb,
    ) {
        if w <= 0 || h <= 0 {
            return;
        }
        let r = radius.min(w / 2).min(h / 2).max(0) as f32;
        let cx = x as f32 + w as f32 / 2.0;
        let cy = y as f32 + h as f32 / 2.0;
        let half_w = w as f32 / 2.0 - r;
        let half_h = h as f32 / 2.0 - r;
        let x0 = clamp(x, self.clip.x, self.clip.right());
        let y0 = clamp(y, self.clip.y, self.clip.bottom());
        let x1 = clamp(x + w, self.clip.x, self.clip.right());
        let y1 = clamp(y + h, self.clip.y, self.clip.bottom());
        for py in y0..y1 {
            let dy = ((py as f32 + 0.5) - cy).abs() - half_h;
            let t = (((py - y) * 255) / h.max(1)) as u8;
            let color = top.mix(bottom, t);
            for px in x0..x1 {
                let dx = ((px as f32 + 0.5) - cx).abs() - half_w;
                let dist = if dx > 0.0 || dy > 0.0 {
                    sqrtf(dx.max(0.0)*dx.max(0.0) + dy.max(0.0)*dy.max(0.0)) + dx.max(dy).min(0.0) - r
                } else {
                    dx.max(dy) - r
                };
                let cov = clampf((0.5 - dist) * 255.0, 0.0, 255.0) as u8;
                if cov > 0 {
                    self.blend(px, py, color, cov);
                }
            }
        }
    }

    /// MiniDesignOS emblem: rounded squircle tile + geometric "M" monogram.
    pub fn draw_logo(&mut self, cx: f32, cy: f32, size: f32, accent: Rgb, fg: Rgb) {
        let half = size / 2.0;
        let x = (cx - half) as i32;
        let y = (cy - half) as i32;
        let s = size as i32;

        let top = accent.mix(Rgb::hex(0xffffff), 34);
        let bottom = accent.mix(Rgb::hex(0x000000), 18);
        self.fill_rounded_gradient(x, y, s, s, (size * 0.24) as i32, top, bottom);
        self.stroke_rounded_rect(
            x, y, s, s, (size * 0.24) as i32, 1.0,
            Rgb::hex(0xffffff).mix(accent, 70),
        );

        // Monogram coordinates relative to center.
        let u = size / 100.0;
        let lw = size * 0.062;
        let lx = cx - 40.0 * u;
        let rx = cx + 40.0 * u;
        let ty = cy - 24.0 * u;
        let by = cy + 26.0 * u;
        let mid = cy + 3.0 * u;
        self.fill_capsule(lx, ty, lx, by, lw, fg);
        self.fill_capsule(rx, ty, rx, by, lw, fg);
        self.fill_capsule(lx, ty, cx, mid, lw, fg);
        self.fill_capsule(cx, mid, rx, ty, lw, fg);
    }

    pub fn text_width(&self, text: &str, font: FontId) -> i32 {
        font::text_width(text, font)
    }

    /// Draw UTF-8 text anchored at `(x, baseline_y)`.
    pub fn draw_text(&mut self, text: &str, x: i32, baseline_y: i32, font: FontId, color: Rgb) {
        font::draw_text(self, text, x, baseline_y, font, color);
    }

    pub fn draw_text_centered(
        &mut self,
        text: &str,
        center_x: i32,
        baseline_y: i32,
        font: FontId,
        color: Rgb,
    ) {
        let w = font::text_width(text, font);
        font::draw_text(self, text, center_x - w / 2, baseline_y, font, color);
    }

    pub fn draw_text_right(
        &mut self,
        text: &str,
        right_x: i32,
        baseline_y: i32,
        font: FontId,
        color: Rgb,
    ) {
        let w = font::text_width(text, font);
        font::draw_text(self, text, right_x - w, baseline_y, font, color);
    }

    /// Dim/blend the entire canvas by `alpha` (used for smooth boot → desktop fade).
    pub fn overlay(&mut self, color: Rgb, alpha: u8) {
        if alpha == 0 {
            return;
        }
        for y in 0..self.height {
            self.fill_rect_alpha(0, y, self.width, 1, color, alpha);
        }
    }

    pub fn size(&self) -> (i32, i32) {
        (self.width, self.height)
    }

    pub fn flush_to(&self, fb: &mut [u32], fb_width: i32, fb_pitch: i32) {
        let w = min(self.width, fb_width) as usize;
        for y in 0..self.height as usize {
            let src_start = y * self.stride as usize;
            let dst_start = y * fb_pitch as usize;
            if dst_start + w <= fb.len() {
                fb[dst_start..dst_start + w].copy_from_slice(&self.pixels[src_start..src_start + w]);
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    extern crate alloc;
    use alloc::boxed::Box;
    use alloc::vec;

    fn canvas() -> Canvas<'static> {
        let buf: &'static mut [u32] = Box::leak(vec![0u32; 16 * 16].into_boxed_slice());
        Canvas::new(buf, 16, 16, 16, 16, 8, 0)
    }

    #[test]
    fn fill_and_blend() {
        let mut c = canvas();
        c.fill_rect(2, 2, 4, 4, Rgb::hex(0xff0000));
        assert_eq!(c.pixels[3 * 16 + 3], 0x00ff0000);
        assert_eq!(c.pixels[0], 0);
        c.fill_rect_alpha(2, 2, 4, 4, Rgb::hex(0x0000ff), 128);
        let p = c.pixels[3 * 16 + 3];
        assert!((p & 0xff) > 100 && ((p >> 16) & 0xff) < 150);
    }

    #[test]
    fn clip_is_respected() {
        let mut c = canvas();
        c.set_clip(Rect::new(4, 4, 4, 4));
        c.fill_rect(0, 0, 16, 16, Rgb::hex(0x00ff00));
        assert_eq!(c.pixels[0], 0);
        assert_eq!(c.pixels[5 * 16 + 5], 0x0000ff00);
    }

    #[test]
    fn rounded_rect_has_true_circular_corners() {
        let buf: &'static mut [u32] = Box::leak(vec![0u32; 32 * 32].into_boxed_slice());
        let mut c = Canvas::new(buf, 32, 32, 32, 16, 8, 0);
        c.fill_rounded_rect(0, 0, 32, 32, 12, Rgb::hex(0xffffff));
        // The corner tip stays transparent; points along the 12px arc are filled.
        assert_eq!(c.pixels[0], 0);
        assert_eq!(c.pixels[1 * 32 + 1], 0);
        assert_ne!(c.pixels[0 * 32 + 9], 0, "top edge near corner must follow the arc");
        assert_ne!(c.pixels[3 * 32 + 3], 0, "corner arc must be rounded, not chamfered");
    }

    #[test]
    fn rounded_stroke_follows_the_arc() {
        let buf: &'static mut [u32] = Box::leak(vec![0u32; 32 * 32].into_boxed_slice());
        let mut c = Canvas::new(buf, 32, 32, 32, 16, 8, 0);
        c.stroke_rounded_rect(2, 2, 28, 28, 10, 1.0, Rgb::hex(0xffffff));
        // Top edge is stroked, exact corner is empty, the arc point is stroked.
        assert_ne!(c.pixels[2 * 32 + 16], 0);
        assert_eq!(c.pixels[2 * 32 + 2], 0);
        assert_ne!(c.pixels[5 * 32 + 5], 0, "stroke must round the corner");
        assert_eq!(c.pixels[16 * 32 + 16], 0, "stroke interior stays empty");
    }

    #[test]
    fn rounded_fill_respects_clip_and_fills_spans() {
        let buf: &'static mut [u32] = Box::leak(vec![0u32; 32 * 32].into_boxed_slice());
        let mut c = Canvas::new(buf, 32, 32, 32, 16, 8, 0);
        c.set_clip(Rect::new(6, 6, 20, 20));
        c.fill_rounded_rect(0, 0, 32, 32, 10, Rgb::hex(0x123456));
        assert_eq!(c.pixels[5 * 32 + 5], 0);
        assert_eq!(c.pixels[6 * 32 + 6], 0x00123456);
        assert_eq!(c.pixels[16 * 32 + 16], 0x00123456);
        assert_eq!(c.pixels[25 * 32 + 25], 0x00123456);
        assert_eq!(c.pixels[26 * 32 + 26], 0);
        assert_eq!(Rect::new(6, 6, 20, 20).intersect(Rect::new(10, 10, 20, 20)), Rect::new(10, 10, 16, 16));
    }
}
