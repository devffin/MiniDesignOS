//! Polling driver for the Intel 82540EM (e1000) NIC used by QEMU.
//!
//! The driver exposes the portable `NetDevice` trait from `minidesignos::net`
//! and keeps all DMA rings/buffers in the kernel heap, translating virtual
//! addresses to physical ones through the Limine HHDM offset.

use alloc::alloc::{alloc, Layout};
use alloc::boxed::Box;
use core::sync::atomic::{fence, Ordering};

use minidesignos::net::{MacAddr, NetDevice};

use super::port::{log_fmt, log_warn};
use super::pci::{self, PciDevice};
use crate::limine;
use minidesignos::logging::Level;

// Register offsets.
const CTRL: usize = 0x0000;
const STATUS: usize = 0x0008;
const EERD: usize = 0x0014;
const ICR: usize = 0x00c0;
const IMS: usize = 0x00d0;
const IMC: usize = 0x00d8;
const RCTL: usize = 0x0100;
const TCTL: usize = 0x0400;
const RDBAL: usize = 0x2800;
const RDBAH: usize = 0x2804;
const RDLEN: usize = 0x2808;
const RDH: usize = 0x2810;
const RDT: usize = 0x2818;
const TDBAL: usize = 0x3800;
const TDBAH: usize = 0x3804;
const TDLEN: usize = 0x3808;
const TDH: usize = 0x3810;
const TDT: usize = 0x3818;
const MTA: usize = 0x5200;
const RAL: usize = 0x5400;
const RAH: usize = 0x5404;

const CTRL_SLU: u32 = 1 << 6;
const CTRL_RST: u32 = 1 << 26;

const RCTL_EN: u32 = 1 << 1;
const RCTL_SBP: u32 = 1 << 2;
const RCTL_UPE: u32 = 1 << 3;
const RCTL_MPE: u32 = 1 << 4;
const RCTL_BAM: u32 = 1 << 15;
const RCTL_SECRC: u32 = 1 << 26;

const TCTL_EN: u32 = 1 << 1;
const TCTL_PSP: u32 = 1 << 3;

const RX_RING_LEN: usize = 32;
const TX_RING_LEN: usize = 32;
const BUF_SIZE: usize = 2048;

#[derive(Clone, Copy)]
#[repr(C, align(16))]
struct RxDesc {
    addr: u64,
    length: u16,
    checksum: u16,
    status: u8,
    errors: u8,
    special: u16,
}

#[derive(Clone, Copy)]
#[repr(C, align(16))]
struct TxDesc {
    addr: u64,
    length: u16,
    cso: u8,
    cmd: u8,
    status: u8,
    css: u8,
    special: u16,
}

const RX_STATUS_DD: u8 = 0x01;
const TX_STATUS_DD: u8 = 0x01;
const TX_CMD_EOP: u8 = 0x01;
const TX_CMD_IFCS: u8 = 0x02;
const TX_CMD_RS: u8 = 0x08;

pub struct E1000 {
    base: *mut u8,
    mac: [u8; 6],
    rx_ring: Box<[RxDesc]>,
    tx_ring: Box<[TxDesc]>,
    rx_bufs: Box<[u8]>,
    tx_bufs: Box<[u8]>,
    rx_cur: usize,
    tx_cur: usize,
}

fn phys_of(ptr: *const u8) -> u64 {
    (ptr as u64).wrapping_sub(limine::hhdm_offset())
}

/// Allocate a zeroed, 4096-byte aligned page inside the HHDM-backed heap.
fn alloc_page() -> *mut u8 {
    // The heap only guarantees 16-byte alignment, so over-allocate one extra
    // page and align the pointer up by hand.
    let layout = match Layout::from_size_align(8192, 16) {
        Ok(l) => l,
        Err(_) => return core::ptr::null_mut(),
    };
    let raw = unsafe { alloc(layout) };
    if raw.is_null() {
        return core::ptr::null_mut();
    }
    let aligned = ((raw as usize + 4095) & !4095) as *mut u8;
    unsafe {
        core::ptr::write_bytes(aligned, 0, 4096);
    }
    aligned
}

fn invlpg(virt: u64) {
    unsafe {
        core::arch::asm!("invlpg [{}]", in(reg) virt, options(nostack, preserves_flags));
    }
}

/// Map a device MMIO region read/write (uncached) at a private high-half
/// virtual address. Limine's HHDM only covers RAM, so device BARs need their
/// own page-table entries.
fn map_mmio(phys: u64, size: usize) -> *mut u8 {
    const PAGE: u64 = 4096;
    // PML4 index 288 region, unused by Limine's HHDM (256) and kernel (511).
    const MMIO_BASE: u64 = 0xffff_9000_0000_0000;

    let hhdm = limine::hhdm_offset();
    let offset = phys & (PAGE - 1);
    let first_phys = phys & !(PAGE - 1);
    let pages = ((offset as usize + size + PAGE as usize - 1) / PAGE as usize).max(1);
    if pages > 512 {
        return core::ptr::null_mut();
    }

    let cr3: u64;
    unsafe {
        core::arch::asm!("mov {}, cr3", out(reg) cr3, options(nostack, preserves_flags));
    }
    let pml4_phys = cr3 & 0x000f_ffff_ffff_f000;
    let pml4 = (pml4_phys + hhdm) as *mut u64;
    let pml4_idx = ((MMIO_BASE >> 39) & 0x1ff) as usize;
    let existing = unsafe { core::ptr::read_volatile(pml4.add(pml4_idx)) };
    if existing & 1 != 0 {
        return core::ptr::null_mut();
    }

    let pdpt = alloc_page();
    let pd = alloc_page();
    let pt = alloc_page();
    if pdpt.is_null() || pd.is_null() || pt.is_null() {
        return core::ptr::null_mut();
    }
    let flags: u64 = 0x03; // present + writable (intermediate entries)
    unsafe {
        core::ptr::write_volatile(pdpt as *mut u64, (phys_of(pd) & !0xfff) | flags);
        core::ptr::write_volatile(pd as *mut u64, (phys_of(pt) & !0xfff) | flags);
    }
    for i in 0..pages {
        let entry = ((first_phys + i as u64 * PAGE) & !0xfff) | 0x1b; // P|RW|PWT|PCD
        unsafe {
            core::ptr::write_volatile((pt as *mut u64).add(i), entry);
        }
    }
    fence(Ordering::SeqCst);
    unsafe {
        core::ptr::write_volatile(
            pml4.add(pml4_idx),
            (phys_of(pdpt) & !0xfff) | flags,
        );
    }
    fence(Ordering::SeqCst);
    for i in 0..pages {
        invlpg(MMIO_BASE + i as u64 * PAGE);
    }
    fence(Ordering::SeqCst);
    log_fmt(
        Level::Info,
        "net",
        format_args!("MMIO e1000 mappé phys=0x{:x} -> virt=0x{:x}", phys, MMIO_BASE + offset),
    );
    (MMIO_BASE + offset) as *mut u8
}

impl E1000 {
    fn rd(&self, reg: usize) -> u32 {
        unsafe { core::ptr::read_volatile(self.base.add(reg) as *const u32) }
    }

    fn wr(&self, reg: usize, value: u32) {
        unsafe { core::ptr::write_volatile(self.base.add(reg) as *mut u32, value) }
    }

    fn read_eeprom(&self, addr: u8) -> u16 {
        self.wr(EERD, 1 | ((addr as u32) << 8));
        for _ in 0..20_000 {
            let v = self.rd(EERD);
            if v & (1 << 4) != 0 {
                return (v >> 16) as u16;
            }
        }
        0xffff
    }

    /// Probe PCI for a supported e1000 and bring it up. Returns `None` when
    /// no supported NIC is present or its MMIO BAR is missing.
    pub fn init() -> Option<Self> {
        let dev: PciDevice = pci::find_device(&pci::E1000_IDS)?;
        if dev.bar0 == 0 {
            return None;
        }
        pci::enable_device(dev.bus, dev.device, dev.func);
        // The 82540EM MMIO BAR is 128 KiB.
        let base = map_mmio(dev.bar0, 128 * 1024);
        if base.is_null() {
            log_warn("net", "impossible de mapper le BAR MMIO e1000");
            return None;
        }

        let mut nic = Self {
            base,
            mac: [0; 6],
            rx_ring: alloc::vec![RxDesc { addr: 0, length: 0, checksum: 0, status: 0, errors: 0, special: 0 }; RX_RING_LEN].into_boxed_slice(),
            tx_ring: alloc::vec![TxDesc { addr: 0, length: 0, cso: 0, cmd: 0, status: 0, css: 0, special: 0 }; TX_RING_LEN].into_boxed_slice(),
            rx_bufs: alloc::vec![0u8; RX_RING_LEN * BUF_SIZE].into_boxed_slice(),
            tx_bufs: alloc::vec![0u8; TX_RING_LEN * BUF_SIZE].into_boxed_slice(),
            rx_cur: 0,
            tx_cur: 0,
        };

        // Global reset, then mask all interrupt sources (the stack polls).
        let ctrl = nic.rd(CTRL);
        nic.wr(CTRL, ctrl | CTRL_RST);
        for _ in 0..10_000 {
            core::hint::spin_loop();
        }
        let _ = nic.rd(ICR);
        nic.wr(IMC, 0xffff_ffff);
        nic.wr(IMS, 0);
        let ctrl = nic.rd(CTRL);
        nic.wr(CTRL, (ctrl & !CTRL_RST) | CTRL_SLU);

        // MAC address from RAL/RAH, falling back to the EEPROM.
        let ral = nic.rd(RAL);
        let rah = nic.rd(RAH);
        let mut mac = [
            (ral & 0xff) as u8,
            ((ral >> 8) & 0xff) as u8,
            ((ral >> 16) & 0xff) as u8,
            ((ral >> 24) & 0xff) as u8,
            (rah & 0xff) as u8,
            ((rah >> 8) & 0xff) as u8,
        ];
        if mac == [0; 6] || mac == [0xff; 6] {
            let w0 = nic.read_eeprom(0);
            let w1 = nic.read_eeprom(1);
            let w2 = nic.read_eeprom(2);
            mac = [
                (w0 & 0xff) as u8,
                (w0 >> 8) as u8,
                (w1 & 0xff) as u8,
                (w1 >> 8) as u8,
                (w2 & 0xff) as u8,
                (w2 >> 8) as u8,
            ];
        }
        nic.mac = mac;
        nic.wr(RAL, u32::from_le_bytes([mac[0], mac[1], mac[2], mac[3]]));
        nic.wr(RAH, u32::from_le_bytes([mac[4], mac[5], 0, 0]) | (1 << 31));

        // Clear the multicast table array.
        for i in 0..128 {
            nic.wr(MTA + i * 4, 0);
        }

        // Receive ring.
        for i in 0..RX_RING_LEN {
            let ptr = unsafe { nic.rx_bufs.as_ptr().add(i * BUF_SIZE) };
            nic.rx_ring[i].addr = phys_of(ptr);
            nic.rx_ring[i].status = 0;
            nic.rx_ring[i].length = 0;
            nic.rx_ring[i].errors = 0;
        }
        let rx_phys = phys_of(nic.rx_ring.as_ptr() as *const u8);
        nic.wr(RDBAL, rx_phys as u32);
        nic.wr(RDBAH, (rx_phys >> 32) as u32);
        nic.wr(RDLEN, (RX_RING_LEN * core::mem::size_of::<RxDesc>()) as u32);
        nic.wr(RDH, 0);
        nic.wr(RDT, (RX_RING_LEN - 1) as u32);

        // Transmit ring: mark every descriptor done so they can be reused.
        for i in 0..TX_RING_LEN {
            let ptr = unsafe { nic.tx_bufs.as_ptr().add(i * BUF_SIZE) };
            nic.tx_ring[i].addr = phys_of(ptr);
            nic.tx_ring[i].status = TX_STATUS_DD;
            nic.tx_ring[i].cmd = 0;
            nic.tx_ring[i].length = 0;
        }
        let tx_phys = phys_of(nic.tx_ring.as_ptr() as *const u8);
        nic.wr(TDBAL, tx_phys as u32);
        nic.wr(TDBAH, (tx_phys >> 32) as u32);
        nic.wr(TDLEN, (TX_RING_LEN * core::mem::size_of::<TxDesc>()) as u32);
        nic.wr(TDH, 0);
        nic.wr(TDT, 0);

        fence(Ordering::SeqCst);
        nic.wr(
            RCTL,
            RCTL_EN | RCTL_SBP | RCTL_UPE | RCTL_MPE | RCTL_BAM | RCTL_SECRC,
        );
        // CT = 0x10 (16 * 64 = 1024 byte collision distance), COLD = 0x40.
        nic.wr(TCTL, TCTL_EN | TCTL_PSP | (0x10 << 4) | (0x40 << 12));
        fence(Ordering::SeqCst);
        Some(nic)
    }

    pub fn mac(&self) -> MacAddr {
        MacAddr(self.mac)
    }

    pub fn pci_id(&self) -> (u8, u8, u8) {
        // Diagnostics only.
        (0, 0, 0)
    }
}

impl NetDevice for E1000 {
    fn receive(&mut self, buf: &mut [u8]) -> Option<usize> {
        let idx = self.rx_cur;
        let status = unsafe { core::ptr::read_volatile(&self.rx_ring[idx].status) };
        if status & RX_STATUS_DD == 0 {
            return None;
        }
        fence(Ordering::SeqCst);
        let len = unsafe { core::ptr::read_volatile(&self.rx_ring[idx].length) } as usize;
        let errors = unsafe { core::ptr::read_volatile(&self.rx_ring[idx].errors) };
        let len = len.min(BUF_SIZE);
        if errors == 0 && len > 0 && len <= buf.len() {
            let start = idx * BUF_SIZE;
            buf[..len].copy_from_slice(&self.rx_bufs[start..start + len]);
        } else {
            // Drop damaged or oversized frames.
            unsafe {
                core::ptr::write_volatile(&mut self.rx_ring[idx].status, 0);
                core::ptr::write_volatile(&mut self.rx_ring[idx].length, 0);
                core::ptr::write_volatile(&mut self.rx_ring[idx].errors, 0);
            }
            self.rx_cur = (idx + 1) % RX_RING_LEN;
            self.wr(RDT, idx as u32);
            fence(Ordering::SeqCst);
            return Some(0);
        }
        unsafe {
            core::ptr::write_volatile(&mut self.rx_ring[idx].status, 0);
            core::ptr::write_volatile(&mut self.rx_ring[idx].length, 0);
            core::ptr::write_volatile(&mut self.rx_ring[idx].errors, 0);
        }
        self.rx_cur = (idx + 1) % RX_RING_LEN;
        self.wr(RDT, idx as u32);
        fence(Ordering::SeqCst);
        Some(len)
    }

    fn transmit(&mut self, frame: &[u8]) -> bool {
        if frame.is_empty() || frame.len() > 1518 {
            return false;
        }
        let idx = self.tx_cur;
        let status = unsafe { core::ptr::read_volatile(&self.tx_ring[idx].status) };
        if status & TX_STATUS_DD == 0 {
            return false;
        }
        let start = idx * BUF_SIZE;
        self.tx_bufs[start..start + frame.len()].copy_from_slice(frame);
        unsafe {
            let desc = &mut self.tx_ring[idx];
            core::ptr::write_volatile(&mut desc.length, frame.len() as u16);
            core::ptr::write_volatile(&mut desc.cso, 0);
            core::ptr::write_volatile(&mut desc.css, 0);
            core::ptr::write_volatile(&mut desc.special, 0);
            core::ptr::write_volatile(&mut desc.status, 0);
            core::ptr::write_volatile(
                &mut desc.cmd,
                TX_CMD_EOP | TX_CMD_IFCS | TX_CMD_RS,
            );
        }
        fence(Ordering::SeqCst);
        self.tx_cur = (idx + 1) % TX_RING_LEN;
        self.wr(TDT, self.tx_cur as u32);
        true
    }
}

pub fn probe_and_init() -> Option<E1000> {
    // Suppress unused warnings on the diagnostic register definition.
    let _ = STATUS;
    E1000::init()
}
