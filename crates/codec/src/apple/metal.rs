//! The planes of a [`PixelBuffer`] as Metal textures.
//!
//! A [`MetalTextureCache`] wraps the `IOSurface` behind an NV12 or P010
//! buffer in one `MTLTexture` per plane, so a Metal renderer samples the
//! picture where `VideoToolbox` decoded it. Nothing is copied: the
//! textures alias the buffer's memory for as long as the [`MetalPlane`]s
//! live.

use std::ffi::c_void;
use std::fmt;
use std::ptr::{self, NonNull};

use ferricast_core::PixelFormat;
use objc2::rc::Retained;
use objc2::runtime::ProtocolObject;
use objc2_core_foundation::CFRetained;
use objc2_core_video::{
    CVMetalTexture, CVMetalTextureCache, CVMetalTextureGetTexture, CVPixelBufferGetHeightOfPlane,
    CVPixelBufferGetWidthOfPlane,
};
use objc2_metal::{MTLCreateSystemDefaultDevice, MTLPixelFormat, MTLTexture};

use super::PixelBuffer;

/// `kCVReturnSuccess`.
const SUCCESS: i32 = 0;

/// Why a pixel buffer's planes were not wrapped in Metal textures.
#[derive(Debug, Clone, Copy, PartialEq, Eq, thiserror::Error)]
pub enum MetalError {
    /// The system has no Metal device.
    #[error("the system has no Metal device")]
    NoDevice,
    /// `CVMetalTextureCacheCreate` failed.
    #[error("CVMetalTextureCacheCreate: CVReturn {0}")]
    Cache(i32),
    /// `CVMetalTextureCacheCreateTextureFromImage` failed: the buffer is
    /// not IOSurface-backed, or not Metal-compatible.
    #[error("CVMetalTextureCacheCreateTextureFromImage, plane {plane}: CVReturn {status}")]
    Texture {
        /// Index of the plane.
        plane: usize,
        /// The `CVReturn` code.
        status: i32,
    },
    /// Core Video made a texture object that carries no `MTLTexture`.
    #[error("plane {0} has no Metal texture")]
    Empty(usize),
    /// The buffer is neither NV12 nor P010.
    #[error("{0:?} buffers have no Metal plane textures")]
    Format(PixelFormat),
}

/// A Core Video texture cache on the system's default Metal device.
pub struct MetalTextureCache {
    cache: CFRetained<CVMetalTextureCache>,
}

impl fmt::Debug for MetalTextureCache {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("MetalTextureCache").finish_non_exhaustive()
    }
}

impl MetalTextureCache {
    /// A cache whose textures belong to the system's default Metal
    /// device: the one `MTLCreateSystemDefaultDevice` hands every caller
    /// in the process, a renderer built on it included.
    ///
    /// # Errors
    /// [`MetalError::NoDevice`] without a Metal device,
    /// [`MetalError::Cache`] when Core Video refuses the cache.
    pub fn system_default() -> Result<Self, MetalError> {
        let device = MTLCreateSystemDefaultDevice().ok_or(MetalError::NoDevice)?;
        let mut cache: *mut CVMetalTextureCache = ptr::null_mut();
        // SAFETY: both attribute dictionaries may be null; `device` is a
        // live Metal device and `cache` a valid out pointer.
        let status = unsafe {
            CVMetalTextureCache::create(None, None, &device, None, NonNull::from(&mut cache))
        };
        let cache = NonNull::new(cache)
            .filter(|_| status == SUCCESS)
            .ok_or(MetalError::Cache(status))?;
        Ok(Self {
            // SAFETY: Core Video returned the cache retained (the create
            // rule) and this is its only owner.
            cache: unsafe { CFRetained::from_raw(cache) },
        })
    }

    /// The luma and chroma planes of `buffer` as textures: one- and
    /// two-channel, 8-bit normalised for NV12 and 16-bit for P010.
    ///
    /// # Errors
    /// [`MetalError::Texture`] when the buffer is not IOSurface-backed
    /// and Metal-compatible, [`MetalError::Format`] for a buffer that is
    /// not biplanar 4:2:0.
    pub fn planes(&self, buffer: &PixelBuffer) -> Result<[MetalPlane; 2], MetalError> {
        let formats = match buffer.format().format {
            PixelFormat::Nv12 => [MTLPixelFormat::R8Unorm, MTLPixelFormat::RG8Unorm],
            PixelFormat::P010 => [MTLPixelFormat::R16Unorm, MTLPixelFormat::RG16Unorm],
            other => return Err(MetalError::Format(other)),
        };
        let [luma, chroma] = formats;
        Ok([self.plane(buffer, 0, luma)?, self.plane(buffer, 1, chroma)?])
    }

    fn plane(
        &self,
        buffer: &PixelBuffer,
        plane: usize,
        format: MTLPixelFormat,
    ) -> Result<MetalPlane, MetalError> {
        let image = buffer.buffer();
        let width = CVPixelBufferGetWidthOfPlane(image, plane);
        let height = CVPixelBufferGetHeightOfPlane(image, plane);
        let mut texture: *mut CVMetalTexture = ptr::null_mut();
        // SAFETY: the cache and the buffer are live, the attribute
        // dictionary may be null and `texture` is a valid out pointer;
        // Core Video checks the plane index and format against the
        // buffer and reports a mismatch as an error.
        let status = unsafe {
            CVMetalTextureCache::create_texture_from_image(
                None,
                &self.cache,
                image,
                None,
                format,
                width,
                height,
                plane,
                NonNull::from(&mut texture),
            )
        };
        let texture = NonNull::new(texture)
            .filter(|_| status == SUCCESS)
            .ok_or(MetalError::Texture { plane, status })?;
        // SAFETY: Core Video returned the texture object retained (the
        // create rule) and this is its only owner.
        let texture = unsafe { CFRetained::from_raw(texture) };
        let metal = CVMetalTextureGetTexture(&texture).ok_or(MetalError::Empty(plane))?;
        Ok(MetalPlane {
            metal,
            _texture: texture,
            width,
            height,
        })
    }

    /// Lets the cache drop the textures whose [`MetalPlane`]s are gone.
    /// Core Video asks for this once in a while, typically per frame.
    pub fn flush(&self) {
        self.cache.flush(0);
    }
}

/// One plane of a pixel buffer as a Metal texture. The texture aliases
/// the buffer's `IOSurface`: keep the buffer (its frame) alive, unchanged,
/// for as long as something samples it.
pub struct MetalPlane {
    metal: Retained<ProtocolObject<dyn MTLTexture>>,
    /// Core Video's handle on the texture: while it lives the cache
    /// neither recycles the texture nor considers the surface unused.
    _texture: CFRetained<CVMetalTexture>,
    width: usize,
    height: usize,
}

impl fmt::Debug for MetalPlane {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("MetalPlane")
            .field("width", &self.width)
            .field("height", &self.height)
            .finish_non_exhaustive()
    }
}

impl MetalPlane {
    /// The `id<MTLTexture>`, for a renderer that takes one as a raw
    /// handle. Valid while this plane lives; a renderer that keeps it
    /// longer retains it itself.
    #[must_use]
    pub fn as_ptr(&self) -> *const c_void {
        Retained::as_ptr(&self.metal).cast()
    }

    /// Width in texels.
    #[must_use]
    pub fn width(&self) -> usize {
        self.width
    }

    /// Height in texels.
    #[must_use]
    pub fn height(&self) -> usize {
        self.height
    }
}
