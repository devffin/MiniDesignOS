//! Lock-free PS/2 scancode queue filled by IRQ1.

use core::sync::atomic::{AtomicU32, Ordering};

const CAP: usize = 64;
static mut QUEUE: [u8; CAP] = [0; CAP];
static HEAD: AtomicU32 = AtomicU32::new(0);
static TAIL: AtomicU32 = AtomicU32::new(0);

pub fn push(scancode: u8) {
    let head = HEAD.load(Ordering::Relaxed);
    let next = (head + 1) % CAP as u32;
    if next == TAIL.load(Ordering::Acquire) {
        return; // queue full, drop oldest-ish
    }
    unsafe { QUEUE[head as usize] = scancode }
    HEAD.store(next, Ordering::Release);
}

pub fn pop() -> Option<u8> {
    let tail = TAIL.load(Ordering::Relaxed);
    if tail == HEAD.load(Ordering::Acquire) {
        return None;
    }
    let value = unsafe { QUEUE[tail as usize] };
    TAIL.store((tail + 1) % CAP as u32, Ordering::Release);
    Some(value)
}
