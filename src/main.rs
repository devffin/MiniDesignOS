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
use arch::port::{
    log_error, log_fmt, log_info, log_warn, qemu_exit, serial_init, set_log_level,
};
use boot::BootScreen;
use core::fmt::Write as _;
use minidesignos::gfx::canvas::Canvas;
use minidesignos::gfx::theme::{Accent, Theme, ThemeMode};
use minidesignos::input::{DecoderState, Layout, MouseDecoder};
use minidesignos::logging::{self, format_timestamp, Level};
use minidesignos::power::{render_sleep, PowerAction, PowerScreen};
use minidesignos::util::{format_bytes, TextBuf};
use minidesignos::wm::{Desktop, SystemInfo};

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Mode {
    Desktop,
    Shutdown,
    Restart,
    Sleep,
}

/// Switch to the screen matching a power action selected on the desktop.
fn begin_power(action: PowerAction, ticks: u64) -> (Mode, Option<PowerScreen>) {
    match action {
        PowerAction::Shutdown => {
            log_info("power", "shutdown transition started (2.0 s)");
            (Mode::Shutdown, Some(PowerScreen::new(PowerAction::Shutdown, ticks)))
        }
        PowerAction::Restart => {
            log_info("power", "restart transition started (2.0 s)");
            (Mode::Restart, Some(PowerScreen::new(PowerAction::Restart, ticks)))
        }
        PowerAction::Sleep => {
            log_info("power", "sleep mode active (press a key or click to wake)");
            (Mode::Sleep, None)
        }
    }
}

#[panic_handler]
fn panic(info: &core::panic::PanicInfo) -> ! {
    cpu::cli();
    let mut buf = TextBuf::<384>::new();
    let _ = write!(buf, "{}", info.message());
    if let Some(loc) = info.location() {
        let _ = write!(buf, " at {}:{}:{}", loc.file(), loc.line(), loc.column());
    }
    log_error("panic", buf.as_str());
    log_error("panic", "MINIDESIGNOS_PANIC");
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

fn theme_name(mode: ThemeMode) -> &'static str {
    match mode {
        ThemeMode::Dark => "dark",
        ThemeMode::Light => "light",
    }
}

fn layout_name(layout: Layout) -> &'static str {
    match layout {
        Layout::Azerty => "azerty",
        Layout::Qwerty => "qwerty",
    }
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
    log_info("boot", "MINIDESIGNOS_BOOT");
    let version = minidesignos::version();
    log_fmt(
        Level::Info,
        "boot",
        format_args!("MiniDesignOS {} (x86_64, Limine)", version),
    );

    assert!(limine::check_base_revision(), "Unsupported Limine base revision");
    log_fmt(Level::Info, "boot", format_args!("firmware={}", limine::firmware_name()));

    let (largest_region, heap_size) = mm::init();
    log_info("mm", "MINIDESIGNOS_HEAP_OK");
    {
        let mut largest_buf = TextBuf::<32>::new();
        let mut heap_buf = TextBuf::<32>::new();
        let largest = format_bytes(largest_region, &mut largest_buf);
        let heap = format_bytes(heap_size, &mut heap_buf);
        log_fmt(
            Level::Info,
            "mm",
            format_args!(
                "largest usable region {}, heap cap {}, used {} bytes",
                largest,
                heap,
                mm::used()
            ),
        );
    }

    cpu::disable_apic();
    idt::init();
    pic::pit_init_100hz();
    // Interrupts are still disabled: bring up the PS/2 mouse first so its ACK
    // bytes are consumed by the controller init, then enable IRQs.
    let mouse_ready = mouse::init();
    cpu::sti();
    log_info("cpu", "MINIDESIGNOS_IDT_OK");
    if mouse_ready {
        log_info("input", "MINIDESIGNOS_MOUSE_OK");
    } else {
        log_warn("input", "MINIDESIGNOS_MOUSE_UNAVAILABLE");
    }
    log_info("cpu", "APIC disabled, legacy PIC + PIT 100 Hz");
    log_fmt(Level::Info, "cpu", format_args!("{}", cpu::cpu_brand()));

    let fb = limine::framebuffer();
    let width = fb.width as i32;
    let height = fb.height as i32;
    let stride = (fb.pitch / 4) as i32;
    let pixels = unsafe {
        core::slice::from_raw_parts_mut(fb.address as *mut u32, (stride * height) as usize)
    };
    log_fmt(
        Level::Info,
        "gfx",
        format_args!(
            "framebuffer {}x{} pitch={} bpp=32 shifts={},{},{}",
            fb.width, fb.height, fb.pitch, fb.red_mask_shift, fb.green_mask_shift, fb.blue_mask_shift
        ),
    );

    let back = alloc::vec![0u32; (width * height) as usize].into_boxed_slice();
    let back = alloc::boxed::Box::leak(back);

    let cmdline = limine::cmdline();
    let selftest_mode = cmdline.split_whitespace().any(|t| t.eq_ignore_ascii_case("selftest"));
    let layout = parse_layout(cmdline);
    let theme = parse_theme(cmdline);
    let log_level = logging::parse_log_level(cmdline).unwrap_or(Level::Info);
    set_log_level(log_level);
    log_fmt(
        Level::Info,
        "boot",
        format_args!(
            "cmdline=\"{}\" theme={} layout={} selftest={} loglevel={}",
            cmdline,
            theme_name(theme.mode),
            layout_name(layout),
            selftest_mode,
            log_level.name()
        ),
    );

    let mem_total = limine::memmap_entries()
        .iter()
        .filter(|e| e.entry_type == limine::MEMMAP_USABLE)
        .map(|e| e.length)
        .sum();
    {
        let mut ram_buf = TextBuf::<32>::new();
        let ram = format_bytes(mem_total, &mut ram_buf);
        log_fmt(Level::Info, "mm", format_args!("usable RAM {}", ram));
    }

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
    log_fmt(Level::Info, "test", format_args!("{} kernel checks passed", checks));
    info.memory_used = mm::used() as u64;

    let mut desktop = Desktop::new(width, height, theme, layout, |msg| match msg {
        "MINIDESIGNOS_SHUTDOWN" | "MINIDESIGNOS_RESTART" | "MINIDESIGNOS_SLEEP" => {
            log_info("power", msg)
        }
        _ => log_info("wm", msg),
    });
    desktop.init_workspace(&info, 0);
    log_info("wm", "MINIDESIGNOS_APPS_READY");

    let start_tick = arch::idt::TICKS.load(core::sync::atomic::Ordering::Relaxed);
    info.boot_ticks = start_tick;
    let boot = BootScreen::new(start_tick, selftest_mode);

    let mut decoder = DecoderState::default();
    let mut mouse_decoder = MouseDecoder::default();
    let mut canvas = Canvas::new(back, width, height, width, fb.red_mask_shift as u32, fb.green_mask_shift as u32, fb.blue_mask_shift as u32);

    log_info("gfx", "MINIDESIGNOS_UI_READY");

    let mut last_drawn_tick = u64::MAX;
    let mut last_uptime_sec = u64::MAX;
    let mut selftest_sent = false;
    let mut first_frame = false;
    let mut was_booting = true;
    let mut dirty = true;
    let mut mode = Mode::Desktop;
    let mut power_screen: Option<PowerScreen> = None;

    // Frame pacing: 25 fps while the boot animation/crossfade runs or while a
    // power transition is on screen, 30 fps max for the desktop, and a slow
    // pulse (~12 fps) for the sleep screen. An idle desktop is only redrawn
    // when something changes (input/launcher/open windows, or the uptime
    // seconds readout).
    const BOOT_FRAME_TICKS: u64 = 4;
    const DESKTOP_FRAME_TICKS: u64 = 3;
    const POWER_FRAME_TICKS: u64 = 4;
    const SLEEP_FRAME_TICKS: u64 = 8;

    loop {
        let ticks = arch::idt::TICKS.load(core::sync::atomic::Ordering::Relaxed);
        let booting = !boot.finished(ticks);

        // Input is ignored while the boot screen is visible and while a
        // shutdown/restart transition is playing.
        while let Some(sc) = keyboard::pop() {
            let Some(ev) = decoder.decode(sc, desktop.layout) else { continue };
            if !ev.pressed || booting {
                continue;
            }
            match mode {
                Mode::Desktop => {
                    log_fmt(
                        Level::Debug,
                        "input",
                        format_args!(
                            "key {:?} alt={} ctrl={} shift={} altgr={}",
                            ev.key, ev.alt, ev.ctrl, ev.shift, ev.altgr
                        ),
                    );
                    if let Some(action) = desktop.handle_key(ev, &info, ticks) {
                        let (next_mode, screen) = begin_power(action, ticks);
                        mode = next_mode;
                        power_screen = screen;
                    }
                    dirty = true;
                }
                Mode::Sleep => {
                    mode = Mode::Desktop;
                    dirty = true;
                    log_info("power", "waking from sleep (source=key)");
                    log_info("power", "MINIDESIGNOS_WAKE");
                }
                Mode::Shutdown | Mode::Restart => {}
            }
        }

        while let Some(byte) = mouse::pop() {
            let Some(pkt) = mouse_decoder.feed(byte) else { continue };
            if booting {
                continue;
            }
            match mode {
                Mode::Desktop => {
                    let prev_buttons = desktop.mouse_buttons;
                    let action = desktop.handle_mouse(pkt, &info, ticks);
                    if pkt.buttons != prev_buttons {
                        log_fmt(
                            Level::Debug,
                            "input",
                            format_args!(
                                "mouse x={} y={} left={} right={} middle={}",
                                desktop.mouse_x, desktop.mouse_y, pkt.buttons.left, pkt.buttons.right, pkt.buttons.middle
                            ),
                        );
                    }
                    if let Some(action) = action {
                        let (next_mode, screen) = begin_power(action, ticks);
                        mode = next_mode;
                        power_screen = screen;
                    }
                    dirty = true;
                }
                Mode::Sleep => {
                    // Track the pointer while asleep so the cursor wakes where
                    // the mouse ended up. A click wakes the desktop without
                    // being delivered as a click on whatever is underneath.
                    desktop.mouse_x = (desktop.mouse_x + pkt.dx).clamp(0, (desktop.screen_w - 1).max(0));
                    desktop.mouse_y = (desktop.mouse_y + pkt.dy).clamp(0, (desktop.screen_h - 1).max(0));
                    desktop.mouse_buttons = pkt.buttons;
                    if pkt.buttons.left || pkt.buttons.right || pkt.buttons.middle {
                        mode = Mode::Desktop;
                        dirty = true;
                        log_fmt(
                            Level::Info,
                            "power",
                            format_args!(
                                "waking from sleep (source=mouse x={} y={})",
                                desktop.mouse_x, desktop.mouse_y
                            ),
                        );
                        log_info("power", "MINIDESIGNOS_WAKE");
                    }
                }
                Mode::Shutdown | Mode::Restart => {}
            }
        }

        if !booting {
            if was_booting {
                was_booting = false;
                dirty = true;
                let mut tbuf = TextBuf::<24>::new();
                let uptime = format_timestamp(ticks, logging::TICK_HZ, &mut tbuf);
                log_fmt(
                    Level::Info,
                    "boot",
                    format_args!(
                        "boot complete (uptime={} s, theme={}, layout={}, mouse={})",
                        uptime.trim_start(),
                        theme_name(desktop.theme.mode),
                        layout_name(desktop.layout),
                        if mouse_ready { "ok" } else { "unavailable" }
                    ),
                );
                if !selftest_sent {
                    log_info("boot", "MINIDESIGNOS_READY");
                    selftest_sent = true;
                }
            }
            if mode == Mode::Desktop {
                let sec = ticks / 100;
                if sec != last_uptime_sec {
                    last_uptime_sec = sec;
                    dirty = true;
                }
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
            match mode {
                Mode::Desktop => dirty && elapsed >= DESKTOP_FRAME_TICKS,
                Mode::Sleep => dirty || elapsed >= SLEEP_FRAME_TICKS,
                Mode::Shutdown | Mode::Restart => dirty || elapsed >= POWER_FRAME_TICKS,
            }
        };

        if due {
            if booting {
                info.memory_used = mm::used() as u64;
                // While the boot screen is fully opaque, skip rendering the
                // desktop underneath (saves a lot of work, especially in TCG).
                if boot.fade(ticks) > 0 {
                    desktop.render(&mut canvas, &info, ticks);
                }
                boot.render(&mut canvas, ticks, &desktop.theme, version);
                canvas.flush_to(pixels, width, stride);
                last_drawn_tick = ticks;

                if !first_frame {
                    log_info("gfx", "MINIDESIGNOS_FRAME_OK");
                    first_frame = true;
                    if selftest_mode {
                        // Self-test proves boot + heap + render path works.
                        log_info("boot", "MINIDESIGNOS_READY");
                        log_info("test", "MINIDESIGNOS_SELFTEST_DONE");
                        qemu_exit(0);
                    }
                }
            } else {
                match mode {
                    Mode::Desktop => {
                        info.memory_used = mm::used() as u64;
                        desktop.render(&mut canvas, &info, ticks);
                        canvas.flush_to(pixels, width, stride);
                        last_drawn_tick = ticks;
                        dirty = false;
                    }
                    Mode::Sleep => {
                        render_sleep(&mut canvas, ticks, &desktop.theme, version);
                        canvas.flush_to(pixels, width, stride);
                        last_drawn_tick = ticks;
                        dirty = false;
                    }
                    Mode::Shutdown | Mode::Restart => {
                        let ps = power_screen.as_ref().expect("power screen");
                        if ps.finished(ticks) {
                            match mode {
                                Mode::Shutdown => {
                                    log_info("power", "shutdown transition complete, requesting ACPI S5 soft-off");
                                    log_info("power", "MINIDESIGNOS_POWER_OFF");
                                    arch::power::shutdown();
                                }
                                Mode::Restart => {
                                    log_info("power", "restart transition complete, resetting machine");
                                    log_info("power", "MINIDESIGNOS_REBOOTING");
                                    arch::power::reboot();
                                }
                                _ => unreachable!(),
                            }
                        } else {
                            ps.render(&mut canvas, ticks, &desktop.theme, version);
                            canvas.flush_to(pixels, width, stride);
                            last_drawn_tick = ticks;
                            dirty = false;
                        }
                    }
                }
            }
        }

        cpu::hlt();
    }
}
