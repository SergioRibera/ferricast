//! Zero-copy import of Direct3D 11 textures (Windows screen capture) into
//! CUDA, so NVENC encodes them without the CPU touching a pixel.
//!
//! A texture is registered once (`cuGraphicsD3D11RegisterResource`, read
//! only) as a [`D3d11Resource`] and mapped for each frame
//! ([`D3d11Resource::map`]) on the stream whose kernels read it:
//! `cuGraphicsMapResources` orders the mapping after the Direct3D work
//! already issued on the texture, and the unmap (when the
//! [`MappedTexture`] drops) orders later Direct3D work after the CUDA
//! work queued on that stream, so nothing waits on the host.
//!
//! Only a texture of the CUDA device's own GPU registers: a texture of
//! another adapter fails with the driver's error, and the caller reads it
//! back instead. [`luid`] gives the device's adapter LUID to check up
//! front.

use std::ffi::c_void;
use std::ptr::{self, NonNull};
use std::sync::Arc;

use crate::cuda::{ArrayView, Context, Device, Stream};
use crate::error::{CheckStatus as _, Error, Result};
use crate::loader::{CudaLibrary, Required};
use crate::sys::cuda as sys;

/// The CUDA entry points of Direct3D 11 interop, all present.
#[derive(Clone, Copy)]
struct Functions {
    register: Required<sys::tcuGraphicsD3D11RegisterResource>,
    unregister: Required<sys::tcuGraphicsUnregisterResource>,
    map: Required<sys::tcuGraphicsMapResources>,
    unmap: Required<sys::tcuGraphicsUnmapResources>,
    array: Required<sys::tcuGraphicsSubResourceGetMappedArray>,
}

impl Functions {
    fn get() -> Result<Self> {
        let cuda = CudaLibrary::get()?;
        let missing = |symbol: &str| Error::Unsupported {
            what: "CUDA Direct3D 11 interop",
            reason: format!("the CUDA driver has no {symbol}"),
        };
        Ok(Self {
            register: cuda
                .graphics_d3d11_register_resource
                .ok_or_else(|| missing("cuGraphicsD3D11RegisterResource"))?,
            unregister: cuda
                .graphics_unregister_resource
                .ok_or_else(|| missing("cuGraphicsUnregisterResource"))?,
            map: cuda
                .graphics_map_resources
                .ok_or_else(|| missing("cuGraphicsMapResources"))?,
            unmap: cuda
                .graphics_unmap_resources
                .ok_or_else(|| missing("cuGraphicsUnmapResources"))?,
            array: cuda
                .graphics_sub_resource_get_mapped_array
                .ok_or_else(|| missing("cuGraphicsSubResourceGetMappedArray"))?,
        })
    }
}

/// The LUID of the adapter `device` is (`cuDeviceGetLuid`), as the
/// little-endian `u64` DXGI reports (`LowPart | HighPart << 32`).
///
/// # Errors
/// [`Error::Unsupported`] when the driver lacks `cuDeviceGetLuid` (not
/// Windows), [`Error::Cuda`].
pub fn luid(device: Device) -> Result<u64> {
    let cuda = CudaLibrary::get()?;
    let get = cuda.device_get_luid.ok_or_else(|| Error::Unsupported {
        what: "adapter LUIDs",
        reason: "the CUDA driver has no cuDeviceGetLuid".into(),
    })?;
    let mut bytes: [std::ffi::c_char; 8] = [0; 8];
    let mut mask = 0;
    // SAFETY: an 8-byte buffer and a valid out-pointer, as documented.
    unsafe { get(bytes.as_mut_ptr(), &raw mut mask, device.raw()) }.check("cuDeviceGetLuid")?;
    Ok(u64::from_le_bytes(bytes.map(|byte| byte.to_ne_bytes()[0])))
}

/// A Direct3D 11 texture registered with one CUDA context, unregistered
/// on drop (after the context's queued work).
pub struct D3d11Resource {
    resource: NonNull<sys::CUgraphicsResource_st>,
    functions: Functions,
    context: Arc<Context>,
}

// SAFETY: a graphics resource handle has no thread affinity; every call
// on it pushes its context on the calling thread. Not `Sync`: mapping
// needs `&mut`.
unsafe impl Send for D3d11Resource {}

impl std::fmt::Debug for D3d11Resource {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("D3d11Resource")
            .field("resource", &self.resource)
            .finish_non_exhaustive()
    }
}

impl D3d11Resource {
    /// Registers `texture` (an `ID3D11Resource*`) for reading.
    ///
    /// # Safety
    /// `texture` must be a live `ID3D11Texture2D` (or other
    /// `ID3D11Resource`) that stays alive until this value drops.
    ///
    /// # Errors
    /// [`Error::Unsupported`] without Direct3D 11 interop in the driver;
    /// [`Error::Cuda`] when CUDA refuses the texture (another adapter's,
    /// a format it cannot map).
    pub unsafe fn register(context: &Arc<Context>, texture: *mut c_void) -> Result<Self> {
        let functions = Functions::get()?;
        let _current = context.guard()?;
        let mut raw = ptr::null_mut();
        let flags = sys::CUgraphicsRegisterFlags::CU_GRAPHICS_REGISTER_FLAGS_READ_ONLY.0;
        // SAFETY: the context is current; the caller guarantees `texture`
        // is a live Direct3D 11 resource; valid out-pointer.
        unsafe { (functions.register)(&raw mut raw, texture, flags) }
            .check("cuGraphicsD3D11RegisterResource")?;
        let resource = NonNull::new(raw).ok_or(Error::UnexpectedValue {
            call: "cuGraphicsD3D11RegisterResource",
            what: "a resource",
            value: "null".into(),
        })?;
        Ok(Self {
            resource,
            functions,
            context: Arc::clone(context),
        })
    }

    /// The context it is registered with.
    #[must_use]
    pub fn context(&self) -> &Arc<Context> {
        &self.context
    }

    /// Maps the texture on `stream` and lends array slice `subresource`
    /// (`width` × `height`, the texture's size) until the returned value
    /// drops, which unmaps it on the same stream.
    ///
    /// # Errors
    /// [`Error::Cuda`]: the map, or a subresource CUDA does not expose as
    /// an array.
    pub fn map<'a>(
        &'a mut self,
        stream: &'a Stream,
        subresource: u32,
        width: u32,
        height: u32,
    ) -> Result<MappedTexture<'a>> {
        let mut array = ptr::null_mut();
        let got = {
            let _current = self.context.guard()?;
            let mut resource = self.resource.as_ptr();
            // SAFETY: the context is current; one registered resource and a
            // stream of the same context.
            unsafe { (self.functions.map)(1, &raw mut resource, stream.raw()) }
                .check("cuGraphicsMapResources")?;
            // SAFETY: the resource is mapped; valid out-pointer.
            unsafe { (self.functions.array)(&raw mut array, resource, subresource, 0) }
                .check("cuGraphicsSubResourceGetMappedArray")
        };
        let mapped = MappedTexture {
            resource: self,
            stream,
            array,
            width,
            height,
        };
        got?;
        if array.is_null() {
            return Err(Error::UnexpectedValue {
                call: "cuGraphicsSubResourceGetMappedArray",
                what: "an array",
                value: "null".into(),
            });
        }
        Ok(mapped)
    }
}

impl Drop for D3d11Resource {
    fn drop(&mut self) {
        // Work queued on the texture (a kernel reading it) must not
        // outlive the registration.
        if let Err(error) = self.context.synchronize() {
            tracing::warn!(%error, "waiting for CUDA work before unregistering a D3D11 texture");
        }
        let unregistered = self.context.guard().and_then(|_current| {
            // SAFETY: registered on this context, not mapped (a mapping
            // borrows `self`), and not used again.
            unsafe { (self.functions.unregister)(self.resource.as_ptr()) }
                .check("cuGraphicsUnregisterResource")
        });
        if let Err(error) = unregistered {
            tracing::warn!(%error, "unregistering a D3D11 texture from CUDA");
        }
    }
}

/// A registered texture mapped on a stream; unmapped on that stream when
/// dropped, after the work queued there.
pub struct MappedTexture<'a> {
    resource: &'a mut D3d11Resource,
    stream: &'a Stream,
    array: sys::CUarray,
    width: u32,
    height: u32,
}

impl std::fmt::Debug for MappedTexture<'_> {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("MappedTexture")
            .field("width", &self.width)
            .field("height", &self.height)
            .finish_non_exhaustive()
    }
}

impl MappedTexture<'_> {
    /// The texture's pixels as a CUDA array, for kernels queued on the
    /// mapping's stream.
    #[must_use]
    pub fn array(&self) -> ArrayView<'_> {
        // SAFETY: the array belongs to the mapped resource of this
        // context, is `width` × `height`, and stays mapped until `self`
        // drops; the unmap is ordered after the work queued on the stream
        // the array is lent for.
        unsafe { ArrayView::from_raw(self.array, &self.resource.context, self.width, self.height) }
    }
}

impl Drop for MappedTexture<'_> {
    fn drop(&mut self) {
        let unmapped = self.resource.context.guard().and_then(|_current| {
            let mut resource = self.resource.resource.as_ptr();
            // SAFETY: mapped on this stream by `map`; unmapped once.
            unsafe { (self.resource.functions.unmap)(1, &raw mut resource, self.stream.raw()) }
                .check("cuGraphicsUnmapResources")
        });
        if let Err(error) = unmapped {
            tracing::warn!(%error, "unmapping a D3D11 texture from CUDA");
        }
    }
}
