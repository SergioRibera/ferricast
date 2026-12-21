//! Miracast (Wi-Fi Display) sender + receiver.
//!
//! Three layers:
//!
//! - [`parameters`], [`rtsp`], [`ts`], [`rtp`], [`ie`] — pure protocol
//!   primitives, no I/O. The wire-level reference for every byte that
//!   goes on the air lives in these modules' tests.
//! - [`transport`] — platform-specific bring-up for the control and
//!   media sockets. [`transport::mice`] (MS-MICE over mDNS + TCP:7250)
//!   is portable; [`transport::linux_p2p`] drives wpa_supplicant via
//!   D-Bus; [`transport::windows_p2p`] drives Wi-Fi Direct through
//!   WinRT's `Windows.Devices.WiFiDirect`.
//! - [`handler`] (sender) and [`receiver`] (sink) — the ferricast-core
//!   trait impls that wire everything into [`StreamManager`].
//!
//! The split lets the pure stack be exercised in loopback tests without
//! any radio hardware and lets macOS participate at all — Apple exposes
//! no Wi-Fi Direct API, so the MICE path is the only option there.
//!
//! [`StreamManager`]: ferricast_core

pub mod discovery;
pub mod error;
pub mod handler;
pub mod ie;
pub mod parameters;
pub mod receiver;
pub mod rtcp;
pub mod rtp;
pub mod rtsp;
pub(crate) mod self_filter;
pub mod session;
pub mod transport;
pub mod ts;

pub use discovery::MiracastDiscovery;
pub use error::WfdError;
pub use handler::MiracastHandler;
pub use receiver::{MiracastReceiver, MiracastReceiverAdvertiser, MiracastReceiverControl};
pub use session::MiracastSession;

#[cfg(target_os = "linux")]
pub use transport::linux_p2p::{SUPPLICANT_GROUP, StationLink, SupplicantAccess};
#[cfg(any(target_os = "linux", target_os = "windows"))]
pub use transport::p2p::PairingMode;

/// This machine's name, as shown to the user of the device at the
/// other end.
pub(crate) fn host_name() -> String {
    ["HOSTNAME", "COMPUTERNAME"]
        .into_iter()
        .find_map(|var| std::env::var(var).ok())
        .or_else(|| std::fs::read_to_string("/etc/hostname").ok())
        .map(|name| name.trim().to_owned())
        .filter(|name| !name.is_empty())
        .unwrap_or_else(|| "ferricast".to_owned())
}
