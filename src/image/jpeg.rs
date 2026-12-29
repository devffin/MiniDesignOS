//! Baseline / extended-sequential JPEG decoder (8-bit, 1–4 components).
//!
//! Progressive JPEG, arithmetic coding, 12-bit precision and hierarchical
//! modes are rejected cleanly as `UnsupportedFeature`. The IDCT is a separable
//! fixed-point transform (Q14 cosine matrix) so the kernel never needs libm or
//! hardware floating point.

use alloc::vec;
use alloc::vec::Vec;

use super::{be16, validate_dimensions, Image, ImageError, ImageResult};

const ZIGZAG: [usize; 64] = [
    0, 1, 8, 16, 9, 2, 3, 10, 17, 24, 32, 25, 18, 11, 4, 5, 12, 19, 26, 33, 40, 48,
    41, 34, 27, 20, 13, 6, 7, 14, 21, 28, 35, 42, 49, 56, 57, 50, 43, 36, 29, 22, 15,
    23, 30, 37, 44, 51, 58, 59, 52, 45, 38, 31, 39, 46, 53, 60, 61, 54, 47, 55, 62, 63,
];

/// 0.5 * C(u) * cos((2x+1)u*pi/16) in Q14.
const IDCT_M: [[i64; 8]; 8] = [
    [5793, 5793, 5793, 5793, 5793, 5793, 5793, 5793],
    [8035, 6811, 4551, 1598, -1598, -4551, -6811, -8035],
    [7568, 3135, -3135, -7568, -7568, -3135, 3135, 7568],
    [6811, -1598, -8035, -4551, 4551, 8035, 1598, -6811],
    [5793, -5793, -5793, 5793, 5793, -5793, -5793, 5793],
    [4551, -8035, 1598, 6811, -6811, -1598, 8035, -4551],
    [3135, -7568, 7568, -3135, -3135, 7568, -7568, 3135],
    [1598, -4551, 6811, -8035, 8035, -6811, 4551, -1598],
];

#[derive(Clone)]
struct Huffman {
    counts: [u16; 17],
    symbols: Vec<u8>,
}

impl Huffman {
    fn new(counts: [u16; 17], symbols: Vec<u8>) -> ImageResult<Self> {
        let mut total = 0usize;
        for len in 1..=16 {
            total += counts[len] as usize;
        }
        if total != symbols.len() || total == 0 || total > 256 {
            return Err(ImageError::Corrupt);
        }
        // Reject oversubscribed code trees.
        let mut left = 1i32;
        for len in 1..=16 {
            left = (left << 1) - counts[len] as i32;
            if left < 0 {
                return Err(ImageError::Corrupt);
            }
        }
        Ok(Self { counts, symbols })
    }

    fn decode(&self, br: &mut JpegBits<'_>) -> ImageResult<u8> {
        let mut code = 0i32;
        let mut first = 0i32;
        let mut index = 0usize;
        for len in 1..=16 {
            code = (code << 1) | br.read_bit()? as i32;
            let count = self.counts[len] as i32;
            if code - first < count {
                let at = index + (code - first) as usize;
                return self.symbols.get(at).copied().ok_or(ImageError::Corrupt);
            }
            index += count as usize;
            first = (first + count) << 1;
        }
        Err(ImageError::Corrupt)
    }
}

struct JpegBits<'a> {
    data: &'a [u8],
    pos: usize,
    bitbuf: u8,
    bits_left: u8,
}

impl<'a> JpegBits<'a> {
    fn new(data: &'a [u8]) -> Self {
        Self {
            data,
            pos: 0,
            bitbuf: 0,
            bits_left: 0,
        }
    }

    fn fill(&mut self) -> ImageResult<()> {
        let b = *self.data.get(self.pos).ok_or(ImageError::Truncated)?;
        self.pos += 1;
        if b == 0xFF {
            let m = *self.data.get(self.pos).ok_or(ImageError::Truncated)?;
            self.pos += 1;
            if m != 0x00 {
                // A marker inside entropy data is only legal at a restart
                // boundary, where `consume_restart` handles it.
                return Err(ImageError::Corrupt);
            }
        }
        self.bitbuf = b;
        self.bits_left = 8;
        Ok(())
    }

    fn read_bit(&mut self) -> ImageResult<u32> {
        if self.bits_left == 0 {
            self.fill()?;
        }
        self.bits_left -= 1;
        Ok(((self.bitbuf >> self.bits_left) & 1) as u32)
    }

    fn read_bits(&mut self, n: u32) -> ImageResult<u32> {
        let mut v = 0u32;
        for _ in 0..n {
            v = (v << 1) | self.read_bit()?;
        }
        Ok(v)
    }

    fn receive_extend(&mut self, size: u32) -> ImageResult<i32> {
        if size == 0 {
            return Ok(0);
        }
        if size > 16 {
            return Err(ImageError::Corrupt);
        }
        let v = self.read_bits(size)?;
        let half = 1u32 << (size - 1);
        if v < half {
            Ok(v as i32 - ((1i32 << size) - 1))
        } else {
            Ok(v as i32)
        }
    }

    fn align(&mut self) {
        self.bits_left = 0;
    }

    fn consume_restart(&mut self) -> ImageResult<()> {
        if self.bits_left != 0 {
            return Err(ImageError::Corrupt);
        }
        let b = *self.data.get(self.pos).ok_or(ImageError::Truncated)?;
        if b != 0xFF {
            return Err(ImageError::Corrupt);
        }
        self.pos += 1;
        while self.data.get(self.pos) == Some(&0xFF) {
            self.pos += 1;
        }
        let m = *self.data.get(self.pos).ok_or(ImageError::Truncated)?;
        self.pos += 1;
        if (0xD0..=0xD7).contains(&m) {
            Ok(())
        } else {
            Err(ImageError::Corrupt)
        }
    }
}

struct Component {
    id: u8,
    h: usize,
    v: usize,
    tq: usize,
    dc_tbl: usize,
    ac_tbl: usize,
    pred: i32,
    comp_w: usize,
    comp_h: usize,
    blocks_w: usize,
    blocks_h: usize,
    plane_w: usize,
    plane_h: usize,
    plane: Vec<u8>,
}

struct Frame {
    width: usize,
    height: usize,
    max_h: usize,
    max_v: usize,
    mcu_cols: usize,
    mcu_rows: usize,
    comps: Vec<Component>,
    adobe_transform: Option<u8>,
}

struct Decoder {
    qt: [[i32; 64]; 4],
    qt_valid: [bool; 4],
    dc_tables: [Option<Huffman>; 4],
    ac_tables: [Option<Huffman>; 4],
    frame: Option<Frame>,
    restart_interval: u16,
    scans: usize,
    last_scan_end: usize,
}

impl Decoder {
    fn new() -> Self {
        Self {
            qt: [[0; 64]; 4],
            qt_valid: [false; 4],
            dc_tables: [None, None, None, None],
            ac_tables: [None, None, None, None],
            frame: None,
            restart_interval: 0,
            scans: 0,
            last_scan_end: 0,
        }
    }

    fn parse_dqt(&mut self, payload: &[u8]) -> ImageResult<()> {
        let mut p = 0usize;
        while p < payload.len() {
            let info = payload[p];
            p += 1;
            let pq = info >> 4;
            let tq = (info & 0x0f) as usize;
            if pq > 1 || tq >= 4 {
                return Err(ImageError::Corrupt);
            }
            let need = if pq == 1 { 128 } else { 64 };
            if p + need > payload.len() {
                return Err(ImageError::Truncated);
            }
            for i in 0..64 {
                let v = if pq == 0 {
                    let v = payload[p] as i32;
                    p += 1;
                    v
                } else {
                    let v = be16(payload, p).ok_or(ImageError::Truncated)? as i32;
                    p += 2;
                    v
                };
                if v == 0 {
                    return Err(ImageError::Corrupt);
                }
                self.qt[tq][ZIGZAG[i]] = v;
            }
            self.qt_valid[tq] = true;
        }
        Ok(())
    }

    fn parse_dht(&mut self, payload: &[u8]) -> ImageResult<()> {
        let mut p = 0usize;
        while p < payload.len() {
            let info = payload[p];
            p += 1;
            let class = info >> 4;
            let id = (info & 0x0f) as usize;
            if class > 1 || id >= 4 {
                return Err(ImageError::Corrupt);
            }
            if p + 16 > payload.len() {
                return Err(ImageError::Truncated);
            }
            let mut counts = [0u16; 17];
            let mut total = 0usize;
            for len in 1..=16 {
                counts[len] = payload[p + len - 1] as u16;
                total += counts[len] as usize;
            }
            p += 16;
            if total == 0 || total > 256 || p + total > payload.len() {
                return Err(ImageError::Truncated);
            }
            let symbols = payload[p..p + total].to_vec();
            p += total;
            let table = Huffman::new(counts, symbols)?;
            if class == 0 {
                self.dc_tables[id] = Some(table);
            } else {
                self.ac_tables[id] = Some(table);
            }
        }
        Ok(())
    }

    fn parse_sof(&mut self, payload: &[u8]) -> ImageResult<()> {
        if self.frame.is_some() {
            return Err(ImageError::Corrupt);
        }
        if payload.len() < 6 {
            return Err(ImageError::Truncated);
        }
        let precision = payload[0];
        if precision != 8 {
            return Err(ImageError::UnsupportedFeature);
        }
        let height = be16(payload, 1).ok_or(ImageError::Truncated)? as u32;
        let width = be16(payload, 3).ok_or(ImageError::Truncated)? as u32;
        validate_dimensions(width, height)?;
        let ncomp = payload[5] as usize;
        if ncomp == 0 || ncomp > 4 {
            return Err(ImageError::UnsupportedFeature);
        }
        if payload.len() < 6 + 3 * ncomp {
            return Err(ImageError::Truncated);
        }
        let mut raw = Vec::with_capacity(ncomp);
        let mut max_h = 1usize;
        let mut max_v = 1usize;
        for i in 0..ncomp {
            let off = 6 + i * 3;
            let id = payload[off];
            let hv = payload[off + 1];
            let h = (hv >> 4) as usize;
            let v = (hv & 0x0f) as usize;
            let tq = payload[off + 2] as usize;
            if h == 0 || v == 0 || h > 4 || v > 4 || tq >= 4 {
                return Err(ImageError::Corrupt);
            }
            max_h = max_h.max(h);
            max_v = max_v.max(v);
            raw.push((id, h, v, tq));
        }
        let width = width as usize;
        let height = height as usize;
        let mcu_w = 8 * max_h;
        let mcu_h = 8 * max_v;
        let mcu_cols = (width + mcu_w - 1) / mcu_w;
        let mcu_rows = (height + mcu_h - 1) / mcu_h;
        let mut comps = Vec::with_capacity(ncomp);
        let mut plane_total = 0usize;
        for &(id, h, v, tq) in &raw {
            let comp_w = (width * h + max_h - 1) / max_h;
            let comp_h = (height * v + max_v - 1) / max_v;
            let blocks_w = (comp_w + 7) / 8;
            let blocks_h = (comp_h + 7) / 8;
            let plane_w = blocks_w.max(mcu_cols * h) * 8;
            let plane_h = blocks_h.max(mcu_rows * v) * 8;
            let bytes = plane_w.checked_mul(plane_h).ok_or(ImageError::ImageTooLarge)?;
            plane_total = plane_total.checked_add(bytes).ok_or(ImageError::ImageTooLarge)?;
            if plane_total > 4 * super::MAX_IMAGE_PIXELS + 1024 * 1024 {
                return Err(ImageError::ImageTooLarge);
            }
            comps.push(Component {
                id,
                h,
                v,
                tq,
                dc_tbl: 0,
                ac_tbl: 0,
                pred: 0,
                comp_w,
                comp_h,
                blocks_w,
                blocks_h,
                plane_w,
                plane_h,
                plane: vec![0u8; bytes],
            });
        }
        self.frame = Some(Frame {
            width,
            height,
            max_h,
            max_v,
            mcu_cols,
            mcu_rows,
            comps,
            adobe_transform: None,
        });
        Ok(())
    }

    fn parse_sos(&mut self, payload: &[u8], entropy_start: usize, data: &[u8]) -> ImageResult<()> {
        let Some(frame) = self.frame.as_mut() else {
            return Err(ImageError::Corrupt);
        };
        if payload.is_empty() {
            return Err(ImageError::Truncated);
        }
        let ns = payload[0] as usize;
        if ns == 0 || ns > 4 || ns > frame.comps.len() || payload.len() < 1 + 2 * ns + 3 {
            return Err(ImageError::Corrupt);
        }
        let mut scan: Vec<usize> = Vec::with_capacity(ns);
        let mut settings: Vec<(usize, usize, usize)> = Vec::with_capacity(ns);
        for i in 0..ns {
            let cs = payload[1 + i * 2];
            let tables = payload[1 + i * 2 + 1];
            let td = (tables >> 4) as usize;
            let ta = (tables & 0x0f) as usize;
            if td >= 4 || ta >= 4 {
                return Err(ImageError::Corrupt);
            }
            let Some(ci) = frame.comps.iter().position(|c| c.id == cs) else {
                return Err(ImageError::Corrupt);
            };
            if scan.contains(&ci) {
                return Err(ImageError::Corrupt);
            }
            scan.push(ci);
            settings.push((ci, td, ta));
        }
        let ss = payload[1 + 2 * ns];
        let se = payload[2 + 2 * ns];
        let ahal = payload[3 + 2 * ns];
        if ss != 0 || se != 63 || ahal != 0 {
            return Err(ImageError::UnsupportedFeature);
        }
        for &(ci, td, ta) in &settings {
            if self.dc_tables[td].is_none() || self.ac_tables[ta].is_none() {
                return Err(ImageError::Corrupt);
            }
            frame.comps[ci].dc_tbl = td;
            frame.comps[ci].ac_tbl = ta;
            frame.comps[ci].pred = 0;
        }
        let scan_end = find_scan_end(data, entropy_start)?;
        let segment = &data[entropy_start..scan_end];
        self.decode_scan(segment, &scan)?;
        self.scans += 1;
        // Return the scan end via a side channel is avoided by storing it in a
        // cell-like local: we encode the new position in `parse_sos`'s caller
        // through a dedicated field update below.
        self.last_scan_end = scan_end;
        Ok(())
    }

    fn decode_scan(&mut self, segment: &[u8], scan: &[usize]) -> ImageResult<()> {
        let (single, total_mcus, mcu_cols, dims) = {
            let frame = self.frame.as_ref().ok_or(ImageError::Corrupt)?;
            let dims: Vec<(usize, usize, usize)> = frame
                .comps
                .iter()
                .map(|c| (c.h, c.v, c.blocks_w))
                .collect();
            let single = scan.len() == 1;
            let total = if single {
                let c = &frame.comps[scan[0]];
                c.blocks_w * c.blocks_h
            } else {
                frame.mcu_cols * frame.mcu_rows
            };
            (single, total, frame.mcu_cols, dims)
        };
        let mut br = JpegBits::new(segment);
        let restart = self.restart_interval as usize;
        let mut since_restart = 0usize;
        for mcu in 0..total_mcus {
            if single {
                let ci = scan[0];
                let blocks_w = dims[ci].2;
                let bx = mcu % blocks_w;
                let by = mcu / blocks_w;
                self.decode_one_block(&mut br, ci, bx, by)?;
            } else {
                let mc = mcu % mcu_cols;
                let mr = mcu / mcu_cols;
                for &ci in scan {
                    let (h, v, _) = dims[ci];
                    for vi in 0..v {
                        for hi in 0..h {
                            let bx = mc * h + hi;
                            let by = mr * v + vi;
                            self.decode_one_block(&mut br, ci, bx, by)?;
                        }
                    }
                }
            }
            since_restart += 1;
            if restart > 0 && since_restart == restart && mcu + 1 < total_mcus {
                br.align();
                br.consume_restart()?;
                if let Some(frame) = self.frame.as_mut() {
                    for &ci in scan {
                        frame.comps[ci].pred = 0;
                    }
                }
                since_restart = 0;
            }
        }
        Ok(())
    }

    fn decode_one_block(
        &mut self,
        br: &mut JpegBits<'_>,
        ci: usize,
        bx: usize,
        by: usize,
    ) -> ImageResult<()> {
        let (tq, dc_id, ac_id) = {
            let frame = self.frame.as_ref().ok_or(ImageError::Corrupt)?;
            let c = frame.comps.get(ci).ok_or(ImageError::Corrupt)?;
            (c.tq, c.dc_tbl, c.ac_tbl)
        };
        if !self.qt_valid[tq] {
            return Err(ImageError::Corrupt);
        }
        let Some(dc) = self.dc_tables[dc_id].as_ref() else {
            return Err(ImageError::Corrupt);
        };
        let Some(ac) = self.ac_tables[ac_id].as_ref() else {
            return Err(ImageError::Corrupt);
        };
        let qt = &self.qt[tq];
        let comp = &mut self.frame.as_mut().ok_or(ImageError::Corrupt)?.comps[ci];
        let mut coeff = [0i64; 64];
        let t = dc.decode(br)? as u32;
        let diff = br.receive_extend(t)?;
        comp.pred = comp.pred.wrapping_add(diff);
        coeff[0] = comp.pred as i64 * qt[0] as i64;
        let mut k = 1usize;
        while k < 64 {
            let rs = ac.decode(br)?;
            let r = (rs >> 4) as usize;
            let s = (rs & 0x0f) as u32;
            if s == 0 {
                if r == 15 {
                    k += 16;
                    continue;
                }
                break;
            }
            k += r;
            if k >= 64 {
                return Err(ImageError::Corrupt);
            }
            let val = br.receive_extend(s)?;
            let natural = ZIGZAG[k];
            coeff[natural] = val as i64 * qt[natural] as i64;
            k += 1;
        }
        let block = idct_block(&coeff);
        let x0 = bx * 8;
        let y0 = by * 8;
        for row in 0..8 {
            let dy = y0 + row;
            if dy >= comp.plane_h {
                continue;
            }
            let dst_row = dy * comp.plane_w;
            for col in 0..8 {
                let dx = x0 + col;
                if dx < comp.plane_w {
                    comp.plane[dst_row + dx] = block[row * 8 + col];
                }
            }
        }
        Ok(())
    }

    fn finish(&self) -> ImageResult<Image> {
        let frame = self.frame.as_ref().ok_or(ImageError::Corrupt)?;
        if self.scans == 0 || frame.comps.is_empty() {
            return Err(ImageError::Corrupt);
        }
        let w = frame.width;
        let h = frame.height;
        let mut pixels = vec![0u8; w * h * 4];
        let ncomp = frame.comps.len();
        let is_rgb = ncomp == 3
            && (frame.adobe_transform == Some(0)
                || (frame.comps[0].id == b'R' && frame.comps[1].id == b'G' && frame.comps[2].id == b'B'));
        let is_cmyk = ncomp == 4;
        for y in 0..h {
            for x in 0..w {
                let sample = |ci: usize| -> u8 {
                    let c = &frame.comps[ci];
                    let cx = ((x * c.h) / frame.max_h).min(c.comp_w.saturating_sub(1));
                    let cy = ((y * c.v) / frame.max_v).min(c.comp_h.saturating_sub(1));
                    c.plane
                        .get(cy * c.plane_w + cx)
                        .copied()
                        .unwrap_or(0)
                };
                let rgba = if ncomp == 1 {
                    let g = sample(0);
                    [g, g, g, 255]
                } else if ncomp == 3 {
                    let (a, b, c) = (sample(0), sample(1), sample(2));
                    if is_rgb {
                        [a, b, c, 255]
                    } else {
                        let yv = a as i32;
                        let cb = b as i32 - 128;
                        let cr = c as i32 - 128;
                        let r = clamp8(yv + ((91881 * cr) >> 16));
                        let g = clamp8(yv - ((22554 * cb + 46802 * cr) >> 16));
                        let bl = clamp8(yv + ((116130 * cb) >> 16));
                        [r, g, bl, 255]
                    }
                } else if is_cmyk {
                    let c = sample(0) as u32;
                    let m = sample(1) as u32;
                    let yv = sample(2) as u32;
                    let k = sample(3) as u32;
                    [
                        ((c * k) / 255) as u8,
                        ((m * k) / 255) as u8,
                        ((yv * k) / 255) as u8,
                        255,
                    ]
                } else {
                    [0, 0, 0, 255]
                };
                let off = (y * w + x) * 4;
                pixels[off..off + 4].copy_from_slice(&rgba);
            }
        }
        Image::new(w as u32, h as u32, pixels)
    }
}

fn clamp8(v: i32) -> u8 {
    if v < 0 {
        0
    } else if v > 255 {
        255
    } else {
        v as u8
    }
}

fn idct_block(coeff: &[i64; 64]) -> [u8; 64] {
    let mut temp = [0i64; 64];
    // Horizontal pass: temp[v*8 + x] = sum_u M[u][x] * coeff[v*8 + u].
    for v in 0..8 {
        let row = v * 8;
        for x in 0..8 {
            let mut sum = 0i64;
            for u in 0..8 {
                sum += IDCT_M[u][x] * coeff[row + u];
            }
            temp[row + x] = sum;
        }
    }
    let mut out = [0u8; 64];
    const ROUND: i64 = 1 << 27;
    for y in 0..8 {
        for x in 0..8 {
            let mut sum = 0i64;
            for v in 0..8 {
                sum += IDCT_M[v][y] * temp[v * 8 + x];
            }
            let val = ((sum + ROUND) >> 28) + 128;
            out[y * 8 + x] = clamp8(val as i32);
        }
    }
    out
}

fn find_scan_end(data: &[u8], start: usize) -> ImageResult<usize> {
    let mut i = start;
    while i < data.len() {
        if data[i] == 0xFF {
            let mut j = i + 1;
            while j < data.len() && data[j] == 0xFF {
                j += 1;
            }
            if j >= data.len() {
                return Err(ImageError::Truncated);
            }
            let m = data[j];
            if m == 0x00 || (0xD0..=0xD7).contains(&m) {
                i = j + 1;
                continue;
            }
            return Ok(i);
        }
        i += 1;
    }
    Err(ImageError::Truncated)
}

pub fn decode(data: &[u8]) -> ImageResult<Image> {
    if data.len() < 4 || data[0] != 0xFF || data[1] != 0xD8 {
        return Err(ImageError::InvalidHeader);
    }
    let mut dec = Decoder::new();
    let mut pos = 2usize;
    let mut saw_eoi = false;
    while pos < data.len() {
        if data[pos] != 0xFF {
            pos += 1;
            continue;
        }
        while pos < data.len() && data[pos] == 0xFF {
            pos += 1;
        }
        if pos >= data.len() {
            break;
        }
        let marker = data[pos];
        pos += 1;
        match marker {
            0xD9 => {
                saw_eoi = true;
                break;
            }
            0xD8 | 0x01 | 0xD0..=0xD7 => continue,
            0xC0 | 0xC1 => {
                let payload = segment(data, &mut pos)?;
                dec.parse_sof(payload)?;
            }
            0xC2 | 0xC3 | 0xC5..=0xC7 | 0xC9..=0xCB | 0xCD..=0xCF => {
                return Err(ImageError::UnsupportedFeature);
            }
            0xC4 => {
                let payload = segment(data, &mut pos)?;
                dec.parse_dht(payload)?;
            }
            0xDB => {
                let payload = segment(data, &mut pos)?;
                dec.parse_dqt(payload)?;
            }
            0xDD => {
                let payload = segment(data, &mut pos)?;
                if payload.len() < 2 {
                    return Err(ImageError::Truncated);
                }
                dec.restart_interval = be16(payload, 0).unwrap_or(0);
            }
            0xDA => {
                let payload = segment(data, &mut pos)?;
                let entropy_start = pos;
                dec.parse_sos(payload, entropy_start, data)?;
                pos = dec.last_scan_end;
            }
            0xEE => {
                let payload = segment(data, &mut pos)?;
                if payload.len() >= 12 && &payload[..5] == b"Adobe" {
                    if let Some(frame) = dec.frame.as_mut() {
                        frame.adobe_transform = Some(payload[11]);
                    }
                }
            }
            _ => {
                let _ = segment(data, &mut pos)?;
            }
        }
    }
    if !saw_eoi && dec.scans == 0 {
        return Err(ImageError::Truncated);
    }
    dec.finish()
}

fn segment<'a>(data: &'a [u8], pos: &mut usize) -> ImageResult<&'a [u8]> {
    let len = be16(data, *pos).ok_or(ImageError::Truncated)? as usize;
    if len < 2 {
        return Err(ImageError::Corrupt);
    }
    let end = pos.checked_add(len).ok_or(ImageError::Truncated)?;
    if end > data.len() {
        return Err(ImageError::Truncated);
    }
    let payload = &data[*pos + 2..end];
    *pos = end;
    Ok(payload)
}
