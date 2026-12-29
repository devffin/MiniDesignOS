//! macOS-inspired dual theme (dark / light) with selectable accents.

use super::color::Rgb;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum ThemeMode {
    Dark,
    Light,
}

impl ThemeMode {
    pub const fn toggle(self) -> Self {
        match self {
            Self::Dark => Self::Light,
            Self::Light => Self::Dark,
        }
    }

    pub const fn label(self) -> &'static str {
        match self {
            Self::Dark => "Sombre",
            Self::Light => "Clair",
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Accent {
    Blue,
    Purple,
    Green,
    Coral,
}

impl Accent {
    pub const ALL: [Accent; 4] = [Self::Blue, Self::Purple, Self::Green, Self::Coral];

    pub const fn color(self, mode: ThemeMode) -> Rgb {
        match (mode, self) {
            (ThemeMode::Dark, Self::Blue) => Rgb::hex(0x0a84ff),
            (ThemeMode::Dark, Self::Purple) => Rgb::hex(0xbf5af2),
            (ThemeMode::Dark, Self::Green) => Rgb::hex(0x30d158),
            (ThemeMode::Dark, Self::Coral) => Rgb::hex(0xff453a),
            (ThemeMode::Light, Self::Blue) => Rgb::hex(0x007aff),
            (ThemeMode::Light, Self::Purple) => Rgb::hex(0xaf52de),
            (ThemeMode::Light, Self::Green) => Rgb::hex(0x248a3d),
            (ThemeMode::Light, Self::Coral) => Rgb::hex(0xff3b30),
        }
    }

    pub const fn label(self) -> &'static str {
        match self {
            Self::Blue => "Bleu",
            Self::Purple => "Violet",
            Self::Green => "Émeraude",
            Self::Coral => "Corail",
        }
    }

    pub fn next(self) -> Self {
        let i = self as usize;
        Self::ALL[(i + 1) % Self::ALL.len()]
    }
}

#[derive(Clone, Copy, Debug)]
pub struct Theme {
    pub mode: ThemeMode,
    pub accent: Accent,
    /// Flat desktop canvas — deliberately no wallpaper.
    pub canvas: Rgb,
    pub canvas_gradient: Rgb,
    pub bar: Rgb,
    pub surface: Rgb,
    pub surface_alt: Rgb,
    pub titlebar: Rgb,
    pub border: Rgb,
    pub separator: Rgb,
    pub text: Rgb,
    pub text_muted: Rgb,
    pub button: Rgb,
    pub button_hover: Rgb,
    pub shadow: Rgb,
    pub accent_color: Rgb,
    pub accent_text: Rgb,
}

impl Theme {
    pub const fn new(mode: ThemeMode, accent: Accent) -> Self {
        let accent_color = accent.color(mode);
        let (canvas, canvas_gradient, bar, surface, surface_alt, titlebar, border,
             separator, text, text_muted, button, button_hover, shadow, accent_text) =
            match mode {
                ThemeMode::Dark => (
                    Rgb::hex(0x161618), // almost-black neutral canvas
                    Rgb::hex(0x1d1d21),
                    Rgb::hex(0x202024),
                    Rgb::hex(0x26262a),
                    Rgb::hex(0x2e2e33),
                    Rgb::hex(0x2b2b30),
                    Rgb::hex(0x424247),
                    Rgb::hex(0x38383d),
                    Rgb::hex(0xf5f5f7),
                    Rgb::hex(0x98989f),
                    Rgb::hex(0x35353b),
                    Rgb::hex(0x42424a),
                    Rgb::hex(0x000000),
                    Rgb::hex(0xffffff),
                ),
                ThemeMode::Light => (
                    Rgb::hex(0xe9e9ee),
                    Rgb::hex(0xf1f1f5),
                    Rgb::hex(0xf6f6f9),
                    Rgb::hex(0xffffff),
                    Rgb::hex(0xf2f2f6),
                    Rgb::hex(0xfafafc),
                    Rgb::hex(0xd2d2da),
                    Rgb::hex(0xe4e4ea),
                    Rgb::hex(0x1d1d1f),
                    Rgb::hex(0x6e6e75),
                    Rgb::hex(0xebebf0),
                    Rgb::hex(0xdcdce4),
                    Rgb::hex(0x2c2c3a),
                    Rgb::hex(0xffffff),
                ),
            };
        Self {
            mode,
            accent,
            canvas,
            canvas_gradient,
            bar,
            surface,
            surface_alt,
            titlebar,
            border,
            separator,
            text,
            text_muted,
            button,
            button_hover,
            shadow,
            accent_color,
            accent_text,
        }
    }

    /// Traffic-light dots in the titlebar (close, minimize, maximize).
    pub const fn traffic_dots(&self) -> [Rgb; 3] {
        match self.mode {
            ThemeMode::Dark => [
                Rgb::hex(0xff5f57),
                Rgb::hex(0xfebc2e),
                Rgb::hex(0x28c840),
            ],
            ThemeMode::Light => [
                Rgb::hex(0xff5f57),
                Rgb::hex(0xfebc2e),
                Rgb::hex(0x28c840),
            ],
        }
    }
}

impl Default for Theme {
    fn default() -> Self {
        Self::new(ThemeMode::Dark, Accent::Blue)
    }
}
