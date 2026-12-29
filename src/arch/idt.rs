//! Interrupt Descriptor Table and x86_64 ISR stubs.

use super::cpu;
use super::keyboard;
use super::mouse;
use super::pic;
use super::port::{inb, log_error};
use core::arch::{asm, global_asm};
use core::fmt::Write as _;
use core::sync::atomic::{AtomicU64, Ordering};
use minidesignos::util::TextBuf;

pub static TICKS: AtomicU64 = AtomicU64::new(0);

#[repr(C)]
#[derive(Clone, Copy)]
struct IdtEntry {
    offset_low: u16,
    selector: u16,
    ist: u8,
    flags: u8,
    offset_mid: u16,
    offset_high: u32,
    reserved: u32,
}

#[repr(C, packed)]
struct Idtr {
    limit: u16,
    base: u64,
}

static mut IDT: [IdtEntry; 256] = [IdtEntry {
    offset_low: 0,
    selector: 0,
    ist: 0,
    flags: 0,
    offset_mid: 0,
    offset_high: 0,
    reserved: 0,
}; 256];

global_asm!(
    ".intel_syntax noprefix",
    ".altmacro",
    ".macro GEN n",
    "  .global isr_\\n",
    "  isr_\\n:",
    "  .if (\\n == 8) || (\\n == 10) || (\\n == 11) || (\\n == 12) || (\\n == 13) || (\\n == 14) || (\\n == 17) || (\\n == 21) || (\\n == 29) || (\\n == 30)",
    "    push \\n",
    "  .else",
    "    push 0",
    "    push \\n",
    "  .endif",
    "  jmp isr_common",
    ".endm",
    ".set idx, 0",
    ".rept 256",
    "  GEN %idx",
    "  .set idx, idx + 1",
    ".endr",
    "isr_common:",
    "  push rax",
    "  push rbx",
    "  push rcx",
    "  push rdx",
    "  push rsi",
    "  push rdi",
    "  push rbp",
    "  push r8",
    "  push r9",
    "  push r10",
    "  push r11",
    "  push r12",
    "  push r13",
    "  push r14",
    "  push r15",
    "  mov r12, rsp",
    "  and rsp, -16",
    "  mov rdi, r12",
    "  call isr_handler",
    "  mov rsp, r12",
    "  pop r15",
    "  pop r14",
    "  pop r13",
    "  pop r12",
    "  pop r11",
    "  pop r10",
    "  pop r9",
    "  pop r8",
    "  pop rbp",
    "  pop rdi",
    "  pop rsi",
    "  pop rdx",
    "  pop rcx",
    "  pop rbx",
    "  pop rax",
    "  add rsp, 16",
    "  iretq",
    ".att_syntax prefix",
);

#[repr(C)]
struct InterruptFrame {
    // Pushed last -> lowest address
    r15: u64, r14: u64, r13: u64, r12: u64,
    r11: u64, r10: u64, r9: u64, r8: u64,
    rbp: u64, rdi: u64, rsi: u64, rdx: u64,
    rcx: u64, rbx: u64, rax: u64,
    vector: u64,
    error_code: u64,
    // CPU-pushed interrupt frame
    rip: u64,
    cs: u64,
    rflags: u64,
    rsp: u64,
    ss: u64,
}

/// Drain bytes from the shared 8042 output buffer, routing them by the
/// status register's auxiliary bit (bit 5 = mouse, clear = keyboard).
fn drain_ps2() {
    for _ in 0..16 {
        let status = unsafe { inb(0x64) };
        if status & 0x01 == 0 {
            break;
        }
        let data = unsafe { inb(0x60) };
        if status & 0x20 != 0 {
            mouse::push(data);
        } else {
            keyboard::push(data);
        }
    }
}

#[unsafe(no_mangle)]
extern "C" fn isr_handler(frame: &InterruptFrame) {
    let vec = frame.vector;
    match vec {
        0x20 => {
            TICKS.fetch_add(1, Ordering::Relaxed);
            pic::eoi(vec);
        }
        0x21 | 0x2C => {
            // IRQ1 (keyboard) and IRQ12 (auxiliary mouse); either line can
            // have data pending for the other device because the 8042 shares
            // one output buffer.
            drain_ps2();
            pic::eoi(vec);
        }
        0x27 | 0x2f => { // spurious IRQs
            pic::eoi(vec);
        }
        _ => {
            let name = minidesignos::logging::vector_name(vec).unwrap_or("unexpected interrupt");
            let mut buf = TextBuf::<256>::new();
            let _ = write!(
                buf,
                "vector={} ({}) error=0x{:x} rip=0x{:016x} cs=0x{:x} rflags=0x{:x}",
                vec, name, frame.error_code, frame.rip, frame.cs, frame.rflags
            );
            if vec == 14 {
                let cr2: u64;
                unsafe {
                    asm!("mov {}, cr2", out(reg) cr2, options(nomem, nostack, preserves_flags));
                }
                let _ = write!(buf, " cr2=0x{:016x}", cr2);
            }
            log_error("cpu", buf.as_str());
            log_error("cpu", "MINIDESIGNOS_EXCEPTION");
            cpu::cli();
            loop {
                cpu::hlt();
            }
        }
    }
}

unsafe extern "C" {
    fn isr_0();
    fn isr_1();
    fn isr_2();
    fn isr_3();
    fn isr_4();
    fn isr_5();
    fn isr_6();
    fn isr_7();
    fn isr_8();
    fn isr_9();
    fn isr_10();
    fn isr_11();
    fn isr_12();
    fn isr_13();
    fn isr_14();
    fn isr_15();
    fn isr_16();
    fn isr_17();
    fn isr_18();
    fn isr_19();
    fn isr_20();
    fn isr_21();
    fn isr_22();
    fn isr_23();
    fn isr_24();
    fn isr_25();
    fn isr_26();
    fn isr_27();
    fn isr_28();
    fn isr_29();
    fn isr_30();
    fn isr_31();
    fn isr_32();
    fn isr_33();
    fn isr_34();
    fn isr_35();
    fn isr_36();
    fn isr_37();
    fn isr_38();
    fn isr_39();
    fn isr_40();
    fn isr_41();
    fn isr_42();
    fn isr_43();
    fn isr_44();
    fn isr_45();
    fn isr_46();
    fn isr_47();
    fn isr_48();
}

pub fn init() {
    unsafe extern "C" {
        fn isr_49(); fn isr_50(); fn isr_51(); fn isr_52(); fn isr_53(); fn isr_54();
        fn isr_55(); fn isr_56(); fn isr_57(); fn isr_58(); fn isr_59(); fn isr_60();
        fn isr_61(); fn isr_62(); fn isr_63(); fn isr_64(); fn isr_65(); fn isr_66();
        fn isr_67(); fn isr_68(); fn isr_69(); fn isr_70(); fn isr_71(); fn isr_72();
        fn isr_73(); fn isr_74(); fn isr_75(); fn isr_76(); fn isr_77(); fn isr_78();
        fn isr_79(); fn isr_80(); fn isr_81(); fn isr_82(); fn isr_83(); fn isr_84();
        fn isr_85(); fn isr_86(); fn isr_87(); fn isr_88(); fn isr_89(); fn isr_90();
        fn isr_91(); fn isr_92(); fn isr_93(); fn isr_94(); fn isr_95(); fn isr_96();
        fn isr_97(); fn isr_98(); fn isr_99(); fn isr_100(); fn isr_101(); fn isr_102();
        fn isr_103(); fn isr_104(); fn isr_105(); fn isr_106(); fn isr_107(); fn isr_108();
        fn isr_109(); fn isr_110(); fn isr_111(); fn isr_112(); fn isr_113(); fn isr_114();
        fn isr_115(); fn isr_116(); fn isr_117(); fn isr_118(); fn isr_119(); fn isr_120();
        fn isr_121(); fn isr_122(); fn isr_123(); fn isr_124(); fn isr_125(); fn isr_126();
        fn isr_127(); fn isr_128(); fn isr_129(); fn isr_130(); fn isr_131(); fn isr_132();
        fn isr_133(); fn isr_134(); fn isr_135(); fn isr_136(); fn isr_137(); fn isr_138();
        fn isr_139(); fn isr_140(); fn isr_141(); fn isr_142(); fn isr_143(); fn isr_144();
        fn isr_145(); fn isr_146(); fn isr_147(); fn isr_148(); fn isr_149(); fn isr_150();
        fn isr_151(); fn isr_152(); fn isr_153(); fn isr_154(); fn isr_155(); fn isr_156();
        fn isr_157(); fn isr_158(); fn isr_159(); fn isr_160(); fn isr_161(); fn isr_162();
        fn isr_163(); fn isr_164(); fn isr_165(); fn isr_166(); fn isr_167(); fn isr_168();
        fn isr_169(); fn isr_170(); fn isr_171(); fn isr_172(); fn isr_173(); fn isr_174();
        fn isr_175(); fn isr_176(); fn isr_177(); fn isr_178(); fn isr_179(); fn isr_180();
        fn isr_181(); fn isr_182(); fn isr_183(); fn isr_184(); fn isr_185(); fn isr_186();
        fn isr_187(); fn isr_188(); fn isr_189(); fn isr_190(); fn isr_191(); fn isr_192();
        fn isr_193(); fn isr_194(); fn isr_195(); fn isr_196(); fn isr_197(); fn isr_198();
        fn isr_199(); fn isr_200(); fn isr_201(); fn isr_202(); fn isr_203(); fn isr_204();
        fn isr_205(); fn isr_206(); fn isr_207(); fn isr_208(); fn isr_209(); fn isr_210();
        fn isr_211(); fn isr_212(); fn isr_213(); fn isr_214(); fn isr_215(); fn isr_216();
        fn isr_217(); fn isr_218(); fn isr_219(); fn isr_220(); fn isr_221(); fn isr_222();
        fn isr_223(); fn isr_224(); fn isr_225(); fn isr_226(); fn isr_227(); fn isr_228();
        fn isr_229(); fn isr_230(); fn isr_231(); fn isr_232(); fn isr_233(); fn isr_234();
        fn isr_235(); fn isr_236(); fn isr_237(); fn isr_238(); fn isr_239(); fn isr_240();
        fn isr_241(); fn isr_242(); fn isr_243(); fn isr_244(); fn isr_245(); fn isr_246();
        fn isr_247(); fn isr_248(); fn isr_249(); fn isr_250(); fn isr_251(); fn isr_252();
        fn isr_253(); fn isr_254(); fn isr_255();
    }
    let handlers: [usize; 256] = [
        isr_0 as *const () as usize, isr_1 as *const () as usize, isr_2 as *const () as usize, isr_3 as *const () as usize,
        isr_4 as *const () as usize, isr_5 as *const () as usize, isr_6 as *const () as usize, isr_7 as *const () as usize,
        isr_8 as *const () as usize, isr_9 as *const () as usize, isr_10 as *const () as usize, isr_11 as *const () as usize,
        isr_12 as *const () as usize, isr_13 as *const () as usize, isr_14 as *const () as usize, isr_15 as *const () as usize,
        isr_16 as *const () as usize, isr_17 as *const () as usize, isr_18 as *const () as usize, isr_19 as *const () as usize,
        isr_20 as *const () as usize, isr_21 as *const () as usize, isr_22 as *const () as usize, isr_23 as *const () as usize,
        isr_24 as *const () as usize, isr_25 as *const () as usize, isr_26 as *const () as usize, isr_27 as *const () as usize,
        isr_28 as *const () as usize, isr_29 as *const () as usize, isr_30 as *const () as usize, isr_31 as *const () as usize,
        isr_32 as *const () as usize, isr_33 as *const () as usize, isr_34 as *const () as usize, isr_35 as *const () as usize,
        isr_36 as *const () as usize, isr_37 as *const () as usize, isr_38 as *const () as usize, isr_39 as *const () as usize,
        isr_40 as *const () as usize, isr_41 as *const () as usize, isr_42 as *const () as usize, isr_43 as *const () as usize,
        isr_44 as *const () as usize, isr_45 as *const () as usize, isr_46 as *const () as usize, isr_47 as *const () as usize,
        isr_48 as *const () as usize, isr_49 as *const () as usize, isr_50 as *const () as usize, isr_51 as *const () as usize,
        isr_52 as *const () as usize, isr_53 as *const () as usize, isr_54 as *const () as usize, isr_55 as *const () as usize,
        isr_56 as *const () as usize, isr_57 as *const () as usize, isr_58 as *const () as usize, isr_59 as *const () as usize,
        isr_60 as *const () as usize, isr_61 as *const () as usize, isr_62 as *const () as usize, isr_63 as *const () as usize,
        isr_64 as *const () as usize, isr_65 as *const () as usize, isr_66 as *const () as usize, isr_67 as *const () as usize,
        isr_68 as *const () as usize, isr_69 as *const () as usize, isr_70 as *const () as usize, isr_71 as *const () as usize,
        isr_72 as *const () as usize, isr_73 as *const () as usize, isr_74 as *const () as usize, isr_75 as *const () as usize,
        isr_76 as *const () as usize, isr_77 as *const () as usize, isr_78 as *const () as usize, isr_79 as *const () as usize,
        isr_80 as *const () as usize, isr_81 as *const () as usize, isr_82 as *const () as usize, isr_83 as *const () as usize,
        isr_84 as *const () as usize, isr_85 as *const () as usize, isr_86 as *const () as usize, isr_87 as *const () as usize,
        isr_88 as *const () as usize, isr_89 as *const () as usize, isr_90 as *const () as usize, isr_91 as *const () as usize,
        isr_92 as *const () as usize, isr_93 as *const () as usize, isr_94 as *const () as usize, isr_95 as *const () as usize,
        isr_96 as *const () as usize, isr_97 as *const () as usize, isr_98 as *const () as usize, isr_99 as *const () as usize,
        isr_100 as *const () as usize, isr_101 as *const () as usize, isr_102 as *const () as usize, isr_103 as *const () as usize,
        isr_104 as *const () as usize, isr_105 as *const () as usize, isr_106 as *const () as usize, isr_107 as *const () as usize,
        isr_108 as *const () as usize, isr_109 as *const () as usize, isr_110 as *const () as usize, isr_111 as *const () as usize,
        isr_112 as *const () as usize, isr_113 as *const () as usize, isr_114 as *const () as usize, isr_115 as *const () as usize,
        isr_116 as *const () as usize, isr_117 as *const () as usize, isr_118 as *const () as usize, isr_119 as *const () as usize,
        isr_120 as *const () as usize, isr_121 as *const () as usize, isr_122 as *const () as usize, isr_123 as *const () as usize,
        isr_124 as *const () as usize, isr_125 as *const () as usize, isr_126 as *const () as usize, isr_127 as *const () as usize,
        isr_128 as *const () as usize, isr_129 as *const () as usize, isr_130 as *const () as usize, isr_131 as *const () as usize,
        isr_132 as *const () as usize, isr_133 as *const () as usize, isr_134 as *const () as usize, isr_135 as *const () as usize,
        isr_136 as *const () as usize, isr_137 as *const () as usize, isr_138 as *const () as usize, isr_139 as *const () as usize,
        isr_140 as *const () as usize, isr_141 as *const () as usize, isr_142 as *const () as usize, isr_143 as *const () as usize,
        isr_144 as *const () as usize, isr_145 as *const () as usize, isr_146 as *const () as usize, isr_147 as *const () as usize,
        isr_148 as *const () as usize, isr_149 as *const () as usize, isr_150 as *const () as usize, isr_151 as *const () as usize,
        isr_152 as *const () as usize, isr_153 as *const () as usize, isr_154 as *const () as usize, isr_155 as *const () as usize,
        isr_156 as *const () as usize, isr_157 as *const () as usize, isr_158 as *const () as usize, isr_159 as *const () as usize,
        isr_160 as *const () as usize, isr_161 as *const () as usize, isr_162 as *const () as usize, isr_163 as *const () as usize,
        isr_164 as *const () as usize, isr_165 as *const () as usize, isr_166 as *const () as usize, isr_167 as *const () as usize,
        isr_168 as *const () as usize, isr_169 as *const () as usize, isr_170 as *const () as usize, isr_171 as *const () as usize,
        isr_172 as *const () as usize, isr_173 as *const () as usize, isr_174 as *const () as usize, isr_175 as *const () as usize,
        isr_176 as *const () as usize, isr_177 as *const () as usize, isr_178 as *const () as usize, isr_179 as *const () as usize,
        isr_180 as *const () as usize, isr_181 as *const () as usize, isr_182 as *const () as usize, isr_183 as *const () as usize,
        isr_184 as *const () as usize, isr_185 as *const () as usize, isr_186 as *const () as usize, isr_187 as *const () as usize,
        isr_188 as *const () as usize, isr_189 as *const () as usize, isr_190 as *const () as usize, isr_191 as *const () as usize,
        isr_192 as *const () as usize, isr_193 as *const () as usize, isr_194 as *const () as usize, isr_195 as *const () as usize,
        isr_196 as *const () as usize, isr_197 as *const () as usize, isr_198 as *const () as usize, isr_199 as *const () as usize,
        isr_200 as *const () as usize, isr_201 as *const () as usize, isr_202 as *const () as usize, isr_203 as *const () as usize,
        isr_204 as *const () as usize, isr_205 as *const () as usize, isr_206 as *const () as usize, isr_207 as *const () as usize,
        isr_208 as *const () as usize, isr_209 as *const () as usize, isr_210 as *const () as usize, isr_211 as *const () as usize,
        isr_212 as *const () as usize, isr_213 as *const () as usize, isr_214 as *const () as usize, isr_215 as *const () as usize,
        isr_216 as *const () as usize, isr_217 as *const () as usize, isr_218 as *const () as usize, isr_219 as *const () as usize,
        isr_220 as *const () as usize, isr_221 as *const () as usize, isr_222 as *const () as usize, isr_223 as *const () as usize,
        isr_224 as *const () as usize, isr_225 as *const () as usize, isr_226 as *const () as usize, isr_227 as *const () as usize,
        isr_228 as *const () as usize, isr_229 as *const () as usize, isr_230 as *const () as usize, isr_231 as *const () as usize,
        isr_232 as *const () as usize, isr_233 as *const () as usize, isr_234 as *const () as usize, isr_235 as *const () as usize,
        isr_236 as *const () as usize, isr_237 as *const () as usize, isr_238 as *const () as usize, isr_239 as *const () as usize,
        isr_240 as *const () as usize, isr_241 as *const () as usize, isr_242 as *const () as usize, isr_243 as *const () as usize,
        isr_244 as *const () as usize, isr_245 as *const () as usize, isr_246 as *const () as usize, isr_247 as *const () as usize,
        isr_248 as *const () as usize, isr_249 as *const () as usize, isr_250 as *const () as usize, isr_251 as *const () as usize,
        isr_252 as *const () as usize, isr_253 as *const () as usize, isr_254 as *const () as usize, isr_255 as *const () as usize,
    ];

    unsafe {
        for (i, &addr) in handlers.iter().enumerate() {
            IDT[i] = IdtEntry {
                offset_low: addr as u16,
                selector: 0x28, // Limine 64-bit code descriptor
                ist: 0,
                flags: 0x8e,    // present, DPL 0, 64-bit interrupt gate
                offset_mid: (addr >> 16) as u16,
                offset_high: (addr >> 32) as u32,
                reserved: 0,
            };
        }
        let idtr = Idtr {
            limit: (core::mem::size_of_val(&*core::ptr::addr_of!(IDT)) - 1) as u16,
            base: core::ptr::addr_of!(IDT) as u64,
        };
        asm!("lidt [{}]", in(reg) &idtr, options(nostack));
    }
    pic::init();
    // Interrupts stay disabled here: callers bring up the PS/2 mouse (which
    // expects to read ACK bytes itself) before enabling them with `cpu::sti()`.
}
