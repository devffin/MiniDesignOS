use super::*;
use alloc::vec;

fn asset(name: &str) -> &'static [u8] {
    match name {
        "logo.png" => include_bytes!("../../examples/nettest/assets/logo.png"),
        "photo.jpg" => include_bytes!("../../examples/nettest/assets/photo.jpg"),
        "anim.gif" => include_bytes!("../../examples/nettest/assets/anim.gif"),
        "icon.bmp" => include_bytes!("../../examples/nettest/assets/icon.bmp"),
        "favicon.ico" => include_bytes!("../../examples/nettest/assets/favicon.ico"),
        "badge.mdi" => include_bytes!("../../examples/nettest/assets/badge.mdi"),
        "rgba.png" => include_bytes!("testdata/rgba.png"),
        "gray.png" => include_bytes!("testdata/gray.png"),
        "indexed.png" => include_bytes!("testdata/indexed.png"),
        "color.jpg" => include_bytes!("testdata/color.jpg"),
        "gray.jpg" => include_bytes!("testdata/gray.jpg"),
        "color444.jpg" => include_bytes!("testdata/color444.jpg"),
        "color422.jpg" => include_bytes!("testdata/color422.jpg"),
        "interlaced.png" => include_bytes!("testdata/interlaced.png"),
        "rgba16.png" => include_bytes!("testdata/rgba16.png"),
        "gray1.png" => include_bytes!("testdata/gray1.png"),
        "pal4.png" => include_bytes!("testdata/pal4.png"),
        "filters.png" => include_bytes!("testdata/filters.png"),
        "first.gif" => include_bytes!("testdata/first.gif"),
        "rgb24.bmp" => include_bytes!("testdata/rgb24.bmp"),
        "rgba32.bmp" => include_bytes!("testdata/rgba32.bmp"),
        "indexed8.bmp" => include_bytes!("testdata/indexed8.bmp"),
        "app.ico" => include_bytes!("testdata/app.ico"),
        "rgba.mdi" => include_bytes!("testdata/rgba.mdi"),
        "rgb.mdi" => include_bytes!("testdata/rgb.mdi"),
        "indexed.mdi" => include_bytes!("testdata/indexed.mdi"),
        "inline.png" => include_bytes!("testdata/inline.png"),
        _ => panic!("unknown test asset"),
    }
}

#[test]
fn demo_assets_decode_with_expected_sizes() {
    let logo = decode(asset("logo.png"), "image/png").unwrap();
    assert_eq!((logo.width, logo.height), (96, 96));
    // Corner pixel is transparent, inner tile is coral.
    assert_eq!(logo.pixel(0, 0)[3], 0);
    let tile = logo.pixel(12, 48);
    assert_eq!(&tile[..3], &[188, 69, 41]);

    let photo = decode(asset("photo.jpg"), "image/jpeg").unwrap();
    assert_eq!((photo.width, photo.height), (320, 180));
    // Frame border is dark; centre region has plausible colour variation.
    let a = photo.pixel(160, 90);
    let b = photo.pixel(240, 40);
    assert_eq!(a[3], 255);
    assert_ne!(a, b);

    let gif = decode(asset("anim.gif"), "image/gif").unwrap();
    assert_eq!((gif.width, gif.height), (72, 72));
    assert_eq!(gif.pixel(0, 0)[3], 0, "transparent GIF corner");
    assert_eq!(&gif.pixel(36, 36)[..3], &[188, 69, 41][..3]);
    assert_eq!(&gif.pixel(36, 47)[..3], &[240, 160, 126][..3]);

    let bmp = decode(asset("icon.bmp"), "image/bmp").unwrap();
    assert_eq!((bmp.width, bmp.height), (48, 48));
    assert_eq!(&bmp.pixel(24, 24)[..3], &[255, 247, 234]);

    let ico = decode(asset("favicon.ico"), "image/x-icon").unwrap();
    assert_eq!((ico.width, ico.height), (32, 32));
    assert_eq!(ico.pixel(0, 0)[3], 0, "rounded icon corner alpha");
    assert_eq!(&ico.pixel(16, 16)[..3], &[255, 247, 234]);

    let mdi = decode(asset("badge.mdi"), "image/mdi").unwrap();
    assert_eq!((mdi.width, mdi.height), (160, 48));
    assert_eq!(mdi.pixel(0, 0)[3], 0);
    assert_eq!(&mdi.pixel(4, 24)[..3], &[188, 69, 41]);
}

#[test]
fn png_variants_decode() {
    let rgba = decode(asset("rgba.png"), "image/png").unwrap();
    assert_eq!((rgba.width, rgba.height), (16, 16));
    assert_eq!(rgba.pixel(3, 2), [48, 32, 40, 64]);
    assert_eq!(rgba.pixel(1, 1), [16, 16, 16, 255]);

    let gray = decode(asset("gray.png"), "image/png").unwrap();
    assert_eq!((gray.width, gray.height), (12, 10));
    assert_eq!(gray.pixel(3, 2), [3 * 17 + 2 * 23, 3 * 17 + 2 * 23, 3 * 17 + 2 * 23, 255]);

    let indexed = decode(asset("indexed.png"), "image/png").unwrap();
    assert_eq!((indexed.width, indexed.height), (10, 8));
    // Palette 0 is opaque red; palette 1 is green opaque.
    assert_eq!(indexed.pixel(0, 0), [255, 0, 0, 255]);
    assert_eq!(indexed.pixel(1, 0), [0, 255, 0, 255]);
    // Palette 3 is white with alpha 0 via tRNS; palette 4 has alpha 128.
    assert_eq!(indexed.pixel(3, 0), [255, 255, 255, 0]);
    assert_eq!(indexed.pixel(4, 0), [20, 20, 20, 128]);
}

#[test]
fn png_interlace_depths_and_filters() {
    let inter = decode(asset("interlaced.png"), "image/png").unwrap();
    assert_eq!((inter.width, inter.height), (11, 9));
    for y in 0..9u32 {
        for x in 0..11u32 {
            assert_eq!(
                inter.pixel(x, y),
                [(x * 20) as u8, (y * 25) as u8, ((x + y) * 10) as u8, 255],
                "adam7 pixel ({x},{y})"
            );
        }
    }

    let rgba16 = decode(asset("rgba16.png"), "image/png").unwrap();
    assert_eq!((rgba16.width, rgba16.height), (5, 4));
    assert_eq!(
        rgba16.pixel(2, 1),
        [
            ((2 * 4000 + 500) >> 8) as u8,
            ((4000 + 200) >> 8) as u8,
            ((1600 + 900) >> 8) as u8,
            ((0x1234 + 0x2222) >> 8) as u8,
        ]
    );

    let gray1 = decode(asset("gray1.png"), "image/png").unwrap();
    assert_eq!((gray1.width, gray1.height), (13, 7));
    assert_eq!(gray1.pixel(0, 0), [0, 0, 0, 255]);
    assert_eq!(gray1.pixel(1, 0), [255, 255, 255, 255]);
    assert_eq!(gray1.pixel(1, 1), [0, 0, 0, 255]);

    let pal4 = decode(asset("pal4.png"), "image/png").unwrap();
    assert_eq!((pal4.width, pal4.height), (10, 5));
    assert_eq!(pal4.pixel(0, 0), [255, 0, 0, 255]);
    assert_eq!(pal4.pixel(1, 0), [0, 255, 0, 128]);
    assert_eq!(pal4.pixel(2, 0), [0, 0, 255, 0]);
    assert_eq!(pal4.pixel(3, 0), [255, 255, 0, 64]);
    assert_eq!(pal4.pixel(4, 0), [128, 128, 128, 200]);

    let filters = decode(asset("filters.png"), "image/png").unwrap();
    assert_eq!((filters.width, filters.height), (12, 6));
    for (x, y) in [(0u32, 0u32), (5, 3), (11, 5), (7, 2)] {
        assert_eq!(
            filters.pixel(x, y),
            [
                ((x * 17 + y * 9) & 255) as u8,
                ((x * 5 + y * 31) & 255) as u8,
                ((x * 11 + y * 7) & 255) as u8,
                255
            ],
            "filtered pixel ({x},{y})"
        );
    }
}

#[test]
fn jpeg_colour_and_grayscale_decode() {
    let color = decode(asset("color.jpg"), "image/jpeg").unwrap();
    assert_eq!((color.width, color.height), (32, 24));
    // Smooth gradient: check a couple of pixels against loose tolerances.
    let p = color.pixel(16, 12);
    assert!((p[0] as i32 - 128).abs() < 24, "r={}", p[0]);
    assert!((p[1] as i32 - 120).abs() < 24, "g={}", p[1]);
    assert!((p[2] as i32 - 140).abs() < 30, "b={}", p[2]);
    assert_eq!(p[3], 255);

    let gray = decode(asset("gray.jpg"), "image/jpeg").unwrap();
    assert_eq!((gray.width, gray.height), (16, 16));
    let dark = gray.pixel(1, 1); // 16 on the checker gradient
    let light = gray.pixel(14, 0); // 224 on the checker gradient
    assert!(dark[0] < 50, "dark={dark:?}");
    assert_eq!(dark[0], dark[1]);
    assert_eq!(dark[1], dark[2]);
    assert!(light[0] > 190, "light={light:?}");

    // 4:4:4 and 4:2:2 chroma subsampling variants decode correctly.
    for name in ["color444.jpg", "color422.jpg"] {
        let img = decode(asset(name), "image/jpeg").unwrap();
        assert_eq!((img.width, img.height), (24, 16), "{name}");
        let p = img.pixel(12, 8);
        assert!((p[0] as i32 - 120).abs() < 24, "{name} r={}", p[0]);
        assert!((p[1] as i32 - 120).abs() < 24, "{name} g={}", p[1]);
        assert!((p[2] as i32 - 120).abs() < 28, "{name} b={}", p[2]);
        assert_eq!(p[3], 255);
    }
}

#[test]
fn gif_first_frame_and_transparency() {
    let gif = decode(asset("first.gif"), "image/gif").unwrap();
    assert_eq!((gif.width, gif.height), (8, 8));
    assert_eq!(gif.pixel(0, 0)[3], 0);
    assert_eq!(gif.pixel(3, 3), [255, 255, 255, 255]);
    assert_eq!(gif.pixel(2, 2), [188, 69, 41, 255]);
}

#[test]
fn bmp_variants_decode() {
    let b24 = decode(asset("rgb24.bmp"), "image/bmp").unwrap();
    assert_eq!((b24.width, b24.height), (10, 6));
    // Bottom-up file rows must be flipped into top-down RGBA output.
    assert_eq!(b24.pixel(0, 0), [0, 0, 0, 255]);
    assert_eq!(b24.pixel(0, 5), [0, 200, 0, 255]);
    assert_eq!(b24.pixel(4, 2), [100, 80, (4 * 2 * 9) as u8, 255]);

    let b32 = decode(asset("rgba32.bmp"), "image/bmp").unwrap();
    assert_eq!((b32.width, b32.height), (8, 8));
    // Alpha byte is present and preserved for 32-bit BI_RGB.
    assert_eq!(b32.pixel(0, 0), [0, 0, 120, 0]);
    assert_eq!(b32.pixel(1, 0), [30, 0, 120, 255]);
    assert_eq!(b32.pixel(7, 7), [210, 210, 120, 255]);
    assert_eq!(b32.pixel(7, 5), [210, 150, 120, 0]);

    let b8 = decode(asset("indexed8.bmp"), "image/bmp").unwrap();
    assert_eq!((b8.width, b8.height), (10, 10));
    assert_eq!(b8.pixel(0, 0), [0, 0, 0, 255]);
    assert_eq!(b8.pixel(5, 5), [20, 150, 255, 255]);
    assert_eq!(b8.pixel(9, 9), [255, 100, 20, 255]);
}

fn make_dib_ico() -> Vec<u8> {
    // 4x4 32-bit DIB icon: top-left opaque red, top-right transparent via AND
    // mask, bottom rows opaque blue. DIB height is doubled (XOR + AND).
    let w = 4usize;
    let h = 4usize;
    let mut xor = vec![0u8; 16 * h]; // 4 pixels * 4 bytes, already 4-byte aligned
    // DIB rows are stored bottom-up: file row `r` is image row `h - 1 - r`.
    for file_row in 0..h {
        let y = h - 1 - file_row;
        for x in 0..w {
            let o = (file_row * 16) + x * 4;
            let (r, g, b, a) = if y == 0 && x < 2 {
                (255, 0, 0, 0)
            } else if y == 0 {
                (0, 0, 0, 0)
            } else {
                (0, 0, 255, 0)
            };
            xor[o] = b;
            xor[o + 1] = g;
            xor[o + 2] = r;
            xor[o + 3] = a;
        }
    }
    let mask_stride = 4usize;
    let mut mask = vec![0u8; mask_stride * h];
    // Top row (stored last in bottom-up DIB): bits 2 and 3 transparent.
    mask[(h - 1) * mask_stride] = 0b0011_0000;
    let dib_size = 40usize;
    let mut dib = Vec::new();
    dib.extend_from_slice(&(dib_size as u32).to_le_bytes());
    dib.extend_from_slice(&(w as i32).to_le_bytes());
    dib.extend_from_slice(&((h * 2) as i32).to_le_bytes());
    dib.extend_from_slice(&1u16.to_le_bytes());
    dib.extend_from_slice(&32u16.to_le_bytes());
    dib.extend_from_slice(&0u32.to_le_bytes()); // BI_RGB
    dib.extend_from_slice(&((xor.len() + mask.len()) as u32).to_le_bytes());
    dib.extend_from_slice(&[0u8; 16]); // resolution, colours
    // Make alpha bytes zero so the AND mask path is exercised.
    for px in xor.chunks_exact_mut(4) {
        px[3] = 0;
    }
    dib.extend_from_slice(&xor);
    dib.extend_from_slice(&mask);
    let mut ico = Vec::new();
    ico.extend_from_slice(&0u16.to_le_bytes());
    ico.extend_from_slice(&1u16.to_le_bytes());
    ico.extend_from_slice(&1u16.to_le_bytes());
    ico.push(w as u8);
    ico.push(h as u8);
    ico.push(0);
    ico.push(0);
    ico.extend_from_slice(&1u16.to_le_bytes());
    ico.extend_from_slice(&32u16.to_le_bytes());
    ico.extend_from_slice(&(dib.len() as u32).to_le_bytes());
    ico.extend_from_slice(&22u32.to_le_bytes());
    ico.extend_from_slice(&dib);
    ico
}

#[test]
fn ico_png_and_dib_entries_decode() {
    let png_ico = decode(asset("app.ico"), "image/x-icon").unwrap();
    assert_eq!((png_ico.width, png_ico.height), (32, 32));
    assert_eq!(png_ico.pixel(0, 0)[3], 0);
    assert_eq!(&png_ico.pixel(16, 16)[..3], &[255, 247, 234]);

    let dib = make_dib_ico();
    let img = decode(&dib, "image/x-icon").unwrap();
    assert_eq!((img.width, img.height), (4, 4));
    assert_eq!(img.pixel(0, 0), [255, 0, 0, 255]);
    assert_eq!(img.pixel(2, 0)[3], 0, "AND mask clears top-right pixel");
    assert_eq!(img.pixel(0, 3), [0, 0, 255, 255]);
}

#[test]
fn mdi_variants_and_roundtrip() {
    let rgba = decode(asset("rgba.mdi"), "image/mdi").unwrap();
    assert_eq!((rgba.width, rgba.height), (8, 6));
    assert_eq!(rgba.pixel(2, 1), [64, 40, 200, 255]);
    assert_eq!(rgba.pixel(0, 0), [0, 0, 200, 100]);

    let rgb = decode(asset("rgb.mdi"), "image/mdi").unwrap();
    assert_eq!(rgb.pixel(2, 1), [64, 40, 200, 255]);
    assert_eq!(rgb.pixel(0, 0), [0, 0, 200, 255]);

    let indexed = decode(asset("indexed.mdi"), "image/mdi").unwrap();
    assert_eq!(indexed.pixel(2, 1), [64, 40, 200, 255]);

    let src = Image::new(
        3,
        2,
        vec![
            255, 0, 0, 255, 0, 255, 0, 128, 0, 0, 255, 0, 10, 20, 30, 255, 255, 0, 0, 255,
            10, 20, 30, 255,
        ],
    )
    .unwrap();
    for fmt in [mdi::MdiFormat::Rgb24, mdi::MdiFormat::Rgba32, mdi::MdiFormat::Indexed8] {
        let bytes = mdi::encode(&src, fmt).unwrap();
        let back = decode(&bytes, "image/mdi").unwrap();
        assert_eq!((back.width, back.height), (3, 2));
        if fmt == mdi::MdiFormat::Rgba32 {
            assert_eq!(back.pixels, src.pixels);
        } else {
            assert_eq!(back.pixel(0, 0), [255, 0, 0, 255]);
            assert_eq!(back.pixel(2, 1), [10, 20, 30, 255]);
        }
    }
    // Truncate / corrupt header rejection.
    let good = mdi::encode(&src, mdi::MdiFormat::Rgba32).unwrap();
    assert_eq!(mdi::decode(&good[..10]), Err(ImageError::Truncated));
    let mut bad = good.clone();
    bad[0] = b'X';
    assert_eq!(mdi::decode(&bad), Err(ImageError::InvalidHeader));
    assert_eq!(decode(&bad, "image/mdi"), Err(ImageError::Unsupported));
    let mut bad_len = good.clone();
    bad_len[12] ^= 0x40;
    assert_eq!(mdi::decode(&bad_len), Err(ImageError::InvalidHeader));
    let mut bad_version = good.clone();
    bad_version[4] = 9;
    assert_eq!(mdi::decode(&bad_version), Err(ImageError::UnsupportedFeature));
    let mut bad_format = good.clone();
    bad_format[5] = 7;
    assert_eq!(mdi::decode(&bad_format), Err(ImageError::UnsupportedFeature));
}

#[test]
fn rejects_unsupported_and_truncated_data() {
    assert_eq!(decode(b"", ""), Err(ImageError::Unsupported));
    assert_eq!(decode(b"GIF89a", "image/gif"), Err(ImageError::InvalidHeader));
    assert_eq!(sniff(b"\x89PNG\r\n\x1a\n"), Some(ImageFormat::Png));
    assert_eq!(sniff(b"RIFFxxxxWEBP"), None);
    // A huge dimension header must be rejected before any allocation.
    let mut png = asset("rgba.png").to_vec();
    png[16..20].copy_from_slice(&u32::MAX.to_be_bytes());
    assert_eq!(decode(&png, "image/png"), Err(ImageError::TooLarge));
    // Decode a PNG with interlacing (constructed with Pillow in testdata).
    let mut jpg = asset("color.jpg").to_vec();
    jpg.truncate(40);
    assert!(matches!(decode(&jpg, "image/jpeg"), Err(ImageError::Truncated) | Err(ImageError::Corrupt)));
}

#[test]
fn resolves_image_keys_and_data_uris() {
    let base = "http://10.0.2.2:8000/gallery/index.html";
    assert_eq!(
        resolve_image_key(base, "assets/logo.png").as_deref(),
        Some("http://10.0.2.2:8000/gallery/assets/logo.png")
    );
    assert_eq!(
        resolve_image_key(base, "../img/a.png").as_deref(),
        Some("http://10.0.2.2:8000/img/a.png")
    );
    assert_eq!(
        resolve_image_key(base, "https://example.com/a.png").as_deref(),
        Some("https://example.com/a.png")
    );
    assert_eq!(resolve_image_key(base, "data:image/png;base64,AAAA").as_deref(), Some("data:image/png;base64,AAAA"));
    assert_eq!(resolve_image_key(base, "javascript:alert(1)"), None);
    assert_eq!(resolve_image_key(base, ""), None);

    // Base64 data URI of the 24x24 inline PNG.
    let encoded = base64_encode(asset("inline.png"));
    let uri = alloc::format!("data:image/png;base64,{}", encoded);
    let (bytes, mime) = decode_data_uri(&uri).unwrap();
    assert_eq!(mime, "image/png");
    assert_eq!(bytes, asset("inline.png"));
    let img = decode(&bytes, &mime).unwrap();
    assert_eq!((img.width, img.height), (24, 24));
    // Percent-encoded URI decoding.
    let (bytes, mime) = decode_data_uri("data:application/octet-stream;base64,QUJD").unwrap();
    assert_eq!(mime, "application/octet-stream");
    assert_eq!(bytes, b"ABC");
    let (bytes, _) = decode_data_uri("data:text/plain,A%20B%2C").unwrap();
    assert_eq!(bytes, b"A B,");
    assert_eq!(decode_data_uri("data:image/png"), Err(ImageError::BadDataUri));
    assert_eq!(base64_decode(b"@@@", 1024), Err(ImageError::BadBase64));
}

fn base64_encode(data: &[u8]) -> alloc::string::String {
    const TABLE: &[u8; 64] = b"ABCDEFGHIJKLMNOPQRSTUVWXYZabcdefghijklmnopqrstuvwxyz0123456789+/";
    let mut out = alloc::string::String::new();
    for chunk in data.chunks(3) {
        let b0 = chunk[0] as u32;
        let b1 = *chunk.get(1).unwrap_or(&0) as u32;
        let b2 = *chunk.get(2).unwrap_or(&0) as u32;
        let v = (b0 << 16) | (b1 << 8) | b2;
        out.push(TABLE[((v >> 18) & 63) as usize] as char);
        out.push(TABLE[((v >> 12) & 63) as usize] as char);
        if chunk.len() > 1 {
            out.push(TABLE[((v >> 6) & 63) as usize] as char);
        } else {
            out.push('=');
        }
        if chunk.len() > 2 {
            out.push(TABLE[(v & 63) as usize] as char);
        } else {
            out.push('=');
        }
    }
    out
}
