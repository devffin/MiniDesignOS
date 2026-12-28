//! Baked Inter bitmap font rendering (no runtime font parser in the kernel).

use super::canvas::Canvas;
use super::color::Rgb;
use super::font_data::FONT_SETS;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum FontId {
    Tiny = 0,   // 12px regular
    Small = 1,  // 12px semibold
    Body = 2,   // 15px regular
    Strong = 3, // 15px semibold
    Title = 5,  // 22px semibold
    Hero = 7,   // 44px semibold
}

impl FontId {
    pub const fn set(self) -> &'static super::font_data::FontSet {
        &FONT_SETS[self as usize]
    }

    /// Recommended baseline offset to vertically center a line in a box of `h`.
    pub const fn baseline_offset(self, h: i32) -> i32 {
        match self {
            FontId::Tiny | FontId::Small => (h + 9) / 2,
            FontId::Body | FontId::Strong => (h + 11) / 2,
            FontId::Title => (h + 16) / 2,
            FontId::Hero => (h + 32) / 2,
        }
    }
}

pub fn text_width(text: &str, font: FontId) -> i32 {
    let set = font.set();
    text.chars().map(|c| set.advance(c) as i32).sum::<i32>()
}

pub fn draw_text(canvas: &mut Canvas<'_>, text: &str, x: i32, baseline_y: i32, font: FontId, color: Rgb) {
    let set = font.set();
    let mut pen = x;
    for ch in text.chars() {
        if let Some(glyph) = set.glyph(ch) {
            let gx = pen + glyph.left as i32;
            let gy = baseline_y + glyph.top as i32;
            let w = glyph.w as usize;
            let h = glyph.h as usize;
            for row in 0..h {
                for col in 0..w {
                    let a = set.alpha(glyph, col, row);
                    if a > 0 {
                        canvas.blend(gx + col as i32, gy + row as i32, color, a);
                    }
                }
            }
            pen += glyph.advance as i32;
        } else {
            pen += set.advance(' ') as i32;
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn glyph_atlas_has_french_accents() {
        for font in [FontId::Tiny, FontId::Body, FontId::Hero] {
            assert!(font.set().glyph('é').is_some());
            assert!(font.set().glyph('à').is_some());
            assert!(font.set().glyph('ç').is_some());
            assert!(font.set().glyph('A').is_some());
        }
    }

    #[test]
    fn width_monotonic() {
        assert!(text_width("MiniDesignOS", FontId::Hero) > text_width("MiniDesignOS", FontId::Tiny));
        assert!(text_width("MiniDesignOS", FontId::Body) > 0);
    }
}
