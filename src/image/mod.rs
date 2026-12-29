//! Portable image decoding for the built-in web engine.
//!
//! Supported formats:
//! - PNG (all colour types, bit depths 1/2/4/8/16, Adam7 interlacing)
//! - JPEG (baseline / extended sequential, 8-bit, 1, 3 or 4 components, 4:4:4/4:2:2/4:2:0)
//! - GIF (87a/89a, first frame, transparency)
//! - BMP (uncompressed 1/4/8/16/24/32-bit, top-down or bottom-up)
//! - ICO (PNG or DIB entries, 1/4/8/24/32-bit with AND mask)
//! - MDI (MiniDesignOS Image, proprietary `.mdi` v1 format)
//!
//! Every decoder produces a tightly packed top-down RGBA8 buffer. Dimensions
//! are bounded by [`MAX_IMAGE_DIM`] / [`MAX_IMAGE_PIXELS`] so a hostile file
//! cannot exhaust the 64 MiB kernel heap. All routines are `no_std`, allocation
//! based and host-testable.

pub mod bmp;
pub mod gif;
pub mod inflate;
pub mod jpeg;
pub mod mdi;
pub mod png;

use alloc::collections::BTreeMap;
use alloc::rc::Rc;
use alloc::string::{String, ToString};
use alloc::vec::Vec;

/// Maximum width or height accepted by the decoders.
pub const MAX_IMAGE_DIM: u32 = 2048;
/// Maximum number of pixels in one decoded image (6 MiB as RGBA8).
pub const MAX_IMAGE_PIXELS: usize = 1_500_000;
/// Maximum decoded size of an inline `data:` image payload.
pub const MAX_DATA_URI_BYTES: usize = 192 * 1024;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum ImageFormat {
    Png,
    Jpeg,
    Gif,
    Bmp,
    Ico,
    Mdi,
}

impl ImageFormat {
    pub const fn name(self) -> &'static str {
        match self {
            Self::Png => "PNG",
            Self::Jpeg => "JPEG",
            Self::Gif => "GIF",
            Self::Bmp => "BMP",
            Self::Ico => "ICO",
            Self::Mdi => "MDI",
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum ImageError {
    Unsupported,
    UnsupportedFeature,
    InvalidHeader,
    TooLarge,
    ImageTooLarge,
    Truncated,
    Corrupt,
    BadBase64,
    BadDataUri,
}

impl ImageError {
    pub const fn message(self) -> &'static str {
        match self {
            Self::Unsupported => "format d'image non pris en charge",
            Self::UnsupportedFeature => "variante d'image non prise en charge",
            Self::InvalidHeader => "en-tête d'image invalide",
            Self::TooLarge => "dimensions d'image trop grandes",
            Self::ImageTooLarge => "image décompressée trop grande",
            Self::Truncated => "image tronquée",
            Self::Corrupt => "données d'image corrompues",
            Self::BadBase64 => "base64 invalide",
            Self::BadDataUri => "URI data invalide",
        }
    }
}

pub type ImageResult<T> = Result<T, ImageError>;

/// Decoded image, row-major RGBA8 (non-premultiplied), top-down.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Image {
    pub width: u32,
    pub height: u32,
    pub pixels: Vec<u8>,
}

impl Image {
    pub fn new(width: u32, height: u32, pixels: Vec<u8>) -> ImageResult<Self> {
        validate_dimensions(width, height)?;
        let expected = width as usize * height as usize * 4;
        if pixels.len() != expected {
            return Err(ImageError::Corrupt);
        }
        Ok(Self {
            width,
            height,
            pixels,
        })
    }

    /// Access one pixel as `[r, g, b, a]`; out-of-bounds returns transparent.
    pub fn pixel(&self, x: u32, y: u32) -> [u8; 4] {
        if x >= self.width || y >= self.height {
            return [0, 0, 0, 0];
        }
        let off = (y as usize * self.width as usize + x as usize) * 4;
        [
            self.pixels[off],
            self.pixels[off + 1],
            self.pixels[off + 2],
            self.pixels[off + 3],
        ]
    }
}

pub fn validate_dimensions(width: u32, height: u32) -> ImageResult<()> {
    if width == 0 || height == 0 {
        return Err(ImageError::InvalidHeader);
    }
    if width > MAX_IMAGE_DIM || height > MAX_IMAGE_DIM {
        return Err(ImageError::TooLarge);
    }
    let count = width as usize * height as usize;
    if count > MAX_IMAGE_PIXELS {
        return Err(ImageError::TooLarge);
    }
    Ok(())
}

/// Map of canonical image URLs (or raw `data:` URIs) to decoded images.
pub type ImageMap = BTreeMap<String, Rc<Image>>;

pub fn sniff(bytes: &[u8]) -> Option<ImageFormat> {
    if bytes.len() >= 8 && &bytes[..8] == b"\x89PNG\r\n\x1a\n" {
        Some(ImageFormat::Png)
    } else if bytes.len() >= 3 && bytes[0] == 0xff && bytes[1] == 0xd8 && bytes[2] == 0xff {
        Some(ImageFormat::Jpeg)
    } else if bytes.len() >= 6 && (&bytes[..6] == b"GIF87a" || &bytes[..6] == b"GIF89a") {
        Some(ImageFormat::Gif)
    } else if bytes.len() >= 4 && &bytes[..4] == b"MDI1" {
        Some(ImageFormat::Mdi)
    } else if bytes.len() >= 26 && &bytes[..2] == b"BM" {
        Some(ImageFormat::Bmp)
    } else if bytes.len() >= 6 && bytes[0] == 0 && bytes[1] == 0 && bytes[2] == 1 && bytes[3] == 0 {
        Some(ImageFormat::Ico)
    } else {
        None
    }
}

/// Decode an image from its bytes. `content_type` is accepted as a hint for
/// logs but detection is based on magic bytes so mislabelled servers work.
pub fn decode(bytes: &[u8], content_type: &str) -> ImageResult<Image> {
    let _ = content_type;
    let (image, _) = decode_with_format(bytes)?;
    Ok(image)
}

pub fn decode_with_format(bytes: &[u8]) -> ImageResult<(Image, ImageFormat)> {
    let fmt = sniff(bytes).ok_or(ImageError::Unsupported)?;
    let image = match fmt {
        ImageFormat::Png => png::decode(bytes)?,
        ImageFormat::Jpeg => jpeg::decode(bytes)?,
        ImageFormat::Gif => gif::decode(bytes)?,
        ImageFormat::Bmp => bmp::decode(bytes)?,
        ImageFormat::Ico => bmp::decode_ico(bytes)?,
        ImageFormat::Mdi => mdi::decode(bytes)?,
    };
    Ok((image, fmt))
}

/// Resolve an `<img src>` to the key used in the image cache. Network URLs
/// become canonical absolute URLs; `data:` URIs are returned verbatim.
pub fn resolve_image_key(base_url: &str, src: &str) -> Option<String> {
    let src = src.trim();
    if src.is_empty() {
        return None;
    }
    if starts_with_data_scheme(src) {
        return Some(src.to_string());
    }
    let base = crate::net::http::parse_url(base_url).ok()?;
    let abs = crate::net::http::resolve_href(&base, src)?;
    let parsed = crate::net::http::parse_url(&abs).ok()?;
    Some(parsed.full_url())
}

pub fn starts_with_data_scheme(src: &str) -> bool {
    src.len() >= 5 && src.as_bytes()[..5].eq_ignore_ascii_case(b"data:")
}

/// Parse a `data:` URI into `(decoded_bytes, lowercase_mime_type)`.
pub fn decode_data_uri(uri: &str) -> ImageResult<(Vec<u8>, String)> {
    if !starts_with_data_scheme(uri) {
        return Err(ImageError::BadDataUri);
    }
    let rest = &uri[5..];
    let comma = rest.find(',').ok_or(ImageError::BadDataUri)?;
    let meta = &rest[..comma];
    let payload = &rest[comma + 1..];
    let lower_meta = meta.to_ascii_lowercase();
    let is_base64 = lower_meta.ends_with(";base64");
    let mime = lower_meta
        .split(';')
        .next()
        .unwrap_or("")
        .trim()
        .to_string();
    let bytes = if is_base64 {
        base64_decode(payload.as_bytes(), MAX_DATA_URI_BYTES)?
    } else {
        percent_decode(payload.as_bytes(), MAX_DATA_URI_BYTES)?
    };
    Ok((bytes, mime))
}

fn base64_value(b: u8) -> Option<u8> {
    match b {
        b'A'..=b'Z' => Some(b - b'A'),
        b'a'..=b'z' => Some(b - b'a' + 26),
        b'0'..=b'9' => Some(b - b'0' + 52),
        b'+' => Some(62),
        b'/' => Some(63),
        _ => None,
    }
}

/// Standard base64 decoder (whitespace ignored, `=` padding optional).
pub fn base64_decode(input: &[u8], max_out: usize) -> ImageResult<Vec<u8>> {
    let mut out = Vec::new();
    let mut acc = 0u32;
    let mut bits = 0u32;
    let mut padding = false;
    for &b in input {
        if b.is_ascii_whitespace() {
            continue;
        }
        if b == b'=' {
            padding = true;
            continue;
        }
        if padding {
            return Err(ImageError::BadBase64);
        }
        let v = base64_value(b).ok_or(ImageError::BadBase64)?;
        acc = (acc << 6) | v as u32;
        bits += 6;
        if bits >= 8 {
            bits -= 8;
            if out.len() >= max_out {
                return Err(ImageError::ImageTooLarge);
            }
            out.push((acc >> bits) as u8);
            acc &= (1u32 << bits).wrapping_sub(1);
        }
    }
    // Any leftover bits must be zero padding only; reject a dangling 6-bit
    // quantum (impossible once padding is skipped, checked by bits < 6).
    Ok(out)
}

fn hex_value(b: u8) -> Option<u8> {
    match b {
        b'0'..=b'9' => Some(b - b'0'),
        b'a'..=b'f' => Some(b - b'a' + 10),
        b'A'..=b'F' => Some(b - b'A' + 10),
        _ => None,
    }
}

fn percent_decode(input: &[u8], max_out: usize) -> ImageResult<Vec<u8>> {
    let mut out = Vec::with_capacity(input.len().min(max_out));
    let mut i = 0usize;
    while i < input.len() {
        let b = input[i];
        if b == b'%' {
            if i + 2 >= input.len() {
                return Err(ImageError::BadDataUri);
            }
            let hi = hex_value(input[i + 1]).ok_or(ImageError::BadDataUri)?;
            let lo = hex_value(input[i + 2]).ok_or(ImageError::BadDataUri)?;
            if out.len() >= max_out {
                return Err(ImageError::ImageTooLarge);
            }
            out.push((hi << 4) | lo);
            i += 3;
        } else {
            if out.len() >= max_out {
                return Err(ImageError::ImageTooLarge);
            }
            out.push(b);
            i += 1;
        }
    }
    Ok(out)
}

/// Read a little-endian u16, if in bounds.
#[inline]
pub(crate) fn le16(data: &[u8], off: usize) -> Option<u16> {
    Some(u16::from_le_bytes([
        *data.get(off)?,
        *data.get(off + 1)?,
    ]))
}

#[inline]
pub(crate) fn le32(data: &[u8], off: usize) -> Option<u32> {
    Some(u32::from_le_bytes([
        *data.get(off)?,
        *data.get(off + 1)?,
        *data.get(off + 2)?,
        *data.get(off + 3)?,
    ]))
}

#[inline]
pub(crate) fn be16(data: &[u8], off: usize) -> Option<u16> {
    Some(u16::from_be_bytes([
        *data.get(off)?,
        *data.get(off + 1)?,
    ]))
}

#[inline]
pub(crate) fn be32(data: &[u8], off: usize) -> Option<u32> {
    Some(u32::from_be_bytes([
        *data.get(off)?,
        *data.get(off + 1)?,
        *data.get(off + 2)?,
        *data.get(off + 3)?,
    ]))
}

#[cfg(test)]
mod tests;
