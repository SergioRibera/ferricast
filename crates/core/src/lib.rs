pub mod adaptive;
pub mod advertiser;
pub mod capture;
pub mod codec;
pub mod colour;
pub mod control;
pub mod decoder;
pub mod device;
#[cfg(feature = "net")]
pub mod discovery;
pub mod encoder;
pub mod error;
pub mod frame;
pub mod gpu;
#[cfg(feature = "net")]
pub mod net;
pub mod pairing;
#[cfg(feature = "net")]
pub mod protocol;
pub mod puller;
#[cfg(feature = "net")]
pub mod push;
pub mod session;
pub mod sink;
#[cfg(feature = "net")]
pub mod source;

pub use adaptive::AdaptiveBitrateState;
pub use advertiser::{AdvertiseInfo, Advertiser, MdnsAdvertiser};
pub use capture::{
    AudioCapture, AudioCaptureConfig, AudioMuteHandle, AudioSource, CaptureConfig, CaptureSource,
    DmaBufModifiers, ScreenCapture, WindowIdentifier,
};
pub use codec::{
    Acceleration, AccelerationPolicy, AutoSelect, BackendAttempt, BackendId, BackendSelection,
    Codec, CodecError, CodecKind, CodecResult, CodecTarget, Direction, InvalidSelectionText,
    Operation, RuntimeFallback, UnknownBackend,
};
pub use colour::{
    ChromaLocation, Chromaticity, ColourDescription, ColourPrimaries, ColourRange,
    ContentLightLevel, HdrMetadata, MasteringDisplay, MatrixCoefficients, ReservedColourCode,
    TransferCharacteristics, YuvColour, YuvMatrix,
};
pub use control::{
    ControlSession, MediaCommand, PlaybackState, PlaybackStatus, QueueItem, RemoteSender,
    RepeatMode, TrackSelection,
};
pub use decoder::{
    AudioDecoder, AudioDecoderConfig, DecodedAudio, DecoderConfig, FrameMemory, VideoDecoder,
};
pub use device::{
    AirPlayPairing, Device, DeviceAddresses, DeviceCapabilities, DiscoveryEvent, H264Profile,
    H265Profile, Ipv4Subnet,
};
#[cfg(feature = "net")]
pub use discovery::{Discovery, MdnsDiscovery};
pub use encoder::{AudioEncoder, AudioEncoderConfig, EncoderConfig, VideoEncoder};
pub use error::{FerricastError, Result};
pub use frame::{
    AacChannelConfig, AudioCodec, AudioFrame, BitDepth, BufferLease, CapturedFrame, Damage,
    DamageRect, EncodedFrame, FrameError, NativeFrame, NativeSurface, Orientation, PixelFormat,
    RawFrame, Rotation, SourceAudioFormat, SurfaceKind, SurfacePixels,
};
#[cfg(any(target_os = "linux", target_os = "android"))]
pub use frame::{
    DmaBufFd, DmaBufId, DmaBufImage, DmaBufImporter, DmaBufPlane, DmaBufSurface, DrmDevice,
    FrameSync, GpuFrame, SyncWait, Syncobj, SyncobjDevice,
};
pub use gpu::{
    DevNumber, GPU_ENV_VAR, Gpu, GpuAffinity, GpuError, GpuId, GpuKey, GpuKind, GpuPlacement,
    GpuPreference, GpuVendor, Gpus, InvalidGpuText, Luid, PciAddress,
};
#[cfg(feature = "net")]
pub use net::{
    bind_tcp, bind_udp, connect_tcp_any, local_addr_for, local_ipv4_subnets, local_socket_addr_for,
    probe_tcp, unspecified_for,
};
pub use pairing::{PairingChallenge, PairingResponse};
#[cfg(feature = "net")]
pub use protocol::{DeviceCompatibility, ProtocolAvailability, ProtocolHandler, ReceiverProtocol};
pub use puller::{AudioStreamInfo, MediaInfo, MediaPacket, MediaPuller, PullSpec, VideoStreamInfo};
#[cfg(feature = "net")]
pub use push::{PushError, PushSender, PushedStream};
pub use session::{AudioStreamConfig, CastSession, ConnectOutcome, StreamConfig};
pub use sink::FrameSink;
#[cfg(feature = "net")]
pub use source::{
    EnumerationCapability, Geometry, MonitorInfo, SourceChange, SourceEnumerator, SourceError,
    StubEnumerator, WindowInfo,
};
