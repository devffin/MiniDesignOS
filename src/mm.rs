//! Tiny first-fit heap allocator backed by a Limine `USABLE` memory region.

use crate::limine::{self, MEMMAP_USABLE};
use core::alloc::{GlobalAlloc, Layout};
use core::ptr::NonNull;
use core::sync::atomic::{AtomicUsize, Ordering};

const ALIGN: usize = 16;
const MAX_HEAP: usize = 64 * 1024 * 1024;

#[repr(C, align(16))]
struct Block {
    size: usize,
    free: bool,
    _pad: [u8; 7],
    next: Option<NonNull<Block>>,
}

const HEADER_SIZE: usize = core::mem::size_of::<Block>();
const _: () = assert!(HEADER_SIZE == 32);

static mut HEAD: Option<NonNull<Block>> = None;
static USED: AtomicUsize = AtomicUsize::new(0);
static TOTAL: AtomicUsize = AtomicUsize::new(0);

fn align_up(v: usize, a: usize) -> usize {
    (v + a - 1) & !(a - 1)
}

pub fn init() -> (u64, u64) {
    let hhdm = limine::hhdm_offset();
    let mut best: Option<*const limine::MemmapEntry> = None;
    for entry in limine::memmap_entries() {
        if entry.entry_type == MEMMAP_USABLE && entry.length > HEADER_SIZE as u64 {
            if best.map_or(true, |b| entry.length > unsafe { (*b).length }) {
                best = Some(*entry as *const limine::MemmapEntry);
            }
        }
    }
    let (base, length) = unsafe {
        let b = best.expect("No usable memory region from Limine");
        ((*b).base, (*b).length)
    };
    let virt = align_up((base + hhdm) as usize, ALIGN);
    let size = (length as usize).min(MAX_HEAP);
    let block = virt as *mut Block;
    unsafe {
        block.write(Block {
            size: size - HEADER_SIZE,
            free: true,
            _pad: [0; 7],
            next: None,
        });
        HEAD = Some(NonNull::new_unchecked(block));
    }
    TOTAL.store(size, Ordering::Relaxed);
    (length, size as u64)
}

pub fn used() -> usize {
    USED.load(Ordering::Relaxed)
}

pub fn total() -> usize {
    TOTAL.load(Ordering::Relaxed)
}

pub struct Heap;

unsafe impl GlobalAlloc for Heap {
    unsafe fn alloc(&self, layout: Layout) -> *mut u8 {
        if layout.align() > ALIGN {
            return core::ptr::null_mut();
        }
        let need = align_up(layout.size().max(1), ALIGN);
        let mut cur = match HEAD {
            Some(h) => h.as_ptr(),
            None => return core::ptr::null_mut(),
        };
        loop {
            if (*cur).free && (*cur).size >= need {
                // Split if the remainder can hold a header plus a 32-byte block.
                let remaining = (*cur).size - need;
                if remaining >= HEADER_SIZE + 32 {
                    let next_block = (cur as *mut u8).add(HEADER_SIZE + need) as *mut Block;
                    (*next_block).size = remaining - HEADER_SIZE;
                    (*next_block).free = true;
                    (*next_block)._pad = [0; 7];
                    (*next_block).next = (*cur).next;
                    (*cur).next = Some(NonNull::new_unchecked(next_block));
                    (*cur).size = need;
                }
                (*cur).free = false;
                USED.fetch_add((*cur).size + HEADER_SIZE, Ordering::Relaxed);
                return (cur as *mut u8).add(HEADER_SIZE);
            }
            match (*cur).next {
                Some(n) => cur = n.as_ptr(),
                None => return core::ptr::null_mut(),
            }
        }
    }

    unsafe fn dealloc(&self, ptr: *mut u8, _layout: Layout) {
        let block = ptr.sub(HEADER_SIZE) as *mut Block;
        (*block).free = true;
        USED.fetch_sub((*block).size + HEADER_SIZE, Ordering::Relaxed);
        // Coalesce adjacent free blocks (scan from head for the predecessor).
        let mut prev: Option<*mut Block> = None;
        let mut cur = HEAD.map(|h| h.as_ptr());
        while let Some(b) = cur {
            let next = (*b).next.map(|n| n.as_ptr());
            if b == block {
                if (*b).free {
                    if let Some(n) = next {
                        if (*n).free {
                            (*b).size += HEADER_SIZE + (*n).size;
                            (*b).next = (*n).next;
                        }
                    }
                }
                if let Some(p) = prev {
                    if (*p).free {
                        (*p).size += HEADER_SIZE + (*b).size;
                        (*p).next = (*b).next;
                    }
                }
                return;
            }
            prev = Some(b);
            cur = next;
        }
    }
}

#[global_allocator]
static ALLOCATOR: Heap = Heap;
