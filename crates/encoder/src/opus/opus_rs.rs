//! Opus through `opus-rs`, the pure-Rust fallback when libopus is not
//! compiled in.

use ferricast_core::{BackendId, FerricastError, Result};
use opus_rs::{Application, OpusEncoder as RawEncoder};

use super::framed::{FramedOpusEncoder, OpusBackend};

// opus-rs 0.1.23 falls apart at high bitrates, at a point that depends on
// the content: decoded with libopus, 48 kHz stereo speech drops to 8 dB SNR
// at 128 kbps and below 0 dB at 160 (libopus itself: 24 and 27 dB), which
// receivers play as distorted audio. At 96 kbps it matches libopus on
// speech, music and tones, so requests are capped there.
const MAX_BITRATE_KBPS: u32 = 96;

/// Opus encoder over `opus-rs`.
pub type OpusRsEncoder = FramedOpusEncoder<OpusRs>;

pub struct OpusRs(RawEncoder);

impl OpusBackend for OpusRs {
    const ID: BackendId = BackendId::OpusRs;

    fn open(sample_rate: u32, channels: u16, bitrate_kbps: u32) -> Result<(Self, u32)> {
        let rate = i32::try_from(sample_rate)
            .map_err(|_| FerricastError::Encoder(format!("opus-rs: {sample_rate} Hz rate")))?;
        let mut enc = RawEncoder::new(rate, usize::from(channels), Application::Audio)
            .map_err(|e| FerricastError::Encoder(format!("opus-rs: new failed: {e}")))?;
        let bitrate_kbps = bitrate_kbps.min(MAX_BITRATE_KBPS);
        enc.bitrate_bps = i32::try_from(bitrate_kbps.saturating_mul(1000)).unwrap_or(i32::MAX);
        Ok((Self(enc), bitrate_kbps))
    }

    fn encode_frame(&mut self, pcm: &[f32], frame_samples: usize, out: &mut [u8]) -> Result<usize> {
        self.0
            .encode(pcm, frame_samples, out)
            .map_err(|e| FerricastError::Encoder(format!("opus-rs: encode failed: {e}")))
    }
}

#[cfg(test)]
mod tests {
    use bytes::Bytes;
    use ferricast_core::{AudioCodec, AudioEncoder, AudioEncoderConfig, AudioFrame};

    use super::*;

    fn config(sample_rate: u32) -> AudioEncoderConfig {
        AudioEncoderConfig {
            codec: AudioCodec::Opus,
            sample_rate,
            channels: 2,
            bitrate_kbps: 96,
            backend: ferricast_core::BackendSelection::default(),
        }
    }

    #[test]
    fn cd_rate_is_rejected_up_front() {
        let err = OpusRsEncoder::default()
            .configure(&config(44_100))
            .unwrap_err();
        assert!(err.to_string().contains("44100"), "{err}");
    }

    #[test]
    fn bitrate_is_capped_below_the_distortion_cliff() {
        let mut enc = OpusRsEncoder::default();
        enc.configure(&AudioEncoderConfig {
            bitrate_kbps: 192,
            ..config(48_000)
        })
        .expect("configure");
        let raw = enc.backend().expect("configured");
        assert_eq!(raw.0.bitrate_bps, 96_000);
    }

    /// 20 ms of input at a non-48 kHz rate yields exactly one packet.
    #[test]
    fn frame_size_follows_sample_rate() {
        let mut enc = OpusRsEncoder::default();
        enc.configure(&config(24_000)).expect("configure");
        let pcm = AudioFrame {
            codec: AudioCodec::Pcm,
            data: Bytes::from(vec![0u8; 480 * 2 * 2]),
            timestamp_us: 0,
            sample_rate: 24_000,
            channels: 2,
        };
        enc.encode(&pcm).expect("encode");
        assert_eq!(enc.take_output().len(), 1);
    }
}
