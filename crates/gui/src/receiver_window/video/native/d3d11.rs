//! Media Foundation pictures (Direct3D 11 textures) as textures of an
//! OpenGL renderer.
//!
//! OpenGL samples neither a decoder's texture array nor its YCbCr
//! format, so each picture is converted on the decoder's device into an
//! RGB texture shared with the renderer's context ([`GlPresenter`]) and
//! drawn from there. The conversion is the video processor's, on the
//! GPU; no pixel reaches CPU memory.

use ferricast::codec::mf::{D3d11Texture, GlPicture, GlPresenter};
use ferricast::{NativeFrame, PixelFormat, SurfaceKind};
use skia_safe::gpu::{
    self, BackendAPI, DirectContextId, Mipmapped, Protected, RecordingContext, SurfaceOrigin,
};
use skia_safe::{AlphaType, ColorType, Image};

use super::ImportError;
use crate::receiver_window::video::Layout;

/// `GL_TEXTURE_2D`.
const TEXTURE_2D: u32 = 0x0DE1;
/// `GL_RGBA8`: how OpenGL sees a shared `B8G8R8A8_UNORM` texture, with
/// the channels under their own names.
const GL_RGBA8: u32 = 0x8058;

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
        // The video processor converts 8-bit pictures only; the shared
        // texture has no room for more.
        let Some(Layout::Nv12(colour)) = Layout::of(format, frame.colour, frame.height) else {
            return Err(ImportError::Format(format));
        };
        debug_assert_eq!(format, PixelFormat::Nv12);
        let renderer = context
            .as_direct_context()
            .ok_or(ImportError::NoGpuContext)?
            .id();

        let fits = self
            .shared
            .as_ref()
            .is_some_and(|shared| shared.renderer == renderer && shared.presenter.fits(texture));
        if !fits {
            // The old textures go first: the stream changed, so nothing
            // drawn from here on samples them.
            self.shared = None;
            self.shared = Some(Shared {
                renderer,
                presenter: GlPresenter::new(texture)?,
            });
        }
        let shared = self
            .shared
            .as_mut()
            .ok_or(ImportError::Renderer("shared texture"))?;
        let picture = shared.presenter.present(texture, colour)?;
        Self::image(context, picture)
    }

    /// `picture` as an image that borrows its texture, which the
    /// presenter keeps for the renderer until two more pictures came.
    fn image(context: &mut RecordingContext, picture: GlPicture) -> Result<Image, ImportError> {
        let extent = (
            i32::try_from(picture.width).unwrap_or(0),
            i32::try_from(picture.height).unwrap_or(0),
        );
        let info = gpu::gl::TextureInfo {
            target: TEXTURE_2D,
            id: picture.texture,
            format: GL_RGBA8,
            protected: Protected::No,
        };
        // SAFETY: `picture.texture` is a complete 2D texture of the
        // context current on this thread (the presenter was opened under
        // it), `extent` texels of 8-bit RGBA, locked for OpenGL.
        let texture =
            unsafe { gpu::backend_textures::make_gl(extent, Mipmapped::No, info, "video picture") };
        // Direct3D's first row is the picture's top. The alpha channel
        // is whatever the video processor left there, so it is ignored.
        gpu::images::borrow_texture_from(
            context,
            &texture,
            SurfaceOrigin::TopLeft,
            ColorType::RGBA8888,
            AlphaType::Opaque,
            None,
        )
        .ok_or(ImportError::Renderer("image of the shared texture"))
    }
}
