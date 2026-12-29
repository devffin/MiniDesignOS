//! Shared widget primitives: consistent look and keyboard focus across apps.

use super::canvas::{Canvas, Rect};
use super::color::Rgb;
use super::font::{self, FontId};
use super::theme::Theme;
use crate::web;
use alloc::rc::Rc;
use alloc::string::String;
use alloc::vec::Vec;

pub type WidgetId = u16;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum ButtonStyle {
    Secondary,
    Primary,
    Toggle(bool),
    Swatch(Rgb),
}

#[derive(Clone, Debug)]
pub enum Widget {
    Label {
        text: String,
        rect: Rect,
        font: FontId,
        muted: bool,
    },
    Separator {
        rect: Rect,
    },
    Button {
        id: WidgetId,
        label: String,
        rect: Rect,
        style: ButtonStyle,
    },
    Field {
        id: WidgetId,
        text: String,
        rect: Rect,
        placeholder: String,
    },
    Row {
        key: String,
        value: String,
        rect: Rect,
    },
    Progress {
        rect: Rect,
        fraction: f32,
    },
    Logo {
        rect: Rect,
    },
    /// Word-wrapped multi-line text clipped to `clip` (used by the reader).
    Wrapped {
        text: String,
        rect: Rect,
        font: FontId,
        muted: bool,
        line_height: i32,
        clip: Rect,
    },
    /// Single-line text drawn in the accent colour (statuses, errors).
    Accent {
        text: String,
        rect: Rect,
        font: FontId,
    },
    /// A laid-out HTML document painted with the built-in CSS renderer.
    WebPage {
        layout: Rc<web::Layout>,
        viewport: Rect,
        scroll: i32,
    },
}

impl Widget {
    /// Small non-focusable emblem drawn with the current accent.
    pub const fn logo(x: i32, y: i32, size: i32) -> Self {
        Self::Logo { rect: Rect::new(x, y, size, size) }
    }

    pub fn focus_id(&self) -> Option<WidgetId> {
        match self {
            Widget::Button { id, .. } | Widget::Field { id, .. } => Some(*id),
            _ => None,
        }
    }

    pub fn rect(&self) -> Rect {
        match self {
            Widget::Label { rect, .. }
            | Widget::Separator { rect }
            | Widget::Button { rect, .. }
            | Widget::Field { rect, .. }
            | Widget::Row { rect, .. }
            | Widget::Progress { rect, .. }
            | Widget::Logo { rect }
            | Widget::Wrapped { rect, .. }
            | Widget::Accent { rect, .. } => *rect,
            Widget::WebPage { viewport, .. } => *viewport,
        }
    }
}

/// Baseline for vertically centered text inside `rect`.
pub fn baseline(rect: Rect, font: FontId) -> i32 {
    rect.y + font.baseline_offset(rect.h)
}

/// Render a widget; `focused` draws the accent keyboard focus ring.
pub fn render(canvas: &mut Canvas<'_>, theme: &Theme, widget: &Widget, focused: bool) {
    match widget {
        Widget::Label { text, rect, font, muted } => {
            let color = if *muted { theme.text_muted } else { theme.text };
            canvas.draw_text(text, rect.x, baseline(*rect, *font), *font, color);
        }
        Widget::Separator { rect } => {
            canvas.fill_rect_alpha(rect.x, rect.y, rect.w, 1, theme.separator, 255);
        }
        Widget::Row { key, value, rect } => {
            canvas.draw_text(key, rect.x, baseline(*rect, FontId::Body), FontId::Body, theme.text_muted);
            canvas.draw_text_right(value, rect.right(), baseline(*rect, FontId::Body), FontId::Body, theme.text);
        }
        Widget::Progress { rect, fraction } => {
            canvas.fill_rounded_rect(rect.x, rect.y, rect.w, rect.h, 1, theme.button);
            let fill = ((rect.w as f32) * fraction.clamp(0.0, 1.0)) as i32;
            if fill > 0 {
                canvas.fill_rounded_rect(rect.x, rect.y, fill.max(2), rect.h, 1, theme.accent_color);
            }
        }
        Widget::Button { rect, label, style, .. } => {
            let (fill, text_color, border) = match style {
                ButtonStyle::Primary => (theme.accent_color, theme.accent_text, None),
                ButtonStyle::Secondary => (theme.button, theme.text, Some(theme.border)),
                ButtonStyle::Toggle(true) => (theme.accent_color, theme.accent_text, None),
                ButtonStyle::Toggle(false) => (theme.surface_alt, theme.text_muted, Some(theme.separator)),
                ButtonStyle::Swatch(color) => (*color, theme.accent_text, Some(theme.border)),
            };
            let radius = 3;
            canvas.fill_rounded_rect(rect.x, rect.y, rect.w, rect.h, radius, fill);
            if let Some(b) = border {
                canvas.stroke_rounded_rect(rect.x, rect.y, rect.w, rect.h, radius, 1.0, b);
            }
            if !matches!(style, ButtonStyle::Swatch(_)) {
                canvas.draw_text_centered(label, rect.center_x(), baseline(*rect, FontId::Body), FontId::Body, text_color);
            }
            if focused {
                canvas.stroke_rounded_rect(rect.x - 2, rect.y - 2, rect.w + 4, rect.h + 4, radius + 1, 1.5, theme.text);
            }
        }
        Widget::Field { rect, text, placeholder, .. } => {
            canvas.fill_rounded_rect(rect.x, rect.y, rect.w, rect.h, 3, theme.surface_alt);
            canvas.stroke_rounded_rect(rect.x, rect.y, rect.w, rect.h, 3, 1.0, theme.border);
            let base = baseline(*rect, FontId::Body);
            // Save/restore the ambient (window) clip instead of resetting it.
            let previous_clip = canvas.clip;
            canvas.set_clip(Rect::new(rect.x + 8, rect.y, rect.w - 16, rect.h));
            if text.is_empty() {
                canvas.draw_text(placeholder, rect.x + 10, base, FontId::Body, theme.text_muted);
            } else {
                canvas.draw_text(text, rect.x + 10, base, FontId::Body, theme.text);
                let caret_x = rect.x + 10 + canvas.text_width(text, FontId::Body);
                canvas.fill_rect(caret_x + 1, rect.y + 7, 2, rect.h - 14, theme.accent_color);
            }
            canvas.clip = previous_clip;
            if focused {
                canvas.stroke_rounded_rect(rect.x - 2, rect.y - 2, rect.w + 4, rect.h + 4, 4, 1.5, theme.accent_color);
            }
        }
        Widget::Logo { rect } => {
            let size = rect.w.min(rect.h) as f32;
            canvas.draw_logo(
                rect.x as f32 + rect.w as f32 / 2.0,
                rect.y as f32 + rect.h as f32 / 2.0,
                size,
                theme.accent_color,
                theme.accent_text,
            );
        }
        Widget::Wrapped { text, rect, font, muted, line_height, clip } => {
            let color = if *muted { theme.text_muted } else { theme.text };
            let saved_clip = canvas.clip;
            canvas.clip = saved_clip.intersect(*clip);
            for (i, line) in wrapped_lines(text, *font, rect.w).iter().enumerate() {
                if line.is_empty() {
                    continue;
                }
                let line_y = rect.y + i as i32 * *line_height;
                let base = line_y + font.baseline_offset(*line_height);
                canvas.draw_text(line, rect.x, base, *font, color);
            }
            canvas.clip = saved_clip;
        }
        Widget::Accent { text, rect, font } => {
            canvas.draw_text(text, rect.x, baseline(*rect, *font), *font, theme.accent_color);
        }
        Widget::WebPage { layout, viewport, scroll } => {
            web::paint(canvas, layout, *viewport, *scroll);
        }
    }
}

/// Greedy word wrap using the baked font advances. Blank lines are preserved
/// so plain-text paragraphs keep their rhythm.
pub fn wrapped_lines(text: &str, font_id: FontId, max_width: i32) -> Vec<String> {
    let max_width = max_width.max(8);
    let space_w = font::text_width(" ", font_id);
    let mut lines = Vec::new();
    for paragraph in text.split('\n') {
        let mut current = String::new();
        let mut current_w = 0i32;
        for word in paragraph.split_whitespace() {
            let word_w = font::text_width(word, font_id);
            if word_w > max_width {
                if !current.is_empty() {
                    lines.push(core::mem::take(&mut current));
                    current_w = 0;
                }
                let mut chunk = String::new();
                let mut chunk_w = 0i32;
                for ch in word.chars() {
                    let mut buf = [0u8; 4];
                    let s = ch.encode_utf8(&mut buf);
                    let cw = font::text_width(s, font_id);
                    if !chunk.is_empty() && chunk_w + cw > max_width {
                        lines.push(core::mem::take(&mut chunk));
                        chunk_w = 0;
                    }
                    chunk.push(ch);
                    chunk_w += cw;
                }
                if !chunk.is_empty() {
                    lines.push(chunk);
                }
                continue;
            }
            if current.is_empty() {
                current.push_str(word);
                current_w = word_w;
            } else if current_w + space_w + word_w <= max_width {
                current.push(' ');
                current.push_str(word);
                current_w += space_w + word_w;
            } else {
                lines.push(core::mem::take(&mut current));
                current.push_str(word);
                current_w = word_w;
            }
        }
        lines.push(current);
    }
    lines
}

pub fn wrapped_height(text: &str, font_id: FontId, max_width: i32, line_height: i32) -> i32 {
    wrapped_lines(text, font_id, max_width).len() as i32 * line_height
}

/// Collect focusable widget IDs in tab order.
pub fn focus_ids(widgets: &[Widget]) -> alloc::vec::Vec<WidgetId> {
    widgets.iter().filter_map(|w| w.focus_id()).collect()
}

#[cfg(test)]
mod tests {
    use super::*;
    extern crate alloc;
    use alloc::vec;

    #[test]
    fn wrapping_splits_long_lines() {
        let lines = wrapped_lines("un deux trois quatre cinq six sept huit", FontId::Body, 80);
        assert!(lines.len() > 1);
        for line in &lines {
            assert!(font::text_width(line, FontId::Body) <= 80, "line too wide: {line}");
        }
        assert_eq!(lines.join(" "), "un deux trois quatre cinq six sept huit");
    }

    #[test]
    fn focus_order() {
        let widgets = vec![
            Widget::Label { text: String::from("t"), rect: Rect::new(0, 0, 10, 10), font: FontId::Body, muted: false },
            Widget::Button { id: 7, label: String::from("Ok"), rect: Rect::new(0, 0, 10, 10), style: ButtonStyle::Primary },
            Widget::Field { id: 3, text: String::new(), rect: Rect::new(0, 0, 10, 10), placeholder: String::new() },
        ];
        assert_eq!(focus_ids(&widgets), vec![7, 3]);
    }
}
