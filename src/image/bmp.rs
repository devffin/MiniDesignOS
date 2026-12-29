//! BMP (Windows bitmap) and ICO (icon container) decoders.

use alloc::vec;
use alloc::vec::Vec;

use super::{le16, le32, validate_dimensions, Image, ImageError, ImageResult};

#[derive(Clone, Copy)]
struct Bitfield {
    r: u32,
    g: u32,
    b: u32,
    a: u32,
}

fn mask_component(value: u32, mask: u32) -> u8 {
    if mask == 0 {
        return 0;
    }
    let shift = mask.trailing_zeros();
    let bits = mask.count_ones();
    let comp = (value & mask) >> shift;
    if bits >= 8 {
        if bits > 8 {
            (comp >> (bits - 8)) as u8
        } else {
            comp as u8
        }
    } else {
        ((comp * 255) / ((1u32 << bits) - 1)) as u8
    }
}

fn and_mask_bit(mask: &[u8], row: usize, stride: usize, x: usize) -> bool {
    let off = row * stride + x / 8;
    mask.get(off)
        .map(|b| (b >> (7 - (x % 8))) & 1 != 0)
        .unwrap_or(false)
}

#[allow(clippy::too_many_arguments)]
fn decode_raster(
    pixel_data: &[u8],
    and_mask: Option<&[u8]>,
    mask_stride: usize,
    width: usize,
    height: usize,
    bpp: u16,
    row_stride: usize,
    top_down: bool,
    palette: &[[u8; 3]],
    bitfields: Option<Bitfield>,
    ico_mode: bool,
) -> ImageResult<Image> {
    if pixel_data.len() < row_stride.saturating_mul(height) {
        return Err(ImageError::Truncated);
    }
    let mut pixels = vec![0u8; width * height * 4];
    let alpha_used = if bpp == 32 && bitfields.is_none() {
        let mut any = false;
        for y in 0..height {
            let row = &pixel_data[y * row_stride..y * row_stride + width * 4];
            for px in row.chunks_exact(4) {
                if px[3] != 0 {
                    any = true;
                    break;
                }
            }
            if any {
                break;
            }
        }
        any
    } else {
        false
    };
    if let (Some(mask), Some(_)) = (and_mask, Some(mask_stride)) {
        if mask.len() < mask_stride.saturating_mul(height) {
            return Err(ImageError::Truncated);
        }
    }
    for y in 0..height {
        let src_row = if top_down { y } else { height - 1 - y };
        let row = &pixel_data[src_row * row_stride..(src_row + 1) * row_stride];
        let mask_row = src_row;
        for x in 0..width {
            let (r, g, b, a) = match bpp {
                1 | 4 | 8 => {
                    let idx = match bpp {
                        1 => ((row[x / 8] >> (7 - (x % 8))) & 1) as usize,
                        4 => {
                            let byte = row[x / 2];
                            if x % 2 == 0 {
                                (byte >> 4) as usize
                            } else {
                                (byte & 0x0f) as usize
                            }
                        }
                        _ => row[x] as usize,
                    };
                    let c = palette.get(idx).copied().unwrap_or([0, 0, 0]);
                    let a = if let Some(mask) = and_mask {
                        if and_mask_bit(mask, mask_row, mask_stride, x) {
                            0
                        } else {
                            255
                        }
                    } else {
                        255
                    };
                    (c[0], c[1], c[2], a)
                }
                16 => {
                    let v = le16(row, x * 2).ok_or(ImageError::Truncated)? as u32;
                    if let Some(bf) = bitfields {
                        let a = if bf.a != 0 {
                            mask_component(v, bf.a)
                        } else {
                            255
                        };
                        (
                            mask_component(v, bf.r),
                            mask_component(v, bf.g),
                            mask_component(v, bf.b),
                            a,
                        )
                    } else {
                        let r = ((v >> 10) & 31) as u8;
                        let g = ((v >> 5) & 31) as u8;
                        let b = (v & 31) as u8;
                        (
                            ((r as u32 * 255 + 15) / 31) as u8,
                            ((g as u32 * 255 + 15) / 31) as u8,
                            ((b as u32 * 255 + 15) / 31) as u8,
                            255,
                        )
                    }
                }
                24 => {
                    let o = x * 3;
                    let b = row[o];
                    let g = row[o + 1];
                    let r = row[o + 2];
                    let a = if let Some(mask) = and_mask {
                        if and_mask_bit(mask, mask_row, mask_stride, x) {
                            0
                        } else {
                            255
                        }
                    } else {
                        255
                    };
                    (r, g, b, a)
                }
                32 => {
                    let o = x * 4;
                    let bv = row[o];
                    let gv = row[o + 1];
                    let rv = row[o + 2];
                    let av = row[o + 3];
                    if let Some(bf) = bitfields {
                        let v = le32(row, o).ok_or(ImageError::Truncated)?;
                        let a = if bf.a != 0 {
                            mask_component(v, bf.a)
                        } else {
                            255
                        };
                        (
                            mask_component(v, bf.r),
                            mask_component(v, bf.g),
                            mask_component(v, bf.b),
                            a,
                        )
                    } else if ico_mode && !alpha_used {
                        // 32-bit icons without alpha bytes use the AND mask.
                        let a = if let Some(mask) = and_mask {
                            if and_mask_bit(mask, mask_row, mask_stride, x) {
                                0
                            } else {
                                255
                            }
                        } else {
                            255
                        };
                        (rv, gv, bv, a)
                    } else if alpha_used {
                        (rv, gv, bv, av)
                    } else {
                        (rv, gv, bv, 255)
                    }
                }
                _ => return Err(ImageError::UnsupportedFeature),
            };
            let off = (y * width + x) * 4;
            pixels[off] = r;
            pixels[off + 1] = g;
            pixels[off + 2] = b;
            pixels[off + 3] = a;
        }
    }
    Image::new(width as u32, height as u32, pixels)
}

pub fn decode(data: &[u8]) -> ImageResult<Image> {
    if data.len() < 26 || &data[..2] != b"BM" {
        return Err(ImageError::InvalidHeader);
    }
    let pixel_off = le32(data, 10).ok_or(ImageError::Truncated)? as usize;
    let dib_size = le32(data, 14).ok_or(ImageError::Truncated)? as usize;
    let header_end;
    let palette_off;
    let palette_entry;
    let width_i32;
    let height_i32;
    let bpp;
    let compression;
    let mut palette_off_adj = 0usize;
    let colors_used;
    if dib_size == 12 {
        if data.len() < 14 + 12 {
            return Err(ImageError::Truncated);
        }
        width_i32 = le16(data, 18).ok_or(ImageError::Truncated)? as i32;
        height_i32 = le16(data, 20).ok_or(ImageError::Truncated)? as i32;
        if le16(data, 22) != Some(1) {
            return Err(ImageError::InvalidHeader);
        }
        bpp = le16(data, 24).ok_or(ImageError::Truncated)?;
        compression = 0;
        colors_used = 0;
        header_end = 14 + 12;
        palette_off = header_end;
        palette_entry = 3usize;
    } else if dib_size >= 40 {
        if data.len() < 14 + 40 {
            return Err(ImageError::Truncated);
        }
        width_i32 = le32(data, 18).ok_or(ImageError::Truncated)? as i32;
        height_i32 = le32(data, 22).ok_or(ImageError::Truncated)? as i32;
        if le16(data, 26) != Some(1) {
            return Err(ImageError::InvalidHeader);
        }
        bpp = le16(data, 28).ok_or(ImageError::Truncated)?;
        compression = le32(data, 30).ok_or(ImageError::Truncated)?;
        colors_used = le32(data, 46).ok_or(ImageError::Truncated)? as usize;
        header_end = 14 + dib_size;
        if header_end > data.len() {
            return Err(ImageError::Truncated);
        }
        palette_off = header_end;
        palette_entry = 4usize;
    } else {
        return Err(ImageError::InvalidHeader);
    }
    let width = width_i32.unsigned_abs() as usize;
    let top_down = height_i32 < 0 && dib_size >= 40;
    let height = height_i32.unsigned_abs() as usize;
    validate_dimensions(width as u32, height as u32)?;
    if !matches!(bpp, 1 | 2 | 4 | 8 | 16 | 24 | 32) {
        return Err(ImageError::UnsupportedFeature);
    }
    let is_bitfields = compression == 3 || compression == 6;
    if compression != 0 && !is_bitfields {
        return Err(ImageError::UnsupportedFeature);
    }
    if is_bitfields && !matches!(bpp, 16 | 32) {
        return Err(ImageError::UnsupportedFeature);
    }
    let mut bitfields: Option<Bitfield> = None;
    if is_bitfields {
        let (r, g, b, a, extra) = if dib_size >= 56 && data.len() >= 14 + 56 {
            (
                le32(data, 14 + 40).unwrap_or(0),
                le32(data, 14 + 44).unwrap_or(0),
                le32(data, 14 + 48).unwrap_or(0),
                le32(data, 14 + 52).unwrap_or(0),
                0usize,
            )
        } else if dib_size >= 52 && data.len() >= 14 + 52 {
            (
                le32(data, 14 + 40).unwrap_or(0),
                le32(data, 14 + 44).unwrap_or(0),
                le32(data, 14 + 48).unwrap_or(0),
                0,
                0,
            )
        } else {
            if data.len() < header_end + 12 {
                return Err(ImageError::Truncated);
            }
            let alpha_extra = if compression == 6 { 4 } else { 0 };
            if data.len() < header_end + 12 + alpha_extra {
                return Err(ImageError::Truncated);
            }
            let a = if alpha_extra == 4 {
                le32(data, header_end + 12).unwrap_or(0)
            } else {
                0
            };
            (
                le32(data, header_end).unwrap_or(0),
                le32(data, header_end + 4).unwrap_or(0),
                le32(data, header_end + 8).unwrap_or(0),
                a,
                12 + alpha_extra,
            )
        };
        palette_off_adj = extra;
        // For embedded masks, the palette starts after the masks.
        if dib_size < 52 {
            // palette_off is computed below with palette_off_adj
        }
        if r == 0 || g == 0 || b == 0 {
            return Err(ImageError::Corrupt);
        }
        bitfields = Some(Bitfield { r, g, b, a });
    }
    let palette_start = if is_bitfields && dib_size < 52 {
        palette_off + palette_off_adj
    } else {
        palette_off
    };
    let mut palette = Vec::new();
    if bpp <= 8 {
        let count = if colors_used != 0 {
            colors_used
        } else {
            1usize << bpp
        }
        .min(256);
        let need = count.saturating_mul(palette_entry);
        let end = palette_start.checked_add(need).ok_or(ImageError::Truncated)?;
        if end > data.len() {
            return Err(ImageError::Truncated);
        }
        for i in 0..count {
            let o = palette_start + i * palette_entry;
            palette.push([data[o + 2], data[o + 1], data[o]]);
        }
    }
    if pixel_off < 14 + dib_size || pixel_off > data.len() {
        return Err(ImageError::Truncated);
    }
    let row_stride = ((width * bpp as usize + 31) / 32) * 4;
    let raster = data.get(pixel_off..).ok_or(ImageError::Truncated)?;
    decode_raster(
        raster,
        None,
        0,
        width,
        height,
        bpp,
        row_stride,
        top_down,
        &palette,
        bitfields,
        false,
    )
}

pub fn decode_ico(data: &[u8]) -> ImageResult<Image> {
    if data.len() < 6 {
        return Err(ImageError::InvalidHeader);
    }
    if le16(data, 0) != Some(0) || le16(data, 2) != Some(1) {
        return Err(ImageError::InvalidHeader);
    }
    let count = le16(data, 4).ok_or(ImageError::Truncated)? as usize;
    if count == 0 {
        return Err(ImageError::InvalidHeader);
    }
    if data.len() < 6 + count * 16 {
        return Err(ImageError::Truncated);
    }
    let mut best: Option<(usize, usize, usize, usize, usize)> = None; // (score, w, h, bpp, offset..bytes)
    let mut best_entry: Option<(u32, u32, u16, u32, u32)> = None;
    for i in 0..count {
        let base = 6 + i * 16;
        let w = if data[base] == 0 { 256usize } else { data[base] as usize };
        let h = if data[base + 1] == 0 { 256usize } else { data[base + 1] as usize };
        let bitcount = le16(data, base + 6).unwrap_or(0);
        let bytes = le32(data, base + 8).unwrap_or(0);
        let offset = le32(data, base + 12).unwrap_or(0);
        if bytes == 0 {
            continue;
        }
        let end = (offset as usize).checked_add(bytes as usize).ok_or(ImageError::Truncated)?;
        if end > data.len() {
            continue;
        }
        let score = w * h * 1000 + bitcount as usize;
        if best.map_or(true, |(s, ..)| score > s) {
            best = Some((score, w, h, bitcount as usize, end));
            best_entry = Some((w as u32, h as u32, bitcount, bytes, offset));
        }
    }
    let Some((_w, _h, _bitcount, bytes, offset)) = best_entry else {
        return Err(ImageError::Corrupt);
    };
    let slice = &data[offset as usize..offset as usize + bytes as usize];
    if slice.len() >= 8 && slice[..8] == [0x89, b'P', b'N', b'G', 0x0d, 0x0a, 0x1a, 0x0a] {
        let img = super::png::decode(slice)?;
        if img.width > 256 || img.height > 256 {
            return Err(ImageError::TooLarge);
        }
        return Ok(img);
    }
    // DIB entry: BITMAPINFOHEADER followed by palette, XOR bitmap and AND mask.
    if slice.len() < 40 {
        return Err(ImageError::Truncated);
    }
    let dib_size = le32(slice, 0).ok_or(ImageError::Truncated)? as usize;
    if dib_size < 40 || dib_size > slice.len() {
        return Err(ImageError::InvalidHeader);
    }
    let width_i = le32(slice, 4).ok_or(ImageError::Truncated)? as i32;
    let height_field = le32(slice, 8).ok_or(ImageError::Truncated)? as i32;
    if width_i <= 0 || height_field <= 0 || height_field % 2 != 0 {
        return Err(ImageError::InvalidHeader);
    }
    let width = width_i as usize;
    let height = (height_field / 2) as usize;
    validate_dimensions(width as u32, height as u32)?;
    if width > 256 || height > 256 {
        return Err(ImageError::TooLarge);
    }
    let bpp = le16(slice, 14).ok_or(ImageError::Truncated)?;
    if !matches!(bpp, 1 | 4 | 8 | 24 | 32) {
        return Err(ImageError::UnsupportedFeature);
    }
    let compression = le32(slice, 16).ok_or(ImageError::Truncated)?;
    if compression != 0 {
        return Err(ImageError::UnsupportedFeature);
    }
    let colors_used = le32(slice, 32).ok_or(ImageError::Truncated)? as usize;
    let mut palette = Vec::new();
    let palette_off = dib_size;
    if bpp <= 8 {
        let count = if colors_used != 0 {
            colors_used.min(256)
        } else {
            1usize << bpp
        };
        let pal_end = palette_off.checked_add(count * 4).ok_or(ImageError::Truncated)?;
        if pal_end > slice.len() {
            return Err(ImageError::Truncated);
        }
        for i in 0..count {
            let o = palette_off + i * 4;
            palette.push([slice[o + 2], slice[o + 1], slice[o]]);
        }
    }
    let xor_off = palette_off + palette.len() * 4;
    let xor_stride = ((width * bpp as usize + 31) / 32) * 4;
    let xor_len = xor_stride.checked_mul(height).ok_or(ImageError::Truncated)?;
    let mask_off = xor_off.checked_add(xor_len).ok_or(ImageError::Truncated)?;
    if mask_off > slice.len() {
        return Err(ImageError::Truncated);
    }
    let mask_stride = ((width + 31) / 32) * 4;
    let mask_len = mask_stride.checked_mul(height).unwrap_or(0);
    let and_mask = if mask_off + mask_len <= slice.len() {
        Some(&slice[mask_off..mask_off + mask_len])
    } else {
        None
    };
    decode_raster(
        &slice[xor_off..mask_off],
        and_mask,
        mask_stride,
        width,
        height,
        bpp,
        xor_stride,
        false,
        &palette,
        None,
        true,
    )
}
