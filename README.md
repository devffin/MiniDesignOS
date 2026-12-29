# MiniDesignOS

> Current version: **0.4.5.0** (pre-1.0, unstable base)

MiniDesignOS is a tiny, design-first **x86_64 operating system** with a homemade Rust kernel.  
Temporary project name: **MiniDesignOS**.

The current base pairs an editorial, utilitarian interface with a small desktop driven by keyboard and mouse, a real HTTP/HTTPS internet stack written from scratch with a built-in HTML/CSS/JavaScript page engine and image decoders (including the proprietary `.mdi` format), a compact TLS 1.3 / TLS 1.2 client with certificate validation and SNTP time synchronization:

- Homemade `no_std` Rust kernel (Limine boot protocol, BIOS/UEFI bootable ISO)
- **Atelier** design identity: warm paper (light) and warm ink (dark) themes, hairline rules, flat surfaces, vermilion accent by default, no wallpaper and no glow
- Editorial boot, power and sleep screens (left-anchored masthead, numbered steps, hairline progress rule, smooth fade into the desktop)
- PS/2 mouse support: on-screen pointer, clickable launcher and controls, draggable windows
- Simple window manager with rounded corners, monochrome window controls (`×` close, `−` minimize, `+` maximize/restore) and left-aligned titles
- Menu bar with wordmark, **Applications** launcher, uptime, UTC clock (`HH:MM UTC`), keyboard layout, live network status and theme name
- **Power options** in the system menu: **Éteindre**, **Redémarrer**, **Mettre en veille** and **Annuler**, with dedicated shutdown, restart and sleep screens
- **Internet**: Intel e1000 NIC driver, portable IPv4 stack (Ethernet, ARP, IPv4, ICMP, UDP, DHCP, DNS, TCP), an HTTP/1.0 client with redirects and chunked decoding, a real HTML/CSS page renderer (tolerant parser, CSS cascade, block/inline/flex/grid/table layout, clickable links), zero-dependency image decoders (PNG, JPEG, GIF, BMP, ICO and the native `.mdi` format, plus inline `data:` URIs) fetched in the background after each page, a zero-dependency JavaScript subset interpreter (expressions, functions, closures, loops, exceptions, arrays/objects, `Math`, `JSON`, DOM mutation, styles, classes, events and inline `on*` handlers) sharing a live DOM with the renderer, a from-scratch HTTPS/TLS 1.3 client with TLS 1.2 fallback (X25519, AES-128-GCM, RSA certificates verified against an embedded root store), and an SNTP v4 time client (NTP) that sets the wall clock from `pool.ntp.org`
- Built-in apps (French UI): **À propos**, **Terminal**, **Calculateur**, **Paramètres**, **Navigateur**
- AZERTY (default) and QWERTY layouts, including AltGr symbols and numeric keypad input
- Structured COM1 serial logs with timestamps, severity levels, module tags and detailed exception/panic diagnostics (see [Serial logs](#serial-logs))
- CI that builds/tests and publishes the bootable ISOs as artifacts

> UI language: French.  
> Project documentation/code comments: English.

## Screens / UX (textual)

- **Boot**: flat paper or warm ink surface with a masthead (emblem, wordmark, architecture note) and hairline rule at the top; a numbered step, French status line, percentage and hairline progress rule anchored at the bottom; the desktop fades in underneath once boot completes.
- **Desktop**: flat canvas (no wallpaper). The top menu bar shows the emblem and wordmark, the **Applications** menu, then on the right the uptime, the UTC clock (`HH:MM UTC`, `--:-- UTC` until a clock is available), layout (`AZERTY`/`QWERTY`), a network dot with label (`En ligne`, `Connexion…`, `Hors ligne`, `Sans carte`) and the theme name (`Clair`/`Sombre`). **À propos** also lists the current UTC time and NTP status.
- **Windows**: rounded radius 5, hairline border, flat surface, restrained offset shadow. The focused window gets an accent top rule and an accent marker before its left-aligned title. Controls are monochrome glyphs: `×` closes, `−` minimizes, `+` maximizes/restores.
- **Launcher / Applications**: an editorial panel with an `Applications` header and `Échap pour fermer` hint; rows show the app name and shortcut. The last row, **Option d'alimentation**, expands a submenu to the right with numbered actions: `1 Éteindre`, `2 Redémarrer`, `3 Mettre en veille`, plus `Annuler`.
- **Power**: **Éteindre** or **Redémarrer** shows a full-screen Atelier layout (same masthead, statement and step text, hairline progress rule) before the firmware powers off or resets the machine. **Mettre en veille** shows a quiet warm-black screen with a slow breathing accent dot; any key press or mouse click wakes the desktop.
- **Navigateur**: URL field + **Aller**, status line (with a pending-image counter while assets load), `↑ Haut` / `↓ Bas` scroll buttons, a quick link to `https://example.com/`, and a full HTML/CSS/JS reading view with clickable links and relative URL resolution. Pages are rendered with real layout (block/inline flow, flexbox, grids, tables, lists, forms) and styling (colours, backgrounds and gradients, borders and rounded corners, typography, alignment, spacing); inline scripts run on load and on click, mutate the DOM (text, attributes, `innerHTML`, styles, classes, new nodes), and the page is re-laid out live. `<img>` elements are fetched in the background after the page (one request at a time, deduplicated, cached) and painted at their natural size or scaled with their aspect ratio preserved; missing or undecodable images keep their alt-text placeholder card. Plain-text and non-HTML bodies fall back to wrapped paragraphs. HTTPS pages display the negotiated TLS profile and trust anchor in the status line.
- **Input**: keyboard and PS/2 mouse (the cursor is drawn by the kernel compositor).

## Internet and network stack

The network stack is split between a portable, host-testable core in `src/net/` and the hardware driver in `src/arch/e1000.rs`:

- **NIC**: PCI configuration-space scan (`0xCF8`/`0xCFC`) for Intel e1000 devices (`8086:100e`, `8086:100f`, `8086:10d3`, `8086:10ea`). The driver maps the 128 KiB MMIO BAR into its own uncached PML4 slot (`0xffff9000_0000_0000`), resets the controller, masks interrupts and uses 32-entry legacy RX/TX descriptor rings in heap memory. Frames are polled from the main loop.
- **Link layers**: Ethernet II framing, ARP cache with request/reply and learning from incoming IPv4 frames, IPv4 with checksum validation (fragmented packets are dropped).
- **Transport / control**: ICMP echo request/reply, UDP, a DHCP client (Discover/Offer/Request/Ack with retries), an A-record DNS resolver (UDP port 53, compression pointer skipping, retries, shared between HTTP and NTP with HTTP priority) and a minimal TCP client (three-way handshake, retransmission of SYN and data, in-order receive, FIN handling).
- **HTTP/HTTPS**: HTTP/1.0 requests with `Host`, `User-Agent: MiniDesignOS/<version>`, `Accept` and `Connection: close`; responses are limited to 128 KiB, URLs to 220 characters, and up to 3 redirects are followed (including `http://` ↔ `https://` redirects). `Content-Length`, `Transfer-Encoding: chunked` and close-delimited bodies are supported.
- **TLS 1.3 & TLS 1.2** (`src/net/tls/`): a from-scratch client that offers TLS 1.3 `TLS_AES_128_GCM_SHA256` (0x1301) with an X25519 key share, HKDF-SHA256 key schedule and transcript hash, RSA-PSS `CertificateVerify` (SHA-256/384/512), encrypted handshake records (`EncryptedExtensions`, `Certificate`, `CertificateVerify`, `Finished`), TLSInnerPlaintext records with per-record nonces and compatibility ChangeCipherSpec. Servers that select TLS 1.2 fall back to `TLS_ECDHE_RSA_WITH_AES_128_GCM_SHA256` (0xC02F) with X25519, AES-128-GCM, SHA-256/HMAC/PRF, RSA PKCS#1 v1.5 and RSA-PSS handshake signatures, extended master secret (RFC 7627) and secure renegotiation indication; downgrade sentinels are checked. Both versions use SNI, alerts and `close_notify`. Certificate chains are validated against an embedded snapshot of 112 Mozilla/Ubuntu root CAs (`src/net/tls/roots.bin`): issuer/subject path building, RSA PKCS#1 v1.5 signatures, validity window checked against the wall clock (CMOS RTC at boot, then NTP-synchronized UTC), SAN DNS names (single leftmost-label wildcards) or IPv4 SANs, BasicConstraints/KeyUsage/ExtendedKeyUsage.
- **Time / NTP** (`src/net/ntp.rs`): a small SNTP v4 client over UDP port 123 (local port 53123) using `pool.ntp.org` by default, configurable at build/boot time with `ntpserver=<host|ipv4>` on the kernel cmdline (or `NetStack::set_ntp_server`). It starts automatically once DHCP is online, retries every 3 s up to 3 attempts (15 s overall timeout), resynchronizes daily, validates mode/version/stratum/originate timestamps and rejects implausible dates (outside 2000–2100). On success the wall clock switches to the NTP source and logs `NTP : heure synchronisée …`; failures log `NTP erreur : …`. `NetStack::current_unix(ticks)` extrapolates UTC from the last wall-clock setting with PIT ticks and is used for TLS certificate validity, the menu-bar clock, **À propos** and the terminal. The kernel also logs `MINIDESIGNOS_NTP_OK` once per successful sync when a NIC is present.
- **Crypto** (`src/net/crypto/`): zero-dependency `no_std` SHA-256/384/512, HMAC-SHA256, TLS 1.2 PRF, HKDF-SHA256 / TLS 1.3 key schedule labels, AES-128-GCM, X25519, big-integer RSA verification with PKCS#1 v1.5 and RSA-PSS (MGF1) — all checked against standard test vectors in the host test suite.
- **HTML/CSS renderer** (`src/web/`): HTML is parsed by a tolerant, entity-decoding parser into an arena DOM (with implicit `html`/`head`/`body` recovery, void elements, raw `<style>`/`<script>` handling and hex/named entities). Styles are computed by a cascade over a built-in user-agent stylesheet, `<style>` blocks (including simple `media` attributes) and inline `style` attributes, with selectors for types, classes, ids, attributes, combinators (descendant, child, adjacent/general sibling), `:root`, `:first-child`/`:last-child`/`:only-child`/`:nth-child()`/`:nth-last-child()`/`:first-of-type`/`:last-of-type`/`:empty`/`:link`/`:not()`, `@media` width/height/orientation queries and CSS custom properties (`var()`). Supported properties cover colours (named, hex, `rgb()`, `rgba()`, `hsl()`), `background`/`background-color`/`background-image` with `linear-gradient()`, box model (width/height/min/max, margin, padding, `box-sizing`), borders (width/style/colour/radius), typography (font family/size/weight/style, `line-height`, `text-align`, `text-decoration`, `white-space`, `text-transform`), `display` (block, inline, inline-block, flex, grid, table, list-item, none), relative positioning offsets, flexbox (grow/shrink/wrap/justify/align/gap/order), basic grids (`grid-template-columns`/`rows`, `fr`/`px`/`%`, `repeat()`, `minmax()`, `auto-fit`), table layout, list markers and text transforms. Layout produces a flat display list painted into the reading viewport; link runs are merged into hit regions and clicked links navigate in place (relative, root-relative, query-only and dot-segment URLs are resolved; fragments and non-HTTP schemes are ignored). Decoded images are laid out at their natural dimensions (or CSS/attribute `width`/`height`, scaling proportionally when only one dimension is given and respecting `max-width`/`max-height`) and painted with nearest-neighbour scaling and alpha blending; undecoded or missing images are drawn as placeholder cards with their alt text. Plain text and other non-HTML bodies are shown as wrapped paragraphs.
- **JavaScript runtime** (`src/web/js/`, zero external crates): a lexer, recursive-descent parser and tree-walking interpreter over the same live DOM used by the renderer. The supported subset includes `var`/`let`/`const`, functions, closures and arrows, objects and array literals, `if`/`else`, `while`, `do..while`, `for`, `for..of`/`for..in`, `try`/`catch`/`finally`/`throw`, the usual operators and template literals as plain strings. Built-ins cover `console`, `Math`, `JSON.stringify`/`JSON.parse`, `parseInt`/`parseFloat`/`isNaN`/`isFinite`, `Number`/`String`/`Boolean`/`Array`/`Object`/`Error`, string/array/number methods, `window`/`document`/`location` (navigation through the browser's URL resolver), DOM queries (`getElementById`, `querySelector(All)`, `getElementsBy*`, `matches`, `closest`, `contains`), tree mutation (`createElement`, `createTextNode`, `appendChild`, `insertBefore`, `removeChild`, `remove`, `append`, `innerHTML`), attributes, `textContent`, `style`, `classList`, form properties, `NodeList`, `addEventListener`/`removeEventListener`, bubbling `click` events with `target`/`currentTarget`/`preventDefault`/`stopPropagation`, and inline `on*` handlers (a `false` return cancels the default action). Inline `<script>` blocks execute in document order before `DOMContentLoaded` and `load` listeners fire; `location.href` assignments navigate after the current handler returns. Every top-level script or event dispatch gets a 250,000-step budget and call depth is capped at 48, so runaway loops or recursion fail cleanly without freezing the desktop. DOM mutations bump a revision counter that invalidates the browser's layout cache, so script-driven changes (including editing a `<style>` element) are re-styled and re-laid out on the next frame.

Limitations (by design, for now): HTTPS is **TLS 1.3 (preferred) and TLS 1.2 with RSA certificates, AES-128-GCM and X25519 only** — no ECDSA/Ed25519 certificates (ECDSA-only sites such as Wikipedia are refused with a French explanation), no P-256/P-384, no TLS 1.3 HelloRetryRequest (servers requiring a different key share fail cleanly), no 0-RTT/PSK/session resumption, OCSP or CRL checks, and no client certificates. Certificate validation uses the system clock (CMOS RTC at boot, NTP once synchronized); without a readable clock HTTPS fails with a French error while HTTP still works. The JavaScript engine is a synchronous subset: no external `<script src>` loading, `setTimeout`/`setInterval`/`requestAnimationFrame`, `fetch`/`XMLHttpRequest`, ES modules or dynamic `import`, classes/prototypes, getters/setters, regular expressions, `eval`, canvas, shadow DOM or full W3C DOM interfaces; template literals do not interpolate `${...}` expressions, and live DOM node creation is capped at 16,384 nodes. The HTML/CSS renderer remains a static subset: no external stylesheets or web fonts (only inline `<style>`/inline CSS and the built-in UI font), no CSS animations/transitions, transforms, floats, opacity, `position: absolute/fixed`, `overflow: hidden` clipping, `@font-face`, `calc()` or advanced selectors, no cookies, no form submission and no browsing history/back-forward. Images are limited to PNG, JPEG, GIF (first frame only, no animation), BMP, ICO and `.mdi` — SVG, WebP and AVIF are not decoded and fall back to their alt-text placeholder. The stack assumes a single NIC, one HTTP request at a time (page and then its images sequentially), and NTP shares DNS with HTTP (HTTP requests take priority).

### Images and the native `.mdi` format

Image decoding lives in `src/image/`, is `no_std` + `alloc` only and has no external dependencies. Every decoder produces a top-down, tightly packed RGBA8 buffer (`Image { width, height, pixels }`), bounded by `MAX_IMAGE_DIM = 2048` and `MAX_IMAGE_PIXELS = 1_500_000` so a hostile file cannot exhaust the 64 MiB heap.

| Format | Support |
|---|---|
| **PNG** | Colour types 0/2/3/4/6, bit depths 1/2/4/8/16, `PLTE`/`tRNS`, Adam7 interlace, all five scanline filters, zlib/DEFLATE inflater written from scratch |
| **JPEG** | Baseline and extended sequential, 8-bit, grayscale / YCbCr / CMYK (1, 3 or 4 components), 4:4:4 / 4:2:2 / 4:2:0 chroma subsampling, restart markers, fixed-point IDCT; progressive JPEG is rejected cleanly |
| **GIF** | GIF87a/89a, first frame decoded, transparency, interlacing, LZW |
| **BMP** | 1/2/4/8/16/24/32-bit, `BI_RGB` and `BI_BITFIELDS`, bottom-up and top-down, palettes |
| **ICO** | PNG-encoded and DIB entries (1/4/8/24/32-bit with 1-bit AND mask) |
| **MDI** | Native MiniDesignOS Image v1, RGB24 / RGBA32 / indexed8 (see below) |
| **data URI** | `data:image/…;base64,…` and percent-encoded `data:` URIs decoded locally, cached and keyed verbatim |

**`.mdi` — MiniDesignOS Image, version 1** is the project's simple proprietary format. All multi-byte fields are little-endian; the 16-byte header is followed by the palette (indexed8 only) and then the top-down, row-major pixel payload:

| Offset | Size | Field |
|---|---|---|
| 0 | 4 | magic `MDI1` |
| 4 | 1 | version (`1`) |
| 5 | 1 | pixel format: `0` = RGB24, `1` = RGBA32, `2` = indexed8 |
| 6 | 2 | width in pixels (`u16`) |
| 8 | 2 | height in pixels (`u16`) |
| 10 | 2 | palette entry count (`0` for truecolour, `1..=256` for indexed8) |
| 12 | 4 | pixel payload length in bytes (`u32`) |

The palette stores `palette_count` RGBA entries (4 bytes each); the payload stores 3 bytes per pixel for RGB24, 4 for RGBA32 (non-premultiplied, top-down) or one palette index byte per pixel for indexed8. `mdi::encode(image, MdiFormat)` produces v1 files and is exercised by the host tests (including a round-trip of all three pixel formats) and the kernel self-test. Demo assets live in `examples/nettest/assets/` and can be regenerated with `tools/make_demo_assets.py` (Pillow-based, not needed to build).

**Fetching and caching.** When an HTML page finishes loading, the network stack parses its `<img src>` attributes, resolves them against the page URL (after redirects) and queues unique, uncached sources (up to 16 per page). `data:` URIs are decoded locally; network assets are fetched sequentially with the same HTTP/TLS client while the page session is parked and shown by `NetStack::display_http()` so the browser keeps painting the page and its progress. Decoded images are cached by canonical URL in a 24-entry / 8 MiB budget with FIFO eviction and a revision counter that invalidates the browser's layout cache and marks the desktop dirty. Failed requests, non-2xx responses, truncated bodies and decode errors are logged (e.g. `Image 96×96 PNG (… octets) — logo.png`, `Image ignorée : HTTP 404 — missing.png`) and simply leave the placeholder in place. Navigating away aborts queued assets; the decoded cache is kept. Images are painted with nearest-neighbour scaling and per-pixel alpha blending, clipped to the reading viewport and scroll offset.

The kernel brings the NIC up during boot and starts DHCP immediately. The main loop pumps `NetStack::poll`, drains network logs and marks the desktop dirty when state changes (including when the decoded-image cache revision advances, so data-URI images appear without any network traffic), so DHCP usually finishes while the boot screen is still fading. When no e1000 is found, boot continues normally and logs `MINIDESIGNOS_NET_UNAVAILABLE`.

### Running with network in QEMU

`make qemu` already passes `-nic user,model=e1000`, which gives the guest:

- DHCP address `10.0.2.15`, gateway `10.0.2.2`, DNS `10.0.2.3`
- NAT access to the host network (external sites work if the host has internet access)
- Host loopback access at `10.0.2.2` (for example a local test server)

```bash
# optional: serve the bundled rich HTML/CSS/JS demo page to the guest
python3 -m http.server 8000 --bind 127.0.0.1 --directory examples/nettest

# in the guest Terminal:
web https://example.com/
web http://10.0.2.2:8000/   # demo page with flexbox, grid, tables, forms, links, live JS widgets and an image gallery (PNG, JPEG, GIF, BMP, ICO, MDI, data URI)
# or open Navigateur (Alt+F5) and type the URL
```

For a deterministic, unattended check, append `nettest=<url>` to the kernel cmdline in self-test mode. Once DHCP is online the kernel performs one GET, logs `MINIDESIGNOS_HTTP_OK` (or `MINIDESIGNOS_HTTP_FAILED` / `MINIDESIGNOS_HTTP_TIMEOUT`) and exits. Example with a local server, or an external HTTPS smoke test:

```bash
EXTRA_CMDLINE="selftest nettest=http://10.0.2.2:8000/" \
  bash ./tools/make-iso.sh iso MiniDesignOS-nettest.iso
EXTRA_CMDLINE="selftest nettest=https://example.com/" \
  bash ./tools/make-iso.sh iso MiniDesignOS-nettest-https.iso
```

For HTTPS the serial log also reports the verified handshake, for example `TLS : poignée de main réussie (TLS 1.3 · AES-128-GCM-SHA256 · X25519 · DigiCert Global Root G2)` or, for TLS 1.2 fallback, `TLS : poignée de main réussie (TLS 1.2 · ECDHE-RSA-AES128-GCM-SHA256 · X25519 · SSL.com TLS RSA Root CA 2022)`, followed by the usual `HTTPS 200 : …` result line.

NTP uses the same QEMU user-mode NAT (UDP port 123) and starts automatically after DHCP. Pass `ntpserver=10.0.2.2` (or any host/IP) on the kernel cmdline to override `pool.ntp.org`; the desktop serial log then shows `NTP : heure synchronisée …` and `MINIDESIGNOS_NTP_OK`, and the menu-bar clock switches to the synchronized UTC time.

## Mouse

- Move the pointer with the PS/2 mouse (works in QEMU and on real PS/2 hardware).
- Click **Applications** in the menu bar to open the system launcher; hover highlights rows and click opens the app.
- Click **Option d'alimentation** in the launcher to expand its submenu to the right: **Éteindre** (shutdown screen), **Redémarrer** (restart screen), **Mettre en veille** (sleep screen) or **Annuler**.
- Click a window to focus and raise it. Drag its titlebar to move it.
- Use the titlebar controls: `×` closes, `−` minimizes, `+` maximizes/restores.
- Click buttons and fields inside apps; button clicks behave exactly like `Enter` on the focused control.
- In **Navigateur**, click the URL field to type an address; use **Aller**, Enter or the quick link to load a page, click links in the rendered page to follow them, and use `↑ Haut` / `↓ Bas` (or PageUp/PageDown) to scroll the reading view.
- Keyboard shortcuts remain fully available alongside the mouse.

## Keyboard shortcuts

| Shortcut | Action |
|---|---|
| `Alt + F1` | Open **À propos** |
| `Alt + F2` | Open **Terminal** |
| `Alt + F3` | Open **Calculateur** |
| `Alt + F4` | Open **Paramètres** |
| `Alt + F5` | Open **Navigateur** |
| `Alt + Tab` | Cycle focused window |
| `Alt + Q` | Close focused window |
| `Alt + Space` | Open system menu |
| `Alt + M` | Toggle light/dark theme |
| `Alt + L` | Toggle AZERTY/QWERTY layout |
| `Alt + Arrows` | Move focused window |
| `Alt + Suppr` | Open power options (Éteindre / Redémarrer / Mettre en veille) |
| `Tab` / `Enter` | Navigate / activate controls inside apps |
| `Arrows` | Move inside app controls (e.g. calculator grid) |

Terminal commands: `aide`, `infos`, `reseau` (alias `ip`), `heure` (aliases `time`, `date`), `ntp [sync|etat]`, `web [url]`, `apps`, `ouvrir <app>` (e.g. `ouvrir navigateur`), `calc <expr>`, `theme sombre|clair`, `accent vermillon|encre|prune|forêt` (legacy colour names are still accepted), `clavier azerty|qwerty`, `echo <texte>`, `tempo`, `effacer`, `quitter`, `eteindre`, `redemarrer`, `veille`.

On AZERTY, digits are typed with `Shift` + the number row; `AltGr` gives symbols such as `@`, `#`, `[`, `]`, `{`, `}` and `€`. The numeric keypad always enters digits and operators.

## Project layout

```text
.
├── src/
│   ├── main.rs          # kernel entry (Limine requests, boot, main loop)
│   ├── limine.rs        # Limine protocol responses
│   ├── mm.rs            # small heap allocator
│   ├── boot.rs          # editorial Atelier boot screen
│   ├── logging.rs       # serial log formatting helpers (levels, timestamps)
│   ├── power.rs         # shutdown / restart / sleep screens (library)
│   ├── selftest.rs      # in-kernel sanity checks
│   ├── arch/            # x86_64 CPU/IDT/PIC/PIT/keyboard/mouse/serial/power/PCI/e1000/CMOS RTC
│   ├── net/             # portable network stack, HTTP client, TLS 1.3/1.2 client, SNTP client, crypto, root store, image asset loader
│   ├── web/             # HTML/CSS/JS engine: DOM, CSS cascade, layout, paint, hit-testing and js/ (lexer, parser, interpreter, DOM API)
│   ├── image/           # image decoders (PNG, JPEG, GIF, BMP, ICO, MDI) and data-URI helpers
│   ├── gfx/             # framebuffer canvas, Atelier theme, widgets, baked font atlas
│   ├── apps/            # built-in apps (about, terminal, calculator, settings, browser)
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
- `xorriso`, `make`, `curl`, `tar`, `xz-utils`, Python 3 with Pillow (for regenerating fonts and the demo image assets; the decoded test vectors and demo assets are committed)
- `qemu-system-x86_64` (optional, for local run)

```bash
# host-side unit tests (portable core, network stack, crypto/TLS, HTTP client, HTML/CSS/JS engine)
make test

# build kernel + bootable ISO
make iso

# build the ISO that boots straight into self-test mode
make selftest-iso

# run in QEMU (GTK window; override with QEMU_DISPLAY=none for headless)
# includes -nic user,model=e1000
make qemu
```

The ISO is created as `MiniDesignOS.iso` (hybrid BIOS/UEFI via Limine).  
On Windows, `make test` and `make kernel` work natively, while `make iso`, `make selftest-iso` and `make qemu` delegate the ISO build to WSL. `QEMU_DISPLAY` defaults to `gtk` because the SDL backend can crash on some Windows QEMU builds.

## Self-test mode

`make selftest-iso` builds `MiniDesignOS-selftest.iso`, which appends `selftest` to the boot cmdline (the second entry in `limine.conf` also does the same). It runs kernel sanity checks (including network stack checksums, HTTP/HTTPS URL parsing, the HTML reader and HTML/CSS renderer layout/link checks, image decoding: PNG + native `.mdi` round-trip + image-aware layout, TLS primitives: SHA-256, X25519, AES-128-GCM, HKDF / TLS 1.3 key schedule labels, the embedded root count, and NTP packet/UTC formatting helpers), renders the first frame, waits for the network to come online (or for no NIC / a 10 s grace period, extended to 30 s when `nettest=` is set so TLS handshakes fit under TCG), logs the markers below, and exits QEMU through `isa-debug-exit` (QEMU exit code `1` means success because the guest writes `0`).

Serial markers used by CI (each marker is the message of a structured log line, see [Serial logs](#serial-logs)):

- `MINIDESIGNOS_BOOT`
- `MINIDESIGNOS_HEAP_OK`
- `MINIDESIGNOS_IDT_OK`
- `MINIDESIGNOS_MOUSE_OK` (or `MINIDESIGNOS_MOUSE_UNAVAILABLE` when no PS/2 mouse answers)
- `MINIDESIGNOS_SELFTEST_OK`
- `MINIDESIGNOS_APPS_READY`
- `MINIDESIGNOS_NIC_OK` (or `MINIDESIGNOS_NET_UNAVAILABLE` when no e1000 NIC is present)
- `MINIDESIGNOS_UI_READY`
- `MINIDESIGNOS_FRAME_OK`
- `MINIDESIGNOS_NET_OK` (when a NIC is present; otherwise `MINIDESIGNOS_NET_UNAVAILABLE`)
- `MINIDESIGNOS_READY`
- `MINIDESIGNOS_SELFTEST_DONE`

CI runs QEMU with `-nic user,model=e1000`, so `MINIDESIGNOS_NIC_OK` and `MINIDESIGNOS_NET_OK` are expected there. With `nettest=<url>` the run also logs `MINIDESIGNOS_HTTP_OK` or `MINIDESIGNOS_HTTP_FAILED`/`TIMEOUT`. If DHCP does not finish before the grace period, `MINIDESIGNOS_NET_TIMEOUT` is logged. A successful NTP synchronization additionally logs `MINIDESIGNOS_NTP_OK` (not required by CI because external NTP may be unreachable in the test environment).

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
- **Module**: `boot`, `mm`, `cpu`, `gfx`, `input`, `wm`, `power`, `net`, `rtc`, `test`, `panic`.
- Control characters are sanitized, `\n` becomes CRLF, and output is skipped when no UART answers at `0x3F8` so a missing serial port never stalls boot. The transmitter is drained before QEMU exit, power-off and reset.

Every `MINIDESIGNOS_*` marker stays at the end of its line, so existing CI checks and scripts keep working. The boot sequence also records firmware, CPU brand, framebuffer geometry, memory/heap size, cmdline, theme/layout, self-test count and boot duration, and the `rtc` module logs the CMOS UTC clock read at boot. Power events log transition start/finish and sleep/wake source (keyboard or mouse with cursor position). Network logs cover NIC detection, MMIO mapping, DHCP steps and lease values, online address summary, DNS answers, NTP synchronization attempts/results (offset, delay, stratum) and errors, HTTP/HTTPS requests/redirects, TLS handshake summaries (negotiated profile and trust anchor), image asset requests/decodes (`Image 96×96 PNG (… octets) — logo.png`) and skipped assets (`Image ignorée : …`, `Image échouée : …`), results and errors.

Fatal errors include full diagnostics:

- CPU exceptions log vector, decoded name, error code, `RIP`, `CS`, `RFLAGS` (plus `CR2` for `#PF`) followed by `MINIDESIGNOS_EXCEPTION`.
- Panics log the panic message and source location followed by `MINIDESIGNOS_PANIC`.

## GitHub Actions / releases

- **CI (`.github/workflows/ci.yml`)**: runs unit tests, builds both ISOs, runs the headless QEMU self-test with an e1000 NIC, checks the serial markers, and uploads `MiniDesignOS.iso` + `MiniDesignOS-selftest.iso` as workflow artifacts.
- **Release (`.github/workflows/release.yml`)**: runs on version tags (`v*`) and attaches the ISOs and self-test log to the GitHub Release.

This means every PR gets downloadable ISO artifacts, and every tagged version publishes ISOs.

## Branch / release workflow

- `agent` — agent working branch (every file change is pushed here)
- `dev` — unstable / unverified builds
- `beta` — near-finished builds
- `main` — stable releases only

Versioning starts at **0.x.x.x** (no 1.0.0 until a stable release). PR flow: `agent` -> `dev` (unstable/unverified) / `beta` (beta) / `main` (stable release).

## Design notes

- **Atelier** is the visual identity: warm paper (`#e9e1d3` canvas, `#fcf9f3` surfaces, `#1f1b16` ink text) for light mode and warm ink (`#161411` canvas, `#23201b` surfaces, `#f2ebdf` text) for dark mode, with hairline rules and flat surfaces instead of glossy gradients, glow or macOS-style chrome. Default theme is **Clair** with the **Vermillon** accent (`#bc4529`); **Encre**, **Prune** and **Forêt** are the other accents.
- No wallpaper by design (small, focused, deterministic).
- The UI is rendered by a small software compositor into a back buffer, then flushed to the Limine framebuffer.
- Window corners, launcher and controls use signed-distance rounded shapes, so outlines stay smooth at any radius. Window controls are plain monochrome glyphs (`×`, `−`, `+`) in square hit targets; the launcher and power menu use editorial rules, accent rows and numbered actions instead of coloured dots.
- Mouse input is handled through the 8042 auxiliary port (IRQ12), with ACK bytes consumed while interrupts are still disabled during boot.
- Rendering is paced at about 25 fps during boot and capped around 30 fps on the desktop; when idle, frames are only repainted on input or when the uptime second changes. Network activity marks the frame dirty so status indicators and the browser update promptly.
- Fast paths keep the software compositor responsive even under QEMU/TCG: hardware `sqrtss` for corner anti-aliasing, span fills for rounded interiors, corner-only SDF evaluation for outlines, and shadows clipped to their visible strips around windows.
- The calculator uses fixed-point integer math (no floating-point formatting dependency in the kernel path).
- The font is pre-baked at build-tool time (`tools/gen_font.py`) from Inter (SIL OFL 1.1), keeping runtime simple.
- The network core is `no_std`-compatible and hardware-independent (`NetDevice` trait), so host unit tests drive it with an in-memory mock NIC: DHCP handshake, ARP learning, ICMP echo, TCP checksums, HTTPS/TLS state transitions, redirect ephemeral-port rotation, URL parsing, chunked decoding, HTML extraction and the background image asset pipeline (page session parking/restoration, canonical keys, local data URIs, successful PNG decode, 404 fallback, abort on navigation). The kernel passes a 2048-byte stack frame buffer to `NetDevice` and polls up to 32 RX frames per call.
- The HTML/CSS renderer (`src/web/`) is likewise `no_std`, allocation-based and hardware-independent: `dom` parses tolerant HTML into an arena DOM (8192 nodes per parsed response, 16,384 live nodes with script mutations), `css`/`cascade` compute styles from the user-agent stylesheet, `<style>` blocks and inline declarations (capped at 2048 rules, with length clamping to keep hostile CSS safe), `layout` builds a flat display list with block/inline/flex/grid/table flow, text transforms, HTML entity decoding and merged link regions, and `paint` draws it into the framebuffer clipped to the browser viewport. Host tests cover parser recovery, selectors, cascade, custom properties, media queries, flex/grid/table layout, forms, image placeholders, decoded-image layout (natural size, aspect-ratio scaling, CSS `max-width`, borders/padding), alpha-blended scaling and scroll clipping, links, example.com and the bundled rich demo page including its image gallery. The image module (`src/image/`) is likewise `no_std`, allocation-based and hardware-independent: `inflate` (stored/fixed/dynamic Huffman DEFLATE with Adler-32), `png`, `jpeg` (fixed-point IDCT, restart markers, subsampling), `gif`, `bmp` (BMP + ICO), `mdi` and `mod` (magic sniffing, caps, URL-key resolution, base64/percent `data:` decoding) are checked against committed test vectors generated with Pillow (PNG colour types/depths/interlace/filters, JPEG variants, GIF transparency, BMP/ICO, MDI round-trips) and the browser's layout cache reacts to the image cache revision. The JavaScript runtime (`src/web/js/`) is likewise `no_std`, allocation-based and hardware-independent: `lexer`/`parser`/`ast` build an AST, `interp` executes statements and expressions with lexical closures, `builtins`/`arrays`/`strings`/`json` provide the standard objects, and `dom_api`/`dom_methods` bridge the live DOM, style/classList/NodeList wrappers, event listeners and script loading. Host tests cover operators, control flow, closures, arrays/strings, `Math`/`JSON`, `try`/`catch` plus step/call-depth guards, DOM queries and mutations, live `<style>` edits, inline/listener events with bubbling and `preventDefault`, `location` navigation and the browser's click-to-rerender flow.
- TLS and crypto are likewise `no_std`, allocation-based and hardware-independent: the client is a byte-driven state machine (`feed_tcp` / `take_outgoing` / `take_plaintext`) so host tests replay complete handshakes (TLS 1.3, and TLS 1.2 plain / extended master secret / RSA-PSS `ServerKeyExchange`) plus real certificate chains captured from example.com, github.com, google.com, microsoft.com, duckduckgo.com and mozilla.org. Client randomness and the ephemeral X25519 key are derived from a SHA-256 entropy pool mixed with RDTSC samples, MAC, RTC and PIT ticks. The trust store is a build-time snapshot of 112 root CAs (~119 KiB of length-prefixed DER).
- NTP is split the same way: `src/net/ntp.rs` contains pure SNTP packet validation and fixed-point offset/delay arithmetic (host-tested), while `NetStack` owns the UDP exchange, DNS sharing, retries and wall-clock update; the mock NIC tests drive a complete DNS → NTP → clock sync exchange as well as retry, timeout and DNS-priority cases.
- PCI/MMIO setup maps the e1000 BAR with present+writable+PWT+PCD page-table entries in an unused PML4 slot rather than relying on the HHDM covering device memory. DMA ring/buffer addresses are computed as `virtual - HHDM offset`.
- Power transitions render at ~25 fps for 2 seconds, then the kernel requests ACPI S5 soft-off (QEMU q35/Bochs/VirtualBox ports, `isa-debug-exit` fallback) or resets via the PS/2 controller pulse, the PCI reset control register and a triple-fault fallback. Restart in QEMU requires omitting `-no-reboot`, so `make qemu` reboots the ISO instead of exiting.
- The kernel runs with the legacy 8259 PIC + PIT in uniprocessor mode and disables the local APIC so IRQ0/IRQ1/IRQ12 are delivered reliably under QEMU/TCG/WHPX.
- Serial logs use a fixed-width prefix (`timestamp`, level, module), a stack-only formatter (no heap), and a UART probe at boot; markers used by automation are normal `INFO` messages on their own lines.

## Roadmap (next)

- ECDSA certificates, TLS 1.3 HelloRetryRequest and richer HTML/CSS rendering (more image formats such as WebP/AVIF/SVG and animated GIF, external stylesheets/web fonts, more selectors and layout features, tabs, bookmarks, history)
- Richer JavaScript support (external `<script src>`, timers, `fetch`, template interpolation, classes/prototypes, regular expressions, modules)
- Better text editing/cursor movement in the URL and terminal fields
- More robust memory manager
- Battery / storage drivers
- ELF app loading / tasking
- Persistent settings

## License

- Source code: MIT (see `LICENSE`)
- Inter font: SIL Open Font License 1.1 (see `assets/fonts/OFL-1.1.txt`)
- Limine bootloader binaries are downloaded during build; see Limine's license/redistribution terms.
