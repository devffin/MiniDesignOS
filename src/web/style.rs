//! Computed CSS style types shared by the cascade and the layout engine.
//!
//! Everything here is `Copy` and allocation-free so the box tree can keep a
//! resolved style per box without strings.

#[derive(Clone, Copy, Debug, PartialEq, Eq, Default)]
pub struct Rgba {
    pub r: u8,
    pub g: u8,
    pub b: u8,
    pub a: u8,
}

impl Rgba {
    pub const TRANSPARENT: Self = Self { r: 0, g: 0, b: 0, a: 0 };
    pub const BLACK: Self = Self { r: 0, g: 0, b: 0, a: 255 };
    pub const WHITE: Self = Self { r: 255, g: 255, b: 255, a: 255 };

    pub const fn rgb(r: u8, g: u8, b: u8) -> Self {
        Self { r, g, b, a: 255 }
    }

    pub const fn rgba(r: u8, g: u8, b: u8, a: u8) -> Self {
        Self { r, g, b, a }
    }

    pub const fn is_transparent(self) -> bool {
        self.a == 0
    }

    /// Blend towards another colour (used for gradients).
    pub fn mix(self, other: Self, t: u8) -> Self {
        let t = t as u16;
        let inv = 255 - t;
        Self {
            r: ((self.r as u16 * inv + other.r as u16 * t + 127) / 255) as u8,
            g: ((self.g as u16 * inv + other.g as u16 * t + 127) / 255) as u8,
            b: ((self.b as u16 * inv + other.b as u16 * t + 127) / 255) as u8,
            a: ((self.a as u16 * inv + other.a as u16 * t + 127) / 255) as u8,
        }
    }

    pub const fn to_framebuffer(self) -> crate::gfx::color::Rgb {
        crate::gfx::color::Rgb { r: self.r, g: self.g, b: self.b }
    }

    /// Rough perceived brightness (0..=255).
    pub fn luma(self) -> u32 {
        (self.r as u32 * 299 + self.g as u32 * 587 + self.b as u32 * 114) / 1000
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Default)]
pub enum Size {
    #[default]
    Auto,
    Px(i32),
    Percent(i32),
}

impl Size {
    pub const ZERO: Self = Self::Px(0);

    pub fn is_auto(self) -> bool {
        matches!(self, Self::Auto)
    }

    /// Resolve against `base`. Percentages need a definite base; otherwise
    /// they behave like `auto`.
    pub fn resolve(self, base: i32) -> Option<i32> {
        match self {
            Self::Auto => None,
            Self::Px(v) => Some(v),
            Self::Percent(p) => Some((base as i64 * p as i64 / 100) as i32),
        }
    }

    pub fn resolve_or(self, base: i32, fallback: i32) -> i32 {
        self.resolve(base).unwrap_or(fallback)
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Default)]
pub enum Display {
    #[default]
    Inline,
    Block,
    InlineBlock,
    Flex,
    InlineFlex,
    Grid,
    InlineGrid,
    Table,
    InlineTable,
    TableRowGroup,
    TableHeaderGroup,
    TableFooterGroup,
    TableRow,
    TableCell,
    ListItem,
    None,
}

impl Display {
    pub const fn is_inline_level(self) -> bool {
        matches!(
            self,
            Self::Inline
                | Self::InlineBlock
                | Self::InlineFlex
                | Self::InlineGrid
                | Self::InlineTable
        )
    }

    pub const fn is_block_level(self) -> bool {
        matches!(
            self,
            Self::Block
                | Self::Flex
                | Self::Grid
                | Self::Table
                | Self::ListItem
                | Self::TableRowGroup
                | Self::TableHeaderGroup
                | Self::TableFooterGroup
                | Self::TableRow
                | Self::TableCell
        )
    }

    pub const fn is_flex(self) -> bool {
        matches!(self, Self::Flex | Self::InlineFlex)
    }

    pub const fn is_grid(self) -> bool {
        matches!(self, Self::Grid | Self::InlineGrid)
    }

    pub const fn is_table(self) -> bool {
        matches!(self, Self::Table | Self::InlineTable)
    }

    pub const fn blockified(self) -> Self {
        match self {
            Self::Inline => Self::Block,
            Self::InlineBlock => Self::Block,
            Self::InlineFlex => Self::Flex,
            Self::InlineGrid => Self::Grid,
            Self::InlineTable => Self::Table,
            other => other,
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Default)]
pub enum Position {
    #[default]
    Static,
    Relative,
    Absolute,
    Fixed,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Default)]
pub enum TextAlign {
    #[default]
    Left,
    Center,
    Right,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Default)]
pub enum WhiteSpace {
    #[default]
    Normal,
    NoWrap,
    Pre,
    PreWrap,
    PreLine,
}

impl WhiteSpace {
    pub const fn preserves_newlines(self) -> bool {
        matches!(self, Self::Pre | Self::PreWrap | Self::PreLine)
    }

    pub const fn preserves_spaces(self) -> bool {
        matches!(self, Self::Pre | Self::PreWrap)
    }

    pub const fn allows_wrap(self) -> bool {
        matches!(self, Self::Normal | Self::PreWrap | Self::PreLine)
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Default)]
pub enum TextTransform {
    #[default]
    None,
    Uppercase,
    Lowercase,
    Capitalize,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Default)]
pub enum FlexDirection {
    #[default]
    Row,
    RowReverse,
    Column,
    ColumnReverse,
}

impl FlexDirection {
    pub const fn is_row(self) -> bool {
        matches!(self, Self::Row | Self::RowReverse)
    }

    pub const fn is_reverse(self) -> bool {
        matches!(self, Self::RowReverse | Self::ColumnReverse)
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Default)]
pub enum FlexWrap {
    #[default]
    NoWrap,
    Wrap,
    WrapReverse,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Default)]
pub enum Justify {
    #[default]
    Start,
    Center,
    End,
    SpaceBetween,
    SpaceAround,
    SpaceEvenly,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Default)]
pub enum AlignItems {
    #[default]
    Stretch,
    Start,
    Center,
    End,
    Baseline,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Default)]
pub enum ListStyle {
    #[default]
    None,
    Disc,
    Circle,
    Square,
    Decimal,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Default)]
pub enum BorderStyle {
    #[default]
    None,
    Solid,
    Dashed,
    Dotted,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Default)]
pub enum LineHeight {
    #[default]
    Normal,
    Px(i32),
    Percent(i32),
}

impl LineHeight {
    pub fn resolve(self, font_size: i32) -> i32 {
        match self {
            Self::Normal => ((font_size * 132 + 50) / 100).max(12),
            Self::Px(v) => v.max(8),
            Self::Percent(p) => ((font_size * p + 50) / 100).max(8),
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Default)]
pub enum GridTrack {
    #[default]
    Auto,
    Px(i32),
    Percent(i32),
    Fr(u16),
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Default)]
pub enum GridCols {
    #[default]
    None,
    Tracks {
        count: u8,
        tracks: [GridTrack; 6],
    },
    /// `repeat(auto-fit/auto-fill, minmax(min, 1fr))`
    AutoFit {
        min_px: i32,
    },
}

/// Resolved style for one element/text node.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct ComputedStyle {
    pub display: Display,
    pub position: Position,
    pub color: Rgba,
    pub background: Rgba,
    /// Optional vertical (true) or horizontal (false) two-colour gradient.
    pub gradient: Option<(Rgba, Rgba, bool)>,
    pub font_size: i32,
    pub bold: bool,
    pub mono: bool,
    pub line_height: LineHeight,
    pub text_align: TextAlign,
    pub white_space: WhiteSpace,
    pub text_transform: TextTransform,
    pub underline: bool,
    pub line_through: bool,
    pub width: Size,
    pub height: Size,
    pub min_width: Size,
    pub max_width: Size,
    pub min_height: Size,
    pub max_height: Size,
    /// Top, right, bottom, left. `Auto` is meaningful for margins.
    pub margin: [Size; 4],
    /// Top, right, bottom, left.
    pub padding: [Size; 4],
    pub border_width: [i32; 4],
    pub border_style: [BorderStyle; 4],
    pub border_color: [Rgba; 4],
    pub border_radius: i32,
    pub border_box: bool,
    pub overflow_hidden: bool,
    pub flex_direction: FlexDirection,
    pub flex_wrap: FlexWrap,
    pub justify: Justify,
    pub align_items: AlignItems,
    pub align_self: Option<AlignItems>,
    /// Hundredths of a flex unit (100 = 1.0).
    pub flex_grow: u16,
    pub flex_shrink: u16,
    pub flex_basis: Size,
    pub order: i32,
    pub row_gap: i32,
    pub col_gap: i32,
    pub grid_cols: GridCols,
    pub list_style: ListStyle,
    pub border_collapse: bool,
    pub border_spacing: i32,
    /// Viewport-relative spacing in pixels (used for fixed/sticky-like offsets).
    pub top: Size,
    pub left: Size,
}

impl Default for ComputedStyle {
    fn default() -> Self {
        Self {
            display: Display::Inline,
            position: Position::Static,
            color: Rgba::rgb(0x1c, 0x1c, 0x1c),
            background: Rgba::TRANSPARENT,
            gradient: None,
            font_size: 16,
            bold: false,
            mono: false,
            line_height: LineHeight::Normal,
            text_align: TextAlign::Left,
            white_space: WhiteSpace::Normal,
            text_transform: TextTransform::None,
            underline: false,
            line_through: false,
            width: Size::Auto,
            height: Size::Auto,
            min_width: Size::Px(0),
            max_width: Size::Auto,
            min_height: Size::Px(0),
            max_height: Size::Auto,
            margin: [Size::Px(0); 4],
            padding: [Size::Px(0); 4],
            border_width: [0; 4],
            border_style: [BorderStyle::None; 4],
            border_color: [Rgba::TRANSPARENT; 4],
            border_radius: 0,
            border_box: false,
            overflow_hidden: false,
            flex_direction: FlexDirection::Row,
            flex_wrap: FlexWrap::NoWrap,
            justify: Justify::Start,
            align_items: AlignItems::Stretch,
            align_self: None,
            flex_grow: 0,
            flex_shrink: 100,
            flex_basis: Size::Auto,
            order: 0,
            row_gap: 0,
            col_gap: 0,
            grid_cols: GridCols::None,
            list_style: ListStyle::None,
            border_collapse: false,
            border_spacing: 2,
            top: Size::Auto,
            left: Size::Auto,
        }
    }
}

impl ComputedStyle {
    /// Inherited defaults from a parent element.
    pub fn inherit_from(parent: &ComputedStyle) -> Self {
        let mut s = Self::default();
        s.color = parent.color;
        s.font_size = parent.font_size;
        s.bold = parent.bold;
        s.mono = parent.mono;
        s.line_height = parent.line_height;
        s.text_align = parent.text_align;
        s.white_space = parent.white_space;
        s.text_transform = parent.text_transform;
        s.underline = parent.underline;
        s.line_through = parent.line_through;
        s.list_style = parent.list_style;
        s
    }

    pub fn line_height_px(&self) -> i32 {
        self.line_height.resolve(self.font_size)
    }

    /// Mapped baked font for this style.
    pub fn font_id(&self) -> crate::gfx::font::FontId {
        use crate::gfx::font::FontId;
        if self.bold {
            if self.font_size >= 34 {
                FontId::Hero
            } else if self.font_size >= 19 {
                FontId::Title
            } else if self.font_size >= 14 {
                FontId::Strong
            } else {
                FontId::Small
            }
        } else if self.font_size >= 34 {
            FontId::Hero
        } else if self.font_size >= 19 {
            FontId::Title
        } else if self.font_size >= 14 {
            FontId::Body
        } else {
            FontId::Tiny
        }
    }

}
