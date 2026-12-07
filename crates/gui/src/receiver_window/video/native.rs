//! Decoder surfaces as textures of the window's GPU context.
//!
//! Each platform's importer wraps (or fills on the GPU) textures the
//! renderer samples directly, so a hardware-decoded picture never visits
//! CPU memory. What a platform cannot import is reported as an
//! [`ImportError`]; the renderer then reads the picture back instead.

use ferricast::{NativeFrame, SurfaceKind};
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
}

/// Imports decoder surfaces into one window's GPU context. Lives on the
/// render thread, like the context.
#[derive(Default)]
pub(super) struct Importer {}

impl Importer {
    /// Whether this build imports any surface at all; decoders are only
    /// asked for their own surfaces when it does.
    pub(super) const COMPILED: bool = false;

    /// Whether some surface can be imported into a `backend` context.
    pub(super) const fn accepts(_backend: BackendAPI) -> bool {
        false
    }

    /// `frame` as an image of `context`, sampling the decoder's surface.
    ///
    /// # Errors
    /// The surface kind, its format or the renderer's backend has no
    /// importer, or the platform refused the import.
    #[expect(
        clippy::unused_self,
        reason = "the platform importers keep their textures in `self`"
    )]
    pub(super) fn import(
        &mut self,
        context: &mut RecordingContext,
        frame: &NativeFrame,
    ) -> Result<Image, ImportError> {
        Err(ImportError::Surface {
            kind: frame.kind(),
            backend: context.backend(),
        })
    }
}
