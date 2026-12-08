//! Resolves a `ThemeMode` + the OS light/dark preference into a flat
//! colour palette the window reads.
//!
//! Values mirror `design/tokens.json`. Change one here, change the other
//! there — keeping them in sync is a build-time concern; a runtime
//! generator would hide drift.

// `palette` is consumed by the Settings surface that lands in a later
// change in this series; keep the module compiling until the window
// wires it in.
#![allow(
    dead_code,
    reason = "surface is wired into Settings · General by the Freya window pass; keeping the module compilable in the meantime"
)]

/// The theme the window is set to. `System` resolves to [`ResolvedTheme::Light`]
/// or [`ResolvedTheme::Dark`] at render time against the OS preference.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum ThemeMode {
    /// Follow the OS light / dark preference.
    #[default]
    System,
    Light,
    Dark,
    HcLight,
    HcDark,
}

/// 8-bit RGB. Freya accepts `(u8, u8, u8)` straight into its builders,
/// so no conversion is needed at call sites.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct Rgb(pub u8, pub u8, pub u8);

impl From<Rgb> for (u8, u8, u8) {
    fn from(c: Rgb) -> Self {
        (c.0, c.1, c.2)
    }
}

macro_rules! rgb {
    ($r:expr, $g:expr, $b:expr) => {
        Rgb($r, $g, $b)
    };
}

/// Semantic colour tokens the window renders with. Component code reads
/// `fg_default`, `bg_canvas`, etc. — never a hex value directly.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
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
    pub border: Rgb,
    pub border_strong: Rgb,
    pub focus_ring: Rgb,
    pub signal_ready: Rgb,
    pub signal_warn: Rgb,
    pub signal_error: Rgb,
    pub signal_cast: Rgb,
}

/// The resolved mode a `Palette` was built for. `System` is never the
/// answer: it resolves to `Light` or `Dark` at lookup time.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum ResolvedTheme {
    Light,
    Dark,
    HcLight,
    HcDark,
}

impl ResolvedTheme {
    /// Dark, high-contrast dark and AMOLED all read as dark surfaces for
    /// the purposes of OS chrome and media.
    #[must_use]
    pub const fn is_dark(self) -> bool {
        matches!(self, Self::Dark | Self::HcDark)
    }
}

/// Resolve the configured `mode` against an observed OS preference. The
/// OS flag only matters when the user picked `System`.
#[must_use]
pub const fn resolve(mode: ThemeMode, os_prefers_dark: bool) -> ResolvedTheme {
    match mode {
        ThemeMode::System => {
            if os_prefers_dark {
                ResolvedTheme::Dark
            } else {
                ResolvedTheme::Light
            }
        }
        ThemeMode::Light => ResolvedTheme::Light,
        ThemeMode::Dark => ResolvedTheme::Dark,
        ThemeMode::HcLight => ResolvedTheme::HcLight,
        ThemeMode::HcDark => ResolvedTheme::HcDark,
    }
}

/// Palette for a resolved theme.
#[must_use]
pub const fn palette(theme: ResolvedTheme) -> Palette {
    match theme {
        ResolvedTheme::Light => LIGHT,
        ResolvedTheme::Dark => DARK,
        ResolvedTheme::HcLight => HC_LIGHT,
        ResolvedTheme::HcDark => HC_DARK,
    }
}

// ── Global resolved theme ─────────────────────────────────────────
//
// The main process resolves the user's chosen mode once at boot and
// writes it here; standalone top-levels (picker, Settings) read it
// without needing to re-open the data-store. Later changes from
// Settings call [`set_current`] again so new top-levels spawned after
// pick up the new palette.

use std::sync::atomic::{AtomicU8, Ordering};

static CURRENT: AtomicU8 = AtomicU8::new(THEME_SENTINEL_UNSET);

const THEME_SENTINEL_UNSET: u8 = 255;
const THEME_LIGHT_CODE: u8 = 0;
const THEME_DARK_CODE: u8 = 1;
const THEME_HC_LIGHT_CODE: u8 = 2;
const THEME_HC_DARK_CODE: u8 = 3;

const fn encode(theme: ResolvedTheme) -> u8 {
    match theme {
        ResolvedTheme::Light => THEME_LIGHT_CODE,
        ResolvedTheme::Dark => THEME_DARK_CODE,
        ResolvedTheme::HcLight => THEME_HC_LIGHT_CODE,
        ResolvedTheme::HcDark => THEME_HC_DARK_CODE,
    }
}

const fn decode(code: u8) -> Option<ResolvedTheme> {
    match code {
        THEME_LIGHT_CODE => Some(ResolvedTheme::Light),
        THEME_DARK_CODE => Some(ResolvedTheme::Dark),
        THEME_HC_LIGHT_CODE => Some(ResolvedTheme::HcLight),
        THEME_HC_DARK_CODE => Some(ResolvedTheme::HcDark),
        _ => None,
    }
}

/// Record the theme the main window was launched with. Subsequent
/// `current()` calls return the matching palette instead of the
/// fallback [`DARK`]. Called from `main` and from the Settings `General`
/// tab when the user switches modes.
pub fn set_current(theme: ResolvedTheme) {
    CURRENT.store(encode(theme), Ordering::Relaxed);
}

/// The palette standalone windows (picker, Settings) render with.
/// Falls back to [`DARK`] before `main` has set one.
#[must_use]
pub fn current_palette() -> Palette {
    decode(CURRENT.load(Ordering::Relaxed)).map_or(DARK, palette)
}

// ---------------------------------------------------------------- primitives
const IRON_50: Rgb = rgb!(0xF6, 0xF1, 0xEC);
const IRON_100: Rgb = rgb!(0xE8, 0xDE, 0xD2);
const IRON_300: Rgb = rgb!(0xB0, 0xA0, 0x90);
const IRON_500: Rgb = rgb!(0x6C, 0x5D, 0x4E);
const IRON_700: Rgb = rgb!(0x3A, 0x31, 0x28);
const IRON_900: Rgb = rgb!(0x1C, 0x18, 0x14);

const EMBER_300: Rgb = rgb!(0xE8, 0x80, 0x57);
const EMBER_500: Rgb = rgb!(0xC8, 0x5A, 0x2D);
const EMBER_700: Rgb = rgb!(0x8A, 0x3B, 0x1A);

const STEEL_50: Rgb = rgb!(0xF2, 0xF5, 0xF8);
const STEEL_400: Rgb = rgb!(0x9A, 0xA4, 0xB1);
const STEEL_500: Rgb = rgb!(0x5F, 0x6B, 0x78);
const STEEL_600: Rgb = rgb!(0x26, 0x2C, 0x35);
const STEEL_700: Rgb = rgb!(0x1D, 0x23, 0x2C);
const STEEL_800: Rgb = rgb!(0x16, 0x1B, 0x22);
const STEEL_900: Rgb = rgb!(0x0E, 0x12, 0x18);

const WHITE: Rgb = rgb!(0xFF, 0xFF, 0xFF);
const BLACK: Rgb = rgb!(0x00, 0x00, 0x00);
const PAPER_OFF: Rgb = rgb!(0xF9, 0xF6, 0xF1);
const INK_OFF: Rgb = rgb!(0x05, 0x05, 0x05);

const SIGNAL_READY: Rgb = rgb!(0x4F, 0x8F, 0x6B);
const SIGNAL_WARN: Rgb = rgb!(0xC8, 0x9A, 0x2D);
const SIGNAL_ERROR: Rgb = rgb!(0xB7, 0x31, 0x1F);
const SIGNAL_CAST: Rgb = EMBER_500;

// ---------------------------------------------------------------- semantic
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
    border: IRON_100,
    border_strong: IRON_300,
    focus_ring: EMBER_500,
    signal_ready: SIGNAL_READY,
    signal_warn: SIGNAL_WARN,
    signal_error: SIGNAL_ERROR,
    signal_cast: SIGNAL_CAST,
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
    border: STEEL_600,
    border_strong: STEEL_500,
    focus_ring: EMBER_300,
    signal_ready: SIGNAL_READY,
    signal_warn: SIGNAL_WARN,
    signal_error: SIGNAL_ERROR,
    signal_cast: SIGNAL_CAST,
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
    border: BLACK,
    border_strong: BLACK,
    focus_ring: EMBER_700,
    signal_ready: SIGNAL_READY,
    signal_warn: SIGNAL_WARN,
    signal_error: SIGNAL_ERROR,
    signal_cast: EMBER_700,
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
    border: WHITE,
    border_strong: WHITE,
    focus_ring: EMBER_300,
    signal_ready: SIGNAL_READY,
    signal_warn: SIGNAL_WARN,
    signal_error: SIGNAL_ERROR,
    signal_cast: EMBER_300,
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
    fn hc_light_fg_is_pure_black_for_max_contrast() {
        let p = palette(ResolvedTheme::HcLight);
        assert_eq!(p.fg_default, Rgb(0, 0, 0));
        assert_eq!(p.border, Rgb(0, 0, 0));
    }

    #[test]
    fn hc_dark_fg_is_pure_white_for_max_contrast() {
        let p = palette(ResolvedTheme::HcDark);
        assert_eq!(p.fg_default, Rgb(0xFF, 0xFF, 0xFF));
        assert_eq!(p.bg_canvas, Rgb(0, 0, 0));
    }

    #[test]
    fn every_dark_theme_reports_dark() {
        assert!(ResolvedTheme::Dark.is_dark());
        assert!(ResolvedTheme::HcDark.is_dark());
        assert!(!ResolvedTheme::Light.is_dark());
        assert!(!ResolvedTheme::HcLight.is_dark());
    }

    #[test]
    fn every_theme_mode_resolves_to_a_palette() {
        for mode in [
            ThemeMode::System,
            ThemeMode::Light,
            ThemeMode::Dark,
            ThemeMode::HcLight,
            ThemeMode::HcDark,
        ] {
            let p = palette(resolve(mode, false));
            assert_ne!(p.fg_default, p.bg_canvas, "fg must differ from bg");
        }
    }
}
