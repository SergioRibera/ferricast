//! GPU frames of the Windows and macOS backends as ferricast
//! [`NativeFrame`]s, the platform surfaces the encoders take directly:
//!
//! - Windows: a [`D3d11Frame`] (the WGC frame pool's texture, or the
//!   DXGI pool's) becomes a [`D3d11Texture`]. Media Foundation encodes
//!   from it on the plugin's device and NVENC maps it into CUDA, so
//!   neither copies it through CPU memory. The texture of a rotated
//!   output carries the turn that sets it upright, which both make on
//!   the GPU.
//! - macOS: an [`IoSurfaceFrame`] (`ScreenCaptureKit`'s NV12 surface)
//!   becomes a [`PixelBuffer`], which `VideoToolbox` compresses as it is.
//!
//! Each surface holds the plugin buffer as its lease: the pool slot goes
//! back to the producer when the last clone of the frame drops.

use std::sync::Arc;

#[cfg(target_os = "windows")]
use ferricast_core::Orientation;
use ferricast_core::{BufferLease, FerricastError, NativeFrame, Result};
use istmo_core::NativeBuffer;
use istmo_screen_capture::FrameMeta;

#[cfg(target_os = "windows")]
use ferricast_codec::mf::{D3d11Texture, Rect};
#[cfg(target_os = "windows")]
use istmo_screen_capture::D3d11Frame;

#[cfg(target_os = "macos")]
use ferricast_codec::apple::PixelBuffer;
#[cfg(target_os = "macos")]
use istmo_screen_capture::IoSurfaceFrame;

/// A D3D11 texture frame as a native frame of the plugin's device.
///
/// `turn` is what sets the picture upright. The frame is the upright
/// picture: its size and damage are the turned ones, and the texture
/// carries the turn for whoever samples it (or reads it back). A
/// mirrored picture, which no encoder here makes on the GPU, is left to
/// the caller: `turn` must then be the identity.
///
/// # Errors
/// A buffer without a [`D3d11Frame`] behind it, or a texture the
/// surface refuses (a format other than BGRA / RGBA / NV12 / P010).
#[cfg(target_os = "windows")]
pub(crate) fn d3d11(
    meta: &FrameMeta,
    buffer: NativeBuffer,
    turn: Orientation,
) -> Result<NativeFrame> {
    let texture = buffer
        .downcast_ref::<D3d11Frame>()
        .ok_or_else(|| {
            FerricastError::Capture("capture: a D3D11 frame without its texture".into())
        })?
        .texture()
        .clone();
    let area = super::frames::content_area(meta.size, meta.content_rect);
    let visible = Rect {
        x: area.x,
        y: area.y,
        width: area.width,
        height: area.height,
    };
    let surface = D3d11Texture::leased(texture, 0, visible, BufferLease::new(buffer))
        .map_err(|e| FerricastError::Capture(format!("capture: D3D11 frame: {e}")))?
        .with_orientation(turn);
    let (width, height) = surface.upright_size();
    Ok(NativeFrame {
        width,
        height,
        timestamp_us: meta.wall_us,
        colour: None,
        hdr: None,
        surface: Arc::new(surface),
        damage: area
            .damage(meta)
            .oriented(turn, visible.width, visible.height),
    })
}

/// An `IOSurface`-backed `CVPixelBuffer` frame as a native frame.
///
/// # Errors
/// A buffer without an [`IoSurfaceFrame`] behind it, or a pixel buffer
/// that is not NV12 / P010 (the only layouts [`PixelBuffer`] carries).
#[cfg(target_os = "macos")]
#[allow(
    unsafe_code,
    reason = "retaining the CVPixelBuffer the plugin frame owns; the block carries a SAFETY comment"
)]
pub(crate) fn io_surface(meta: &FrameMeta, buffer: NativeBuffer) -> Result<NativeFrame> {
    use objc2_core_foundation::CFRetained;
    use objc2_core_video::CVPixelBuffer;

    let frame = buffer.downcast_ref::<IoSurfaceFrame>().ok_or_else(|| {
        FerricastError::Capture("capture: an IOSurface frame without its pixel buffer".into())
    })?;
    let raw = frame.pixel_buffer_ptr().cast::<CVPixelBuffer>();
    // SAFETY: `raw` is the frame's own retained `CVPixelBufferRef`, valid
    // while `frame` (borrowed from `buffer`, alive here) lives; `retain`
    // takes a reference of its own, so the result outlives the borrow.
    let pixels = unsafe { CFRetained::retain(raw) };
    let surface = PixelBuffer::leased(pixels, BufferLease::new(buffer))
        .map_err(|e| FerricastError::Capture(format!("capture: IOSurface frame: {e}")))?;
    Ok(NativeFrame {
        width: meta.size.width,
        height: meta.size.height,
        timestamp_us: meta.wall_us,
        colour: surface.colour(),
        hdr: surface.hdr(),
        surface: Arc::new(surface),
        damage: super::frames::buffer_damage(meta),
    })
}
