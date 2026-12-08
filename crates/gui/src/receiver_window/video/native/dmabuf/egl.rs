//! The EGL and OpenGL calls that turn a DMA-BUF plane into a texture of
//! the renderer's context (`EGL_EXT_image_dma_buf_import`, then
//! `GL_OES_EGL_image`). Everything here works on the context that is
//! current on the calling thread, and refuses to when it is not the one
//! the textures were made in.

use std::ffi::c_void;

use ferricast::DmaBufImage;
use khronos_egl as egl;
use skia_safe::gpu::{self, BackendTexture, Mipmapped, Protected};

/// `EGL_EXT_image_dma_buf_import` and its `_modifiers` companion.
const LINUX_DMA_BUF: egl::Enum = 0x3270;
const LINUX_DRM_FOURCC: egl::Attrib = 0x3271;
const DMA_BUF_PLANE0_FD: egl::Attrib = 0x3272;
const DMA_BUF_PLANE0_OFFSET: egl::Attrib = 0x3273;
const DMA_BUF_PLANE0_PITCH: egl::Attrib = 0x3274;
const DMA_BUF_PLANE0_MODIFIER_LO: egl::Attrib = 0x3443;
const DMA_BUF_PLANE0_MODIFIER_HI: egl::Attrib = 0x3444;
/// `DRM_FORMAT_MOD_INVALID`: the buffer's layout is the driver's secret,
/// and no modifier is passed along.
const MODIFIER_INVALID: u64 = 0x00ff_ffff_ffff_ffff;

const TEXTURE_2D: u32 = 0x0DE1;
const TEXTURE_MAG_FILTER: u32 = 0x2800;
const TEXTURE_MIN_FILTER: u32 = 0x2801;
const TEXTURE_WRAP_S: u32 = 0x2802;
const TEXTURE_WRAP_T: u32 = 0x2803;
const LINEAR: i32 = 0x2601;
const CLAMP_TO_EDGE: i32 = 0x812F;

/// Why a DMA-BUF plane did not become a texture.
#[derive(Debug, thiserror::Error)]
pub(in crate::receiver_window::video) enum EglError {
    #[error("libEGL does not load: {0}")]
    Load(String),
    #[error("the renderer's OpenGL context is not a current EGL context")]
    NotCurrent,
    #[error("the OpenGL context has no {0}")]
    Missing(&'static str),
    #[error("EGL refused the DMA-BUF plane: {0}")]
    Image(#[source] egl::Error),
    #[error("OpenGL error {0:#06x} attaching the DMA-BUF plane to a texture")]
    Texture(u32),
}

/// The OpenGL entry points used, resolved through EGL so no OpenGL
/// library is linked.
struct Gl {
    gen_textures: unsafe extern "system" fn(i32, *mut u32),
    bind_texture: unsafe extern "system" fn(u32, u32),
    tex_parameter_i: unsafe extern "system" fn(u32, u32, i32),
    image_target_texture: unsafe extern "system" fn(u32, *const c_void),
    delete_textures: unsafe extern "system" fn(i32, *const u32),
    get_error: unsafe extern "system" fn() -> u32,
}

/// The renderer's EGL display and OpenGL context, as found current.
pub(super) struct Egl {
    instance: egl::DynamicInstance<egl::EGL1_5>,
    display: egl::Display,
    context: egl::Context,
    gl: Gl,
}

/// A texture sampling one DMA-BUF plane. Freed with [`Egl::delete`]; one
/// dropped instead leaks until its context goes.
pub(super) struct PlaneTexture {
    id: u32,
    image: egl::Image,
}

impl Egl {
    /// The EGL context current on this thread.
    ///
    /// # Errors
    /// No EGL 1.5 library, no current EGL context (the renderer runs on
    /// GLX), or a context without `GL_OES_EGL_image`.
    pub(super) fn current() -> Result<Self, EglError> {
        // SAFETY: loads the system's libEGL, the library the renderer's
        // context was made with; its initialisers are those of any EGL
        // client.
        let instance = unsafe { egl::DynamicInstance::<egl::EGL1_5>::load_required() }
            .map_err(|error| EglError::Load(error.to_string()))?;
        let display = instance.get_current_display().ok_or(EglError::NotCurrent)?;
        let context = instance.get_current_context().ok_or(EglError::NotCurrent)?;
        let entry = |name: &'static str| {
            instance
                .get_proc_address(name)
                .ok_or(EglError::Missing(name))
        };
        // SAFETY (all six): each address is the entry point EGL resolved
        // for that name, whose C signature is the one it is cast to; only
        // the argument list differs from `extern "system" fn()`.
        let gl = unsafe {
            Gl {
                gen_textures: std::mem::transmute::<
                    extern "system" fn(),
                    unsafe extern "system" fn(i32, *mut u32),
                >(entry("glGenTextures")?),
                bind_texture: std::mem::transmute::<
                    extern "system" fn(),
                    unsafe extern "system" fn(u32, u32),
                >(entry("glBindTexture")?),
                tex_parameter_i: std::mem::transmute::<
                    extern "system" fn(),
                    unsafe extern "system" fn(u32, u32, i32),
                >(entry("glTexParameteri")?),
                image_target_texture: std::mem::transmute::<
                    extern "system" fn(),
                    unsafe extern "system" fn(u32, *const c_void),
                >(entry("glEGLImageTargetTexture2DOES")?),
                delete_textures: std::mem::transmute::<
                    extern "system" fn(),
                    unsafe extern "system" fn(i32, *const u32),
                >(entry("glDeleteTextures")?),
                get_error: std::mem::transmute::<
                    extern "system" fn(),
                    unsafe extern "system" fn() -> u32,
                >(entry("glGetError")?),
            }
        };
        Ok(Self {
            instance,
            display,
            context,
            gl,
        })
    }

    /// Whether the context the textures live in is the current one.
    pub(super) fn is_current(&self) -> bool {
        self.instance.get_current_context() == Some(self.context)
    }

    /// A texture sampling `plane`, linearly filtered and clamped.
    ///
    /// # Errors
    /// The context is not current any more, EGL does not take the plane
    /// (format, modifier), or OpenGL does not attach it to a texture.
    pub(super) fn texture(&self, plane: &DmaBufImage) -> Result<PlaneTexture, EglError> {
        if !self.is_current() {
            return Err(EglError::NotCurrent);
        }
        let memory = &plane.plane;
        let mut attributes = vec![
            egl::WIDTH as egl::Attrib,
            plane.width as egl::Attrib,
            egl::HEIGHT as egl::Attrib,
            plane.height as egl::Attrib,
            LINUX_DRM_FOURCC,
            plane.fourcc as egl::Attrib,
            DMA_BUF_PLANE0_FD,
            // A descriptor is a small non-negative number.
            usize::try_from(memory.fd.as_raw_fd()).unwrap_or(usize::MAX),
            DMA_BUF_PLANE0_OFFSET,
            memory.offset as egl::Attrib,
            DMA_BUF_PLANE0_PITCH,
            memory.stride as egl::Attrib,
        ];
        if memory.modifier != MODIFIER_INVALID {
            attributes.extend([
                DMA_BUF_PLANE0_MODIFIER_LO,
                (memory.modifier & 0xffff_ffff) as egl::Attrib,
                DMA_BUF_PLANE0_MODIFIER_HI,
                (memory.modifier >> 32) as egl::Attrib,
            ]);
        }
        attributes.push(egl::ATTRIB_NONE);
        // SAFETY: the extension wants no context and no client buffer for
        // a DMA-BUF: null handles, which is what these are.
        let (no_context, no_buffer) = unsafe {
            (
                egl::Context::from_ptr(egl::NO_CONTEXT),
                egl::ClientBuffer::from_ptr(std::ptr::null_mut()),
            )
        };
        // EGL takes its own reference to the memory; the descriptor is
        // only read during the call.
        let image = self
            .instance
            .create_image(
                self.display,
                no_context,
                LINUX_DMA_BUF,
                no_buffer,
                &attributes,
            )
            .map_err(EglError::Image)?;

        let mut id = 0;
        // SAFETY: the context these entry points belong to is current
        // (checked above); `id` is storage for the one name asked for,
        // and `image` is a live EGL image of this context's display.
        let error = unsafe {
            // Errors raised before are somebody else's.
            while (self.gl.get_error)() != 0 {}
            (self.gl.gen_textures)(1, &raw mut id);
            (self.gl.bind_texture)(TEXTURE_2D, id);
            (self.gl.tex_parameter_i)(TEXTURE_2D, TEXTURE_MIN_FILTER, LINEAR);
            (self.gl.tex_parameter_i)(TEXTURE_2D, TEXTURE_MAG_FILTER, LINEAR);
            (self.gl.tex_parameter_i)(TEXTURE_2D, TEXTURE_WRAP_S, CLAMP_TO_EDGE);
            (self.gl.tex_parameter_i)(TEXTURE_2D, TEXTURE_WRAP_T, CLAMP_TO_EDGE);
            (self.gl.image_target_texture)(TEXTURE_2D, image.as_ptr().cast_const());
            let error = (self.gl.get_error)();
            (self.gl.bind_texture)(TEXTURE_2D, 0);
            error
        };
        let texture = PlaneTexture { id, image };
        if error != 0 {
            self.delete(&texture);
            return Err(EglError::Texture(error));
        }
        Ok(texture)
    }

    /// Frees `texture`. Without its context current only the EGL image
    /// goes; the texture name then lives until the context does.
    pub(super) fn delete(&self, texture: &PlaneTexture) {
        if self.is_current() {
            // SAFETY: the texture's context is current and `texture.id`
            // names a texture made in it by `Self::texture`.
            unsafe { (self.gl.delete_textures)(1, &raw const texture.id) };
        }
        if let Err(error) = self.instance.destroy_image(self.display, texture.image) {
            tracing::debug!(%error, "receiver window: an EGL image was not destroyed");
        }
    }
}

impl PlaneTexture {
    /// The texture as Skia takes it: `width` × `height` texels of the
    /// sized OpenGL format `format`. Borrowed, so it must outlive every
    /// image made of it.
    pub(super) fn backend(&self, (width, height): (i32, i32), format: u32) -> BackendTexture {
        let info = gpu::gl::TextureInfo {
            target: TEXTURE_2D,
            id: self.id,
            format,
            protected: Protected::No,
        };
        // SAFETY: `self.id` is a complete 2D texture of the renderer's
        // context whose storage (the DMA-BUF plane) has this size and a
        // layout `format` describes.
        unsafe {
            gpu::backend_textures::make_gl((width, height), Mipmapped::No, info, "video plane")
        }
    }
}
