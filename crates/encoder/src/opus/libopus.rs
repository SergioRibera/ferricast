//! Opus through Xiph libopus, the reference encoder (built from source
//! and linked statically by `opusic-sys`).

use ferricast_core::{BackendId, FerricastError, Result};
use opus::{Application, Bitrate, Channels, Encoder};

use super::framed::{FramedOpusEncoder, OpusBackend};

// Opus tops out at 510 kbps for any channel count (RFC 6716 §2.1.1).
const MAX_BITRATE_KBPS: u32 = 510;

/// Opus encoder over libopus.
pub type LibopusEncoder = FramedOpusEncoder<Libopus>;

pub struct Libopus(Encoder);

impl OpusBackend for Libopus {
    const ID: BackendId = BackendId::Libopus;

    fn open(sample_rate: u32, channels: u16, bitrate_kbps: u32) -> Result<(Self, u32)> {
        let layout = if channels == 1 {
            Channels::Mono
        } else {
            Channels::Stereo
        };
        let mut enc = Encoder::new(sample_rate, layout, Application::Audio)
            .map_err(|e| FerricastError::Encoder(format!("libopus: new failed: {e}")))?;
        let bitrate_kbps = bitrate_kbps.min(MAX_BITRATE_KBPS);
        let bits = i32::try_from(bitrate_kbps * 1000).unwrap_or(i32::MAX);
        enc.set_bitrate(Bitrate::Bits(bits))
            .map_err(|e| FerricastError::Encoder(format!("libopus: set bitrate: {e}")))?;
        Ok((Self(enc), bitrate_kbps))
    }

    fn encode_frame(
        &mut self,
        pcm: &[f32],
        _frame_samples: usize,
        out: &mut [u8],
    ) -> Result<usize> {
        // libopus derives the frame size from the slice length.
        self.0
            .encode_float(pcm, out)
            .map_err(|e| FerricastError::Encoder(format!("libopus: encode failed: {e}")))
    }
}

#[cfg(test)]
mod tests {
    use std::f64::consts::TAU;

    use bytes::Bytes;
    use ferricast_core::{AudioCodec, AudioEncoder, AudioEncoderConfig, AudioFrame};

    use super::*;

    const RATE: u32 = 48_000;

    fn config(bitrate_kbps: u32) -> AudioEncoderConfig {
        AudioEncoderConfig {
            codec: AudioCodec::Opus,
            sample_rate: RATE,
            channels: 2,
            bitrate_kbps,
            backend: ferricast_core::BackendSelection::default(),
        }
    }

    /// One second of a chord on the left channel and a higher tone on
    /// the right, as interleaved S16LE.
    #[expect(
        clippy::cast_possible_truncation,
        reason = "samples stay within ±0.5 of full scale"
    )]
    fn stereo_tones() -> Vec<i16> {
        (0..RATE)
            .flat_map(|i| {
                let t = f64::from(i) / f64::from(RATE);
                let left = 0.3 * (TAU * 220.0 * t).sin() + 0.2 * (TAU * 330.0 * t).sin();
                let right = 0.4 * (TAU * 1_000.0 * t).sin();
                [left, right].map(|s| (s * f64::from(i16::MAX)) as i16)
            })
            .collect()
    }

    /// SNR in dB of `decoded` against `reference` on one channel, at the
    /// codec delay that aligns them best.
    fn snr_db(reference: &[i16], decoded: &[i16], channel: usize) -> f64 {
        let frames = reference.len() / 2;
        let window = frames / 4..frames * 3 / 4;
        let sample =
            |buf: &[i16], i: usize| f64::from(buf.get(i * 2 + channel).copied().unwrap_or(0));
        let lag = (0..2_000)
            .max_by(|&a, &b| {
                let dot = |lag| {
                    window
                        .clone()
                        .map(|i| sample(reference, i) * sample(decoded, i + lag))
                        .sum::<f64>()
                };
                dot(a).total_cmp(&dot(b))
            })
            .expect("non-empty lag range");
        let (signal, noise) = window.fold((0.0, 0.0), |(s, n), i| {
            let x = sample(reference, i);
            let y = sample(decoded, i + lag);
            (s + x * x, n + (x - y) * (x - y))
        });
        10.0 * (signal / noise).log10()
    }

    #[test]
    fn full_bitrate_is_applied() {
        let (mut enc, kbps) = Libopus::open(RATE, 2, 192).expect("open");
        assert_eq!(kbps, 192);
        assert_eq!(
            enc.0.get_bitrate().expect("bitrate"),
            Bitrate::Bits(192_000)
        );
    }

    /// The opus-rs failure this backend replaces: at 192 kbps its output
    /// decoded to noise. libopus must round-trip cleanly, both channels.
    #[test]
    fn stereo_round_trips_cleanly_at_192_kbps() {
        let pcm = stereo_tones();
        let mut enc = LibopusEncoder::default();
        enc.configure(&config(192)).expect("configure");
        // 10 ms chunks, the size PipeWire tends to deliver.
        for (n, chunk) in pcm.chunks(480 * 2).enumerate() {
            let data: Vec<u8> = chunk.iter().flat_map(|s| s.to_le_bytes()).collect();
            enc.encode(&AudioFrame {
                codec: AudioCodec::Pcm,
                data: Bytes::from(data),
                timestamp_us: n as u64 * 10_000,
                sample_rate: RATE,
                channels: 2,
            })
            .expect("encode");
        }
        let packets = enc.take_output();
        assert_eq!(packets.len(), 50, "one packet per 20 ms");

        let mut dec = opus::Decoder::new(RATE, Channels::Stereo).expect("decoder");
        let mut decoded = Vec::with_capacity(pcm.len());
        let mut frame = vec![0i16; 960 * 2];
        for packet in &packets {
            let n = dec.decode(&packet.data, &mut frame, false).expect("decode");
            decoded.extend_from_slice(&frame[..n * 2]);
        }
        for channel in 0..2 {
            let snr = snr_db(&pcm, &decoded, channel);
            assert!(snr > 20.0, "channel {channel}: {snr:.1} dB");
        }
    }
}
