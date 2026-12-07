//! A self-test of this machine's capture and encode paths: every monitor
//! is captured for a few seconds and encoded with each available H.264
//! encoder (NVENC, the other hardware encoders, software), then system
//! audio is captured. The results go to stdout and to
//! `ferricast_win_report.txt` (the detailed log to
//! `ferricast_win_selftest.log`) in the current directory.
//!
//! ```text
//! cargo run --release --example selftest -- [--seconds 5] [--audio-seconds 3]
//! ```
//!
//! Per run it reports the backend that opened, the capture's frame
//! memory (GPU surfaces or CPU frames), frames captured and encoded per
//! second, the encode time, how many GPU frames had to be read back to
//! the CPU (0 = zero-copy), the GPU the capture and the encoder ran on
//! (the DXGI adapters are listed first), what the capture reported as
//! changed (damage) and the first error. Frames come as the screen
//! changes (Windows.Graphics.Capture and Wayland capture are
//! damage-driven): keep something moving on every monitor for meaningful
//! rates.

#![allow(
    clippy::cast_precision_loss,
    reason = "report statistics, far below 2^52"
)]

use std::fmt::Write as _;
use std::io::Write as _;
use std::time::{Duration, Instant, SystemTime, UNIX_EPOCH};

use ferricast::capture::{NativeAudioCapture, NativeCapture, auto_enumerator};
use ferricast::encoder::h264::H264Encoder;
use ferricast::{
    AccelerationPolicy, AudioCapture, AudioCaptureConfig, AudioMuteHandle, AudioSource, AutoSelect,
    BackendId, BackendSelection, CaptureConfig, CaptureSource, CapturedFrame, Damage,
    EncoderConfig, GpuId, Gpus, MonitorInfo, RuntimeFallback, ScreenCapture, VideoEncoder,
};

/// One encoder configuration the test runs.
#[derive(Clone, Copy)]
enum Mode {
    /// Capture alone, no encoder.
    CaptureOnly,
    /// NVENC, named.
    Nvenc,
    /// Any other hardware encoder (Media Foundation, VA-API, ...).
    OtherHardware,
    /// Software only.
    Software,
}

impl Mode {
    const ALL: [Self; 4] = [
        Self::CaptureOnly,
        Self::Nvenc,
        Self::OtherHardware,
        Self::Software,
    ];

    fn label(self) -> &'static str {
        match self {
            Self::CaptureOnly => "capture only",
            Self::Nvenc => "NVENC",
            Self::OtherHardware => "other hardware (Media Foundation / VA-API)",
            Self::Software => "software",
        }
    }

    fn selection(self) -> Option<BackendSelection> {
        let no_fallback = |auto: AutoSelect| {
            BackendSelection::Auto(auto.with_runtime_fallback(RuntimeFallback::Disabled))
        };
        Some(match self {
            Self::CaptureOnly => return None,
            Self::Nvenc => BackendSelection::Fixed(BackendId::Nvenc),
            Self::OtherHardware => no_fallback(
                AutoSelect::default()
                    .with_acceleration(AccelerationPolicy::HardwareOnly)
                    .excluding(BackendId::Nvenc),
            ),
            Self::Software => no_fallback(
                AutoSelect::default().with_acceleration(AccelerationPolicy::SoftwareOnly),
            ),
        })
    }
}

/// GPU frames read back to the CPU so far, process-wide; `None` where
/// that is not counted (off Windows).
#[cfg_attr(
    target_os = "windows",
    expect(clippy::unnecessary_wraps, reason = "`None` off Windows")
)]
fn readbacks() -> Option<u64> {
    #[cfg(target_os = "windows")]
    {
        Some(ferricast::codec::mf::D3d11Texture::readbacks())
    }
    #[cfg(not(target_os = "windows"))]
    {
        None
    }
}

fn now_us() -> u64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map_or(0, |elapsed| {
            u64::try_from(elapsed.as_micros()).unwrap_or(u64::MAX)
        })
}

/// What one capture + encode run measured.
#[derive(Default)]
struct Run {
    backend: Option<String>,
    captured: u32,
    native: u32,
    cpu: u32,
    encoded: u32,
    bytes: u64,
    keyframes: u32,
    encode_time: Duration,
    encode_errors: u32,
    first_error: Option<String>,
    readbacks: Option<u64>,
    size: (u32, u32),
    elapsed: Duration,
    /// Largest distance of a frame's timestamp from the wall clock.
    worst_skew_ms: u64,
    /// The GPU the first captured surface lives on.
    capture_gpu: Option<GpuId>,
    /// The GPU the encoder reported at the end.
    encoder_gpu: Option<GpuId>,
    /// Frames whose damage was unknown / the whole picture.
    damage_full: u32,
    /// Frames with damage rectangles, and the share of the picture they
    /// covered, summed.
    damage_partial: u32,
    damage_share: f64,
    /// Frames the capture reported unchanged.
    damage_unchanged: u32,
}

impl Run {
    fn count_damage(&mut self, frame: &CapturedFrame) {
        let all = f64::from(frame.width()) * f64::from(frame.height());
        match frame.damage() {
            Damage::Full => self.damage_full += 1,
            Damage::Unchanged => self.damage_unchanged += 1,
            damage @ Damage::Rects(_) => {
                self.damage_partial += 1;
                self.damage_share +=
                    damage.changed_pixels(frame.width(), frame.height()) as f64 / all.max(1.0);
            }
        }
    }
}

/// `id` with the name of the listed GPU it names, if any.
fn gpu_text(id: Option<&GpuId>, gpus: &Gpus) -> String {
    let Some(id) = id else {
        return "unknown".to_owned();
    };
    match gpus.find(id) {
        Some(gpu) => format!("{} [{id}]", gpu.label()),
        None => id.to_string(),
    }
}

fn args() -> (u64, u64) {
    let mut seconds = 5;
    let mut audio = 3;
    let mut args = std::env::args().skip(1);
    while let Some(arg) = args.next() {
        let value = args.next().and_then(|v| v.parse().ok());
        match (arg.as_str(), value) {
            ("--seconds", Some(v)) => seconds = v,
            ("--audio-seconds", Some(v)) => audio = v,
            _ => eprintln!("ignoring {arg}"),
        }
    }
    (seconds, audio)
}

fn even(value: u32) -> u32 {
    (value & !1).max(16)
}

/// The GPU a captured surface lives on.
fn native_gpu(frame: &CapturedFrame) -> Option<GpuId> {
    if let CapturedFrame::Native(native) = frame {
        native.surface.producer()
    } else {
        None
    }
}

/// The encoder `mode` runs (`None` for capture only), told the capture's
/// GPU.
fn open_encoder(
    mode: Mode,
    (width, height): (u32, u32),
    source_gpu: Option<GpuId>,
) -> Result<Option<H264Encoder>, String> {
    let Some(backend) = mode.selection() else {
        return Ok(None);
    };
    let mut encoder = H264Encoder::default();
    let config = EncoderConfig {
        width,
        height,
        fps: 60,
        bitrate_kbps: 8000,
        backend,
        source_gpu,
        ..EncoderConfig::default()
    };
    encoder
        .configure(&config)
        .map_err(|e| format!("encoder: {e}"))?;
    Ok(Some(encoder))
}

async fn run(monitor: &MonitorInfo, mode: Mode, seconds: u64) -> Run {
    let mut result = Run::default();
    let mut capture = NativeCapture::new();
    let config = CaptureConfig {
        fps: 60,
        ..CaptureConfig::default()
    };
    let source = CaptureSource::FullScreen {
        monitor: Some(monitor.id.clone()),
    };
    if let Err(e) = capture.start(source, config).await {
        result.first_error = Some(format!("capture start: {e}"));
        return result;
    }
    let (width, height) = capture.get_screen_size();
    let (width, height) = (
        even(u32::try_from(width).unwrap_or(1920)),
        even(u32::try_from(height).unwrap_or(1080)),
    );
    result.size = (width, height);
    // The first frame tells the capture's GPU, which the encoder is then
    // told about, as a stream does (`EncoderConfig::source_gpu`).
    let first =
        match tokio::time::timeout(Duration::from_secs(seconds.max(1)), capture.next_frame()).await
        {
            Ok(Ok(frame)) => Some(frame),
            Ok(Err(e)) => {
                result.first_error = Some(format!("capture: {e}"));
                None
            }
            Err(_) => None,
        };
    result.capture_gpu = first.as_ref().and_then(native_gpu);
    let mut encoder = match open_encoder(mode, (width, height), result.capture_gpu.clone()) {
        Ok(encoder) => encoder,
        Err(error) => {
            result.first_error = Some(error);
            let _ = capture.stop().await;
            return result;
        }
    };
    result.backend = encoder
        .as_ref()
        .and_then(H264Encoder::backend)
        .map(|(backend, acceleration)| format!("{} ({acceleration})", backend.name()));
    let readbacks_before = readbacks();
    let start = Instant::now();
    let deadline = start + Duration::from_secs(seconds);
    let mut first = first;
    while Instant::now() < deadline {
        let left = deadline.saturating_duration_since(Instant::now());
        let next = match first.take() {
            Some(frame) => Ok(Ok(frame)),
            None => tokio::time::timeout(left, capture.next_frame()).await,
        };
        let frame = match next {
            Ok(Ok(frame)) => frame,
            Ok(Err(e)) => {
                result.first_error.get_or_insert(format!("capture: {e}"));
                break;
            }
            // No new frame before the end (an idle screen).
            Err(_) => break,
        };
        result.captured += 1;
        result.count_damage(&frame);
        if matches!(frame, CapturedFrame::Cpu(_)) {
            result.cpu += 1;
        } else {
            result.native += 1;
        }
        result.worst_skew_ms = result
            .worst_skew_ms
            .max(frame.timestamp_us().abs_diff(now_us()) / 1000);
        let Some(encoder) = encoder.as_mut() else {
            continue;
        };
        let before = Instant::now();
        match encoder.encode(frame) {
            Ok(packet) => {
                result.encoded += 1;
                result.bytes += packet.data.len() as u64;
                result.keyframes += u32::from(packet.is_keyframe);
            }
            Err(e) => {
                result.encode_errors += 1;
                result.first_error.get_or_insert(format!("encode: {e}"));
            }
        }
        result.encode_time += before.elapsed();
    }
    result.elapsed = start.elapsed();
    result.encoder_gpu = encoder.as_ref().and_then(VideoEncoder::gpu);
    result.readbacks = readbacks()
        .zip(readbacks_before)
        .map(|(after, before)| after - before);
    if let Err(e) = capture.stop().await {
        result
            .first_error
            .get_or_insert(format!("capture stop: {e}"));
    }
    result
}

fn describe(run: &Run, mode: Mode, gpus: &Gpus, report: &mut String) {
    let capture_only = matches!(mode, Mode::CaptureOnly);
    let secs = run.elapsed.as_secs_f64().max(0.001);
    let _ = writeln!(
        report,
        "  encoder: {}",
        if capture_only {
            "none (capture only)"
        } else {
            run.backend.as_deref().unwrap_or("(none opened)")
        }
    );
    if run.captured > 0 {
        let memory = if run.native > 0 && run.cpu == 0 {
            "GPU surfaces"
        } else if run.native == 0 {
            "CPU frames"
        } else {
            "mixed GPU / CPU frames"
        };
        let zero_copy = if run.native == 0 {
            "no (the capture delivered CPU frames)"
        } else if run.readbacks.is_none() {
            "not measured on this platform"
        } else if run.readbacks == Some(0) {
            "YES (no GPU frame was read back)"
        } else {
            "no (GPU frames were read back to the CPU)"
        };
        let _ = writeln!(
            report,
            "  size {}x{}, {} frames captured ({:.1} fps), {} encoded ({:.1} fps), {} keyframes, {:.0} kbit/s",
            run.size.0,
            run.size.1,
            run.captured,
            f64::from(run.captured) / secs,
            run.encoded,
            f64::from(run.encoded) / secs,
            run.keyframes,
            (run.bytes as f64 * 8.0 / 1000.0) / secs,
        );
        let _ = writeln!(
            report,
            "  frame memory: {memory} ({} GPU, {} CPU); GPU readbacks: {}; zero-copy: {zero_copy}",
            run.native,
            run.cpu,
            run.readbacks
                .map_or_else(|| "n/a".to_owned(), |count| count.to_string())
        );
        let _ = writeln!(
            report,
            "  capture GPU: {}{}",
            gpu_text(run.capture_gpu.as_ref(), gpus),
            if capture_only {
                String::new()
            } else {
                format!(
                    "; encoder GPU: {}",
                    gpu_text(run.encoder_gpu.as_ref(), gpus)
                )
            }
        );
        let _ = writeln!(
            report,
            "  damage: {} full, {} partial ({:.1}% of the picture on average), {} unchanged",
            run.damage_full,
            run.damage_partial,
            100.0 * run.damage_share / f64::from(run.damage_partial.max(1)),
            run.damage_unchanged
        );
        let _ = writeln!(
            report,
            "  encode time: {:.2} ms/frame; encode errors: {}; worst timestamp skew: {} ms",
            run.encode_time.as_secs_f64() * 1000.0 / f64::from(run.captured.max(1)),
            run.encode_errors,
            run.worst_skew_ms
        );
    } else {
        let _ = writeln!(report, "  no frame captured");
    }
    if let Some(error) = &run.first_error {
        let _ = writeln!(report, "  first error: {error}");
    }
    let verdict = match (run.encoded, run.encode_errors) {
        _ if capture_only && run.captured > 0 => "PASS",
        (0, _) => "FAIL",
        (_, e) if e > 2 => "WARN",
        _ => "PASS",
    };
    let _ = writeln!(report, "  result: {verdict}");
}

async fn audio(seconds: u64, report: &mut String) {
    let _ = writeln!(report, "\n== System audio (loopback), {seconds} s ==");
    let mut capture = NativeAudioCapture::new();
    let config = AudioCaptureConfig {
        sample_rate: 48_000,
        channels: 2,
    };
    if let Err(e) = capture
        .start(
            AudioSource::DefaultMonitor,
            config,
            AudioMuteHandle::default(),
        )
        .await
    {
        let _ = writeln!(report, "  start failed: {e}\n  result: FAIL");
        return;
    }
    let start = Instant::now();
    let deadline = start + Duration::from_secs(seconds);
    let (mut chunks, mut bytes, mut loud, mut skew) = (0u32, 0u64, 0u64, 0u64);
    let mut format = None;
    let mut error = None;
    while Instant::now() < deadline {
        let left = deadline.saturating_duration_since(Instant::now());
        match tokio::time::timeout(left, capture.next_frame()).await {
            Ok(Ok(frame)) => {
                chunks += 1;
                bytes += frame.data.len() as u64;
                format = Some((frame.sample_rate, frame.channels));
                skew = skew.max(frame.timestamp_us.abs_diff(now_us()) / 1000);
                loud += frame
                    .data
                    .chunks_exact(2)
                    .filter(|s| i16::from_le_bytes([s[0], s[1]]).unsigned_abs() > 64)
                    .count() as u64;
            }
            Ok(Err(e)) => {
                error = Some(e.to_string());
                break;
            }
            Err(_) => break,
        }
    }
    let _ = capture.stop().await;
    let (rate, channels) = format.unwrap_or((0, 0));
    let frames = bytes / (2 * u64::from(channels.max(1)));
    let captured = frames as f64 / f64::from(rate.max(1));
    let _ = writeln!(
        report,
        "  {chunks} chunks, {rate} Hz x {channels} ch, {captured:.2} s of samples in {:.2} s, {loud} non-silent samples, worst timestamp skew {skew} ms",
        start.elapsed().as_secs_f64()
    );
    if let Some(error) = error {
        let _ = writeln!(report, "  error: {error}");
    }
    let verdict = if chunks == 0 {
        "FAIL"
    } else if captured < seconds as f64 * 0.8 {
        "WARN (fewer samples than seconds)"
    } else {
        "PASS"
    };
    let _ = writeln!(
        report,
        "  result: {verdict}{}",
        if loud == 0 && chunks > 0 {
            " (silence only: play something during the test to check the content)"
        } else {
            ""
        }
    );
}

fn availability(availability: &ferricast::encoder::Availability) -> String {
    use ferricast::encoder::Availability;
    match availability {
        Availability::Available => "available".into(),
        Availability::Unprobed => "compiled in (opened to tell)".into(),
        Availability::Unavailable { reason } => format!("unavailable: {reason}"),
        Availability::NotCompiled { feature, platform } => match platform {
            Some(platform) => format!("not built ({platform})"),
            None => format!("not built (needs {feature})"),
        },
    }
}

fn log_file() -> Option<std::fs::File> {
    std::fs::File::create("ferricast_win_selftest.log").ok()
}

/// The GPU list the report starts with.
fn list_gpus(gpus: &Gpus, report: &mut String) {
    let _ = writeln!(
        report,
        "\n== GPUs ({}) ==",
        if cfg!(target_os = "windows") {
            "DXGI adapters"
        } else {
            "render nodes"
        }
    );
    if gpus.as_slice().is_empty() {
        let _ = writeln!(report, "  none listed");
    }
    for gpu in gpus.as_slice() {
        let _ = writeln!(
            report,
            "  {}  {}  vendor {} ({:#06x})",
            gpu.render_node,
            gpu.label(),
            gpu.vendor,
            gpu.vendor.0
        );
    }
    if let Ok(preference) = std::env::var(ferricast::GPU_ENV_VAR) {
        let _ = writeln!(report, "  {}={preference}", ferricast::GPU_ENV_VAR);
    }
}

#[tokio::main]
async fn main() {
    let (seconds, audio_seconds) = args();
    if let Some(file) = log_file() {
        let filter = tracing_subscriber::EnvFilter::try_from_default_env()
            .unwrap_or_else(|_| tracing_subscriber::EnvFilter::new("info,ferricast=debug"));
        tracing_subscriber::fmt()
            .with_env_filter(filter)
            .with_ansi(false)
            .with_writer(std::sync::Mutex::new(file))
            .init();
    }
    let mut report = String::new();
    let _ = writeln!(
        report,
        "ferricast self-test {} ({} {}), {}",
        env!("CARGO_PKG_VERSION"),
        std::env::consts::OS,
        std::env::consts::ARCH,
        option_env!("FERRICAST_COMMIT").unwrap_or("unknown commit")
    );
    let _ = writeln!(report, "\n== H.264 encoders compiled in ==");
    for backend in H264Encoder::backends() {
        let _ = writeln!(
            report,
            "  {:<18} {:<9} {}",
            backend.backend.name(),
            backend
                .acceleration
                .map_or_else(|| "-".to_owned(), |a| a.to_string()),
            availability(&backend.availability)
        );
    }
    let gpus = Gpus::scan();
    list_gpus(&gpus, &mut report);
    let monitors = match auto_enumerator().list_monitors().await {
        Ok(monitors) => monitors,
        Err(e) => {
            let _ = writeln!(report, "\nlisting monitors failed: {e}");
            Vec::new()
        }
    };
    let _ = writeln!(report, "\n== Monitors ==");
    for monitor in &monitors {
        let _ = writeln!(
            report,
            "  {} \"{}\" {}x{} at {},{}{}",
            monitor.id,
            monitor.name,
            monitor.geometry.width,
            monitor.geometry.height,
            monitor.geometry.x,
            monitor.geometry.y,
            if monitor.primary { " (primary)" } else { "" }
        );
    }
    print!("{report}");
    for monitor in &monitors {
        for mode in Mode::ALL {
            let mut section = String::new();
            let _ = writeln!(
                section,
                "\n== Monitor {} with {}, {seconds} s ==",
                monitor.id,
                mode.label()
            );
            let measured = run(monitor, mode, seconds).await;
            describe(&measured, mode, &gpus, &mut section);
            print!("{section}");
            let _ = std::io::stdout().flush();
            report.push_str(&section);
        }
    }
    let mut section = String::new();
    audio(audio_seconds, &mut section).await;
    print!("{section}");
    report.push_str(&section);
    match std::fs::write("ferricast_win_report.txt", &report) {
        Ok(()) => println!("\nreport written to ferricast_win_report.txt"),
        Err(e) => println!("\ncould not write ferricast_win_report.txt: {e}"),
    }
}
