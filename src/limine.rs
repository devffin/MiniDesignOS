//! Minimal FFI bindings for the Limine boot protocol (base revision 6, v12.12).
//!
//! All pointers returned in responses are already HHDM-mapped virtual addresses.

const COMMON_MAGIC: u64 = 0xc7b1dd30df4c8b88;
const COMMON_MAGIC2: u64 = 0x0a82e883a194f07b;

const START_MARKER: [u64; 4] = [
    0xf6b8f4b39de7d1ae, 0xfab91a6940fcb9cf, 0x785c6ed015d3e316, 0x181e920a7852b9d9,
];
const END_MARKER: [u64; 2] = [0xadc0e0531bb10d03, 0x9572709f31764c62];

#[repr(C, align(8))]
struct Requests {
    start: [u64; 4],
    base_revision: [u64; 3],
    framebuffer: FramebufferRequest,
    memmap: MemmapRequest,
    hhdm: HhdmRequest,
    cmdline: CmdlineRequest,
    bootloader: BootloaderInfoRequest,
    firmware: FirmwareTypeRequest,
    end: [u64; 2],
}

#[repr(C)]
struct FramebufferRequest {
    id: [u64; 4],
    revision: u64,
    response: *mut FramebufferResponse,
}

#[repr(C)]
struct FramebufferResponse {
    revision: u64,
    count: u64,
    framebuffers: *mut *mut LimineFramebuffer,
}

#[repr(C)]
pub struct LimineFramebuffer {
    pub address: *mut u8,
    pub width: u64,
    pub height: u64,
    pub pitch: u64,
    pub bpp: u16,
    pub memory_model: u8,
    pub red_mask_size: u8,
    pub red_mask_shift: u8,
    pub green_mask_size: u8,
    pub green_mask_shift: u8,
    pub blue_mask_size: u8,
    pub blue_mask_shift: u8,
    pub unused: [u8; 7],
    pub edid_size: u64,
    pub edid: *mut u8,
}

#[repr(C)]
struct MemmapRequest {
    id: [u64; 4],
    revision: u64,
    response: *mut MemmapResponse,
}

#[repr(C)]
struct MemmapResponse {
    revision: u64,
    entry_count: u64,
    entries: *mut *mut MemmapEntry,
}

#[repr(C)]
pub struct MemmapEntry {
    pub base: u64,
    pub length: u64,
    pub entry_type: u64,
}

pub const MEMMAP_USABLE: u64 = 0;

#[repr(C)]
struct HhdmRequest {
    id: [u64; 4],
    revision: u64,
    response: *mut HhdmResponse,
}

#[repr(C)]
struct HhdmResponse {
    revision: u64,
    offset: u64,
}

#[repr(C)]
struct CmdlineRequest {
    id: [u64; 4],
    revision: u64,
    response: *mut CmdlineResponse,
}

#[repr(C)]
struct CmdlineResponse {
    revision: u64,
    cmdline: *const u8,
}

#[repr(C)]
struct BootloaderInfoRequest {
    id: [u64; 4],
    revision: u64,
    response: *mut BootloaderInfoResponse,
}

#[repr(C)]
struct BootloaderInfoResponse {
    revision: u64,
    name: *const u8,
    version: *const u8,
}

#[repr(C)]
struct FirmwareTypeRequest {
    id: [u64; 4],
    revision: u64,
    response: *mut FirmwareTypeResponse,
}

#[repr(C)]
struct FirmwareTypeResponse {
    revision: u64,
    firmware_type: u64,
}

#[used]
#[unsafe(link_section = ".limine_requests")]
static mut REQUESTS: Requests = Requests {
    start: START_MARKER,
    base_revision: [0xf9562b2d5c95a6c8, 0x6a7b384944536bdc, 6],
    framebuffer: FramebufferRequest {
        id: [COMMON_MAGIC, COMMON_MAGIC2, 0x9d5827dcd881dd75, 0xa3148604f6fab11b],
        revision: 0,
        response: core::ptr::null_mut(),
    },
    memmap: MemmapRequest {
        id: [COMMON_MAGIC, COMMON_MAGIC2, 0x67cf3d9d378a806f, 0xe304acdfc50c3c62],
        revision: 0,
        response: core::ptr::null_mut(),
    },
    hhdm: HhdmRequest {
        id: [COMMON_MAGIC, COMMON_MAGIC2, 0x48dcf1cb8ad2b852, 0x63984e959a98244b],
        revision: 0,
        response: core::ptr::null_mut(),
    },
    cmdline: CmdlineRequest {
        id: [COMMON_MAGIC, COMMON_MAGIC2, 0x4b161536e598651e, 0xb390ad4a2f1f303a],
        revision: 0,
        response: core::ptr::null_mut(),
    },
    bootloader: BootloaderInfoRequest {
        id: [COMMON_MAGIC, COMMON_MAGIC2, 0xf55038d8e2a1202f, 0x279426fcf5f59740],
        revision: 0,
        response: core::ptr::null_mut(),
    },
    firmware: FirmwareTypeRequest {
        id: [COMMON_MAGIC, COMMON_MAGIC2, 0x8c2f75d90bef28a8, 0x7045a4688eac00c3],
        revision: 0,
        response: core::ptr::null_mut(),
    },
    end: END_MARKER,
};

unsafe fn cstr(ptr: *const u8) -> &'static str {
    if ptr.is_null() {
        return "";
    }
    let mut len = 0;
    while *ptr.add(len) != 0 && len < 256 {
        len += 1;
    }
    core::str::from_utf8_unchecked(core::slice::from_raw_parts(ptr, len))
}

pub fn check_base_revision() -> bool {
    unsafe { (*core::ptr::addr_of!(REQUESTS)).base_revision[2] == 0 }
}

pub fn framebuffer() -> &'static LimineFramebuffer {
    unsafe {
        let resp = (*core::ptr::addr_of!(REQUESTS)).framebuffer.response;
        assert!(!resp.is_null(), "Limine framebuffer response missing");
        assert!((*resp).count > 0, "No framebuffer provided");
        &*(*(*resp).framebuffers).add(0)
    }
}

pub fn memmap_entries() -> &'static [&'static MemmapEntry] {
    unsafe {
        let resp = (*core::ptr::addr_of!(REQUESTS)).memmap.response;
        assert!(!resp.is_null(), "Limine memmap response missing");
        core::slice::from_raw_parts((*resp).entries as *const &'static MemmapEntry, (*resp).entry_count as usize)
    }
}

pub fn hhdm_offset() -> u64 {
    unsafe {
        let resp = (*core::ptr::addr_of!(REQUESTS)).hhdm.response;
        assert!(!resp.is_null(), "Limine HHDM response missing");
        (*resp).offset
    }
}

pub fn cmdline() -> &'static str {
    unsafe {
        let resp = (*core::ptr::addr_of!(REQUESTS)).cmdline.response;
        if resp.is_null() { "" } else { cstr((*resp).cmdline) }
    }
}

pub fn bootloader_name() -> &'static str {
    unsafe {
        let resp = (*core::ptr::addr_of!(REQUESTS)).bootloader.response;
        if resp.is_null() { "Limine" } else { cstr((*resp).name) }
    }
}

pub fn firmware_name() -> &'static str {
    unsafe {
        let resp = (*core::ptr::addr_of!(REQUESTS)).firmware.response;
        if resp.is_null() {
            "Inconnu"
        } else {
            match (*resp).firmware_type {
                0 => "BIOS",
                1 => "UEFI 32",
                2 => "UEFI 64",
                _ => "Inconnu",
            }
        }
    }
}
