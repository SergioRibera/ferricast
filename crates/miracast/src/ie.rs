//! Wi-Fi Display Information Element codec.
//!
//! Carried as a vendor-specific IE in P2P Probe Request/Response, Beacon,
//! GO Negotiation, Invitation, and Provision Discovery frames:
//!
//! ```text
//! 0xDD <len> 0x50 0x6F 0x9A 0x0A <subelements...>
//! ```
//!
//! OUI `50:6F:9A` = Wi-Fi Alliance, OUI type `0x0A` = Wi-Fi Display.
//! Each subelement is `<id:1> <len:2 BE> <payload>`.
//!
//! On Linux the subelement sequence is written to
//! `fi.w1.wpa_supplicant1`'s `WFDIEs: ay` property; `wpa_supplicant`
//! then puts it into the beacons, probes and negotiation frames it
//! generates, and exposes each peer's sequence as its `IEs` property.

use bytes::{BufMut, Bytes, BytesMut};
use thiserror::Error;

/// WFD IE vendor OUI: Wi-Fi Alliance.
pub const WIFI_ALLIANCE_OUI: [u8; 3] = [0x50, 0x6F, 0x9A];
/// OUI type for Wi-Fi Display.
pub const WFD_OUI_TYPE: u8 = 0x0A;
/// Element ID for vendor-specific IEs.
pub const VENDOR_SPECIFIC_ELEMENT_ID: u8 = 0xDD;

/// Bytes before the subelements of a whole IE: element id, length,
/// OUI and OUI type.
const IE_HEADER_BYTES: usize = 6;
/// Bytes before the payload of a subelement: id and length.
const SUBELEMENT_HEADER_BYTES: usize = 3;
const BSSID_BYTES: usize = 6;

/// Subelement identifiers of the Wi-Fi Display specification, table
/// "WFD subelement ID definitions".
#[repr(u8)]
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum SubelementId {
    DeviceInformation = 0,
    AssociatedBssid = 1,
    AudioFormats = 2,
    VideoFormats = 3,
    ThreeDVideoFormats = 4,
    ContentProtection = 5,
    CoupledSinkInformation = 6,
    ExtendedCapability = 7,
    LocalIpAddress = 8,
    SessionInformation = 9,
    AlternativeMacAddress = 10,
    R2DeviceInformation = 11,
}

#[derive(Debug, Error, PartialEq, Eq)]
pub enum IeError {
    #[error("truncated WFD IE (needed {needed} more bytes)")]
    Truncated { needed: usize },
    #[error(
        "wrong vendor OUI: got {got:02x?}, expected {:02x?}",
        WIFI_ALLIANCE_OUI
    )]
    WrongOui { got: [u8; 3] },
    #[error("wrong OUI type: got {got:02x}, expected {:02x}", WFD_OUI_TYPE)]
    WrongOuiType { got: u8 },
    #[error("device information subelement is {got} bytes, expected 6")]
    DeviceInformationLength { got: usize },
}

/// Device type in the two low bits of the Device Information bitmap.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
#[repr(u16)]
pub enum DeviceRole {
    Source = 0b00,
    PrimarySink = 0b01,
    SecondarySink = 0b10,
    /// Can act as source or as primary sink.
    DualRole = 0b11,
}

impl DeviceRole {
    const fn from_bits(bits: u16) -> Self {
        match bits & 0b11 {
            0b00 => Self::Source,
            0b01 => Self::PrimarySink,
            0b10 => Self::SecondarySink,
            _ => Self::DualRole,
        }
    }

    /// Whether a source can cast to a device of this type.
    #[must_use]
    pub const fn receives(self) -> bool {
        match self {
            Self::PrimarySink | Self::SecondarySink | Self::DualRole => true,
            Self::Source => false,
        }
    }

    /// Whether a device of this type can cast to a sink.
    #[must_use]
    pub const fn sends(self) -> bool {
        match self {
            Self::Source | Self::DualRole => true,
            Self::PrimarySink | Self::SecondarySink => false,
        }
    }
}

/// WFD Device Information subelement (id 0, 6 bytes of payload).
///
/// Bytes 0..1, bitmap (BE):
/// - bits 1:0 device type (see [`DeviceRole`])
/// - bit 2 coupled sink operation supported by a source
/// - bit 3 coupled sink operation supported by a sink
/// - bits 5:4 session availability (`01` = available)
/// - bit 6 WFD Service Discovery
/// - bit 7 preferred connectivity (0 = P2P, 1 = TDLS)
/// - bit 8 content protection (HDCP 2.x)
/// - bit 9 time synchronisation
/// - bit 10 primary sink without audio
/// - bit 11 source with audio only
///
/// Bytes 2..3 BE: session management control port (RTSP, usually 7236).
/// Bytes 4..5 BE: maximum average throughput in Mbps.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct DeviceInformation {
    pub role: DeviceRole,
    pub coupled_sink_source: bool,
    pub coupled_sink_sink: bool,
    pub session_available: bool,
    pub service_discovery: bool,
    pub prefers_tdls: bool,
    pub content_protection: bool,
    pub time_sync: bool,
    pub sink_without_audio: bool,
    pub audio_only_source: bool,
    pub session_mgmt_port: u16,
    pub max_throughput_mbps: u16,
}

impl DeviceInformation {
    const COUPLED_SINK_SOURCE: u16 = 1 << 2;
    const COUPLED_SINK_SINK: u16 = 1 << 3;
    const SESSION_AVAILABILITY: u16 = 0b11 << 4;
    const SESSION_AVAILABLE: u16 = 0b01 << 4;
    const SERVICE_DISCOVERY: u16 = 1 << 6;
    const PREFERS_TDLS: u16 = 1 << 7;
    const CONTENT_PROTECTION: u16 = 1 << 8;
    const TIME_SYNC: u16 = 1 << 9;
    const SINK_WITHOUT_AUDIO: u16 = 1 << 10;
    const AUDIO_ONLY_SOURCE: u16 = 1 << 11;

    /// A device of type `role` that is free to start a session, with
    /// no content protection, RTSP on 7236 and 50 Mbps.
    #[must_use]
    pub const fn available(role: DeviceRole) -> Self {
        Self {
            role,
            coupled_sink_source: false,
            coupled_sink_sink: false,
            session_available: true,
            service_discovery: false,
            prefers_tdls: false,
            content_protection: false,
            time_sync: false,
            sink_without_audio: false,
            audio_only_source: false,
            session_mgmt_port: 7236,
            max_throughput_mbps: 50,
        }
    }

    #[must_use]
    pub const fn to_bits(self) -> u16 {
        let flags = [
            (self.coupled_sink_source, Self::COUPLED_SINK_SOURCE),
            (self.coupled_sink_sink, Self::COUPLED_SINK_SINK),
            (self.session_available, Self::SESSION_AVAILABLE),
            (self.service_discovery, Self::SERVICE_DISCOVERY),
            (self.prefers_tdls, Self::PREFERS_TDLS),
            (self.content_protection, Self::CONTENT_PROTECTION),
            (self.time_sync, Self::TIME_SYNC),
            (self.sink_without_audio, Self::SINK_WITHOUT_AUDIO),
            (self.audio_only_source, Self::AUDIO_ONLY_SOURCE),
        ];
        let mut bits = self.role as u16;
        let mut index = 0;
        while index < flags.len() {
            if flags[index].0 {
                bits |= flags[index].1;
            }
            index += 1;
        }
        bits
    }

    fn from_payload(payload: &[u8]) -> Result<Self, IeError> {
        let &[bits_hi, bits_lo, port_hi, port_lo, rate_hi, rate_lo] = payload else {
            return Err(IeError::DeviceInformationLength { got: payload.len() });
        };
        let bits = u16::from_be_bytes([bits_hi, bits_lo]);
        Ok(Self {
            role: DeviceRole::from_bits(bits),
            coupled_sink_source: bits & Self::COUPLED_SINK_SOURCE != 0,
            coupled_sink_sink: bits & Self::COUPLED_SINK_SINK != 0,
            session_available: bits & Self::SESSION_AVAILABILITY == Self::SESSION_AVAILABLE,
            service_discovery: bits & Self::SERVICE_DISCOVERY != 0,
            prefers_tdls: bits & Self::PREFERS_TDLS != 0,
            content_protection: bits & Self::CONTENT_PROTECTION != 0,
            time_sync: bits & Self::TIME_SYNC != 0,
            sink_without_audio: bits & Self::SINK_WITHOUT_AUDIO != 0,
            audio_only_source: bits & Self::AUDIO_ONLY_SOURCE != 0,
            session_mgmt_port: u16::from_be_bytes([port_hi, port_lo]),
            max_throughput_mbps: u16::from_be_bytes([rate_hi, rate_lo]),
        })
    }

    fn write(self, out: &mut BytesMut) {
        out.put_u8(SubelementId::DeviceInformation as u8);
        out.put_u16(6);
        out.put_u16(self.to_bits());
        out.put_u16(self.session_mgmt_port);
        out.put_u16(self.max_throughput_mbps);
    }
}

/// The subelements of a WFD IE.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct WfdIe {
    pub device_information: Option<DeviceInformation>,
    pub associated_bssid: Option<[u8; 6]>,
    /// Subelements kept as they came, by id: the ones this type has
    /// no field for.
    pub other: Vec<(u8, Bytes)>,
}

impl WfdIe {
    #[must_use]
    pub fn new(device_information: DeviceInformation) -> Self {
        Self {
            device_information: Some(device_information),
            ..Self::default()
        }
    }

    /// Serialize the subelement sequence (no outer IE header).
    ///
    /// This is what gets written to `wpa_supplicant`'s `WFDIEs: ay`
    /// property; the supplicant wraps it in the vendor-specific IE
    /// header itself.
    #[must_use]
    pub fn to_subelements(&self) -> Bytes {
        let mut out = BytesMut::new();
        if let Some(info) = self.device_information {
            info.write(&mut out);
        }
        if let Some(bssid) = self.associated_bssid {
            out.put_u8(SubelementId::AssociatedBssid as u8);
            out.put_u16(6);
            out.put_slice(&bssid);
        }
        for (id, payload) in &self.other {
            // A payload that does not fit the length field cannot be
            // told apart from the subelements after it.
            let Ok(len) = u16::try_from(payload.len()) else {
                continue;
            };
            out.put_u8(*id);
            out.put_u16(len);
            out.put_slice(payload);
        }
        out.freeze()
    }

    /// Serialize the whole IE including the 0xDD header + OUI (what
    /// actually sits on the air inside a probe/beacon). `None` when
    /// the subelements do not fit one element.
    #[must_use]
    pub fn to_ie(&self) -> Option<Bytes> {
        let sub = self.to_subelements();
        let len = u8::try_from(WIFI_ALLIANCE_OUI.len() + 1 + sub.len()).ok()?;
        let mut out = BytesMut::with_capacity(IE_HEADER_BYTES + sub.len());
        out.put_u8(VENDOR_SPECIFIC_ELEMENT_ID);
        out.put_u8(len);
        out.put_slice(&WIFI_ALLIANCE_OUI);
        out.put_u8(WFD_OUI_TYPE);
        out.put_slice(&sub);
        Some(out.freeze())
    }

    /// Parse either a bare subelement sequence or a whole IE.
    ///
    /// # Errors
    ///
    /// When the bytes end inside a header or a payload, when the outer
    /// header is not the Wi-Fi Display one, or when the device
    /// information subelement has the wrong size.
    pub fn parse(bytes: &[u8]) -> Result<Self, IeError> {
        let mut rest = Self::strip_ie_header(bytes)?;
        let mut out = Self::default();
        while !rest.is_empty() {
            let Some((&[id, len_hi, len_lo], after_header)) =
                rest.split_first_chunk::<SUBELEMENT_HEADER_BYTES>()
            else {
                return Err(IeError::Truncated {
                    needed: SUBELEMENT_HEADER_BYTES - rest.len(),
                });
            };
            let len = usize::from(u16::from_be_bytes([len_hi, len_lo]));
            let Some((payload, after_payload)) = after_header.split_at_checked(len) else {
                return Err(IeError::Truncated {
                    needed: len - after_header.len(),
                });
            };
            rest = after_payload;
            if id == SubelementId::DeviceInformation as u8 {
                out.device_information = Some(DeviceInformation::from_payload(payload)?);
            } else if id == SubelementId::AssociatedBssid as u8
                && let Ok(bssid) = <[u8; BSSID_BYTES]>::try_from(payload)
            {
                out.associated_bssid = Some(bssid);
            } else {
                out.other.push((id, Bytes::copy_from_slice(payload)));
            }
        }
        Ok(out)
    }

    /// The subelements inside `bytes`, which start either with them or
    /// with the header of the IE that carries them. A bare sequence
    /// never starts with the vendor-specific element id: no subelement
    /// has that id.
    fn strip_ie_header(bytes: &[u8]) -> Result<&[u8], IeError> {
        if bytes.first() != Some(&VENDOR_SPECIFIC_ELEMENT_ID) {
            return Ok(bytes);
        }
        let Some((&[_, len, oui0, oui1, oui2, oui_type], body)) =
            bytes.split_first_chunk::<IE_HEADER_BYTES>()
        else {
            return Err(IeError::Truncated {
                needed: IE_HEADER_BYTES - bytes.len(),
            });
        };
        let oui = [oui0, oui1, oui2];
        if oui != WIFI_ALLIANCE_OUI {
            return Err(IeError::WrongOui { got: oui });
        }
        if oui_type != WFD_OUI_TYPE {
            return Err(IeError::WrongOuiType { got: oui_type });
        }
        // The length counts the OUI and its type, already consumed.
        let body_len = usize::from(len).saturating_sub(WIFI_ALLIANCE_OUI.len() + 1);
        body.get(..body_len).ok_or(IeError::Truncated {
            needed: body_len - body.len(),
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// The device information `wpa_supplicant`'s own tests set for a
    /// sink: `wfd_subelem_set 0 000600111c44012c`.
    const SUPPLICANT_SINK: [u8; 9] = [0x00, 0x00, 0x06, 0x00, 0x11, 0x1C, 0x44, 0x01, 0x2C];

    #[test]
    fn parses_the_reference_sink_subelement() {
        let ie = WfdIe::parse(&SUPPLICANT_SINK).expect("parse");
        let info = ie.device_information.expect("device information");
        assert_eq!(info.role, DeviceRole::PrimarySink);
        assert!(info.session_available);
        assert!(!info.service_discovery);
        assert!(!info.content_protection);
        assert_eq!(info.session_mgmt_port, 7236);
        assert_eq!(info.max_throughput_mbps, 300);
        assert_eq!(ie.to_subelements().as_ref(), SUPPLICANT_SINK);
    }

    #[test]
    fn writes_each_role_with_the_session_available() {
        let bits = |role| DeviceInformation::available(role).to_bits();
        assert_eq!(bits(DeviceRole::Source), 0x0010);
        assert_eq!(bits(DeviceRole::PrimarySink), 0x0011);
        assert_eq!(bits(DeviceRole::DualRole), 0x0013);
    }

    #[test]
    fn flags_sit_above_the_two_availability_bits() {
        // Content protection and service discovery, as a protected
        // sink advertises them: 0x0151.
        let info = DeviceInformation::from_payload(&[0x01, 0x51, 0x1C, 0x44, 0x00, 0x32])
            .expect("device information");
        assert!(info.content_protection);
        assert!(info.service_discovery);
        assert!(info.session_available);
        assert!(!info.prefers_tdls);
        assert_eq!(info.to_bits(), 0x0151);

        // `10` in the availability bits is reserved, not "available".
        let busy = DeviceInformation::from_payload(&[0x00, 0x21, 0x1C, 0x44, 0x00, 0x32])
            .expect("device information");
        assert!(!busy.session_available);
    }

    #[test]
    fn whole_ie_round_trips_and_keeps_unknown_subelements() {
        let mut ie = WfdIe::new(DeviceInformation::available(DeviceRole::Source));
        ie.associated_bssid = Some([1, 2, 3, 4, 5, 6]);
        ie.other.push((
            SubelementId::CoupledSinkInformation as u8,
            Bytes::from_static(&[0; 7]),
        ));
        ie.other.push((0x7F, Bytes::from_static(&[0xAB])));
        let bytes = ie.to_ie().expect("fits one element");
        assert_eq!(
            &bytes[..IE_HEADER_BYTES],
            [0xDD, 36, 0x50, 0x6F, 0x9A, 0x0A]
        );
        assert_eq!(WfdIe::parse(&bytes).expect("parse"), ie);
    }

    #[test]
    fn rejects_truncated_and_foreign_elements() {
        assert_eq!(
            WfdIe::parse(&SUPPLICANT_SINK[..7]),
            Err(IeError::Truncated { needed: 2 })
        );
        assert_eq!(
            WfdIe::parse(&[0x00, 0x00]),
            Err(IeError::Truncated { needed: 1 })
        );
        assert_eq!(
            WfdIe::parse(&[0x00, 0x00, 0x02, 0x00, 0x11]),
            Err(IeError::DeviceInformationLength { got: 2 })
        );
        // The P2P IE shares the OUI but not the type.
        assert_eq!(
            WfdIe::parse(&[0xDD, 0x04, 0x50, 0x6F, 0x9A, 0x09]),
            Err(IeError::WrongOuiType { got: 0x09 })
        );
    }
}
