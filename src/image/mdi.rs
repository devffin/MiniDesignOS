//! MDI — MiniDesignOS Image, the proprietary `.mdi` format (version 1).
//!
//! Header (16 bytes, little-endian):
//!
//! | Offset | Size | Field |
//! |--------|------|-------|
//! | 0      | 4    | magic `MDI1` |
//! | 4      | 1    | version (`1`) |
//! | 5      | 1    | pixel format: `0` RGB24, `1` RGBA32, `2` indexed8 |
//! | 6      | 2    | width in pixels (`u16`) |
//! | 8      | 2    | height in pixels (`u16`) |
//! | 10     | 2    | palette entry count (`0` for truecolour, `1..=256` for indexed) |
//! | 12     | 4    | pixel payload length in bytes (`u32`) |
//!
//! The header is followed by the palette for indexed images (`palette_count`
//! RGBA entries, 4 bytes each) and then the row-major, top-down pixel payload:
//! 3 bytes per pixel for RGB24, 4 for RGBA32, 1 palette index for indexed8.

use alloc::vec;
use alloc::vec::Vec;

use super::{le16, le32, validate_dimensions, Image, ImageError, ImageResult};

pub const MAGIC: &[u8; 4] = b"MDI1";
pub const VERSION: u8 = 1;
pub const HEADER_LEN: usize = 16;

pub const FORMAT_RGB24: u8 = 0;
pub const FORMAT_RGBA32: u8 = 1;
pub const FORMAT_INDEXED8: u8 = 2;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum MdiFormat {
    Rgb24,
    Rgba32,
    Indexed8,
}

impl MdiFormat {
    pub const fn id(self) -> u8 {
        match self {
            Self::Rgb24 => FORMAT_RGB24,
            Self::Rgba32 => FORMAT_RGBA32,
            Self::Indexed8 => FORMAT_INDEXED8,
        }
    }
}

pub fn decode(data: &[u8]) -> ImageResult<Image> {
    if data.len() < HEADER_LEN {
        return Err(ImageError::Truncated);
    }
    if &data[0..4] != MAGIC {
        return Err(ImageError::InvalidHeader);
    }
    if data[4] != VERSION || data[5] > FORMAT_INDEXED8 {
        return Err(ImageError::UnsupportedFeature);
    }
    let width = le16(data, 6).ok_or(ImageError::Truncated)? as u32;
    let height = le16(data, 8).ok_or(ImageError::Truncated)? as u32;
    let palette_count = le16(data, 10).ok_or(ImageError::Truncated)? as usize;
    let data_len = le32(data, 12).ok_or(ImageError::Truncated)? as usize;
    validate_dimensions(width, height)?;
    let count = width as usize * height as usize;
    let format = data[5];
    let (bpp, need_palette) = match format {
        FORMAT_RGB24 => (3usize, 0usize),
        FORMAT_RGBA32 => (4usize, 0usize),
        FORMAT_INDEXED8 => (1usize, palette_count),
        _ => return Err(ImageError::UnsupportedFeature),
    };
    if format == FORMAT_INDEXED8 {
        if palette_count == 0 || palette_count > 256 {
            return Err(ImageError::InvalidHeader);
        }
    } else if palette_count != 0 {
        return Err(ImageError::InvalidHeader);
    }
    let expected = count.checked_mul(bpp).ok_or(ImageError::ImageTooLarge)?;
    if data_len != expected {
        return Err(ImageError::InvalidHeader);
    }
    let palette_bytes = need_palette.checked_mul(4).ok_or(ImageError::Corrupt)?;
    let payload_start = HEADER_LEN
        .checked_add(palette_bytes)
        .ok_or(ImageError::Truncated)?;
    let end = payload_start
        .checked_add(data_len)
        .ok_or(ImageError::Truncated)?;
    if end > data.len() {
        return Err(ImageError::Truncated);
    }
    let palette = &data[HEADER_LEN..payload_start];
    let payload = &data[payload_start..end];
    let mut pixels = vec![0u8; count * 4];
    match format {
        FORMAT_RGB24 => {
            for i in 0..count {
                let s = i * 3;
                let d = i * 4;
                pixels[d] = payload[s];
                pixels[d + 1] = payload[s + 1];
                pixels[d + 2] = payload[s + 2];
                pixels[d + 3] = 255;
            }
        }
        FORMAT_RGBA32 => {
            pixels.copy_from_slice(payload);
        }
        FORMAT_INDEXED8 => {
            for i in 0..count {
                let idx = payload[i] as usize;
                if idx >= palette_count {
                    return Err(ImageError::Corrupt);
                }
                let p = idx * 4;
                let d = i * 4;
                pixels[d..d + 4].copy_from_slice(&palette[p..p + 4]);
            }
        }
        _ => return Err(ImageError::UnsupportedFeature),
    }
    Image::new(width, height, pixels)
}

/// Encode an RGBA image as `.mdi` v1 (used by tests, selftests and tooling).
pub fn encode(image: &Image, format: MdiFormat) -> ImageResult<Vec<u8>> {
    validate_dimensions(image.width, image.height)?;
    let count = image.width as usize * image.height as usize;
    if image.pixels.len() != count * 4 {
        return Err(ImageError::Corrupt);
    }
    let mut palette: Vec<u8> = Vec::new();
    let mut payload: Vec<u8> = Vec::new();
    let palette_count: u16;
    match format {
        MdiFormat::Rgb24 => {
            payload.reserve(count * 3);
            for px in image.pixels.chunks_exact(4) {
                payload.extend_from_slice(&px[..3]);
            }
            palette_count = 0;
        }
        MdiFormat::Rgba32 => {
            payload.extend_from_slice(&image.pixels);
            palette_count = 0;
        }
        MdiFormat::Indexed8 => {
            let mut colors: Vec<[u8; 4]> = Vec::new();
            for px in image.pixels.chunks_exact(4) {
                let entry = [px[0], px[1], px[2], px[3]];
                let idx = match colors.iter().position(|c| *c == entry) {
                    Some(i) => i,
                    None => {
                        if colors.len() >= 256 {
                            return Err(ImageError::UnsupportedFeature);
                        }
                        colors.push(entry);
                        colors.len() - 1
                    }
                };
                payload.push(idx as u8);
            }
            for c in &colors {
                palette.extend_from_slice(c);
            }
            palette_count = colors.len() as u16;
        }
    }
    let mut out = Vec::with_capacity(HEADER_LEN + palette.len() + payload.len());
    out.extend_from_slice(MAGIC);
    out.push(VERSION);
    out.push(format.id());
    out.extend_from_slice(&(image.width as u16).to_le_bytes());
    out.extend_from_slice(&(image.height as u16).to_le_bytes());
    out.extend_from_slice(&palette_count.to_le_bytes());
    out.extend_from_slice(&(payload.len() as u32).to_le_bytes());
    out.extend_from_slice(&palette);
    out.extend_from_slice(&payload);
    Ok(out)
}
