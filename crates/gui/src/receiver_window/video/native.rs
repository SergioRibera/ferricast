//! Decoder surfaces as textures of the window's GPU context.
//!
//! Each platform's importer wraps (or fills on the GPU) textures the
//! renderer samples directly, so a hardware-decoded picture never visits
//! CPU memory. What a platform cannot import is reported as an
//! [`ImportError`]; the renderer then reads the picture back instead.

#[cfg(all(feature = "nvdec", any(target_os = "linux", target_os = "windows")))]
mod cuda;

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
}

/// Imports decoder surfaces into one window's GPU context. Lives on the
/// render thread, like the context.
#[derive(Default)]
pub(super) struct Importer {
    #[cfg(all(feature = "nvdec", any(target_os = "linux", target_os = "windows")))]
    cuda: cuda::CudaImporter,
}

impl Importer {
    /// Whether this build imports any surface at all; decoders are only
    /// asked for their own surfaces when it does.
    pub(super) const COMPILED: bool = cfg!(all(
        feature = "nvdec",
        any(target_os = "linux", target_os = "windows")
    ));

    /// Whether some surface can be imported into a `backend` context.
    pub(super) const fn accepts(backend: BackendAPI) -> bool {
        Self::COMPILED && matches!(backend, BackendAPI::OpenGL)
    }

    /// The renderer a window showing video should ask Freya for so that
    /// decoder surfaces can be imported; `None` leaves Freya's choice
    /// alone.
    ///
    /// Freya prefers Vulkan on Linux, which takes no decoder surface
    /// here, so OpenGL is asked for where an importer has something to
    /// gain: the display's GPU is NVIDIA's, whose decoder pictures only
    /// reach textures of an OpenGL context on that same GPU. An explicit
    /// `FREYA_RENDERER` wins.
    pub(super) fn renderer() -> Option<RendererPreference> {
        if !(Self::COMPILED && cfg!(target_os = "linux")) {
            return None;
        }
        if std::env::var_os("FREYA_RENDERER").is_some_and(|value| !value.is_empty()) {
            return None;
        }
        let gpus = ferricast::Gpus::scan();
        let gpus = gpus.as_slice();
        let display = gpus.iter().find(|gpu| gpu.boot_vga).or(gpus.first())?;
        (display.vendor == ferricast::GpuVendor::NVIDIA).then_some(RendererPreference::OpenGl)
    }

    /// `frame` as an image of `context`, sampling the decoder's surface.
    ///
    /// # Errors
    /// The surface kind, its format or the renderer's backend has no
    /// importer, or the platform refused the import.
    #[cfg_attr(
        not(all(feature = "nvdec", any(target_os = "linux", target_os = "windows"))),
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
            (kind, backend) => Err(ImportError::Surface { kind, backend }),
        }
    }
}
