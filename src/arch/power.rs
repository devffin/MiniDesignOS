//! Firmware-level shutdown and reboot for x86_64.
//!
//! QEMU/ACPI machines expose well-known PM1a control ports for S5 (soft off);
//! reset uses the PS/2 controller pulse, then the PCI reset control register,
//! then a triple-fault fallback. No firmware calls or AML parsing needed.

use super::cpu;
use super::port::{inb, outb, outw, serial_flush};

/// Power the machine off. Returns `!`; if the firmware ignores the ACPI S5
/// request the CPU is parked with interrupts disabled (leaving the final
/// shutdown frame visible on screen).
pub fn shutdown() -> ! {
    cpu::cli();
    serial_flush();
    unsafe {
        // ACPI S5 (soft off): QEMU q35 (ICH9 PM1a_CNT), Bochs/PIIX4 and VirtualBox.
        outw(0x604, 0x2000);
        outw(0xb004, 0x2000);
        outw(0x4004, 0x3400);
        // `isa-debug-exit` for headless QEMU runs without an ACPI powerdown.
        outb(0xf4, 0);
    }
    halt_forever()
}

/// Reset the machine.
pub fn reboot() -> ! {
    cpu::cli();
    serial_flush();
    // 1. PS/2 controller pulse reset (8042), standard since the AT.
    unsafe {
        for _ in 0..100_000 {
            if inb(0x64) & 0x02 == 0 {
                break;
            }
        }
        outb(0x64, 0xfe);
        spin_pause();
        // 2. PCI reset control register (ICH/PIIX/Q35).
        outb(0xcf9, 0x02);
        outb(0xcf9, 0x06);
        spin_pause();
        // 3. Triple fault: load an empty IDT and raise #BP so the CPU resets.
        #[repr(C, packed)]
        struct Idtr {
            limit: u16,
            base: u64,
        }
        let idtr = Idtr { limit: 0, base: 0 };
        core::arch::asm!(
            "lidt [{idtr}]",
            "int3",
            idtr = in(reg) &idtr,
            options(nostack),
        );
    }
    halt_forever()
}

fn spin_pause() {
    for _ in 0..100_000 {
        core::hint::spin_loop();
    }
}

fn halt_forever() -> ! {
    cpu::cli();
    loop {
        cpu::hlt();
    }
}
