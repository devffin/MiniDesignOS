//! Serial log formatting helpers shared by the kernel logger and host tests.

use crate::util::TextBuf;
use core::fmt::Write;

/// Kernel timer frequency used for log timestamps (PIT at 100 Hz).
pub const TICK_HZ: u64 = 100;

/// Log severity, from most verbose (`Debug`) to most severe (`Error`).
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord)]
pub enum Level {
    Debug = 0,
    Info = 1,
    Warn = 2,
    Error = 3,
}

impl Level {
    /// Fixed label used in serial log lines.
    pub const fn label(self) -> &'static str {
        match self {
            Level::Debug => "DEBUG",
            Level::Info => "INFO",
            Level::Warn => "WARN",
            Level::Error => "ERROR",
        }
    }

    /// Lowercase name used in structured `key=value` fields.
    pub const fn name(self) -> &'static str {
        match self {
            Level::Debug => "debug",
            Level::Info => "info",
            Level::Warn => "warn",
            Level::Error => "error",
        }
    }

    /// Parse a level name (case-insensitive).
    pub fn from_name(name: &str) -> Option<Self> {
        if name.eq_ignore_ascii_case("debug") || name.eq_ignore_ascii_case("dbg") {
            Some(Level::Debug)
        } else if name.eq_ignore_ascii_case("info") {
            Some(Level::Info)
        } else if name.eq_ignore_ascii_case("warn") || name.eq_ignore_ascii_case("warning") {
            Some(Level::Warn)
        } else if name.eq_ignore_ascii_case("error") || name.eq_ignore_ascii_case("err") {
            Some(Level::Error)
        } else {
            None
        }
    }
}

/// Parse an optional `loglevel=<level>` token from a kernel command line.
pub fn parse_log_level(cmdline: &str) -> Option<Level> {
    for token in cmdline.split_whitespace() {
        if let Some(value) = token.strip_prefix("loglevel=") {
            if let Some(level) = Level::from_name(value) {
                return Some(level);
            }
        }
    }
    None
}

/// Format a tick count as right-aligned `seconds.milliseconds` (e.g. `  123.450`).
pub fn format_timestamp(ticks: u64, hz: u64, out: &mut TextBuf<24>) -> &str {
    out.clear();
    let hz = if hz == 0 { 1 } else { hz };
    let secs = ticks / hz;
    let millis = (ticks % hz) * 1000 / hz;
    let _ = write!(out, "{:>5}.{:03}", secs, millis);
    out.as_str()
}

/// Human-readable name for CPU exception vectors `0..=31`.
pub fn vector_name(vector: u64) -> Option<&'static str> {
    Some(match vector {
        0 => "#DE divide error",
        1 => "#DB debug exception",
        2 => "NMI",
        3 => "#BP breakpoint",
        4 => "#OF overflow",
        5 => "#BR bound range exceeded",
        6 => "#UD invalid opcode",
        7 => "#NM device not available",
        8 => "#DF double fault",
        9 => "coprocessor segment overrun",
        10 => "#TS invalid TSS",
        11 => "#NP segment not present",
        12 => "#SS stack-segment fault",
        13 => "#GP general protection",
        14 => "#PF page fault",
        15 => "reserved vector",
        16 => "#MF x87 floating-point",
        17 => "#AC alignment check",
        18 => "#MC machine check",
        19 => "#XM SIMD floating-point",
        20 => "#VE virtualization",
        21 => "#CP control protection",
        22..=31 => "reserved exception",
        _ => return None,
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn timestamps_are_seconds_and_milliseconds() {
        let mut b = TextBuf::<24>::new();
        assert_eq!(format_timestamp(0, TICK_HZ, &mut b), "    0.000");
        assert_eq!(format_timestamp(5, TICK_HZ, &mut b), "    0.050");
        assert_eq!(format_timestamp(12345, TICK_HZ, &mut b), "  123.450");
        assert_eq!(format_timestamp(1_234_567, TICK_HZ, &mut b), "12345.670");
        assert_eq!(format_timestamp(0, 0, &mut b), "    0.000");
    }

    #[test]
    fn levels_and_cmdline() {
        assert_eq!(Level::Debug.label(), "DEBUG");
        assert_eq!(Level::Info.label(), "INFO");
        assert_eq!(Level::Warn.label(), "WARN");
        assert_eq!(Level::Error.label(), "ERROR");
        assert_eq!(Level::Debug.name(), "debug");
        assert_eq!(Level::Info.name(), "info");
        assert_eq!(Level::Warn.name(), "warn");
        assert_eq!(Level::Error.name(), "error");
        assert_eq!(Level::from_name("WARN"), Some(Level::Warn));
        assert_eq!(Level::from_name("warning"), Some(Level::Warn));
        assert_eq!(Level::from_name("dbg"), Some(Level::Debug));
        assert_eq!(Level::from_name("err"), Some(Level::Error));
        assert_eq!(Level::from_name("nope"), None);
        assert!(Level::Debug < Level::Info && Level::Info < Level::Warn && Level::Warn < Level::Error);
        assert_eq!(
            parse_log_level("theme=dark layout=azerty loglevel=debug"),
            Some(Level::Debug)
        );
        assert_eq!(parse_log_level("selftest"), None);
        assert_eq!(parse_log_level("loglevel=loud"), None);
    }

    #[test]
    fn exception_vector_names() {
        assert_eq!(vector_name(0), Some("#DE divide error"));
        assert_eq!(vector_name(13), Some("#GP general protection"));
        assert_eq!(vector_name(14), Some("#PF page fault"));
        assert_eq!(vector_name(31), Some("reserved exception"));
        assert_eq!(vector_name(32), None);
        assert_eq!(vector_name(0x80), None);
    }
}
