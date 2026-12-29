//! "Atelier" dual theme: warm paper light and warm ink dark, with a restrained
//! editorial palette and selectable accents. No glossy macOS-like tokens.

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
    pub const ALL: [Accent; 4] = [Self::Coral, Self::Blue, Self::Purple, Self::Green];

    pub const fn color(self, mode: ThemeMode) -> Rgb {
        match (mode, self) {
            // Restrained ink/earth tones rather than saturated system colours.
            (ThemeMode::Light, Self::Blue) => Rgb::hex(0x33587f),
            (ThemeMode::Light, Self::Purple) => Rgb::hex(0x6e447e),
            (ThemeMode::Light, Self::Green) => Rgb::hex(0x3a6649),
            (ThemeMode::Light, Self::Coral) => Rgb::hex(0xbc4529),
            (ThemeMode::Dark, Self::Blue) => Rgb::hex(0x7c9cc4),
            (ThemeMode::Dark, Self::Purple) => Rgb::hex(0xb58ac9),
            (ThemeMode::Dark, Self::Green) => Rgb::hex(0x7fa88b),
            (ThemeMode::Dark, Self::Coral) => Rgb::hex(0xe8643e),
        }
    }

    pub const fn label(self) -> &'static str {
        match self {
            Self::Blue => "Encre",
            Self::Purple => "Prune",
            Self::Green => "Forêt",
            Self::Coral => "Vermillon",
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
                // Warm ink: charcoal with brown undertones.
                ThemeMode::Dark => (
                    Rgb::hex(0x161411),
                    Rgb::hex(0x191713),
                    Rgb::hex(0x201d18),
                    Rgb::hex(0x23201b),
                    Rgb::hex(0x2d2922),
                    Rgb::hex(0x1e1b17),
                    Rgb::hex(0x4a4237),
                    Rgb::hex(0x373129),
                    Rgb::hex(0xf2ebdf),
                    Rgb::hex(0xa39887),
                    Rgb::hex(0x2e2a22),
                    Rgb::hex(0x3a342a),
                    Rgb::hex(0x000000),
                    Rgb::hex(0x1a130e),
                ),
                // Warm paper: uncoated off-white with sepia ink.
                ThemeMode::Light => (
                    Rgb::hex(0xe9e1d3),
                    Rgb::hex(0xe2d9c9),
                    Rgb::hex(0xf5f0e7),
                    Rgb::hex(0xfcf9f3),
                    Rgb::hex(0xf1ebe0),
                    Rgb::hex(0xf5f0e7),
                    Rgb::hex(0xa99d8b),
                    Rgb::hex(0xd9d0c1),
                    Rgb::hex(0x1f1b16),
                    Rgb::hex(0x726758),
                    Rgb::hex(0xeee7da),
                    Rgb::hex(0xe3d9c8),
                    Rgb::hex(0x4a3b2b),
                    Rgb::hex(0xfff9f1),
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

    /// Monochrome glyph colour used by window controls.
    pub const fn control_glyph(&self) -> Rgb {
        self.text_muted
    }
}

impl Default for Theme {
    fn default() -> Self {
        Self::new(ThemeMode::Light, Accent::Coral)
    }
}
