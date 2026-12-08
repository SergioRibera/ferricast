//! Media Foundation pictures (Direct3D 11 textures) as textures of an
//! OpenGL renderer.
//!
//! OpenGL samples neither a decoder's texture array nor its YCbCr
//! format, so each picture is converted on the decoder's device into an
//! RGB texture shared with the renderer's context ([`GlPresenter`]) and
//! drawn from there. The conversion is the video processor's, on the
//! GPU; no pixel reaches CPU memory.
//!
//! The processor only undoes the YCbCr matrix and the range
//! ([`Conversion`]): the RGB it writes is coded like the planes the
//! renderer converts itself when it is given bytes, so a ten-bit picture
//! is tagged with the same colour space and brought to sRGB the same way
//! ([`managed_colour_space`]).

use ferricast::codec::mf::{D3d11Texture, GlPicture, GlPresenter, RendererAdapter};
use ferricast::codec::video_processor::{Conversion, RgbTarget};
use ferricast::{NativeFrame, SurfaceKind};
use skia_safe::gpu::{
    self, BackendAPI, DirectContextId, Mipmapped, Protected, RecordingContext, SurfaceOrigin,
};
use skia_safe::image::RequiredProperties;
use skia_safe::{AlphaType, ColorSpace, ColorType, Image};

use super::ImportError;
use crate::receiver_window::video::{Layout, managed_colour_space};

/// `GL_TEXTURE_2D`.
const TEXTURE_2D: u32 = 0x0DE1;
/// `GL_RGBA8`: how OpenGL sees a shared `B8G8R8A8_UNORM` texture, with
/// the channels under their own names.
const GL_RGBA8: u32 = 0x8058;
/// `GL_RGB10_A2`: how OpenGL sees a shared `R10G10B10A2_UNORM` texture.
const GL_RGB10_A2: u32 = 0x8059;

/// Shows one window's Media Foundation pictures through textures shared
/// between the decoder's Direct3D device and the renderer.
#[derive(Default)]
pub(super) struct D3d11Importer {
    shared: Option<Shared>,
}

/// A presenter and the renderer its textures belong to.
struct Shared {
    renderer: DirectContextId,
    presenter: GlPresenter,
}

impl D3d11Importer {
    /// Tells the decoders which adapter the OpenGL context current on
    /// this thread renders on, so that those opened from now on decode
    /// where their pictures can be shared with it.
    pub(super) fn note_renderer() {
        if let Some(adapter) = RendererAdapter::learn() {
            tracing::debug!(%adapter, "receiver window: the OpenGL renderer's adapter");
        }
    }

    /// `frame`'s picture as an image of `context`, converted on the GPU.
    pub(super) fn import(
        &mut self,
        context: &mut RecordingContext,
        frame: &NativeFrame,
    ) -> Result<Image, ImportError> {
        let texture = frame
            .surface::<D3d11Texture>()
            .ok_or(ImportError::Surface {
                kind: SurfaceKind::D3d11Texture,
                backend: BackendAPI::OpenGL,
            })?;
        let format = frame.format();
        // What the picture's colours are is read exactly as for a frame
        // of bytes. An 8-bit picture is drawn as converted; a ten-bit one
        // may be in a space the window brings to sRGB.
        let (described, space) = match Layout::of(format, frame.colour, frame.height) {
            Some(Layout::Nv12(_)) => (frame.colour, None),
            Some(Layout::P010(colour)) => (Some(colour), managed_colour_space(colour)),
            Some(Layout::Bgra) | None => return Err(ImportError::Format(format)),
        };
        let conversion =
            Conversion::of(format, described, frame.height).ok_or(ImportError::Format(format))?;
        let renderer = context
            .as_direct_context()
            .ok_or(ImportError::NoGpuContext)?
            .id();

        let fits = self.shared.as_ref().is_some_and(|shared| {
            shared.renderer == renderer && shared.presenter.fits(texture, &conversion)
        });
        if !fits {
            // The old textures go first: the stream changed, so nothing
            // drawn from here on samples them.
            self.shared = None;
            self.shared = Some(Shared {
                renderer,
                presenter: GlPresenter::new(texture, &conversion)?,
            });
        }
        let shared = self
            .shared
            .as_mut()
            .ok_or(ImportError::Renderer("shared texture"))?;
        let picture = shared.presenter.present(texture, &conversion)?;
        Self::image(context, picture, space)
    }

    /// `picture` as an image that borrows its texture, which the
    /// presenter keeps for the renderer until two more pictures came.
    /// With a `space`, the picture's RGB is in it and the image is its
    /// conversion to sRGB, made by the renderer while the texture is
    /// still kept.
    fn image(
        context: &mut RecordingContext,
        picture: GlPicture,
        space: Option<ColorSpace>,
    ) -> Result<Image, ImportError> {
        let extent = (
            i32::try_from(picture.width).unwrap_or(0),
            i32::try_from(picture.height).unwrap_or(0),
        );
        let (format, colour_type) = match picture.target {
            RgbTarget::Bgra8 => (GL_RGBA8, ColorType::RGBA8888),
            RgbTarget::Rgb10A2 => (GL_RGB10_A2, ColorType::RGBA1010102),
        };
        let info = gpu::gl::TextureInfo {
            target: TEXTURE_2D,
            id: picture.texture,
            format,
            protected: Protected::No,
        };
        // SAFETY: `picture.texture` is a complete 2D texture of the
        // context current on this thread (the presenter was opened under
        // it), `extent` texels of the format `picture.target` names,
        // locked for OpenGL.
        let texture =
            unsafe { gpu::backend_textures::make_gl(extent, Mipmapped::No, info, "video picture") };
        let managed = space.is_some();
        // Direct3D's first row is the picture's top. The alpha channel
        // is whatever the video processor left there, so it is ignored.
        let image = gpu::images::borrow_texture_from(
            context,
            &texture,
            SurfaceOrigin::TopLeft,
            colour_type,
            AlphaType::Opaque,
            space,
        )
        .ok_or(ImportError::Renderer("image of the shared texture"))?;
        if !managed {
            return Ok(image);
        }
        image
            .make_color_space(
                Some(context.as_recorder()),
                ColorSpace::new_srgb(),
                RequiredProperties::default(),
            )
            .ok_or(ImportError::Renderer("sRGB image of the shared texture"))
    }
}
