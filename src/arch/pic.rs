//! Legacy 8259A PIC remapping (IRQ0..15 -> INT 0x20..0x2f).

use super::port::outb;

const MASTER_CMD: u16 = 0x20;
const MASTER_DATA: u16 = 0x21;
const SLAVE_CMD: u16 = 0xa0;
const SLAVE_DATA: u16 = 0xa1;

pub fn init() {
    unsafe {
        outb(MASTER_CMD, 0x11); // ICW1: init + ICW4
        outb(SLAVE_CMD, 0x11);
        outb(MASTER_DATA, 0x20); // ICW2: vector offset
        outb(SLAVE_DATA, 0x28);
        outb(MASTER_DATA, 0x04); // ICW3: slave on IRQ2
        outb(SLAVE_DATA, 0x02);
        outb(MASTER_DATA, 0x01); // ICW4: 8086 mode
        outb(SLAVE_DATA, 0x01);
        // Unmask IRQ0 (PIT), IRQ1 (PS/2 keyboard) and IRQ2 (cascade to slave).
        // IRQ12 (auxiliary PS/2 mouse) is slave IRQ4 and must also be unmasked.
        outb(MASTER_DATA, 0xf8);
        outb(SLAVE_DATA, 0xef);
    }
}

/// Program PIT channel 0 to 100 Hz (10 ms per tick) for the compositor clock.
pub fn pit_init_100hz() {
    const DIVISOR: u16 = 11_931; // 1_193_182 Hz / 100
    unsafe {
        outb(0x43, 0x36); // channel 0, lo/hi, rate generator, binary
        outb(0x40, (DIVISOR & 0xff) as u8);
        outb(0x40, (DIVISOR >> 8) as u8);
    }
}

pub fn eoi(vector: u64) {
    unsafe {
        if vector >= 0x28 && vector <= 0x2f {
            outb(SLAVE_CMD, 0x20);
        }
        outb(MASTER_CMD, 0x20);
    }
}
