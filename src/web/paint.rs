//! Software painter for the flat display list produced by the layout engine.

use alloc::string::{String, ToString};
use super::layout::{Layout, PaintBox, PaintKind};
use super::style::{BorderStyle, ComputedStyle, Rgba};
use crate::gfx::canvas::{Canvas, Rect};
use crate::gfx::color::Rgb;
use crate::gfx::font::{self, FontId};

fn rgb(c: Rgba) -> Rgb {
    Rgb { r: c.r, g: c.g, b: c.b }
}

fn fill_rounded_alpha(canvas: &mut Canvas<'_>, rect: Rect, radius: i32, color: Rgba) {
    if color.a == 0 || rect.w <= 0 || rect.h <= 0 {
        return;
    }
    if color.a >= 255 {
        if radius > 0 {
            canvas.fill_rounded_rect(rect.x, rect.y, rect.w, rect.h, radius, rgb(color));
        } else {
            canvas.fill_rect(rect.x, rect.y, rect.w, rect.h, rgb(color));
        }
    } else if radius > 0 {
        canvas.fill_rounded_rect_alpha(rect.x, rect.y, rect.w, rect.h, radius, rgb(color), color.a);
    } else {
        canvas.fill_rect_alpha(rect.x, rect.y, rect.w, rect.h, rgb(color), color.a);
    }
}

fn draw_gradient(canvas: &mut Canvas<'_>, rect: Rect, radius: i32, a: Rgba, b: Rgba, horizontal: bool, clip: Rect) {
    if rect.w <= 0 || rect.h <= 0 {
        return;
    }
    if !horizontal && a.a >= 255 && b.a >= 255 {
        if radius > 0 {
            canvas.fill_rounded_gradient(rect.x, rect.y, rect.w, rect.h, radius, rgb(a), rgb(b));
        } else {
            let y0 = rect.y.max(clip.y);
            let y1 = rect.bottom().min(clip.bottom());
            for py in y0..y1 {
                let t = (((py - rect.y) * 255) / rect.h.max(1)).clamp(0, 255) as u8;
                let c = a.mix(b, t);
                canvas.fill_rect(rect.x, py, rect.w, 1, rgb(c));
            }
        }
        return;
    }
    let saved = canvas.clip;
    canvas.clip = saved.intersect(rect).intersect(clip);
    if horizontal {
        let x0 = rect.x.max(canvas.clip.x);
        let x1 = rect.right().min(canvas.clip.right());
        for px in x0..x1 {
            let t = (((px - rect.x) * 255) / rect.w.max(1)).clamp(0, 255) as u8;
            let c = a.mix(b, t);
            canvas.fill_rect_alpha(px, rect.y, 1, rect.h, rgb(c), c.a);
        }
    } else {
        let y0 = rect.y.max(canvas.clip.y);
        let y1 = rect.bottom().min(canvas.clip.bottom());
        for py in y0..y1 {
            let t = (((py - rect.y) * 255) / rect.h.max(1)).clamp(0, 255) as u8;
            let c = a.mix(b, t);
            canvas.fill_rect_alpha(rect.x, py, rect.w, 1, rgb(c), c.a);
        }
    }
    canvas.clip = saved;
}

fn draw_dashed_h(canvas: &mut Canvas<'_>, x: i32, y: i32, w: i32, thickness: i32, color: Rgba, dotted: bool) {
    if w <= 0 || thickness <= 0 || color.a == 0 {
        return;
    }
    let on = if dotted { thickness.max(1) } else { (thickness * 3).max(4) };
    let off = if dotted { thickness.max(1) + 1 } else { (thickness * 2).max(3) };
    let mut pos = 0;
    while pos < w {
        let len = on.min(w - pos);
        canvas.fill_rect_alpha(x + pos, y, len, thickness, rgb(color), color.a);
        pos += on + off;
    }
}

fn draw_dashed_v(canvas: &mut Canvas<'_>, x: i32, y: i32, h: i32, thickness: i32, color: Rgba, dotted: bool) {
    if h <= 0 || thickness <= 0 || color.a == 0 {
        return;
    }
    let on = if dotted { thickness.max(1) } else { (thickness * 3).max(4) };
    let off = if dotted { thickness.max(1) + 1 } else { (thickness * 2).max(3) };
    let mut pos = 0;
    while pos < h {
        let len = on.min(h - pos);
        canvas.fill_rect_alpha(x, y + pos, thickness, len, rgb(color), color.a);
        pos += on + off;
    }
}

fn draw_sides_fallback(canvas: &mut Canvas<'_>, rect: Rect, style: &ComputedStyle) {
    let bw = style.border_width;
    let bs = style.border_style;
    let bc = style.border_color;
    for side in 0..4 {
        if bs[side] == BorderStyle::None || bw[side] <= 0 {
            continue;
        }
        let w = bw[side];
        let c = bc[side];
        match side {
            0 => {
                if bs[0] == BorderStyle::Solid {
                    canvas.fill_rect_alpha(rect.x, rect.y, rect.w, w, rgb(c), c.a);
                } else {
                    draw_dashed_h(canvas, rect.x, rect.y, rect.w, w, c, bs[0] == BorderStyle::Dotted);
                }
            }
            2 => {
                let y = rect.bottom() - w;
                if bs[2] == BorderStyle::Solid {
                    canvas.fill_rect_alpha(rect.x, y, rect.w, w, rgb(c), c.a);
                } else {
                    draw_dashed_h(canvas, rect.x, y, rect.w, w, c, bs[2] == BorderStyle::Dotted);
                }
            }
            3 => {
                let inner_h = (rect.h - bw[0].min(rect.h) - bw[2].min(rect.h)).max(0);
                let y = rect.y + bw[0].min(rect.h);
                if bs[3] == BorderStyle::Solid {
                    canvas.fill_rect_alpha(rect.x, y, w, inner_h, rgb(c), c.a);
                } else {
                    draw_dashed_v(canvas, rect.x, y, inner_h, w, c, bs[3] == BorderStyle::Dotted);
                }
            }
            1 => {
                let inner_h = (rect.h - bw[0].min(rect.h) - bw[2].min(rect.h)).max(0);
                let y = rect.y + bw[0].min(rect.h);
                let x = rect.right() - w;
                if bs[1] == BorderStyle::Solid {
                    canvas.fill_rect_alpha(x, y, w, inner_h, rgb(c), c.a);
                } else {
                    draw_dashed_v(canvas, x, y, inner_h, w, c, bs[1] == BorderStyle::Dotted);
                }
            }
            _ => {}
        }
    }
}

fn draw_borders(canvas: &mut Canvas<'_>, rect: Rect, style: &ComputedStyle) {
    let has_any = (0..4).any(|i| style.border_style[i] != BorderStyle::None && style.border_width[i] > 0);
    if !has_any || rect.w <= 0 || rect.h <= 0 {
        return;
    }
    let w0 = style.border_width[0].max(0);
    let all_solid = (0..4).all(|i| {
        style.border_style[i] == BorderStyle::Solid
            && style.border_width[i] == w0
            && style.border_color[i] == style.border_color[0]
    });
    let radius = style.border_radius.min(rect.w / 2).min(rect.h / 2).max(0);
    if all_solid && radius > 0 && w0 > 0 {
        let c = style.border_color[0];
        canvas.stroke_rounded_rect(rect.x, rect.y, rect.w, rect.h, radius, w0 as f32, rgb(c));
        return;
    }
    if all_solid && w0 > 0 {
        let c = style.border_color[0];
        canvas.fill_rect_alpha(rect.x, rect.y, rect.w, w0, rgb(c), c.a);
        canvas.fill_rect_alpha(rect.x, rect.bottom() - w0, rect.w, w0, rgb(c), c.a);
        canvas.fill_rect_alpha(rect.x, rect.y + w0, w0, (rect.h - 2 * w0).max(0), rgb(c), c.a);
        canvas.fill_rect_alpha(rect.right() - w0, rect.y + w0, w0, (rect.h - 2 * w0).max(0), rgb(c), c.a);
        return;
    }
    draw_sides_fallback(canvas, rect, style);
}

fn draw_box_visual(canvas: &mut Canvas<'_>, rect: Rect, style: &ComputedStyle, clip: Rect) {
    let radius = style.border_radius.min(rect.w / 2).min(rect.h / 2).max(0);
    if style.background.a > 0 {
        fill_rounded_alpha(canvas, rect, radius, style.background);
    }
    if let Some((a, b, horizontal)) = style.gradient {
        draw_gradient(canvas, rect, radius, a, b, horizontal, clip);
    }
    draw_borders(canvas, rect, style);
}

fn fit_label(label: &str, font: FontId, max_w: i32) -> String {
    if max_w <= 0 || label.is_empty() {
        return String::new();
    }
    if font::text_width(label, font) <= max_w {
        return label.to_string();
    }
    let mut out = String::new();
    let reserve = font::text_width("..", font);
    let mut w = 0;
    for ch in label.chars() {
        let mut buf = [0u8; 4];
        let s = ch.encode_utf8(&mut buf);
        let cw = font::text_width(s, font);
        if w + cw + reserve > max_w {
            break;
        }
        out.push(ch);
        w += cw;
    }
    out.push_str("..");
    out
}

/// Paint the layout inside `viewport`, scrolled vertically by `scroll`.
/// The caller is responsible for intersecting the canvas clip with viewport.
pub fn paint(canvas: &mut Canvas<'_>, layout: &Layout, viewport: Rect, scroll: i32) {
    if viewport.w <= 0 || viewport.h <= 0 {
        return;
    }
    let saved_clip = canvas.clip;
    let clip = saved_clip.intersect(viewport);
    canvas.clip = clip;
    // Page canvas background covers the whole viewport.
    canvas.fill_rect(viewport.x, viewport.y, viewport.w, viewport.h, rgb(layout.background));

    let origin_x = viewport.x;
    let origin_y = viewport.y - scroll;
    let min_y = clip.y;
    let max_y = clip.bottom();
    let left_limit = clip.x - 256;
    let right_limit = clip.right() + 256;

    for pb in &layout.boxes {
        let sr = Rect::new(
            pb.rect.x + origin_x,
            pb.rect.y + origin_y,
            pb.rect.w,
            pb.rect.h,
        );
        if sr.bottom() < min_y - 2 || sr.y > max_y + 2 {
            continue;
        }
        if sr.right() < left_limit || sr.x > right_limit {
            continue;
        }
        paint_one(canvas, sr, pb, clip);
    }
    canvas.clip = saved_clip;
}

fn paint_one(canvas: &mut Canvas<'_>, rect: Rect, pb: &PaintBox, clip: Rect) {
    match &pb.kind {
        PaintKind::Box => {
            draw_box_visual(canvas, rect, &pb.style, clip);
        }
        PaintKind::Text { text, font, color, underline, line_through, baseline_off } => {
            if text.is_empty() || rect.w <= 0 {
                return;
            }
            let base_y = rect.y + *baseline_off;
            canvas.draw_text(text, rect.x, base_y, *font, rgb(*color));
            if *underline {
                canvas.fill_rect_alpha(rect.x, base_y + 2, rect.w, 1, rgb(*color), color.a.max(128));
            }
            if *line_through {
                let y = base_y - (pb.style.font_size * 30 / 100).max(3);
                canvas.fill_rect_alpha(rect.x, y, rect.w, 1, rgb(*color), color.a.max(128));
            }
        }
        PaintKind::Placeholder { label, font, color } => {
            draw_box_visual(canvas, rect, &pb.style, clip);
            if !label.is_empty() && rect.w > 12 && rect.h > 12 {
                let shown = fit_label(label, *font, rect.w - 12);
                if !shown.is_empty() {
                    let tw = font::text_width(&shown, *font);
                    let x = rect.x + (rect.w - tw) / 2;
                    let base = rect.y + font.baseline_offset(rect.h);
                    canvas.draw_text(&shown, x, base, *font, rgb(*color));
                }
            }
        }
        PaintKind::Image { image, content } => {
            draw_box_visual(canvas, rect, &pb.style, clip);
            // `content` and `rect` are both document-space; apply the same
            // viewport/scroll delta that moved the border box.
            let dst = Rect::new(
                content.x + (rect.x - pb.rect.x),
                content.y + (rect.y - pb.rect.y),
                content.w,
                content.h,
            );
            blit_image(canvas, image, dst);
        }
    }
}

/// Nearest-neighbour scale `image` into `dst`, alpha-blending each source pixel
/// onto the canvas. Pixels outside the canvas clip are skipped.
fn blit_image(canvas: &mut Canvas<'_>, image: &crate::image::Image, dst: Rect) {
    if dst.w <= 0 || dst.h <= 0 || image.width == 0 || image.height == 0 {
        return;
    }
    let visible = dst.intersect(canvas.clip);
    if visible.is_empty() {
        return;
    }
    let iw = image.width as i64;
    let ih = image.height as i64;
    let dw = dst.w as i64;
    let dh = dst.h as i64;
    for py in visible.y..visible.bottom() {
        let sy = ((((py - dst.y) as i64) * ih) / dh).clamp(0, ih - 1) as usize;
        let row = sy * image.width as usize;
        for px in visible.x..visible.right() {
            let sx = ((((px - dst.x) as i64) * iw) / dw).clamp(0, iw - 1) as usize;
            let off = (row + sx) * 4;
            let alpha = image.pixels[off + 3];
            if alpha == 0 {
                continue;
            }
            let color = Rgb {
                r: image.pixels[off],
                g: image.pixels[off + 1],
                b: image.pixels[off + 2],
            };
            canvas.blend(px, py, color, alpha);
        }
    }
}

/// Find the topmost link under a document-coordinate point.
pub fn link_at<'a>(layout: &'a Layout, x: i32, y: i32) -> Option<&'a str> {
    for link in layout.links.iter().rev() {
        if link.rect.contains(x, y) {
            return Some(link.href.as_str());
        }
    }
    None
}

/// Find the element node under a document-coordinate point (topmost painted
/// box wins). Used to route click events to DOM handlers.
pub fn element_at(layout: &Layout, x: i32, y: i32) -> Option<super::dom::NodeId> {
    for b in layout.boxes.iter().rev() {
        if b.rect.w > 0 && b.rect.h > 0 && b.node != 0 && b.rect.contains(x, y) {
            return Some(b.node);
        }
    }
    None
}

/// Find the link node under a document-coordinate point.
pub fn link_node_at(layout: &Layout, x: i32, y: i32) -> Option<super::dom::NodeId> {
    for link in layout.links.iter().rev() {
        if link.rect.contains(x, y) && link.node != 0 {
            return Some(link.node);
        }
    }
    None
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::image::{Image, ImageMap};
    use crate::web::render_document_with_images;
    use alloc::rc::Rc;
    use alloc::vec;

    fn px(buf: &[u32], stride: usize, x: usize, y: usize) -> (u8, u8, u8) {
        let p = buf[y * stride + x];
        (((p >> 16) & 0xff) as u8, ((p >> 8) & 0xff) as u8, (p & 0xff) as u8)
    }

    fn sample_image() -> Rc<Image> {
        // 2x2: red | transparent green / half-blue | white
        let pixels = vec![
            255, 0, 0, 255, 0, 255, 0, 0, 0, 0, 255, 128, 255, 255, 255, 255,
        ];
        Rc::new(Image::new(2, 2, pixels).unwrap())
    }

    #[test]
    fn paints_scaled_images_with_alpha_and_scroll_clip() {
        let mut map = ImageMap::new();
        map.insert("http://example.test/i.png".to_string(), sample_image());
        let html = "<html><head><style>body{margin:0;background:#000000}img{display:block;width:4px;height:4px}</style></head><body><img src=\"i.png\"></body></html>";
        let layout = render_document_with_images(html, 12, 12, &map, "http://example.test/page.html");
        let mut buf = vec![0u32; 12 * 12];
        let mut canvas = Canvas::new(&mut buf, 12, 12, 12, 16, 8, 0);
        paint(&mut canvas, &layout, Rect::new(0, 0, 12, 12), 0);
        assert_eq!(px(&buf, 12, 0, 0), (255, 0, 0), "top-left quadrant red");
        assert_eq!(px(&buf, 12, 1, 1), (255, 0, 0), "scaled nearest neighbour");
        assert_eq!(px(&buf, 12, 3, 0), (0, 0, 0), "transparent source keeps background");
        assert_eq!(px(&buf, 12, 0, 3), (0, 0, 128), "half-transparent blue over black");
        assert_eq!(px(&buf, 12, 3, 3), (255, 255, 255), "bottom-right white");
        assert_eq!(px(&buf, 12, 6, 6), (0, 0, 0), "outside image box");

        // Scroll by two rows: the top half scrolls out of the viewport and the
        // bottom source row (blue/white) lands on the first visible pixels.
        let mut buf = vec![0u32; 12 * 12];
        let mut canvas = Canvas::new(&mut buf, 12, 12, 12, 16, 8, 0);
        paint(&mut canvas, &layout, Rect::new(0, 0, 12, 12), 2);
        assert_eq!(px(&buf, 12, 0, 0), (0, 0, 128));
        assert_eq!(px(&buf, 12, 3, 0), (255, 255, 255));
        assert_eq!(px(&buf, 12, 0, 3), (0, 0, 0), "image scrolled away below its box");
    }

    #[test]
    fn image_content_rect_honours_border_and_padding() {
        let mut map = ImageMap::new();
        map.insert("http://example.test/i.png".to_string(), sample_image());
        let html = "<html><head><style>body{margin:0;background:#000000}img{display:block;width:4px;height:4px;padding:3px;border:2px solid #ffffff;background:#000000}</style></head><body><img src=\"i.png\"></body></html>";
        let layout = render_document_with_images(html, 20, 20, &map, "http://example.test/page.html");
        let pb = layout.boxes.iter().find(|b| matches!(b.kind, PaintKind::Image { .. })).unwrap();
        assert_eq!((pb.rect.w, pb.rect.h), (14, 14), "rect {:?}", pb.rect);
        match &pb.kind {
            PaintKind::Image { content, .. } => {
                assert_eq!((content.x, content.y, content.w, content.h), (5, 5, 4, 4));
            }
            _ => unreachable!(),
        }
        let mut buf = vec![0u32; 20 * 20];
        let mut canvas = Canvas::new(&mut buf, 20, 20, 20, 16, 8, 0);
        paint(&mut canvas, &layout, Rect::new(0, 0, 20, 20), 0);
        assert_eq!(px(&buf, 20, 0, 0), (255, 255, 255), "border corner");
        assert_eq!(px(&buf, 20, 3, 3), (0, 0, 0), "padding area background");
        assert_eq!(px(&buf, 20, 5, 5), (255, 0, 0), "image content starts at 5,5");
        assert_eq!(px(&buf, 20, 8, 8), (255, 255, 255), "bottom-right image pixel");
        assert_eq!(px(&buf, 20, 10, 10), (0, 0, 0), "outside the image box");
    }
}
