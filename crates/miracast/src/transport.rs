//! Platform-specific transport bring-up for Miracast's control and
//! media sockets.
//!
//! The shared protocol stack ([`crate::rtsp`], [`crate::ts`],
//! [`crate::rtp`]) doesn't know how the peer became reachable — it
//! just wants a `TcpStream` for RTSP and the right UDP socket pair for
//! RTP. Each sub-module here produces exactly that:
//!
//! - [`mice`]: portable path over mDNS + TCP on the normal LAN
//!   ([MS-MICE]). Only option on macOS; used as Linux/Windows fallback.
//! - [`linux_p2p`] and [`dhcp`]: wpa_supplicant D-Bus driving Wi-Fi
//!   Direct, and the addresses on the group it forms. Only on
//!   Linux, only when the Wi-Fi adapter supports P2P-Device iftype and
//!   NetworkManager hasn't exclusively claimed the radio.
//! - [`windows_p2p`]: Wi-Fi Direct through WinRT
//!   (`Windows.Devices.WiFiDirect`), which also hands out the
//!   addresses. Only on Windows.
//! - [`p2p`]: what those two describe a peer and a pairing with.
//!
//! [MS-MICE]: https://learn.microsoft.com/en-us/openspecs/windows_protocols/ms-mice/

pub mod mice;
pub mod p2p;

#[cfg(target_os = "linux")]
pub mod dhcp;
#[cfg(target_os = "linux")]
pub mod linux_p2p;

#[cfg(target_os = "windows")]
pub mod windows_p2p;

use thiserror::Error;

#[derive(Debug, Error)]
pub enum TransportError {
    #[error("MICE signalling")]
    Mice(#[from] mice::MiceError),
    #[cfg(target_os = "linux")]
    #[error("wpa_supplicant D-Bus: {0}")]
    LinuxP2p(String),
    #[cfg(target_os = "linux")]
    #[error(
        "wpa_supplicant D-Bus: its policy keeps this user out (root only by default); \
         join the `{}` group the ferricast package lets in",
        linux_p2p::SUPPLICANT_GROUP
    )]
    SupplicantDenied,
    #[cfg(target_os = "windows")]
    #[error("Wi-Fi Direct: {0}")]
    WindowsP2p(#[from] windows_p2p::WindowsP2pError),
    #[error("I/O: {0}")]
    Io(#[from] std::io::Error),
    #[error("no transport available for this platform")]
    Unavailable,
}
