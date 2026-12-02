//! PCM framing and timestamps shared by every Opus backend: S16LE chunks
//! from capture are cut into 20 ms frames, each handed to the backend.

use bytes::Bytes;
use ferricast_core::{
    AudioCodec, AudioEncoder, AudioEncoderConfig, AudioFrame, BackendId, CodecError, CodecResult,
    FerricastError, Operation, Result,
};
use tracing::{debug, info};

use crate::audio_clock::{AudioClock, ClockEvent};

// 20 ms frames (frame_rate = 50, valid for Hybrid mode): 960 samples
// at 48 kHz. Chromecast Cast Streaming receivers expect RFC 7587
// packets at this granularity; it is the best quality/latency
// trade-off for desktop mirroring.
const FRAMES_PER_SECOND: u32 = 50;

// Input rates Opus encodes natively (RFC 6716 §2). Anything else
// (44.1 kHz in particular) needs resampling, which this crate lacks.
const SUPPORTED_RATES: [u32; 5] = [8_000, 12_000, 16_000, 24_000, 48_000];

// Generous upper bound for one encoded Opus packet (RFC 7587 §2.1.3
// permits up to ~1275 bytes for the highest bitrate; 4 KiB is safe).
const OUT_BUF: usize = 4096;

/// One Opus library, fed whole 20 ms frames by [`FramedOpusEncoder`].
pub trait OpusBackend: Sized + Send {
    const ID: BackendId;

    /// Opens an encoder for interleaved `channels` (1 or 2) at
    /// `sample_rate` (an Opus rate). Returns it with the bitrate it
    /// actually applies, which may be below `bitrate_kbps`.
    fn open(sample_rate: u32, channels: u16, bitrate_kbps: u32) -> Result<(Self, u32)>;

    /// Encodes one frame of `frame_samples` samples per channel from
    /// interleaved `pcm` into `out`, returning the packet length.
    fn encode_frame(&mut self, pcm: &[f32], frame_samples: usize, out: &mut [u8]) -> Result<usize>;
}

/// Opus encoder over backend `B`.
pub struct FramedOpusEncoder<B> {
    backend: Option<B>,
    sample_rate: u32,
    channels: u16,
    // Samples per channel in one 20 ms frame at `sample_rate`.
    frame_samples: usize,
    // Interleaved f32 PCM accumulated across PipeWire chunks until
    // we have at least frame_samples × channels samples to encode.
    pcm_buf: Vec<f32>,
    // Output timestamps; created by `configure()` with the input rate.
    clock: Option<AudioClock>,
    pending: Vec<AudioFrame>,
}

// Manual: a derive would require `B: Default`, and backends only exist
// once configured.
impl<B> Default for FramedOpusEncoder<B> {
    fn default() -> Self {
        Self {
            backend: None,
            sample_rate: 0,
            channels: 0,
            frame_samples: 0,
            pcm_buf: Vec::new(),
            clock: None,
            pending: Vec::new(),
        }
    }
}

impl<B: OpusBackend> FramedOpusEncoder<B> {
    #[cfg(test)]
    pub(crate) fn backend(&self) -> Option<&B> {
        self.backend.as_ref()
    }

    fn try_configure(&mut self, config: &AudioEncoderConfig) -> Result<()> {
        let name = B::ID.name();
        if config.codec != AudioCodec::Opus {
            return Err(FerricastError::Encoder(format!(
                "{name}: only Opus supported, got {:?}",
                config.codec
            )));
        }
        if !matches!(config.channels, 1 | 2) {
            return Err(FerricastError::Encoder(format!(
                "{name}: unsupported channel count {}",
                config.channels
            )));
        }
        if !SUPPORTED_RATES.contains(&config.sample_rate) {
            return Err(FerricastError::Encoder(format!(
                "{name}: {} Hz input is not an Opus rate (8/12/16/24/48 kHz); \
                 capture at 48 kHz or use AAC",
                config.sample_rate
            )));
        }
        let frame_samples = (config.sample_rate / FRAMES_PER_SECOND) as usize;
        let (backend, bitrate_kbps) =
            B::open(config.sample_rate, config.channels, config.bitrate_kbps)?;
        info!(
            backend = name,
            sample_rate = config.sample_rate,
            channels = config.channels,
            bitrate_kbps,
            requested_kbps = config.bitrate_kbps,
            "Opus encoder backend"
        );
        self.backend = Some(backend);
        self.sample_rate = config.sample_rate;
        self.channels = config.channels;
        self.frame_samples = frame_samples;
        self.pcm_buf = Vec::with_capacity(frame_samples * usize::from(config.channels) * 4);
        self.clock = Some(AudioClock::new(config.sample_rate));
        Ok(())
    }

    fn try_encode(&mut self, frame: &AudioFrame) -> Result<()> {
        let name = B::ID.name();
        if frame.codec != AudioCodec::Pcm {
            return Err(FerricastError::Encoder(format!(
                "{name}: expected PCM input, got {:?}",
                frame.codec
            )));
        }
        let (Some(backend), Some(clock)) = (self.backend.as_mut(), self.clock.as_mut()) else {
            return Err(FerricastError::Encoder(format!(
                "{name}: encode called before configure"
            )));
        };
        // Anchor on the first chunk, jump forward after capture gaps and
        // trim input when the sample count runs ahead of capture.
        let channels = usize::from(self.channels.max(1));
        let pcm_bytes = frame.data.as_ref();
        let usable = pcm_bytes.len() & !1;
        let buffered = (self.pcm_buf.len() / channels) as u64;
        let chunk = (usable / 2 / channels) as u64;
        let event = clock.observe(frame.timestamp_us, buffered, chunk);
        match event {
            ClockEvent::Resynced { gap_us } => debug!(
                backend = name,
                gap_us, "Opus: capture gap, re-anchoring output timestamps"
            ),
            ClockEvent::Trimmed {
                ahead_us,
                report: true,
                ..
            } => info!(
                backend = name,
                ahead_us, "Opus: output clock ahead of capture, discarding input samples"
            ),
            ClockEvent::Anchored | ClockEvent::Continuous | ClockEvent::Trimmed { .. } => {}
        }

        // S16LE bytes → interleaved f32 in [-1.0, 1.0].
        let skipped_bytes = usize::try_from(event.skip())
            .map_or(usable, |skip| skip.saturating_mul(channels * 2).min(usable));
        self.pcm_buf.extend(
            pcm_bytes[skipped_bytes..usable]
                .chunks_exact(2)
                .map(|b| f32::from(i16::from_le_bytes([b[0], b[1]])) / 32768.0),
        );

        let samples_per_frame = self.frame_samples * channels;
        let mut out = vec![0u8; OUT_BUF];
        while self.pcm_buf.len() >= samples_per_frame {
            let n = backend.encode_frame(
                &self.pcm_buf[..samples_per_frame],
                self.frame_samples,
                &mut out,
            )?;
            self.pcm_buf.drain(..samples_per_frame);

            if n > 0 {
                let timestamp_us = clock.next_timestamp_us();
                self.pending.push(AudioFrame {
                    codec: AudioCodec::Opus,
                    data: Bytes::copy_from_slice(&out[..n]),
                    timestamp_us,
                    sample_rate: self.sample_rate,
                    channels: self.channels,
                });
                clock.advance(self.frame_samples as u64);
            }
        }
        Ok(())
    }
}

impl<B: OpusBackend> AudioEncoder for FramedOpusEncoder<B> {
    fn configure(&mut self, config: &AudioEncoderConfig) -> CodecResult<()> {
        self.try_configure(config)
            .map_err(CodecError::from_backend(B::ID, Operation::Configure))
    }

    fn encode(&mut self, frame: &AudioFrame) -> CodecResult<()> {
        self.try_encode(frame)
            .map_err(CodecError::from_backend(B::ID, Operation::Encode))
    }

    fn flush(self) -> CodecResult<Vec<AudioFrame>> {
        Ok(self.pending)
    }

    fn take_output(&mut self) -> Vec<AudioFrame> {
        std::mem::take(&mut self.pending)
    }
}
