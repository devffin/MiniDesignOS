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

/// Format a Unix timestamp as a UTC `YYYY-MM-DD HH:MM:SS` string.
pub fn format_utc_datetime(unix: u64, out: &mut TextBuf<32>) -> &str {
    let (year, month, day, hour, minute, second) = utc_from_unix(unix);
    out.clear();
    let _ = write!(
        out,
        "{:04}-{:02}-{:02} {:02}:{:02}:{:02}",
        year, month, day, hour, minute, second
    );
    out.as_str()
}

/// Format a Unix timestamp as a UTC `HH:MM:SS` string.
pub fn format_utc_hms(unix: u64, out: &mut TextBuf<16>) -> &str {
    let (_, _, _, hour, minute, second) = utc_from_unix(unix);
    out.clear();
    let _ = write!(out, "{:02}:{:02}:{:02}", hour, minute, second);
    out.as_str()
}

/// Format a Unix timestamp as a UTC `HH:MM` string.
pub fn format_utc_hm(unix: u64, out: &mut TextBuf<16>) -> &str {
    let (_, _, _, hour, minute, _) = utc_from_unix(unix);
    out.clear();
    let _ = write!(out, "{:02}:{:02}", hour, minute);
    out.as_str()
}

/// Convert a UTC civil date and time to Unix seconds (1970-01-01 00:00:00).
/// Out-of-range fields return `None`.
pub fn unix_time_from_utc(
    year: i64,
    month: u32,
    day: u32,
    hour: u32,
    minute: u32,
    second: u32,
) -> Option<u64> {
    if !(1..=12).contains(&month)
        || !(1..=31).contains(&day)
        || hour > 23
        || minute > 59
        || second > 60
        || year < 1970
    {
        return None;
    }
    // Howard Hinnant's days_from_civil algorithm (proleptic Gregorian).
    let y = year - if month <= 2 { 1 } else { 0 };
    let era = if y >= 0 { y } else { y - 399 } / 400;
    let yoe = y - era * 400;
    let mp = (month as i64 + 9) % 12; // March = 0
    let doy = (153 * mp + 2) / 5 + day as i64 - 1;
    let doe = yoe * 365 + yoe / 4 - yoe / 100 + doy;
    let days = era * 146097 + doe - 719468;
    if days < 0 {
        return None;
    }
    Some(days as u64 * 86400 + hour as u64 * 3600 + minute as u64 * 60 + second as u64)
}

/// Convert Unix seconds to a UTC `(year, month, day, hour, minute, second)` tuple.
pub fn utc_from_unix(unix: u64) -> (i64, u32, u32, u32, u32, u32) {
    let days = (unix / 86400) as i64;
    let secs = (unix % 86400) as u32;
    let z = days + 719468;
    let era = if z >= 0 { z } else { z - 146096 } / 146097;
    let doe = z - era * 146097;
    let yoe = (doe - doe / 1460 + doe / 36524 - doe / 146096) / 365;
    let mut y = yoe + era * 400;
    let doy = doe - (365 * yoe + yoe / 4 - yoe / 100);
    let mp = (5 * doy + 2) / 153;
    let d = (doy - (153 * mp + 2) / 5 + 1) as u32;
    let m = if mp < 10 { mp + 3 } else { mp - 9 } as u32;
    if m <= 2 {
        y += 1;
    }
    (y, m, d, secs / 3600, (secs / 60) % 60, secs % 60)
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
    fn utc_formatting_round_trip() {
        // 2026-12-29 12:00:00 UTC
        const T: u64 = 1_798_545_600;
        let mut dt = TextBuf::<32>::new();
        assert_eq!(format_utc_datetime(T, &mut dt), "2026-12-29 12:00:00");
        let mut hms = TextBuf::<16>::new();
        assert_eq!(format_utc_hms(T, &mut hms), "12:00:00");
        let mut hm = TextBuf::<16>::new();
        assert_eq!(format_utc_hm(T, &mut hm), "12:00");
        assert_eq!(utc_from_unix(T), (2026, 12, 29, 12, 0, 0));
        assert_eq!(unix_time_from_utc(2026, 12, 29, 12, 0, 0), Some(T));
        // Epoch and leap day.
        assert_eq!(utc_from_unix(0), (1970, 1, 1, 0, 0, 0));
        assert_eq!(unix_time_from_utc(2024, 2, 29, 0, 0, 0), Some(1_709_164_800));
    }

    #[test]
    fn utf8_truncation_stays_valid() {
        let mut b = TextBuf::<5>::new();
        let _ = write!(b, "aéé"); // only 4 payload bytes fit; second "é" must not be split
        assert_eq!(b.as_str(), "aé");
    }
}
