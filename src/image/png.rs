//! PNG decoder: 1/2/4/8/16-bit, all five colour types, palette + tRNS
//! transparency, Adam7 interlacing, all five scanline filters and zlib/DEFLATE.

use alloc::vec;
use alloc::vec::Vec;

use super::inflate::zlib_decompress;
use super::{be16, be32, validate_dimensions, Image, ImageError, ImageResult};

const PNG_SIGNATURE: [u8; 8] = [0x89, b'P', b'N', b'G', 0x0d, 0x0a, 0x1a, 0x0a];

// Adam7 pass geometry: x0, y0, dx, dy.
const ADAM7_X0: [usize; 7] = [0, 4, 0, 2, 0, 1, 0];
const ADAM7_Y0: [usize; 7] = [0, 0, 4, 0, 2, 0, 1];
const ADAM7_DX: [usize; 7] = [8, 8, 4, 4, 2, 2, 1];
const ADAM7_DY: [usize; 7] = [8, 8, 8, 4, 4, 2, 2];

#[derive(Clone, Copy)]
struct Header {
    width: u32,
    height: u32,
    bit_depth: u8,
    color_type: u8,
    interlaced: bool,
}

impl Header {
    fn channels(self) -> usize {
        match self.color_type {
            0 | 3 => 1,
            2 => 3,
            4 => 2,
            6 => 4,
            _ => 0,
        }
    }

    fn bits_per_pixel(self) -> usize {
        self.channels() * self.bit_depth as usize
    }
}

pub fn decode(data: &[u8]) -> ImageResult<Image> {
    if data.len() < 8 || data[..8] != PNG_SIGNATURE {
        return Err(ImageError::InvalidHeader);
    }
    let mut pos = 8usize;
    let mut header: Option<Header> = None;
    let mut palette: Vec<[u8; 3]> = Vec::new();
    let mut trns: Vec<u8> = Vec::new();
    let mut idat: Vec<u8> = Vec::new();
    let mut saw_iend = false;

    while pos + 12 <= data.len() {
        let len = be32(data, pos).ok_or(ImageError::Truncated)? as usize;
        let ctype = &data[pos + 4..pos + 8];
        let dstart = pos + 8;
        let dend = dstart.checked_add(len).ok_or(ImageError::Truncated)?;
        let next = dend.checked_add(4).ok_or(ImageError::Truncated)?;
        if next > data.len() {
            return Err(ImageError::Truncated);
        }
        let chunk = &data[dstart..dend];
        pos = next;
        match ctype {
            b"IHDR" => {
                if chunk.len() != 13 {
                    return Err(ImageError::InvalidHeader);
                }
                let width = be32(chunk, 0).unwrap_or(0);
                let height = be32(chunk, 4).unwrap_or(0);
                let bit_depth = chunk[8];
                let color_type = chunk[9];
                let compression = chunk[10];
                let filter = chunk[11];
                let interlace = chunk[12];
                validate_dimensions(width, height)?;
                let valid_depth = match color_type {
                    0 => matches!(bit_depth, 1 | 2 | 4 | 8 | 16),
                    2 | 4 | 6 => matches!(bit_depth, 8 | 16),
                    3 => matches!(bit_depth, 1 | 2 | 4 | 8),
                    _ => false,
                };
                if !valid_depth {
                    return Err(ImageError::InvalidHeader);
                }
                if compression != 0 || filter != 0 {
                    return Err(ImageError::InvalidHeader);
                }
                if interlace > 1 {
                    return Err(ImageError::InvalidHeader);
                }
                header = Some(Header {
                    width,
                    height,
                    bit_depth,
                    color_type,
                    interlaced: interlace == 1,
                });
            }
            b"PLTE" => {
                if chunk.len() % 3 != 0 || chunk.len() > 256 * 3 {
                    return Err(ImageError::Corrupt);
                }
                palette = chunk.chunks_exact(3).map(|c| [c[0], c[1], c[2]]).collect();
            }
            b"tRNS" => {
                trns = chunk.to_vec();
            }
            b"IDAT" => {
                idat.extend_from_slice(chunk);
            }
            b"IEND" => {
                saw_iend = true;
                break;
            }
            _ => {}
        }
    }

    let header = header.ok_or(ImageError::InvalidHeader)?;
    if !saw_iend && idat.is_empty() {
        return Err(ImageError::Truncated);
    }
    if header.color_type == 3 && palette.is_empty() {
        return Err(ImageError::Corrupt);
    }
    if idat.is_empty() {
        return Err(ImageError::Truncated);
    }
    if header.color_type == 2 || header.color_type == 6 {
        if !trns.is_empty() && trns.len() < 6 {
            return Err(ImageError::Corrupt);
        }
    }
    if header.color_type == 0 && !trns.is_empty() && trns.len() < 2 {
        return Err(ImageError::Corrupt);
    }

    let passes = pass_geometry(header);
    let mut total = 0usize;
    for &(_, _, pw, ph) in &passes {
        if pw == 0 || ph == 0 {
            continue;
        }
        let row_bytes = row_bytes(pw, header.bits_per_pixel());
        total = total
            .checked_add((row_bytes + 1).saturating_mul(ph))
            .ok_or(ImageError::ImageTooLarge)?;
    }
    if total == 0 {
        return Err(ImageError::Corrupt);
    }
    let raw = zlib_decompress(&idat, total)?;
    if raw.len() != total {
        return Err(ImageError::Corrupt);
    }

    let width = header.width as usize;
    let height = header.height as usize;
    let mut pixels = vec![0u8; width * height * 4];
    let bpp = ((header.bits_per_pixel() + 7) / 8).max(1);
    let mut offset = 0usize;
    for (pass_idx, &(x0, y0, pw, ph)) in passes.iter().enumerate() {
        if pw == 0 || ph == 0 {
            continue;
        }
        let dx = if header.interlaced { ADAM7_DX[pass_idx] } else { 1 };
        let dy = if header.interlaced { ADAM7_DY[pass_idx] } else { 1 };
        let row_len = row_bytes(pw, header.bits_per_pixel());
        let mut prev = vec![0u8; row_len];
        let mut row = vec![0u8; row_len];
        for py in 0..ph {
            if offset + 1 + row_len > raw.len() {
                return Err(ImageError::Corrupt);
            }
            let filter = raw[offset];
            row.copy_from_slice(&raw[offset + 1..offset + 1 + row_len]);
            offset += 1 + row_len;
            unfilter_row(filter, &mut row, &prev, bpp)?;
            let y = y0 + py * dy;
            for px in 0..pw {
                let x = x0 + px * dx;
                let rgba = pixel_at(&row, px, &header, &palette, &trns)?;
                let out = (y * width + x) * 4;
                pixels[out..out + 4].copy_from_slice(&rgba);
            }
            prev.copy_from_slice(&row);
        }
    }
    Image::new(header.width, header.height, pixels)
}

fn channels_for(color_type: u8) -> usize {
    match color_type {
        0 | 3 => 1,
        2 => 3,
        4 => 2,
        6 => 4,
        _ => 0,
    }
}

fn row_bytes(pw: usize, bits_per_pixel: usize) -> usize {
    (pw * bits_per_pixel + 7) / 8
}

/// Returns `(x0, y0, pass_width, pass_height)` for each pass. Non-interlaced
/// images have a single full-size pass.
fn pass_geometry(header: Header) -> Vec<(usize, usize, usize, usize)> {
    let width = header.width as usize;
    let height = header.height as usize;
    if !header.interlaced {
        return vec![(0, 0, width, height)];
    }
    let mut out = Vec::with_capacity(7);
    for i in 0..7 {
        let x0 = ADAM7_X0[i];
        let y0 = ADAM7_Y0[i];
        let dx = ADAM7_DX[i];
        let dy = ADAM7_DY[i];
        let pw = if width > x0 { (width - x0 + dx - 1) / dx } else { 0 };
        let ph = if height > y0 { (height - y0 + dy - 1) / dy } else { 0 };
        out.push((x0, y0, pw, ph));
    }
    out
}

fn paeth(a: u8, b: u8, c: u8) -> u8 {
    let a = a as i32;
    let b = b as i32;
    let c = c as i32;
    let p = a + b - c;
    let pa = (p - a).abs();
    let pb = (p - b).abs();
    let pc = (p - c).abs();
    if pa <= pb && pa <= pc {
        a as u8
    } else if pb <= pc {
        b as u8
    } else {
        c as u8
    }
}

fn unfilter_row(filter: u8, row: &mut [u8], prev: &[u8], bpp: usize) -> ImageResult<()> {
    match filter {
        0 => {}
        1 => {
            for i in bpp..row.len() {
                row[i] = row[i].wrapping_add(row[i - bpp]);
            }
        }
        2 => {
            for i in 0..row.len() {
                row[i] = row[i].wrapping_add(prev[i]);
            }
        }
        3 => {
            for i in 0..row.len() {
                let left = if i >= bpp { row[i - bpp] as u16 } else { 0 };
                let up = prev[i] as u16;
                row[i] = row[i].wrapping_add(((left + up) / 2) as u8);
            }
        }
        4 => {
            for i in 0..row.len() {
                let left = if i >= bpp { row[i - bpp] } else { 0 };
                let up = prev[i];
                let upleft = if i >= bpp { prev[i - bpp] } else { 0 };
                row[i] = row[i].wrapping_add(paeth(left, up, upleft));
            }
        }
        _ => return Err(ImageError::Corrupt),
    }
    Ok(())
}

fn raw_sample(row: &[u8], x: usize, channel: usize, channels: usize, depth: usize) -> ImageResult<u16> {
    let bit_index = (x * channels + channel) * depth;
    match depth {
        8 => row
            .get(bit_index / 8)
            .map(|&b| b as u16)
            .ok_or(ImageError::Corrupt),
        16 => {
            let byte = bit_index / 8;
            be16(row, byte).ok_or(ImageError::Corrupt)
        }
        _ => {
            let byte = row.get(bit_index / 8).copied().ok_or(ImageError::Corrupt)?;
            let shift = 8 - depth - (bit_index % 8);
            let mask = ((1u16 << depth) - 1) as u8;
            Ok(((byte >> shift) & mask) as u16)
        }
    }
}

fn to8(sample: u16, depth: usize) -> u8 {
    match depth {
        8 => sample as u8,
        16 => (sample >> 8) as u8,
        d => ((sample as u32 * 255) / ((1u32 << d) - 1)) as u8,
    }
}

fn pixel_at(
    row: &[u8],
    x: usize,
    header: &Header,
    palette: &[[u8; 3]],
    trns: &[u8],
) -> ImageResult<[u8; 4]> {
    let depth = header.bit_depth as usize;
    let channels = channels_for(header.color_type);
    let sample = |c: usize| raw_sample(row, x, c, channels, depth);
    match header.color_type {
        0 => {
            let g = sample(0)?;
            let transparent = trns.len() >= 2 && g == be16(trns, 0).unwrap_or(0xffff);
            let g8 = to8(g, depth);
            Ok([g8, g8, g8, if transparent { 0 } else { 255 }])
        }
        2 => {
            let r = sample(0)?;
            let g = sample(1)?;
            let b = sample(2)?;
            let transparent = trns.len() >= 6
                && r == be16(trns, 0).unwrap_or(0xffff)
                && g == be16(trns, 2).unwrap_or(0xffff)
                && b == be16(trns, 4).unwrap_or(0xffff);
            Ok([
                to8(r, depth),
                to8(g, depth),
                to8(b, depth),
                if transparent { 0 } else { 255 },
            ])
        }
        3 => {
            let idx = sample(0)? as usize;
            let color = palette.get(idx).ok_or(ImageError::Corrupt)?;
            let alpha = trns.get(idx).copied().unwrap_or(255);
            Ok([color[0], color[1], color[2], alpha])
        }
        4 => {
            let g = sample(0)?;
            let a = sample(1)?;
            let g8 = to8(g, depth);
            Ok([g8, g8, g8, to8(a, depth)])
        }
        6 => {
            let r = sample(0)?;
            let g = sample(1)?;
            let b = sample(2)?;
            let a = sample(3)?;
            Ok([to8(r, depth), to8(g, depth), to8(b, depth), to8(a, depth)])
        }
        _ => Err(ImageError::InvalidHeader),
    }
}
