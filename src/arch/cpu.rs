//! CPU helpers: SSE enable, CPUID brand string, and low-level control.

use core::arch::asm;

pub fn enable_sse() {
    unsafe {
        let mut cr0: u64;
        let mut cr4: u64;
        asm!("mov {}, cr0", out(reg) cr0, options(nomem, nostack));
        cr0 &= !(1 << 2); // EM = 0
        cr0 &= !(1 << 3); // TS = 0
        cr0 |= 1 << 1;    // MP = 1
        asm!("mov cr0, {}", in(reg) cr0, options(nomem, nostack));

        asm!("mov {}, cr4", out(reg) cr4, options(nomem, nostack));
        cr4 |= (1 << 9) | (1 << 10); // OSFXSR | OSXMMEXCPT
        asm!("mov cr4, {}", in(reg) cr4, options(nomem, nostack));
    }
}

/// Disable the local APIC so legacy 8259 PIC IRQs reach the CPU directly.
///
/// Firmware (or the bootloader) may leave the LAPIC enabled with LINT0
/// masked. In that state the PIC's INTR line is routed into the APIC's
/// ExtINT input and silently dropped. Since this kernel is uniprocessor and
/// uses the legacy PIC + PIT, we turn the LAPIC off and stay in PIC mode.
pub fn disable_apic() {
    const IA32_APIC_BASE: u32 = 0x1b;
    unsafe {
        let mut lo: u32;
        let mut hi: u32;
        asm!(
            "rdmsr",
            in("ecx") IA32_APIC_BASE,
            out("eax") lo,
            out("edx") hi,
            options(nomem, nostack, preserves_flags),
        );
        // Leave x2APIC mode first if it was enabled.
        if lo & (1 << 10) != 0 {
            asm!(
                "wrmsr",
                in("ecx") IA32_APIC_BASE,
                in("eax") lo & !(1 << 10),
                in("edx") hi,
                options(nomem, nostack, preserves_flags),
            );
        }
        // Clear the global APIC enable bit.
        lo &= !(1 << 11) & !(1 << 10);
        asm!(
            "wrmsr",
            in("ecx") IA32_APIC_BASE,
            in("eax") lo,
            in("edx") hi,
            options(nomem, nostack, preserves_flags),
        );
        let mut cr4: u64;
        asm!("mov {}, cr4", out(reg) cr4, options(nomem, nostack, preserves_flags));
        cr4 &= !(1 << 11); // CR4.APIC
        asm!("mov cr4, {}", in(reg) cr4, options(nomem, nostack, preserves_flags));
    }
}

static mut BRAND: [u8; 64] = [0; 64];

pub fn cpu_brand() -> &'static str {
    unsafe {
        for (i, leaf) in [0x8000_0002u32, 0x8000_0003, 0x8000_0004].iter().enumerate() {
            let eax: u32;
            let ecx: u32;
            let edx: u32;
            // CPUID clobbers RBX, which LLVM may keep live (and rbx cannot
            // be named as an asm operand). Stash/restore it with a 64-bit
            // XCHG through an allocated temporary. The XCHG must be 64-bit:
            // swapping only EBX zero-extends the restored value and loses the
            // upper half of a live RBX (e.g. a stack pointer held across the
            // call), which caused a #PF on the next use.
            let ebx_tmp: u64;
            asm!(
                "xchg {tmp}, rbx",
                "cpuid",
                "xchg {tmp}, rbx",
                inout("eax") *leaf => eax,
                out("ecx") ecx,
                out("edx") edx,
                tmp = inout(reg) 0u64 => ebx_tmp,
            );
            let ebx_out = ebx_tmp as u32;
            let mut bytes = [0u8; 16];
            bytes[0..4].copy_from_slice(&eax.to_le_bytes());
            bytes[4..8].copy_from_slice(&ebx_out.to_le_bytes());
            bytes[8..12].copy_from_slice(&ecx.to_le_bytes());
            bytes[12..16].copy_from_slice(&edx.to_le_bytes());
            BRAND[i * 16..i * 16 + 16].copy_from_slice(&bytes);
        }
        let mut len = 0usize;
        while len < 64 && (*core::ptr::addr_of!(BRAND))[len] != 0 {
            len += 1;
        }
        let mut out_len = 0;
        let mut prev_space = true;
        let mut i = 0;
        while i < len {
            let b = BRAND[i];
            if b == b' ' {
                if !prev_space {
                    BRAND[out_len] = b' ';
                    out_len += 1;
                }
                prev_space = true;
            } else {
                BRAND[out_len] = b;
                out_len += 1;
                prev_space = false;
            }
            i += 1;
        }
        while out_len > 0 && BRAND[out_len - 1] == b' ' {
            out_len -= 1;
        }
        core::str::from_utf8_unchecked(core::slice::from_raw_parts(core::ptr::addr_of!(BRAND) as *const u8, out_len))
    }
}

#[inline]
pub fn sti() {
    unsafe { asm!("sti", options(nomem, preserves_flags)) }
}

#[inline]
pub fn cli() {
    unsafe { asm!("cli", options(nomem, preserves_flags)) }
}

#[inline]
pub fn hlt() {
    unsafe { asm!("hlt", options(nomem, preserves_flags)) }
}
