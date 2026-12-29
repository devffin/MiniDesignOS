//! Minimal RFC 1950 (zlib) / RFC 1951 (DEFLATE) decompressor used by the PNG
//! decoder. No external crates and no floating point.

use alloc::vec;
use alloc::vec::Vec;

use super::ImageError;

const MAX_BITS: usize = 15;
const MAX_LIT_LEN: usize = 288;

const LENGTH_BASE: [u16; 29] = [
    3, 4, 5, 6, 7, 8, 9, 10, 11, 13, 15, 17, 19, 23, 27, 31, 35, 43, 51, 59,
    67, 83, 99, 115, 131, 163, 195, 227, 258,
];
const LENGTH_EXTRA: [u8; 29] = [
    0, 0, 0, 0, 0, 0, 0, 0, 1, 1, 1, 1, 2, 2, 2, 2, 3, 3, 3, 3, 4, 4, 4, 4,
    5, 5, 5, 5, 0,
];
const DIST_BASE: [u16; 30] = [
    1, 2, 3, 4, 5, 7, 9, 13, 17, 25, 33, 49, 65, 97, 129, 193, 257, 385, 513,
    769, 1025, 1537, 2049, 3073, 4097, 6145, 8193, 12289, 16385, 24577,
];
const DIST_EXTRA: [u8; 30] = [
    0, 0, 0, 0, 1, 1, 2, 2, 3, 3, 4, 4, 5, 5, 6, 6, 7, 7, 8, 8, 9, 9, 10, 10,
    11, 11, 12, 12, 13, 13,
];
const CODE_LENGTH_ORDER: [usize; 19] = [
    16, 17, 18, 0, 8, 7, 9, 6, 10, 5, 11, 4, 12, 3, 13, 2, 14, 1, 15,
];

struct BitReader<'a> {
    data: &'a [u8],
    pos: usize,
    bitbuf: u32,
    bitcnt: u32,
}

impl<'a> BitReader<'a> {
    fn new(data: &'a [u8]) -> Self {
        Self {
            data,
            pos: 0,
            bitbuf: 0,
            bitcnt: 0,
        }
    }

    fn bits(&mut self, n: u32) -> Result<u32, ImageError> {
        if n == 0 {
            return Ok(0);
        }
        while self.bitcnt < n {
            if self.pos >= self.data.len() {
                return Err(ImageError::Truncated);
            }
            self.bitbuf |= (self.data[self.pos] as u32) << self.bitcnt;
            self.pos += 1;
            self.bitcnt += 8;
        }
        let mask = if n >= 32 { u32::MAX } else { (1u32 << n) - 1 };
        let value = self.bitbuf & mask;
        self.bitbuf >>= n;
        self.bitcnt -= n;
        Ok(value)
    }

    fn align_byte(&mut self) {
        let drop = self.bitcnt % 8;
        self.bitbuf >>= drop;
        self.bitcnt -= drop;
    }
}

struct Huffman {
    counts: [u16; MAX_BITS + 1],
    symbols: Vec<u16>,
}

impl Huffman {
    fn from_lengths(lengths: &[u8]) -> Result<Self, ImageError> {
        let mut counts = [0u16; MAX_BITS + 1];
        for &len in lengths {
            if len as usize > MAX_BITS {
                return Err(ImageError::Corrupt);
            }
            counts[len as usize] = counts[len as usize].saturating_add(1);
        }
        // Check for oversubscribed code (an incomplete code is only valid for
        // a single-symbol alphabet, which callers accept).
        let mut left = 1i32;
        for len in 1..=MAX_BITS {
            left <<= 1;
            left -= counts[len] as i32;
            if left < 0 {
                return Err(ImageError::Corrupt);
            }
        }
        let mut offsets = [0usize; MAX_BITS + 1];
        let mut total = 0usize;
        for len in 1..=MAX_BITS {
            offsets[len] = total;
            total += counts[len] as usize;
        }
        let mut symbols = vec![0u16; total];
        for (sym, &len) in lengths.iter().enumerate() {
            if len > 0 {
                let idx = offsets[len as usize];
                if idx >= symbols.len() {
                    return Err(ImageError::Corrupt);
                }
                symbols[idx] = sym as u16;
                offsets[len as usize] += 1;
            }
        }
        Ok(Self { counts, symbols })
    }

    fn decode(&self, br: &mut BitReader<'_>) -> Result<u16, ImageError> {
        let mut code = 0i32;
        let mut first = 0i32;
        let mut index = 0usize;
        for len in 1..=MAX_BITS {
            code |= br.bits(1)? as i32;
            let count = self.counts[len] as i32;
            if code - first < count {
                let at = index + (code - first) as usize;
                return self.symbols.get(at).copied().ok_or(ImageError::Corrupt);
            }
            index += count as usize;
            first = (first + count) << 1;
            code <<= 1;
        }
        Err(ImageError::Corrupt)
    }
}

fn fixed_tables() -> Result<(Huffman, Huffman), ImageError> {
    let mut lit = [0u8; MAX_LIT_LEN];
    for (i, len) in lit.iter_mut().enumerate() {
        *len = if i < 144 {
            8
        } else if i < 256 {
            9
        } else if i < 280 {
            7
        } else {
            8
        };
    }
    let dist = [5u8; 32];
    Ok((Huffman::from_lengths(&lit)?, Huffman::from_lengths(&dist)?))
}

fn adler32(data: &[u8]) -> u32 {
    const MOD: u32 = 65521;
    let mut a = 1u32;
    let mut b = 0u32;
    for chunk in data.chunks(5552) {
        for &byte in chunk {
            a += byte as u32;
            b += a;
        }
        a %= MOD;
        b %= MOD;
    }
    (b << 16) | a
}

/// Decompress a zlib stream, refusing outputs larger than `max_out` bytes.
pub fn zlib_decompress(input: &[u8], max_out: usize) -> Result<Vec<u8>, ImageError> {
    if input.len() < 6 {
        return Err(ImageError::Truncated);
    }
    let cmf = input[0];
    let flg = input[1];
    if cmf & 0x0f != 8 || (cmf >> 4) > 7 {
        return Err(ImageError::Corrupt);
    }
    if ((cmf as u16) << 8 | flg as u16) % 31 != 0 {
        return Err(ImageError::Corrupt);
    }
    if flg & 0x20 != 0 {
        return Err(ImageError::UnsupportedFeature);
    }
    let deflate = &input[2..input.len() - 4];
    let mut br = BitReader::new(deflate);
    let mut out: Vec<u8> = Vec::new();
    loop {
        let final_block = br.bits(1)? != 0;
        let btype = br.bits(2)?;
        match btype {
            0 => {
                br.align_byte();
                let len = br.bits(16)? as usize;
                let nlen = br.bits(16)? as usize;
                if len ^ nlen != 0xffff {
                    return Err(ImageError::Corrupt);
                }
                if out.len() + len > max_out {
                    return Err(ImageError::ImageTooLarge);
                }
                for _ in 0..len {
                    out.push(br.bits(8)? as u8);
                }
            }
            1 | 2 => {
                let (lit, dist) = if btype == 1 {
                    fixed_tables()?
                } else {
                    dynamic_tables(&mut br)?
                };
                loop {
                    let sym = lit.decode(&mut br)?;
                    if sym < 256 {
                        if out.len() >= max_out {
                            return Err(ImageError::ImageTooLarge);
                        }
                        out.push(sym as u8);
                    } else if sym == 256 {
                        break;
                    } else if sym <= 285 {
                        let idx = (sym - 257) as usize;
                        let extra = LENGTH_EXTRA[idx] as u32;
                        let length = LENGTH_BASE[idx] as usize + br.bits(extra)? as usize;
                        let dsym = dist.decode(&mut br)? as usize;
                        if dsym >= 30 {
                            return Err(ImageError::Corrupt);
                        }
                        let dextra = DIST_EXTRA[dsym] as u32;
                        let distance = DIST_BASE[dsym] as usize + br.bits(dextra)? as usize;
                        if distance == 0 || distance > out.len() {
                            return Err(ImageError::Corrupt);
                        }
                        if out.len() + length > max_out {
                            return Err(ImageError::ImageTooLarge);
                        }
                        let mut src = out.len() - distance;
                        for _ in 0..length {
                            let byte = out[src];
                            out.push(byte);
                            src += 1;
                        }
                    } else {
                        return Err(ImageError::Corrupt);
                    }
                }
            }
            _ => return Err(ImageError::Corrupt),
        }
        if final_block {
            break;
        }
    }
    br.align_byte();
    let expected = u32::from_be_bytes([
        input[input.len() - 4],
        input[input.len() - 3],
        input[input.len() - 2],
        input[input.len() - 1],
    ]);
    if adler32(&out) != expected {
        return Err(ImageError::Corrupt);
    }
    Ok(out)
}

fn dynamic_tables(br: &mut BitReader<'_>) -> Result<(Huffman, Huffman), ImageError> {
    let hlit = br.bits(5)? as usize + 257;
    let hdist = br.bits(5)? as usize + 1;
    let hclen = br.bits(4)? as usize + 4;
    if hlit > 286 || hdist > 30 {
        return Err(ImageError::Corrupt);
    }
    let mut cl_lengths = [0u8; 19];
    for i in 0..hclen {
        cl_lengths[CODE_LENGTH_ORDER[i]] = br.bits(3)? as u8;
    }
    let cl = Huffman::from_lengths(&cl_lengths)?;
    let total = hlit + hdist;
    let mut lengths = vec![0u8; total];
    let mut i = 0usize;
    while i < total {
        let sym = cl.decode(br)?;
        match sym {
            0..=15 => {
                lengths[i] = sym as u8;
                i += 1;
            }
            16 => {
                if i == 0 {
                    return Err(ImageError::Corrupt);
                }
                let prev = lengths[i - 1];
                let repeat = br.bits(2)? as usize + 3;
                if i + repeat > total {
                    return Err(ImageError::Corrupt);
                }
                for _ in 0..repeat {
                    lengths[i] = prev;
                    i += 1;
                }
            }
            17 => {
                let repeat = br.bits(3)? as usize + 3;
                if i + repeat > total {
                    return Err(ImageError::Corrupt);
                }
                i += repeat;
            }
            18 => {
                let repeat = br.bits(7)? as usize + 11;
                if i + repeat > total {
                    return Err(ImageError::Corrupt);
                }
                i += repeat;
            }
            _ => return Err(ImageError::Corrupt),
        }
    }
    if lengths[256] == 0 {
        return Err(ImageError::Corrupt);
    }
    let lit = Huffman::from_lengths(&lengths[..hlit])?;
    let dist = Huffman::from_lengths(&lengths[hlit..])?;
    Ok((lit, dist))
}
