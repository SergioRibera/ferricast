//! What the Wi-Fi Direct backends have in common: how a peer in range
//! is described, how the two ends pair, and the parts of reading a
//! peer that do not depend on who drives the radio.

use std::net::Ipv4Addr;

use super::mice::WFD_RTSP_PORT;
use crate::ie::{DeviceInformation, DeviceRole, WFD_OUI_TYPE, WIFI_ALLIANCE_OUI, WfdIe};

/// Metadata key of a device found over Wi-Fi Direct: the id its
/// backend connects to it by. A device without it is reached over the
/// network.
pub const PEER_ID_KEY: &str = "p2p_peer";

/// Which end of a Miracast session a client is.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum LocalRole {
    Source,
    Sink,
}

impl LocalRole {
    /// The role one radio advertises for all the clients on it.
    #[must_use]
    pub const fn advertised(sources: usize, sinks: usize) -> Option<DeviceRole> {
        match (sources, sinks) {
            (0, 0) => None,
            (_, 0) => Some(DeviceRole::Source),
            (0, _) => Some(DeviceRole::PrimarySink),
            _ => Some(DeviceRole::DualRole),
        }
    }
}

/// A peer discovered over Wi-Fi Direct.
#[derive(Debug, Clone)]
pub struct DiscoveredPeer {
    /// What the backend knows the peer by: a supplicant `Peer` object
    /// path, unique per session, or a WinRT device id.
    pub id: String,
    /// Human-readable device name (what the user sees in the picker).
    pub name: String,
    /// Peer's MAC — stable across sessions, so used as a durable id.
    /// `None` when the backend does not tell.
    pub address: Option<[u8; 6]>,
    /// Parsed WFD Information Element; `None` for a plain P2P peer
    /// that happens to be in range (not a Miracast device).
    pub wfd: Option<WfdIe>,
}

impl DiscoveredPeer {
    fn device_information(&self) -> Option<DeviceInformation> {
        self.wfd.as_ref().and_then(|wfd| wfd.device_information)
    }

    /// Whether the peer advertises itself as a Miracast sink, source,
    /// or dual-role device.
    #[must_use]
    pub fn is_miracast(&self) -> bool {
        self.device_information().is_some()
    }

    /// Whether we (a source) should offer to cast to it.
    #[must_use]
    pub fn is_sink(&self) -> bool {
        self.device_information()
            .is_some_and(|info| info.role.receives())
    }

    /// Where the peer, as a source, takes the RTSP connection.
    #[must_use]
    pub fn control_port(&self) -> u16 {
        self.device_information()
            .map(|info| info.session_mgmt_port)
            .filter(|port| *port != 0)
            .unwrap_or(WFD_RTSP_PORT)
    }

    /// The MAC a WinRT association endpoint id ends in
    /// (`WiFiDirect#7a:11:22:33:44:55`), when it does.
    #[must_use]
    pub fn address_in(id: &str) -> Option<[u8; 6]> {
        let (_, tail) = id.rsplit_once('#')?;
        let mut address = [0u8; 6];
        let mut octets = tail.split(':');
        for byte in &mut address {
            let octet = octets.next()?;
            if octet.len() != 2 {
                return None;
            }
            *byte = u8::from_str_radix(octet, 16).ok()?;
        }
        octets.next().is_none().then_some(address)
    }
}

/// What a running discovery reports.
#[derive(Debug, Clone)]
pub enum PeerEvent {
    Found(DiscoveredPeer),
    /// The peer with this id is out of range.
    Lost(String),
}

/// How the peer authenticates with the sink during WPS provisioning.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub enum PairingMode {
    /// Push-Button Config. Peer sees the sink in its picker and
    /// taps "Connect"; sink auto-accepts, no PIN. Default — matches
    /// how most phones/TVs ship out of the box.
    #[default]
    PushButton,
    /// Sink *displays* a fixed 4- or 8-digit PIN; the peer types it.
    /// Classic "TV Miracast" flow.
    DisplayPin(String),
    /// Sink *prompts the user* for a PIN the peer displays. Rare in
    /// consumer flows; useful when the sink is a device without a
    /// screen but has a keypad.
    EnterPin(String),
}

/// A vendor-specific information element the way an OS hands it over:
/// already split into who defined it and what it carries.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct VendorElement {
    pub oui: Vec<u8>,
    pub oui_type: u8,
    pub value: Vec<u8>,
}

impl VendorElement {
    /// The element that makes peers list this host as a Miracast
    /// device of `role`, free for a session.
    #[must_use]
    pub fn advertising(role: DeviceRole) -> Self {
        Self {
            oui: WIFI_ALLIANCE_OUI.to_vec(),
            oui_type: WFD_OUI_TYPE,
            value: WfdIe::new(DeviceInformation::available(role))
                .to_subelements()
                .to_vec(),
        }
    }

    fn is_wfd(&self) -> bool {
        self.oui == WIFI_ALLIANCE_OUI && self.oui_type == WFD_OUI_TYPE
    }

    /// What a peer says about itself as a Miracast device, out of all
    /// the elements it sent. `None` when it is not one.
    #[must_use]
    pub fn wfd(elements: &[Self]) -> Option<WfdIe> {
        // Subelements too long for one element continue in the next.
        let subelements: Vec<u8> = elements
            .iter()
            .filter(|element| element.is_wfd())
            .flat_map(|element| element.value.iter().copied())
            .collect();
        if subelements.is_empty() {
            return None;
        }
        WfdIe::parse(&subelements)
            .ok()
            .filter(|ie| ie.device_information.is_some())
    }
}

/// The two ends of the IP link over a Wi-Fi Direct connection.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct LinkAddresses {
    pub local: Ipv4Addr,
    pub peer: Ipv4Addr,
}

impl LinkAddresses {
    /// The first pair of (local, remote) host names that is an IPv4
    /// link between two hosts. A connection lists its IPv6 link-local
    /// pair as well, which RTSP over Miracast does not use.
    #[must_use]
    pub fn from_host_names<L, R>(pairs: impl IntoIterator<Item = (L, R)>) -> Option<Self>
    where
        L: AsRef<str>,
        R: AsRef<str>,
    {
        pairs.into_iter().find_map(|(local, peer)| {
            let local = Self::host(local.as_ref())?;
            let peer = Self::host(peer.as_ref())?;
            (local != peer).then_some(Self { local, peer })
        })
    }

    fn host(name: &str) -> Option<Ipv4Addr> {
        name.trim().parse::<Ipv4Addr>().ok().filter(|addr| {
            !(addr.is_unspecified()
                || addr.is_loopback()
                || addr.is_broadcast()
                || addr.is_multicast())
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn peer(wfd: Option<WfdIe>) -> DiscoveredPeer {
        DiscoveredPeer {
            id: "WiFiDirect#7a:11:22:33:44:55".to_owned(),
            name: "Living room".to_owned(),
            address: None,
            wfd,
        }
    }

    #[test]
    fn one_radio_advertises_everything_its_clients_are() {
        assert_eq!(LocalRole::advertised(0, 0), None);
        assert_eq!(LocalRole::advertised(2, 0), Some(DeviceRole::Source));
        assert_eq!(LocalRole::advertised(0, 1), Some(DeviceRole::PrimarySink));
        assert_eq!(LocalRole::advertised(1, 1), Some(DeviceRole::DualRole));
    }

    #[test]
    fn the_advertised_element_reads_back_as_the_role() {
        let element = VendorElement::advertising(DeviceRole::PrimarySink);
        assert_eq!(element.oui, [0x50, 0x6F, 0x9A]);
        assert_eq!(element.oui_type, 0x0A);

        let ie = VendorElement::wfd(&[element]).expect("our own element is a WFD one");
        let info = ie.device_information.expect("it describes the device");
        assert_eq!(info.role, DeviceRole::PrimarySink);
        assert_eq!(info.session_mgmt_port, WFD_RTSP_PORT);
    }

    #[test]
    fn only_the_wifi_display_element_is_read() {
        let p2p = VendorElement {
            oui: WIFI_ALLIANCE_OUI.to_vec(),
            oui_type: 0x09,
            value: vec![0x02, 0x02, 0x00, 0x25, 0x00],
        };
        let other_vendor = VendorElement {
            oui: vec![0x00, 0x50, 0xF2],
            oui_type: WFD_OUI_TYPE,
            value: vec![0xFF; 9],
        };
        assert_eq!(
            VendorElement::wfd(&[p2p.clone(), other_vendor.clone()]),
            None
        );

        let ours = VendorElement::advertising(DeviceRole::Source);
        let ie = VendorElement::wfd(&[p2p, ours, other_vendor]).expect("the WFD element is there");
        assert_eq!(
            ie.device_information.map(|info| info.role),
            Some(DeviceRole::Source)
        );
    }

    #[test]
    fn subelements_split_over_two_elements_are_joined() {
        let whole = VendorElement::advertising(DeviceRole::DualRole);
        let (head, tail) = whole.value.split_at(4);
        let part = |value: &[u8]| VendorElement {
            value: value.to_vec(),
            ..whole.clone()
        };
        assert_eq!(
            VendorElement::wfd(&[part(head), part(tail)]),
            VendorElement::wfd(std::slice::from_ref(&whole))
        );
    }

    #[test]
    fn a_truncated_element_is_not_a_miracast_device() {
        let mut element = VendorElement::advertising(DeviceRole::PrimarySink);
        element.value.truncate(5);
        assert_eq!(VendorElement::wfd(&[element]), None);
    }

    #[test]
    fn a_peer_is_a_sink_when_its_element_says_it_receives() {
        let role = |role| VendorElement::wfd(&[VendorElement::advertising(role)]);
        assert!(peer(role(DeviceRole::PrimarySink)).is_sink());
        assert!(peer(role(DeviceRole::DualRole)).is_sink());
        assert!(!peer(role(DeviceRole::Source)).is_sink());
        assert!(peer(role(DeviceRole::Source)).is_miracast());
        assert!(!peer(None).is_miracast());
    }

    #[test]
    fn a_source_is_dialled_on_the_port_it_advertised() {
        let mut info = DeviceInformation::available(DeviceRole::Source);
        info.session_mgmt_port = 7300;
        assert_eq!(peer(Some(WfdIe::new(info))).control_port(), 7300);

        // Port zero is "not set", and so is having no element at all.
        info.session_mgmt_port = 0;
        assert_eq!(peer(Some(WfdIe::new(info))).control_port(), WFD_RTSP_PORT);
        assert_eq!(peer(None).control_port(), WFD_RTSP_PORT);
    }

    #[test]
    fn the_mac_is_read_off_the_end_of_an_endpoint_id() {
        assert_eq!(
            DiscoveredPeer::address_in("WiFiDirect#7a:11:22:33:44:55"),
            Some([0x7A, 0x11, 0x22, 0x33, 0x44, 0x55])
        );
        assert_eq!(
            DiscoveredPeer::address_in("WiFiDirect#7A:11:22:33:44:FF"),
            Some([0x7A, 0x11, 0x22, 0x33, 0x44, 0xFF])
        );
        assert_eq!(DiscoveredPeer::address_in("7a:11:22:33:44:55"), None);
        assert_eq!(
            DiscoveredPeer::address_in("WiFiDirect#7a:11:22:33:44"),
            None
        );
        assert_eq!(
            DiscoveredPeer::address_in("WiFiDirect#7a:11:22:33:44:55:66"),
            None
        );
        assert_eq!(
            DiscoveredPeer::address_in("WiFiDirect#7a:11:22:33:44:5"),
            None
        );
        assert_eq!(
            DiscoveredPeer::address_in("WiFiDirect#zz:11:22:33:44:55"),
            None
        );
    }

    #[test]
    fn the_link_is_the_first_ipv4_pair() {
        let link = LinkAddresses::from_host_names([
            (
                "fe80::1c2b:3aff:fe4d:5e6f%12",
                "fe80::9a8b:7cff:fe6d:5e4f%12",
            ),
            ("192.168.137.1", "192.168.137.52"),
            ("192.168.137.1", "192.168.137.99"),
        ]);
        assert_eq!(
            link,
            Some(LinkAddresses {
                local: Ipv4Addr::new(192, 168, 137, 1),
                peer: Ipv4Addr::new(192, 168, 137, 52),
            })
        );
    }

    #[test]
    fn host_names_that_are_no_link_are_passed_over() {
        let none: [(&str, &str); 0] = [];
        assert_eq!(LinkAddresses::from_host_names(none), None);
        assert_eq!(
            LinkAddresses::from_host_names([("DESKTOP-1", "192.168.137.52")]),
            None
        );
        assert_eq!(
            LinkAddresses::from_host_names([("0.0.0.0", "192.168.137.52")]),
            None
        );
        assert_eq!(
            LinkAddresses::from_host_names([("192.168.137.1", "127.0.0.1")]),
            None
        );
        assert_eq!(
            LinkAddresses::from_host_names([("192.168.137.1", "192.168.137.1")]),
            None
        );
        assert_eq!(
            LinkAddresses::from_host_names([(" 192.168.137.1 ", "192.168.137.52")]),
            Some(LinkAddresses {
                local: Ipv4Addr::new(192, 168, 137, 1),
                peer: Ipv4Addr::new(192, 168, 137, 52),
            })
        );
    }
}
