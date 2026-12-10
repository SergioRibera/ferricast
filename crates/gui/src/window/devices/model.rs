//! What each device row shows, derived from the shared state so the
//! three tabs list the same device the same way.

use std::cmp::Ordering;
use std::time::Instant;

use ferricast::Device;
use uuid::Uuid;

use crate::library::{DeviceKey, KnownDevice, Library, ManualDevice, ManualProtocol, ago};
use crate::state::{AppState, DevicesTab, StreamStatus, protocol_code, protocol_label};

/// Miracast discovery marks Wi-Fi Direct peers with this metadata key.
const P2P_PEER_KEY: &str = "p2p_peer";
/// Metadata key a receiver may advertise its 4-digit idle code under.
const CODE_KEY: &str = "code";

/// Where a row stands.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum RowState {
    Idle,
    /// Starting: the inline `Negotiating…` box replaces the button.
    Negotiating,
    Live {
        since: Option<Instant>,
        /// Discovery lost the receiver while it still plays.
        lost: bool,
    },
    Reconnecting {
        attempt: u32,
    },
    Failed(String),
    /// No H.264 encoder can run here, so nothing can be cast.
    NoEncoder,
    /// Known, but discovery does not see it now.
    Offline,
    /// A hand-added entry being looked up and probed.
    Connecting,
}

impl RowState {
    /// A stream runs or is starting on this row; such rows sort first.
    #[must_use]
    pub const fn is_active(&self) -> bool {
        matches!(
            self,
            Self::Negotiating | Self::Live { .. } | Self::Reconnecting { .. }
        )
    }
}

/// One row of the list.
#[derive(Clone, Debug, PartialEq)]
pub struct RowModel {
    /// Stable id of the row within its tab (menu anchor, list key).
    pub id: String,
    /// Library identity, for the `⋯` choices.
    pub key: DeviceKey,
    pub name: String,
    pub protocol: String,
    /// The device to cast to, when the manager knows it.
    pub device: Option<Uuid>,
    /// The hand-added entry behind this row.
    pub manual: Option<ManualDevice>,
    pub title: String,
    pub code: &'static str,
    pub subtitle: String,
    pub state: RowState,
    pub pinned: bool,
    pub is_default: bool,
    pub audio_only: bool,
    /// Text the search box matches besides the title.
    search_extra: Vec<String>,
}

impl RowModel {
    /// Whether `query` (already lower-cased and trimmed) matches the
    /// shown name, the advertised name or the receiver code.
    #[must_use]
    pub fn matches(&self, query: &str) -> bool {
        query.is_empty()
            || self.title.to_lowercase().contains(query)
            || self.name.to_lowercase().contains(query)
            || self
                .search_extra
                .iter()
                .any(|s| s.to_lowercase().contains(query))
    }
}

/// Everything the rows are built from, borrowed from the state.
pub struct Inputs<'a> {
    pub state: &'a AppState,
    pub now: u64,
    /// `Some(false)` once probing found no H.264 encoder.
    pub encoder: Option<bool>,
}

impl Inputs<'_> {
    /// The rows of `tab`, filtered by `query` and sorted: pinned, then
    /// the default device, then by name.
    #[must_use]
    pub fn rows(&self, tab: DevicesTab, query: &str) -> Vec<RowModel> {
        let query = query.trim().to_lowercase();
        let mut rows: Vec<RowModel> = match tab {
            DevicesTab::Nearby => self.nearby(),
            DevicesTab::Paired => self.paired(),
            DevicesTab::Manual => self.manual(),
        };
        rows.retain(|r| r.matches(&query));
        rows.sort_by(order);
        rows
    }

    /// Devices discovery sees now, hand-added ones excluded.
    #[must_use]
    pub fn nearby(&self) -> Vec<RowModel> {
        let library = &self.state.library;
        self.state
            .devices
            .values()
            .filter(|d| !library.manual.iter().any(|m| m.id == d.id))
            .map(|device| {
                let mut row = self.live_row(device, format!("nearby:{}", device.id));
                if row.state == RowState::Idle {
                    row.subtitle = nearby_subtitle(device);
                }
                row
            })
            .collect()
    }

    fn paired(&self) -> Vec<RowModel> {
        self.state
            .library
            .paired(self.now)
            .into_iter()
            .map(|known| {
                let seen = format!("Last seen {}", ago(known.last_seen, self.now));
                match self.discovered(&known.key) {
                    Some(device) => {
                        let mut row = self.live_row(device, format!("paired:{}", known.key.0));
                        if row.state == RowState::Idle {
                            row.subtitle = seen;
                        }
                        row
                    }
                    None => RowModel {
                        subtitle: format!("{seen} · offline"),
                        state: RowState::Offline,
                        ..self.known_row(known, format!("paired:{}", known.key.0))
                    },
                }
            })
            .collect()
    }

    fn manual(&self) -> Vec<RowModel> {
        self.state
            .library
            .manual
            .iter()
            .map(|entry| {
                let id = format!("manual:{}", entry.id);
                let detail = match entry.port {
                    Some(port) => format!("pinned port {port}"),
                    None => "auto-detect".to_owned(),
                };
                let mut row = if let Some(device) = self.state.devices.get(&entry.id) {
                    let mut row = self.live_row(device, id);
                    if row.state == RowState::Idle {
                        row.subtitle =
                            format!("{} · {detail}", manual_label(entry.protocol, device));
                    }
                    row
                } else {
                    let key = manual_key(entry);
                    let known = self.state.library.known(&key);
                    RowModel {
                        id,
                        name: entry.host.clone(),
                        protocol: key.0.split(':').next().unwrap_or_default().to_owned(),
                        device: None,
                        manual: None,
                        title: known
                            .and_then(|k| k.alias.clone())
                            .unwrap_or_else(|| entry.host.clone()),
                        code: manual_code(entry.protocol),
                        subtitle: format!("{} · {detail} · offline", entry.protocol.label()),
                        state: if self.state.connecting.contains(&entry.id) {
                            RowState::Connecting
                        } else {
                            RowState::Offline
                        },
                        search_extra: Vec::new(),
                        ..flags(&self.state.library, &key, known)
                    }
                };
                if entry.protocol == ManualProtocol::Ferricast {
                    row.code = "FR";
                }
                row.manual = Some(entry.clone());
                row
            })
            .collect()
    }

    fn discovered(&self, key: &DeviceKey) -> Option<&Device> {
        self.state
            .devices
            .values()
            .find(|d| &AppState::key_of(d) == key)
    }

    /// A row for a device the manager knows, its stream state applied.
    fn live_row(&self, device: &Device, id: String) -> RowModel {
        let key = AppState::key_of(device);
        let known = self.state.library.known(&key);
        let lost = self.state.lost.contains(&device.id);
        let stream = self.state.streams.get(&device.id);
        let (state, subtitle) = match stream.map(|s| &s.status) {
            Some(StreamStatus::Starting) => {
                (RowState::Negotiating, "Negotiating codecs…".to_owned())
            }
            Some(StreamStatus::Streaming) => (
                RowState::Live {
                    since: stream.and_then(|s| s.since),
                    lost,
                },
                String::new(),
            ),
            Some(StreamStatus::Reconnecting { attempt }) => (
                RowState::Reconnecting { attempt: *attempt },
                format!("Reconnecting · attempt {attempt}"),
            ),
            Some(StreamStatus::Failed(message)) => {
                (RowState::Failed(message.clone()), failure_line(message))
            }
            None if self.encoder == Some(false) => (
                RowState::NoEncoder,
                "No encoder for H.264 · no backend installed".to_owned(),
            ),
            None => (RowState::Idle, String::new()),
        };
        RowModel {
            id,
            name: device.name.clone(),
            protocol: device.protocol.to_owned(),
            device: Some(device.id),
            manual: None,
            title: self.state.display_name(device),
            code: protocol_code(device.protocol),
            subtitle,
            state,
            search_extra: device.metadata.get(CODE_KEY).cloned().into_iter().collect(),
            ..flags(&self.state.library, &key, known)
        }
    }

    fn known_row(&self, known: &KnownDevice, id: String) -> RowModel {
        RowModel {
            id,
            name: known.name.clone(),
            protocol: known.protocol.clone(),
            device: None,
            manual: None,
            title: known.display_name().to_owned(),
            code: protocol_code(&known.protocol),
            subtitle: String::new(),
            state: RowState::Idle,
            search_extra: Vec::new(),
            ..flags(&self.state.library, &known.key, Some(known))
        }
    }
}

/// The `⋯` choices of `key`, on an otherwise empty row.
fn flags(library: &Library, key: &DeviceKey, known: Option<&KnownDevice>) -> RowModel {
    RowModel {
        id: String::new(),
        key: key.clone(),
        name: String::new(),
        protocol: String::new(),
        device: None,
        manual: None,
        title: String::new(),
        code: "··",
        subtitle: String::new(),
        state: RowState::Idle,
        pinned: known.is_some_and(|k| k.pinned),
        is_default: library.default_device.as_ref() == Some(key),
        audio_only: known.is_some_and(|k| k.audio_only),
        search_extra: Vec::new(),
    }
}

/// Library key of a hand-added entry that has not answered yet.
#[must_use]
pub fn manual_key(entry: &ManualDevice) -> DeviceKey {
    let protocol = match entry.protocol {
        ManualProtocol::Auto | ManualProtocol::Chromecast | ManualProtocol::Ferricast => {
            "chromecast"
        }
        ManualProtocol::AirPlay => "airplay",
        ManualProtocol::Miracast => "miracast",
    };
    DeviceKey::of(protocol, &entry.host)
}

fn manual_code(protocol: ManualProtocol) -> &'static str {
    match protocol {
        ManualProtocol::Auto => "IP",
        ManualProtocol::Chromecast => "CC",
        ManualProtocol::AirPlay => "AP",
        ManualProtocol::Miracast => "MC",
        ManualProtocol::Ferricast => "FR",
    }
}

fn manual_label(protocol: ManualProtocol, device: &Device) -> &'static str {
    match protocol {
        ManualProtocol::Ferricast => ManualProtocol::Ferricast.label(),
        ManualProtocol::Auto
        | ManualProtocol::Chromecast
        | ManualProtocol::AirPlay
        | ManualProtocol::Miracast => protocol_label(device.protocol),
    }
}

/// `AirPlay 2`, `Miracast · WiFi Direct`, `Chromecast · Google TV`.
fn nearby_subtitle(device: &Device) -> String {
    let label = protocol_label(device.protocol);
    if device.metadata.contains_key(P2P_PEER_KEY) {
        return format!("{label} · WiFi Direct");
    }
    match device.model.as_deref().map(str::trim) {
        Some(model) if !model.is_empty() && model != label => format!("{label} · {model}"),
        _ => label.to_owned(),
    }
}

/// The red line of a failed row. A FairPlay refusal reads as the end of
/// the session, not as an error dialog.
fn failure_line(message: &str) -> String {
    if message.to_lowercase().contains("fairplay") {
        "FairPlay content refused · session ended".to_owned()
    } else {
        message.to_owned()
    }
}

fn order(a: &RowModel, b: &RowModel) -> Ordering {
    b.state
        .is_active()
        .cmp(&a.state.is_active())
        .then(b.pinned.cmp(&a.pinned))
        .then(b.is_default.cmp(&a.is_default))
        .then_with(|| a.title.to_lowercase().cmp(&b.title.to_lowercase()))
        .then_with(|| a.id.cmp(&b.id))
}

#[cfg(test)]
mod tests {
    use std::collections::HashMap;

    use ferricast::DeviceCapabilities;

    use super::*;
    use crate::library::now_secs;
    use crate::state::StreamInfo;

    fn device(name: &str, protocol: &'static str) -> Device {
        Device {
            id: Uuid::new_v4(),
            name: name.to_owned(),
            protocol,
            protocol_icon: bytes::Bytes::new(),
            addresses: std::net::SocketAddr::from(([10, 0, 0, 2], 8009)).into(),
            model: None,
            capabilities: DeviceCapabilities::default(),
            metadata: HashMap::new(),
        }
    }

    fn titles(rows: &[RowModel]) -> Vec<&str> {
        rows.iter().map(|r| r.title.as_str()).collect()
    }

    fn state_with(devices: &[Device]) -> AppState {
        let mut state = AppState::default();
        for d in devices {
            state.devices.insert(d.id, d.clone());
        }
        state
    }

    #[test]
    fn pinned_then_default_then_name() {
        let devices = [
            device("b tv", "chromecast"),
            device("A tv", "airplay"),
            device("c tv", "miracast"),
            device("d tv", "chromecast"),
        ];
        let mut state = state_with(&devices);
        let c = AppState::key_of(&devices[2]);
        state.library.known_mut(&c, "c tv", "miracast").pinned = true;
        state.library.default_device = Some(AppState::key_of(&devices[3]));
        let inputs = Inputs {
            state: &state,
            now: now_secs(),
            encoder: Some(true),
        };
        let rows = inputs.rows(DevicesTab::Nearby, "");
        assert_eq!(titles(&rows), ["c tv", "d tv", "A tv", "b tv"]);
        assert!(rows[0].pinned && rows[1].is_default);
    }

    #[test]
    fn search_matches_alias_name_and_code() {
        let mut coded = device("Living room", "chromecast");
        coded
            .metadata
            .insert(CODE_KEY.to_owned(), "7482".to_owned());
        let other = device("Kitchen", "airplay");
        let mut state = state_with(&[coded.clone(), other.clone()]);
        let key = AppState::key_of(&other);
        state.library.known_mut(&key, "Kitchen", "airplay").alias = Some("Cocina".into());
        let inputs = Inputs {
            state: &state,
            now: now_secs(),
            encoder: Some(true),
        };
        assert_eq!(
            titles(&inputs.rows(DevicesTab::Nearby, " COCINA ")),
            ["Cocina"]
        );
        assert_eq!(
            titles(&inputs.rows(DevicesTab::Nearby, "kitch")),
            ["Cocina"]
        );
        assert_eq!(
            titles(&inputs.rows(DevicesTab::Nearby, "7482")),
            ["Living room"]
        );
        assert!(inputs.rows(DevicesTab::Nearby, "nothing").is_empty());
    }

    #[test]
    fn stream_states_map_to_row_states() {
        let devices = [
            device("a", "chromecast"),
            device("b", "airplay"),
            device("c", "airplay"),
        ];
        let mut state = state_with(&devices);
        let info = |status| StreamInfo {
            status,
            since: None,
            started_at: 0,
            degraded: false,
            warning: None,
        };
        state
            .streams
            .insert(devices[0].id, info(StreamStatus::Starting));
        state.streams.insert(
            devices[1].id,
            info(StreamStatus::Failed("FairPlay refused".into())),
        );
        let inputs = Inputs {
            state: &state,
            now: now_secs(),
            encoder: Some(false),
        };
        let rows = inputs.rows(DevicesTab::Nearby, "");
        assert_eq!(rows[0].state, RowState::Negotiating);
        assert_eq!(rows[1].subtitle, "FairPlay content refused · session ended");
        assert_eq!(rows[2].state, RowState::NoEncoder);
    }

    #[test]
    fn paired_devices_out_of_reach_are_offline() {
        let here = device("Here", "chromecast");
        let mut state = state_with(std::slice::from_ref(&here));
        let now = now_secs();
        let here_key = AppState::key_of(&here);
        state
            .library
            .known_mut(&here_key, "Here", "chromecast")
            .paired = true;
        let gone = DeviceKey::of("airplay", "Gone");
        let known = state.library.known_mut(&gone, "Gone", "airplay");
        known.paired = true;
        known.last_seen = now - 2 * 86_400;
        let inputs = Inputs {
            state: &state,
            now,
            encoder: Some(true),
        };
        let rows = inputs.rows(DevicesTab::Paired, "");
        assert_eq!(rows[0].subtitle, "Last seen 2 d ago · offline");
        assert_eq!(rows[0].state, RowState::Offline);
        assert_eq!(rows[1].subtitle, "Last seen now");
        assert_eq!(rows[1].device, Some(here.id));
    }

    #[test]
    fn manual_rows_describe_protocol_and_port() {
        let mut state = AppState::default();
        let answered = ManualDevice {
            id: Uuid::new_v4(),
            host: "work-projector.lan".into(),
            protocol: ManualProtocol::Auto,
            port: None,
            added: 0,
        };
        let pinned = ManualDevice {
            id: Uuid::new_v4(),
            host: "10.0.0.44".into(),
            protocol: ManualProtocol::AirPlay,
            port: Some(7000),
            added: 0,
        };
        let mut found = device("work-projector.lan", "chromecast");
        found.id = answered.id;
        state.devices.insert(found.id, found);
        state.library.manual = vec![answered, pinned];
        let inputs = Inputs {
            state: &state,
            now: now_secs(),
            encoder: Some(true),
        };
        let rows = inputs.rows(DevicesTab::Manual, "");
        assert_eq!(rows[0].subtitle, "AirPlay 2 · pinned port 7000 · offline");
        assert_eq!(rows[1].subtitle, "Chromecast · auto-detect");
        assert!(inputs.rows(DevicesTab::Nearby, "").is_empty());
    }
}
