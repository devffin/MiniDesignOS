//! PS/2 auxiliary (mouse) controller setup and IRQ12 byte queue.

use super::port::{inb, outb};
use core::sync::atomic::{AtomicU32, Ordering};

const PS2_DATA: u16 = 0x60;
const PS2_STATUS: u16 = 0x64;
const PS2_CMD: u16 = 0x64;

const CAP: usize = 256;
static mut QUEUE: [u8; CAP] = [0; CAP];
static HEAD: AtomicU32 = AtomicU32::new(0);
static TAIL: AtomicU32 = AtomicU32::new(0);

/// Called from IRQ12 with one raw byte from the auxiliary port.
pub fn push(byte: u8) {
    let head = HEAD.load(Ordering::Relaxed);
    let next = (head + 1) % CAP as u32;
    if next == TAIL.load(Ordering::Acquire) {
        return;
    }
    unsafe { QUEUE[head as usize] = byte }
    HEAD.store(next, Ordering::Release);
}

/// Pop one raw byte for the main loop's packet decoder.
pub fn pop() -> Option<u8> {
    let tail = TAIL.load(Ordering::Relaxed);
    if tail == HEAD.load(Ordering::Acquire) {
        return None;
    }
    let value = unsafe { QUEUE[tail as usize] };
    TAIL.store((tail + 1) % CAP as u32, Ordering::Release);
    Some(value)
}

fn wait_input_empty() -> bool {
    for _ in 0..100_000 {
        if unsafe { inb(PS2_STATUS) } & 0x02 == 0 {
            return true;
        }
    }
    false
}

fn wait_output_full() -> bool {
    for _ in 0..100_000 {
        if unsafe { inb(PS2_STATUS) } & 0x01 != 0 {
            return true;
        }
    }
    false
}

fn write_cmd(cmd: u8) -> bool {
    if !wait_input_empty() {
        return false;
    }
    unsafe { outb(PS2_CMD, cmd) };
    true
}

fn write_data(data: u8) -> bool {
    if !wait_input_empty() {
        return false;
    }
    unsafe { outb(PS2_DATA, data) };
    true
}

fn read_data() -> Option<u8> {
    if wait_output_full() {
        Some(unsafe { inb(PS2_DATA) })
    } else {
        None
    }
}

fn flush_output() {
    for _ in 0..64 {
        if unsafe { inb(PS2_STATUS) } & 0x01 == 0 {
            break;
        }
        let _ = unsafe { inb(PS2_DATA) };
    }
}

fn mouse_command(cmd: u8) -> bool {
    for _ in 0..3 {
        if !write_cmd(0xD4) || !write_data(cmd) {
            return false;
        }
        match read_data() {
            Some(0xFA) => return true,
            Some(0xFE) => continue, // resend requested
            _ => return false,
        }
    }
    false
}

/// Initialize the 8042 auxiliary port and enable standard 3-byte reporting.
///
/// Must be called with CPU interrupts disabled so ACK bytes are read here
/// instead of being consumed by the IRQ handler. Returns `false` when no
/// PS/2 pointing device answers (the rest of the OS still works).
pub fn init() -> bool {
    unsafe {
        // Disable both ports while reconfiguring.
        let _ = write_cmd(0xAD); // disable keyboard port
        let _ = write_cmd(0xA7); // disable auxiliary port
        flush_output();

        // Read controller configuration byte.
        if !write_cmd(0x20) {
            return false;
        }
        let Some(mut config) = read_data() else {
            return false;
        };
        // Enable IRQ1 (keyboard) and IRQ12 (mouse), and enable both clocks.
        // Keep bit 6 (scancode translation) as configured by the firmware.
        config |= 0x03;
        config &= !0x30;
        if !write_cmd(0x60) || !write_data(config) {
            return false;
        }

        // Re-enable both device ports.
        let _ = write_cmd(0xAE);
        let _ = write_cmd(0xA8);

        // Mouse: set defaults, then enable data reporting (100 Hz, 3 bytes).
        if !mouse_command(0xF6) {
            return false;
        }
        if !mouse_command(0xF4) {
            return false;
        }
        true
    }
}
