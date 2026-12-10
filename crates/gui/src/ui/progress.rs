use freya::prelude::*;

use crate::theme::Rgb;

/// A 4 px rounded track with a left-anchored fill. `fraction` is clamped
/// to `0..=1`.
pub fn progress_bar(track: Rgb, fill: Rgb, fraction: f32, width: Size) -> Rect {
    let fraction = fraction.clamp(0., 1.);
    rect()
        .width(width)
        .height(Size::px(4.))
        .corner_radius(2.)
        .background(Color::from(track))
        .child(
            rect()
                .width(Size::percent(fraction * 100.))
                .height(Size::fill())
                .corner_radius(2.)
                .background(Color::from(fill)),
        )
}
