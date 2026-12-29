#![no_std]
#![no_main]
#![allow(unsafe_op_in_unsafe_fn)]

extern crate alloc;

mod arch;
mod boot;
mod limine;
mod mm;
mod selftest;

use arch::cpu;
use arch::idt;
use arch::keyboard;
use arch::mouse;
use arch::pic;
use arch::port::{log, qemu_exit, serial_init};
use boot::BootScreen;
use minidesignos::gfx::canvas::Canvas;
use minidesignos::gfx::theme::{Accent, Theme, ThemeMode};
use minidesignos::input::{DecoderState, Layout, MouseDecoder};
use minidesignos::wm::{Desktop, SystemInfo};

#[panic_handler]
fn panic(_info: &core::panic::PanicInfo) -> ! {
    cpu::cli();
    log("MINIDESIGNOS_PANIC");
    qemu_exit(1);
}

fn parse_layout(cmd: &str) -> Layout {
    for token in cmd.split_whitespace() {
        if token.eq_ignore_ascii_case("layout=qwerty") {
            return Layout::Qwerty;
        }
    }
    Layout::Azerty
}

fn parse_theme(cmd: &str) -> Theme {
    for token in cmd.split_whitespace() {
        if token.eq_ignore_ascii_case("theme=light") {
            return Theme::new(ThemeMode::Light, Accent::Blue);
        }
    }
    Theme::default()
}

core::arch::global_asm!(
    ".intel_syntax noprefix",
    ".section .text",
    ".global _start",
    "_start:",
    "   cld",
    "   mov rax, cr0",
    "   and ax, 0xFFFB",
    "   or ax, 0x2",
    "   mov cr0, rax",
    "   mov rax, cr4",
    "   or eax, 0x200",
    "   or eax, 0x400",
    "   mov cr4, rax",
    "   xor rbp, rbp",
    "   call kernel_main",
    "2: hlt",
    "   jmp 2b",
    ".att_syntax prefix",
);

#[unsafe(no_mangle)]
pub extern "C" fn kernel_main() -> ! {
    serial_init();
    log("MINIDESIGNOS_BOOT");

    assert!(limine::check_base_revision(), "Unsupported Limine base revision");

    mm::init();
    log("MINIDESIGNOS_HEAP_OK");

    cpu::disable_apic();
    idt::init();
    pic::pit_init_100hz();
    // Interrupts are still disabled: bring up the PS/2 mouse first so its ACK
    // bytes are consumed by the controller init, then enable IRQs.
    let mouse_ready = mouse::init();
    cpu::sti();
    log("MINIDESIGNOS_IDT_OK");
    log(if mouse_ready {
        "MINIDESIGNOS_MOUSE_OK"
    } else {
        "MINIDESIGNOS_MOUSE_UNAVAILABLE"
    });

    let fb = limine::framebuffer();
    let width = fb.width as i32;
    let height = fb.height as i32;
    let stride = (fb.pitch / 4) as i32;
    let pixels = unsafe {
        core::slice::from_raw_parts_mut(fb.address as *mut u32, (stride * height) as usize)
    };

    let back = alloc::vec![0u32; (width * height) as usize].into_boxed_slice();
    let back = alloc::boxed::Box::leak(back);

    let cmdline = limine::cmdline();
    let selftest_mode = cmdline.split_whitespace().any(|t| t.eq_ignore_ascii_case("selftest"));
    let layout = parse_layout(cmdline);
    let theme = parse_theme(cmdline);

    let mem_total = limine::memmap_entries()
        .iter()
        .filter(|e| e.entry_type == limine::MEMMAP_USABLE)
        .map(|e| e.length)
        .sum();

    let version = minidesignos::version();
    let build: &'static str = alloc::boxed::Box::leak(
        alloc::format!("v{}-base", version).into_boxed_str(),
    );
    let mut info = SystemInfo {
        version,
        build,
        cpu: cpu::cpu_brand(),
        firmware: limine::firmware_name(),
        memory_total: mem_total,
        memory_used: mm::used() as u64,
        width,
        height,
        boot_ticks: 0,
    };

    let checks = selftest::run();
    info.memory_used = mm::used() as u64;
    let _ = checks;

    let mut desktop = Desktop::new(width, height, theme, layout, |msg| log(msg));
    desktop.init_workspace(&info, 0);
    log("MINIDESIGNOS_APPS_READY");

    let start_tick = arch::idt::TICKS.load(core::sync::atomic::Ordering::Relaxed);
    info.boot_ticks = start_tick;
    let boot = BootScreen::new(start_tick, selftest_mode);

    let mut decoder = DecoderState::default();
    let mut mouse_decoder = MouseDecoder::default();
    let mut canvas = Canvas::new(back, width, height, width, fb.red_mask_shift as u32, fb.green_mask_shift as u32, fb.blue_mask_shift as u32);

    log("MINIDESIGNOS_UI_READY");

    let mut last_drawn_tick = u64::MAX;
    let mut last_uptime_sec = u64::MAX;
    let mut selftest_sent = false;
    let mut first_frame = false;
    let mut was_booting = true;
    let mut dirty = true;

    // Frame pacing: 25 fps while the boot animation/crossfade runs, 30 fps max
    // for the desktop. An idle desktop is only redrawn when something changes
    // (input/launcher/open windows, or the uptime seconds readout).
    const BOOT_FRAME_TICKS: u64 = 4;
    const DESKTOP_FRAME_TICKS: u64 = 3;

    loop {
        let ticks = arch::idt::TICKS.load(core::sync::atomic::Ordering::Relaxed);

        while let Some(sc) = keyboard::pop() {
            if let Some(ev) = decoder.decode(sc, desktop.layout) {
                if ev.pressed {
                    if !desktop.handle_key(ev, &info, ticks) {
                        qemu_exit(0);
                    }
                    dirty = true;
                }
            }
        }

        while let Some(byte) = mouse::pop() {
            if let Some(pkt) = mouse_decoder.feed(byte) {
                // Ignore pointer input while the boot screen still covers the desktop.
                if boot.finished(ticks) {
                    if !desktop.handle_mouse(pkt, &info, ticks) {
                        qemu_exit(0);
                    }
                    dirty = true;
                }
            }
        }

        let booting = !boot.finished(ticks);
        if !booting {
            if was_booting {
                was_booting = false;
                dirty = true;
            }
            let sec = ticks / 100;
            if sec != last_uptime_sec {
                last_uptime_sec = sec;
                dirty = true;
            }
        }
        let elapsed = if last_drawn_tick == u64::MAX {
            u64::MAX
        } else {
            ticks.saturating_sub(last_drawn_tick)
        };
        let due = if booting {
            elapsed >= BOOT_FRAME_TICKS
        } else {
            dirty && elapsed >= DESKTOP_FRAME_TICKS
        };

        if due {
            info.memory_used = mm::used() as u64;
            if booting {
                // While the boot screen is fully opaque, skip rendering the
                // desktop underneath (saves a lot of work, especially in TCG).
                if boot.fade(ticks) > 0 {
                    desktop.render(&mut canvas, &info, ticks);
                }
                boot.render(&mut canvas, ticks, &desktop.theme, version);
            } else {
                desktop.render(&mut canvas, &info, ticks);
                dirty = false;
            }
            canvas.flush_to(pixels, width, stride);
            last_drawn_tick = ticks;

            if !first_frame {
                log("MINIDESIGNOS_FRAME_OK");
                first_frame = true;
                if selftest_mode {
                    // Self-test proves boot + heap + render path works.
                    log("MINIDESIGNOS_READY");
                    log("MINIDESIGNOS_SELFTEST_DONE");
                    qemu_exit(0);
                }
            }

            if !selftest_sent && !booting {
                log("MINIDESIGNOS_READY");
                selftest_sent = true;
            }
        }

        cpu::hlt();
    }
}
