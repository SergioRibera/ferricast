//! RGB textures to NV12 on the GPU, with the Direct3D 11 video processor.
//!
//! Hardware encoder MFTs take NV12; screen capture (Windows.Graphics.Capture,
//! DXGI) hands over BGRA. [`Converter`] blits each captured texture into an
//! NV12 texture of the encoder's size on the capture's own device
//! (`ID3D11VideoContext::VideoProcessorBlt`: colour conversion, scaling,
//! letterboxing and the turn of a rotated output in one pass), so the
//! picture never leaves the GPU.
//!
//! - A texture that still has to be turned upright
//!   ([`D3d11Texture::orientation`]: DXGI duplicates a rotated output the
//!   way it is scanned out) is turned by the processor's stream rotation
//!   where the driver offers it; a mirrored one, which no rotation
//!   makes, is refused ([`ConvertError::Unsupported`]).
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
    D3D11_VIDEO_PROCESSOR_CAPS, D3D11_VIDEO_PROCESSOR_COLOR_SPACE,
    D3D11_VIDEO_PROCESSOR_CONTENT_DESC, D3D11_VIDEO_PROCESSOR_FEATURE_CAPS_ROTATION,
    D3D11_VIDEO_PROCESSOR_INPUT_VIEW_DESC, D3D11_VIDEO_PROCESSOR_INPUT_VIEW_DESC_0,
    D3D11_VIDEO_PROCESSOR_OUTPUT_VIEW_DESC, D3D11_VIDEO_PROCESSOR_OUTPUT_VIEW_DESC_0,
    D3D11_VIDEO_PROCESSOR_ROTATION, D3D11_VIDEO_PROCESSOR_ROTATION_90,
    D3D11_VIDEO_PROCESSOR_ROTATION_180, D3D11_VIDEO_PROCESSOR_ROTATION_270,
    D3D11_VIDEO_PROCESSOR_ROTATION_IDENTITY, D3D11_VIDEO_PROCESSOR_STREAM,
    D3D11_VIDEO_USAGE_PLAYBACK_NORMAL, D3D11_VPIV_DIMENSION_TEXTURE2D,
    D3D11_VPOV_DIMENSION_TEXTURE2D, ID3D11Device, ID3D11Texture2D, ID3D11VideoContext,
    ID3D11VideoDevice, ID3D11VideoProcessor, ID3D11VideoProcessorEnumerator,
    ID3D11VideoProcessorInputView, ID3D11VideoProcessorOutputView,
};
use windows::Win32::Graphics::Dxgi::Common::{DXGI_FORMAT_NV12, DXGI_RATIONAL, DXGI_SAMPLE_DESC};
use windows::core::Interface;

use super::super::{BACKEND, MfResult};
use super::{ContextLock, D3d11Texture, Rect, describe};
use crate::video_processor::{Failure, Placement, Turn};

// `Turn`'s discriminants are handed to Direct3D as they are.
const _: () = assert!(
    D3D11_VIDEO_PROCESSOR_ROTATION_IDENTITY.0 == Turn::Identity.code()
        && D3D11_VIDEO_PROCESSOR_ROTATION_90.0 == Turn::Quarter.code()
        && D3D11_VIDEO_PROCESSOR_ROTATION_180.0 == Turn::Half.code()
        && D3D11_VIDEO_PROCESSOR_ROTATION_270.0 == Turn::ThreeQuarters.code()
);

/// Why a texture was not converted.
#[derive(Debug, thiserror::Error)]
pub enum ConvertError {
    /// The converter cannot take textures like this one, whatever the
    /// moment: not worth asking again.
    #[error("the Direct3D 11 video processor does not convert this texture: {0}")]
    Unsupported(&'static str),
    /// A Direct3D call failed, which may pass (a device being reset,
    /// memory that ran out).
    #[error(transparent)]
    Failed(#[from] CodecError),
}

impl ConvertError {
    /// Whether the conversion is worth another try later.
    #[must_use]
    pub const fn failure(&self) -> Failure {
        match self {
            Self::Unsupported(_) => Failure::Unsupported,
            Self::Failed(_) => Failure::Transient,
        }
    }
}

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
    /// Whether the processor turns its input stream.
    rotates: bool,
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

impl Converter {
    /// A converter on `device` into `width`×`height` NV12 pictures of
    /// `colour`, for `input`-sized sources (the processor scales any
    /// size; the hint lets the driver pick its mode).
    ///
    /// # Errors
    /// [`ConvertError::Unsupported`] when the device has no video
    /// processor or it cannot write NV12; a failed call otherwise.
    pub fn new(
        device: &ID3D11Device,
        input: (u32, u32),
        width: u32,
        height: u32,
        colour: ColourDescription,
    ) -> Result<Self, ConvertError> {
        let video = device
            .cast::<ID3D11VideoDevice>()
            .map_err(|_| ConvertError::Unsupported("the device has no video interface"))?;
        let (enumerator, processor, rotates) = Self::processor(&video, input, (width, height))?;
        Ok(Self {
            device: device.clone(),
            video,
            enumerator,
            processor,
            rotates,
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
    ) -> Result<(ID3D11VideoProcessorEnumerator, ID3D11VideoProcessor, bool), ConvertError> {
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
            return Err(ConvertError::Unsupported("it cannot write NV12 here"));
        }
        let mut caps = D3D11_VIDEO_PROCESSOR_CAPS::default();
        // SAFETY: valid out-pointer; plain COM call on the live enumerator.
        unsafe { enumerator.GetVideoProcessorCaps(&raw mut caps) }
            .mf(op, "ID3D11VideoProcessorEnumerator::GetVideoProcessorCaps")?;
        let rotation = u32::try_from(D3D11_VIDEO_PROCESSOR_FEATURE_CAPS_ROTATION.0).unwrap_or(0);
        let rotates = caps.FeatureCaps & rotation != 0;
        // SAFETY: plain COM call; rate conversion 0 is always valid.
        let processor = unsafe { video.CreateVideoProcessor(&enumerator, 0) }
            .mf(op, "ID3D11VideoDevice::CreateVideoProcessor")?;
        Ok((enumerator, processor, rotates))
    }

    /// Whether the converter's device was removed or reset: its textures
    /// are gone with it, and the next ones come from a new device.
    #[must_use]
    pub fn device_lost(&self) -> bool {
        // SAFETY: plain COM call on a live device.
        unsafe { self.device.GetDeviceRemovedReason() }.is_err()
    }

    /// Whether `texture` lives on this converter's device.
    #[must_use]
    pub fn on_device_of(&self, texture: &D3d11Texture) -> bool {
        texture
            .device(Operation::Encode)
            .is_ok_and(|device| device == self.device)
    }

    /// `source`'s visible picture, turned upright, as a new NV12 texture
    /// of the converter's size, letterboxed. The texture is written by
    /// the GPU in order with every later use of the device, so it may be
    /// handed to the encoder at once.
    ///
    /// # Errors
    /// [`ConvertError::Unsupported`] for a source of another device, not
    /// RGB, mirrored, or turned where the processor has no rotation;
    /// [`ConvertError::Failed`] for a failed view, copy or blit.
    pub fn convert(&mut self, source: &D3d11Texture) -> Result<D3d11Texture, ConvertError> {
        let op = Operation::Encode;
        let turn = self.prepare(source)?;
        let visible = source.visible();
        let lock = ContextLock::enter(&self.device).mf(op, "ID3D11Multithread::Enter")?;
        let video_context = lock
            .context
            .cast::<ID3D11VideoContext>()
            .mf(op, "QueryInterface(ID3D11VideoContext)")?;
        let (input, source_rect) = self.input_view(&lock, source)?;
        let output = self.output()?;
        // The source rectangle is in the texture as it is, the
        // destination in the frame after the turn.
        let placed = Placement::of_turned(
            (visible.width, visible.height),
            turn,
            (self.width, self.height),
        );
        let dest = RECT {
            left: placed.left,
            top: placed.top,
            right: placed.right,
            bottom: placed.bottom,
        };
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
            if self.rotates {
                // Set every time: the state stays on the processor.
                video_context.VideoProcessorSetStreamRotation(
                    &self.processor,
                    0,
                    !turn.is_identity(),
                    D3D11_VIDEO_PROCESSOR_ROTATION(turn.code()),
                );
            }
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
        Ok(D3d11Texture::new(
            output.texture,
            0,
            Rect {
                x: 0,
                y: 0,
                width: self.width,
                height: self.height,
            },
        )?)
    }

    /// Checks that `source` is one the converter takes and makes the
    /// processor fit its size; the turn that sets it upright.
    fn prepare(&mut self, source: &D3d11Texture) -> Result<Turn, ConvertError> {
        if !matches!(
            ferricast_core::NativeSurface::format(source),
            PixelFormat::Bgra | PixelFormat::Rgba
        ) || !self.on_device_of(source)
        {
            return Err(ConvertError::Unsupported(
                "it takes BGRA / RGBA textures of its own device",
            ));
        }
        let turn = Turn::of(source.orientation())
            .ok_or(ConvertError::Unsupported("a mirrored picture"))?;
        let visible = source.visible();
        if (visible.width, visible.height) != self.input {
            // The enumerator was made for another input size: some drivers
            // only scale within the sizes it names.
            let (enumerator, processor, rotates) = Self::processor(
                &self.video,
                (visible.width, visible.height),
                (self.width, self.height),
            )?;
            self.enumerator = enumerator;
            self.processor = processor;
            self.rotates = rotates;
            self.input = (visible.width, visible.height);
            self.views.clear();
            self.outputs.clear();
            self.staging = None;
        }
        if !turn.is_identity() && !self.rotates {
            return Err(ConvertError::Unsupported(
                "a turned picture, on a driver without stream rotation",
            ));
        }
        Ok(turn)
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
    fn colour_spaces_follow_the_session() {
        let limited709 = output_space(ColourDescription::default());
        assert_eq!(limited709._bitfield & 0b100, 0b100);
        assert_eq!(limited709._bitfield >> 4, 1);
    }
}
