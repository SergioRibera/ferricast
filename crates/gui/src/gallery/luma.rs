//! How bright each part of a picture is, so text drawn over it can be
//! kept readable wherever it sits.
//!
//! A picture is split into a grid; each cell keeps the 90th percentile of
//! its pixels' relative luminance (WCAG 2), so a few bright pixels under a
//! letter count even when the cell is dark on average. Text asks the map
//! for the brightest cell under its own rectangle, then darkens the
//! picture behind it just enough to reach the contrast it needs.

use skia_safe::{AlphaType, ColorType, Image, ImageInfo, image::CachingHint};

/// Grid size: 64 × 36 cells, 40 px squares on a 2560 × 1440 picture.
const COLS: usize = 64;
const ROWS: usize = 36;
/// Pixels sampled per side of a cell step: every other pixel and row.
const STRIDE: usize = 2;
/// Share of a cell's pixels at or under the value it keeps.
const PERCENTILE: f32 = 0.9;
/// Luminance histogram resolution.
const BINS: usize = 256;

/// WCAG 2 minimum contrast for large text: 3:1. Text on the reception
/// screen is never under 24 px at 1080p, which WCAG counts as large.
pub const MIN_CONTRAST: f32 = 3.;
/// The darkest the picture is ever made behind text.
pub const MAX_SCRIM: f32 = 0.8;

/// A rectangle in window coordinates.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Bounds {
    pub x: f32,
    pub y: f32,
    pub width: f32,
    pub height: f32,
}

/// Brightness of a picture, cell by cell.
#[derive(Clone, Debug, PartialEq)]
pub struct LumaMap {
    /// Picture size in pixels.
    width: f32,
    height: f32,
    /// Row-major, `COLS × ROWS` 90th-percentile luminances.
    cells: Vec<f32>,
}

impl LumaMap {
    /// Measure `image`. Reads every pixel back to the CPU: call it from a
    /// blocking task.
    #[must_use]
    pub fn of(image: &Image) -> Option<Self> {
        let (w, h) = (image.width(), image.height());
        let (uw, uh) = (usize::try_from(w).ok()?, usize::try_from(h).ok()?);
        if uw == 0 || uh == 0 {
            return None;
        }
        let info = ImageInfo::new((w, h), ColorType::RGBA8888, AlphaType::Unpremul, None);
        let row_bytes = uw * 4;
        let mut pixels = vec![0_u8; row_bytes * uh];
        if !image.read_pixels(&info, &mut pixels, row_bytes, (0, 0), CachingHint::Disallow) {
            return None;
        }
        Some(Self::from_rgba(&pixels, uw, uh))
    }

    /// Measure `width × height` RGBA8 pixels, row-major.
    #[must_use]
    pub fn from_rgba(pixels: &[u8], width: usize, height: usize) -> Self {
        let mut histograms = vec![[0_u32; BINS]; COLS * ROWS];
        for (i, pixel) in pixels.chunks_exact(4).enumerate() {
            let (x, y) = (i % width, i / width);
            if x % STRIDE != 0 || y % STRIDE != 0 || y >= height {
                continue;
            }
            let row = (y * ROWS / height).min(ROWS - 1);
            let col = (x * COLS / width).min(COLS - 1);
            let bin = luminance_bin(relative_luminance(pixel[0], pixel[1], pixel[2]));
            histograms[row * COLS + col][bin] += 1;
        }
        #[expect(clippy::cast_precision_loss, reason = "picture sizes fit an f32")]
        let (width, height) = (width as f32, height as f32);
        Self {
            width,
            height,
            cells: histograms.iter().map(percentile).collect(),
        }
    }

    /// The brightest cell under `text` once the picture covers a
    /// `window` (scaled to fill it, centred, overflow cropped), as the
    /// slideshow draws it.
    #[must_use]
    pub fn peak(&self, text: Bounds, window: (f32, f32)) -> f32 {
        let (win_w, win_h) = window;
        if self.width <= 0. || self.height <= 0. || win_w <= 0. || win_h <= 0. {
            return 0.;
        }
        let scale = (win_w / self.width).max(win_h / self.height);
        let off_x = (self.width * scale - win_w) / 2.;
        let off_y = (self.height * scale - win_h) / 2.;
        let to_cell = |px: f32, size: f32, count: usize| -> usize {
            #[expect(
                clippy::cast_precision_loss,
                clippy::cast_possible_truncation,
                clippy::cast_sign_loss,
                reason = "a grid of a few dozen cells, clamped into it first"
            )]
            let cell = (px / size * count as f32)
                .floor()
                .clamp(0., (count - 1) as f32) as usize;
            cell
        };
        let left = to_cell((text.x + off_x) / scale, self.width, COLS);
        let right = to_cell((text.x + text.width + off_x) / scale, self.width, COLS);
        let top = to_cell((text.y + off_y) / scale, self.height, ROWS);
        let bottom = to_cell((text.y + text.height + off_y) / scale, self.height, ROWS);
        (top..=bottom)
            .flat_map(|row| (left..=right).map(move |col| row * COLS + col))
            .filter_map(|cell| self.cells.get(cell).copied())
            .fold(0., f32::max)
    }
}

/// How dark (0 to [`MAX_SCRIM`]) a black veil over a background whose
/// brightest part is `background` must be for text of luminance `text`
/// to reach [`MIN_CONTRAST`].
///
/// The veil scales the encoded colour by `1 − alpha`, which scales
/// luminance by about `(1 − alpha)^2.2`.
#[must_use]
pub fn scrim_alpha(background: f32, text: f32) -> f32 {
    let darkest_allowed = (text + 0.05) / MIN_CONTRAST - 0.05;
    if background <= darkest_allowed || darkest_allowed <= 0. {
        return if darkest_allowed <= 0. { MAX_SCRIM } else { 0. };
    }
    let keep = (darkest_allowed / background).powf(1. / 2.2);
    (1. - keep).clamp(0., MAX_SCRIM)
}

/// WCAG 2 relative luminance of an sRGB colour.
#[must_use]
pub fn relative_luminance(r: u8, g: u8, b: u8) -> f32 {
    let linear = |c: u8| {
        let c = f32::from(c) / 255.;
        if c <= 0.040_45 {
            c / 12.92
        } else {
            ((c + 0.055) / 1.055).powf(2.4)
        }
    };
    0.2126 * linear(r) + 0.7152 * linear(g) + 0.0722 * linear(b)
}

fn luminance_bin(luminance: f32) -> usize {
    #[expect(
        clippy::cast_possible_truncation,
        clippy::cast_sign_loss,
        clippy::cast_precision_loss,
        reason = "256 bins, clamped to their range"
    )]
    let bin = (luminance.clamp(0., 1.) * (BINS - 1) as f32).round() as usize;
    bin
}

fn percentile(histogram: &[u32; BINS]) -> f32 {
    let total: u32 = histogram.iter().sum();
    if total == 0 {
        return 0.;
    }
    #[expect(
        clippy::cast_possible_truncation,
        clippy::cast_sign_loss,
        clippy::cast_precision_loss,
        reason = "a sample count, far from the limits"
    )]
    let wanted = ((total as f32) * PERCENTILE).ceil() as u32;
    let mut seen = 0;
    for (bin, count) in histogram.iter().enumerate() {
        seen += count;
        if seen >= wanted {
            #[expect(clippy::cast_precision_loss, reason = "a bin index")]
            return bin as f32 / (BINS - 1) as f32;
        }
    }
    1.
}

#[cfg(test)]
mod tests {
    use super::*;

    fn picture(width: usize, height: usize, paint: impl Fn(usize, usize) -> u8) -> LumaMap {
        let mut pixels = vec![255_u8; width * height * 4];
        for y in 0..height {
            for x in 0..width {
                let v = paint(x, y);
                let at = (y * width + x) * 4;
                pixels[at..at + 3].copy_from_slice(&[v, v, v]);
            }
        }
        LumaMap::from_rgba(&pixels, width, height)
    }

    /// WCAG 2 contrast ratio between two relative luminances.
    fn contrast(a: f32, b: f32) -> f32 {
        let (hi, lo) = if a > b { (a, b) } else { (b, a) };
        (hi + 0.05) / (lo + 0.05)
    }

    /// Text luminance of the reception screen's near-white.
    const TEXT: f32 = 0.88;

    /// Contrast text reaches over `background` after its veil.
    fn after_veil(background: f32) -> f32 {
        let veiled = background * (1. - scrim_alpha(background, TEXT)).powf(2.2);
        contrast(TEXT, veiled)
    }

    #[test]
    fn white_text_stays_readable_over_any_brightness() {
        for step in 0..=20_u8 {
            let background = f32::from(step) / 20.;
            assert!(
                after_veil(background) >= MIN_CONTRAST - 0.05,
                "background {background}: {}",
                after_veil(background)
            );
        }
    }

    #[test]
    fn dark_pictures_are_left_alone() {
        assert!(scrim_alpha(0.02, TEXT).abs() < f32::EPSILON);
        assert!(scrim_alpha(1., TEXT) > 0.4);
    }

    #[test]
    fn the_veil_follows_the_text_not_the_picture() {
        // Snow at the bottom, night sky at the top.
        let map = picture(256, 144, |_, y| if y < 72 { 20 } else { 250 });
        let window = (1920., 1080.);
        let top = map.peak(
            Bounds {
                x: 1600.,
                y: 60.,
                width: 200.,
                height: 80.,
            },
            window,
        );
        let bottom = map.peak(
            Bounds {
                x: 90.,
                y: 930.,
                width: 300.,
                height: 90.,
            },
            window,
        );
        assert!(top < 0.05, "{top}");
        assert!(bottom > 0.9, "{bottom}");
        // Moving the text to the top asks for no veil at all.
        assert!(scrim_alpha(top, TEXT).abs() < f32::EPSILON);
        assert!(scrim_alpha(bottom, TEXT) > 0.4);
    }

    #[test]
    fn a_few_bright_pixels_count() {
        // One pixel in ten is white snow; the average is dark.
        let map = picture(
            256,
            144,
            |x, y| if (x / 2 + y / 2) % 5 == 0 { 255 } else { 10 },
        );
        let peak = map.peak(
            Bounds {
                x: 0.,
                y: 0.,
                width: 1920.,
                height: 1080.,
            },
            (1920., 1080.),
        );
        assert!(peak > 0.9, "{peak}");
    }

    #[test]
    fn cropping_maps_window_corners_to_the_visible_part() {
        // A 4:3 picture on a 16:9 window loses its top and bottom.
        let map = picture(400, 300, |_, y| if y < 20 { 255 } else { 0 });
        let peak = map.peak(
            Bounds {
                x: 0.,
                y: 0.,
                width: 400.,
                height: 40.,
            },
            (1920., 1080.),
        );
        assert!(
            peak < 0.05,
            "the cropped-off white band was measured: {peak}"
        );
    }

    #[test]
    fn luminance_matches_wcag() {
        assert!((relative_luminance(255, 255, 255) - 1.).abs() < 1e-4);
        assert!(relative_luminance(0, 0, 0).abs() < 1e-6);
        assert!((contrast(1., 0.) - 21.).abs() < 1e-4);
    }
}
