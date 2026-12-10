//! Pictures decoded off the UI thread and scaled once, so drawing them is
//! a texture blit instead of decoding a 24-megapixel JPEG per frame.

use std::path::Path;

use freya::elements::image::ImageHandle;
use skia_safe::{CubicResampler, Data, Image, Paint, Rect, SamplingOptions, surfaces};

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

/// [`load`], plus how bright each part of the picture is. Blocking.
#[must_use]
pub fn load_measured(path: &Path, size: (f32, f32)) -> Option<(ImageHandle, super::luma::LumaMap)> {
    let handle = load(path, size)?;
    let luma = super::luma::LumaMap::of(&handle.image)?;
    Some((handle, luma))
}

/// Decode `bytes` and scale them to cover a `size` box.
#[must_use]
pub fn decode(bytes: &[u8], size: (f32, f32)) -> Option<ImageHandle> {
    let encoded = Image::from_encoded(Data::new_copy(bytes))?;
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
        &encoded,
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
}
