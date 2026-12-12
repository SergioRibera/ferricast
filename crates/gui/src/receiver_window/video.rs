//! Decoded video frames and how a receiver window draws them.
//!
//! The decoders hand the window NV12 (P010 for 10-bit streams) with its
//! colour description.
//! On a GPU renderer (Vulkan or OpenGL, whichever Freya picked) the
//! two planes are uploaded as textures straight from the decoded
//! buffer and Skia converts YCbCr to RGB and scales to the window in
//! the fragment shader, so the CPU never touches a pixel. Freya's
//! software renderer has no GPU context; it gets a CPU conversion
//! into a reused buffer instead.
//!
//! A hardware decoder's picture can also arrive still in the decoder's
//! own surface ([`VideoFrame::Native`]). [`native::Importer`] then wraps
//! it as textures of the window's GPU context, so it is never copied to
//! CPU memory; where the renderer cannot take that surface the picture
//! is read back and drawn like any other.

mod native;

use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};

use bytes::Bytes;
use ferricast::{
    CapturedFrame, ColourDescription, ColourPrimaries, ColourRange, FerricastError, FrameMemory,
    NativeFrame, PixelFormat, RawFrame, Result, TransferCharacteristics, YuvColour, YuvMatrix,
};
use skia_safe::gpu::{self, Mipmapped, RecordingContext};
use skia_safe::image::RequiredProperties;
use skia_safe::yuva_info::{PlaneConfig, Subsampling};
use skia_safe::{
    AlphaType, Canvas, ColorSpace, ColorType, Data, FilterMode, ISize, Image, ImageInfo,
    MipmapMode, Paint, Rect, SamplingOptions, YUVAInfo, YUVAPixmapInfo, YUVAPixmaps, YUVColorSpace,
    images,
};
use tokio::sync::mpsc;

/// How a frame's bytes are laid out.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Layout {
    /// `stride`-pitched luma rows, then interleaved `CbCr` rows at half
    /// resolution.
    Nv12(YuvColour),
    /// As NV12 with 16-bit little-endian samples holding 10 bits in their
    /// high bits; the full description, since 10-bit pictures are the
    /// ones that carry wide-gamut / PQ / HLG signalling.
    P010(ColourDescription),
    /// Packed BGRA8888 rows, `stride` bytes apart.
    Bgra,
}

/// One decoded video frame on its way from the pipeline to the
/// window: Skia images are tied to the render thread's GPU context, so
/// the window turns it into one when it draws.
#[derive(Clone, Debug)]
pub enum VideoFrame {
    /// Plain bytes, uploaded as textures (or converted on the CPU for
    /// the software renderer).
    Cpu(CpuFrame),
    /// The decoder's own surface, imported without a copy.
    Native(NativeFrame),
}

impl VideoFrame {
    pub const fn width(&self) -> u32 {
        match self {
            Self::Cpu(frame) => frame.width,
            Self::Native(frame) => frame.width,
        }
    }

    pub const fn height(&self) -> u32 {
        match self {
            Self::Cpu(frame) => frame.height,
            Self::Native(frame) => frame.height,
        }
    }

    /// Presentation timestamp. The pipeline already delivers each
    /// frame at its presentation time, so the window shows frames as
    /// they arrive; the PTS is kept for diagnostics.
    pub const fn pts_us(&self) -> u64 {
        match self {
            Self::Cpu(frame) => frame.pts_us,
            Self::Native(frame) => frame.timestamp_us,
        }
    }
}

impl From<CpuFrame> for VideoFrame {
    fn from(frame: CpuFrame) -> Self {
        Self::Cpu(frame)
    }
}

/// A decoded picture in CPU memory.
#[derive(Clone, Debug)]
pub struct CpuFrame {
    pub width: u32,
    pub height: u32,
    pub stride: u32,
    pub layout: Layout,
    pub data: Bytes,
    /// See [`VideoFrame::pts_us`].
    pub pts_us: u64,
}

impl TryFrom<RawFrame> for CpuFrame {
    type Error = FerricastError;

    fn try_from(raw: RawFrame) -> Result<Self> {
        let layout = Layout::of(raw.format, raw.colour, raw.height).ok_or_else(|| {
            FerricastError::Decode(format!(
                "receiver window: cannot show {:?} frames",
                raw.format
            ))
        })?;
        Ok(Self {
            width: raw.width,
            height: raw.height,
            stride: raw.stride,
            layout,
            data: raw.data,
            pts_us: raw.timestamp_us,
        })
    }
}

impl CpuFrame {
    fn dimensions(&self) -> ISize {
        ISize::new(
            i32::try_from(self.width).unwrap_or(0),
            i32::try_from(self.height).unwrap_or(0),
        )
    }

    /// Uploads an NV12 or P010 frame to the GPU as a YCbCr image Skia
    /// converts to RGB when drawing. A P010 frame signalling a wide gamut
    /// or an HDR transfer (PQ, HLG) is tagged with that colour space and
    /// converted to sRGB on the GPU, so it shows with its colours instead
    /// of washed out; HDR is tone-mapped down to SDR by Skia's colour
    /// management, not shown as HDR.
    fn yuv_texture(&self, context: &mut RecordingContext) -> Option<Image> {
        let planar = self.layout.planar(self.height)?;
        let info = planar.info(self.dimensions())?;
        let stride = self.stride as usize;
        let pixmap_info = YUVAPixmapInfo::new(&info, &planar.planes, Some(&[stride, stride]))?;
        if pixmap_info.compute_total_bytes(None) > self.data.len() {
            return None;
        }
        // SAFETY: `from_external_memory` only reads through the
        // pointer (the `*mut` is Skia's signature, not a write), the
        // check above makes `data` cover every plane `pixmap_info`
        // describes, and the pixmaps are dropped at the end of this
        // function while `self.data` stays alive for all of it.
        // `texture_from_yuva_pixmaps` copies the planes into textures
        // before returning, so nothing refers to `data` afterwards.
        let pixmaps = unsafe {
            YUVAPixmaps::from_external_memory(&pixmap_info, self.data.as_ptr().cast_mut().cast())
        }?;
        let image = gpu::images::texture_from_yuva_pixmaps(
            context,
            &pixmaps,
            Mipmapped::No,
            false,
            planar.image_space.clone(),
        )?;
        planar.managed(context, image)
    }

    /// A CPU image of the frame, for reading its pixels off the render
    /// thread.
    pub fn to_image(&self) -> Option<Image> {
        self.raster(&mut Vec::new())
    }

    /// A CPU image of the frame, converting NV12 into `scratch` (P010
    /// keeps its top eight bits first; the software renderer applies no
    /// colour management).
    fn raster(&self, scratch: &mut Vec<u8>) -> Option<Image> {
        let size = (self.width as usize, self.height as usize);
        let (bytes, row_bytes): (&[u8], usize) = match self.layout {
            Layout::Bgra => (&self.data, self.stride as usize),
            Layout::Nv12(colour) => {
                colour.nv12_to_bgra_into(&self.data, self.stride as usize, size, scratch)?;
                (scratch, self.width as usize * 4)
            }
            Layout::P010(colour) => {
                let (nv12, stride) = narrow_p010(&self.data, self.stride as usize, size)?;
                colour
                    .yuv(size.1)
                    .nv12_to_bgra_into(&nv12, stride, size, scratch)?;
                (scratch, self.width as usize * 4)
            }
        };
        let info = ImageInfo::new(
            self.dimensions(),
            ColorType::BGRA8888,
            AlphaType::Premul,
            None,
        );
        images::raster_from_data(&info, Data::new_copy(bytes), row_bytes)
    }
}

impl Layout {
    /// The layout of a `format` picture `height` rows tall signalling
    /// `colour`; `None` for the formats the window does not show.
    fn of(format: PixelFormat, colour: Option<ColourDescription>, height: u32) -> Option<Self> {
        match format {
            PixelFormat::Nv12 => Some(Self::Nv12(colour.map_or_else(
                || YuvColour::guess(height as usize),
                |colour| colour.yuv(height as usize),
            ))),
            PixelFormat::P010 => Some(Self::P010(
                colour.unwrap_or(ColourDescription::unspecified(ColourRange::Limited)),
            )),
            PixelFormat::Bgra => Some(Self::Bgra),
            PixelFormat::Rgba | PixelFormat::I420 => None,
        }
    }

    /// How Skia reads the two planes of a YCbCr picture `height` rows
    /// tall; `None` for packed RGB.
    fn planar(self, height: u32) -> Option<Planar> {
        match self {
            Self::Nv12(colour) => Some(Planar {
                space: yuv_colour_space(colour, false),
                planes: [ColorType::Gray8, ColorType::R8G8UNorm],
                image_space: None,
            }),
            Self::P010(colour) => Some(Planar {
                space: yuv_colour_space(colour.yuv(height as usize), true),
                planes: [ColorType::A16UNorm, ColorType::R16G16UNorm],
                image_space: managed_colour_space(colour),
            }),
            Self::Bgra => None,
        }
    }
}

/// A two-plane 4:2:0 picture as Skia takes it, from CPU planes or from
/// textures alike.
struct Planar {
    space: YUVColorSpace,
    /// The colour types of the luma and the interleaved chroma plane.
    planes: [ColorType; 2],
    /// The colour space the converted RGB lives in when the window must
    /// bring it to sRGB; see [`managed_colour_space`].
    image_space: Option<ColorSpace>,
}

impl Planar {
    fn info(&self, dimensions: ISize) -> Option<YUVAInfo> {
        YUVAInfo::new(
            dimensions,
            PlaneConfig::Y_UV,
            Subsampling::S420,
            self.space,
            None,
            None,
        )
    }

    /// `image` (made with [`Self::image_space`]) converted to sRGB on the
    /// GPU when its colour space is a managed one, as is otherwise.
    fn managed(&self, context: &mut RecordingContext, image: Image) -> Option<Image> {
        if self.image_space.is_none() {
            return Some(image);
        }
        image.make_color_space(
            Some(context.as_recorder()),
            ColorSpace::new_srgb(),
            RequiredProperties::default(),
        )
    }
}

/// Skia's YCbCr conversion for `colour`. P010 samples sit in the high
/// bits of 16-bit words, so Skia reads them normalised like 10-bit
/// values; BT.601 and BT.709 have no 10-bit variants, and their 8-bit
/// range offsets differ from the 10-bit ones by under 0.1 %.
fn yuv_colour_space(colour: YuvColour, ten_bit: bool) -> YUVColorSpace {
    match (colour.matrix, colour.range, ten_bit) {
        (YuvMatrix::Bt601, ColourRange::Limited, _) => YUVColorSpace::Rec601_Limited,
        (YuvMatrix::Bt601, ColourRange::Full, _) => YUVColorSpace::JPEG_Full,
        (YuvMatrix::Bt709, ColourRange::Limited, _) => YUVColorSpace::Rec709_Limited,
        (YuvMatrix::Bt709, ColourRange::Full, _) => YUVColorSpace::Rec709_Full,
        (YuvMatrix::Bt2020, ColourRange::Limited, false) => YUVColorSpace::BT2020_8bit_Limited,
        (YuvMatrix::Bt2020, ColourRange::Full, false) => YUVColorSpace::BT2020_8bit_Full,
        (YuvMatrix::Bt2020, ColourRange::Limited, true) => YUVColorSpace::BT2020_10bit_Limited,
        (YuvMatrix::Bt2020, ColourRange::Full, true) => YUVColorSpace::BT2020_10bit_Full,
    }
}

/// The colour space a P010 picture's RGB lives in, when it is one the
/// window must convert to sRGB: wide-gamut (BT.2020) primaries or an HDR
/// transfer. `None` (drawn as is) for SDR BT.709-class pictures and for
/// codes Skia has no CICP mapping for.
fn managed_colour_space(colour: ColourDescription) -> Option<ColorSpace> {
    use skia_safe::named_primaries::CicpId as Primaries;
    use skia_safe::named_transfer_fn::CicpId as Transfer;
    let hdr_transfer = match colour.transfer {
        TransferCharacteristics::Pq => Some(Transfer::PQ),
        TransferCharacteristics::Hlg => Some(Transfer::HLG),
        _ => None,
    };
    let wide = colour.primaries == ColourPrimaries::Bt2020;
    if hdr_transfer.is_none() && !wide {
        return None;
    }
    let transfer = hdr_transfer.unwrap_or(Transfer::Rec709);
    let primaries = if wide {
        Primaries::Rec2020
    } else {
        Primaries::Rec709
    };
    ColorSpace::new_cicp(primaries, transfer)
}

/// The top eight bits of a P010 picture as tightly packed NV12 (rows of
/// `ceil(width / 2) * 2` bytes); `None` when `data` is short.
fn narrow_p010(
    data: &[u8],
    stride: usize,
    (width, height): (usize, usize),
) -> Option<(Vec<u8>, usize)> {
    let out_stride = width.div_ceil(2) * 2;
    let rows = height + height.div_ceil(2);
    let mut out = vec![0; out_stride * rows];
    for (row, line) in out.chunks_exact_mut(out_stride).enumerate() {
        let bytes = if row < height { width } else { out_stride };
        let source = data.get(row * stride..)?.get(..bytes * 2)?;
        // Little-endian words: the high byte is the second one.
        for (byte, word) in line[..bytes].iter_mut().zip(source.as_chunks::<2>().0) {
            *byte = word[1];
        }
    }
    Some((out, out_stride))
}

/// Whether the window's renderer takes decoder surfaces. Shared by the
/// window, which finds out when it draws, and the sink feeding it, which
/// from then on reads pictures back on the pipeline's side instead of
/// leaving that to the render thread.
#[derive(Clone, Debug, Default)]
pub struct ImportGate {
    refused: Arc<AtomicBool>,
}

impl ImportGate {
    fn is_open(&self) -> bool {
        !self.refused.load(Ordering::Relaxed)
    }

    /// Closes the gate for the rest of the stream, saying why the first
    /// time.
    fn refuse(&self, reason: &native::ImportError) {
        if !self.refused.swap(true, Ordering::Relaxed) {
            tracing::info!(
                %reason,
                "receiver window: decoder surfaces are read back to CPU memory"
            );
        }
    }
}

/// The pipeline's end of a window's video channel.
pub struct VideoSender {
    tx: mpsc::Sender<VideoFrame>,
    gate: ImportGate,
}

/// The window's end of its video channel.
pub struct VideoReceiver {
    rx: mpsc::Receiver<VideoFrame>,
    gate: ImportGate,
}

/// A window's video channel, `depth` frames deep.
pub fn channel(depth: usize) -> (VideoSender, VideoReceiver) {
    let (tx, rx) = mpsc::channel(depth);
    let gate = ImportGate::default();
    (
        VideoSender {
            tx,
            gate: gate.clone(),
        },
        VideoReceiver { rx, gate },
    )
}

impl VideoSender {
    /// Where decoders should leave their pictures: in their own surface
    /// while the window may be able to import it.
    pub fn memory(&self) -> FrameMemory {
        if native::Importer::COMPILED && self.gate.is_open() {
            FrameMemory::Native
        } else {
            FrameMemory::Cpu
        }
    }

    /// `frame` as the window takes it: a decoder surface as is while the
    /// window imports those, anything else in CPU memory.
    ///
    /// # Errors
    /// A failed readback, or a pixel format the window cannot show.
    pub fn prepare(&self, frame: CapturedFrame) -> Result<VideoFrame> {
        match frame {
            CapturedFrame::Native(native) if self.gate.is_open() => Ok(VideoFrame::Native(native)),
            other => Ok(VideoFrame::Cpu(CpuFrame::try_from(other.into_cpu()?)?)),
        }
    }

    /// Queues `frame` unless the window is behind: a frame older than
    /// the newest in flight is useless for display, so it is dropped
    /// rather than holding the pipeline up.
    pub fn offer(&self, frame: VideoFrame) {
        let _ = self.tx.try_send(frame);
    }
}

impl VideoReceiver {
    /// The next frame; `None` once the pipeline has gone.
    pub async fn recv(&mut self) -> Option<VideoFrame> {
        self.rx.recv().await
    }

    /// The Freya renderer a video window should ask for so that decoder
    /// pictures stay on the GPU; `None` leaves Freya's own choice.
    pub fn preferred_renderer() -> Option<freya::prelude::RendererPreference> {
        native::Importer::renderer()
    }

    /// A renderer for this channel's frames.
    pub fn renderer(&self) -> VideoRenderer {
        VideoRenderer {
            gate: self.gate.clone(),
            ..VideoRenderer::default()
        }
    }
}

/// The newest frame the window has been handed, numbered so the
/// renderer knows when it changed.
#[derive(Default)]
pub struct FrameSlot {
    serial: u64,
    frame: Option<VideoFrame>,
}

impl FrameSlot {
    pub fn replace(&mut self, frame: impl Into<VideoFrame>) {
        self.serial += 1;
        self.frame = Some(frame.into());
    }

    #[cfg(test)]
    pub const fn frame(&self) -> Option<&VideoFrame> {
        self.frame.as_ref()
    }
}

/// The image of one frame. An imported image samples the decoder's
/// surface, which therefore lives as long as the image: `image` is
/// declared first so it is dropped first.
struct Shown {
    serial: u64,
    image: Image,
    surface: Option<NativeFrame>,
}

/// How a frame fills the area it is drawn into.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum Fit {
    /// Whole, letterboxed or pillarboxed.
    #[default]
    Contain,
    /// Covering it, centred, the overflow cropped, when that keeps most of
    /// the frame ([`crate::gallery::picture::MIN_KEPT`]); else whole, over
    /// a blurred, dimmed copy of itself covering it.
    Screen,
}

/// Draws the latest frame of a [`FrameSlot`], uploading each frame
/// once however often the window redraws.
#[derive(Default)]
pub struct VideoRenderer {
    fit: Fit,
    /// The image of the frame on screen.
    shown: Option<Shown>,
    /// The image `shown` replaced. The GPU may still be sampling it
    /// when the frame after it is submitted, so it is kept until the
    /// draw after that one.
    retired: Option<Shown>,
    /// Reused BGRA buffer of the software path.
    scratch: Vec<u8>,
    /// Whether the first drawn frame was logged.
    announced: bool,
    gate: ImportGate,
    importer: native::Importer,
    /// Whether the renderer's backend was checked against the importer.
    probed: bool,
}

impl VideoRenderer {
    /// A renderer that fits frames as `fit` says.
    #[must_use]
    pub fn with_fit(self, fit: Fit) -> Self {
        Self { fit, ..self }
    }

    /// Draws `slot`'s frame into a `width` × `height` area at the canvas
    /// origin, fitted as [`Self::with_fit`] chose. A decoder surface the renderer cannot
    /// import is replaced in `slot` by its readback.
    #[expect(
        clippy::cast_precision_loss,
        reason = "frame sizes are far below 2^24, exact in f32"
    )]
    pub fn draw(&mut self, canvas: &Canvas, slot: &mut FrameSlot, width: f32, height: f32) {
        // The frame after it was submitted by the previous draw.
        self.retired = None;
        let mut context = canvas.recording_context();
        self.probe(context.as_ref());
        if slot.frame.is_none() {
            return;
        }
        let shown = match self.shown.take() {
            Some(shown)
                if shown.serial == slot.serial
                    && shown
                        .image
                        .is_valid(context.as_mut().map(|c| c.as_recorder() as _)) =>
            {
                Some(shown)
            }
            stale => {
                self.retired = stale;
                self.image_of(context.as_mut(), slot)
            }
        };
        let Some(frame) = &slot.frame else { return };
        if !self.announced
            && let Some(shown) = &shown
        {
            self.announced = true;
            tracing::info!(
                width = frame.width(),
                height = frame.height(),
                zero_copy = shown.surface.is_some(),
                gpu = shown.image.is_texture_backed(),
                "receiver window: first video frame"
            );
        }
        let Some(shown) = shown else {
            tracing::warn!(
                width = frame.width(),
                height = frame.height(),
                "receiver window: frame could not be turned into an image"
            );
            return;
        };
        let source = (frame.width() as f32, frame.height() as f32);
        let (crop, (x, y, w, h)) = match self.fit {
            Fit::Contain => (None, aspect_fit(width, height, source.0, source.1)),
            Fit::Screen
                if crate::gallery::picture::kept(source, (width, height))
                    < crate::gallery::picture::MIN_KEPT =>
            {
                let (cx, cy, cw, ch) = cover_crop(width, height, source.0, source.1);
                let mut blur = Paint::default();
                let sigma = width.max(height) / 48.;
                blur.set_image_filter(skia_safe::image_filters::blur(
                    (sigma, sigma),
                    skia_safe::TileMode::Clamp,
                    None,
                    None,
                ));
                canvas.draw_image_rect_with_sampling_options(
                    &shown.image,
                    Some((
                        &Rect::from_xywh(cx, cy, cw, ch),
                        skia_safe::canvas::SrcRectConstraint::Fast,
                    )),
                    Rect::from_wh(width, height),
                    SamplingOptions::new(FilterMode::Linear, MipmapMode::None),
                    &blur,
                );
                let mut dim = Paint::default();
                dim.set_color(skia_safe::Color::from_argb(110, 0, 0, 0));
                canvas.draw_rect(Rect::from_wh(width, height), &dim);
                (None, aspect_fit(width, height, source.0, source.1))
            }
            Fit::Screen => {
                let (cx, cy, cw, ch) = cover_crop(width, height, source.0, source.1);
                (
                    Some(Rect::from_xywh(cx, cy, cw, ch)),
                    (0.0, 0.0, width, height),
                )
            }
        };
        canvas.draw_image_rect_with_sampling_options(
            &shown.image,
            crop.as_ref()
                .map(|crop| (crop, skia_safe::canvas::SrcRectConstraint::Fast)),
            Rect::from_xywh(x, y, w, h),
            SamplingOptions::new(FilterMode::Linear, MipmapMode::None),
            &Paint::default(),
        );
        self.shown = Some(shown);
    }

    /// Closes the gate ahead of the first frame when the renderer's
    /// backend takes no decoder surface at all, so the sink reads back
    /// from the start instead of the render thread doing it once.
    /// Otherwise tells the decoders what they can use of the renderer.
    fn probe(&mut self, context: Option<&RecordingContext>) {
        if self.probed || !native::Importer::COMPILED {
            return;
        }
        self.probed = true;
        match context.map(RecordingContext::backend) {
            None => self.gate.refuse(&native::ImportError::NoGpuContext),
            Some(backend) if !native::Importer::accepts(backend) => {
                self.gate.refuse(&native::ImportError::Backend(backend));
            }
            Some(backend) => native::Importer::note_renderer(backend),
        }
    }

    /// An image of `slot`'s frame.
    fn image_of(
        &mut self,
        mut context: Option<&mut RecordingContext>,
        slot: &mut FrameSlot,
    ) -> Option<Shown> {
        let serial = slot.serial;
        if let Some(VideoFrame::Native(native)) = &slot.frame {
            let native = native.clone();
            match self.import(context.as_deref_mut(), &native) {
                Ok(image) => {
                    return Some(Shown {
                        serial,
                        image,
                        surface: Some(native),
                    });
                }
                Err(error) => {
                    // Once: the sink reads the following frames back
                    // itself, and this one stays in the slot as bytes.
                    self.gate.refuse(&error);
                    slot.frame = match native
                        .into_cpu()
                        .map_err(FerricastError::from)
                        .and_then(CpuFrame::try_from)
                    {
                        Ok(frame) => Some(VideoFrame::Cpu(frame)),
                        Err(error) => {
                            tracing::warn!(%error, "receiver window: frame readback failed");
                            None
                        }
                    };
                }
            }
        }
        let Some(VideoFrame::Cpu(frame)) = &slot.frame else {
            return None;
        };
        let image = match (frame.layout, context) {
            (Layout::Nv12(_) | Layout::P010(_), Some(context)) => frame.yuv_texture(context),
            _ => frame.raster(&mut self.scratch),
        }?;
        Some(Shown {
            serial,
            image,
            surface: None,
        })
    }

    fn import(
        &mut self,
        context: Option<&mut RecordingContext>,
        frame: &NativeFrame,
    ) -> std::result::Result<Image, native::ImportError> {
        if !self.gate.is_open() {
            return Err(native::ImportError::Refused);
        }
        let context = context.ok_or(native::ImportError::NoGpuContext)?;
        self.importer.import(context, frame)
    }
}

/// Aspect-fit `src` into `dst`, return `(x, y, w, h)` of the inset
/// rectangle.
fn aspect_fit(dst_w: f32, dst_h: f32, src_w: f32, src_h: f32) -> (f32, f32, f32, f32) {
    if src_w <= 0.0 || src_h <= 0.0 || dst_w <= 0.0 || dst_h <= 0.0 {
        return (0.0, 0.0, 0.0, 0.0);
    }
    let src_aspect = src_w / src_h;
    let dst_aspect = dst_w / dst_h;
    let (w, h) = if src_aspect > dst_aspect {
        (dst_w, dst_w / src_aspect)
    } else {
        (dst_h * src_aspect, dst_h)
    };
    ((dst_w - w) / 2.0, (dst_h - h) / 2.0, w, h)
}

/// The centred part of a `src` picture with the aspect of `dst`, as
/// `(x, y, w, h)` in the picture's pixels: what shows when the picture
/// covers `dst`.
fn cover_crop(dst_w: f32, dst_h: f32, src_w: f32, src_h: f32) -> (f32, f32, f32, f32) {
    if src_w <= 0.0 || src_h <= 0.0 || dst_w <= 0.0 || dst_h <= 0.0 {
        return (0.0, 0.0, src_w.max(0.0), src_h.max(0.0));
    }
    let (w, h) = if src_w / src_h > dst_w / dst_h {
        (src_h * dst_w / dst_h, src_h)
    } else {
        (src_w, src_w * dst_h / dst_w)
    };
    ((src_w - w) / 2.0, (src_h - h) / 2.0, w, h)
}

#[cfg(test)]
mod gpu_tests;

#[cfg(all(test, target_os = "linux", feature = "nvdec"))]
mod gl_tests;

#[cfg(test)]
mod tests {
    use super::*;
    use ferricast::ColourDescription;

    #[test]
    fn wide_frames_are_letterboxed_and_tall_ones_pillarboxed() {
        assert_eq!(
            aspect_fit(200.0, 200.0, 16.0, 9.0),
            (0.0, 43.75, 200.0, 112.5)
        );
        assert_eq!(
            aspect_fit(200.0, 100.0, 1.0, 1.0),
            (50.0, 0.0, 100.0, 100.0)
        );
        assert_eq!(aspect_fit(0.0, 100.0, 1.0, 1.0), (0.0, 0.0, 0.0, 0.0));
    }

    #[test]
    fn covering_crops_the_sides_of_wide_frames_and_the_ends_of_tall_ones() {
        assert_eq!(
            cover_crop(100.0, 100.0, 160.0, 90.0),
            (35.0, 0.0, 90.0, 90.0)
        );
        assert_eq!(
            cover_crop(160.0, 90.0, 90.0, 160.0),
            (0.0, 54.6875, 90.0, 50.625)
        );
        assert_eq!(cover_crop(0.0, 90.0, 16.0, 9.0), (0.0, 0.0, 16.0, 9.0));
    }

    fn nv12(colour: Option<ColourDescription>) -> RawFrame {
        RawFrame {
            hdr: None,
            width: 2,
            height: 2,
            stride: 2,
            format: PixelFormat::Nv12,
            data: Bytes::from_static(&[235, 235, 235, 235, 128, 128]),
            timestamp_us: 7,
            colour,
            damage: ferricast::Damage::Full,
        }
    }

    #[test]
    fn nv12_frames_keep_their_colour_or_get_a_guess() {
        let full = ColourDescription::unspecified(ColourRange::Full);
        let frame = CpuFrame::try_from(nv12(Some(full))).unwrap();
        assert_eq!((frame.layout, frame.pts_us), (Layout::Nv12(full.yuv(2)), 7));
        let guessed = CpuFrame::try_from(nv12(None)).unwrap();
        assert_eq!(guessed.layout, Layout::Nv12(YuvColour::guess(2)));
    }

    #[test]
    fn the_software_path_converts_nv12_on_the_cpu() {
        let frame = CpuFrame::try_from(nv12(None)).unwrap();
        let mut scratch = Vec::new();
        let image = frame.raster(&mut scratch).unwrap();
        assert_eq!((image.width(), image.height()), (2, 2));
        assert_eq!(scratch, [255; 16]);
    }

    /// [`nv12`] as P010: every sample in the high byte.
    fn p010(colour: Option<ColourDescription>) -> RawFrame {
        let eight = nv12(colour);
        RawFrame {
            stride: 4,
            format: PixelFormat::P010,
            data: eight.data.iter().flat_map(|&sample| [0, sample]).collect(),
            ..eight
        }
    }

    #[test]
    fn p010_frames_keep_their_full_description() {
        let pq = ColourDescription {
            transfer: ferricast::TransferCharacteristics::Pq,
            ..ColourDescription::BT709_LIMITED
        };
        let frame = CpuFrame::try_from(p010(Some(pq))).unwrap();
        assert_eq!(frame.layout, Layout::P010(pq));
        let unsignalled = CpuFrame::try_from(p010(None)).unwrap();
        assert_eq!(
            unsignalled.layout,
            Layout::P010(ColourDescription::unspecified(ColourRange::Limited))
        );
        assert!(managed_colour_space(pq).is_some(), "PQ is colour managed");
        assert!(managed_colour_space(ColourDescription::BT709_LIMITED).is_none());
    }

    #[test]
    fn the_software_path_draws_p010_from_its_top_eight_bits() {
        let frame = CpuFrame::try_from(p010(None)).unwrap();
        let mut scratch = Vec::new();
        let image = frame.raster(&mut scratch).unwrap();
        assert_eq!((image.width(), image.height()), (2, 2));
        assert_eq!(scratch, [255; 16]);
        assert!(narrow_p010(&[0; 11], 4, (2, 2)).is_none(), "short data");
    }

    /// An NV12 decoder surface that counts its readbacks.
    #[derive(Debug, Default)]
    struct Surface {
        readbacks: std::sync::atomic::AtomicUsize,
    }

    impl ferricast::NativeSurface for Surface {
        fn kind(&self) -> ferricast::SurfaceKind {
            ferricast::SurfaceKind::CudaDevice
        }
        fn format(&self) -> PixelFormat {
            PixelFormat::Nv12
        }
        fn readback(&self) -> std::result::Result<ferricast::SurfacePixels, ferricast::FrameError> {
            self.readbacks.fetch_add(1, Ordering::Relaxed);
            let raw = nv12(None);
            Ok(ferricast::SurfacePixels {
                stride: raw.stride,
                data: raw.data,
            })
        }
        fn as_any(&self) -> &dyn std::any::Any {
            self
        }
    }

    fn native(surface: &Arc<Surface>) -> CapturedFrame {
        CapturedFrame::Native(NativeFrame {
            width: 2,
            height: 2,
            timestamp_us: 9,
            colour: None,
            hdr: None,
            surface: surface.clone(),
            damage: ferricast::Damage::Full,
        })
    }

    #[test]
    fn a_surface_the_renderer_cannot_import_is_read_back_once() {
        let (tx, rx) = channel(1);
        let surface = Arc::new(Surface::default());
        let frame = tx.prepare(native(&surface)).unwrap();
        assert!(matches!(frame, VideoFrame::Native(_)), "kept as a surface");
        assert_eq!(frame.pts_us(), 9);

        // A raster canvas: no GPU context to import into.
        let mut canvas = skia_safe::surfaces::raster_n32_premul((4, 4)).unwrap();
        let mut renderer = rx.renderer();
        let mut slot = FrameSlot::default();
        slot.replace(frame);
        for _ in 0..3 {
            renderer.draw(canvas.canvas(), &mut slot, 4.0, 4.0);
        }
        assert_eq!(surface.readbacks.load(Ordering::Relaxed), 1);
        assert!(matches!(slot.frame, Some(VideoFrame::Cpu(_))));
        assert!(renderer.shown.is_some(), "drawn from the readback");

        // From then on the sink reads back before queueing.
        assert_eq!(tx.memory(), FrameMemory::Cpu);
        let later = tx.prepare(native(&surface)).unwrap();
        assert!(matches!(later, VideoFrame::Cpu(_)));
        assert_eq!(surface.readbacks.load(Ordering::Relaxed), 2);
    }

    #[test]
    fn rgba_frames_are_refused() {
        let mut raw = nv12(None);
        raw.format = PixelFormat::Rgba;
        assert!(CpuFrame::try_from(raw).is_err());
    }
}
