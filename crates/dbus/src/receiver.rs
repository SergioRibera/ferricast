//! D-Bus contract for the receiver service (`ferricast-receiver`): this
//! host as a cast target, run headless and configured over the bus.
//!
//! ## Wire layout
//!
//! - Bus: **session**
//! - Bus name: [`RECEIVER_BUS_NAME`] (`rs.sergioribera.ferricast.Receiver`)
//! - Object path: [`RECEIVER_OBJECT_PATH`] (`/rs/sergioribera/ferricast/Receiver`)
//! - Interface: [`RECEIVER_INTERFACE`] (`rs.sergioribera.ferricast.Receiver1`)
//!
//! Whoever owns the bus name runs reception on this host: the desktop
//! app leaves its own receivers off while the service is up, so both
//! never fight over the ports and the Wi-Fi Direct radio.
//!
//! Settings are read-write properties: a write applies at once, is
//! saved, and is announced with `PropertiesChanged`, so a settings
//! panel can bind to them with no code of its own.

use serde::{Deserialize, Serialize};
use zbus::zvariant::{OwnedValue, Type, Value};

/// Well-known session-bus name owned by the receiver service.
pub const RECEIVER_BUS_NAME: &str = "rs.sergioribera.ferricast.Receiver";

/// Object the receiver service exposes.
pub const RECEIVER_OBJECT_PATH: &str = "/rs/sergioribera/ferricast/Receiver";

/// Versioned receiver interface name.
pub const RECEIVER_INTERFACE: &str = "rs.sergioribera.ferricast.Receiver1";

/// Static introspection XML of [`RECEIVER_INTERFACE`], for foreign
/// clients (`gdbus-codegen`, `pydbus`, …).
pub const RECEIVER_INTROSPECTION_XML: &str =
    include_str!("../xml/rs.sergioribera.ferricast.Receiver1.xml");

/// Values of the `State` property.
pub mod state {
    /// No receiver is advertised.
    pub const OFF: &str = "off";
    /// Receivers are advertised and nobody is casting.
    pub const ADVERTISING: &str = "advertising";
    /// At least one sender is casting to this host.
    pub const RECEIVING: &str = "receiving";
}

/// A sender casting to this host right now.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, Type, Value, OwnedValue)]
pub struct SessionDto {
    /// Receiver session id, as `Accept`, `Reject` and `StopSession` take it.
    pub id: String,
    /// The sender's name, or its address when it gave none.
    pub sender: String,
    /// `airplay`, `chromecast` or `miracast`.
    pub protocol: String,
    /// The sender's `ip:port`.
    pub address: String,
}

/// A sender waiting for this host to accept or reject it.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, Type, Value, OwnedValue)]
pub struct IncomingDto {
    /// Receiver session id, as `Accept` and `Reject` take it.
    pub id: String,
    /// The sender's name, or its address when it gave none.
    pub sender: String,
    /// `airplay`, `chromecast` or `miracast`.
    pub protocol: String,
    /// The sender's `ip:port`.
    pub address: String,
    /// Seconds the sender waits before it is rejected.
    pub timeout_secs: u32,
}

/// Strongly-typed proxy for the receiver service.
///
/// ```no_run
/// # async fn ex() -> zbus::Result<()> {
/// let conn = zbus::Connection::session().await?;
/// let receiver = ferricast_dbus::ReceiverProxy::new(&conn).await?;
/// receiver.set_display_name("Living room").await?;
/// println!("{}", receiver.state().await?);
/// # Ok(()) }
/// ```
#[zbus::proxy(
    interface = "rs.sergioribera.ferricast.Receiver1",
    default_service = "rs.sergioribera.ferricast.Receiver",
    default_path = "/rs/sergioribera/ferricast/Receiver"
)]
pub trait Receiver {
    /// Accept a waiting sender.
    fn accept(&self, id: &str) -> zbus::Result<()>;

    /// Reject a waiting sender.
    fn reject(&self, id: &str) -> zbus::Result<()>;

    /// End a running session from this side.
    fn stop_session(&self, id: &str) -> zbus::Result<()>;

    /// Whether the receivers are advertised on the network.
    #[zbus(property)]
    fn advertising(&self) -> zbus::Result<bool>;
    #[zbus(property)]
    fn set_advertising(&self, value: bool) -> zbus::Result<()>;

    /// Name shown to senders; empty uses the host name.
    #[zbus(property)]
    fn display_name(&self) -> zbus::Result<String>;
    #[zbus(property)]
    fn set_display_name(&self, value: &str) -> zbus::Result<()>;

    /// The name senders see now.
    #[zbus(property)]
    fn advertised_name(&self) -> zbus::Result<String>;

    /// Receiver protocols this build has.
    #[zbus(property)]
    fn protocols(&self) -> zbus::Result<Vec<String>>;

    #[zbus(property, name = "AirPlay")]
    fn airplay(&self) -> zbus::Result<bool>;
    #[zbus(property, name = "AirPlay")]
    fn set_airplay(&self, value: bool) -> zbus::Result<()>;

    #[zbus(property)]
    fn chromecast(&self) -> zbus::Result<bool>;
    #[zbus(property)]
    fn set_chromecast(&self, value: bool) -> zbus::Result<()>;

    #[zbus(property)]
    fn miracast(&self) -> zbus::Result<bool>;
    #[zbus(property)]
    fn set_miracast(&self, value: bool) -> zbus::Result<()>;

    /// AirPlay senders must type the PIN this host shows.
    #[zbus(property, name = "AirPlayPin")]
    fn airplay_pin(&self) -> zbus::Result<bool>;
    #[zbus(property, name = "AirPlayPin")]
    fn set_airplay_pin(&self, value: bool) -> zbus::Result<()>;

    /// AirPlay offers video and screen mirroring, not only audio.
    #[zbus(property, name = "AirPlayVideo")]
    fn airplay_video(&self) -> zbus::Result<bool>;
    #[zbus(property, name = "AirPlayVideo")]
    fn set_airplay_video(&self, value: bool) -> zbus::Result<()>;

    /// Senders wait for Accept (a notification) before they cast.
    #[zbus(property)]
    fn confirm_incoming(&self) -> zbus::Result<bool>;
    #[zbus(property)]
    fn set_confirm_incoming(&self, value: bool) -> zbus::Result<()>;

    /// True-black receiver screen, for OLED panels.
    #[zbus(property)]
    fn amoled(&self) -> zbus::Result<bool>;
    #[zbus(property)]
    fn set_amoled(&self, value: bool) -> zbus::Result<()>;

    /// Miracast takes the Wi-Fi radio off its network while a group
    /// runs, for drivers that cannot keep both.
    #[zbus(property)]
    fn miracast_release_wifi(&self) -> zbus::Result<bool>;
    #[zbus(property)]
    fn set_miracast_release_wifi(&self, value: bool) -> zbus::Result<()>;

    /// Media ports receivers listen on, `(0, 0)` for any.
    #[zbus(property)]
    fn port_range(&self) -> zbus::Result<(u16, u16)>;
    #[zbus(property)]
    fn set_port_range(&self, value: (u16, u16)) -> zbus::Result<()>;

    /// Offer Cast Streaming (RTP mirror) to Chromecasts that support it; off sends every cast over HLS.
    #[zbus(property)]
    fn cast_streaming(&self) -> zbus::Result<bool>;
    #[zbus(property)]
    fn set_cast_streaming(&self, value: bool) -> zbus::Result<()>;

    /// H.264 encoders to try, in order, comma separated; empty picks one automatically.
    #[zbus(property)]
    fn video_encode_order(&self) -> zbus::Result<String>;
    #[zbus(property)]
    fn set_video_encode_order(&self, value: &str) -> zbus::Result<()>;

    /// H.265 encoders to try, in order; empty picks one automatically.
    #[zbus(property)]
    fn h265_encode_order(&self) -> zbus::Result<String>;
    #[zbus(property)]
    fn set_h265_encode_order(&self, value: &str) -> zbus::Result<()>;

    /// Opus encoders to try, in order; empty picks one automatically.
    #[zbus(property)]
    fn opus_encode_order(&self) -> zbus::Result<String>;
    #[zbus(property)]
    fn set_opus_encode_order(&self, value: &str) -> zbus::Result<()>;

    /// Monitor a cast captures by default, by name; empty is the primary one.
    #[zbus(property)]
    fn capture_monitor(&self) -> zbus::Result<String>;
    #[zbus(property)]
    fn set_capture_monitor(&self, value: &str) -> zbus::Result<()>;

    /// Send the system sound with the screen.
    #[zbus(property)]
    fn capture_audio(&self) -> zbus::Result<bool>;
    #[zbus(property)]
    fn set_capture_audio(&self, value: bool) -> zbus::Result<()>;

    /// What a cast captures when nothing else says: `screen` or `window`.
    #[zbus(property)]
    fn capture_source(&self) -> zbus::Result<String>;
    #[zbus(property)]
    fn set_capture_source(&self, value: &str) -> zbus::Result<()>;

    /// H.264 decoders to try, in order; empty picks one automatically.
    #[zbus(property)]
    fn h264_decode_order(&self) -> zbus::Result<String>;
    #[zbus(property)]
    fn set_h264_decode_order(&self, value: &str) -> zbus::Result<()>;

    /// H.265 decoders to try, in order; empty picks one automatically.
    #[zbus(property)]
    fn h265_decode_order(&self) -> zbus::Result<String>;
    #[zbus(property)]
    fn set_h265_decode_order(&self, value: &str) -> zbus::Result<()>;

    /// AAC decoders to try, in order; empty picks one automatically.
    #[zbus(property)]
    fn aac_decoder(&self) -> zbus::Result<String>;
    #[zbus(property)]
    fn set_aac_decoder(&self, value: &str) -> zbus::Result<()>;

    /// Remember the codec backend that worked for a stream and try it first next time.
    #[zbus(property)]
    fn codec_selection_cache(&self) -> zbus::Result<bool>;
    #[zbus(property)]
    fn set_codec_selection_cache(&self, value: bool) -> zbus::Result<()>;

    /// GPU that decodes and draws, in the `--gpu` grammar; empty picks one automatically. Applies from the next start.
    #[zbus(property)]
    fn gpu(&self) -> zbus::Result<String>;
    #[zbus(property)]
    fn set_gpu(&self, value: &str) -> zbus::Result<()>;

    /// Monitor the reception screen and the casts open on, by name; empty is the primary one.
    #[zbus(property)]
    fn reception_monitor(&self) -> zbus::Result<String>;
    #[zbus(property)]
    fn set_reception_monitor(&self, value: &str) -> zbus::Result<()>;

    /// Show the reception screen full screen from the start, not only when a cast arrives.
    #[zbus(property)]
    fn reception_open_at_start(&self) -> zbus::Result<bool>;
    #[zbus(property)]
    fn set_reception_open_at_start(&self, value: bool) -> zbus::Result<()>;

    /// What the reception screen shows while no one casts: `gallery` or `clock`.
    #[zbus(property)]
    fn reception_waiting(&self) -> zbus::Result<String>;
    #[zbus(property)]
    fn set_reception_waiting(&self, value: &str) -> zbus::Result<()>;

    /// Seconds each gallery picture stays: 10, 30, 60 or 300.
    #[zbus(property)]
    fn reception_interval(&self) -> zbus::Result<u32>;
    #[zbus(property)]
    fn set_reception_interval(&self, value: u32) -> zbus::Result<()>;

    /// Show the gallery in random order.
    #[zbus(property)]
    fn reception_shuffle(&self) -> zbus::Result<bool>;
    #[zbus(property)]
    fn set_reception_shuffle(&self, value: bool) -> zbus::Result<()>;

    /// Play the sound of gallery videos.
    #[zbus(property)]
    fn reception_video_sound(&self) -> zbus::Result<bool>;
    #[zbus(property)]
    fn set_reception_video_sound(&self, value: bool) -> zbus::Result<()>;

    /// MiB downloaded gallery pictures may take: 512, 1024, 2048, 5120, or 0 for no limit.
    #[zbus(property)]
    fn gallery_cache_size(&self) -> zbus::Result<u32>;
    #[zbus(property)]
    fn set_gallery_cache_size(&self, value: u32) -> zbus::Result<()>;

    /// Days an unused gallery download stays: 7, 30, 90, or 0 for ever.
    #[zbus(property)]
    fn gallery_cache_days(&self) -> zbus::Result<u32>;
    #[zbus(property)]
    fn set_gallery_cache_days(&self, value: u32) -> zbus::Result<()>;

    /// Gallery sources of the reception screen, as JSON.
    #[zbus(property)]
    fn gallery_sources(&self) -> zbus::Result<String>;
    #[zbus(property)]
    fn set_gallery_sources(&self, value: &str) -> zbus::Result<()>;

    /// What the gallery shows over the photos, as JSON.
    #[zbus(property)]
    fn gallery_layout(&self) -> zbus::Result<String>;
    #[zbus(property)]
    fn set_gallery_layout(&self, value: &str) -> zbus::Result<()>;

    /// What the clock screen shows, as JSON.
    #[zbus(property)]
    fn clock_layout(&self) -> zbus::Result<String>;
    #[zbus(property)]
    fn set_clock_layout(&self, value: &str) -> zbus::Result<()>;

    /// `off`, `advertising` or `receiving` (see [`state`]).
    #[zbus(property)]
    fn state(&self) -> zbus::Result<String>;

    /// Senders casting now.
    #[zbus(property)]
    fn sessions(&self) -> zbus::Result<Vec<SessionDto>>;

    /// Senders waiting for Accept or Reject.
    #[zbus(property)]
    fn pending(&self) -> zbus::Result<Vec<IncomingDto>>;

    /// A sender asks to cast; answer with `Accept` or `Reject`.
    #[zbus(signal)]
    fn incoming_request(&self, request: IncomingDto) -> zbus::Result<()>;

    /// A PIN the sender must type, shown on this host too.
    #[zbus(signal)]
    fn pin_shown(&self, id: String, pin: String) -> zbus::Result<()>;

    /// The PIN of `id` is no longer needed.
    #[zbus(signal)]
    fn pin_cleared(&self, id: String) -> zbus::Result<()>;

    #[zbus(signal)]
    fn session_started(&self, session: SessionDto) -> zbus::Result<()>;

    #[zbus(signal)]
    fn session_ended(&self, id: String) -> zbus::Result<()>;
}
