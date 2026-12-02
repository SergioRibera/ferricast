//! Opus encoder facade (Cast Streaming mirroring audio).

#[cfg(any(feature = "libopus", feature = "opus-rs"))]
mod framed;
#[cfg(feature = "libopus")]
mod libopus;
#[cfg(feature = "opus-rs")]
mod opus_rs;

use ferricast_codec::AudioEncoderRegistry;
#[cfg(any(feature = "libopus", feature = "opus-rs"))]
use ferricast_codec::Candidate;
#[cfg(any(feature = "libopus", feature = "opus-rs"))]
use ferricast_core::Acceleration;
use ferricast_core::{AudioCodec, BackendId, CodecTarget};

#[cfg(feature = "libopus")]
pub use libopus::LibopusEncoder;
#[cfg(feature = "opus-rs")]
pub use opus_rs::OpusRsEncoder;

ferricast_codec::audio_encoder_facade! {
    /// Opus encoder over whichever backend its configuration selects.
    pub struct OpusEncoder, registry = registry;
}

/// The Opus encode backends of this build, libopus first: opus-rs
/// distorts above 96 kbps and is capped there.
fn registry() -> AudioEncoderRegistry {
    let registry = AudioEncoderRegistry::new(CodecTarget::encode(AudioCodec::Opus));
    let registry = crate::platform::audio(registry);
    #[cfg(feature = "libopus")]
    let registry = registry.candidate(Candidate::new(
        BackendId::Libopus,
        Acceleration::Software,
        ferricast_codec::open_audio_encoder::<LibopusEncoder>,
    ));
    #[cfg(not(feature = "libopus"))]
    let registry = registry.missing(BackendId::Libopus, "ferricast-encoder/libopus");
    #[cfg(feature = "opus-rs")]
    let registry = registry.candidate(Candidate::new(
        BackendId::OpusRs,
        Acceleration::Software,
        ferricast_codec::open_audio_encoder::<OpusRsEncoder>,
    ));
    #[cfg(not(feature = "opus-rs"))]
    let registry = registry.missing(BackendId::OpusRs, "ferricast-encoder/opus-rs");
    registry
}
