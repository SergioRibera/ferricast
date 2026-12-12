//! Pictures decoded off the UI thread and scaled once, so drawing them is
//! a texture blit instead of decoding a 24-megapixel JPEG per frame.

use std::path::Path;

use freya::elements::image::ImageHandle;
use skia_safe::{
    Color, CubicResampler, Data, FilterMode, Image, MipmapMode, Paint, Rect, SamplingOptions,
    TileMode, image_filters, surfaces,
};

/// Least share of a picture that covering the screen may keep. Under it
/// (a portrait picture on a landscape screen, or the other way round)
/// the whole picture is shown over a blurred copy of itself instead.
pub const MIN_KEPT: f32 = 0.8;
/// Longest side a picture is decoded at: sharp on 1440p, either way up.
const LONGEST: f32 = 2560.;

/// Share of a `picture` that is left when it covers a `screen`.
#[must_use]
pub fn kept((w, h): (f32, f32), (screen_w, screen_h): (f32, f32)) -> f32 {
    if w <= 0. || h <= 0. || screen_w <= 0. || screen_h <= 0. {
        return 1.;
    }
    let ratio = (w / h) / (screen_w / screen_h);
    ratio.min(1. / ratio)
}

/// The box pictures for a `screen` are decoded into: the screen's shape,
/// [`LONGEST`] on its long side.
#[must_use]
pub fn decode_box((screen_w, screen_h): (f32, f32)) -> (f32, f32) {
    let long = screen_w.max(screen_h);
    if long <= 0. {
        return (LONGEST, LONGEST * 9. / 16.);
    }
    let scale = LONGEST / long;
    (screen_w * scale, screen_h * scale)
}

/// The size a `(w, h)` picture is scaled to so it covers a
/// `(box_w, box_h)` box, never larger than the picture itself.
#[must_use]
pub fn cover_size((w, h): (f32, f32), (box_w, box_h): (f32, f32)) -> (f32, f32) {
    if w <= 0. || h <= 0. {
        return (0., 0.);
    }
    let sx = box_w / w;
    let sy = box_h / h;
    let scale = sx.max(sy).min(1.);
    (w * scale, h * scale)
}

/// The pixel size of the encoded picture in `bytes`.
#[must_use]
pub fn dimensions(bytes: &[u8]) -> Option<(i32, i32)> {
    let image = Image::from_encoded(Data::new_copy(bytes))?;
    Some((image.width(), image.height()))
}

/// Decode `path` and scale it to cover a `size` box. Blocking: call it
/// from `spawn_blocking`.
#[must_use]
pub fn load(path: &Path, size: (f32, f32)) -> Option<ImageHandle> {
    let bytes = std::fs::read(path)
        .inspect_err(|e| tracing::debug!(path = %path.display(), "gallery picture: {e}"))
        .ok()?;
    decode(&bytes, size)
}

/// The picture at `path` made for a `screen`, plus how bright each part
/// of it is. A picture close to the screen's shape is scaled to cover it;
/// one that covering would crop too much (under [`MIN_KEPT`]) is framed
/// whole over a blurred, dimmed copy of itself, screen-shaped. Blocking:
/// call it from `spawn_blocking`.
#[must_use]
pub fn load_for_screen(
    path: &Path,
    screen: (f32, f32),
) -> Option<(ImageHandle, super::luma::LumaMap)> {
    let bytes = std::fs::read(path)
        .inspect_err(|e| tracing::debug!(path = %path.display(), "gallery picture: {e}"))
        .ok()?;
    let encoded = Image::from_encoded(Data::new_copy(&bytes))?;
    let target = decode_box(screen);
    #[expect(clippy::cast_precision_loss, reason = "picture sizes fit an f32")]
    let natural = (encoded.width() as f32, encoded.height() as f32);
    let handle = if kept(natural, target) >= MIN_KEPT {
        scaled(&encoded, target)
    } else {
        framed(&encoded, natural, target)
    }?;
    let luma = super::luma::LumaMap::of(&handle.image)?;
    Some((handle, luma))
}

/// `encoded` whole and centred in a `target` box, over a copy of itself
/// covering the box, blurred and dimmed.
fn framed(encoded: &Image, (w, h): (f32, f32), target: (f32, f32)) -> Option<ImageHandle> {
    #[expect(
        clippy::cast_possible_truncation,
        reason = "the box is at most LONGEST on a side"
    )]
    let pixels = (
        (target.0.round() as i32).max(1),
        (target.1.round() as i32).max(1),
    );
    let mut surface = surfaces::raster_n32_premul(pixels)?;
    let canvas = surface.canvas();
    let full = Rect::from_wh(target.0, target.1);
    let cover = (target.0 / w).max(target.1 / h);
    let (cw, ch) = (w * cover, h * cover);
    let backdrop = Rect::from_xywh((target.0 - cw) / 2., (target.1 - ch) / 2., cw, ch);
    let mut blur = Paint::default();
    blur.set_image_filter(image_filters::blur(
        (target.0.max(target.1) / 48., target.0.max(target.1) / 48.),
        TileMode::Clamp,
        None,
        None,
    ));
    canvas.draw_image_rect_with_sampling_options(
        encoded,
        None,
        backdrop,
        SamplingOptions::new(FilterMode::Linear, MipmapMode::None),
        &blur,
    );
    let mut dim = Paint::default();
    dim.set_color(Color::from_argb(110, 0, 0, 0));
    canvas.draw_rect(full, &dim);
    let contain = (target.0 / w).min(target.1 / h);
    let (fw, fh) = (w * contain, h * contain);
    canvas.draw_image_rect_with_sampling_options(
        encoded,
        None,
        Rect::from_xywh((target.0 - fw) / 2., (target.1 - fh) / 2., fw, fh),
        SamplingOptions::from(CubicResampler::mitchell()),
        &Paint::default(),
    );
    Some(ImageHandle::new(
        surface.image_snapshot(),
        bytes::Bytes::new(),
    ))
}

/// Decode `bytes` and scale them to cover a `size` box.
#[must_use]
pub fn decode(bytes: &[u8], size: (f32, f32)) -> Option<ImageHandle> {
    scaled(&Image::from_encoded(Data::new_copy(bytes))?, size)
}

/// `encoded` scaled to cover a `size` box.
fn scaled(encoded: &Image, size: (f32, f32)) -> Option<ImageHandle> {
    #[expect(clippy::cast_precision_loss, reason = "picture sizes fit an f32")]
    let natural = (encoded.width() as f32, encoded.height() as f32);
    let (w, h) = cover_size(natural, size);
    #[expect(
        clippy::cast_possible_truncation,
        reason = "a scaled picture is at most the natural size, which fits an i32"
    )]
    let pixels = ((w.round() as i32).max(1), (h.round() as i32).max(1));
    let mut surface = surfaces::raster_n32_premul(pixels)?;
    #[expect(clippy::cast_precision_loss, reason = "picture sizes fit an f32")]
    let dst = Rect::from_wh(pixels.0 as f32, pixels.1 as f32);
    surface.canvas().draw_image_rect_with_sampling_options(
        encoded,
        None,
        dst,
        SamplingOptions::from(CubicResampler::mitchell()),
        &Paint::default(),
    );
    let image = surface.image_snapshot();
    Some(ImageHandle::new(image, bytes::Bytes::new()))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn cover_fills_the_box() {
        assert_eq!(cover_size((4000., 2000.), (1920., 1080.)), (2160., 1080.));
        // Never larger than the picture.
        assert_eq!(cover_size((800., 600.), (1920., 1080.)), (800., 600.));
        assert_eq!(cover_size((0., 600.), (1920., 1080.)), (0., 0.));
    }

    #[test]
    fn decodes_and_scales_a_png() {
        let mut surface = surfaces::raster_n32_premul((64, 32)).expect("raster surface");
        surface.canvas().clear(skia_safe::Color::RED);
        let png = surface
            .image_snapshot()
            .encode(None, skia_safe::EncodedImageFormat::PNG, None)
            .expect("png encodes");
        assert_eq!(dimensions(png.as_bytes()), Some((64, 32)));
        let handle = decode(png.as_bytes(), (16., 16.)).expect("png decodes");
        assert_eq!((handle.image.width(), handle.image.height()), (32, 16));
    }

    #[test]
    fn pictures_are_decoded_the_screen_way_up() {
        assert_eq!(decode_box((1920., 1080.)), (2560., 1440.));
        assert_eq!(decode_box((1080., 1920.)), (1440., 2560.));
    }

    #[test]
    fn only_a_mismatched_shape_is_framed() {
        let landscape = (1920., 1080.);
        // 3:2 on 16:9 keeps 84 %: covered.
        assert!(kept((3000., 2000.), landscape) >= MIN_KEPT);
        // A portrait photo on a landscape screen keeps a third: framed.
        assert!(kept((2000., 3000.), landscape) < MIN_KEPT);
        assert!(kept((3000., 2000.), (1080., 1920.)) < MIN_KEPT);
        assert!((kept((1920., 1080.), landscape) - 1.).abs() < f32::EPSILON);
    }

    #[test]
    fn a_framed_picture_takes_the_screen_shape() {
        let mut surface = surfaces::raster_n32_premul((20, 40)).expect("raster surface");
        surface.canvas().clear(skia_safe::Color::RED);
        let image = surface.image_snapshot();
        let handle = framed(&image, (20., 40.), (160., 90.)).expect("framed");
        assert_eq!((handle.image.width(), handle.image.height()), (160, 90));
    }
}
