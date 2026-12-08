//! NVDEC pictures (CUDA device memory) as textures of an OpenGL renderer.
//!
//! A CUDA buffer cannot be sampled by OpenGL, so the two planes are copied
//! on the GPU into a pair of textures the renderer owns, registered with
//! CUDA once per stream ([`GlImage`]). Each picture costs two device
//! copies queued behind the decoder's own; the unmap orders the
//! renderer's sampling after them, so nothing waits on the host and no
//! pixel reaches CPU memory.

use std::sync::Arc;

use ferricast::codec::cuda::CudaSurface;
use ferricast::codec::cuda::nvcodec::cuda::{Context, Point, Region, Stream};
use ferricast::codec::cuda::nvcodec::decode::Plane;
use ferricast::codec::cuda::nvcodec::gl::{GlImage, TEXTURE_2D};
use ferricast::{NativeFrame, PixelFormat, SurfaceKind};
use skia_safe::gpu::{
    self, BackendAPI, BackendTexture, Budgeted, DirectContextId, RecordingContext, SurfaceOrigin,
    YUVABackendTextures,
};
use skia_safe::surface::BackendHandleAccess;
use skia_safe::{AlphaType, ColorType, ISize, Image, ImageInfo, Surface};

use super::ImportError;
use crate::receiver_window::video::Layout;

/// Fills one window's plane textures from NVDEC pictures.
#[derive(Default)]
pub(super) struct CudaImporter {
    planes: Option<Planes>,
}

impl CudaImporter {
    /// `frame`'s picture as an image of `context`, copied on the GPU.
    pub(super) fn import(
        &mut self,
        context: &mut RecordingContext,
        frame: &NativeFrame,
    ) -> Result<Image, ImportError> {
        let surface = frame.surface::<CudaSurface>().ok_or(ImportError::Surface {
            kind: SurfaceKind::CudaDevice,
            backend: BackendAPI::OpenGL,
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
        let key = Key {
            renderer: context
                .as_direct_context()
                .ok_or(ImportError::NoGpuContext)?
                .id(),
            size,
            format,
        };
        let device = surface.frame();
        let cuda = device.buffer().context();
        if !self
            .planes
            .as_ref()
            .is_some_and(|planes| planes.fit(&key, cuda))
        {
            // The old registrations go before the new textures come.
            self.planes = None;
            let sizes = <[ISize; 2]>::try_from(info.plane_dimensions())
                .map_err(|_| ImportError::Renderer("two-plane picture"))?;
            self.planes = Some(Planes::new(context, cuda, key, sizes)?);
        }
        let planes = self
            .planes
            .as_mut()
            .ok_or(ImportError::Renderer("plane textures"))?;

        let [luma, chroma] = device.layout().planes() else {
            return Err(ImportError::Format(format));
        };
        planes.fill(
            |stream| device.wait(stream),
            device.buffer(),
            [luma, chroma],
        )?;
        // CUDA worked on the textures behind the renderer's back.
        if let Some(mut direct) = context.as_direct_context() {
            direct.reset(None);
        }

        let textures = YUVABackendTextures::new(&info, &planes.textures, SurfaceOrigin::TopLeft)
            .ok_or(ImportError::Renderer("YCbCr texture set"))?;
        let image =
            gpu::images::texture_from_yuva_textures(context, &textures, planar.image_space.clone())
                .ok_or(ImportError::Renderer("YCbCr image"))?;
        planar
            .managed(context, image)
            .ok_or(ImportError::Renderer("sRGB image"))
    }
}

/// What a set of plane textures was made for.
#[derive(Clone, Copy, PartialEq, Eq)]
struct Key {
    renderer: DirectContextId,
    size: ISize,
    format: PixelFormat,
}

/// The luma and chroma textures of one stream, registered with the CUDA
/// context its decoder works in.
struct Planes {
    /// Declared before `_surfaces`: the registrations are dropped before
    /// the textures they name.
    images: [GlImage; 2],
    textures: [BackendTexture; 2],
    /// The renderer's surfaces owning the textures. Never drawn to: they
    /// are how Skia is asked for textures of the right formats.
    _surfaces: [Surface; 2],
    sizes: [ISize; 2],
    /// Bytes of one texel of each plane.
    texel_bytes: [usize; 2],
    /// The copies into the textures run here, after the decoder's.
    stream: Stream,
    key: Key,
}

impl Planes {
    fn new(
        context: &mut RecordingContext,
        cuda: &Arc<Context>,
        key: Key,
        sizes: [ISize; 2],
    ) -> Result<Self, ImportError> {
        // Red and red-green textures, which is what CUDA registers; the
        // 16-bit luma is Skia's "alpha 16", a red texture all the same.
        let (types, texel_bytes) = match key.format {
            PixelFormat::Nv12 => ([ColorType::R8UNorm, ColorType::R8G8UNorm], [1, 2]),
            PixelFormat::P010 => ([ColorType::A16UNorm, ColorType::R16G16UNorm], [2, 4]),
            other => return Err(ImportError::Format(other)),
        };
        let stream = Stream::new(cuda)?;
        let mut plane = |index: usize| -> Result<(GlImage, BackendTexture, Surface), ImportError> {
            let alpha = if types[index] == ColorType::A16UNorm {
                AlphaType::Premul
            } else {
                AlphaType::Opaque
            };
            let mut surface = gpu::surfaces::render_target(
                context,
                Budgeted::No,
                &ImageInfo::new(sizes[index], types[index], alpha, None),
                None,
                SurfaceOrigin::TopLeft,
                None,
                false,
                None,
            )
            .ok_or(ImportError::Renderer("plane texture"))?;
            let texture =
                gpu::surfaces::get_backend_texture(&mut surface, BackendHandleAccess::FlushRead)
                    .ok_or(ImportError::Renderer("texture of a plane surface"))?;
            let gl = texture
                .gl_texture_info()
                .filter(|gl| gl.target == TEXTURE_2D)
                .ok_or(ImportError::Renderer("2D OpenGL texture"))?;
            // SAFETY: Skia just made `gl.id` as a 2D texture with storage
            // in its OpenGL context, which is the current one (the
            // renderer draws inside its present); `surface` owns the
            // texture and is kept in `Planes` beside the registration,
            // which is declared first and so dropped first.
            let image = unsafe { GlImage::register(cuda, gl.id) }?;
            Ok((image, texture, surface))
        };
        let (luma, chroma) = (plane(0)?, plane(1)?);
        Ok(Self {
            images: [luma.0, chroma.0],
            textures: [luma.1, chroma.1],
            _surfaces: [luma.2, chroma.2],
            sizes,
            texel_bytes,
            stream,
            key,
        })
    }

    /// Whether these textures take pictures of `key` decoded in `cuda`.
    fn fit(&self, key: &Key, cuda: &Arc<Context>) -> bool {
        self.key == *key && Arc::ptr_eq(self.stream.context(), cuda)
    }

    /// Queues the copy of `planes` of `buffer` into the textures, after
    /// whatever `after` makes the stream wait for.
    fn fill(
        &mut self,
        after: impl FnOnce(&Stream) -> ferricast::codec::cuda::nvcodec::Result<()>,
        buffer: &ferricast::codec::cuda::nvcodec::cuda::DeviceBuffer,
        planes: [&Plane; 2],
    ) -> Result<(), ImportError> {
        let stream = &self.stream;
        let [luma, chroma] = &mut self.images;
        let extent = |index: usize| {
            let size = self.sizes[index];
            (
                u32::try_from(size.width).unwrap_or(0),
                u32::try_from(size.height).unwrap_or(0),
            )
        };
        let (luma_size, chroma_size) = (extent(0), extent(1));
        // Mapped until the end of this function; the unmaps then order the
        // renderer's sampling after the copies queued in between.
        let mapped = [
            luma.map(stream, luma_size.0, luma_size.1)?,
            chroma.map(stream, chroma_size.0, chroma_size.1)?,
        ];
        after(stream)?;
        for (index, (plane, size)) in planes.into_iter().zip([luma_size, chroma_size]).enumerate() {
            let texel = self.texel_bytes[index];
            // The decoder's rows may run past the picture (alignment);
            // the texture is the picture's size.
            let region = Region::new(
                plane.width_bytes.min(size.0 as usize * texel),
                plane.rows.min(size.1 as usize),
            )
            .at(Point {
                x_bytes: 0,
                row: plane.offset.checked_div(plane.pitch).unwrap_or(0),
            });
            buffer.copy_to_array_async(
                region,
                mapped[index].array(),
                texel,
                Point::default(),
                stream,
            )?;
        }
        Ok(())
    }
}
