//! Color representation and blending helpers.

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Rgb {
    pub r: u8,
    pub g: u8,
    pub b: u8,
}

impl Rgb {
    pub const fn new(r: u8, g: u8, b: u8) -> Self {
        Self { r, g, b }
    }

    pub const fn hex(v: u32) -> Self {
        Self {
            r: ((v >> 16) & 0xff) as u8,
            g: ((v >> 8) & 0xff) as u8,
            b: (v & 0xff) as u8,
        }
    }

    /// Linear interpolation between two colors (`t` in 0..=255).
    pub const fn mix(self, other: Self, t: u8) -> Self {
        let a = t as u16;
        let inv = 255 - a;
        Self {
            r: ((self.r as u16 * inv + other.r as u16 * a + 127) / 255) as u8,
            g: ((self.g as u16 * inv + other.g as u16 * a + 127) / 255) as u8,
            b: ((self.b as u16 * inv + other.b as u16 * a + 127) / 255) as u8,
        }
    }

    /// Convert to the framebuffer's packed pixel format.
    pub const fn pack(self, red_shift: u32, green_shift: u32, blue_shift: u32) -> u32 {
        ((self.r as u32) << red_shift)
            | ((self.g as u32) << green_shift)
            | ((self.b as u32) << blue_shift)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn mix_endpoints() {
        let a = Rgb::hex(0x000000);
        let b = Rgb::hex(0xffffff);
        assert_eq!(a.mix(b, 0), a);
        assert_eq!(a.mix(b, 255), b);
        assert_eq!(a.mix(b, 128).r, 128);
    }

    #[test]
    fn pack_rgbx() {
        assert_eq!(Rgb::hex(0x0a84ff).pack(16, 8, 0), 0x000a84ff);
    }
}
