//! The tray glyph, rasterised from the brand's 16-unit tray outline so
//! the build needs no image files or SVG renderer.

use freya::tray::Icon;

use crate::theme::{ResolvedTheme, Rgb};

/// Which tray glyph shows.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum IconState {
    /// Idle, searching or offline: the neutral glyph.
    #[default]
    Idle,
    /// A stream runs: the glyph with the ember dot.
    Live,
    /// Something needs the user (a failed stream, an incoming cast).
    Attention,
}

/// Pixel side of the rasterised icon. Shells scale it to their bar.
const SIDE: u16 = 32;
/// Samples per pixel axis; 4 × 4 gives smooth edges at tray sizes.
const SUPERSAMPLE: u16 = 4;

/// The `F` mark of `assets/brand/icon/tray/ferricast-tray-mono.svg` in its
/// 16-unit view box.
const GLYPH: [(f32, f32); 10] = [
    (3.5, 3.),
    (13., 3.),
    (10.5, 5.5),
    (7., 5.5),
    (7., 7.),
    (10.5, 7.),
    (8.5, 9.),
    (7., 9.),
    (7., 13.),
    (3.5, 13.),
];
/// Status dot of the live and attention variants.
const DOT: (f32, f32, f32) = (12.5, 12.5, 2.);

impl IconState {
    /// Mark and dot colours. The mark uses the dark theme's muted ink, a
    /// mid grey that reads on light and dark panels alike.
    fn colors(self) -> (Rgb, Option<Rgb>) {
        let p = ResolvedTheme::Dark.palette();
        match self {
            Self::Idle => (p.fg_muted, None),
            Self::Live => (p.fg_muted, Some(p.signal_cast)),
            Self::Attention => (p.fg_muted, Some(p.signal_error)),
        }
    }

    /// RGBA pixels, `SIDE` × `SIDE`, straight alpha.
    #[must_use]
    pub fn rgba(self) -> Vec<u8> {
        let (mark, dot) = self.colors();
        let scale = 16. / f32::from(SIDE);
        let step = 1. / f32::from(SUPERSAMPLE);
        let samples = f32::from(SUPERSAMPLE * SUPERSAMPLE);
        (0..SIDE)
            .flat_map(|py| (0..SIDE).map(move |px| (f32::from(px), f32::from(py))))
            .flat_map(|(px, py)| {
                let (mut on_mark, mut on_dot) = (0_u16, 0_u16);
                for sy in 0..SUPERSAMPLE {
                    for sx in 0..SUPERSAMPLE {
                        let x = (px + (f32::from(sx) + 0.5) * step) * scale;
                        let y = (py + (f32::from(sy) + 0.5) * step) * scale;
                        if dot.is_some() && in_circle(x, y) {
                            on_dot += 1;
                        } else if in_polygon(x, y) {
                            on_mark += 1;
                        }
                    }
                }
                let color = match dot {
                    Some(dot) if on_dot >= on_mark && on_dot > 0 => dot,
                    _ => mark,
                };
                let coverage = f32::from(on_mark + on_dot) / samples;
                #[expect(
                    clippy::cast_possible_truncation,
                    clippy::cast_sign_loss,
                    reason = "coverage is in 0..=1, so the alpha is in 0..=255"
                )]
                let alpha = (coverage * 255.).round() as u8;
                [color.0, color.1, color.2, alpha]
            })
            .collect()
    }

    /// The icon handed to `tray-icon`.
    #[must_use]
    pub fn icon(self) -> Option<Icon> {
        Icon::from_rgba(self.rgba(), u32::from(SIDE), u32::from(SIDE))
            .inspect_err(|e| tracing::warn!(%e, "tray icon"))
            .ok()
    }
}

/// The rounded square of a stop control, in the 16-unit view box.
const STOP: (f32, f32, f32) = (3.5, 12.5, 2.);

/// The red stop square the menu shows beside `Stop casting to …`.
#[must_use]
pub fn stop_glyph() -> Option<freya::tray::menu::Icon> {
    let color = ResolvedTheme::Dark.palette().signal_error;
    freya::tray::menu::Icon::from_rgba(raster(color, in_stop), u32::from(SIDE), u32::from(SIDE))
        .inspect_err(|e| tracing::warn!(%e, "tray menu icon"))
        .ok()
}

/// `SIDE` × `SIDE` RGBA pixels of the shape `inside` tells, in `color`
/// with antialiased edges.
fn raster(color: Rgb, inside: fn(f32, f32) -> bool) -> Vec<u8> {
    let scale = 16. / f32::from(SIDE);
    let step = 1. / f32::from(SUPERSAMPLE);
    let samples = f32::from(SUPERSAMPLE * SUPERSAMPLE);
    (0..SIDE)
        .flat_map(|py| (0..SIDE).map(move |px| (f32::from(px), f32::from(py))))
        .flat_map(|(px, py)| {
            let mut covered = 0_u16;
            for sy in 0..SUPERSAMPLE {
                for sx in 0..SUPERSAMPLE {
                    let x = (px + (f32::from(sx) + 0.5) * step) * scale;
                    let y = (py + (f32::from(sy) + 0.5) * step) * scale;
                    if inside(x, y) {
                        covered += 1;
                    }
                }
            }
            #[expect(
                clippy::cast_possible_truncation,
                clippy::cast_sign_loss,
                reason = "coverage is in 0..=1, so the alpha is in 0..=255"
            )]
            let alpha = (f32::from(covered) / samples * 255.).round() as u8;
            [color.0, color.1, color.2, alpha]
        })
        .collect()
}

/// Inside [`STOP`]: a square with rounded corners.
fn in_stop(x: f32, y: f32) -> bool {
    let (from, to, radius) = STOP;
    let cx = x.clamp(from + radius, to - radius);
    let cy = y.clamp(from + radius, to - radius);
    (from..=to).contains(&x)
        && (from..=to).contains(&y)
        && (x - cx).powi(2) + (y - cy).powi(2) <= radius * radius
}

/// Even-odd rule against [`GLYPH`].
fn in_polygon(x: f32, y: f32) -> bool {
    let mut inside = false;
    let mut previous = GLYPH[GLYPH.len() - 1];
    for point in GLYPH {
        let ((x1, y1), (x2, y2)) = (previous, point);
        if (y1 > y) != (y2 > y) && x < (x2 - x1) * (y - y1) / (y2 - y1) + x1 {
            inside = !inside;
        }
        previous = point;
    }
    inside
}

fn in_circle(x: f32, y: f32) -> bool {
    let (cx, cy, r) = DOT;
    (x - cx).powi(2) + (y - cy).powi(2) <= r * r
}

#[cfg(test)]
mod tests {
    use super::*;

    fn pixel(rgba: &[u8], x: usize, y: usize) -> [u8; 4] {
        let i = (y * usize::from(SIDE) + x) * 4;
        [rgba[i], rgba[i + 1], rgba[i + 2], rgba[i + 3]]
    }

    #[test]
    fn stop_glyph_is_a_rounded_square() {
        let rgba = raster(Rgb(255, 0, 0), in_stop);
        // The centre is filled, the corners of the square are not.
        assert_eq!(pixel(&rgba, 16, 16)[3], 255);
        assert_eq!(pixel(&rgba, 7, 7)[3], 0);
        assert_eq!(pixel(&rgba, 1, 16)[3], 0);
    }

    #[test]
    fn idle_icon_draws_the_mark_and_leaves_the_corner_clear() {
        let rgba = IconState::Idle.rgba();
        assert_eq!(rgba.len(), usize::from(SIDE) * usize::from(SIDE) * 4);
        // Inside the stem of the F (x 3.5..7, y 3..13 in view units).
        assert_eq!(pixel(&rgba, 10, 20)[3], 255);
        assert_eq!(pixel(&rgba, 0, 0)[3], 0);
        // No dot while idle.
        assert_eq!(pixel(&rgba, 25, 25)[3], 0);
    }

    #[test]
    fn live_icon_adds_the_ember_dot() {
        let rgba = IconState::Live.rgba();
        let ember = ResolvedTheme::Dark.palette().signal_cast;
        assert_eq!(pixel(&rgba, 25, 25), [ember.0, ember.1, ember.2, 255]);
    }
}
