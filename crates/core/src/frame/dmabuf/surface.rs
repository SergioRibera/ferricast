//! Decoded pictures that stay in the DMA-BUFs of a decoder's surface (a
//! VA-API surface exported with `vaExportSurfaceHandle`), one image per
//! plane, for a renderer that imports them.

use std::any::Any;
use std::fmt;

use super::DmaBufPlane;
use crate::frame::{
    BufferLease, FrameError, NativeSurface, PixelFormat, SurfaceKind, SurfacePixels,
};

/// One plane of a [`DmaBufSurface`], described as an image of its own so
/// a GPU API imports it without knowing the picture's layout.
#[derive(Debug, Clone)]
pub struct DmaBufImage {
    /// The DRM fourcc of this plane alone (`R8` for NV12's luma, `GR88`
    /// or `RG88` for its chroma).
    pub fourcc: u32,
    /// The picture's size in this plane's samples.
    pub width: u32,
    pub height: u32,
    pub plane: DmaBufPlane,
}

/// Copies a surface's picture into CPU memory; see
/// [`NativeSurface::readback`].
type Reader = dyn Fn() -> Result<SurfacePixels, FrameError> + Send + Sync;

/// A decoded picture in DMA-BUF planes.
///
/// The descriptors keep the memory alive; the producer's lease keeps the
/// picture in it, so the decoder does not reuse the surface while a clone
/// of the frame is around.
pub struct DmaBufSurface {
    format: PixelFormat,
    images: Vec<DmaBufImage>,
    reader: Box<Reader>,
    lease: Option<BufferLease>,
}

impl DmaBufSurface {
    /// A `format` picture in `images` (luma first), read back with
    /// `reader` by whoever cannot import it.
    #[must_use]
    pub fn new(
        format: PixelFormat,
        images: Vec<DmaBufImage>,
        reader: impl Fn() -> Result<SurfacePixels, FrameError> + Send + Sync + 'static,
    ) -> Self {
        Self {
            format,
            images,
            reader: Box::new(reader),
            lease: None,
        }
    }

    /// Holds `lease` for as long as the surface lives.
    #[must_use]
    pub fn with_lease(mut self, lease: BufferLease) -> Self {
        self.lease = Some(lease);
        self
    }

    /// The planes, luma first.
    #[must_use]
    pub fn images(&self) -> &[DmaBufImage] {
        &self.images
    }
}

impl fmt::Debug for DmaBufSurface {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("DmaBufSurface")
            .field("format", &self.format)
            .field("images", &self.images)
            .field("lease", &self.lease)
            .finish_non_exhaustive()
    }
}

impl NativeSurface for DmaBufSurface {
    fn kind(&self) -> SurfaceKind {
        SurfaceKind::DmaBuf
    }

    fn format(&self) -> PixelFormat {
        self.format
    }

    fn readback(&self) -> Result<SurfacePixels, FrameError> {
        (self.reader)()
    }

    fn as_any(&self) -> &dyn Any {
        self
    }
}

#[cfg(test)]
mod tests {
    use std::sync::Arc;
    use std::sync::atomic::{AtomicBool, Ordering};

    use bytes::Bytes;

    use super::*;

    struct Returned(Arc<AtomicBool>);

    impl Drop for Returned {
        fn drop(&mut self) {
            self.0.store(true, Ordering::SeqCst);
        }
    }

    #[test]
    fn the_surface_reads_back_through_its_producer_and_returns_the_lease_on_drop() {
        let returned = Arc::new(AtomicBool::new(false));
        let surface = DmaBufSurface::new(PixelFormat::Nv12, Vec::new(), || {
            Ok(SurfacePixels {
                stride: 2,
                data: Bytes::from_static(&[1, 2, 3, 4, 5, 6]),
            })
        })
        .with_lease(BufferLease::new(Returned(Arc::clone(&returned))));
        assert_eq!(surface.kind(), SurfaceKind::DmaBuf);
        assert_eq!(surface.readback().unwrap().data.len(), 6);
        assert!(!returned.load(Ordering::SeqCst));
        drop(surface);
        assert!(returned.load(Ordering::SeqCst));
    }
}
