//! x86_64 I/O ports and COM1 serial logging.

use super::cpu;
use super::idt::TICKS;
use core::arch::asm;
use core::fmt::{self, Write};
use core::sync::atomic::{AtomicBool, AtomicU8, Ordering};
use minidesignos::logging::{self, Level};
use minidesignos::util::TextBuf;

#[inline]
pub unsafe fn inb(port: u16) -> u8 {
    let val: u8;
    asm!("in al, dx", in("dx") port, out("al") val, options(nomem, nostack, preserves_flags));
    val
}

#[inline]
pub unsafe fn outb(port: u16, value: u8) {
    asm!("out dx, al", in("dx") port, in("al") value, options(nomem, nostack, preserves_flags));
}

#[inline]
pub unsafe fn outw(port: u16, value: u16) {
    asm!("out dx, ax", in("dx") port, in("ax") value, options(nomem, nostack, preserves_flags));
}

#[inline]
pub unsafe fn inl(port: u16) -> u32 {
    let val: u32;
    asm!("in eax, dx", in("dx") port, out("eax") val, options(nomem, nostack, preserves_flags));
    val
}

#[inline]
pub unsafe fn outl(port: u16, value: u32) {
    asm!("out dx, eax", in("dx") port, in("eax") value, options(nomem, nostack, preserves_flags));
}

const COM1: u16 = 0x3f8;
const LOG_PREFIX: &str = "[MiniDesignOS] ";

static SERIAL_PRESENT: AtomicBool = AtomicBool::new(false);
static LOG_LEVEL: AtomicU8 = AtomicU8::new(Level::Info as u8);

/// Initialise COM1 as a 115200 8N1 UART and return whether a UART answered.
///
/// The scratch register probe catches unpopulated ports (which read back
/// `0xFF`); when no UART is present, logging becomes a no-op instead of
/// spinning on the line-status register.
pub fn serial_init() -> bool {
    unsafe {
        outb(COM1 + 1, 0x00); // disable interrupts
        outb(COM1 + 3, 0x80); // DLAB
        outb(COM1 + 0, 0x01); // divisor low (115200 baud)
        outb(COM1 + 1, 0x00); // divisor high
        outb(COM1 + 3, 0x03); // 8N1
        outb(COM1 + 2, 0xc7); // FIFO enable, clear RX/TX, 14-byte trigger
        outb(COM1 + 4, 0x0b); // DTR + RTS + OUT2
        outb(COM1 + 7, 0x5a); // scratch register probe
        let scratch = inb(COM1 + 7);
        outb(COM1 + 7, 0x00);
        let present = scratch == 0x5a || inb(COM1 + 5) != 0xff;
        SERIAL_PRESENT.store(present, Ordering::Relaxed);
        present
    }
}

pub fn serial_present() -> bool {
    SERIAL_PRESENT.load(Ordering::Relaxed)
}

#[inline]
fn put_raw(b: u8) {
    unsafe {
        for _ in 0..100_000 {
            if inb(COM1 + 5) & 0x20 != 0 {
                outb(COM1, b);
                return;
            }
        }
    }
}

pub fn serial_write(s: &str) {
    if !serial_present() {
        return;
    }
    for b in s.bytes() {
        if b == b'\n' {
            put_raw(b'\r');
        }
        put_raw(b);
    }
}

/// Wait until the UART transmitter has fully drained (best effort).
pub fn serial_flush() {
    if !serial_present() {
        return;
    }
    unsafe {
        for _ in 0..1_000_000 {
            if inb(COM1 + 5) & 0x40 != 0 {
                return;
            }
        }
    }
}

/// Set the minimum severity that is written to the serial log.
pub fn set_log_level(level: Level) {
    LOG_LEVEL.store(level as u8, Ordering::Relaxed);
}

#[inline]
fn enabled(level: Level) -> bool {
    serial_present() && (level as u8) >= LOG_LEVEL.load(Ordering::Relaxed)
}

/// Save RFLAGS.IF and mask interrupts so a log line is emitted atomically.
#[inline]
fn irq_save_disable() -> u64 {
    let flags: u64;
    unsafe {
        asm!("pushfq", "cli", "pop {}", out(reg) flags);
    }
    flags
}

#[inline]
fn irq_restore(flags: u64) {
    if flags & 0x200 != 0 {
        unsafe {
            asm!("sti", options(nomem, nostack, preserves_flags));
        }
    }
}

fn write_prefix(level: Level, module: &str) {
    let ticks = TICKS.load(Ordering::Relaxed);
    let mut ts = TextBuf::<24>::new();
    logging::format_timestamp(ticks, logging::TICK_HZ, &mut ts);
    let mut prefix = TextBuf::<96>::new();
    let _ = write!(
        prefix,
        "{}[{}] {:<5} {:<5} : ",
        LOG_PREFIX,
        ts.as_str(),
        level.label(),
        module
    );
    serial_write(prefix.as_str());
}

/// Keep printable ASCII, tabs and UTF-8 bytes; replace control characters so a
/// log line can never contain raw terminal escape sequences or bare CRs.
fn write_sanitized(line: &str) {
    for b in line.bytes() {
        if b == b'\t' || (0x20..0x7f).contains(&b) || b >= 0x80 {
            put_raw(b);
        } else {
            put_raw(b'?');
        }
    }
}

/// Structured kernel log line, mirrored to COM1 for CI / debugging.
///
/// Layout: `[MiniDesignOS] [   12.340] INFO  gfx   : message`
/// Multi-line messages keep the prefix on every line.
pub fn log(level: Level, module: &str, msg: &str) {
    if !enabled(level) {
        return;
    }
    let flags = irq_save_disable();
    let bytes = msg.as_bytes();
    let mut start = 0;
    loop {
        let end = bytes[start..]
            .iter()
            .position(|&b| b == b'\n')
            .map_or(bytes.len(), |i| start + i);
        let mut line_end = end;
        if line_end > start && bytes[line_end - 1] == b'\r' {
            line_end -= 1;
        }
        write_prefix(level, module);
        write_sanitized(&msg[start..line_end]);
        put_raw(b'\r');
        put_raw(b'\n');
        if end >= bytes.len() {
            break;
        }
        start = end + 1;
        if start >= bytes.len() {
            break;
        }
    }
    irq_restore(flags);
}

/// Log a formatted message (built on the stack, truncated safely to 384 bytes).
pub fn log_fmt(level: Level, module: &str, args: fmt::Arguments<'_>) {
    if !enabled(level) {
        return;
    }
    let mut buf = TextBuf::<384>::new();
    let _ = buf.write_fmt(args);
    log(level, module, buf.as_str());
}

pub fn log_info(module: &str, msg: &str) {
    log(Level::Info, module, msg);
}

pub fn log_warn(module: &str, msg: &str) {
    log(Level::Warn, module, msg);
}

pub fn log_error(module: &str, msg: &str) {
    log(Level::Error, module, msg);
}

/// QEMU `isa-debug-exit` port: writing `code` exits with `(code << 1) | 1`.
pub fn qemu_exit(code: u16) -> ! {
    cpu::cli();
    serial_flush();
    unsafe { outb(0xf4, code as u8) }
    loop {
        core::hint::spin_loop();
    }
}
