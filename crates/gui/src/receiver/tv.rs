//! The reception screen's 10-foot look: always dark, sized against the
//! 1200 × 720 frames it was drawn on and scaled with the window's shorter
//! side (so a portrait screen gets the sizes of its landscape twin), text
//! never under 24 px at 1080p, and a 5 % safe margin.

use freya::prelude::*;

use crate::theme::Rgb;

/// Design frame height (its shorter side) every size below is measured
/// against.
const FRAME_HEIGHT: f32 = 720.;
/// Smallest design text size: 16 px on the 720 frame is 24 px at 1080p.
const MIN_TEXT: f32 = 16.;
/// Safe margin, as a share of the screen's width and height.
pub const SAFE: f32 = 0.05;

pub const CANVAS: Rgb = Rgb(0x0E, 0x12, 0x18);
pub const TRUE_BLACK: Rgb = Rgb(0, 0, 0);
pub const TEXT: Rgb = Rgb(0xF6, 0xF1, 0xEC);
pub const MUTED: Rgb = Rgb(0x9A, 0xA4, 0xB1);
pub const CARD: Rgb = Rgb(0x16, 0x1B, 0x22);
pub const ACCENT: Rgb = Rgb(0xC8, 0x5A, 0x2D);
/// The PIN digits.
pub const CODE: Rgb = Rgb(0xE8, 0x80, 0x57);
/// The countdown strip under Accept.
pub const TIMER: Rgb = Rgb(0xF2, 0xB4, 0x9A);
pub const SECONDARY: Rgb = Rgb(0x23, 0x2A, 0x33);
pub const WHITE: Rgb = Rgb(0xFF, 0xFF, 0xFF);
/// Dim over the picture behind a card (0.6).
pub const DIM_ALPHA: u8 = 153;

/// Sizes of one screen: design pixels times the window's scale.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Tv {
    scale: f32,
    width: f32,
    height: f32,
}

impl Tv {
    /// The scale of a `width × height` screen.
    #[must_use]
    pub fn new(width: f32, height: f32) -> Self {
        Self {
            scale: (width.min(height) / FRAME_HEIGHT).max(0.25),
            width,
            height,
        }
    }

    /// A design length on this screen.
    #[must_use]
    pub fn px(self, design: f32) -> f32 {
        design * self.scale
    }

    /// A design text size on this screen, raised to the 10-foot minimum.
    #[must_use]
    pub fn text(self, design: f32) -> f32 {
        design.max(MIN_TEXT) * self.scale
    }

    /// The screen's size.
    #[must_use]
    pub fn size(self) -> (f32, f32) {
        (self.width, self.height)
    }

    /// The safe margin at the sides.
    #[must_use]
    pub fn margin_x(self) -> f32 {
        self.width * SAFE
    }

    /// The safe margin at the top and bottom.
    #[must_use]
    pub fn margin_y(self) -> f32 {
        self.height * SAFE
    }
}

/// The screen's size from its root rect, before the first layout the
/// design frame.
pub fn use_tv() -> (Tv, impl Fn(Event<SizedEventData>) + Clone + 'static) {
    let size = use_state(|| (1200_f32, FRAME_HEIGHT));
    let (w, h) = *size.read();
    let on_sized = move |e: Event<SizedEventData>| {
        let mut size = size;
        let area = e.area;
        let next = (area.width(), area.height());
        if next.0 > 0. && next.1 > 0. {
            size.set_if_modified(next);
        }
    };
    (Tv::new(w, h), on_sized)
}

/// Single-line Inter text at a 10-foot size.
pub fn label(
    tv: Tv,
    content: impl Into<std::borrow::Cow<'static, str>>,
    design: f32,
    color: Rgb,
) -> Label {
    crate::ui::text(content, tv.text(design), color)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn text_is_at_least_24px_at_1080p() {
        let tv = Tv::new(1920., 1080.);
        assert!((tv.text(13.) - 24.).abs() < f32::EPSILON);
        assert!((tv.text(120.) - 180.).abs() < f32::EPSILON);
        assert!((tv.px(20.) - 30.).abs() < f32::EPSILON);
        assert!((tv.margin_x() - 96.).abs() < f32::EPSILON);
    }

    #[test]
    fn a_portrait_screen_scales_like_its_landscape_twin() {
        let (portrait, landscape) = (Tv::new(1080., 1920.), Tv::new(1920., 1080.));
        assert!((portrait.px(20.) - landscape.px(20.)).abs() < f32::EPSILON);
        assert!((portrait.text(48.) - landscape.text(48.)).abs() < f32::EPSILON);
    }
}
