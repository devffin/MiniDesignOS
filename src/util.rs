//! Small formatting helpers usable without `std`.

use core::fmt::{self, Write};

/// Fixed-capacity UTF-8 string buffer implementing `core::fmt::Write`.
pub struct TextBuf<const N: usize> {
    buf: [u8; N],
    len: usize,
}

impl<const N: usize> TextBuf<N> {
    pub const fn new() -> Self {
        Self { buf: [0; N], len: 0 }
    }

    pub fn clear(&mut self) {
        self.len = 0;
        if N > 0 {
            self.buf[0] = 0;
        }
    }

    pub fn as_str(&self) -> &str {
        // Only valid UTF-8 is ever written through `Write::write_str`.
        core::str::from_utf8(&self.buf[..self.len]).unwrap_or("")
    }

    pub fn push_str(&mut self, s: &str) {
        let _ = self.write_str(s);
    }
}

impl<const N: usize> Default for TextBuf<N> {
    fn default() -> Self {
        Self::new()
    }
}

impl<const N: usize> Write for TextBuf<N> {
    fn write_str(&mut self, s: &str) -> fmt::Result {
        let bytes = s.as_bytes();
        let remaining = N.saturating_sub(self.len + 1); // keep NUL terminator room
        let mut count = bytes.len().min(remaining);
        // Never split a multi-byte UTF-8 sequence: `as_str` would become invalid.
        while count > 0 && !s.is_char_boundary(count) {
            count -= 1;
        }
        self.buf[self.len..self.len + count].copy_from_slice(&bytes[..count]);
        self.len += count;
        if N > 0 {
            self.buf[self.len] = 0;
        }
        if count < bytes.len() {
            return Err(fmt::Error);
        }
        Ok(())
    }
}

/// Format a duration in ticks (100 Hz) as `HH:MM:SS`.
pub fn format_uptime(ticks: u64, out: &mut TextBuf<32>) -> &str {
    let secs = ticks / 100;
    let h = secs / 3600;
    let m = (secs / 60) % 60;
    let s = secs % 60;
    out.clear();
    let _ = write!(out, "{:02}:{:02}:{:02}", h, m, s);
    out.as_str()
}

/// Format a byte count with a binary unit (`KiB`, `MiB`, `GiB`).
pub fn format_bytes(bytes: u64, out: &mut TextBuf<32>) -> &str {
    out.clear();
    if bytes < 1024 {
        let _ = write!(out, "{} o", bytes);
    } else if bytes < 1024 * 1024 {
        let whole = bytes / 1024;
        let tenth = ((bytes % 1024) * 10) / 1024;
        let _ = write!(out, "{}.{} KiB", whole, tenth);
    } else if bytes < 1024 * 1024 * 1024 {
        let mib = bytes / (1024 * 1024);
        let tenth = ((bytes % (1024 * 1024)) * 10) / (1024 * 1024);
        let _ = write!(out, "{}.{} MiB", mib, tenth);
    } else {
        let gib = bytes / (1024 * 1024 * 1024);
        let hundredth = ((bytes % (1024 * 1024 * 1024)) * 100) / (1024 * 1024 * 1024);
        let _ = write!(out, "{}.{:02} GiB", gib, hundredth);
    }
    out.as_str()
}

/// Clamp `v` into `min..=max`.
pub const fn clamp(v: i32, min: i32, max: i32) -> i32 {
    if v < min { min } else if v > max { max } else { v }
}

/// Clamp a float into `min..=max`.
pub fn clampf(v: f32, min: f32, max: f32) -> f32 {
    if v < min { min } else if v > max { max } else { v }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn text_buf_formats_and_truncates() {
        let mut b = TextBuf::<16>::new();
        let _ = write!(b, "Mini{}", "DesignOS");
        assert_eq!(b.as_str(), "MiniDesignOS");
        let _ = write!(b, " ? trop long");
        assert_eq!(b.as_str().len(), 15);
        b.clear();
        assert_eq!(b.as_str(), "");
    }

    #[test]
    fn uptime_and_bytes() {
        let mut b = TextBuf::<32>::new();
        assert_eq!(format_uptime(366_100, &mut b), "01:01:01");
        assert_eq!(format_bytes(2048, &mut b), "2.0 KiB");
        assert_eq!(format_bytes(512, &mut b), "512 o");
    }

    #[test]
    fn utf8_truncation_stays_valid() {
        let mut b = TextBuf::<5>::new();
        let _ = write!(b, "aéé"); // only 4 payload bytes fit; second "é" must not be split
        assert_eq!(b.as_str(), "aé");
    }
}
