//! Backend selection for the ferricast encoders and decoders.
//!
//! Each codec job (H.264 encode, AAC decode, ...) has a [`Registry`]:
//! the backends compiled into this build that can do it, in the order
//! automatic selection prefers them, plus the backends this build
//! leaves out (so a selection naming one fails saying which cargo
//! feature brings it in). The `Selecting*` types are the bodies of the
//! codec facades (`ferricast_encoder::H264Encoder`, ...): they read
//! [`ferricast_core::BackendSelection`] from the codec configuration,
//! open the backend it resolves to, and fall back to the next backend
//! when the selection allows it.
//!
//! With the `istmo` feature, [`plugin`] serves the same machinery as
//! the istmo plugin `ferricast.codec`.

pub mod aac;
pub mod alac;
pub mod audio;
pub mod bitstream;
pub mod cache;
pub mod events;
pub mod facade;
pub mod gpu;
pub mod registry;
pub mod session;
pub mod video_decoder;
pub mod video_encoder;
pub mod video_processor;

#[cfg(feature = "istmo")]
pub mod plugin;

// Planes of the Android surfaces, also tested on the host.
#[cfg(any(test, all(target_os = "android", feature = "mediacodec")))]
pub mod yuv420;

// Android NDK media surfaces (`AHardwareBuffer`, `AImageReader`).
#[cfg(all(target_os = "android", feature = "mediacodec"))]
#[allow(
    unsafe_code,
    reason = "the NDK is a C API; every block carries a SAFETY comment"
)]
pub mod android;

// Windows FFI: Media Foundation plumbing.
#[cfg(all(target_os = "windows", feature = "media-foundation"))]
#[allow(
    unsafe_code,
    reason = "Media Foundation is a COM API; every block carries a SAFETY comment"
)]
pub mod mf;

// Apple FFI: Core Video pixel buffers shared as native frames.
#[cfg(all(any(target_os = "macos", target_os = "ios"), feature = "videotoolbox"))]
#[allow(
    unsafe_code,
    reason = "Core Video is a C API; every block carries a SAFETY comment"
)]
pub mod apple;

// NVIDIA: CUDA device frames and error mapping (Linux, Windows).
#[cfg(all(feature = "cuda", any(target_os = "linux", target_os = "windows")))]
pub mod cuda;

pub use audio::{
    AudioDecoderRegistry, AudioEncoderRegistry, SelectingAudioDecoder, SelectingAudioEncoder,
};
pub use cache::{
    FileCache, MemoryCache, NoCache, SelectionCache, SelectionInput, SelectionKey, SizeClass,
};
pub use events::{EventReceiver, SessionEvent, SessionEvents};
pub use gpu::{GpuInput, GpuReport};
pub use registry::{
    Availability, BackendReport, Candidate, Missing, OpenFn, Plan, ProbeFn, Registry,
};
pub use session::{
    AudioDecoderSession, AudioEncoderSession, VideoDecoderSession, VideoEncoderSession,
    open_audio_decoder, open_audio_encoder, open_video_decoder, open_video_encoder,
};
pub use video_decoder::{SelectingVideoDecoder, VideoDecoderRegistry};
pub use video_encoder::{SelectingVideoEncoder, VideoEncoderRegistry};
