use std::borrow::Cow;

use freya::prelude::*;

use super::text;
use crate::theme::{Palette, Rgb, radius, size};

/// What a chip says: the live `CAST` badge, a neutral codec or protocol
/// tag, or a state.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum ChipTone {
    Accent,
    Neutral,
    Warn,
    Error,
    Ready,
}

impl ChipTone {
    const fn colors(self, p: &Palette) -> (Rgb, Rgb) {
        match self {
            Self::Accent => (p.accent, p.fg_on_accent),
            Self::Neutral => (p.bg_surface_alt, p.fg_default),
            Self::Warn => (p.signal_warn, p.fg_on_accent),
            Self::Error => (p.signal_error, p.fg_on_accent),
            Self::Ready => (p.signal_ready, p.fg_on_accent),
        }
    }
}

/// A 24 px pill with 10 px side padding and an 11 px label.
pub struct Chip;

impl Chip {
    pub fn pill(p: &Palette, tone: ChipTone, label: impl Into<Cow<'static, str>>) -> Rect {
        Self::sized(p, tone, label, 24., size::CAPTION)
    }

    /// Fixed-geometry badge (permission matrix `GRANTED` pills: 140×28,
    /// protocol card `LIVE` badges: 80×20).
    pub fn badge(
        p: &Palette,
        tone: ChipTone,
        label: impl Into<Cow<'static, str>>,
        width: f32,
        height: f32,
        font_size: f32,
    ) -> Rect {
        let (bg, fg) = tone.colors(p);
        rect()
            .width(Size::px(width))
            .height(Size::px(height))
            .corner_radius(radius::PILL)
            .background(Color::from(bg))
            .padding(Gaps::new(0., 12., 0., 12.))
            .main_align(Alignment::Center)
            .child(text(label, font_size, fg))
    }

    pub fn sized(
        p: &Palette,
        tone: ChipTone,
        label: impl Into<Cow<'static, str>>,
        height: f32,
        font_size: f32,
    ) -> Rect {
        let (bg, fg) = tone.colors(p);
        rect()
            .height(Size::px(height))
            .corner_radius(radius::PILL)
            .background(Color::from(bg))
            .padding(Gaps::new(0., 10., 0., 10.))
            .main_align(Alignment::Center)
            .child(text(label, font_size, fg))
    }
}
