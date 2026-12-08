//! Decoder surfaces as textures of the window's GPU context.
//!
//! Each platform's importer wraps (or fills on the GPU) textures the
//! renderer samples directly, so a hardware-decoded picture never visits
//! CPU memory. What a platform cannot import is reported as an
//! [`ImportError`]; the renderer then reads the picture back instead.

#[cfg(all(feature = "nvdec", any(target_os = "linux", target_os = "windows")))]
mod cuda;
#[cfg(all(feature = "media-foundation", target_os = "windows"))]
mod d3d11;
#[cfg(all(feature = "vaapi", target_os = "linux"))]
mod dmabuf;
#[cfg(all(feature = "videotoolbox", target_os = "macos"))]
mod metal;

use ferricast::{NativeFrame, PixelFormat, SurfaceKind};
use freya::prelude::RendererPreference;
use skia_safe::Image;
use skia_safe::gpu::{BackendAPI, RecordingContext};

/// Why a decoder surface was not imported.
#[derive(Debug, thiserror::Error)]
pub(super) enum ImportError {
    #[error("the window has no GPU renderer")]
    NoGpuContext,
    #[error("the {0:?} renderer imports no decoder surface")]
    Backend(BackendAPI),
    #[error("no importer for {kind} on the {backend:?} renderer")]
    Surface {
        kind: SurfaceKind,
        backend: BackendAPI,
    },
    #[error("an earlier import failed")]
    Refused,
    #[error("{0:?} pictures are not imported")]
    Format(PixelFormat),
    #[error("the renderer made no {0}")]
    Renderer(&'static str),
    #[cfg(all(feature = "nvdec", any(target_os = "linux", target_os = "windows")))]
    #[error("CUDA: {0}")]
    Cuda(#[from] ferricast::codec::cuda::nvcodec::Error),
    #[cfg(all(feature = "media-foundation", target_os = "windows"))]
    #[error("Direct3D 11: {0}")]
    Direct3d(#[from] ferricast::CodecError),
    #[cfg(all(feature = "vaapi", target_os = "linux"))]
    #[error("EGL: {0}")]
    Egl(#[from] dmabuf::EglError),
    #[cfg(all(feature = "videotoolbox", target_os = "macos"))]
    #[error("Metal: {0}")]
    Metal(#[from] ferricast::codec::apple::metal::MetalError),
}

/// Imports decoder surfaces into one window's GPU context. Lives on the
/// render thread, like the context.
#[derive(Default)]
pub(super) struct Importer {
    #[cfg(all(feature = "nvdec", any(target_os = "linux", target_os = "windows")))]
    cuda: cuda::CudaImporter,
    #[cfg(all(feature = "media-foundation", target_os = "windows"))]
    d3d11: d3d11::D3d11Importer,
    #[cfg(all(feature = "vaapi", target_os = "linux"))]
    dmabuf: dmabuf::DmaBufImporter,
    #[cfg(all(feature = "videotoolbox", target_os = "macos"))]
    metal: metal::MetalImporter,
}

impl Importer {
    /// Whether this build imports any surface at all; decoders are only
    /// asked for their own surfaces when it does.
    pub(super) const COMPILED: bool = Self::OPENGL || Self::METAL;

    /// Whether this build imports some surface into an OpenGL renderer.
    const OPENGL: bool = cfg!(any(
        all(
            feature = "nvdec",
            any(target_os = "linux", target_os = "windows")
        ),
        all(feature = "media-foundation", target_os = "windows"),
        all(feature = "vaapi", target_os = "linux")
    ));

    /// Whether this build imports some surface into a Metal renderer.
    const METAL: bool = cfg!(all(feature = "videotoolbox", target_os = "macos"));

    /// Whether some surface can be imported into a `backend` context.
    pub(super) const fn accepts(backend: BackendAPI) -> bool {
        match backend {
            BackendAPI::OpenGL => Self::OPENGL,
            BackendAPI::Metal => Self::METAL,
            _ => false,
        }
    }

    /// The renderer a window showing video should ask Freya for so that
    /// decoder surfaces can be imported; `None` leaves Freya's choice
    /// alone.
    ///
    /// Freya prefers Vulkan on Linux, which takes no decoder surface
    /// here, so OpenGL is asked for where an importer has something to
    /// gain: the display's GPU is NVIDIA's, whose decoder pictures only
    /// reach textures of an OpenGL context on that same GPU, or it is one
    /// VA-API decodes on, whose surfaces an EGL context samples in place.
    /// An explicit `FREYA_RENDERER` wins.
    pub(super) fn renderer() -> Option<RendererPreference> {
        if !(Self::OPENGL && cfg!(target_os = "linux")) {
            return None;
        }
        if std::env::var_os("FREYA_RENDERER").is_some_and(|value| !value.is_empty()) {
            return None;
        }
        let gpus = ferricast::Gpus::scan();
        let gpus = gpus.as_slice();
        let display = gpus.iter().find(|gpu| gpu.boot_vga).or(gpus.first())?;
        let nvidia = display.vendor == ferricast::GpuVendor::NVIDIA;
        let vaapi = cfg!(feature = "vaapi")
            && [ferricast::GpuVendor::INTEL, ferricast::GpuVendor::AMD].contains(&display.vendor);
        (nvidia || vaapi).then_some(RendererPreference::OpenGl)
    }

    /// Tells the decoders what they can use of the `backend` renderer
    /// whose context is current on this thread: on Windows, the adapter
    /// an OpenGL one draws on, the only one whose Direct3D pictures it
    /// samples.
    pub(super) fn note_renderer(backend: BackendAPI) {
        #[cfg(all(feature = "media-foundation", target_os = "windows"))]
        if backend == BackendAPI::OpenGL {
            d3d11::D3d11Importer::note_renderer();
        }
        #[cfg(not(all(feature = "media-foundation", target_os = "windows")))]
        let _ = backend;
    }

    /// `frame` as an image of `context`, sampling the decoder's surface.
    ///
    /// # Errors
    /// The surface kind, its format or the renderer's backend has no
    /// importer, or the platform refused the import.
    #[cfg_attr(
        not(any(
            all(feature = "nvdec", any(target_os = "linux", target_os = "windows")),
            all(feature = "media-foundation", target_os = "windows"),
            all(feature = "vaapi", target_os = "linux"),
            all(feature = "videotoolbox", target_os = "macos")
        )),
        expect(
            clippy::unused_self,
            reason = "the platform importers keep their textures in `self`"
        )
    )]
    pub(super) fn import(
        &mut self,
        context: &mut RecordingContext,
        frame: &NativeFrame,
    ) -> Result<Image, ImportError> {
        let backend = context.backend();
        match (frame.kind(), backend) {
            #[cfg(all(feature = "nvdec", any(target_os = "linux", target_os = "windows")))]
            (SurfaceKind::CudaDevice, BackendAPI::OpenGL) => self.cuda.import(context, frame),
            #[cfg(all(feature = "media-foundation", target_os = "windows"))]
            (SurfaceKind::D3d11Texture, BackendAPI::OpenGL) => self.d3d11.import(context, frame),
            #[cfg(all(feature = "vaapi", target_os = "linux"))]
            (SurfaceKind::DmaBuf, BackendAPI::OpenGL) => self.dmabuf.import(context, frame),
            #[cfg(all(feature = "videotoolbox", target_os = "macos"))]
            (SurfaceKind::CvPixelBuffer, BackendAPI::Metal) => self.metal.import(context, frame),
            (kind, backend) => Err(ImportError::Surface { kind, backend }),
        }
    }
}
