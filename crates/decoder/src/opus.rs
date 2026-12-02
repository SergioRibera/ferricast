//! Opus decoder over libopus, for Opus tracks in `WebM`, Matroska and MP4.

use ferricast_core::{
    AudioCodec, AudioDecoder, AudioDecoderConfig, AudioFrame, DecodedAudio, FerricastError, Result,
};
use ferricast_core::{BackendId, CodecError, CodecResult, Operation};
use opus::{Channels, Decoder};

/// Opus always decodes at 48 kHz (RFC 7845 §5.1).
const RATE: u32 = 48_000;
/// Longest Opus packet: 120 ms at 48 kHz (RFC 6716 §3.2.5).
const MAX_FRAME: usize = 5_760;

#[derive(Default)]
pub struct LibopusDecoder {
    channels: u16,
    decoder: Option<Decoder>,
}

impl LibopusDecoder {
    fn try_configure(&mut self, config: &AudioDecoderConfig) -> Result<()> {
        if config.codec != AudioCodec::Opus {
            return Err(FerricastError::Decode(format!(
                "LibopusDecoder asked to decode {:?}; only Opus supported",
                config.codec
            )));
        }
        let layout = match config.channels {
            1 => Channels::Mono,
            2 => Channels::Stereo,
            n => {
                return Err(FerricastError::Decode(format!(
                    "Opus with {n} channels is not supported (mono and stereo only)"
                )));
            }
        };
        let decoder = Decoder::new(RATE, layout)
            .map_err(|e| FerricastError::Decode(format!("Opus decoder: {e}")))?;
        self.channels = config.channels;
        self.decoder = Some(decoder);
        Ok(())
    }

    fn try_decode(&mut self, frame: &AudioFrame) -> Result<Option<DecodedAudio>> {
        let Some(decoder) = self.decoder.as_mut() else {
            return Err(FerricastError::Decode(
                "LibopusDecoder::decode before configure()".into(),
            ));
        };
        let channels = usize::from(self.channels);
        // libopus mixes mono packets of a stereo stream to both channels.
        let mut pcm = vec![0i16; MAX_FRAME * channels];
        let samples = decoder
            .decode(&frame.data, &mut pcm, false)
            .map_err(|e| FerricastError::Decode(format!("Opus decode: {e}")))?;
        pcm.truncate(samples * channels);
        Ok(Some(DecodedAudio {
            pcm,
            sample_rate: RATE,
            channels: self.channels,
            timestamp_us: frame.timestamp_us,
        }))
    }
}

impl AudioDecoder for LibopusDecoder {
    const CODEC: AudioCodec = AudioCodec::Opus;

    fn configure(&mut self, config: &AudioDecoderConfig) -> CodecResult<()> {
        self.try_configure(config).map_err(CodecError::from_backend(
            BackendId::Libopus,
            Operation::Configure,
        ))
    }

    fn decode(&mut self, frame: AudioFrame) -> CodecResult<Option<DecodedAudio>> {
        self.try_decode(&frame).map_err(CodecError::from_backend(
            BackendId::Libopus,
            Operation::Decode,
        ))
    }

    fn flush(&mut self) -> CodecResult<Vec<DecodedAudio>> {
        Ok(Vec::new())
    }
}

#[cfg(test)]
mod tests {
    use std::f64::consts::TAU;

    use bytes::Bytes;
    use opus::{Application, Bitrate, Encoder};

    use super::*;

    fn config(channels: u16) -> AudioDecoderConfig {
        AudioDecoderConfig {
            extra_data: None,
            codec: AudioCodec::Opus,
            sample_rate: RATE,
            channels,
            backend: ferricast_core::BackendSelection::default(),
        }
    }

    /// 20 ms of a 440 Hz tone starting at packet `n`, `channels` interleaved.
    #[expect(
        clippy::cast_possible_truncation,
        reason = "the tone stays at half of full scale"
    )]
    fn tone(n: u32, channels: usize) -> Vec<i16> {
        (0..960)
            .flat_map(|i| {
                let t = f64::from(n * 960 + i) / f64::from(RATE);
                let s = ((t * 440.0 * TAU).sin() * 0.5 * f64::from(i16::MAX)) as i16;
                std::iter::repeat_n(s, channels)
            })
            .collect()
    }

    fn packet(n: u32, data: Vec<u8>) -> AudioFrame {
        AudioFrame {
            codec: AudioCodec::Opus,
            data: Bytes::from(data),
            timestamp_us: u64::from(n) * 20_000,
            sample_rate: RATE,
            channels: 2,
        }
    }

    /// Encodes 20 packets of the tone with `source` and decodes them as a
    /// stereo stream; returns the decoded PCM after the codec warm-up.
    fn round_trip(mut source: Encoder, channels: usize) -> Vec<i16> {
        let mut sink = LibopusDecoder::default();
        sink.configure(&config(2)).expect("configure");
        let mut out = Vec::new();
        for n in 0..20 {
            let opus_packet = source
                .encode_vec(&tone(n, channels), 1_500)
                .expect("encode");
            let audio = sink
                .decode(packet(n, opus_packet))
                .expect("decode")
                .expect("pcm");
            assert_eq!(audio.pcm.len(), 960 * 2);
            assert_eq!(audio.timestamp_us, u64::from(n) * 20_000);
            if n > 2 {
                out.extend(audio.pcm);
            }
        }
        out
    }

    #[test]
    fn stereo_round_trips_at_high_bitrate() {
        let mut encoder = Encoder::new(RATE, Channels::Stereo, Application::Audio).expect("enc");
        encoder
            .set_bitrate(Bitrate::Bits(192_000))
            .expect("bitrate");
        let pcm = round_trip(encoder, 2);
        let energy: f64 = pcm.iter().map(|&s| f64::from(s).powi(2)).sum();
        assert!(energy > 0.0, "decoded only silence");
    }

    /// A stereo stream may carry mono packets; both channels get them.
    #[test]
    fn mono_packets_fill_both_channels() {
        let encoder = Encoder::new(RATE, Channels::Mono, Application::Audio).expect("enc");
        let pcm = round_trip(encoder, 1);
        assert!(pcm.iter().any(|&s| s != 0), "decoded only silence");
        for pair in pcm.chunks_exact(2) {
            assert_eq!(pair[0], pair[1]);
        }
    }

    #[test]
    fn more_than_two_channels_are_refused() {
        assert!(LibopusDecoder::default().configure(&config(6)).is_err());
    }
}
