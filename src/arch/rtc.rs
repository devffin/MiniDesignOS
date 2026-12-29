//! CMOS real-time clock reader (MC146818 / QEMU) and timing entropy sampling.

use crate::arch::port::{inb, outb};

const CMOS_INDEX: u16 = 0x70;
const CMOS_DATA: u16 = 0x71;

fn cmos_read(reg: u8) -> u8 {
    unsafe {
        outb(CMOS_INDEX, reg & 0x7f);
        inb(CMOS_DATA)
    }
}

#[derive(Clone, Copy, PartialEq, Eq)]
struct RawTime {
    sec: u8,
    min: u8,
    hour: u8,
    day: u8,
    month: u8,
    year: u8,
    century: u8,
}

fn wait_not_updating() -> bool {
    for _ in 0..100_000 {
        if cmos_read(0x0a) & 0x80 == 0 {
            return true;
        }
    }
    false
}

fn read_raw() -> Option<RawTime> {
    if !wait_not_updating() {
        return None;
    }
    Some(RawTime {
        sec: cmos_read(0x00),
        min: cmos_read(0x02),
        hour: cmos_read(0x04),
        day: cmos_read(0x07),
        month: cmos_read(0x08),
        year: cmos_read(0x09),
        century: cmos_read(0x32),
    })
}

fn bcd_to_bin(v: u8) -> u8 {
    (v >> 4) * 10 + (v & 0x0f)
}

/// Read the RTC and convert it to Unix seconds (UTC). Returns `None` when the
/// CMOS clock is unreadable or reports an out-of-range date.
pub fn read_unix_time() -> Option<u64> {
    // Read twice until the seconds register is stable across the two reads
    // (guards against a rollover in the middle of the sequence).
    let mut raw = None;
    for _ in 0..4 {
        let first = read_raw()?;
        let second = read_raw()?;
        if first == second {
            raw = Some(second);
            break;
        }
    }
    let raw = raw?;
    let status_b = cmos_read(0x0b);
    let binary = status_b & 0x04 != 0;
    let is_24h = status_b & 0x02 != 0;
    let conv = |v: u8| -> u8 {
        if binary {
            v
        } else {
            bcd_to_bin(v)
        }
    };

    let pm = raw.hour & 0x80 != 0;
    let mut hour = conv(raw.hour & 0x7f);
    let sec = conv(raw.sec);
    let min = conv(raw.min);
    let day = conv(raw.day);
    let month = conv(raw.month);
    let year2 = conv(raw.year);
    let century = if binary { raw.century } else { bcd_to_bin(raw.century) };

    if !is_24h {
        hour %= 12;
        if pm {
            hour += 12;
        }
    }
    if sec > 59 || min > 59 || hour > 23 || day == 0 || day > 31 || !(1..=12).contains(&month) {
        return None;
    }
    let year = if (19..=21).contains(&century) {
        century as i64 * 100 + year2 as i64
    } else {
        let yy = year2 as i64;
        if yy >= 70 {
            1900 + yy
        } else {
            2000 + yy
        }
    };
    minidesignos::util::unix_time_from_utc(
        year,
        month as u32,
        day as u32,
        hour as u32,
        min as u32,
        sec as u32,
    )
}

/// Read the x86 time-stamp counter.
pub fn rdtsc() -> u64 {
    let lo: u32;
    let hi: u32;
    unsafe {
        core::arch::asm!("rdtsc", out("eax") lo, out("edx") hi, options(nomem, nostack, preserves_flags));
    }
    ((hi as u64) << 32) | lo as u64
}

/// Collect a timing/hardware sample to mix into the network stack entropy pool.
pub fn entropy_sample(ticks: u64) -> [u8; 32] {
    let tsc1 = rdtsc();
    let tsc2 = rdtsc();
    let tsc3 = rdtsc();
    let mut out = [0u8; 32];
    out[0..8].copy_from_slice(&tsc1.to_le_bytes());
    out[8..16].copy_from_slice(&tsc2.to_le_bytes());
    out[16..24].copy_from_slice(&tsc3.to_le_bytes());
    out[24..32].copy_from_slice(&ticks.to_le_bytes());
    out
}
