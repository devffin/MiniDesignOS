//! MiniDesignOS core: portable, no_std foundations (graphics, input, WM, apps).
//!
//! Everything in this crate is architecture-independent so it can be unit-tested
//! on the host with `cargo test` and linked into the bare-metal x86_64 kernel.

#![no_std]

extern crate alloc;

pub mod apps;
pub mod gfx;
pub mod input;
pub mod util;
pub mod wm;
