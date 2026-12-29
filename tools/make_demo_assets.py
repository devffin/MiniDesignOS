#!/usr/bin/env python3
"""Generate the demo images and compact decoder test vectors.

Usage (from the repository root): python tools/make_demo_assets.py
Requires Pillow (PIL). The generated files are committed so the kernel and
host tests never depend on Python at build time.
"""
from __future__ import annotations

import binascii
import math
import os
import struct
import zlib
from PIL import Image, ImageDraw, ImageFont

ROOT = os.path.dirname(os.path.dirname(os.path.abspath(__file__)))
DEMO = os.path.join(ROOT, "examples", "nettest", "assets")
TESTDATA = os.path.join(ROOT, "src", "image", "testdata")
os.makedirs(DEMO, exist_ok=True)
os.makedirs(TESTDATA, exist_ok=True)


def load_font(size: int, bold: bool = True):
    candidates = [
        r"C:\Windows\Fonts\segoeuib.ttf" if bold else r"C:\Windows\Fonts\segoeui.ttf",
        r"C:\Windows\Fonts\arialbd.ttf" if bold else r"C:\Windows\Fonts\arial.ttf",
        "/usr/share/fonts/truetype/dejavu/DejaVuSans-Bold.ttf" if bold else "/usr/share/fonts/truetype/dejavu/DejaVuSans.ttf",
    ]
    for path in candidates:
        if os.path.exists(path):
            try:
                return ImageFont.truetype(path, size)
            except Exception:
                pass
    return ImageFont.load_default()


def rounded_mask(size, radius):
    mask = Image.new("L", (size, size), 0)
    d = ImageDraw.Draw(mask)
    d.rounded_rectangle((0, 0, size - 1, size - 1), radius=radius, fill=255)
    return mask


def make_logo():
    """96x96 RGBA PNG: coral rounded tile, cream window and baseline mark."""
    s = 96
    img = Image.new("RGBA", (s, s), (0, 0, 0, 0))
    d = ImageDraw.Draw(img)
    d.rounded_rectangle((4, 4, s - 5, s - 5), radius=22, fill=(188, 69, 41, 255))
    # Inner paper window.
    d.rounded_rectangle((21, 22, 75, 74), radius=8, fill=(255, 247, 234, 255))
    d.rectangle((21, 22, 75, 35), fill=(42, 36, 29, 255))
    d.rounded_rectangle((21, 22, 75, 35), radius=8, fill=(42, 36, 29, 255))
    d.ellipse((27, 26, 31, 30), fill=(240, 160, 126, 255))
    d.ellipse((34, 26, 38, 30), fill=(233, 220, 201, 255))
    # Stylised "M" bars.
    d.rectangle((31, 44, 36, 65), fill=(188, 69, 41, 255))
    d.rectangle((60, 44, 65, 65), fill=(188, 69, 41, 255))
    d.polygon([(31, 44), (40, 44), (48, 55), (56, 44), (65, 44), (48, 66)], fill=(188, 69, 41, 255))
    d.rectangle((31, 66, 65, 69), fill=(42, 36, 29, 255))
    return img


def make_photo():
    """320x180 baseline JPEG: sunset over stylised hills (4:2:0)."""
    w, h = 320, 180
    img = Image.new("RGB", (w, h))
    px = img.load()
    for y in range(h):
        for x in range(w):
            t = y / (h - 1)
            # Warm dusk sky fading toward deep plum.
            r = int(242 - 150 * t)
            g = int(142 - 108 * t)
            b = int(96 + 44 * t)
            px[x, y] = (max(0, r), max(0, g), min(255, max(0, b)))
    d = ImageDraw.Draw(img)
    # Sun with concentric halo rings.
    for r, col in [(58, (255, 190, 128)), (44, (255, 213, 153)), (31, (255, 236, 196))]:
        d.ellipse((222 - r, 72 - r, 222 + r, 72 + r), fill=col)
    # Layered hills.
    for base, amp, phase, col in [
        (122, 16, 0.4, (104, 57, 62)),
        (140, 20, 2.1, (72, 42, 48)),
        (158, 12, 4.0, (42, 29, 32)),
    ]:
        pts = [(0, h)]
        for x in range(0, w + 8, 8):
            y = base + amp * math.sin(x / 42.0 + phase)
            pts.append((x, y))
        pts.append((w, h))
        d.polygon(pts, fill=col)
    # Small atelier roof silhouette on the nearest hill.
    d.polygon([(56, 146), (92, 146), (86, 128), (62, 128)], fill=(31, 27, 22))
    d.rectangle((64, 146, 74, 160), fill=(31, 27, 22))
    d.rectangle((77, 134, 84, 141), fill=(255, 196, 124))
    # Fine horizon line and frame.
    d.rectangle((0, 0, w - 1, h - 1), outline=(31, 27, 22), width=2)
    return img


def make_gif():
    """72x72 GIF89a with transparent background, first frame only."""
    s = 72
    img = Image.new("P", (s, s), 0)
    palette = []
    # index 0: transparent key colour, then a warm palette.
    palette += [0, 0, 0]
    for c in [(188, 69, 41), (240, 160, 126), (255, 247, 234), (42, 36, 29), (233, 220, 201), (255, 255, 255)]:
        palette += list(c)
    palette += [0, 0, 0] * (256 - len(palette) // 3)
    img.putpalette(palette[:768])
    d = ImageDraw.Draw(img)
    d.ellipse((6, 6, 65, 65), fill=4)
    d.ellipse((11, 11, 60, 60), fill=1)
    d.ellipse((20, 22, 30, 34), fill=3)
    d.ellipse((42, 22, 52, 34), fill=3)
    d.arc((22, 28, 50, 54), start=20, end=160, fill=3, width=4)
    d.ellipse((25, 40, 47, 54), fill=2)
    img.save(os.path.join(DEMO, "anim.gif"), save_all=False, transparency=0, disposal=2)


def make_bmp():
    """48x48 24-bit BMP: dark square with coral diamond."""
    s = 48
    img = Image.new("RGB", (s, s), (31, 27, 22))
    d = ImageDraw.Draw(img)
    d.polygon([(24, 6), (42, 24), (24, 42), (6, 24)], fill=(188, 69, 41))
    d.polygon([(24, 14), (34, 24), (24, 34), (14, 24)], fill=(255, 247, 234))
    d.rectangle((4, 4, s - 5, s - 5), outline=(240, 160, 126))
    return img


def make_ico():
    """32x32 32-bit ICO with rounded alpha corners."""
    s = 32
    img = Image.new("RGBA", (s, s), (0, 0, 0, 0))
    d = ImageDraw.Draw(img)
    d.rounded_rectangle((2, 2, 29, 29), radius=7, fill=(42, 36, 29, 255))
    d.ellipse((7, 7, 24, 24), fill=(188, 69, 41, 255))
    d.rectangle((15, 10, 17, 21), fill=(255, 247, 234, 255))
    d.rectangle((10, 15, 21, 17), fill=(255, 247, 234, 255))
    return img


def make_badge():
    """160x48 RGBA MDI image: dark badge with coral accent and 'MDI'."""
    w, h = 160, 48
    img = Image.new("RGBA", (w, h), (0, 0, 0, 0))
    d = ImageDraw.Draw(img)
    d.rounded_rectangle((0, 0, w - 1, h - 1), radius=10, fill=(42, 36, 29, 255))
    d.rounded_rectangle((0, 0, 9, h - 1), radius=10, fill=(188, 69, 41, 255))
    d.rectangle((5, 0, 9, h - 1), fill=(188, 69, 41, 255))
    font = load_font(22, True)
    d.text((22, 10), "MDI", font=font, fill=(255, 247, 234, 255))
    font_small = load_font(11, False)
    d.text((78, 18), "format natif", font=font_small, fill=(240, 160, 126, 255))
    return img


def write_mdi(path, img: Image.Image, fmt: int):
    """Encode an image as MiniDesignOS Image (.mdi) v1.

    Header (16 bytes, little-endian):
      0..4  magic "MDI1"
      4     version (1)
      5     pixel format: 0=RGB24, 1=RGBA32, 2=indexed8
      6..8  width  (u16)
      8..10 height (u16)
      10..12 palette entries (u16, indexed only)
      12..16 pixel payload length (u32)
    Then palette (palette_count * RGBA bytes) then row-major pixels.
    """
    w, h = img.size
    if fmt == 1:
        rgba = img.convert("RGBA")
        payload = rgba.tobytes()
        palette = b""
        pal_count = 0
    elif fmt == 0:
        rgb = img.convert("RGB")
        payload = rgb.tobytes()
        palette = b""
        pal_count = 0
    elif fmt == 2:
        # Build an explicit indexed palette from the RGB colours.
        rgb = img.convert("RGB")
        colors = []
        index = {}
        data = bytearray()
        for px in rgb.getdata():
            if px not in index:
                if len(colors) >= 256:
                    raise ValueError("too many colours for indexed MDI")
                index[px] = len(colors)
                colors.append(px)
            data.append(index[px])
        payload = bytes(data)
        palette = b"".join(bytes((r, g, b, 255)) for (r, g, b) in colors)
        pal_count = len(colors)
    else:
        raise ValueError("unknown MDI format")
    header = struct.pack("<4sBBHHHI", b"MDI1", 1, fmt, w, h, pal_count, len(payload))
    with open(path, "wb") as f:
        f.write(header)
        f.write(palette)
        f.write(payload)


def png_chunk(tag: bytes, data: bytes) -> bytes:
    crc = binascii.crc32(tag + data) & 0xFFFFFFFF
    return struct.pack(">I", len(data)) + tag + data + struct.pack(">I", crc)


def write_png(path, width, height, depth, color_type, raw_scanlines, plte=None, trns=None, interlace=0):
    """Assemble a PNG from pre-built scanline bytes (filter byte + row data)."""
    out = bytearray(b"\x89PNG\r\n\x1a\n")
    ihdr = struct.pack(">IIBBBBB", width, height, depth, color_type, 0, 0, interlace)
    out += png_chunk(b"IHDR", ihdr)
    if plte is not None:
        out += png_chunk(b"PLTE", plte)
    if trns is not None:
        out += png_chunk(b"tRNS", trns)
    out += png_chunk(b"IDAT", zlib.compress(bytes(raw_scanlines), 9))
    out += png_chunk(b"IEND", b"")
    with open(path, "wb") as f:
        f.write(out)


def pack_row(samples, depth):
    """Pack sample values (MSB first) into bytes for sub-byte bit depths."""
    if depth == 8:
        return bytes(samples)
    if depth == 16:
        out = bytearray()
        for v in samples:
            out += struct.pack(">H", v)
        return bytes(out)
    out = bytearray()
    acc = 0
    bits = 0
    for v in samples:
        acc = (acc << depth) | (v & ((1 << depth) - 1))
        bits += depth
        if bits == 8:
            out.append(acc)
            acc = 0
            bits = 0
    if bits:
        out.append(acc << (8 - bits))
    return bytes(out)


def make_png_variants():
    # Adam7 interlaced 11x9 RGB8 with every scanline unfiltered.
    w, h = 11, 9
    passes = [(0, 0, 8, 8), (4, 0, 8, 8), (0, 4, 4, 8), (2, 0, 4, 4), (0, 2, 2, 4), (1, 0, 2, 2), (0, 1, 1, 2)]
    raw = bytearray()
    for x0, y0, dx, dy in passes:
        pw = (w - x0 + dx - 1) // dx if w > x0 else 0
        ph = (h - y0 + dy - 1) // dy if h > y0 else 0
        for py in range(ph):
            y = y0 + py * dy
            raw.append(0)
            for px in range(pw):
                x = x0 + px * dx
                raw += bytes(((x * 20) & 255, (y * 25) & 255, ((x + y) * 10) & 255))
    write_png(os.path.join(TESTDATA, "interlaced.png"), w, h, 8, 2, raw, interlace=1)

    # 16-bit RGBA 5x4, values are >> 8 for 8-bit output.
    raw = bytearray()
    for y in range(4):
        raw.append(0)
        for x in range(5):
            raw += struct.pack(">HHHH", x * 4000 + y * 500, y * 4000 + x * 100, x * 800 + y * 900, 0x1234 + x * 0x1111)
    write_png(os.path.join(TESTDATA, "rgba16.png"), 5, 4, 16, 6, raw)

    # 1-bit grayscale 13x7 checkerboard.
    raw = bytearray()
    for y in range(7):
        raw.append(0)
        raw += pack_row([(x + y) & 1 for x in range(13)], 1)
    write_png(os.path.join(TESTDATA, "gray1.png"), 13, 7, 1, 0, raw)

    # 4-bit indexed 10x5 with partial tRNS transparency.
    pal = bytes([255, 0, 0, 0, 255, 0, 0, 0, 255, 255, 255, 0, 128, 128, 128])
    raw = bytearray()
    for y in range(5):
        raw.append(0)
        raw += pack_row([(x + y) % 5 for x in range(10)], 4)
    write_png(os.path.join(TESTDATA, "pal4.png"), 10, 5, 4, 3, raw, plte=pal, trns=bytes([255, 128, 0, 64, 200]))

    # Filter coverage: 12x6 RGB8 using filters None/Sub/Up/Average/Paeth.
    fw, fh = 12, 6
    grid = [[((x * 17 + y * 9) & 255, (x * 5 + y * 31) & 255, (x * 11 + y * 7) & 255) for x in range(fw)] for y in range(fh)]
    bpp = 3
    raw = bytearray()
    prev = bytes(fw * 3)
    for y in range(fh):
        cur = bytes(v for px in grid[y] for v in px)
        ft = y % 5
        filtered = bytearray()
        for i, v in enumerate(cur):
            a = cur[i - bpp] if i >= bpp else 0
            b = prev[i]
            c = prev[i - bpp] if i >= bpp else 0
            if ft == 0:
                pred = 0
            elif ft == 1:
                pred = a
            elif ft == 2:
                pred = b
            elif ft == 3:
                pred = (a + b) // 2
            else:
                p = a + b - c
                pa, pb, pc = abs(p - a), abs(p - b), abs(p - c)
                pred = a if (pa <= pb and pa <= pc) else (b if pb <= pc else c)
            filtered.append((v - pred) & 255)
        raw.append(ft)
        raw += filtered
        prev = cur
    write_png(os.path.join(TESTDATA, "filters.png"), fw, fh, 8, 2, raw)


def make_test_vectors():
    """Small deterministic files covering every decoder branch."""
    make_png_variants()

    # JPEG 4:4:4 and 4:2:2 subsampling variants.
    for name, sub in (("color444.jpg", 0), ("color422.jpg", 1)):
        jimg = Image.new("RGB", (24, 16))
        jp = jimg.load()
        for y in range(16):
            for x in range(24):
                jp[x, y] = ((x * 10) & 255, (y * 15) & 255, ((x + y) * 6) & 255)
        jimg.save(os.path.join(TESTDATA, name), quality=90, subsampling=sub, optimize=False)

    # PNG: RGBA with alpha and a gradient (exercises filters by rows).
    img = Image.new("RGBA", (16, 16))
    px = img.load()
    for y in range(16):
        for x in range(16):
            px[x, y] = (x * 16, y * 16, (x + y) * 8, 255 if (x + y) % 5 else 64)
    img.save(os.path.join(TESTDATA, "rgba.png"), optimize=False)

    # PNG: grayscale 8-bit.
    gray = Image.new("L", (12, 10))
    gpx = gray.load()
    for y in range(10):
        for x in range(12):
            gpx[x, y] = (x * 17 + y * 23) & 0xff
    gray.save(os.path.join(TESTDATA, "gray.png"), optimize=False)

    # PNG: indexed palette with tRNS transparency.
    idx = Image.new("P", (10, 8), 0)
    pal = [255, 0, 0, 0, 255, 0, 0, 0, 255, 255, 255, 255, 20, 20, 20]
    idx.putpalette(pal + [0, 0, 0] * (256 - len(pal) // 3))
    ipx = idx.load()
    for y in range(8):
        for x in range(10):
            ipx[x, y] = (x + y) % 5
    idx.save(os.path.join(TESTDATA, "indexed.png"), transparency=bytes([255, 255, 255, 0, 128]))

    # JPEG colour 32x24 (4:2:0) and grayscale 16x16.
    jpg = Image.new("RGB", (32, 24))
    jpx = jpg.load()
    for y in range(24):
        for x in range(32):
            jpx[x, y] = ((x * 8) & 255, (y * 10) & 255, ((x + y) * 5) & 255)
    jpg.save(os.path.join(TESTDATA, "color.jpg"), quality=88, subsampling=2, optimize=False)
    jgray = Image.new("L", (16, 16))
    jg = jgray.load()
    for y in range(16):
        for x in range(16):
            jg[x, y] = (x * 16) if (x + y) % 2 == 0 else (255 - y * 16)
    jgray.save(os.path.join(TESTDATA, "gray.jpg"), quality=90, optimize=False)

    # GIF: 8x8 transparent first frame.
    gif = Image.new("P", (8, 8), 0)
    gif.putpalette([0, 0, 0, 188, 69, 41, 255, 255, 255] + [0, 0, 0] * 253)
    gd = ImageDraw.Draw(gif)
    for y in range(2, 6):
        for x in range(2, 6):
            gif.putpixel((x, y), 1)
    gif.putpixel((3, 3), 2)
    gif.save(os.path.join(TESTDATA, "first.gif"), transparency=0)

    # BMP variants.
    b24 = Image.new("RGB", (10, 6))
    bpx = b24.load()
    for y in range(6):
        for x in range(10):
            bpx[x, y] = (x * 25, y * 40, (x * y * 9) & 255)
    b24.save(os.path.join(TESTDATA, "rgb24.bmp"))
    b32 = Image.new("RGBA", (8, 8), (0, 0, 0, 0))
    bp = b32.load()
    for y in range(8):
        for x in range(8):
            bp[x, y] = (x * 30, y * 30, 120, 255 if (x + y) % 3 else 0)
    # Pillow's BMP writer stores 32-bit BI_RGB (alpha byte ignored/0); use
    # explicit BGRA file so the decoder's RGBA path is covered.
    raw = bytearray()
    for y in range(7, -1, -1):
        for x in range(8):
            r, g, b, a = bp[x, y]
            raw += bytes((b, g, r, a))
    off = 14 + 40
    hdr = struct.pack("<2sIHHI", b"BM", off + len(raw), 0, 0, off)
    dib = struct.pack("<IiiHHIIiiII", 40, 8, 8, 1, 32, 0, len(raw), 2835, 2835, 0, 0)
    with open(os.path.join(TESTDATA, "rgba32.bmp"), "wb") as f:
        f.write(hdr + dib + raw)
    b8 = Image.new("P", (10, 10), 0)
    b8.putpalette([0, 0, 0, 255, 100, 20, 20, 150, 255] + [0, 0, 0] * 253)
    for y in range(10):
        for x in range(10):
            b8.putpixel((x, y), (x // 4 + y // 4) % 3)
    b8.save(os.path.join(TESTDATA, "indexed8.bmp"))

    # ICO variants: 32x32 RGBA.
    ico = Image.new("RGBA", (32, 32), (0, 0, 0, 0))
    idraw = ImageDraw.Draw(ico)
    idraw.ellipse((2, 2, 29, 29), fill=(188, 69, 41, 255))
    idraw.rectangle((14, 6, 17, 25), fill=(255, 247, 234, 255))
    ico.save(os.path.join(TESTDATA, "app.ico"), sizes=[(32, 32)])

    # MDI variants.
    mdi_rgba = Image.new("RGBA", (8, 6))
    mp = mdi_rgba.load()
    for y in range(6):
        for x in range(8):
            mp[x, y] = (x * 32, y * 40, 200, 255 if (x + y) % 4 else 100)
    write_mdi(os.path.join(TESTDATA, "rgba.mdi"), mdi_rgba, 1)
    write_mdi(os.path.join(TESTDATA, "rgb.mdi"), mdi_rgba.convert("RGB"), 0)
    write_mdi(os.path.join(TESTDATA, "indexed.mdi"), mdi_rgba.convert("RGB"), 2)


def main():
    logo = make_logo()
    logo.save(os.path.join(DEMO, "logo.png"), optimize=False)

    photo = make_photo()
    photo.save(os.path.join(DEMO, "photo.jpg"), quality=86, subsampling=2, optimize=False)

    make_gif()

    bmp = make_bmp()
    bmp.save(os.path.join(DEMO, "icon.bmp"))

    ico = make_ico()
    ico.save(os.path.join(DEMO, "favicon.ico"), sizes=[(32, 32)])

    badge = make_badge()
    write_mdi(os.path.join(DEMO, "badge.mdi"), badge, 1)

    # Inline data: URI sample (24x24 PNG) stored for the demo page.
    dot = Image.new("RGBA", (24, 24), (0, 0, 0, 0))
    dd = ImageDraw.Draw(dot)
    dd.rounded_rectangle((1, 1, 22, 22), radius=6, fill=(240, 160, 126, 255))
    dd.rectangle((11, 5, 13, 19), fill=(42, 36, 29, 255))
    dd.rectangle((5, 11, 19, 13), fill=(42, 36, 29, 255))
    dot_path = os.path.join(TESTDATA, "inline.png")
    dot.save(dot_path, optimize=False)

    make_test_vectors()
    print("assets written to", DEMO)
    print("test vectors written to", TESTDATA)


if __name__ == "__main__":
    main()
