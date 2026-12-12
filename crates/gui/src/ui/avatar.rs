use std::borrow::Cow;

use freya::prelude::*;

use super::text;
use crate::theme::{Palette, radius, size};

/// The rounded protocol tile in front of a device: `CC`, `AP`, `MC`, `FR`,
/// or `LV` on ember while casting.
pub struct Avatar;

impl Avatar {
    /// 40×40 tile of the window rows.
    pub fn window(p: &Palette, code: impl Into<Cow<'static, str>>, live: bool) -> Rect {
        Self::sized(p, code, live, 40., radius::SM)
    }

    /// 28×28 tile of the compact tray rows.
    pub fn compact(p: &Palette, code: impl Into<Cow<'static, str>>, live: bool) -> Rect {
        Self::sized(p, code, live, 28., 6.)
    }

    fn sized(
        p: &Palette,
        code: impl Into<Cow<'static, str>>,
        live: bool,
        side: f32,
        corner: f32,
    ) -> Rect {
        let (bg, fg) = if live {
            (p.accent, p.fg_on_accent)
        } else {
            (p.bg_surface_alt, p.fg_default)
        };
        rect()
            .width(Size::px(side))
            .height(Size::px(side))
            .corner_radius(corner)
            .background(Color::from(bg))
            .center()
            .child(text(
                code,
                if side > 32. {
                    size::CAPTION
                } else {
                    size::MICRO
                },
                fg,
            ))
    }
}
