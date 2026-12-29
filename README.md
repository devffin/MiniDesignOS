# MiniDesignOS

> Current version: **0.3.0.1** (pre-1.0, unstable base)

MiniDesignOS is a tiny, design-first **x86_64 operating system** with a homemade Rust kernel.  
Temporary project name: **MiniDesignOS**.

The current base focuses on a premium minimal boot experience and a small desktop driven by keyboard and mouse:

- Homemade `no_std` Rust kernel (Limine boot protocol, BIOS/UEFI bootable ISO)
- Premium boot screen (flat gradient, geometric emblem, Inter wordmark, progress bar, smooth fade-in)
- PS/2 mouse support: on-screen pointer, clickable launcher and controls, draggable windows
- Simple window manager (no wallpaper) with truly rounded window corners and clickable traffic lights (close, minimize, maximize/restore)
- Menu bar + keyboard shortcuts
- **Power options** in the system menu: **Éteindre**, **Redémarrer**, **Mettre en veille** and **Annuler**, with dedicated shutdown, restart and sleep screens
- Switchable look: **dark/light** theme + accent color
- Built-in apps (French UI): **À propos**, **Terminal**, **Calculateur**, **Paramètres**
- AZERTY (default) and QWERTY layouts, including AltGr symbols and numeric keypad input
- Structured COM1 serial logs with timestamps, severity levels, module tags and detailed exception/panic diagnostics (see [Serial logs](#serial-logs))
- CI that builds/tests and publishes the bootable ISOs as artifacts

> UI language: French.  
> Project documentation/code comments: English.

## Screens / UX (textual)

- **Boot**: minimal premium screen, then fade into desktop.
- **Desktop**: flat canvas (no wallpaper), top menu bar, smoothly rounded windows, traffic-light buttons.
- **Power**: the system menu's **Option d'alimentation** opens a submenu; choosing **Éteindre** or **Redémarrer** shows an animated full-screen transition with progress and step text before the firmware powers off or resets the machine. **Mettre en veille** dims the screen until a key press or mouse click wakes it.
- **Input**: keyboard and PS/2 mouse (the cursor is drawn by the kernel compositor).

## Mouse

- Move the pointer with the PS/2 mouse (works in QEMU and on real PS/2 hardware).
- Click **Applications** in the menu bar to open the system launcher; hover highlights rows and click opens the app.
- Click **Option d'alimentation** in the launcher to expand its submenu to the right: **Éteindre** (shutdown screen), **Redémarrer** (restart screen), **Mettre en veille** (sleep screen) or **Annuler**.
- Click a window to focus and raise it. Drag its titlebar to move it.
- Use the titlebar lights: **red** closes, **yellow** minimizes, **green** maximizes/restores.
- Click buttons and fields inside apps; button clicks behave exactly like `Enter` on the focused control.
- Keyboard shortcuts remain fully available alongside the mouse.

## Keyboard shortcuts

| Shortcut | Action |
|---|---|
| `Alt + F1` | Open **À propos** |
| `Alt + F2` | Open **Terminal** |
| `Alt + F3` | Open **Calculateur** |
| `Alt + F4` | Open **Paramètres** |
| `Alt + Tab` | Cycle focused window |
| `Alt + Q` | Close focused window |
| `Alt + Space` | Open system menu |
| `Alt + M` | Toggle dark/light theme |
| `Alt + L` | Toggle AZERTY/QWERTY layout |
| `Alt + Arrows` | Move focused window |
| `Alt + Suppr` | Open power options (Éteindre / Redémarrer / Mettre en veille) |
| `Tab` / `Enter` | Navigate / activate controls inside apps |
| `Arrows` | Move inside app controls (e.g. calculator grid) |

Terminal commands: `aide`, `infos`, `apps`, `ouvrir <app>`, `calc <expr>`, `theme sombre|clair`, `accent bleu|violet|émeraude|corail`, `clavier azerty|qwerty`, `tempo`, `clear`, `eteindre`, `redemarrer`, `veille`.

On AZERTY, digits are typed with `Shift` + the number row; `AltGr` gives symbols such as `@`, `#`, `[`, `]`, `{`, `}` and `€`. The numeric keypad always enters digits and operators.

## Project layout

```text
.
├── src/
│   ├── main.rs          # kernel entry (Limine requests, boot, main loop)
│   ├── limine.rs        # Limine protocol responses
│   ├── mm.rs            # small heap allocator
│   ├── boot.rs          # premium boot screen
│   ├── logging.rs       # serial log formatting helpers (levels, timestamps)
│   ├── power.rs         # shutdown / restart / sleep screens (library)
│   ├── selftest.rs      # in-kernel sanity checks
│   ├── arch/            # x86_64 CPU/IDT/PIC/PIT/keyboard/mouse/serial/power
│   ├── gfx/             # framebuffer canvas, theme, widgets, baked font atlas
│   ├── apps/            # built-in apps
│   ├── input.rs         # PS/2 keyboard + mouse decoders, AZERTY/QWERTY layouts
│   └── wm.rs            # keyboard + mouse window manager/compositor
├── assets/fonts/        # Inter (OFL-1.1)
├── tools/               # Limine fetch, ISO builder, font bake script
├── limine.conf          # boot entries (normal + self-test)
├── linker.ld
└── .github/workflows/   # CI build/test + ISO artifact/release
```

## Build (Linux / WSL)

Prerequisites:

- Rust nightly (`rust-src`, target `x86_64-unknown-none`)
- `xorriso`, `make`, `curl`, `tar`, `xz-utils`, Python 3 with Pillow (for regenerating fonts)
- `qemu-system-x86_64` (optional, for local run)

```bash
# host-side unit tests (portable core)
make test

# build kernel + bootable ISO
make iso

# build the ISO that boots straight into self-test mode
make selftest-iso

# run in QEMU (GTK window; override with QEMU_DISPLAY=none for headless)
make qemu
```

The ISO is created as `MiniDesignOS.iso` (hybrid BIOS/UEFI via Limine).  
On Windows, `make test` and `make kernel` work natively, while `make iso`, `make selftest-iso` and `make qemu` delegate the ISO build to WSL. `QEMU_DISPLAY` defaults to `gtk` because the SDL backend can crash on some Windows QEMU builds.

## Self-test mode

`make selftest-iso` builds `MiniDesignOS-selftest.iso`, which appends `selftest` to the boot cmdline (the second entry in `limine.conf` does the same). It runs kernel sanity checks, renders the first frame, logs the markers below, and exits QEMU through `isa-debug-exit` (QEMU exit code `1` means success because the guest writes `0`).  
Serial markers used by CI (each marker is the message of a structured log line, see [Serial logs](#serial-logs)):

- `MINIDESIGNOS_BOOT`
- `MINIDESIGNOS_HEAP_OK`
- `MINIDESIGNOS_IDT_OK`
- `MINIDESIGNOS_MOUSE_OK` (or `MINIDESIGNOS_MOUSE_UNAVAILABLE` when no PS/2 mouse answers)
- `MINIDESIGNOS_SELFTEST_OK`
- `MINIDESIGNOS_APPS_READY`
- `MINIDESIGNOS_UI_READY`
- `MINIDESIGNOS_FRAME_OK`
- `MINIDESIGNOS_READY`
- `MINIDESIGNOS_SELFTEST_DONE`

## Serial logs

COM1 (`0x3F8`, 115200 baud, 8N1) receives a structured log by polling the UART with interrupts masked per line, so lines never interleave and logging never allocates. The layout is fixed:

```text
[MiniDesignOS] [    0.000] INFO  boot  : MINIDESIGNOS_BOOT
[MiniDesignOS] [    0.000] INFO  gfx   : framebuffer 1280x720 pitch=5120 bpp=32 shifts=16,8,0
[MiniDesignOS] [    0.532] INFO  test  : MINIDESIGNOS_SELFTEST_OK
[MiniDesignOS] [    2.340] INFO  boot  : MINIDESIGNOS_READY
```

- **Timestamp**: seconds.milliseconds from the 100 Hz PIT counter (`0.000` for the first lines before the timer starts).
- **Level**: `DEBUG`, `INFO`, `WARN` or `ERROR`. The default threshold is `INFO`; append `loglevel=debug|info|warn|error` to the kernel cmdline. `loglevel=debug` also logs input events (decoded keys and mouse button edges).
- **Module**: `boot`, `mm`, `cpu`, `gfx`, `input`, `wm`, `power`, `test`, `panic`.
- Control characters are sanitized, `\n` becomes CRLF, and output is skipped when no UART answers at `0x3F8` so a missing serial port never stalls boot. The transmitter is drained before QEMU exit, power-off and reset.

Every `MINIDESIGNOS_*` marker stays at the end of its line, so existing CI checks and scripts keep working. The boot sequence also records firmware, CPU brand, framebuffer geometry, memory/heap size, cmdline, theme/layout, self-test count and boot duration. Power events log transition start/finish and sleep/wake source (keyboard or mouse with cursor position).

Fatal errors include full diagnostics:

- CPU exceptions log vector, decoded name, error code, `RIP`, `CS`, `RFLAGS` (plus `CR2` for `#PF`) followed by `MINIDESIGNOS_EXCEPTION`.
- Panics log the panic message and source location followed by `MINIDESIGNOS_PANIC`.

## GitHub Actions / releases

- **CI (`.github/workflows/ci.yml`)**: runs unit tests, builds both ISOs, runs the headless QEMU self-test, and uploads `MiniDesignOS.iso` + `MiniDesignOS-selftest.iso` as workflow artifacts.
- **Release (`.github/workflows/release.yml`)**: runs on version tags (`v*`) and attaches the ISOs and self-test log to the GitHub Release.

This means every PR gets downloadable ISO artifacts, and every tagged version publishes ISOs.

## Branch / release workflow

- `agent` — agent working branch (every file change is pushed here)
- `dev` — unstable / unverified builds
- `beta` — near-finished builds
- `main` — stable releases only

Versioning starts at **0.x.x.x** (no 1.0.0 until a stable release). PR flow: `agent` -> `dev` (unstable/unverified) / `beta` (beta) / `main` (stable release).

## Design notes

- No wallpaper by design (small, focused, deterministic).
- The UI is rendered by a small software compositor into a back buffer, then flushed to the Limine framebuffer.
- Window corners, launcher and controls use signed-distance rounded shapes, so outlines stay smooth at any radius.
- Mouse input is handled through the 8042 auxiliary port (IRQ12), with ACK bytes consumed while interrupts are still disabled during boot.
- Rendering is paced at about 25 fps during boot and capped around 30 fps on the desktop; when idle, frames are only repainted on input or when the uptime second changes.
- Fast paths keep the software compositor responsive even under QEMU/TCG: hardware `sqrtss` for corner anti-aliasing, span fills for rounded interiors, corner-only SDF evaluation for outlines, and shadows clipped to their visible strips around windows.
- The calculator uses fixed-point integer math (no floating-point formatting dependency in the kernel path).
- The font is pre-baked at build-tool time (`tools/gen_font.py`) from Inter (SIL OFL 1.1), keeping runtime simple.
- Power transitions render at ~25 fps for 2 seconds, then the kernel requests ACPI S5 soft-off (QEMU q35/Bochs/VirtualBox ports, `isa-debug-exit` fallback) or resets via the PS/2 controller pulse, the PCI reset control register and a triple-fault fallback. Restart in QEMU requires omitting `-no-reboot`, so `make qemu` reboots the ISO instead of exiting.
- The kernel runs with the legacy 8259 PIC + PIT in uniprocessor mode and disables the local APIC so IRQ0/IRQ1/IRQ12 are delivered reliably under QEMU/TCG/WHPX.
- Serial logs use a fixed-width prefix (`timestamp`, level, module), a stack-only formatter (no heap), and a UART probe at boot; markers used by automation are normal `INFO` messages on their own lines.

## Roadmap (next)

- Better text editing/cursor movement
- More robust memory manager
- RTC clock / battery / storage drivers
- ELF app loading / tasking
- Persistent settings

## License

- Source code: MIT (see `LICENSE`)
- Inter font: SIL Open Font License 1.1 (see `assets/fonts/OFL-1.1.txt`)
- Limine bootloader binaries are downloaded during build; see Limine's license/redistribution terms.
