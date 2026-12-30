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
