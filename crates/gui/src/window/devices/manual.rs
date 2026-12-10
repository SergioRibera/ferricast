//! Devices added by host name or IP: parsing what the user typed,
//! finding which protocol answers there, and handing the manager a
//! [`Device`] the protocol sessions can connect to.

use std::collections::HashMap;
use std::net::{IpAddr, SocketAddr};
use std::time::Duration;

use ferricast::device::{AirplayConfig, Features, Flags};
use ferricast::{Codec, Device, DeviceAddresses, DeviceCapabilities, H264Profile};
use tokio::net::TcpStream;
use tokio::task::JoinSet;

use crate::library::{ManualDevice, ManualProtocol};
use crate::services::SharedManager;

/// How long one port gets to accept a TCP connection while probing.
const PROBE_TIMEOUT: Duration = Duration::from_millis(1500);

/// Cast TLS port; ferricast receivers answer the Chromecast protocol on it.
const CHROMECAST_PORT: u16 = 8009;
const AIRPLAY_PORT: u16 = 7000;
/// MICE signalling port a Miracast sink listens on. The sink connects
/// back to the source's RTSP port (7236), so 7236 is never open on it.
const MIRACAST_PORT: u16 = 7250;

/// What is wrong with an entry, shown inline under its field.
#[derive(Debug, Clone, PartialEq, Eq, thiserror::Error)]
pub enum EntryError {
    #[error("Enter a host name or IP address.")]
    EmptyHost,
    #[error("“{0}” is not a host name or IP address.")]
    InvalidHost(String),
    #[error("Port must be a number from 1 to 65535.")]
    InvalidPort,
    #[error("The port is given twice ({0} and {1}).")]
    PortTwice(u16, u16),
}

/// Why a manual entry could not be reached.
#[derive(Debug, thiserror::Error)]
pub enum ResolveError {
    #[error("cannot resolve {host}: {source}")]
    Lookup {
        host: String,
        #[source]
        source: std::io::Error,
    },
    #[error("{host} has no address")]
    NoAddress { host: String },
    #[error("nothing answers on {host}")]
    NoAnswer { host: String },
    #[error("{0}")]
    Manager(#[from] ferricast::FerricastError),
}

/// A validated entry: host and the port pinned by hand, if any.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Entry {
    pub host: String,
    pub port: Option<u16>,
}

impl Entry {
    /// Parse the host field (`tv.lan`, `10.0.0.4`, `10.0.0.4:7000`,
    /// `[fe80::1]:8009`, `fe80::1`) and the optional port field.
    ///
    /// # Errors
    /// An empty or malformed host, a port outside `1..=65535`, or two
    /// different ports.
    pub fn parse(host: &str, port: &str) -> Result<Self, EntryError> {
        let host = host.trim();
        if host.is_empty() {
            return Err(EntryError::EmptyHost);
        }
        let (host, inline_port) = split_host_port(host)?;
        if !is_valid_host(host) {
            return Err(EntryError::InvalidHost(host.to_owned()));
        }
        let port = port.trim();
        let field_port = if port.is_empty() {
            None
        } else {
            Some(parse_port(port)?)
        };
        let port = match (inline_port, field_port) {
            (Some(a), Some(b)) if a != b => return Err(EntryError::PortTwice(a, b)),
            (a, b) => a.or(b),
        };
        Ok(Self {
            host: host.to_owned(),
            port,
        })
    }
}

fn parse_port(raw: &str) -> Result<u16, EntryError> {
    raw.parse::<u16>()
        .ok()
        .filter(|p| *p != 0)
        .ok_or(EntryError::InvalidPort)
}

/// Split a trailing `:port` off, leaving bare IPv6 addresses whole.
fn split_host_port(raw: &str) -> Result<(&str, Option<u16>), EntryError> {
    if let Some(rest) = raw.strip_prefix('[') {
        let (addr, tail) = rest
            .split_once(']')
            .ok_or_else(|| EntryError::InvalidHost(raw.to_owned()))?;
        return match tail.strip_prefix(':') {
            Some(port) => Ok((addr, Some(parse_port(port)?))),
            None if tail.is_empty() => Ok((addr, None)),
            None => Err(EntryError::InvalidHost(raw.to_owned())),
        };
    }
    if raw.parse::<IpAddr>().is_ok() {
        return Ok((raw, None));
    }
    match raw.rsplit_once(':') {
        Some((host, port)) => Ok((host, Some(parse_port(port)?))),
        None => Ok((raw, None)),
    }
}

fn is_valid_host(host: &str) -> bool {
    if host.parse::<IpAddr>().is_ok() {
        return true;
    }
    let name = host.strip_suffix('.').unwrap_or(host);
    !name.is_empty()
        && name.len() <= 253
        && name.split('.').all(|label| {
            !label.is_empty()
                && label.len() <= 63
                && !label.starts_with('-')
                && !label.ends_with('-')
                && label
                    .chars()
                    .all(|c| c.is_ascii_alphanumeric() || c == '-' || c == '_')
        })
}

/// Default port of a protocol; `Auto` has none of its own.
#[must_use]
pub const fn default_port(protocol: ManualProtocol) -> Option<u16> {
    match protocol {
        ManualProtocol::Auto => None,
        ManualProtocol::Chromecast | ManualProtocol::Ferricast => Some(CHROMECAST_PORT),
        ManualProtocol::AirPlay => Some(AIRPLAY_PORT),
        ManualProtocol::Miracast => Some(MIRACAST_PORT),
    }
}

/// The protocol/port pairs to try, most preferred first.
#[must_use]
pub fn candidates(protocol: ManualProtocol, pinned: Option<u16>) -> Vec<(ManualProtocol, u16)> {
    const AUTO: [ManualProtocol; 3] = [
        ManualProtocol::Chromecast,
        ManualProtocol::AirPlay,
        ManualProtocol::Miracast,
    ];
    match (protocol, pinned) {
        (ManualProtocol::Auto, None) => AUTO
            .into_iter()
            .filter_map(|p| Some((p, default_port(p)?)))
            .collect(),
        // A pinned port says nothing about the protocol unless it is a
        // well-known one; Chromecast is the most common receiver.
        (ManualProtocol::Auto, Some(port)) => {
            let protocol = AUTO
                .into_iter()
                .find(|p| default_port(*p) == Some(port))
                .unwrap_or(ManualProtocol::Chromecast);
            vec![(protocol, port)]
        }
        (protocol, pinned) => pinned
            .or(default_port(protocol))
            .map(|port| vec![(protocol, port)])
            .unwrap_or_default(),
    }
}

/// Connect to every candidate on every address at once and keep the
/// most preferred candidate that accepted, on its most preferred
/// address.
pub async fn probe(
    ips: &[IpAddr],
    candidates: &[(ManualProtocol, u16)],
    timeout: Duration,
) -> Option<(ManualProtocol, SocketAddr)> {
    let mut tasks = JoinSet::new();
    for (rank, (protocol, port)) in candidates.iter().copied().enumerate() {
        for (ip_rank, ip) in ips.iter().copied().enumerate() {
            let addr = SocketAddr::new(ip, port);
            tasks.spawn(async move {
                let open = tokio::time::timeout(timeout, TcpStream::connect(addr))
                    .await
                    .is_ok_and(|r| r.is_ok());
                open.then_some(((rank, ip_rank), protocol, addr))
            });
        }
    }
    let mut best: Option<((usize, usize), ManualProtocol, SocketAddr)> = None;
    while let Some(joined) = tasks.join_next().await {
        if let Ok(Some(hit)) = joined
            && best.as_ref().is_none_or(|b| hit.0 < b.0)
        {
            best = Some(hit);
        }
    }
    best.map(|(_, protocol, addr)| (protocol, addr))
}

/// Look `entry` up, find what answers and build its [`Device`].
///
/// # Errors
/// The host does not resolve or nothing answers on the candidate ports.
pub async fn resolve(entry: &ManualDevice) -> Result<Device, ResolveError> {
    let ips = lookup(&entry.host).await?;
    let candidates = candidates(entry.protocol, entry.port);
    let (protocol, addr) = probe(&ips, &candidates, PROBE_TIMEOUT)
        .await
        .ok_or_else(|| ResolveError::NoAnswer {
            host: entry.host.clone(),
        })?;
    Ok(build_device(entry, protocol, addr))
}

async fn lookup(host: &str) -> Result<Vec<IpAddr>, ResolveError> {
    let mut ips: Vec<IpAddr> = tokio::net::lookup_host((host, 0))
        .await
        .map_err(|source| ResolveError::Lookup {
            host: host.to_owned(),
            source,
        })?
        .map(|a| a.ip())
        .collect();
    ips.dedup();
    if ips.is_empty() {
        return Err(ResolveError::NoAddress {
            host: host.to_owned(),
        });
    }
    Ok(ips)
}

/// Resolve `entry` and add it to the manager, replacing a previous copy.
///
/// # Errors
/// See [`resolve`]; also when the manager has no handler for the protocol.
pub async fn connect(
    manager: &SharedManager,
    entry: &ManualDevice,
) -> Result<Device, ResolveError> {
    let device = resolve(entry).await?;
    manager.read().await.add_device(device.clone()).await?;
    Ok(device)
}

/// Add every saved entry back at start-up. Unreachable ones stay out
/// of the manager and show as offline until cast to again.
pub fn restore(manager: &SharedManager, entries: Vec<ManualDevice>) {
    for entry in entries {
        let manager = manager.clone();
        tokio::spawn(async move {
            if let Err(e) = connect(&manager, &entry).await {
                tracing::info!(host = %entry.host, %e, "manual device not reachable");
            }
        });
    }
}

/// The [`Device`] for an entry that answered as `protocol` on `addr`.
/// Without an advertisement, capabilities are the conservative floor
/// each protocol's discovery starts from.
#[must_use]
pub fn build_device(entry: &ManualDevice, protocol: ManualProtocol, addr: SocketAddr) -> Device {
    let floor = DeviceCapabilities {
        supports_audio: true,
        supports_video: true,
        supports_screen_mirror: true,
        max_width: Some(1920),
        max_height: Some(1080),
        max_fps: Some(30),
        supported_codecs: vec![Codec::H264],
        ..DeviceCapabilities::default()
    };
    let (protocol_id, capabilities, metadata) = match protocol {
        // Same floor as an unknown Chromecast model in discovery: Main
        // profile, 2.5 Mbps, silent audio track for old firmware.
        ManualProtocol::Auto | ManualProtocol::Chromecast | ManualProtocol::Ferricast => (
            "chromecast",
            DeviceCapabilities {
                max_bitrate_kbps: Some(2_500),
                max_audio_bitrate_kbps: Some(128),
                requires_audio: true,
                max_h264_profile: Some(H264Profile::Main),
                ..floor
            },
            HashMap::from([("fn".to_owned(), entry.host.clone())]),
        ),
        // Legacy pairing is what third-party receivers speak; the
        // session falls back to the address as the pairing id.
        ManualProtocol::AirPlay => (
            "airplay",
            DeviceCapabilities {
                airplay_config: Some(AirplayConfig {
                    features: Features::VIDEO_SUPPORTED
                        | Features::AUDIO_SUPPORTED
                        | Features::MIRRORING_SUPPORTED
                        | Features::SUPPORT_LEGACY_PAIRING,
                    flags: Flags::empty(),
                    pk: None,
                    device_id: None,
                }),
                ..floor
            },
            HashMap::new(),
        ),
        ManualProtocol::Miracast => (
            "miracast",
            DeviceCapabilities {
                supports_audio: false,
                supports_video: false,
                supports_screen_mirror: false,
                ..floor
            },
            HashMap::new(),
        ),
    };
    Device {
        id: entry.id,
        name: entry.host.clone(),
        protocol: protocol_id,
        protocol_icon: bytes::Bytes::new(),
        addresses: DeviceAddresses::from(addr),
        model: None,
        capabilities,
        metadata,
    }
}

#[cfg(test)]
mod tests {
    use std::net::Ipv4Addr;

    use tokio::net::TcpListener;
    use uuid::Uuid;

    use super::*;

    fn entry(host: &str, port: &str) -> Result<Entry, EntryError> {
        Entry::parse(host, port)
    }

    #[test]
    fn hosts_and_ports_parse() {
        let ok = |host: &str, port: Option<u16>| Entry {
            host: host.to_owned(),
            port,
        };
        assert_eq!(entry(" tv.lan ", ""), Ok(ok("tv.lan", None)));
        assert_eq!(entry("10.0.0.44", "7000"), Ok(ok("10.0.0.44", Some(7000))));
        assert_eq!(entry("10.0.0.44:7000", ""), Ok(ok("10.0.0.44", Some(7000))));
        assert_eq!(
            entry("10.0.0.44:7000", "7000"),
            Ok(ok("10.0.0.44", Some(7000)))
        );
        assert_eq!(entry("fe80::1", ""), Ok(ok("fe80::1", None)));
        assert_eq!(entry("[fe80::1]:8009", ""), Ok(ok("fe80::1", Some(8009))));
        assert_eq!(
            entry("work-projector.lan.", ""),
            Ok(ok("work-projector.lan.", None))
        );
    }

    #[test]
    fn bad_entries_say_why() {
        assert_eq!(entry("  ", ""), Err(EntryError::EmptyHost));
        assert_eq!(
            entry("tv lan", ""),
            Err(EntryError::InvalidHost("tv lan".into()))
        );
        assert_eq!(entry("-tv", ""), Err(EntryError::InvalidHost("-tv".into())));
        assert_eq!(
            entry("a..b", ""),
            Err(EntryError::InvalidHost("a..b".into()))
        );
        assert_eq!(entry("tv", "0"), Err(EntryError::InvalidPort));
        assert_eq!(entry("tv", "70000"), Err(EntryError::InvalidPort));
        assert_eq!(entry("tv:x", ""), Err(EntryError::InvalidPort));
        assert_eq!(
            entry("tv:7000", "8009"),
            Err(EntryError::PortTwice(7000, 8009))
        );
        assert!(matches!(
            entry("[fe80::1", ""),
            Err(EntryError::InvalidHost(_))
        ));
    }

    #[test]
    fn auto_tries_every_protocol_on_its_default_port() {
        assert_eq!(
            candidates(ManualProtocol::Auto, None),
            [
                (ManualProtocol::Chromecast, 8009),
                (ManualProtocol::AirPlay, 7000),
                (ManualProtocol::Miracast, 7250),
            ]
        );
        assert_eq!(
            candidates(ManualProtocol::Auto, Some(7000)),
            [(ManualProtocol::AirPlay, 7000)]
        );
        assert_eq!(
            candidates(ManualProtocol::Auto, Some(9000)),
            [(ManualProtocol::Chromecast, 9000)]
        );
        assert_eq!(
            candidates(ManualProtocol::Ferricast, None),
            [(ManualProtocol::Ferricast, 8009)]
        );
        assert_eq!(
            candidates(ManualProtocol::AirPlay, Some(7100)),
            [(ManualProtocol::AirPlay, 7100)]
        );
    }

    async fn closed_port() -> u16 {
        let listener = TcpListener::bind((Ipv4Addr::LOCALHOST, 0)).await.unwrap();
        listener.local_addr().unwrap().port()
    }

    #[tokio::test]
    async fn probe_picks_the_most_preferred_open_port() {
        let open = TcpListener::bind((Ipv4Addr::LOCALHOST, 0)).await.unwrap();
        let open_port = open.local_addr().unwrap().port();
        let also_open = TcpListener::bind((Ipv4Addr::LOCALHOST, 0)).await.unwrap();
        let also_port = also_open.local_addr().unwrap().port();
        let closed = closed_port().await;
        let ips = [IpAddr::V4(Ipv4Addr::LOCALHOST)];
        let found = probe(
            &ips,
            &[
                (ManualProtocol::Chromecast, closed),
                (ManualProtocol::AirPlay, open_port),
                (ManualProtocol::Miracast, also_port),
            ],
            Duration::from_secs(2),
        )
        .await;
        assert_eq!(
            found,
            Some((
                ManualProtocol::AirPlay,
                SocketAddr::from((Ipv4Addr::LOCALHOST, open_port))
            ))
        );
        let none = probe(
            &ips,
            &[(ManualProtocol::Chromecast, closed)],
            Duration::from_secs(2),
        )
        .await;
        assert_eq!(none, None);
    }

    #[tokio::test]
    async fn resolve_builds_a_device_for_the_answering_protocol() {
        let open = TcpListener::bind((Ipv4Addr::LOCALHOST, 0)).await.unwrap();
        let port = open.local_addr().unwrap().port();
        let manual = ManualDevice {
            id: Uuid::new_v4(),
            host: "127.0.0.1".into(),
            protocol: ManualProtocol::AirPlay,
            port: Some(port),
            added: 0,
        };
        let device = resolve(&manual).await.unwrap();
        assert_eq!(device.id, manual.id);
        assert_eq!(device.protocol, "airplay");
        assert_eq!(device.name, "127.0.0.1");
        assert_eq!(device.addresses.primary().port(), port);
        assert!(device.capabilities.airplay_config.is_some());

        let ferricast = build_device(
            &manual,
            ManualProtocol::Ferricast,
            device.addresses.primary(),
        );
        assert_eq!(ferricast.protocol, "chromecast");
        let miracast = build_device(
            &manual,
            ManualProtocol::Miracast,
            device.addresses.primary(),
        );
        assert_eq!(miracast.protocol, "miracast");
    }
}
