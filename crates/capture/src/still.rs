//! [`StillCapture`]: a solid black picture instead of the screen.

use std::time::Duration;

use bytes::Bytes;
use ferricast_core::{
    CaptureConfig, CaptureSource, CapturedFrame, Damage, FerricastError, PixelFormat, RawFrame,
    Result, ScreenCapture,
};
use tokio::time::Instant;

use crate::video::now_us;

/// Size of the picture: small, 16:9, and even in both directions so
/// every encoder takes it (4:2:0 chroma halves both).
pub const STILL_SIZE: (u32, u32) = (640, 360);

/// Pictures per second. Enough for the encoder's keyframe every 2 s and
/// for the segmenters' pacing, few enough to cost next to nothing.
pub const STILL_FPS: u32 = 10;

/// Opaque black, one BGRA pixel.
const BLACK: [u8; 4] = [0, 0, 0, 0xFF];

/// A "capture" that opens nothing and delivers one still, solid black
/// picture at a low rate, for casts that send only the system sound.
///
/// Every sender protocol needs a video stream next to the audio, so an
/// audio-only cast still sends one: this one. The source passed to
/// [`ScreenCapture::start`] is ignored and no screen, portal or window
/// is touched. Frames are BGRA, [`STILL_SIZE`], stamped with the wall
/// clock (UNIX-epoch µs) the audio is stamped with; every frame after
/// the first says it is [`Damage::Unchanged`].
#[derive(Debug, Default)]
pub struct StillCapture {
    running: Option<Running>,
}

#[derive(Debug)]
struct Running {
    picture: Bytes,
    period: Duration,
    fps: u32,
    /// When the next frame is due. Only moved once a frame is handed
    /// out, so a dropped `next_frame` loses nothing.
    due: Instant,
    first: bool,
}

impl StillCapture {
    /// A capture that starts delivering on [`ScreenCapture::start`].
    #[must_use]
    pub fn new() -> Self {
        Self::default()
    }

    fn not_started() -> FerricastError {
        FerricastError::Capture("still capture: not started".into())
    }
}

impl ScreenCapture for StillCapture {
    async fn start(&mut self, _source: CaptureSource, config: CaptureConfig) -> Result<()> {
        let (width, height) = STILL_SIZE;
        let pixels = usize::try_from(width * height).unwrap_or(usize::MAX);
        let fps = STILL_FPS.min(config.fps).max(1);
        self.running = Some(Running {
            picture: Bytes::from(BLACK.repeat(pixels)),
            period: Duration::from_secs(1) / fps,
            fps,
            due: Instant::now(),
            first: true,
        });
        tracing::info!(
            width,
            height,
            fps,
            "still capture: started, no screen is captured"
        );
        Ok(())
    }

    async fn next_frame(&mut self) -> Result<CapturedFrame> {
        let running = self.running.as_mut().ok_or_else(Self::not_started)?;
        tokio::time::sleep_until(running.due).await;
        // A consumer that fell behind gets the next frame a period from
        // now, not a burst of the ones it missed.
        running.due = (running.due + running.period).max(Instant::now());
        let (width, height) = STILL_SIZE;
        let damage = if std::mem::replace(&mut running.first, false) {
            Damage::Full
        } else {
            Damage::Unchanged
        };
        Ok(CapturedFrame::Cpu(RawFrame {
            width,
            height,
            stride: PixelFormat::Bgra.packed_row_bytes(width),
            format: PixelFormat::Bgra,
            data: running.picture.clone(),
            timestamp_us: now_us(),
            colour: None,
            hdr: None,
            damage,
        }))
    }

    async fn stop(&mut self) -> Result<()> {
        self.running = None;
        Ok(())
    }

    fn is_running(&self) -> bool {
        self.running.is_some()
    }

    fn get_pixel_format(&self) -> PixelFormat {
        PixelFormat::Bgra
    }

    fn get_screen_size(&self) -> (usize, usize) {
        let (width, height) = STILL_SIZE;
        (
            usize::try_from(width).unwrap_or(usize::MAX),
            usize::try_from(height).unwrap_or(usize::MAX),
        )
    }

    fn get_framerate(&self) -> u32 {
        self.running.as_ref().map_or(0, |running| running.fps)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn screen() -> CaptureSource {
        CaptureSource::FullScreen { monitor: None }
    }

    async fn started() -> StillCapture {
        let mut capture = StillCapture::new();
        capture
            .start(screen(), CaptureConfig::default())
            .await
            .unwrap();
        capture
    }

    #[tokio::test]
    async fn frames_are_opaque_black_bgra_of_the_still_size() {
        let mut capture = started().await;
        let CapturedFrame::Cpu(frame) = capture.next_frame().await.unwrap() else {
            panic!("still capture hands out CPU frames");
        };
        assert_eq!((frame.width, frame.height), STILL_SIZE);
        assert_eq!(frame.format, PixelFormat::Bgra);
        assert_eq!(frame.stride, STILL_SIZE.0 * 4);
        assert_eq!(
            frame.data.len(),
            usize::try_from(frame.stride * frame.height).unwrap()
        );
        assert!(frame.data.chunks_exact(4).all(|pixel| pixel == BLACK));
        assert_eq!(capture.get_pixel_format(), PixelFormat::Bgra);
        assert_eq!(capture.get_screen_size(), (640, 360));
    }

    #[tokio::test]
    async fn timestamps_are_wall_clock_microseconds() {
        let mut capture = started().await;
        let before = now_us();
        let first = capture.next_frame().await.unwrap().timestamp_us();
        let second = capture.next_frame().await.unwrap().timestamp_us();
        let after = now_us();
        assert!(before <= first && first <= second && second <= after);
    }

    #[tokio::test]
    async fn only_the_first_frame_is_damaged() {
        let mut capture = started().await;
        assert_eq!(*capture.next_frame().await.unwrap().damage(), Damage::Full);
        assert_eq!(
            *capture.next_frame().await.unwrap().damage(),
            Damage::Unchanged
        );
    }

    #[tokio::test(start_paused = true)]
    async fn frames_come_at_the_still_rate() {
        let mut capture = started().await;
        assert_eq!(capture.get_framerate(), STILL_FPS);
        let start = Instant::now();
        capture.next_frame().await.unwrap();
        assert_eq!(
            start.elapsed(),
            Duration::ZERO,
            "the first frame is immediate"
        );
        for _ in 0..STILL_FPS {
            capture.next_frame().await.unwrap();
        }
        assert_eq!(start.elapsed(), Duration::from_secs(1));
    }

    #[tokio::test(start_paused = true)]
    async fn the_rate_never_exceeds_the_configured_fps() {
        let mut capture = StillCapture::new();
        let config = CaptureConfig {
            fps: 2,
            ..CaptureConfig::default()
        };
        capture.start(screen(), config).await.unwrap();
        assert_eq!(capture.get_framerate(), 2);
        let start = Instant::now();
        for _ in 0..3 {
            capture.next_frame().await.unwrap();
        }
        assert_eq!(start.elapsed(), Duration::from_secs(1));
    }

    #[tokio::test(start_paused = true)]
    async fn a_dropped_wait_keeps_the_cadence() {
        let mut capture = started().await;
        capture.next_frame().await.unwrap();
        let start = Instant::now();
        let early = tokio::time::timeout(Duration::from_millis(10), capture.next_frame()).await;
        assert!(early.is_err(), "the next frame is a period away");
        capture.next_frame().await.unwrap();
        assert_eq!(start.elapsed(), Duration::from_secs(1) / STILL_FPS);
    }

    #[tokio::test]
    async fn stop_ends_delivery() {
        let mut capture = StillCapture::new();
        assert!(!capture.is_running());
        assert_eq!(capture.get_framerate(), 0);
        assert!(capture.next_frame().await.is_err());
        capture
            .start(screen(), CaptureConfig::default())
            .await
            .unwrap();
        assert!(capture.is_running());
        capture.stop().await.unwrap();
        assert!(!capture.is_running());
        assert!(capture.next_frame().await.is_err());
    }
}
