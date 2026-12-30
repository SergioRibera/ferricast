//! Design tokens: colour palettes per theme, type scale, radii, spacing
//! and motion.
//!
//! Values mirror `design/tokens.json`. Change one here, change the other
//! there.

use freya::prelude::Color;

/// The theme the user picked. `System` resolves to [`ResolvedTheme::Light`]
/// or [`ResolvedTheme::Dark`] against the OS preference.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
#[serde(from = "String", into = "String")]
pub enum ThemeMode {
    #[default]
    System,
    Light,
    Dark,
    HcLight,
    HcDark,
}

impl ThemeMode {
    pub const ALL: [Self; 5] = [
        Self::System,
        Self::Light,
        Self::Dark,
        Self::HcLight,
        Self::HcDark,
    ];

    #[must_use]
    pub const fn label(self) -> &'static str {
        match self {
            Self::System => "Follow system",
            Self::Light => "Light",
            Self::Dark => "Dark",
            Self::HcLight => "High contrast light",
            Self::HcDark => "High contrast dark",
        }
    }
}

/// 8-bit RGB. Converts into Freya's [`Color`] at the call site.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct Rgb(pub u8, pub u8, pub u8);

impl Rgb {
    /// The same colour with an alpha channel, for scrims and dims.
    #[must_use]
    pub const fn alpha(self, a: u8) -> Color {
        Color::from_argb(a, self.0, self.1, self.2)
    }
}

impl From<Rgb> for (u8, u8, u8) {
    fn from(c: Rgb) -> Self {
        (c.0, c.1, c.2)
    }
}

impl From<Rgb> for Color {
    fn from(c: Rgb) -> Self {
        Self::from_rgb(c.0, c.1, c.2)
    }
}

/// 8-bit RGB with alpha, stored as `#RRGGBBAA` (a user-picked colour).
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Hash)]
pub struct Rgba {
    pub r: u8,
    pub g: u8,
    pub b: u8,
    pub a: u8,
}

impl Rgba {
    #[must_use]
    pub const fn new(r: u8, g: u8, b: u8, a: u8) -> Self {
        Self { r, g, b, a }
    }

    /// The colour without its alpha.
    #[must_use]
    pub const fn rgb(self) -> Rgb {
        Rgb(self.r, self.g, self.b)
    }

    /// `#RRGGBB`, upper case.
    #[must_use]
    pub fn hex(self) -> String {
        format!("#{:02X}{:02X}{:02X}", self.r, self.g, self.b)
    }

    /// `#RRGGBB` or `#RRGGBBAA`, the `#` optional; `None` for anything
    /// else.
    #[must_use]
    pub fn parse(text: &str) -> Option<Self> {
        let digits = text.trim().trim_start_matches('#');
        if !digits.is_ascii() || !matches!(digits.len(), 6 | 8) {
            return None;
        }
        let byte = |at: usize| {
            digits
                .get(at..at + 2)
                .and_then(|pair| u8::from_str_radix(pair, 16).ok())
        };
        Some(Self {
            r: byte(0)?,
            g: byte(2)?,
            b: byte(4)?,
            a: if digits.len() == 8 { byte(6)? } else { 255 },
        })
    }

    /// This colour with its alpha scaled by `opacity` (0 to 1).
    #[must_use]
    pub fn faded(self, opacity: f32) -> Color {
        #[expect(
            clippy::cast_possible_truncation,
            clippy::cast_sign_loss,
            reason = "clamped to 0..=255 first"
        )]
        let a = (f32::from(self.a) * opacity.clamp(0., 1.))
            .round()
            .clamp(0., 255.) as u8;
        Color::from_argb(a, self.r, self.g, self.b)
    }
}

impl From<Rgb> for Rgba {
    fn from(Rgb(r, g, b): Rgb) -> Self {
        Self { r, g, b, a: 255 }
    }
}

impl From<Rgba> for Color {
    fn from(c: Rgba) -> Self {
        Self::from_argb(c.a, c.r, c.g, c.b)
    }
}

impl std::fmt::Display for Rgba {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(
            f,
            "#{:02X}{:02X}{:02X}{:02X}",
            self.r, self.g, self.b, self.a
        )
    }
}

impl serde::Serialize for Rgba {
    fn serialize<S: serde::Serializer>(&self, serializer: S) -> Result<S::Ok, S::Error> {
        serializer.collect_str(self)
    }
}

impl<'de> serde::Deserialize<'de> for Rgba {
    fn deserialize<D: serde::Deserializer<'de>>(deserializer: D) -> Result<Self, D::Error> {
        let text = String::deserialize(deserializer)?;
        Self::parse(&text)
            .ok_or_else(|| serde::de::Error::custom(format!("not a #RRGGBBAA colour: {text}")))
    }
}

/// Semantic colour tokens. Component code reads these, never a hex value.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Palette {
    pub bg_canvas: Rgb,
    pub bg_surface: Rgb,
    pub bg_surface_alt: Rgb,
    pub fg_default: Rgb,
    pub fg_muted: Rgb,
    pub fg_subtle: Rgb,
    pub fg_on_accent: Rgb,
    pub accent: Rgb,
    pub accent_hover: Rgb,
    pub accent_pressed: Rgb,
    /// The lighter ember used for links and actions on the inverted toast.
    pub accent_soft: Rgb,
    pub border: Rgb,
    pub border_strong: Rgb,
    pub focus_ring: Rgb,
    pub signal_ready: Rgb,
    pub signal_warn: Rgb,
    pub signal_error: Rgb,
    pub signal_cast: Rgb,
    /// Inverted surface for toasts and the Linux shell menu.
    pub inverse_bg: Rgb,
    pub inverse_fg: Rgb,
    /// Thumbnail placeholder behind captured frames.
    pub thumb: Rgb,
    /// Width of card strokes: 1 px, 2 px on the high-contrast themes.
    pub card_stroke: f32,
}

/// A theme with `System` already resolved.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum ResolvedTheme {
    Light,
    Dark,
    HcLight,
    HcDark,
}

impl ResolvedTheme {
    #[must_use]
    pub const fn palette(self) -> Palette {
        match self {
            Self::Light => LIGHT,
            Self::Dark => DARK,
            Self::HcLight => HC_LIGHT,
            Self::HcDark => HC_DARK,
        }
    }
}

/// Resolve `mode` against the OS preference, which only matters for
/// `System`.
#[must_use]
pub const fn resolve(mode: ThemeMode, os_prefers_dark: bool) -> ResolvedTheme {
    match mode {
        ThemeMode::System if os_prefers_dark => ResolvedTheme::Dark,
        ThemeMode::System | ThemeMode::Light => ResolvedTheme::Light,
        ThemeMode::Dark => ResolvedTheme::Dark,
        ThemeMode::HcLight => ResolvedTheme::HcLight,
        ThemeMode::HcDark => ResolvedTheme::HcDark,
    }
}

/// Receiver fullscreen look. `Amoled` is the true-black override for
/// OLED panels (`receiver.amoled` token set).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct ReceiverPalette {
    pub canvas: Rgb,
    pub wordmark: Rgb,
    pub host: Rgb,
    pub accent: Rgb,
    pub caption: Rgb,
    pub hint: Rgb,
}

impl ReceiverPalette {
    #[must_use]
    pub const fn for_theme(theme: ResolvedTheme, amoled: bool) -> Self {
        if amoled {
            return Self {
                canvas: BLACK,
                wordmark: WHITE,
                host: STEEL_400,
                accent: EMBER_300,
                caption: STEEL_400,
                hint: STEEL_400,
            };
        }
        let p = theme.palette();
        Self {
            canvas: p.bg_canvas,
            wordmark: p.fg_default,
            host: p.fg_muted,
            accent: p.accent,
            caption: p.fg_muted,
            hint: p.fg_muted,
        }
    }
}

// ------------------------------------------------------------------ type

/// Font family names registered with `LaunchConfig::with_font`.
pub const SANS: &str = "Inter";
pub const MONO: &str = "JetBrains Mono";

pub const SANS_BYTES: &[u8] = include_bytes!(concat!(
    env!("CARGO_MANIFEST_DIR"),
    "/assets/fonts/Inter.ttf"
));
pub const MONO_BYTES: &[u8] = include_bytes!(concat!(
    env!("CARGO_MANIFEST_DIR"),
    "/assets/fonts/JetBrainsMono-Regular.ttf"
));

/// Type scale in px. The file sets every text at weight 400 and a 1.2
/// line height.
pub mod size {
    pub const MICRO: f32 = 10.;
    pub const CAPTION: f32 = 11.;
    pub const LABEL: f32 = 12.;
    pub const BODY: f32 = 13.;
    pub const BODY_LG: f32 = 15.;
    pub const H2: f32 = 18.;
    pub const H1: f32 = 24.;
    pub const DISPLAY: f32 = 40.;
}

pub mod radius {
    pub const XS: f32 = 4.;
    pub const THUMB: f32 = 6.;
    pub const SM: f32 = 8.;
    pub const ROW: f32 = 10.;
    pub const MD: f32 = 12.;
    pub const LG: f32 = 16.;
    pub const PILL: f32 = 999.;
}

pub mod motion {
    /// Row hover, button press.
    pub const STATE_MS: u64 = 120;
    /// Popups and overlays appearing.
    pub const ENTER_MS: u64 = 180;
}

// ------------------------------------------------------------ primitives
const IRON_50: Rgb = Rgb(0xF6, 0xF1, 0xEC);
const IRON_100: Rgb = Rgb(0xE8, 0xDE, 0xD2);
const IRON_300: Rgb = Rgb(0xB0, 0xA0, 0x90);
const IRON_500: Rgb = Rgb(0x6C, 0x5D, 0x4E);
const IRON_700: Rgb = Rgb(0x3A, 0x31, 0x28);
const IRON_900: Rgb = Rgb(0x1C, 0x18, 0x14);

const EMBER_300: Rgb = Rgb(0xE8, 0x80, 0x57);
const EMBER_500: Rgb = Rgb(0xC8, 0x5A, 0x2D);
const EMBER_700: Rgb = Rgb(0x8A, 0x3B, 0x1A);

const STEEL_50: Rgb = Rgb(0xF2, 0xF5, 0xF8);
const STEEL_400: Rgb = Rgb(0x9A, 0xA4, 0xB1);
const STEEL_500: Rgb = Rgb(0x5F, 0x6B, 0x78);
const STEEL_600: Rgb = Rgb(0x26, 0x2C, 0x35);
const STEEL_700: Rgb = Rgb(0x1D, 0x23, 0x2C);
const STEEL_800: Rgb = Rgb(0x16, 0x1B, 0x22);
const STEEL_900: Rgb = Rgb(0x0E, 0x12, 0x18);

const WHITE: Rgb = Rgb(0xFF, 0xFF, 0xFF);
const BLACK: Rgb = Rgb(0x00, 0x00, 0x00);
const PAPER_OFF: Rgb = Rgb(0xF9, 0xF6, 0xF1);
const INK_OFF: Rgb = Rgb(0x05, 0x05, 0x05);

const SIGNAL_READY: Rgb = Rgb(0x4F, 0x8F, 0x6B);
const SIGNAL_WARN: Rgb = Rgb(0xC8, 0x9A, 0x2D);
const SIGNAL_ERROR: Rgb = Rgb(0xB7, 0x31, 0x1F);

// -------------------------------------------------------------- semantic
const LIGHT: Palette = Palette {
    bg_canvas: IRON_50,
    bg_surface: WHITE,
    bg_surface_alt: IRON_100,
    fg_default: IRON_900,
    fg_muted: IRON_500,
    fg_subtle: IRON_300,
    fg_on_accent: WHITE,
    accent: EMBER_500,
    accent_hover: EMBER_300,
    accent_pressed: EMBER_700,
    accent_soft: EMBER_300,
    border: IRON_100,
    border_strong: IRON_300,
    focus_ring: EMBER_500,
    signal_ready: SIGNAL_READY,
    signal_warn: SIGNAL_WARN,
    signal_error: SIGNAL_ERROR,
    signal_cast: EMBER_500,
    inverse_bg: IRON_900,
    inverse_fg: WHITE,
    thumb: STEEL_900,
    card_stroke: 1.,
};

const DARK: Palette = Palette {
    bg_canvas: STEEL_900,
    bg_surface: STEEL_800,
    bg_surface_alt: STEEL_700,
    fg_default: IRON_50,
    fg_muted: STEEL_400,
    fg_subtle: STEEL_500,
    fg_on_accent: IRON_900,
    accent: EMBER_500,
    accent_hover: EMBER_300,
    accent_pressed: EMBER_700,
    accent_soft: EMBER_300,
    border: STEEL_600,
    border_strong: STEEL_500,
    focus_ring: EMBER_300,
    signal_ready: SIGNAL_READY,
    signal_warn: SIGNAL_WARN,
    signal_error: SIGNAL_ERROR,
    signal_cast: EMBER_500,
    inverse_bg: IRON_50,
    inverse_fg: IRON_900,
    thumb: BLACK,
    card_stroke: 1.,
};

const HC_LIGHT: Palette = Palette {
    bg_canvas: WHITE,
    bg_surface: WHITE,
    bg_surface_alt: PAPER_OFF,
    fg_default: BLACK,
    fg_muted: IRON_900,
    fg_subtle: IRON_700,
    fg_on_accent: WHITE,
    accent: EMBER_700,
    accent_hover: EMBER_500,
    accent_pressed: IRON_900,
    accent_soft: EMBER_300,
    border: BLACK,
    border_strong: BLACK,
    focus_ring: EMBER_700,
    signal_ready: IRON_900,
    signal_warn: SIGNAL_WARN,
    signal_error: SIGNAL_ERROR,
    signal_cast: EMBER_700,
    inverse_bg: BLACK,
    inverse_fg: WHITE,
    thumb: STEEL_900,
    card_stroke: 2.,
};

const HC_DARK: Palette = Palette {
    bg_canvas: BLACK,
    bg_surface: INK_OFF,
    bg_surface_alt: STEEL_800,
    fg_default: WHITE,
    fg_muted: STEEL_50,
    fg_subtle: STEEL_400,
    fg_on_accent: BLACK,
    accent: EMBER_300,
    accent_hover: EMBER_500,
    accent_pressed: WHITE,
    accent_soft: EMBER_300,
    border: WHITE,
    border_strong: WHITE,
    focus_ring: EMBER_300,
    signal_ready: WHITE,
    signal_warn: SIGNAL_WARN,
    signal_error: SIGNAL_ERROR,
    signal_cast: EMBER_300,
    inverse_bg: WHITE,
    inverse_fg: BLACK,
    thumb: STEEL_900,
    card_stroke: 2.,
};

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn system_follows_os_preference() {
        assert_eq!(resolve(ThemeMode::System, false), ResolvedTheme::Light);
        assert_eq!(resolve(ThemeMode::System, true), ResolvedTheme::Dark);
    }

    #[test]
    fn explicit_theme_ignores_os() {
        assert_eq!(resolve(ThemeMode::Dark, false), ResolvedTheme::Dark);
        assert_eq!(resolve(ThemeMode::HcLight, true), ResolvedTheme::HcLight);
    }

    #[test]
    fn high_contrast_themes_use_pure_ink_and_thick_strokes() {
        let light = ResolvedTheme::HcLight.palette();
        assert_eq!(light.fg_default, BLACK);
        assert_eq!(light.border, BLACK);
        assert!((light.card_stroke - 2.).abs() < f32::EPSILON);
        let dark = ResolvedTheme::HcDark.palette();
        assert_eq!(dark.fg_default, WHITE);
        assert_eq!(dark.bg_canvas, BLACK);
    }

    #[test]
    fn amoled_receiver_is_true_black() {
        let r = ReceiverPalette::for_theme(ResolvedTheme::Dark, true);
        assert_eq!(r.canvas, BLACK);
        assert_eq!(r.accent, EMBER_300);
    }

    #[test]
    fn every_mode_resolves_to_a_readable_palette() {
        for mode in ThemeMode::ALL {
            for os_dark in [false, true] {
                let p = resolve(mode, os_dark).palette();
                assert_ne!(p.fg_default, p.bg_canvas);
            }
        }
    }
}
