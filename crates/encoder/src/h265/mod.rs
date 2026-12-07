//! H.265 (HEVC) encoder facade.
//!
//! [`H265Encoder`] picks its backend from [`EncoderConfig::backend`].
//! HEVC has no software encoder here (x265 is GPL and slow at
//! real-time rates), so every backend is hardware: NVENC, then VA-API,
//! then the platform encoders. `FERRICAST_H265_ENCODE_BACKEND` (or the
//! older `FERRICAST_H265_BACKEND`) overrides automatic selection.

#[cfg(vaapi_hevc)]
mod bitstream;
#[cfg(vaapi_hevc)]
mod headers;
#[cfg(vaapi_hevc)]
mod vaapi_impl;

#[cfg(vaapi_hevc)]
use ferricast_codec::Candidate;
use ferricast_codec::VideoEncoderRegistry;
#[cfg(vaapi_hevc)]
use ferricast_core::{Acceleration, EncoderConfig};
use ferricast_core::{BackendId, Codec, CodecTarget};
#[cfg(vaapi_hevc)]
use ferricast_core::{CodecError, Operation};

#[cfg(all(
    feature = "nvenc-hevc",
    any(target_os = "linux", target_os = "windows")
))]
pub use crate::nvenc::NvencH265Encoder;
#[cfg(vaapi_hevc)]
pub use vaapi_impl::VaapiH265Encoder;

ferricast_codec::video_encoder_facade! {
    /// H.265 encoder over whichever backend its configuration selects.
    pub struct H265Encoder: Codec::H265, registry = registry;
}

/// The H.265 encode backends of this build, in automatic order.
fn registry() -> VideoEncoderRegistry {
    let registry = VideoEncoderRegistry::new(CodecTarget::encode(Codec::H265));
    let registry = crate::nvenc(registry, Codec::H265);
    #[cfg(vaapi_hevc)]
    let registry = registry.candidate(
        Candidate::new(
            BackendId::Vaapi,
            Acceleration::Hardware,
            |config: &EncoderConfig| {
                VaapiH265Encoder::probe_with(config)
                    .map(|encoder| Box::new(encoder) as _)
                    .map_err(CodecError::from_backend(BackendId::Vaapi, Operation::Open))
            },
        )
        .with_probe(|| {
            VaapiH265Encoder::probe()
                .map(drop)
                .map_err(CodecError::from_backend(BackendId::Vaapi, Operation::Probe))
        })
        .on_gpu(ferricast_core::GpuAffinity::NotNvidia),
    );
    #[cfg(all(not(vaapi_hevc), feature = "vaapi-hevc"))]
    let registry = registry.elsewhere(
        BackendId::Vaapi,
        "ferricast-encoder/vaapi-hevc",
        "only on Linux",
    );
    #[cfg(not(feature = "vaapi-hevc"))]
    let registry = registry.missing(BackendId::Vaapi, "ferricast-encoder/vaapi-hevc");
    crate::platform::video(registry)
}
