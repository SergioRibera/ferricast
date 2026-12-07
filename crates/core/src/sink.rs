//! Where decoded frames go — render to a GUI surface, dump to a
//! file, re-encode for a downstream cast, drop on the floor.
//!
//! Kept deliberately small: the receiver pipeline doesn't need to
//! know whether the consumer is a Freya window or an mp4 writer.
//!
//! Timing contract: the pipeline paces delivery. Each video frame is
//! pushed at its presentation time (show it immediately; its
//! `timestamp_us` is informational). Audio is pushed a short, fixed
//! lead ahead of its presentation time, preceded by that much silence
//! whenever the timeline (re)starts, so a sink that plays audio
//! back-to-back as it arrives stays in sync with the video.
//!
//! Audio and volume default impls do nothing so video-only sinks
//! (e.g. screenshot tools) don't have to write boilerplate.
//!
//! Uses [`async_trait`] (same as [`crate::source::SourceEnumerator`])
//! so the manager can hold a `Box<dyn FrameSink>` — the receiver
//! pipeline is dyn-dispatch on purpose because the host application
//! supplies the concrete sink at runtime (per-window in the GUI
//! case) and the manager can't be generic over it.

use async_trait::async_trait;

use crate::decoder::{DecodedAudio, FrameMemory};
use crate::error::Result;
use crate::frame::{CapturedFrame, PixelFormat};

#[async_trait]
pub trait FrameSink: Send {
    /// The pixel format video decoders should hand this sink. BGRA by
    /// default; a sink that converts YCbCr itself (on the GPU, say)
    /// asks for [`PixelFormat::Nv12`] and gets each frame's
    /// [`crate::RawFrame::colour`] with it.
    fn video_format(&self) -> PixelFormat {
        PixelFormat::Bgra
    }

    /// Where video decoders should leave the pictures they hand this
    /// sink. CPU memory by default; a sink that draws a backend's own
    /// surface (see [`crate::NativeFrame`]) asks for
    /// [`FrameMemory::Native`] and still gets CPU pictures from backends
    /// without one.
    fn video_memory(&self) -> FrameMemory {
        FrameMemory::Cpu
    }

    async fn push_video(&mut self, frame: CapturedFrame) -> Result<()>;

    async fn push_audio(&mut self, _audio: DecodedAudio) -> Result<()> {
        Ok(())
    }

    /// Output gain for audio, `0.0` (silent, also used for mute) to
    /// `1.0` (unity). Applies to audio already queued as well.
    async fn set_volume(&mut self, _gain: f32) -> Result<()> {
        Ok(())
    }

    /// Audio accepted by [`Self::push_audio`] that the output device has
    /// not played yet, or `None` when the sink cannot tell (the default).
    ///
    /// The pipeline uses it to follow the sound card's clock: a device
    /// that runs slower or faster than the system clock makes this grow
    /// or shrink, and video is re-timed to match what is heard.
    fn audio_backlog(&self) -> Option<std::time::Duration> {
        None
    }

    /// Drops audio accepted by [`Self::push_audio`] that the output
    /// device has not played yet. The pipeline calls it when the
    /// timeline jumps or halts (seek, discontinuity, pause, stop), so no
    /// stale audio is heard afterwards and the next timeline starts
    /// from an empty device queue. Does nothing by default.
    async fn flush_audio(&mut self) -> Result<()> {
        Ok(())
    }
}
