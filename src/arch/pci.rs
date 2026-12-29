//! Minimal PCI configuration-space access (legacy 0xCF8/0xCFC mechanism).

use super::port::{inl, outl};

const CONFIG_ADDR: u16 = 0xcf8;
const CONFIG_DATA: u16 = 0xcfc;

/// Intel e1000 family IDs (82540EM is what QEMU's `e1000` model exposes).
pub const E1000_IDS: [u16; 4] = [0x100e, 0x100f, 0x10d3, 0x10ea];

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct PciDevice {
    pub bus: u8,
    pub device: u8,
    pub func: u8,
    pub vendor: u16,
    pub device_id: u16,
    pub class: u8,
    pub subclass: u8,
    pub bar0: u64,
}

fn address(bus: u8, dev: u8, func: u8, offset: u8) -> u32 {
    0x8000_0000
        | ((bus as u32) << 16)
        | ((dev as u32) << 11)
        | ((func as u32) << 8)
        | ((offset as u32) & 0xfc)
}

pub fn read32(bus: u8, dev: u8, func: u8, offset: u8) -> u32 {
    unsafe {
        outl(CONFIG_ADDR, address(bus, dev, func, offset));
        inl(CONFIG_DATA)
    }
}

pub fn write32(bus: u8, dev: u8, func: u8, offset: u8, value: u32) {
    unsafe {
        outl(CONFIG_ADDR, address(bus, dev, func, offset));
        outl(CONFIG_DATA, value);
    }
}

pub fn read16(bus: u8, dev: u8, func: u8, offset: u8) -> u16 {
    let word = read32(bus, dev, func, offset & 0xfc);
    let shift = ((offset & 2) * 8) as u32;
    (word >> shift) as u16
}

pub fn read8(bus: u8, dev: u8, func: u8, offset: u8) -> u8 {
    let word = read32(bus, dev, func, offset & 0xfc);
    let shift = ((offset & 3) * 8) as u32;
    (word >> shift) as u8
}

/// Enable memory-space decoding and bus mastering for a PCI function.
pub fn enable_device(bus: u8, dev: u8, func: u8) {
    let cmd = read32(bus, dev, func, 0x04);
    let cmd = (cmd & 0xffff_0000) | 0x0006; // memory space + bus master
    write32(bus, dev, func, 0x04, cmd);
}

/// Scan the PCI bus and return the first device whose vendor/device ID is in
/// `ids`. BAR0 is decoded as a 32-bit MMIO base when it is a memory BAR.
pub fn find_device(ids: &[u16]) -> Option<PciDevice> {
    for bus in 0u16..=255 {
        for dev in 0u8..32 {
            // Fast probe: single-function devices report 0xffff when absent.
            let vendor = read32(bus as u8, dev, 0, 0x00);
            if vendor == 0xffff_ffff {
                continue;
            }
            let header = read32(bus as u8, dev, 0, 0x0c);
            let multifunction = header >> 16 & 0x80 != 0;
            let funcs = if multifunction { 8 } else { 1 };
            for func in 0u8..funcs {
                let id = read32(bus as u8, dev, func, 0x00);
                let ven = (id & 0xffff) as u16;
                let did = (id >> 16) as u16;
                if ven == 0x8086 && ids.contains(&did) {
                    let class_reg = read32(bus as u8, dev, func, 0x08);
                    let bar0_raw = read32(bus as u8, dev, func, 0x10);
                    let bar0 = if bar0_raw & 1 != 0 {
                        0
                    } else {
                        (bar0_raw & !0xf) as u64
                    };
                    return Some(PciDevice {
                        bus: bus as u8,
                        device: dev,
                        func,
                        vendor: ven,
                        device_id: did,
                        class: (class_reg >> 24) as u8,
                        subclass: (class_reg >> 16) as u8,
                        bar0,
                    });
                }
            }
        }
    }
    None
}
