//! Shared widget primitives: consistent look and keyboard focus across apps.

use super::canvas::{Canvas, Rect};
use super::color::Rgb;
use super::font::FontId;
use super::theme::Theme;
use alloc::string::String;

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
            | Widget::Logo { rect } => *rect,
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
            canvas.fill_rounded_rect(rect.x, rect.y, rect.w, rect.h, rect.h / 2, theme.button);
            let fill = ((rect.w as f32) * fraction.clamp(0.0, 1.0)) as i32;
            if fill > 0 {
                canvas.fill_rounded_rect(rect.x, rect.y, fill.max(rect.h), rect.h, rect.h / 2, theme.accent_color);
            }
        }
        Widget::Button { rect, label, style, .. } => {
            let (fill, text_color, border) = match style {
                ButtonStyle::Primary => (theme.accent_color, theme.accent_text, None),
                ButtonStyle::Secondary => (theme.button, theme.text, Some(theme.border)),
                ButtonStyle::Toggle(true) => (theme.accent_color, theme.accent_text, None),
                ButtonStyle::Toggle(false) => (theme.button, theme.text_muted, Some(theme.border)),
                ButtonStyle::Swatch(color) => (*color, theme.accent_text, None),
            };
            let radius = 8;
            canvas.fill_rounded_rect(rect.x, rect.y, rect.w, rect.h, radius, fill);
            if let Some(b) = border {
                canvas.stroke_rounded_rect(rect.x, rect.y, rect.w, rect.h, radius, 1.0, b);
            }
            if !matches!(style, ButtonStyle::Swatch(_)) {
                canvas.draw_text_centered(label, rect.center_x(), baseline(*rect, FontId::Body), FontId::Body, text_color);
            } else if focused {
                canvas.fill_circle(rect.center_x() as f32, rect.center_y() as f32, 3.5, Rgb::hex(0xffffff));
            }
            if focused {
                canvas.stroke_rounded_rect(rect.x - 2, rect.y - 2, rect.w + 4, rect.h + 4, radius + 2, 2.0, theme.accent_color);
            }
        }
        Widget::Field { rect, text, placeholder, .. } => {
            canvas.fill_rounded_rect(rect.x, rect.y, rect.w, rect.h, 8, theme.surface_alt);
            canvas.stroke_rounded_rect(rect.x, rect.y, rect.w, rect.h, 8, 1.0, theme.border);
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
                canvas.stroke_rounded_rect(rect.x - 2, rect.y - 2, rect.w + 4, rect.h + 4, 10, 2.0, theme.accent_color);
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
    }
}

/// Collect focusable widget IDs in tab order.
pub fn focus_ids(widgets: &[Widget]) -> alloc::vec::Vec<WidgetId> {
    widgets.iter().filter_map(|w| w.focus_id()).collect()
}

#[cfg(test)]
mod tests {
    use super::*;
    extern crate alloc;
    use alloc::string::String;
    use alloc::vec;
    use alloc::vec::Vec;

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
