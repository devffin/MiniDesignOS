# MiniDesignOS

> Current version: **0.1.0.0** (pre-1.0, unstable base)

MiniDesignOS is a tiny, design-first **x86_64 operating system** with a homemade Rust kernel.  
Temporary project name: **MiniDesignOS**.

The current base focuses on a premium minimal boot experience and a small keyboard-driven desktop:

- Homemade `no_std` Rust kernel (Limine boot protocol, BIOS/UEFI bootable ISO)
- Premium boot screen (flat gradient, geometric emblem, Inter wordmark, progress bar, smooth fade-in)
- Simple window manager (no wallpaper, no mouse)
- Menu bar + keyboard shortcuts
- Switchable look: **dark/light** theme + accent color
- Built-in apps (French UI): **? propos**, **Terminal**, **Calculateur**, **Param?tres**
- CI that builds/tests and publishes the bootable ISO artifact

> UI language: French.  
> Project documentation/code comments: English.

## Screens / UX (textual)

- **Boot**: minimal premium screen, then fade into desktop.
- **Desktop**: flat canvas (no wallpaper), top menu bar, rounded windows, traffic-light accents.
- **Input**: keyboard only (no mouse).

## Keyboard shortcuts

| Shortcut | Action |
|---|---|
| `Alt + F1` | Open **? propos** |
| `Alt + F2` | Open **Terminal** |
| `Alt + F3` | Open **Calculateur** |
| `Alt + F4` | Open **Param?tres** |
| `Alt + Tab` | Cycle focused window |
| `Alt + Q` | Close focused window |
| `Alt + Space` | Open system menu |
| `Alt + M` | Toggle dark/light theme |
| `Alt + L` | Toggle AZERTY/QWERTY layout |
| `Alt + Arrows` | Move focused window |
| `Alt + Del` | Shutdown (QEMU exit in VM) |
| `Tab` / `Enter` | Navigate / activate controls inside apps |

Terminal commands: `aide`, `infos`, `apps`, `ouvrir <app>`, `calc <expr>`, `theme sombre|clair`, `accent bleu|violet|?meraude|corail`, `clavier azerty|qwerty`, `tempo`, `clear`, `eteindre`.

## Project layout

```text
.
??? src/
?   ??? main.rs          # kernel entry (Limine requests, boot, main loop)
?   ??? limine.rs        # Limine protocol responses
?   ??? mm.rs            # small heap allocator
?   ??? boot.rs          # premium boot screen
?   ??? selftest.rs      # in-kernel sanity checks
?   ??? arch/            # x86_64 CPU/IDT/PIC/PIT/keyboard/serial
?   ??? gfx/             # framebuffer canvas, theme, widgets, baked font atlas
?   ??? apps/            # built-in apps
?   ??? wm.rs            # keyboard window manager/compositor
??? assets/fonts/        # Inter (OFL-1.1)
??? tools/               # Limine fetch, ISO builder, font bake script
??? limine.conf          # boot entries (normal + self-test)
??? linker.ld
??? .github/workflows/   # CI build/test + ISO artifact/release
```

## Build (Linux / WSL)

Prerequisites:

- Rust nightly (`rust-src`, target `x86_64-unknown-none`)
- `xorriso`, `make`, `curl`, `tar` (for ISO)
- `qemu-system-x86_64` (optional, for local run)

```bash
# host-side unit tests (portable core)
make test

# build kernel + bootable ISO
make iso

# run in QEMU
make qemu
```

The ISO is created as `MiniDesignOS.iso` (hybrid BIOS/UEFI via Limine).

## Self-test mode

The boot entry **MiniDesignOS (Self-test)** runs kernel sanity checks and exits QEMU after success.  
Serial markers used by CI:

- `MINIDESIGNOS_BOOT`
- `MINIDESIGNOS_SELFTEST_OK`
- `MINIDESIGNOS_UI_READY`
- `MINIDESIGNOS_READY`
- `MINIDESIGNOS_SELFTEST_DONE`

## GitHub Actions / releases

- **CI (`.github/workflows/ci.yml`)**: runs on push/PR, executes unit tests, builds the ISO, runs a headless QEMU self-test, and uploads `MiniDesignOS.iso` as a workflow artifact.
- **Release (`.github/workflows/release.yml`)**: runs on version tags (`v*`) and attaches the ISO to the GitHub Release.

This means every PR gets a downloadable ISO artifact, and every tagged version publishes an ISO.

## Branch / release workflow

- `agent` ? agent working branch (every file change is pushed here)
- `dev` ? unstable / unverified builds
- `beta` ? near-finished builds
- `main` ? stable releases only

Versioning starts at **0.x.x.x** (no 1.0.0 until stable release). PR flow: `agent` -> `dev` (unstable/unverified) / `beta` (beta) / `main` (stable release).

## Design notes

- No wallpaper and no mouse by design (small, focused, deterministic).
- The UI is rendered by a small software compositor into a back buffer, then flushed to the Limine framebuffer.
- The calculator uses fixed-point integer math (no floating-point formatting dependency in the kernel path).
- The font is pre-baked at build-tool time (`tools/gen_font.py`) from Inter (SIL OFL 1.1), keeping runtime simple.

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
