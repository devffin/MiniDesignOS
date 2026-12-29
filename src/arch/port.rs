//! x86_64 I/O ports and COM1 serial logging.

use core::arch::asm;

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

const COM1: u16 = 0x3f8;

pub fn serial_init() {
    unsafe {
        outb(COM1 + 1, 0x00); // disable interrupts
        outb(COM1 + 3, 0x80); // DLAB
        outb(COM1 + 0, 0x01); // divisor low (115200 baud)
        outb(COM1 + 1, 0x00); // divisor high
        outb(COM1 + 3, 0x03); // 8N1
        outb(COM1 + 2, 0xc7); // FIFO
        outb(COM1 + 4, 0x03); // DTR + RTS
    }
}

pub fn serial_put(b: u8) {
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
    for b in s.bytes() {
        if b == b'\n' {
            serial_put(b'\r');
        }
        serial_put(b);
    }
}

/// Kernel log line, mirrored to COM1 for CI / debugging.
pub fn log(msg: &str) {
    serial_write("[MiniDesignOS] ");
    serial_write(msg);
    serial_write("\n");
}

/// QEMU `isa-debug-exit` port: writing `code` exits with `(code << 1) | 1`.
pub fn qemu_exit(code: u16) -> ! {
    unsafe { outb(0xf4, code as u8) }
    loop {
        core::hint::spin_loop();
    }
}
