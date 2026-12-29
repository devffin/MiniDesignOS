//! GIF87a / GIF89a decoder. Renders the first frame onto the logical screen
//! (transparent background), honouring the transparent colour index, local and
//! global colour tables, LZW compression and interlaced frames.

use alloc::vec;
use alloc::vec::Vec;

use super::{validate_dimensions, Image, ImageError, ImageResult};

const MAX_DECODED_PIXELS: usize = super::MAX_IMAGE_PIXELS;

struct Cursor<'a> {
    data: &'a [u8],
    pos: usize,
}

impl<'a> Cursor<'a> {
    fn byte(&mut self) -> ImageResult<u8> {
        let b = *self.data.get(self.pos).ok_or(ImageError::Truncated)?;
        self.pos += 1;
        Ok(b)
    }

    fn le16(&mut self) -> ImageResult<u16> {
        let a = self.byte()? as u16;
        let b = self.byte()? as u16;
        Ok(a | (b << 8))
    }

    fn take(&mut self, n: usize) -> ImageResult<&'a [u8]> {
        let end = self.pos.checked_add(n).ok_or(ImageError::Truncated)?;
        if end > self.data.len() {
            return Err(ImageError::Truncated);
        }
        let out = &self.data[self.pos..end];
        self.pos = end;
        Ok(out)
    }
}

fn read_palette(c: &mut Cursor<'_>, count: usize) -> ImageResult<Vec<[u8; 3]>> {
    let raw = c.take(count * 3)?;
    Ok(raw.chunks_exact(3).map(|p| [p[0], p[1], p[2]]).collect())
}

fn read_subblocks(c: &mut Cursor<'_>) -> ImageResult<Vec<u8>> {
    let mut out = Vec::new();
    loop {
        let n = c.byte()? as usize;
        if n == 0 {
            break;
        }
        let block = c.take(n)?;
        if out.len() + block.len() > 64 * 1024 {
            return Err(ImageError::ImageTooLarge);
        }
        out.extend_from_slice(block);
    }
    Ok(out)
}

struct LsbBits<'a> {
    data: &'a [u8],
    pos: usize,
    buf: u32,
    bits: u32,
}

impl<'a> LsbBits<'a> {
    fn new(data: &'a [u8]) -> Self {
        Self {
            data,
            pos: 0,
            buf: 0,
            bits: 0,
        }
    }

    fn read(&mut self, n: u32) -> Option<u32> {
        while self.bits < n {
            let b = *self.data.get(self.pos)? as u32;
            self.pos += 1;
            self.buf |= b << self.bits;
            self.bits += 8;
        }
        let mask = (1u32 << n) - 1;
        let v = self.buf & mask;
        self.buf >>= n;
        self.bits -= n;
        Some(v)
    }
}

fn lzw_decode(data: &[u8], min_code_size: u8, max_pixels: usize) -> ImageResult<Vec<u8>> {
    if !(2..=8).contains(&min_code_size) {
        return Err(ImageError::Corrupt);
    }
    let min = min_code_size as u32;
    let clear = 1u16 << min;
    let eoi = clear + 1;
    let mut code_size = min + 1;
    let mut prefix = [0u16; 4096];
    let mut suffix = [0u8; 4096];
    let mut stack = [0u8; 4096];
    let mut next = clear + 2;
    let mut prev: Option<u16> = None;
    let mut first_char = 0u8;
    let mut out = Vec::with_capacity(max_pixels.min(256 * 1024));
    let mut br = LsbBits::new(data);
    while out.len() < max_pixels {
        let Some(raw_code) = br.read(code_size) else {
            break;
        };
        let code = raw_code as u16;
        if code == clear {
            code_size = min + 1;
            next = clear + 2;
            prev = None;
            continue;
        }
        if code == eoi {
            break;
        }
        let Some(prev_code) = prev else {
            if code >= clear {
                return Err(ImageError::Corrupt);
            }
            out.push(code as u8);
            first_char = code as u8;
            prev = Some(code);
            continue;
        };
        let in_code = code;
        let mut cur = code;
        let mut sp = 0usize;
        if cur >= next {
            if cur > next {
                return Err(ImageError::Corrupt);
            }
            stack[sp] = first_char;
            sp += 1;
            cur = prev_code;
        }
        while cur >= clear {
            if cur >= next || sp >= stack.len() {
                return Err(ImageError::Corrupt);
            }
            stack[sp] = suffix[cur as usize];
            sp += 1;
            cur = prefix[cur as usize];
        }
        first_char = cur as u8;
        if sp >= stack.len() {
            return Err(ImageError::Corrupt);
        }
        stack[sp] = first_char;
        sp += 1;
        while sp > 0 {
            sp -= 1;
            if out.len() < max_pixels {
                out.push(stack[sp]);
            }
        }
        if next < 4096 {
            prefix[next as usize] = prev_code;
            suffix[next as usize] = first_char;
            next += 1;
            if next == (1u16 << code_size) && code_size < 12 {
                code_size += 1;
            }
        }
        prev = Some(in_code);
    }
    Ok(out)
}

pub fn decode(data: &[u8]) -> ImageResult<Image> {
    if data.len() < 13 || (&data[..6] != b"GIF87a" && &data[..6] != b"GIF89a") {
        return Err(ImageError::InvalidHeader);
    }
    let mut c = Cursor { data, pos: 6 };
    let screen_w = c.le16()? as u32;
    let screen_h = c.le16()? as u32;
    validate_dimensions(screen_w, screen_h)?;
    let packed = c.byte()?;
    let _bg = c.byte()?;
    let _aspect = c.byte()?;
    let mut global_palette: Vec<[u8; 3]> = Vec::new();
    if packed & 0x80 != 0 {
        let count = 1usize << ((packed & 0x07) + 1);
        global_palette = read_palette(&mut c, count)?;
    }
    let mut transparent: Option<u8> = None;
    let sw = screen_w as usize;
    let sh = screen_h as usize;
    let mut canvas = vec![0u8; sw * sh * 4];

    loop {
        let introducer = c.byte()?;
        match introducer {
            0x21 => {
                let label = c.byte()?;
                let block = read_subblocks(&mut c)?;
                if label == 0xf9 && block.len() >= 4 {
                    let gce_packed = block[0];
                    if gce_packed & 0x01 != 0 {
                        transparent = Some(block[3]);
                    }
                }
            }
            0x2c => {
                let left = c.le16()? as usize;
                let top = c.le16()? as usize;
                let iw = c.le16()? as usize;
                let ih = c.le16()? as usize;
                let ipacked = c.byte()?;
                if iw == 0 || ih == 0 {
                    return Err(ImageError::Corrupt);
                }
                if left + iw > sw || top + ih > sh {
                    return Err(ImageError::Corrupt);
                }
                let palette = if ipacked & 0x80 != 0 {
                    let count = 1usize << ((ipacked & 0x07) + 1);
                    read_palette(&mut c, count)?
                } else {
                    global_palette.clone()
                };
                if palette.is_empty() {
                    return Err(ImageError::Corrupt);
                }
                let interlaced = ipacked & 0x40 != 0;
                let min_code_size = c.byte()?;
                let lzw = read_subblocks(&mut c)?;
                let interlace_pixels = (iw * ih).min(MAX_DECODED_PIXELS);
                let indices = lzw_decode(&lzw, min_code_size, interlace_pixels)?;
                if indices.len() < iw * ih {
                    return Err(ImageError::Corrupt);
                }
                // Map decoded rows onto screen rows (interlaced frames store
                // rows in four passes: 0/8, 4/8, 2/4, 1/2).
                let mut src_row = 0usize;
                let mut draw_row = |y: usize, canvas: &mut Vec<u8>| {
                    if src_row >= ih || y >= sh {
                        return;
                    }
                    for x in 0..iw {
                        let idx = indices[src_row * iw + x];
                        let color = palette.get(idx as usize).copied().unwrap_or([0, 0, 0]);
                        let alpha = if transparent == Some(idx) { 0 } else { 255 };
                        let off = ((top + y) * sw + (left + x)) * 4;
                        canvas[off] = color[0];
                        canvas[off + 1] = color[1];
                        canvas[off + 2] = color[2];
                        canvas[off + 3] = alpha;
                    }
                    src_row += 1;
                };
                if interlaced {
                    for &(start, step) in &[(0usize, 8usize), (4, 8), (2, 4), (1, 2)] {
                        let mut y = start;
                        while y < ih {
                            draw_row(y, &mut canvas);
                            y += step;
                        }
                    }
                } else {
                    for y in 0..ih {
                        draw_row(y, &mut canvas);
                    }
                }
                break; // first frame only
            }
            0x3b => break,
            _ => return Err(ImageError::Corrupt),
        }
    }
    // Also save the picture into the lower bytes (already RGBA).
    Image::new(screen_w, screen_h, canvas)
}
