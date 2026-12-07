//! OpenGL textures as CUDA arrays, so a decoded picture reaches a renderer
//! without the CPU touching a pixel.
//!
//! A texture is registered once (`cuGraphicsGLRegisterImage`, write only)
//! as a [`GlImage`] and mapped for each picture ([`GlImage::map`]) on the
//! stream whose copies fill it: `cuGraphicsMapResources` orders the
//! mapping after the OpenGL work already issued on the texture, and the
//! unmap (when the [`MappedImage`] drops) orders later OpenGL work after
//! the CUDA work queued on that stream, so nothing waits on the host.
//!
//! Only a texture of an OpenGL context on the CUDA device's own GPU
//! registers: with another vendor's context current the driver refuses,
//! and the caller reads the picture back instead.
//!
//! CUDA finds the texture through the OpenGL context current on the
//! calling thread, so a [`GlImage`] remembers which one that was
//! ([`GlContext::current`]) and refuses to work under another.

use std::ffi::c_void;
use std::ptr::{self, NonNull};
use std::sync::{Arc, OnceLock};

use libloading::Library;

use crate::cuda::{ArrayView, Context, Stream};
use crate::error::{CheckStatus as _, Error, Result};
use crate::loader::{CudaLibrary, Required};
use crate::sys::cuda as sys;

/// `GL_TEXTURE_2D`, the target of the textures [`GlImage::register`]
/// takes.
pub const TEXTURE_2D: u32 = 0x0DE1;

/// The identity of an OpenGL context, for telling whether the one a
/// texture belongs to is still the current one.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub struct GlContext(NonNull<c_void>);

/// `eglGetCurrentContext`, `glXGetCurrentContext` and
/// `wglGetCurrentContext` alike: no argument, the context or null.
type GetCurrentContext = unsafe extern "system" fn() -> *mut c_void;

/// Where a thread's current OpenGL context can be asked for: the window
/// system bindings an application may have made it current through.
#[cfg(not(target_os = "windows"))]
const BINDINGS: &[(&str, &str)] = &[
    ("libEGL.so.1", "eglGetCurrentContext"),
    ("libGLX.so.0", "glXGetCurrentContext"),
    ("libGL.so.1", "glXGetCurrentContext"),
];
#[cfg(target_os = "windows")]
const BINDINGS: &[(&str, &str)] = &[
    ("opengl32.dll", "wglGetCurrentContext"),
    ("libEGL.dll", "eglGetCurrentContext"),
];

impl GlContext {
    /// The OpenGL context current on the calling thread, `None` without
    /// one.
    #[must_use]
    pub fn current() -> Option<Self> {
        static QUERIES: OnceLock<Vec<GetCurrentContext>> = OnceLock::new();
        QUERIES
            .get_or_init(Self::queries)
            .iter()
            // SAFETY: the entry points take no argument and only read the
            // calling thread's binding.
            .find_map(|query| NonNull::new(unsafe { query() }))
            .map(Self)
    }

    /// The current-context queries of every binding library present,
    /// loaded once and never unloaded (the pointers stay valid).
    fn queries() -> Vec<GetCurrentContext> {
        BINDINGS
            .iter()
            .filter_map(|&(library, symbol)| {
                // SAFETY: the system's OpenGL binding libraries run no
                // initialisation with requirements on the caller.
                let library = unsafe { Library::new(library) }.ok()?;
                // SAFETY: the type is the symbol's, from `egl.h`, `glx.h`
                // and `wingdi.h`.
                let query = unsafe { library.get::<GetCurrentContext>(symbol) }
                    .ok()
                    .map(|symbol| *symbol)?;
                // Never unloaded: the pointer is kept for the process.
                std::mem::forget(library);
                Some(query)
            })
            .collect()
    }
}

/// The CUDA entry points of OpenGL interop, all present.
#[derive(Clone, Copy)]
struct Functions {
    register: Required<sys::tcuGraphicsGLRegisterImage>,
    unregister: Required<sys::tcuGraphicsUnregisterResource>,
    map: Required<sys::tcuGraphicsMapResources>,
    unmap: Required<sys::tcuGraphicsUnmapResources>,
    array: Required<sys::tcuGraphicsSubResourceGetMappedArray>,
}

impl Functions {
    fn get() -> Result<Self> {
        let cuda = CudaLibrary::get()?;
        let missing = |symbol: &str| Error::Unsupported {
            what: "CUDA OpenGL interop",
            reason: format!("the CUDA driver has no {symbol}"),
        };
        Ok(Self {
            register: cuda
                .graphics_gl_register_image
                .ok_or_else(|| missing("cuGraphicsGLRegisterImage"))?,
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

/// An OpenGL texture registered with one CUDA context, unregistered on
/// drop (after the context's queued work).
///
/// Not `Send`: it belongs to the thread its OpenGL context is current on.
pub struct GlImage {
    resource: NonNull<sys::CUgraphicsResource_st>,
    functions: Functions,
    context: Arc<Context>,
    /// The OpenGL context the texture belongs to.
    gl: GlContext,
}

impl std::fmt::Debug for GlImage {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("GlImage")
            .field("resource", &self.resource)
            .finish_non_exhaustive()
    }
}

impl GlImage {
    /// Registers level 0 of the `GL_TEXTURE_2D` texture `texture` for
    /// writing (its previous content is discarded by each mapping).
    ///
    /// The registration is dropped without telling CUDA when the value
    /// drops while another OpenGL context (or none) is current: CUDA then
    /// keeps it until its own context goes.
    ///
    /// # Safety
    /// `texture` must name a live 2D texture with storage, of the OpenGL
    /// context current on the calling thread, and stay alive for as long
    /// as this value is mapped.
    ///
    /// # Errors
    /// [`Error::Unsupported`] without OpenGL interop in the driver or
    /// without a current OpenGL context; [`Error::Cuda`] when CUDA
    /// refuses the texture (an OpenGL context of another GPU, a format it
    /// cannot map).
    pub unsafe fn register(context: &Arc<Context>, texture: u32) -> Result<Self> {
        let functions = Functions::get()?;
        let gl = GlContext::current().ok_or_else(Self::not_current)?;
        let _current = context.guard()?;
        let mut raw = ptr::null_mut();
        let flags = sys::CUgraphicsRegisterFlags::CU_GRAPHICS_REGISTER_FLAGS_WRITE_DISCARD.0;
        // SAFETY: the CUDA context is current; the caller guarantees
        // `texture` is a live texture of the current OpenGL context;
        // valid out-pointer.
        unsafe { (functions.register)(&raw mut raw, texture, TEXTURE_2D, flags) }
            .check("cuGraphicsGLRegisterImage")?;
        let resource = NonNull::new(raw).ok_or(Error::UnexpectedValue {
            call: "cuGraphicsGLRegisterImage",
            what: "a resource",
            value: "null".into(),
        })?;
        Ok(Self {
            resource,
            functions,
            context: Arc::clone(context),
            gl,
        })
    }

    fn not_current() -> Error {
        Error::Unsupported {
            what: "CUDA OpenGL interop",
            reason: "the texture's OpenGL context is not current on this thread".into(),
        }
    }

    /// Whether the texture's OpenGL context is the calling thread's
    /// current one, which every CUDA call on the registration needs.
    fn is_current(&self) -> bool {
        GlContext::current() == Some(self.gl)
    }

    /// The context it is registered with.
    #[must_use]
    pub fn context(&self) -> &Arc<Context> {
        &self.context
    }

    /// Maps the texture on `stream` and lends it as a `width` × `height`
    /// array (the texture's size) until the returned value drops, which
    /// unmaps it on the same stream.
    ///
    /// # Errors
    /// [`Error::Unsupported`] when the texture's OpenGL context is not
    /// current; [`Error::Cuda`]: the map, or a texture CUDA does not
    /// expose as an array.
    pub fn map<'a>(
        &'a mut self,
        stream: &'a Stream,
        width: u32,
        height: u32,
    ) -> Result<MappedImage<'a>> {
        if !self.is_current() {
            return Err(Self::not_current());
        }
        let mut array = ptr::null_mut();
        let got = {
            let _current = self.context.guard()?;
            let mut resource = self.resource.as_ptr();
            // SAFETY: the CUDA context is current, and so is the texture's
            // OpenGL context (checked above); one registered resource and
            // a stream of the same context.
            unsafe { (self.functions.map)(1, &raw mut resource, stream.raw()) }
                .check("cuGraphicsMapResources")?;
            // SAFETY: the resource is mapped; valid out-pointer.
            unsafe { (self.functions.array)(&raw mut array, resource, 0, 0) }
                .check("cuGraphicsSubResourceGetMappedArray")
        };
        let mapped = MappedImage {
            image: self,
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

impl Drop for GlImage {
    fn drop(&mut self) {
        if !self.is_current() {
            // CUDA would look the texture up in whatever context is
            // current instead. The registration stays with the CUDA
            // context, which outlives every window's renderer.
            tracing::debug!("an OpenGL texture stays registered with CUDA: its context is gone");
            return;
        }
        // Work queued on the texture (a copy into it) must not outlive the
        // registration.
        if let Err(error) = self.context.synchronize() {
            tracing::warn!(%error, "waiting for CUDA work before unregistering an OpenGL texture");
        }
        let unregistered = self.context.guard().and_then(|_current| {
            // SAFETY: registered on this context, not mapped (a mapping
            // borrows `self`), and not used again.
            unsafe { (self.functions.unregister)(self.resource.as_ptr()) }
                .check("cuGraphicsUnregisterResource")
        });
        if let Err(error) = unregistered {
            tracing::warn!(%error, "unregistering an OpenGL texture from CUDA");
        }
    }
}

/// A registered texture mapped on a stream; unmapped on that stream when
/// dropped, after the work queued there.
pub struct MappedImage<'a> {
    image: &'a mut GlImage,
    stream: &'a Stream,
    array: sys::CUarray,
    width: u32,
    height: u32,
}

impl std::fmt::Debug for MappedImage<'_> {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("MappedImage")
            .field("width", &self.width)
            .field("height", &self.height)
            .finish_non_exhaustive()
    }
}

impl MappedImage<'_> {
    /// The texture's pixels as a CUDA array, for copies queued on the
    /// mapping's stream.
    #[must_use]
    pub fn array(&self) -> ArrayView<'_> {
        // SAFETY: the array belongs to the mapped resource of this
        // context, is `width` × `height`, and stays mapped until `self`
        // drops; the unmap is ordered after the work queued on the stream
        // the array is lent for.
        unsafe { ArrayView::from_raw(self.array, &self.image.context, self.width, self.height) }
    }
}

impl Drop for MappedImage<'_> {
    fn drop(&mut self) {
        // A mapping lives within one call on the render thread; should the
        // OpenGL context change under it anyway, CUDA keeps the mapping
        // rather than being pointed at another context's textures.
        if !self.image.is_current() {
            tracing::warn!("an OpenGL texture stays mapped by CUDA: its context is not current");
            return;
        }
        let unmapped = self.image.context.guard().and_then(|_current| {
            let mut resource = self.image.resource.as_ptr();
            // SAFETY: mapped on this stream by `map`; unmapped once.
            unsafe { (self.image.functions.unmap)(1, &raw mut resource, self.stream.raw()) }
                .check("cuGraphicsUnmapResources")
        });
        if let Err(error) = unmapped {
            tracing::warn!(%error, "unmapping an OpenGL texture from CUDA");
        }
    }
}
