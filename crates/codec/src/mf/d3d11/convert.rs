//! RGB textures to NV12 on the GPU, with the Direct3D 11 video processor.
//!
//! Hardware encoder MFTs take NV12; screen capture (Windows.Graphics.Capture,
//! DXGI) hands over BGRA. [`Converter`] blits each captured texture into an
//! NV12 texture of the encoder's size on the capture's own device
//! (`ID3D11VideoContext::VideoProcessorBlt`: colour conversion, scaling and
//! letterboxing in one pass), so the picture never leaves the GPU.
//!
//! - Input views are cached per source texture (a capture pool recycles a
//!   handful), the least recently used one dropped past
//!   [`INPUT_VIEWS`]. A texture the video processor cannot view (bind
//!   flags it refuses) is first copied into a texture of the converter's
//!   own, on the GPU.
//! - Outputs rotate through [`OUTPUTS`] textures, more than the frames a
//!   low-latency encoder holds at once, so a texture is not written while
//!   the encoder may still read it.
//! - Every call on the immediate (video) context runs under the device's
//!   multithread lock, as everywhere in this module.

use ferricast_core::{
    CodecError, CodecResult, ColourDescription, ColourRange, MatrixCoefficients, Operation,
    PixelFormat,
};
use windows::Win32::Foundation::RECT;
use windows::Win32::Graphics::Direct3D11::{
    D3D11_BIND_RENDER_TARGET, D3D11_BIND_VIDEO_ENCODER, D3D11_TEX2D_VPIV, D3D11_TEX2D_VPOV,
    D3D11_TEXTURE2D_DESC, D3D11_USAGE_DEFAULT, D3D11_VIDEO_FRAME_FORMAT_PROGRESSIVE,
    D3D11_VIDEO_PROCESSOR_COLOR_SPACE, D3D11_VIDEO_PROCESSOR_CONTENT_DESC,
    D3D11_VIDEO_PROCESSOR_INPUT_VIEW_DESC, D3D11_VIDEO_PROCESSOR_INPUT_VIEW_DESC_0,
    D3D11_VIDEO_PROCESSOR_OUTPUT_VIEW_DESC, D3D11_VIDEO_PROCESSOR_OUTPUT_VIEW_DESC_0,
    D3D11_VIDEO_PROCESSOR_STREAM, D3D11_VIDEO_USAGE_PLAYBACK_NORMAL,
    D3D11_VPIV_DIMENSION_TEXTURE2D, D3D11_VPOV_DIMENSION_TEXTURE2D, ID3D11Device, ID3D11Texture2D,
    ID3D11VideoContext, ID3D11VideoDevice, ID3D11VideoProcessor, ID3D11VideoProcessorEnumerator,
    ID3D11VideoProcessorInputView, ID3D11VideoProcessorOutputView,
};
use windows::Win32::Graphics::Dxgi::Common::{DXGI_FORMAT_NV12, DXGI_RATIONAL, DXGI_SAMPLE_DESC};
use windows::core::Interface;

use super::super::{BACKEND, MfResult};
use super::{ContextLock, D3d11Texture, Rect, describe};

/// Source textures whose input views are kept.
const INPUT_VIEWS: usize = 8;
/// `D3D11_VIDEO_PROCESSOR_FORMAT_SUPPORT_OUTPUT`.
const OUTPUT_SUPPORT: u32 = 0x2;
/// NV12 textures the outputs rotate through.
const OUTPUTS: usize = 8;

/// An input view of one source texture (held, so the pointer it is
/// keyed by cannot be reused while cached).
struct InputView {
    texture: ID3D11Texture2D,
    subresource: u32,
    view: ID3D11VideoProcessorInputView,
}

/// An NV12 output texture and its view.
struct Output {
    texture: ID3D11Texture2D,
    view: ID3D11VideoProcessorOutputView,
}

/// Converts RGB textures of one device into NV12 textures of one size.
#[allow(
    missing_debug_implementations,
    reason = "holds COM interfaces, which have no useful Debug"
)]
pub struct Converter {
    device: ID3D11Device,
    video: ID3D11VideoDevice,
    enumerator: ID3D11VideoProcessorEnumerator,
    processor: ID3D11VideoProcessor,
    /// The input size the enumerator was created for.
    input: (u32, u32),
    width: u32,
    height: u32,
    colour: ColourDescription,
    views: Vec<InputView>,
    outputs: Vec<Output>,
    next: usize,
    /// A texture of the converter's own that sources the processor cannot
    /// view are copied into, with its view.
    staging: Option<InputView>,
}

fn fail(what: String) -> CodecError {
    CodecError::backend(BACKEND, Operation::Encode, what)
}

/// The output colour space of `colour`: BT.709 unless BT.601 is asked
/// for, limited range unless full is.
fn output_space(colour: ColourDescription) -> D3D11_VIDEO_PROCESSOR_COLOR_SPACE {
    let bt709 = !matches!(
        colour.matrix,
        MatrixCoefficients::Fcc | MatrixCoefficients::Bt470Bg | MatrixCoefficients::Smpte170M
    );
    // `Nominal_Range` (bits 4-5): 1 = 16-235, 2 = 0-255.
    let nominal = if colour.range == ColourRange::Full {
        2
    } else {
        1
    };
    D3D11_VIDEO_PROCESSOR_COLOR_SPACE {
        // `YCbCr_Matrix` is bit 2; `Usage` 0 (playback), `RGB_Range` 0.
        _bitfield: (u32::from(bt709) << 2) | (nominal << 4),
    }
}

/// The input colour space: full-range RGB (a desktop picture).
const INPUT_SPACE: D3D11_VIDEO_PROCESSOR_COLOR_SPACE =
    D3D11_VIDEO_PROCESSOR_COLOR_SPACE { _bitfield: 0 };

/// Where a `source` picture goes in a `target` frame: as large as fits,
/// aspect kept, centred, on even pixels (4:2:0 chroma).
fn letterbox(source: (u32, u32), target: (u32, u32)) -> RECT {
    let (sw, sh) = (u64::from(source.0.max(1)), u64::from(source.1.max(1)));
    let (tw, th) = (u64::from(target.0), u64::from(target.1));
    let (w, h) = if sw * th > sh * tw {
        (tw, (sh * tw / sw).min(th))
    } else {
        ((sw * th / sh).min(tw), th)
    };
    let even = |v: u64| i32::try_from(v & !1).unwrap_or(i32::MAX);
    let (w, h) = (even(w.max(2)), even(h.max(2)));
    let left = even((tw - u64::try_from(w).unwrap_or(0)) / 2);
    let top = even((th - u64::try_from(h).unwrap_or(0)) / 2);
    RECT {
        left,
        top,
        right: left + w,
        bottom: top + h,
    }
}

impl Converter {
    /// A converter on `device` into `width`×`height` NV12 pictures of
    /// `colour`, for `input`-sized sources (the processor scales any
    /// size; the hint lets the driver pick its mode).
    ///
    /// # Errors
    /// The device has no video processor, or it cannot write NV12.
    pub fn new(
        device: &ID3D11Device,
        input: (u32, u32),
        width: u32,
        height: u32,
        colour: ColourDescription,
    ) -> CodecResult<Self> {
        let op = Operation::Encode;
        let video = device
            .cast::<ID3D11VideoDevice>()
            .mf(op, "QueryInterface(ID3D11VideoDevice)")?;
        let (enumerator, processor) = Self::processor(&video, input, (width, height))?;
        Ok(Self {
            device: device.clone(),
            video,
            enumerator,
            processor,
            input,
            width,
            height,
            colour,
            views: Vec::new(),
            outputs: Vec::new(),
            next: 0,
            staging: None,
        })
    }

    fn processor(
        video: &ID3D11VideoDevice,
        input: (u32, u32),
        output: (u32, u32),
    ) -> CodecResult<(ID3D11VideoProcessorEnumerator, ID3D11VideoProcessor)> {
        let op = Operation::Encode;
        let rate = DXGI_RATIONAL {
            Numerator: 60,
            Denominator: 1,
        };
        let content = D3D11_VIDEO_PROCESSOR_CONTENT_DESC {
            InputFrameFormat: D3D11_VIDEO_FRAME_FORMAT_PROGRESSIVE,
            InputFrameRate: rate,
            InputWidth: input.0,
            InputHeight: input.1,
            OutputFrameRate: rate,
            OutputWidth: output.0,
            OutputHeight: output.1,
            Usage: D3D11_VIDEO_USAGE_PLAYBACK_NORMAL,
        };
        // SAFETY: a valid content description; plain COM calls.
        let enumerator = unsafe { video.CreateVideoProcessorEnumerator(&raw const content) }
            .mf(op, "ID3D11VideoDevice::CreateVideoProcessorEnumerator")?;
        // SAFETY: plain COM call on the live enumerator.
        let support = unsafe { enumerator.CheckVideoProcessorFormat(DXGI_FORMAT_NV12) }.mf(
            op,
            "ID3D11VideoProcessorEnumerator::CheckVideoProcessorFormat",
        )?;
        if support & OUTPUT_SUPPORT == 0 {
            return Err(fail(
                "the Direct3D 11 video processor cannot write NV12 here".into(),
            ));
        }
        // SAFETY: plain COM call; rate conversion 0 is always valid.
        let processor = unsafe { video.CreateVideoProcessor(&enumerator, 0) }
            .mf(op, "ID3D11VideoDevice::CreateVideoProcessor")?;
        Ok((enumerator, processor))
    }

    /// Whether `texture` lives on this converter's device.
    #[must_use]
    pub fn on_device_of(&self, texture: &D3d11Texture) -> bool {
        texture
            .device(Operation::Encode)
            .is_ok_and(|device| device == self.device)
    }

    /// `source`'s visible picture as a new NV12 texture of the
    /// converter's size, letterboxed. The texture is written by the GPU
    /// in order with every later use of the device, so it may be handed
    /// to the encoder at once.
    ///
    /// # Errors
    /// A source of another device or not RGB, or a failed view, copy or
    /// blit.
    pub fn convert(&mut self, source: &D3d11Texture) -> CodecResult<D3d11Texture> {
        let op = Operation::Encode;
        if !matches!(
            ferricast_core::NativeSurface::format(source),
            PixelFormat::Bgra | PixelFormat::Rgba
        ) || !self.on_device_of(source)
        {
            return Err(fail(
                "the converter takes BGRA / RGBA textures of its own device".into(),
            ));
        }
        let visible = source.visible();
        if (visible.width, visible.height) != self.input {
            // The enumerator was made for another input size: some drivers
            // only scale within the sizes it names.
            let (enumerator, processor) = Self::processor(
                &self.video,
                (visible.width, visible.height),
                (self.width, self.height),
            )?;
            self.enumerator = enumerator;
            self.processor = processor;
            self.input = (visible.width, visible.height);
            self.views.clear();
            self.outputs.clear();
            self.staging = None;
        }
        let lock = ContextLock::enter(&self.device).mf(op, "ID3D11Multithread::Enter")?;
        let video_context = lock
            .context
            .cast::<ID3D11VideoContext>()
            .mf(op, "QueryInterface(ID3D11VideoContext)")?;
        let (input, source_rect) = self.input_view(&lock, source)?;
        let output = self.output()?;
        let dest = letterbox((visible.width, visible.height), (self.width, self.height));
        let full = RECT {
            left: 0,
            top: 0,
            right: i32::try_from(self.width).unwrap_or(i32::MAX),
            bottom: i32::try_from(self.height).unwrap_or(i32::MAX),
        };
        let space = output_space(self.colour);
        let input_space = INPUT_SPACE;
        let stream = D3D11_VIDEO_PROCESSOR_STREAM {
            Enable: true.into(),
            pInputSurface: std::mem::ManuallyDrop::new(Some(input)),
            ..D3D11_VIDEO_PROCESSOR_STREAM::default()
        };
        let streams = [stream];
        // SAFETY: every object is of this device and alive; the immediate
        // context is used under its multithread lock (`lock`); the rects
        // outlive the calls.
        let blitted = unsafe {
            video_context.VideoProcessorSetStreamFrameFormat(
                &self.processor,
                0,
                D3D11_VIDEO_FRAME_FORMAT_PROGRESSIVE,
            );
            video_context.VideoProcessorSetStreamColorSpace(
                &self.processor,
                0,
                &raw const input_space,
            );
            video_context.VideoProcessorSetOutputColorSpace(&self.processor, &raw const space);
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
                Some(&raw const dest),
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
        blitted.mf(op, "ID3D11VideoContext::VideoProcessorBlt")?;
        D3d11Texture::new(
            output.texture,
            0,
            Rect {
                x: 0,
                y: 0,
                width: self.width,
                height: self.height,
            },
        )
    }

    /// The input view of `source` (cached), or of the staging copy of it,
    /// and the source rectangle in that view.
    fn input_view(
        &mut self,
        lock: &ContextLock,
        source: &D3d11Texture,
    ) -> CodecResult<(ID3D11VideoProcessorInputView, RECT)> {
        let visible = source.visible();
        let rect = |x: u32, y: u32| RECT {
            left: i32::try_from(x).unwrap_or(0),
            top: i32::try_from(y).unwrap_or(0),
            right: i32::try_from(x + visible.width).unwrap_or(i32::MAX),
            bottom: i32::try_from(y + visible.height).unwrap_or(i32::MAX),
        };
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
            return Ok((view, rect(visible.x, visible.y)));
        }
        match self.view_of(texture, subresource) {
            Ok(view) => {
                if self.views.len() >= INPUT_VIEWS {
                    self.views.remove(0);
                }
                self.views.push(InputView {
                    texture: texture.clone(),
                    subresource,
                    view: view.clone(),
                });
                Ok((view, rect(visible.x, visible.y)))
            }
            Err(error) => {
                tracing::debug!(%error, "the video processor cannot view the texture; copying it first");
                let staging = self.staging_for(source)?;
                let region = windows::Win32::Graphics::Direct3D11::D3D11_BOX {
                    left: visible.x,
                    top: visible.y,
                    front: 0,
                    right: visible.x + visible.width,
                    bottom: visible.y + visible.height,
                    back: 1,
                };
                // SAFETY: both textures are of this device, the same
                // format, and the box lies inside both; the immediate
                // context is used under its lock.
                unsafe {
                    lock.context.CopySubresourceRegion(
                        &staging.texture,
                        0,
                        0,
                        0,
                        0,
                        texture,
                        subresource,
                        Some(&raw const region),
                    );
                }
                Ok((staging.view.clone(), rect(0, 0)))
            }
        }
    }

    fn view_of(
        &self,
        texture: &ID3D11Texture2D,
        subresource: u32,
    ) -> CodecResult<ID3D11VideoProcessorInputView> {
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
            Operation::Encode,
            "ID3D11VideoDevice::CreateVideoProcessorInputView",
        )?;
        view.ok_or_else(|| fail("CreateVideoProcessorInputView returned no view".into()))
    }

    /// The staging texture for sources like `source` (its format, the
    /// visible size), made on first need.
    fn staging_for(&mut self, source: &D3d11Texture) -> CodecResult<&InputView> {
        let visible = source.visible();
        let format = describe(source.texture()).Format;
        let fits = self.staging.as_ref().is_some_and(|staging| {
            let desc = describe(&staging.texture);
            (desc.Width, desc.Height, desc.Format) == (visible.width, visible.height, format)
        });
        if !fits {
            let texture = self.texture(
                visible.width,
                visible.height,
                format,
                D3D11_BIND_RENDER_TARGET.0,
            )?;
            let view = self.view_of(&texture, 0)?;
            self.staging = Some(InputView {
                texture,
                subresource: 0,
                view,
            });
        }
        self.staging
            .as_ref()
            .ok_or_else(|| fail("no staging texture".into()))
    }

    fn texture(
        &self,
        width: u32,
        height: u32,
        format: windows::Win32::Graphics::Dxgi::Common::DXGI_FORMAT,
        bind: i32,
    ) -> CodecResult<ID3D11Texture2D> {
        let desc = D3D11_TEXTURE2D_DESC {
            Width: width,
            Height: height,
            MipLevels: 1,
            ArraySize: 1,
            Format: format,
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
        .mf(Operation::Encode, "ID3D11Device::CreateTexture2D")?;
        texture.ok_or_else(|| fail("CreateTexture2D returned no texture".into()))
    }

    /// The next output texture, made on first need: NV12, a render
    /// target for the processor and, where the driver allows it, marked
    /// for the video encoder.
    fn output(&mut self) -> CodecResult<OutputRef> {
        if self.outputs.len() < OUTPUTS {
            let texture = self
                .texture(
                    self.width,
                    self.height,
                    DXGI_FORMAT_NV12,
                    D3D11_BIND_RENDER_TARGET.0 | D3D11_BIND_VIDEO_ENCODER.0,
                )
                .or_else(|_| {
                    self.texture(
                        self.width,
                        self.height,
                        DXGI_FORMAT_NV12,
                        D3D11_BIND_RENDER_TARGET.0,
                    )
                })?;
            let desc = D3D11_VIDEO_PROCESSOR_OUTPUT_VIEW_DESC {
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
                    &raw const desc,
                    Some(&raw mut view),
                )
            }
            .mf(
                Operation::Encode,
                "ID3D11VideoDevice::CreateVideoProcessorOutputView",
            )?;
            let view =
                view.ok_or_else(|| fail("CreateVideoProcessorOutputView returned no view".into()))?;
            self.outputs.push(Output { texture, view });
        }
        let index = self.next % self.outputs.len().max(1);
        self.next = self.next.wrapping_add(1);
        let output = self
            .outputs
            .get(index)
            .ok_or_else(|| fail("no output texture".into()))?;
        Ok(OutputRef {
            texture: output.texture.clone(),
            view: output.view.clone(),
        })
    }
}

/// An output texture lent for one blit.
struct OutputRef {
    texture: ID3D11Texture2D,
    view: ID3D11VideoProcessorOutputView,
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_wider_picture_is_letterboxed_top_and_bottom() {
        let rect = letterbox((3840, 1600), (1920, 1080));
        assert_eq!((rect.left, rect.right), (0, 1920));
        assert_eq!(rect.bottom - rect.top, 800);
        assert_eq!(rect.top, 140);
    }

    #[test]
    fn a_taller_picture_is_pillarboxed_on_even_pixels() {
        let rect = letterbox((1080, 1920), (1920, 1080));
        assert_eq!((rect.top, rect.bottom), (0, 1080));
        assert_eq!(rect.left % 2, 0);
        assert_eq!((rect.right - rect.left) % 2, 0);
        assert_eq!(rect.right - rect.left, 606);
    }

    #[test]
    fn the_same_size_fills_the_frame() {
        let rect = letterbox((1280, 720), (1280, 720));
        assert_eq!(
            (rect.left, rect.top, rect.right, rect.bottom),
            (0, 0, 1280, 720)
        );
    }

    #[test]
    fn colour_spaces_follow_the_session() {
        let limited709 = output_space(ColourDescription::default());
        assert_eq!(limited709._bitfield & 0b100, 0b100);
        assert_eq!(limited709._bitfield >> 4, 1);
    }
}
