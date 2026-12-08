//! Tests of the decoder-surface path against a headless OpenGL Skia
//! context on the NVIDIA EGL device, the context a receiver window gets
//! on an NVIDIA display. They skip (pass) on machines without one.

#![expect(
    clippy::cast_possible_truncation,
    clippy::cast_possible_wrap,
    clippy::cast_precision_loss,
    reason = "test pictures are a few hundred pixels wide"
)]

use std::ffi::CString;
use std::mem::ManuallyDrop;
use std::time::Instant;

use bytes::Bytes;
use ferricast::codec::cuda::CudaSurface;
use ferricast::decoder::h264::NvdecH264Decoder;
use ferricast::encoder::h264::H264Encoder;
use ferricast::{
    CapturedFrame, Codec, CodecError, ColourDescription, DecoderConfig, EncodedFrame,
    EncoderConfig, FrameMemory, NativeFrame, PixelFormat, RawFrame, VideoDecoder, VideoEncoder,
};
use glutin::api::egl::context::PossiblyCurrentContext;
use glutin::api::egl::device::Device;
use glutin::api::egl::display::Display;
use glutin::config::{Api, ConfigSurfaceTypes, ConfigTemplateBuilder};
use glutin::context::{ContextApi, ContextAttributesBuilder};
use glutin::display::GlDisplay;
use skia_safe::gpu::gl::Interface;
use skia_safe::gpu::{self, Budgeted, DirectContext};
use skia_safe::{AlphaType, ColorType, ImageInfo, Surface};

use super::gpu_tests::{Samples, bars, ffmpeg_1080p60};
use super::{CpuFrame, FrameSlot, VideoFrame, VideoRenderer};

/// A surfaceless OpenGL context on the NVIDIA EGL device, current on the
/// thread that made it, and the Skia context on it.
struct Gl {
    /// Released in `drop` while the OpenGL context is still current.
    skia: ManuallyDrop<DirectContext>,
    _context: PossiblyCurrentContext,
    _display: Display,
}

impl Gl {
    fn new() -> Option<Self> {
        let device = Device::query_devices()
            .ok()?
            .find(|device| device.vendor().is_some_and(|name| name.contains("NVIDIA")))?;
        // SAFETY: no native display is passed.
        let display = unsafe { Display::with_device(&device, None) }.ok()?;
        let template = ConfigTemplateBuilder::new()
            .with_surface_type(ConfigSurfaceTypes::PBUFFER)
            .with_api(Api::OPENGL)
            .build();
        // SAFETY: the template names no native window or pixmap.
        let config = unsafe { display.find_configs(template) }.ok()?.next()?;
        let attributes = ContextAttributesBuilder::new()
            .with_context_api(ContextApi::OpenGl(None))
            .build(None);
        // SAFETY: the attributes name no native window.
        let context = unsafe { display.create_context(&config, &attributes) }.ok()?;
        let context = context.make_current_surfaceless().ok()?;
        let interface = Interface::new_load_with(|name| {
            CString::new(name).map_or(std::ptr::null(), |name| display.get_proc_address(&name))
        })?;
        let skia = gpu::direct_contexts::make_gl(interface, None)?;
        Some(Self {
            skia: ManuallyDrop::new(skia),
            _context: context,
            _display: display,
        })
    }

    fn surface(&mut self, width: i32, height: i32) -> Surface {
        gpu::surfaces::render_target(
            &mut self.skia,
            Budgeted::Yes,
            &Self::info(width, height),
            None,
            None,
            None,
            None,
            None,
        )
        .expect("an OpenGL render target")
    }

    fn info(width: i32, height: i32) -> ImageInfo {
        ImageInfo::new(
            (width, height),
            ColorType::RGBA8888,
            AlphaType::Premul,
            None,
        )
    }

    /// Puts `frame` in `slot`, draws it with `renderer` into a fresh
    /// surface of the frame's size and reads it back.
    fn draw_and_read(
        &mut self,
        renderer: &mut VideoRenderer,
        slot: &mut FrameSlot,
        frame: VideoFrame,
    ) -> Vec<u8> {
        let (width, height) = (frame.width() as usize, frame.height() as usize);
        let mut surface = self.surface(width as i32, height as i32);
        slot.replace(frame);
        renderer.draw(surface.canvas(), slot, width as f32, height as f32);
        self.skia.flush_submit_and_sync_cpu().unwrap();
        let mut pixels = vec![0; width * height * 4];
        assert!(surface.read_pixels(
            &Self::info(width as i32, height as i32),
            &mut pixels,
            width * 4,
            (0, 0)
        ));
        pixels
    }
}

impl Drop for Gl {
    fn drop(&mut self) {
        // SAFETY: `skia` is not used again.
        unsafe { ManuallyDrop::drop(&mut self.skia) };
    }
}

fn gl() -> Option<Gl> {
    let gl = Gl::new();
    if gl.is_none() {
        eprintln!("no NVIDIA EGL device with OpenGL; skipping");
    }
    gl
}

/// The colours of the test pictures' bars, as (Y, Cb, Cr).
const BARS: [(u8, u8, u8); 8] = [
    (235, 128, 128),
    (16, 128, 128),
    (173, 42, 26),
    (63, 102, 240),
    (32, 240, 118),
    (128, 128, 128),
    (81, 90, 240),
    (145, 54, 34),
];

/// `count` H.264 access units of `width` × `height` colour bars that move
/// one bar per picture; `None` when this build has no working encoder.
fn bar_stream(width: u32, height: u32, count: usize) -> Option<Vec<EncodedFrame>> {
    let mut encoder = H264Encoder::new();
    let config = EncoderConfig {
        width,
        height,
        fps: 30,
        bitrate_kbps: 4000,
        pixel_format: PixelFormat::Nv12,
        ..EncoderConfig::default()
    };
    if let Err(error) = encoder.configure(&config) {
        eprintln!("no H.264 encoder ({error}); skipping");
        return None;
    }
    let mut units = Vec::new();
    for index in 0..count {
        let mut colours = BARS;
        colours.rotate_left(index % BARS.len());
        let frame = RawFrame {
            width,
            height,
            stride: width,
            format: PixelFormat::Nv12,
            data: Bytes::from(bars(width as usize, height as usize, &colours)),
            timestamp_us: index as u64 * 33_333,
            colour: Some(ColourDescription::BT709_LIMITED),
            hdr: None,
            damage: ferricast::Damage::Full,
        };
        units.push(encoder.encode(CapturedFrame::Cpu(frame)).unwrap());
    }
    units.extend(encoder.flush().unwrap());
    Some(units)
}

/// An NVDEC H.264 decoder for `width` × `height` pictures handed out in
/// `memory`; `None` when NVDEC is not available.
fn nvdec(width: u32, height: u32, memory: FrameMemory) -> Option<NvdecH264Decoder> {
    let mut decoder = NvdecH264Decoder::default();
    let config = DecoderConfig {
        gpu: ferricast::GpuPreference::Auto,
        hdr: None,
        memory,
        codec: Codec::H264,
        width,
        height,
        pixel_format: PixelFormat::Nv12,
        low_latency: true,
        colour: None,
        backend: ferricast::BackendSelection::default(),
    };
    match decoder.configure(&config) {
        Ok(()) => Some(decoder),
        Err(error @ CodecError::BackendUnavailable { .. }) => {
            eprintln!("NVDEC: skipped, {error}");
            None
        }
        Err(error) => panic!("NVDEC: {error}"),
    }
}

/// The pictures of `units` as NVDEC leaves them in CUDA memory.
fn decode_native(width: u32, height: u32, units: Vec<EncodedFrame>) -> Option<Vec<NativeFrame>> {
    let mut decoder = nvdec(width, height, FrameMemory::Native)?;
    let mut frames: Vec<CapturedFrame> = units
        .into_iter()
        .filter_map(|unit| decoder.decode(unit).unwrap())
        .collect();
    frames.extend(decoder.flush().unwrap());
    Some(
        frames
            .into_iter()
            .map(|frame| match frame {
                CapturedFrame::Native(native) => native,
                other => panic!("NVDEC handed out {other:?} for native memory"),
            })
            .collect(),
    )
}

#[test]
fn nvdec_pictures_are_drawn_from_gpu_memory_like_their_readback() {
    let Some(mut gl) = gl() else { return };
    // Two sizes through one renderer: the second makes it replace the
    // plane textures of the first.
    // One slot for the stream, as in a window: the renderer tells
    // pictures apart by the slot's count of them.
    let mut renderer = VideoRenderer::default();
    let mut slot = FrameSlot::default();
    for (width, height) in [(320, 240), (640, 360)] {
        let Some(units) = bar_stream(width, height, 6) else {
            return;
        };
        let Some(frames) = decode_native(width, height, units) else {
            return;
        };
        assert!(frames.len() >= 4, "{} pictures decoded", frames.len());

        let readbacks = CudaSurface::readbacks();
        let drawn: Vec<Vec<u8>> = frames
            .iter()
            .map(|frame| {
                let pixels =
                    gl.draw_and_read(&mut renderer, &mut slot, VideoFrame::Native(frame.clone()));
                let shown = renderer.shown.as_ref().unwrap();
                assert!(shown.surface.is_some(), "imported, not read back");
                assert!(shown.image.is_texture_backed());
                pixels
            })
            .collect();
        assert!(renderer.gate.is_open(), "the import was refused");
        assert_eq!(
            CudaSurface::readbacks(),
            readbacks,
            "drawing a decoder surface read it back"
        );

        assert!(drawn[0] != drawn[1], "the pictures differ: the bars move");
        for (index, (frame, gpu_pixels)) in frames.into_iter().zip(&drawn).enumerate() {
            let cpu = CpuFrame::try_from(frame.into_cpu().unwrap()).unwrap();
            let cpu_pixels = gl.draw_and_read(
                &mut VideoRenderer::default(),
                &mut FrameSlot::default(),
                cpu.into(),
            );
            let worst = gpu_pixels
                .iter()
                .zip(&cpu_pixels)
                .map(|(gpu, cpu)| gpu.abs_diff(*cpu))
                .max()
                .unwrap();
            assert!(
                worst <= 1,
                "{width}x{height} picture {index}: the GPU path is {worst} levels off its readback"
            );
        }
    }
}

/// Decodes a 1080p60 stream with NVDEC and draws every frame into a
/// 1280×720 window-sized OpenGL surface, with the pictures handed out in
/// `memory`. Prints the per-frame cost of each stage. `cargo test -p
/// ferricast-gui --release -- --ignored --nocapture receiver_video_cost`
fn receiver_video_cost(memory: FrameMemory) {
    let Some(mut gl) = gl() else { return };
    let dir = tempfile::tempdir().unwrap();
    let Some(units) = ffmpeg_1080p60(dir.path()) else {
        eprintln!("ffmpeg with libx264 not found (set FERRICAST_FFMPEG); skipping");
        return;
    };
    let Some(mut decoder) = nvdec(1920, 1080, memory) else {
        return;
    };
    let mut surface = gl.surface(1280, 720);
    let mut renderer = VideoRenderer::default();
    let mut slot = FrameSlot::default();
    let (mut decode, mut draw, mut both) =
        (Samples::default(), Samples::default(), Samples::default());
    let readbacks = CudaSurface::readbacks();
    for (index, unit) in units.into_iter().enumerate() {
        let timestamp_us = index as u64 * 16_667;
        let started = Instant::now();
        let picture = decoder
            .decode(EncodedFrame {
                codec: Codec::H264,
                data: unit,
                timestamp_us,
                is_keyframe: index % 60 == 0,
                duration_us: Some(16_667),
                pts_dts: (timestamp_us, timestamp_us),
            })
            .unwrap();
        let Some(picture) = picture else { continue };
        let frame = match picture {
            CapturedFrame::Native(native) => VideoFrame::Native(native),
            other => CpuFrame::try_from(other.into_cpu().unwrap())
                .unwrap()
                .into(),
        };
        let decode_time = started.elapsed();

        let started = Instant::now();
        slot.replace(frame);
        renderer.draw(surface.canvas(), &mut slot, 1280.0, 720.0);
        gl.skia.flush_submit_and_sync_cpu().unwrap();
        let draw_time = started.elapsed();
        decode.0.push(decode_time);
        draw.0.push(draw_time);
        both.0.push(decode_time + draw_time);
    }
    eprintln!(
        "NVDEC {memory:?} on OpenGL ({} frames, {} build, {} readbacks): {}; {}; {}",
        decode.0.len(),
        if cfg!(debug_assertions) {
            "debug"
        } else {
            "release"
        },
        CudaSurface::readbacks() - readbacks,
        decode.report("decode"),
        draw.report("import+convert+draw"),
        both.report("total")
    );
}

#[test]
#[ignore = "benchmark: needs ffmpeg with libx264 and an NVIDIA GPU"]
fn receiver_video_cost_nvdec_cpu_memory() {
    receiver_video_cost(FrameMemory::Cpu);
}

#[test]
#[ignore = "benchmark: needs ffmpeg with libx264 and an NVIDIA GPU"]
fn receiver_video_cost_nvdec_gpu_memory() {
    receiver_video_cost(FrameMemory::Native);
}

/// A VA-API H.264 decoder handing out its surfaces; `None` when VA-API
/// does not decode H.264 here.
#[cfg(feature = "vaapi")]
fn vaapi(width: u32, height: u32) -> Option<ferricast::decoder::h264::VaapiH264Decoder> {
    let config = DecoderConfig {
        gpu: ferricast::GpuPreference::Auto,
        hdr: None,
        memory: FrameMemory::Native,
        codec: Codec::H264,
        width,
        height,
        pixel_format: PixelFormat::Nv12,
        low_latency: true,
        colour: None,
        backend: ferricast::BackendSelection::default(),
    };
    let mut decoder = match ferricast::decoder::h264::VaapiH264Decoder::probe_with(&config) {
        Ok(decoder) => decoder,
        Err(error) => {
            eprintln!("VA-API: skipped, {error}");
            return None;
        }
    };
    decoder.configure(&config).unwrap();
    // NVIDIA's VA-API driver is not lent from by default: its pictures
    // reach the exported buffers unfenced. The test waits for each one
    // (it reads it back before drawing it), so it covers that driver too.
    decoder.lend_unfenced().unwrap();
    Some(decoder)
}

#[cfg(feature = "vaapi")]
#[test]
fn vaapi_pictures_are_drawn_from_their_dmabuf_planes_like_their_readback() {
    let Some(mut gl) = gl() else { return };
    let (width, height) = (320, 240);
    let Some(units) = bar_stream(width, height, 24) else {
        return;
    };
    let Some(mut decoder) = vaapi(width, height) else {
        return;
    };
    let mut renderer = VideoRenderer::default();
    let mut slot = FrameSlot::default();
    let mut drawn: Vec<Vec<u8>> = Vec::new();
    // Each picture is drawn as it comes out, as a window does, and there
    // are more of them than the decoder has surfaces: surfaces come round
    // again, and the textures kept for them must show the new picture.
    let mut draw = |gl: &mut Gl, frame: CapturedFrame| -> bool {
        let index = drawn.len();
        let CapturedFrame::Native(native) = frame else {
            eprintln!("VA-API surfaces do not export here (picture {index}); skipping");
            return false;
        };
        // Read back first: that is also what waits for the picture on a
        // driver that does not fence its buffers.
        let cpu = CpuFrame::try_from(native.clone().into_cpu().unwrap()).unwrap();
        let gpu_pixels = gl.draw_and_read(&mut renderer, &mut slot, VideoFrame::Native(native));
        if !renderer.gate.is_open() {
            eprintln!("the OpenGL context does not import VA-API's DMA-BUFs; skipping");
            return false;
        }
        let shown = renderer.shown.as_ref().unwrap();
        assert!(shown.surface.is_some(), "imported, not read back");
        assert!(shown.image.is_texture_backed());

        let cpu_pixels = gl.draw_and_read(
            &mut VideoRenderer::default(),
            &mut FrameSlot::default(),
            cpu.into(),
        );
        let worst = gpu_pixels
            .iter()
            .zip(&cpu_pixels)
            .map(|(gpu, cpu)| gpu.abs_diff(*cpu))
            .max()
            .unwrap();
        assert!(
            worst <= 1,
            "picture {index}: the DMA-BUF path is {worst} levels off its readback"
        );
        drawn.push(gpu_pixels);
        true
    };
    for unit in units {
        if let Some(frame) = decoder.decode(unit).unwrap()
            && !draw(&mut gl, frame)
        {
            return;
        }
    }
    for frame in decoder.flush().unwrap() {
        if !draw(&mut gl, frame) {
            return;
        }
    }
    assert!(drawn.len() >= 16, "{} pictures decoded", drawn.len());
    assert!(drawn[0] != drawn[1], "the pictures differ: the bars move");
    eprintln!("VA-API: {} pictures drawn from DMA-BUF planes", drawn.len());
}
