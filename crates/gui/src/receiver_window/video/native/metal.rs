//! `VideoToolbox` pictures (`CVPixelBuffer`) as textures of a Metal
//! renderer.
//!
//! The decoder's buffers are IOSurface-backed, so Core Video hands each
//! plane out as an `MTLTexture` aliasing the surface
//! ([`MetalTextureCache`]) and the renderer samples the picture where it
//! was decoded. The cache lives on the system's default Metal device,
//! which is the device Freya's Metal renderer draws with.

use std::collections::VecDeque;

use ferricast::codec::apple::PixelBuffer;
use ferricast::codec::apple::metal::{MetalPlane, MetalTextureCache};
use ferricast::{NativeFrame, SurfaceKind};
use skia_safe::gpu::{
    self, BackendAPI, BackendTexture, Mipmapped, RecordingContext, SurfaceOrigin,
    YUVABackendTextures, mtl,
};
use skia_safe::{ISize, Image};

use super::ImportError;
use crate::receiver_window::video::Layout;

/// Pictures whose plane textures are kept after their import: the one
/// on screen and the one before it, which the GPU may still be sampling
/// when its successor is imported.
const HELD_PICTURES: usize = 2;

/// Wraps one window's `VideoToolbox` pictures in Metal textures.
#[derive(Default)]
pub(super) struct MetalImporter {
    cache: Option<MetalTextureCache>,
    /// Core Video's handles on the latest pictures' textures, newest
    /// last. While a handle lives the cache does not recycle the texture.
    held: VecDeque<[MetalPlane; 2]>,
}

impl MetalImporter {
    /// `frame`'s picture as an image of `context`, sampling the decoder's
    /// buffer.
    pub(super) fn import(
        &mut self,
        context: &mut RecordingContext,
        frame: &NativeFrame,
    ) -> Result<Image, ImportError> {
        let buffer = frame.surface::<PixelBuffer>().ok_or(ImportError::Surface {
            kind: SurfaceKind::CvPixelBuffer,
            backend: BackendAPI::Metal,
        })?;
        let format = frame.format();
        let planar = Layout::of(format, frame.colour, frame.height)
            .and_then(|layout| layout.planar(frame.height))
            .ok_or(ImportError::Format(format))?;
        let size = ISize::new(
            i32::try_from(frame.width).unwrap_or(0),
            i32::try_from(frame.height).unwrap_or(0),
        );
        let info = planar
            .info(size)
            .ok_or(ImportError::Renderer("YCbCr description"))?;

        if self.cache.is_none() {
            self.cache = Some(MetalTextureCache::system_default()?);
        }
        let cache = self
            .cache
            .as_ref()
            .ok_or(ImportError::Renderer("texture cache"))?;
        let planes = cache.planes(buffer)?;
        let sizes = <[ISize; 2]>::try_from(info.plane_dimensions())
            .map_err(|_| ImportError::Renderer("two-plane picture"))?;
        let [luma, chroma] = &planes;
        let textures = [
            Self::texture(luma, sizes[0])?,
            Self::texture(chroma, sizes[1])?,
        ];

        while self.held.len() >= HELD_PICTURES {
            self.held.pop_front();
        }
        self.held.push_back(planes);
        cache.flush();

        let textures = YUVABackendTextures::new(&info, &textures, SurfaceOrigin::TopLeft)
            .ok_or(ImportError::Renderer("YCbCr texture set"))?;
        let image =
            gpu::images::texture_from_yuva_textures(context, &textures, planar.image_space.clone())
                .ok_or(ImportError::Renderer("YCbCr image"))?;
        planar
            .managed(context, image)
            .ok_or(ImportError::Renderer("sRGB image"))
    }

    /// `plane` as a texture Skia samples, which must be `size` texels:
    /// the size the renderer expects of that plane of the picture.
    fn texture(plane: &MetalPlane, size: ISize) -> Result<BackendTexture, ImportError> {
        let extent = (
            i32::try_from(plane.width()).unwrap_or(0),
            i32::try_from(plane.height()).unwrap_or(0),
        );
        if extent != (size.width, size.height) {
            return Err(ImportError::Renderer("plane of the picture's size"));
        }
        // SAFETY: `plane.as_ptr()` is a live `id<MTLTexture>`; Skia
        // retains it for as long as the texture info or anything made
        // from it lives.
        let info = unsafe { mtl::TextureInfo::new(plane.as_ptr()) };
        // SAFETY: `info` names a live, non-mipmapped 2D texture of
        // `extent` texels, checked just above against Core Video's own
        // account of the plane.
        Ok(unsafe { gpu::backend_textures::make_mtl(extent, Mipmapped::No, &info, "video plane") })
    }
}
