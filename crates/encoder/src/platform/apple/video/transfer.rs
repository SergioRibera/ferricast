//! Fitting captured pixel buffers into the encoder's input on the GPU.
//!
//! A capture buffer rarely has the stream's size (a Retina display cast
//! at 1080p) and may not have its bit depth or range. A
//! `VTPixelTransferSession` scales and converts such a buffer into an
//! IOSurface-backed one from a `CVPixelBufferPool`, which the
//! compression session takes as it takes a matching capture buffer: the
//! picture never passes through CPU memory.
//!
//! Geometry follows [`FrameSize::fit_in`], as the CPU scaler does: the
//! picture is stretched over the output when its placement covers it and
//! letterboxed with black otherwise. Colour follows the configuration:
//! the destination has the configured bit depth and range, and the
//! primaries, transfer function and matrix the configuration specifies
//! (the session converts from what the source buffer signals).

use std::ptr::{self, NonNull};

use ferricast_codec::apple::{BiPlanarFormat, PixelBuffer, hdr_attachments};
use ferricast_core::{BitDepth, CodecError, EncoderConfig, HdrMetadata, PixelFormat};
use objc2_core_foundation::{
    CFBoolean, CFData, CFDictionary, CFNumber, CFRetained, CFString, CFType,
};
use objc2_core_video::{
    CVAttachmentMode, CVPixelBuffer, CVPixelBufferPool, kCVImageBufferCleanApertureKey,
    kCVImageBufferContentLightLevelInfoKey, kCVImageBufferMasteringDisplayColorVolumeKey,
    kCVImageBufferPixelAspectRatioKey, kCVPixelBufferHeightKey,
    kCVPixelBufferIOSurfacePropertiesKey, kCVPixelBufferMetalCompatibilityKey,
    kCVPixelBufferPixelFormatTypeKey, kCVPixelBufferWidthKey,
};
use objc2_video_toolbox::{
    VTPixelTransferSession, VTSessionSetProperty,
    kVTPixelTransferPropertyKey_DestinationColorPrimaries,
    kVTPixelTransferPropertyKey_DestinationTransferFunction,
    kVTPixelTransferPropertyKey_DestinationYCbCrMatrix, kVTPixelTransferPropertyKey_RealTime,
    kVTPixelTransferPropertyKey_ScalingMode, kVTScalingMode_Letterbox, kVTScalingMode_Normal,
};
use tracing::{debug, info, warn};

use super::colour_properties;
use crate::platform::apple::os_status;
use crate::scale::{Fit, FrameSize};

/// Why a picture could not be fitted on the GPU.
#[derive(Debug, thiserror::Error)]
pub(super) enum TransferError {
    #[error("no Core Video pixel format for {0:?}")]
    NoPixelFormat(BiPlanarFormat),
    #[error("the destination colour: {0}")]
    Colour(#[from] CodecError),
    #[error("VTPixelTransferSessionCreate: {}", os_status(*.status))]
    CreateSession { status: i32 },
    #[error("VTPixelTransferSessionCreate returned no session")]
    NoSession,
    #[error("setting {what}: {}", os_status(*.status))]
    SetProperty { what: &'static str, status: i32 },
    #[error("CVPixelBufferPoolCreate: {}", os_status(*.status))]
    CreatePool { status: i32 },
    #[error("CVPixelBufferPoolCreate returned no pool")]
    NoPool,
    #[error("CVPixelBufferPoolCreatePixelBuffer: {}", os_status(*.status))]
    CreateBuffer { status: i32 },
    #[error("CVPixelBufferPoolCreatePixelBuffer returned no buffer")]
    NoBuffer,
    #[error("VTPixelTransferSessionTransferImage: {}", os_status(*.status))]
    Transfer { status: i32 },
}

/// A pixel transfer session and the pool of destination buffers of one
/// encoder configuration.
pub(super) struct PixelTransfer {
    session: CFRetained<VTPixelTransferSession>,
    pool: CFRetained<CVPixelBufferPool>,
    out: FrameSize,
    /// The source size the session's scaling mode was chosen for.
    source: Option<FrameSize>,
}

impl Drop for PixelTransfer {
    fn drop(&mut self) {
        // SAFETY: the session is live; nothing transfers through it
        // while it is dropped.
        unsafe { self.session.invalidate() };
    }
}

impl PixelTransfer {
    /// A session producing pictures `config` describes: its size, its
    /// bit depth and range, the colour it specifies.
    pub(super) fn new(config: &EncoderConfig) -> Result<Self, TransferError> {
        let format = BiPlanarFormat {
            format: match config.bit_depth {
                BitDepth::Eight => PixelFormat::Nv12,
                BitDepth::Ten => PixelFormat::P010,
            },
            range: config.colour.range,
        };
        let os_type = format
            .os_type()
            .ok_or(TransferError::NoPixelFormat(format))?;
        let out = FrameSize::new(config.width, config.height);
        let pool = Self::pool(out, os_type)?;
        let mut raw: *mut VTPixelTransferSession = ptr::null_mut();
        // SAFETY: the out pointer is a valid local.
        let status = unsafe { VTPixelTransferSession::create(None, NonNull::from(&mut raw)) };
        if status != 0 {
            return Err(TransferError::CreateSession { status });
        }
        let session = NonNull::new(raw).ok_or(TransferError::NoSession)?;
        // SAFETY: `create` succeeded and handed over a +1 reference.
        let session = unsafe { CFRetained::from_raw(session) };
        let transfer = Self {
            session,
            pool,
            out,
            source: None,
        };
        // SAFETY: VideoToolbox exports these keys for the life of the process.
        let (real_time, colour_keys) = unsafe {
            (
                kVTPixelTransferPropertyKey_RealTime,
                [
                    kVTPixelTransferPropertyKey_DestinationColorPrimaries,
                    kVTPixelTransferPropertyKey_DestinationTransferFunction,
                    kVTPixelTransferPropertyKey_DestinationYCbCrMatrix,
                ],
            )
        };
        let status = transfer.set(real_time, CFBoolean::new(true).as_ref());
        if status != 0 {
            debug!(status = %os_status(status), "the pixel transfer session ignored the real-time hint");
        }
        // A field the configuration leaves unspecified stays unset: the
        // destination then keeps what the source signals.
        for (key, (what, value)) in colour_keys
            .into_iter()
            .zip(colour_properties(config.colour)?)
        {
            if let Some(value) = value {
                transfer.require(key, value.as_ref(), what)?;
            }
        }
        Ok(transfer)
    }

    /// A pool of IOSurface-backed, Metal-compatible `os_type` buffers of
    /// `size`: what the hardware encoder reads without a copy.
    fn pool(size: FrameSize, os_type: u32) -> Result<CFRetained<CVPixelBufferPool>, TransferError> {
        // SAFETY: CoreVideo exports these keys for the life of the process.
        let keys = unsafe {
            [
                kCVPixelBufferWidthKey,
                kCVPixelBufferHeightKey,
                kCVPixelBufferPixelFormatTypeKey,
                kCVPixelBufferIOSurfacePropertiesKey,
                kCVPixelBufferMetalCompatibilityKey,
            ]
        };
        let width = CFNumber::new_i64(i64::from(size.width));
        let height = CFNumber::new_i64(i64::from(size.height));
        let format = CFNumber::new_i64(i64::from(os_type));
        // An empty IOSurface dictionary asks for IOSurface backing.
        let surface = CFDictionary::<CFString, CFType>::empty();
        let surface: &CFType = (*surface).as_ref();
        let attributes = CFDictionary::<CFString, CFType>::from_slices(
            &keys,
            &[
                width.as_ref(),
                height.as_ref(),
                format.as_ref(),
                surface,
                CFBoolean::new(true).as_ref(),
            ],
        );
        let mut raw: *mut CVPixelBufferPool = ptr::null_mut();
        // SAFETY: the out pointer is a valid local; the dictionary is
        // live and pairs each key with the value type it documents.
        let status = unsafe {
            CVPixelBufferPool::create(
                None,
                None,
                Some(attributes.as_ref()),
                NonNull::from(&mut raw),
            )
        };
        if status != 0 {
            return Err(TransferError::CreatePool { status });
        }
        let pool = NonNull::new(raw).ok_or(TransferError::NoPool)?;
        // SAFETY: `create` succeeded and handed over a +1 reference.
        Ok(unsafe { CFRetained::from_raw(pool) })
    }

    fn set(&self, key: &CFString, value: &CFType) -> i32 {
        // SAFETY: the session is live and `value` has the type the key
        // documents (callers pair them).
        unsafe { VTSessionSetProperty(self.session.as_ref(), key, Some(value)) }
    }

    fn require(
        &self,
        key: &CFString,
        value: &CFType,
        what: &'static str,
    ) -> Result<(), TransferError> {
        match self.set(key, value) {
            0 => Ok(()),
            status => Err(TransferError::SetProperty { what, status }),
        }
    }

    /// Sets the scaling mode for pictures of `source` size, when it
    /// differs from the size of the previous picture.
    fn aim(&mut self, source: FrameSize) -> Result<(), TransferError> {
        if self.source == Some(source) {
            return Ok(());
        }
        let fit = source.fit_in(self.out);
        // SAFETY: VideoToolbox exports these constants for the life of
        // the process.
        let (key, mode) = unsafe {
            (
                kVTPixelTransferPropertyKey_ScalingMode,
                match fit {
                    Fit::Stretch => kVTScalingMode_Normal,
                    Fit::Letterbox(_) => kVTScalingMode_Letterbox,
                },
            )
        };
        self.require(key, mode.as_ref(), "the scaling mode")?;
        info!(
            src_width = source.width,
            src_height = source.height,
            out_width = self.out.width,
            out_height = self.out.height,
            ?fit,
            "encoder: fitting source into the fixed output size on the GPU"
        );
        self.source = Some(source);
        Ok(())
    }

    /// `source` scaled and converted into a buffer from the pool, with
    /// the static HDR metadata `hdr` attached.
    pub(super) fn fit(
        &mut self,
        source: &PixelBuffer,
        hdr: Option<HdrMetadata>,
    ) -> Result<CFRetained<CVPixelBuffer>, TransferError> {
        self.aim(FrameSize::new(source.width(), source.height()))?;
        let mut raw: *mut CVPixelBuffer = ptr::null_mut();
        // SAFETY: the pool is live and the out pointer is a valid local.
        let status = unsafe {
            CVPixelBufferPool::create_pixel_buffer(None, &self.pool, NonNull::from(&mut raw))
        };
        if status != 0 {
            return Err(TransferError::CreateBuffer { status });
        }
        let destination = NonNull::new(raw).ok_or(TransferError::NoBuffer)?;
        // SAFETY: the pool handed over a +1 reference.
        let destination = unsafe { CFRetained::from_raw(destination) };
        // SAFETY: the session and both buffers are live; the destination
        // is not shared yet, and the source is only read.
        let status = unsafe { self.session.transfer_image(source.buffer(), &destination) };
        if status != 0 {
            return Err(TransferError::Transfer { status });
        }
        // SAFETY: CoreVideo exports these keys for the life of the process.
        let (aperture, aspect, display_key, light_key) = unsafe {
            (
                kCVImageBufferCleanApertureKey,
                kCVImageBufferPixelAspectRatioKey,
                kCVImageBufferMasteringDisplayColorVolumeKey,
                kCVImageBufferContentLightLevelInfoKey,
            )
        };
        // The transfer describes the change of shape with a clean
        // aperture and a pixel aspect ratio. The stream is the whole
        // buffer in square pixels, as a buffer filled on the CPU is.
        destination.remove_attachment(aperture);
        destination.remove_attachment(aspect);
        if let Some(hdr) = hdr {
            let (display, light) = hdr_attachments(hdr);
            let display = display.map(|bytes| (display_key, CFData::from_bytes(&bytes)));
            let light = light.map(|bytes| (light_key, CFData::from_bytes(&bytes)));
            for (key, data) in display.into_iter().chain(light) {
                // SAFETY: the buffer is live and not shared yet; both keys
                // take the SEI payload as `CFData`.
                unsafe {
                    destination.set_attachment(
                        key,
                        data.as_ref(),
                        CVAttachmentMode::ShouldPropagate,
                    );
                }
            }
        }
        Ok(destination)
    }
}

/// The GPU fit of one compression session: built on the first picture
/// that needs it, given up for the session's life on its first failure
/// (the CPU path takes over, with no retry per frame).
#[derive(Default)]
pub(super) enum GpuFit {
    #[default]
    Untried,
    Ready(PixelTransfer),
    Unavailable,
}

impl GpuFit {
    /// `source` fitted into the input `config` describes; `None` when
    /// the GPU fit is unavailable, which is logged once.
    pub(super) fn fit(
        &mut self,
        config: &EncoderConfig,
        source: &PixelBuffer,
        hdr: Option<HdrMetadata>,
    ) -> Option<CFRetained<CVPixelBuffer>> {
        if matches!(self, Self::Untried) {
            *self = match PixelTransfer::new(config) {
                Ok(transfer) => Self::Ready(transfer),
                Err(error) => {
                    warn!(%error, "VideoToolbox cannot fit frames on the GPU; fitting them on the CPU");
                    Self::Unavailable
                }
            };
        }
        let Self::Ready(transfer) = self else {
            return None;
        };
        match transfer.fit(source, hdr) {
            Ok(buffer) => Some(buffer),
            Err(error) => {
                warn!(%error, "VideoToolbox failed to fit a frame on the GPU; fitting frames on the CPU from now on");
                *self = Self::Unavailable;
                None
            }
        }
    }
}
