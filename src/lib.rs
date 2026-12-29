//! MiniDesignOS core: portable, no_std foundations (graphics, input, WM, apps).
//!
//! Everything in this crate is architecture-independent so it can be unit-tested
//! on the host with `cargo test` and linked into the bare-metal x86_64 kernel.

#![no_std]

extern crate alloc;

/// Version string as written in the repository's `VERSION` file (e.g. `0.4.5.0`).
pub const VERSION_RAW: &str = include_str!("../VERSION");

/// User-visible version (trimmed `VERSION` file, `x.y.z.w` scheme pre-1.0).
pub fn version() -> &'static str {
    VERSION_RAW.trim()
}

pub mod apps;
pub mod gfx;
pub mod image;
pub mod input;
pub mod logging;
pub mod net;
pub mod power;
pub mod util;
pub mod web;
pub mod wm;
