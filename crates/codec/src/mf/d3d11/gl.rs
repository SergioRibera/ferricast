//! Direct3D 11 decoder pictures as textures of an OpenGL (WGL) context.
//!
//! OpenGL cannot sample a decoder's NV12 / P010 texture array, and
//! `WGL_NV_DX_interop2` shares no YCbCr format. A [`GlPresenter`]
//! therefore blits each picture, on the decoder's own device, into an RGB
//! texture of its own (`ID3D11VideoContext::VideoProcessorBlt`: the
//! YCbCr conversion and the crop to the visible picture in one pass) and
//! shares that texture with the OpenGL context current on the thread. The
//! picture never leaves the GPU.
//!
//! - What the blit does to the colours is a [`Conversion`]: 8-bit BT.601
//!   and BT.709 pictures go to BGRA through the processor's original
//!   colour interface; BT.2020 and ten-bit ones need its named colour
//!   spaces (`ID3D11VideoContext1`), which keep the picture's primaries
//!   and transfer function, and ten-bit ones a `R10G10B10A2` texture.
//!   The driver is asked whether it converts a pair of spaces before it
//!   is given one; what it does not convert is an error, and the caller
//!   reads the picture back.
//! - A shared texture is either Direct3D's to write or OpenGL's to
//!   sample (`wglDXLockObjectsNV`). The presenter rotates through
//!   [`TARGETS`] of them and takes one back only when it comes round
//!   again, so the pictures a renderer is still drawing stay locked for
//!   it.
//! - Every call on the immediate (video) context runs under the device's
//!   multithread lock, as everywhere in this module.
//! - The WGL entry points belong to the context the presenter was opened
//!   under; every method checks that it is the current one. A presenter
//!   dropped while another context is current leaves its registrations
//!   to die with their context: they cannot be released from elsewhere.
//! - A device is only shared with a context that renders on the same
//!   adapter. The decoders cannot ask a window which adapter that is,
//!   so the window's thread says ([`RendererAdapter`]).

use std::ffi::{CStr, c_void};
use std::sync::{Mutex, PoisonError};

use ferricast_core::{
    CodecError, CodecResult, ColourRange, Luid, NativeSurface, Operation, PixelFormat, YuvColour,
    YuvMatrix,
};
use windows::Win32::Foundation::RECT;
use windows::Win32::Graphics::Direct3D11::{
    D3D11_BIND_RENDER_TARGET, D3D11_BIND_SHADER_RESOURCE, D3D11_TEX2D_VPIV, D3D11_TEX2D_VPOV,
    D3D11_TEXTURE2D_DESC, D3D11_USAGE_DEFAULT, D3D11_VIDEO_FRAME_FORMAT_PROGRESSIVE,
    D3D11_VIDEO_PROCESSOR_COLOR_SPACE, D3D11_VIDEO_PROCESSOR_CONTENT_DESC,
    D3D11_VIDEO_PROCESSOR_INPUT_VIEW_DESC, D3D11_VIDEO_PROCESSOR_INPUT_VIEW_DESC_0,
    D3D11_VIDEO_PROCESSOR_OUTPUT_VIEW_DESC, D3D11_VIDEO_PROCESSOR_OUTPUT_VIEW_DESC_0,
    D3D11_VIDEO_PROCESSOR_STREAM, D3D11_VIDEO_USAGE_PLAYBACK_NORMAL,
    D3D11_VPIV_DIMENSION_TEXTURE2D, D3D11_VPOV_DIMENSION_TEXTURE2D, ID3D11Device, ID3D11Texture2D,
    ID3D11VideoContext, ID3D11VideoContext1, ID3D11VideoDevice, ID3D11VideoProcessor,
    ID3D11VideoProcessorEnumerator, ID3D11VideoProcessorEnumerator1, ID3D11VideoProcessorInputView,
    ID3D11VideoProcessorOutputView,
};
use windows::Win32::Graphics::Dxgi::Common::{
    DXGI_COLOR_SPACE_RGB_FULL_G22_NONE_P709, DXGI_COLOR_SPACE_RGB_FULL_G22_NONE_P2020,
    DXGI_COLOR_SPACE_RGB_FULL_G2084_NONE_P2020, DXGI_COLOR_SPACE_TYPE,
    DXGI_COLOR_SPACE_YCBCR_FULL_G22_LEFT_P709, DXGI_COLOR_SPACE_YCBCR_FULL_G22_LEFT_P2020,
    DXGI_COLOR_SPACE_YCBCR_STUDIO_G22_LEFT_P709, DXGI_COLOR_SPACE_YCBCR_STUDIO_G22_LEFT_P2020,
    DXGI_COLOR_SPACE_YCBCR_STUDIO_G22_TOPLEFT_P2020,
    DXGI_COLOR_SPACE_YCBCR_STUDIO_G2084_LEFT_P2020,
    DXGI_COLOR_SPACE_YCBCR_STUDIO_G2084_TOPLEFT_P2020, DXGI_FORMAT, DXGI_FORMAT_B8G8R8A8_UNORM,
    DXGI_FORMAT_NV12, DXGI_FORMAT_P010, DXGI_FORMAT_R10G10B10A2_UNORM, DXGI_RATIONAL,
    DXGI_SAMPLE_DESC,
};
use windows::Win32::Graphics::OpenGL::{
    HGLRC, glDeleteTextures, glGenTextures, glGetIntegerv, glGetString, wglGetCurrentContext,
    wglGetProcAddress,
};
use windows::core::{BOOL, Interface, PCSTR, s};

use super::super::{BACKEND, MfResult};
use super::{ContextLock, D3d11Texture, adapter_of};
use crate::video_processor::{ColourSpace, Conversion, RgbTarget, SpacePair, Spaces};

// `ColourSpace`'s discriminants are handed to Direct3D as they are.
const _: () = assert!(
    DXGI_COLOR_SPACE_RGB_FULL_G22_NONE_P709.0 == ColourSpace::RgbFullG22P709.code()
        && DXGI_COLOR_SPACE_YCBCR_STUDIO_G22_LEFT_P709.0
            == ColourSpace::YcbcrStudioG22LeftP709.code()
        && DXGI_COLOR_SPACE_YCBCR_FULL_G22_LEFT_P709.0 == ColourSpace::YcbcrFullG22LeftP709.code()
        && DXGI_COLOR_SPACE_YCBCR_STUDIO_G22_LEFT_P2020.0
            == ColourSpace::YcbcrStudioG22LeftP2020.code()
        && DXGI_COLOR_SPACE_YCBCR_FULL_G22_LEFT_P2020.0
            == ColourSpace::YcbcrFullG22LeftP2020.code()
        && DXGI_COLOR_SPACE_RGB_FULL_G2084_NONE_P2020.0 == ColourSpace::RgbFullG2084P2020.code()
        && DXGI_COLOR_SPACE_YCBCR_STUDIO_G2084_LEFT_P2020.0
            == ColourSpace::YcbcrStudioG2084LeftP2020.code()
        && DXGI_COLOR_SPACE_YCBCR_STUDIO_G22_TOPLEFT_P2020.0
            == ColourSpace::YcbcrStudioG22TopLeftP2020.code()
        && DXGI_COLOR_SPACE_YCBCR_STUDIO_G2084_TOPLEFT_P2020.0
            == ColourSpace::YcbcrStudioG2084TopLeftP2020.code()
        && DXGI_COLOR_SPACE_RGB_FULL_G22_NONE_P2020.0 == ColourSpace::RgbFullG22P2020.code()
);

/// Shared textures the pictures rotate through: the one on screen, the
/// one before it (which the renderer may still be drawing) and the one
/// being written.
const TARGETS: usize = 3;
/// Decoder texture slices whose input views are kept; a decoder's pool
/// holds about as many.
const INPUT_VIEWS: usize = 32;
/// `D3D11_VIDEO_PROCESSOR_FORMAT_SUPPORT_OUTPUT`.
const OUTPUT_SUPPORT: u32 = 0x2;
/// `GL_TEXTURE_2D`.
const TEXTURE_2D: u32 = 0x0DE1;
/// `WGL_ACCESS_READ_ONLY_NV`: OpenGL only samples the shared textures.
const ACCESS_READ_ONLY: u32 = 0;
/// `GL_EXTENSIONS`.
const EXTENSIONS: u32 = 0x1F03;
/// `GL_NUM_EXTENSIONS`.
const NUM_EXTENSIONS: u32 = 0x821D;
/// `GL_DEVICE_LUID_EXT`.
const DEVICE_LUID: u32 = 0x9599;
/// The extensions either of which defines [`DEVICE_LUID`].
const LUID_EXTENSIONS: [&[u8]; 2] = [b"GL_EXT_memory_object_win32", b"GL_EXT_semaphore_win32"];
/// The colour space of the shared textures: full-range RGB.
static RGB_FULL: D3D11_VIDEO_PROCESSOR_COLOR_SPACE =
    D3D11_VIDEO_PROCESSOR_COLOR_SPACE { _bitfield: 0 };

fn fail(what: impl Into<String>) -> CodecError {
    CodecError::backend(BACKEND, Operation::Decode, what.into())
}

/// The Direct3D format of the shared textures of `target`.
const fn target_format(target: RgbTarget) -> DXGI_FORMAT {
    match target {
        RgbTarget::Bgra8 => DXGI_FORMAT_B8G8R8A8_UNORM,
        RgbTarget::Rgb10A2 => DXGI_FORMAT_R10G10B10A2_UNORM,
    }
}

const fn named(space: ColourSpace) -> DXGI_COLOR_SPACE_TYPE {
    DXGI_COLOR_SPACE_TYPE(space.code())
}

/// The colour spaces of one blit, in the words of the interface that
/// takes them.
#[derive(Clone, Copy)]
enum Colours {
    /// `ID3D11VideoContext`: the stream's space, the output full-range RGB.
    Legacy(D3D11_VIDEO_PROCESSOR_COLOR_SPACE),
    /// `ID3D11VideoContext1`.
    Named(SpacePair),
}

/// The video processor's colour space for YCbCr of `colour`; `None` for
/// BT.2020, which this interface cannot name.
fn stream_space(colour: YuvColour) -> Option<D3D11_VIDEO_PROCESSOR_COLOR_SPACE> {
    let bt709 = match colour.matrix {
        YuvMatrix::Bt601 => false,
        YuvMatrix::Bt709 => true,
        YuvMatrix::Bt2020 => return None,
    };
    // `Nominal_Range` (bits 4-5): 1 = 16-235, 2 = 0-255.
    let nominal = if colour.range == ColourRange::Full {
        2
    } else {
        1
    };
    Some(D3D11_VIDEO_PROCESSOR_COLOR_SPACE {
        // `YCbCr_Matrix` is bit 2; `Usage` 0 (playback), `RGB_Range` 0.
        _bitfield: (u32::from(bt709) << 2) | (nominal << 4),
    })
}

/// A `WGL_NV_DX_interop` handle (a device or a registered object).
type Handle = *mut c_void;
/// What `wglGetProcAddress` returns.
type Proc = unsafe extern "system" fn() -> isize;
/// `wglDXOpenDeviceNV`.
type OpenDevice = unsafe extern "system" fn(dx_device: *mut c_void) -> Handle;
/// `wglDXCloseDeviceNV`.
type CloseDevice = unsafe extern "system" fn(device: Handle) -> i32;
/// `wglDXRegisterObjectNV`.
type RegisterObject = unsafe extern "system" fn(
    device: Handle,
    dx_object: *mut c_void,
    name: u32,
    target: u32,
    access: u32,
) -> Handle;
/// `wglDXUnregisterObjectNV`.
type UnregisterObject = unsafe extern "system" fn(device: Handle, object: Handle) -> i32;
/// `wglDXLockObjectsNV` and `wglDXUnlockObjectsNV`.
type LockObjects =
    unsafe extern "system" fn(device: Handle, count: i32, objects: *mut Handle) -> i32;

/// `glGetStringi`.
type GetStringI = unsafe extern "system" fn(name: u32, index: u32) -> *const u8;
/// `glGetUnsignedBytevEXT`.
type GetUnsignedByteV = unsafe extern "system" fn(pname: u32, data: *mut u8);

/// The adapter the last OpenGL context asked renders on.
static RENDERER: Mutex<Option<Luid>> = Mutex::new(None);

/// The adapter the windows' OpenGL renderer draws on, for the decoders.
///
/// A decoder's pictures reach an OpenGL context without a copy only
/// when both are on one adapter, and a decoder opens knowing nothing of
/// the window that will show its pictures. The window's thread therefore
/// says which adapter its context is on ([`Self::learn`]), and a decoder
/// whose configuration leaves the GPU open decodes there
/// ([`Self::known`]). A decoder opened before any window drew does not
/// know yet: its pictures are read back when the adapters differ.
#[derive(Debug, Clone, Copy)]
pub struct RendererAdapter;

impl RendererAdapter {
    /// Asks the OpenGL context current on this thread which adapter it
    /// renders on, and remembers the answer for [`Self::known`]. `None`,
    /// and nothing remembered, without a context or when its driver does
    /// not say (`GL_EXT_memory_object_win32`).
    pub fn learn() -> Option<Luid> {
        let adapter = Self::of_current_context()?;
        *RENDERER.lock().unwrap_or_else(PoisonError::into_inner) = Some(adapter);
        Some(adapter)
    }

    /// The adapter last learnt.
    #[must_use]
    pub fn known() -> Option<Luid> {
        *RENDERER.lock().unwrap_or_else(PoisonError::into_inner)
    }

    fn of_current_context() -> Option<Luid> {
        // SAFETY: plain query of the calling thread's state.
        if unsafe { wglGetCurrentContext() }.is_invalid() || !Self::context_names_adapters() {
            return None;
        }
        // SAFETY: a context is current (checked above) and the name is a
        // NUL-terminated literal; the call only looks the name up.
        let query = unsafe { wglGetProcAddress(s!("glGetUnsignedBytevEXT")) }?;
        // SAFETY: the entry point is cast to the signature
        // EXT_external_objects gives the name it was looked up by;
        // function pointers all have one size.
        let query = unsafe { std::mem::transmute::<Proc, GetUnsignedByteV>(query) };
        let mut bytes = [0_u8; 8];
        // SAFETY: the context advertises an extension that defines the
        // name asked for, which fills `LUID_SIZE_EXT` (8) bytes.
        unsafe { query(DEVICE_LUID, bytes.as_mut_ptr()) };
        // A driver that left the bytes alone gave no answer.
        (bytes != [0; 8]).then(|| Luid::from_le_bytes(bytes))
    }

    /// Whether the current context advertises an extension that defines
    /// [`DEVICE_LUID`].
    fn context_names_adapters() -> bool {
        let wanted = |name: &[u8]| LUID_EXTENSIONS.contains(&name);
        // SAFETY: a context is current (the caller checked) and the name
        // is a NUL-terminated literal; the call only looks the name up.
        if let Some(indexed) = unsafe { wglGetProcAddress(s!("glGetStringi")) } {
            // SAFETY: the entry point is cast to the signature OpenGL 3.0
            // gives the name; function pointers all have one size.
            let indexed = unsafe { std::mem::transmute::<Proc, GetStringI>(indexed) };
            let mut count = 0;
            // SAFETY: `count` is storage for the one integer asked for.
            unsafe { glGetIntegerv(NUM_EXTENSIONS, &raw mut count) };
            (0..u32::try_from(count).unwrap_or(0)).any(|index| {
                // SAFETY: `index` is below the count the context gave.
                let name = unsafe { indexed(EXTENSIONS, index) };
                // SAFETY: a non-null result is a NUL-terminated string
                // the context owns and never frees while it lives.
                !name.is_null() && wanted(unsafe { CStr::from_ptr(name.cast()) }.to_bytes())
            })
        } else {
            // A context older than OpenGL 3.0 lists them in one string.
            // SAFETY: plain query of the current context.
            let names = unsafe { glGetString(EXTENSIONS) };
            // SAFETY: as for the indexed names above.
            !names.is_null()
                && unsafe { CStr::from_ptr(names.cast_const().cast()) }
                    .to_bytes()
                    .split(|byte| *byte == b' ')
                    .any(wanted)
        }
    }
}

/// A Direct3D device opened for sharing with one OpenGL context, and
/// that context's `WGL_NV_DX_interop` entry points.
struct Interop {
    context: HGLRC,
    device: Handle,
    close: CloseDevice,
    register: RegisterObject,
    unregister: UnregisterObject,
    lock: LockObjects,
    unlock: LockObjects,
}

impl Interop {
    /// Opens `device` for sharing with the OpenGL context current on
    /// this thread.
    fn open(device: &ID3D11Device) -> CodecResult<Self> {
        // SAFETY: plain query of the calling thread's state.
        let context = unsafe { wglGetCurrentContext() };
        if context.is_invalid() {
            return Err(fail("no OpenGL context is current on this thread"));
        }
        let entry = |name: PCSTR| -> CodecResult<Proc> {
            // SAFETY: a context is current (checked above) and `name` is
            // a NUL-terminated literal; the call only looks the name up.
            unsafe { wglGetProcAddress(name) }
                .ok_or_else(|| fail("the OpenGL driver has no WGL_NV_DX_interop"))
        };
        // SAFETY: each entry point is cast to the signature the
        // WGL_NV_DX_interop specification gives the name it was looked
        // up by; function pointers all have one size.
        let (open, close, register, unregister, lock, unlock) = unsafe {
            (
                std::mem::transmute::<Proc, OpenDevice>(entry(s!("wglDXOpenDeviceNV"))?),
                std::mem::transmute::<Proc, CloseDevice>(entry(s!("wglDXCloseDeviceNV"))?),
                std::mem::transmute::<Proc, RegisterObject>(entry(s!("wglDXRegisterObjectNV"))?),
                std::mem::transmute::<Proc, UnregisterObject>(entry(s!(
                    "wglDXUnregisterObjectNV"
                ))?),
                std::mem::transmute::<Proc, LockObjects>(entry(s!("wglDXLockObjectsNV"))?),
                std::mem::transmute::<Proc, LockObjects>(entry(s!("wglDXUnlockObjectsNV"))?),
            )
        };
        // SAFETY: the context the entry point belongs to is current and
        // `device` is a live Direct3D 11 device, which the driver
        // references for as long as the handle is open.
        let handle = unsafe { open(device.as_raw()) };
        if handle.is_null() {
            // Direct3D 11 devices need the extension's second revision,
            // and a device on the adapter the context renders on.
            return Err(match (adapter_of(device), RendererAdapter::learn()) {
                (Some(decoder), Some(renderer)) if decoder != renderer => fail(format!(
                    "the decoder's Direct3D 11 device is on adapter {decoder} and the OpenGL \
                     context on {renderer}: wglDXOpenDeviceNV shares nothing across adapters"
                )),
                _ => fail("wglDXOpenDeviceNV refused the decoder's Direct3D 11 device"),
            });
        }
        Ok(Self {
            context,
            device: handle,
            close,
            register,
            unregister,
            lock,
            unlock,
        })
    }

    /// Whether the context the device was opened under is current.
    fn is_current(&self) -> bool {
        // SAFETY: plain query of the calling thread's state.
        unsafe { wglGetCurrentContext() == self.context }
    }
}

impl Drop for Interop {
    fn drop(&mut self) {
        if !self.is_current() {
            // The handle goes with its context.
            return;
        }
        // SAFETY: the handle's context is current and the handle is
        // open; nothing is registered with it any more (the presenter
        // releases its targets first).
        if unsafe { (self.close)(self.device) } == 0 {
            tracing::debug!("wglDXCloseDeviceNV failed");
        }
    }
}

/// An input view of one decoder texture slice (the texture is held, so
/// the pointer the view is keyed by cannot be reused while cached).
struct InputView {
    texture: ID3D11Texture2D,
    subresource: u32,
    view: ID3D11VideoProcessorInputView,
}

/// One shared RGB texture.
struct Target {
    /// Kept alive for the registration.
    _texture: ID3D11Texture2D,
    view: ID3D11VideoProcessorOutputView,
    /// The OpenGL texture name the Direct3D texture is registered as.
    name: u32,
    object: Handle,
    /// Whether OpenGL holds it (`wglDXLockObjectsNV`).
    locked: bool,
}

/// A picture as an OpenGL texture: `GL_TEXTURE_2D` name `texture`,
/// `width`×`height` texels of RGBA laid out as `target` says, the
/// picture's first row at `t = 0`. The RGB is coded as the picture's
/// YCbCr was (its transfer function, its primaries), full range. OpenGL
/// may sample it until its presenter has shown [`TARGETS`]` - 1` more
/// pictures or is dropped.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct GlPicture {
    /// The texture name, in the context the presenter was opened under.
    pub texture: u32,
    /// The texels: 8 bits a channel (`GL_RGBA8`) or 10 (`GL_RGB10_A2`).
    pub target: RgbTarget,
    /// Width in texels.
    pub width: u32,
    /// Height in texels.
    pub height: u32,
}

/// Shows the pictures of one Direct3D 11 device, all of one size and
/// converted alike, as textures of one OpenGL context. Lives on that
/// context's thread.
#[allow(
    missing_debug_implementations,
    reason = "holds COM interfaces, which have no useful Debug"
)]
pub struct GlPresenter {
    targets: Vec<Target>,
    next: usize,
    views: Vec<InputView>,
    /// Declared after `targets`, whose registrations `Drop` releases
    /// before this closes the device.
    interop: Interop,
    device: ID3D11Device,
    video: ID3D11VideoDevice,
    enumerator: ID3D11VideoProcessorEnumerator,
    processor: ID3D11VideoProcessor,
    width: u32,
    height: u32,
    target: RgbTarget,
    /// Whether the colours are named through `ID3D11VideoContext1`. One
    /// processor is only ever told its colours through one interface:
    /// what the other's setting becomes then is not specified.
    named: bool,
    /// The pair the driver accepted for the last named conversion.
    accepted: Option<(Conversion, SpacePair)>,
}

impl GlPresenter {
    /// A presenter of pictures like `source` (its device, its visible
    /// size) converted by `conversion`, in the OpenGL context current on
    /// this thread.
    ///
    /// # Errors
    /// No context is current, its driver lacks `WGL_NV_DX_interop2` or
    /// refuses `source`'s device (another adapter's, typically), or the
    /// device has no video processor that writes the conversion's
    /// target.
    pub fn new(source: &D3d11Texture, conversion: &Conversion) -> CodecResult<Self> {
        let op = Operation::Decode;
        let device = source.device(op)?;
        let visible = source.visible();
        let video = device
            .cast::<ID3D11VideoDevice>()
            .mf(op, "QueryInterface(ID3D11VideoDevice)")?;
        let rate = DXGI_RATIONAL {
            Numerator: 60,
            Denominator: 1,
        };
        let content = D3D11_VIDEO_PROCESSOR_CONTENT_DESC {
            InputFrameFormat: D3D11_VIDEO_FRAME_FORMAT_PROGRESSIVE,
            InputFrameRate: rate,
            InputWidth: visible.width,
            InputHeight: visible.height,
            OutputFrameRate: rate,
            OutputWidth: visible.width,
            OutputHeight: visible.height,
            Usage: D3D11_VIDEO_USAGE_PLAYBACK_NORMAL,
        };
        // SAFETY: a valid content description; plain COM call.
        let enumerator = unsafe { video.CreateVideoProcessorEnumerator(&raw const content) }
            .mf(op, "ID3D11VideoDevice::CreateVideoProcessorEnumerator")?;
        // SAFETY: plain COM call on the live enumerator.
        let format = target_format(conversion.target);
        // SAFETY: plain COM call on the live enumerator.
        let support = unsafe { enumerator.CheckVideoProcessorFormat(format) }.mf(
            op,
            "ID3D11VideoProcessorEnumerator::CheckVideoProcessorFormat",
        )?;
        if support & OUTPUT_SUPPORT == 0 {
            return Err(fail(match conversion.target {
                RgbTarget::Bgra8 => "the Direct3D 11 video processor cannot write BGRA here",
                RgbTarget::Rgb10A2 => {
                    "the Direct3D 11 video processor cannot write R10G10B10A2 here"
                }
            }));
        }
        // SAFETY: plain COM call; rate conversion 0 is always valid.
        let processor = unsafe { video.CreateVideoProcessor(&enumerator, 0) }
            .mf(op, "ID3D11VideoDevice::CreateVideoProcessor")?;
        let interop = Interop::open(&device)?;
        Ok(Self {
            targets: Vec::new(),
            next: 0,
            views: Vec::new(),
            interop,
            device,
            video,
            enumerator,
            processor,
            width: visible.width,
            height: visible.height,
            target: conversion.target,
            named: matches!(conversion.spaces, Spaces::Named(_)),
            accepted: None,
        })
    }

    /// Whether this presenter shows `source` converted by `conversion`:
    /// its device, its visible size, the conversion's target and colour
    /// interface, and the presenter's OpenGL context is the current one.
    #[must_use]
    pub fn fits(&self, source: &D3d11Texture, conversion: &Conversion) -> bool {
        let visible = source.visible();
        (visible.width, visible.height) == (self.width, self.height)
            && conversion.target == self.target
            && matches!(conversion.spaces, Spaces::Named(_)) == self.named
            && self.interop.is_current()
            && source
                .device(Operation::Decode)
                .is_ok_and(|device| device == self.device)
    }

    /// `source`'s visible picture, converted by `conversion`, in the
    /// next shared texture, which OpenGL may sample from then on.
    ///
    /// # Errors
    /// A picture this presenter does not show (see [`Self::fits`]), a
    /// turned one, one whose colours the driver does not convert, or a
    /// failed view, blit or lock.
    pub fn present(
        &mut self,
        source: &D3d11Texture,
        conversion: &Conversion,
    ) -> CodecResult<GlPicture> {
        if !self.fits(source, conversion) {
            return Err(fail(
                "the presenter was opened for another device, size, conversion or OpenGL context",
            ));
        }
        if !source.orientation().is_identity() {
            return Err(fail("turned pictures are not presented"));
        }
        let colours = match conversion.spaces {
            Spaces::Legacy(colour) => Colours::Legacy(
                stream_space(colour)
                    .filter(|_| source.format() == PixelFormat::Nv12)
                    .ok_or_else(|| {
                        fail("only 8-bit BT.601 / BT.709 NV12 pictures have unnamed colours")
                    })?,
            ),
            Spaces::Named(_) => Colours::Named(self.accepted_pair(source, conversion)?),
        };
        let input = self.input_view(source)?;
        let index = self.target()?;
        self.release(index)?;
        self.blit(source, input, index, colours)?;

        let target = &mut self.targets[index];
        let mut object = target.object;
        // SAFETY: the interop context is current (`fits`); `object` is a
        // live registration of its device, not locked; the lock is where
        // the driver orders OpenGL's sampling after the blit queued above.
        if unsafe { (self.interop.lock)(self.interop.device, 1, &raw mut object) } == 0 {
            return Err(fail("wglDXLockObjectsNV failed"));
        }
        target.locked = true;
        Ok(GlPicture {
            texture: target.name,
            target: self.target,
            width: self.width,
            height: self.height,
        })
    }

    /// The first pair of `conversion`'s named spaces the driver says it
    /// converts between `source`'s format and the shared textures'.
    fn accepted_pair(
        &mut self,
        source: &D3d11Texture,
        conversion: &Conversion,
    ) -> CodecResult<SpacePair> {
        if let Some((known, pair)) = self.accepted
            && known == *conversion
        {
            return Ok(pair);
        }
        let input = match source.format() {
            PixelFormat::Nv12 => DXGI_FORMAT_NV12,
            PixelFormat::P010 => DXGI_FORMAT_P010,
            PixelFormat::I420 | PixelFormat::Bgra | PixelFormat::Rgba => {
                return Err(fail("only NV12 and P010 pictures are presented"));
            }
        };
        let output = target_format(self.target);
        let enumerator = self
            .enumerator
            .cast::<ID3D11VideoProcessorEnumerator1>()
            .mf(
                Operation::Decode,
                "QueryInterface(ID3D11VideoProcessorEnumerator1)",
            )?;
        let pair = conversion
            .pairs()
            .find(|pair| {
                // SAFETY: plain COM call on the live enumerator.
                unsafe {
                    enumerator.CheckVideoProcessorFormatConversion(
                        input,
                        named(pair.stream),
                        output,
                        named(pair.output),
                    )
                }
                .is_ok_and(BOOL::as_bool)
            })
            .ok_or_else(|| {
                fail("the Direct3D 11 video processor does not convert these pictures' colours")
            })?;
        self.accepted = Some((*conversion, pair));
        Ok(pair)
    }

    /// Converts `source`'s visible picture (`input` is its view) into
    /// target `index`, which OpenGL does not hold.
    fn blit(
        &self,
        source: &D3d11Texture,
        input: ID3D11VideoProcessorInputView,
        index: usize,
        colours: Colours,
    ) -> CodecResult<()> {
        let op = Operation::Decode;
        let output = &self.targets[index];
        let visible = source.visible();
        let edge = |value: u32| i32::try_from(value).unwrap_or(i32::MAX);
        let source_rect = RECT {
            left: edge(visible.x),
            top: edge(visible.y),
            right: edge(visible.x + visible.width),
            bottom: edge(visible.y + visible.height),
        };
        let full = RECT {
            left: 0,
            top: 0,
            right: edge(self.width),
            bottom: edge(self.height),
        };
        let lock = ContextLock::enter(&self.device).mf(op, "ID3D11Multithread::Enter")?;
        let video_context = lock
            .context
            .cast::<ID3D11VideoContext>()
            .mf(op, "QueryInterface(ID3D11VideoContext)")?;
        let named_context = match colours {
            Colours::Legacy(_) => None,
            Colours::Named(_) => Some(
                video_context
                    .cast::<ID3D11VideoContext1>()
                    .mf(op, "QueryInterface(ID3D11VideoContext1)")?,
            ),
        };
        let stream = D3D11_VIDEO_PROCESSOR_STREAM {
            Enable: true.into(),
            pInputSurface: std::mem::ManuallyDrop::new(Some(input)),
            ..D3D11_VIDEO_PROCESSOR_STREAM::default()
        };
        let streams = [stream];
        // SAFETY: every object is of this device and alive; the immediate
        // context is used under its multithread lock (`lock`); the rects
        // and colour spaces outlive the calls; OpenGL does not hold the
        // output texture (the caller released it).
        let blitted = unsafe {
            video_context.VideoProcessorSetStreamFrameFormat(
                &self.processor,
                0,
                D3D11_VIDEO_FRAME_FORMAT_PROGRESSIVE,
            );
            // The picture as decoded: no driver "enhancement".
            video_context.VideoProcessorSetStreamAutoProcessingMode(&self.processor, 0, false);
            match (colours, &named_context) {
                (Colours::Named(pair), Some(context)) => {
                    context.VideoProcessorSetStreamColorSpace1(
                        &self.processor,
                        0,
                        named(pair.stream),
                    );
                    context.VideoProcessorSetOutputColorSpace1(&self.processor, named(pair.output));
                }
                (Colours::Legacy(space), _) => {
                    video_context.VideoProcessorSetStreamColorSpace(
                        &self.processor,
                        0,
                        &raw const space,
                    );
                    video_context
                        .VideoProcessorSetOutputColorSpace(&self.processor, &raw const RGB_FULL);
                }
                // `named_context` is made for every named pair above.
                (Colours::Named(_), None) => {}
            }
            video_context.VideoProcessorSetStreamSourceRect(
                &self.processor,
                0,
                true,
                Some(&raw const source_rect),
            );
            video_context.VideoProcessorSetStreamDestRect(
                &self.processor,
                0,
                true,
                Some(&raw const full),
            );
            video_context.VideoProcessorSetOutputTargetRect(
                &self.processor,
                true,
                Some(&raw const full),
            );
            video_context.VideoProcessorBlt(&self.processor, &output.view, 0, &streams)
        };
        // The stream holds a reference to the input view.
        let [stream] = streams;
        drop(std::mem::ManuallyDrop::into_inner(stream.pInputSurface));
        drop(lock);
        blitted
            .mf(op, "ID3D11VideoContext::VideoProcessorBlt")
            .map_err(|error| {
                // SAFETY: plain COM call on the live device.
                match unsafe { self.device.GetDeviceRemovedReason() } {
                    Ok(()) => error,
                    // Said in so many words: nothing this presenter holds
                    // works again, and its owner must make another.
                    Err(reason) => fail(format!(
                        "the Direct3D 11 device was removed ({reason}) under VideoProcessorBlt"
                    )),
                }
            })
    }

    /// The input view of `source`'s texture slice, cached.
    fn input_view(&mut self, source: &D3d11Texture) -> CodecResult<ID3D11VideoProcessorInputView> {
        let texture = source.texture();
        let subresource = source.subresource();
        if let Some(index) = self
            .views
            .iter()
            .position(|cached| cached.texture == *texture && cached.subresource == subresource)
        {
            let cached = self.views.remove(index);
            let view = cached.view.clone();
            self.views.push(cached);
            return Ok(view);
        }
        let desc = D3D11_VIDEO_PROCESSOR_INPUT_VIEW_DESC {
            FourCC: 0,
            ViewDimension: D3D11_VPIV_DIMENSION_TEXTURE2D,
            Anonymous: D3D11_VIDEO_PROCESSOR_INPUT_VIEW_DESC_0 {
                Texture2D: D3D11_TEX2D_VPIV {
                    MipSlice: 0,
                    ArraySlice: subresource,
                },
            },
        };
        let mut view = None;
        // SAFETY: a live texture and enumerator of this device; valid
        // description and out-pointer.
        unsafe {
            self.video.CreateVideoProcessorInputView(
                texture,
                &self.enumerator,
                &raw const desc,
                Some(&raw mut view),
            )
        }
        .mf(
            Operation::Decode,
            "ID3D11VideoDevice::CreateVideoProcessorInputView",
        )?;
        let view = view.ok_or_else(|| fail("CreateVideoProcessorInputView returned no view"))?;
        if self.views.len() >= INPUT_VIEWS {
            self.views.remove(0);
        }
        self.views.push(InputView {
            texture: texture.clone(),
            subresource,
            view: view.clone(),
        });
        Ok(view)
    }

    /// The index of the next shared texture, made on first need.
    fn target(&mut self) -> CodecResult<usize> {
        if self.targets.len() < TARGETS {
            let target = self.new_target()?;
            self.targets.push(target);
            return Ok(self.targets.len() - 1);
        }
        let index = self.next % TARGETS;
        self.next = self.next.wrapping_add(1);
        Ok(index)
    }

    /// An RGB texture of the picture's size in the presenter's target
    /// format, a render target for the video processor, registered with
    /// OpenGL under a new texture name.
    fn new_target(&self) -> CodecResult<Target> {
        let op = Operation::Decode;
        let bind = D3D11_BIND_RENDER_TARGET.0 | D3D11_BIND_SHADER_RESOURCE.0;
        let desc = D3D11_TEXTURE2D_DESC {
            Width: self.width,
            Height: self.height,
            MipLevels: 1,
            ArraySize: 1,
            Format: target_format(self.target),
            SampleDesc: DXGI_SAMPLE_DESC {
                Count: 1,
                Quality: 0,
            },
            Usage: D3D11_USAGE_DEFAULT,
            BindFlags: u32::try_from(bind).unwrap_or(0),
            CPUAccessFlags: 0,
            MiscFlags: 0,
        };
        let mut texture = None;
        // SAFETY: valid description and out-pointer.
        unsafe {
            self.device
                .CreateTexture2D(&raw const desc, None, Some(&raw mut texture))
        }
        .mf(op, "ID3D11Device::CreateTexture2D")?;
        let texture = texture.ok_or_else(|| fail("CreateTexture2D returned no texture"))?;
        let view_desc = D3D11_VIDEO_PROCESSOR_OUTPUT_VIEW_DESC {
            ViewDimension: D3D11_VPOV_DIMENSION_TEXTURE2D,
            Anonymous: D3D11_VIDEO_PROCESSOR_OUTPUT_VIEW_DESC_0 {
                Texture2D: D3D11_TEX2D_VPOV { MipSlice: 0 },
            },
        };
        let mut view = None;
        // SAFETY: a live texture and enumerator of this device; valid
        // description and out-pointer.
        unsafe {
            self.video.CreateVideoProcessorOutputView(
                &texture,
                &self.enumerator,
                &raw const view_desc,
                Some(&raw mut view),
            )
        }
        .mf(op, "ID3D11VideoDevice::CreateVideoProcessorOutputView")?;
        let view = view.ok_or_else(|| fail("CreateVideoProcessorOutputView returned no view"))?;

        let mut name = 0;
        // SAFETY: the interop context is current (the caller checked
        // `fits`); `name` is storage for the one name asked for.
        unsafe { glGenTextures(1, &raw mut name) };
        // SAFETY: as above; `texture` is a live texture of the device
        // the handle was opened on and `name` a fresh texture name. The
        // driver references the texture until it is unregistered.
        let object = unsafe {
            (self.interop.register)(
                self.interop.device,
                texture.as_raw(),
                name,
                TEXTURE_2D,
                ACCESS_READ_ONLY,
            )
        };
        if object.is_null() {
            // SAFETY: as above; `name` was made just before.
            unsafe { glDeleteTextures(1, &raw const name) };
            return Err(fail("wglDXRegisterObjectNV refused the picture texture"));
        }
        Ok(Target {
            _texture: texture,
            view,
            name,
            object,
            locked: false,
        })
    }

    /// Takes target `index` back from OpenGL, for Direct3D to write.
    fn release(&mut self, index: usize) -> CodecResult<()> {
        let target = &mut self.targets[index];
        if !target.locked {
            return Ok(());
        }
        let mut object = target.object;
        // SAFETY: the interop context is current (the caller checked
        // `fits`); `object` is a live registration of its device, locked
        // by `present`.
        if unsafe { (self.interop.unlock)(self.interop.device, 1, &raw mut object) } == 0 {
            return Err(fail("wglDXUnlockObjectsNV failed"));
        }
        target.locked = false;
        Ok(())
    }
}

impl Drop for GlPresenter {
    fn drop(&mut self) {
        if !self.interop.is_current() {
            // Registrations and texture names go with their context.
            return;
        }
        for index in 0..self.targets.len() {
            if let Err(error) = self.release(index) {
                tracing::debug!(%error, "a shared picture texture stayed locked");
            }
        }
        for target in self.targets.drain(..) {
            // SAFETY: the interop context is current; `object` is a live
            // registration of its device and `name` the texture name it
            // was registered under, made by `new_target`.
            unsafe {
                if (self.interop.unregister)(self.interop.device, target.object) == 0 {
                    tracing::debug!("wglDXUnregisterObjectNV failed");
                }
                glDeleteTextures(1, &raw const target.name);
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn stream_colour_spaces_name_the_matrix_and_the_range() {
        let space = |matrix, range| stream_space(YuvColour { matrix, range });
        let limited709 = space(YuvMatrix::Bt709, ColourRange::Limited).unwrap();
        assert_eq!(limited709._bitfield, 0b01_0100);
        let full601 = space(YuvMatrix::Bt601, ColourRange::Full).unwrap();
        assert_eq!(full601._bitfield, 0b10_0000);
        assert!(space(YuvMatrix::Bt2020, ColourRange::Limited).is_none());
    }
}
