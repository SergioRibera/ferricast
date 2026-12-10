//! What the popup lists, derived from the shared state.

use std::time::Instant;

use ferricast::prelude::Device;
use uuid::Uuid;

use crate::library::{DeviceKey, KnownDevice};
use crate::state::{AppState, CastContent, StreamStatus, protocol_code, protocol_label};

/// One device line of the popup.
#[derive(Clone, Debug, PartialEq)]
pub struct Entry {
    /// Discovery id; `None` for a paired device that is not around.
    pub id: Option<Uuid>,
    pub key: DeviceKey,
    /// Name shown (the alias when renamed).
    pub name: String,
    /// Name the device advertises, for creating its library entry.
    pub advertised: String,
    pub protocol: String,
    pub kind: EntryKind,
    pub pinned: bool,
    pub audio_only_default: bool,
    pub is_default: bool,
}

impl Entry {
    /// Two-letter tile code (`LV` while casting).
    #[must_use]
    pub fn code(&self) -> &'static str {
        match self.kind {
            EntryKind::Live(_) => "LV",
            _ => protocol_code(&self.protocol),
        }
    }
}

#[derive(Clone, Debug, PartialEq)]
pub enum EntryKind {
    /// Around and idle.
    Nearby { meta: String, dimmed: bool },
    /// The last start or stream failed; the message is the red meta line.
    Failed { message: String },
    /// Paired before, not seen now.
    Paired { meta: String },
    /// A stream is starting since that Unix second.
    Starting { started_at: u64 },
    /// A stream runs.
    Live(Box<LiveInfo>),
}

/// What the live card shows.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct LiveInfo {
    pub since: Option<Instant>,
    pub reconnecting: Option<u32>,
    pub warning: Option<String>,
    pub video: &'static str,
    pub audio: &'static str,
    /// Highest resolution the receiver takes (`1080p60`), when it says.
    pub resolution: Option<String>,
    /// Bitrate ceiling and the address the stream goes to.
    pub stats: String,
}

/// The popup's lists and the network facts its empty states name.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct PopupModel {
    pub live: Vec<Entry>,
    pub nearby: Vec<Entry>,
    pub paired: Vec<Entry>,
    pub interfaces: Vec<String>,
    pub discovery_paused: bool,
    pub searching_since: Option<Instant>,
}

impl PopupModel {
    #[must_use]
    pub fn from_state(state: &AppState, now_secs: u64) -> Self {
        let mut live = Vec::new();
        let mut nearby = Vec::new();
        for device in state.devices.values() {
            let stream = state.streams.get(&device.id);
            let kind = match stream.map(|s| &s.status) {
                Some(StreamStatus::Starting) => EntryKind::Starting {
                    started_at: stream.map_or(now_secs, |s| s.started_at),
                },
                Some(status @ (StreamStatus::Streaming | StreamStatus::Reconnecting { .. })) => {
                    EntryKind::Live(Box::new(LiveInfo {
                        since: stream.and_then(|s| s.since),
                        reconnecting: match status {
                            StreamStatus::Reconnecting { attempt } => Some(*attempt),
                            _ => None,
                        },
                        warning: stream.and_then(|s| s.warning.clone()),
                        video: match stream.map(|s| s.content) {
                            Some(CastContent::AudioOnly) => "Audio only",
                            Some(CastContent::Screen) | None => "H.264",
                        },
                        audio: audio_codec(device.protocol),
                        resolution: resolution(device),
                        stats: stats(device),
                    }))
                }
                Some(StreamStatus::Failed(message)) => EntryKind::Failed {
                    message: message.clone(),
                },
                None => {
                    if state.lost.contains(&device.id) {
                        continue;
                    }
                    let known = state.library.known(&AppState::key_of(device));
                    let audio_only = !device.capabilities.supports_video;
                    let meta = if audio_only {
                        format!("{} · audio-only", protocol_label(device.protocol))
                    } else {
                        let seen = known.map_or(now_secs, |k| k.last_seen);
                        format!(
                            "{} · {}",
                            protocol_label(device.protocol),
                            age(now_secs.saturating_sub(seen))
                        )
                    };
                    EntryKind::Nearby {
                        meta,
                        dimmed: audio_only,
                    }
                }
            };
            let entry = entry_for(state, device, kind);
            if matches!(entry.kind, EntryKind::Live(_) | EntryKind::Starting { .. }) {
                live.push(entry);
            } else {
                nearby.push(entry);
            }
        }
        live.sort_by(|a, b| a.name.cmp(&b.name));
        nearby.sort_by(|a, b| b.pinned.cmp(&a.pinned).then_with(|| a.name.cmp(&b.name)));

        let around: Vec<DeviceKey> = state.devices.values().map(AppState::key_of).collect();
        let paired = state
            .library
            .paired(now_secs)
            .into_iter()
            .filter(|k| !around.contains(&k.key))
            .map(|k| paired_entry(state, k, now_secs))
            .collect();

        Self {
            live,
            nearby,
            paired,
            interfaces: state.network.interfaces.clone(),
            discovery_paused: state.network.discovery_paused,
            searching_since: state.network.discovery_since,
        }
    }

    /// Devices around now, live or not.
    #[must_use]
    pub fn around(&self) -> usize {
        self.live.len() + self.nearby.len()
    }

    #[must_use]
    pub fn is_empty(&self) -> bool {
        self.around() == 0 && self.paired.is_empty()
    }

    /// The line under `ferricast`.
    #[must_use]
    pub fn subtitle(&self, expanded: Option<Uuid>, fallback: bool) -> String {
        if fallback {
            return "Codec fallback".to_owned();
        }
        if self.interfaces.is_empty() {
            return "No network interface".to_owned();
        }
        if let Some(entry) = self
            .live
            .iter()
            .find(|e| e.id.is_some() && e.id == expanded)
        {
            return format!("Casting · {}", entry.name);
        }
        match (self.live.len(), self.nearby.len()) {
            (0, 0) if self.discovery_paused => "Discovery paused".to_owned(),
            (0, 0) => "No devices nearby".to_owned(),
            (0, 1) => "1 device nearby".to_owned(),
            (0, n) => format!("Nearby · {n}"),
            (1, 0) => format!("Casting · {}", self.live[0].name),
            (live, 0) => format!("{live} live"),
            (live, 1) => format!("{live} live · 1 other"),
            (live, others) => format!("{live} live · {others} others"),
        }
    }

    /// The header line of the Linux window popup.
    #[must_use]
    pub fn window_header(&self) -> String {
        match self.around() {
            0 => self.subtitle(None, false),
            n => format!("Devices nearby · {n}"),
        }
    }
}

fn entry_for(state: &AppState, device: &Device, kind: EntryKind) -> Entry {
    let key = AppState::key_of(device);
    let known = state.library.known(&key);
    Entry {
        id: Some(device.id),
        name: state.display_name(device),
        advertised: device.name.clone(),
        protocol: device.protocol.to_owned(),
        kind,
        pinned: known.is_some_and(|k| k.pinned),
        audio_only_default: known.is_some_and(|k| k.audio_only),
        is_default: state.library.default_device.as_ref() == Some(&key),
        key,
    }
}

fn paired_entry(state: &AppState, known: &KnownDevice, now_secs: u64) -> Entry {
    Entry {
        id: None,
        key: known.key.clone(),
        name: known.display_name().to_owned(),
        advertised: known.name.clone(),
        protocol: known.protocol.clone(),
        kind: EntryKind::Paired {
            meta: format!(
                "Not responding · {}",
                age(now_secs.saturating_sub(known.last_seen))
            ),
        },
        pinned: known.pinned,
        audio_only_default: known.audio_only,
        is_default: state.library.default_device.as_ref() == Some(&known.key),
    }
}

/// Audio codec a session to a protocol runs with.
fn audio_codec(protocol: &str) -> &'static str {
    match protocol {
        "ferricast" => "Opus",
        "miracast" => "LPCM",
        _ => "AAC-LC",
    }
}

/// `1080p60` from what the receiver advertises.
fn resolution(device: &Device) -> Option<String> {
    let caps = &device.capabilities;
    let height = caps.max_height?;
    Some(match caps.max_fps {
        Some(fps) => format!("{height}p{fps}"),
        None => format!("{height}p"),
    })
}

/// `≤ 8.0 Mb/s · 10.0.0.44:8009`.
fn stats(device: &Device) -> String {
    let address = device.addresses.primary().to_string();
    match device.capabilities.max_bitrate_kbps {
        Some(kbps) => format!("≤ {:.1} Mb/s · {address}", f64::from(kbps) / 1000.),
        None => address,
    }
}

/// `now`, `8 s`, `2 min ago`, `3 h ago`, `2 d ago`.
#[must_use]
pub fn age(secs: u64) -> String {
    match secs {
        0..5 => "now".to_owned(),
        5..60 => format!("{secs} s"),
        60..3600 => format!("{} min ago", secs / 60),
        3600..86_400 => format!("{} h ago", secs / 3600),
        _ => format!("{} d ago", secs / 86_400),
    }
}

/// `02:14`, or `1:02:14` past an hour.
#[must_use]
pub fn clock(secs: u64) -> String {
    let (h, m, s) = (secs / 3600, secs / 60 % 60, secs % 60);
    if h > 0 {
        format!("{h}:{m:02}:{s:02}")
    } else {
        format!("{m:02}:{s:02}")
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn ages_read_short() {
        assert_eq!(age(0), "now");
        assert_eq!(age(8), "8 s");
        assert_eq!(age(120), "2 min ago");
        assert_eq!(age(2 * 86_400), "2 d ago");
    }

    #[test]
    fn clock_pads_minutes_and_seconds() {
        assert_eq!(clock(134), "02:14");
        assert_eq!(clock(8), "00:08");
        assert_eq!(clock(3734), "1:02:14");
    }

    #[test]
    fn empty_state_reads_no_devices_nearby() {
        let mut state = AppState::default();
        state.network.interfaces = vec!["wlan0".to_owned()];
        let model = PopupModel::from_state(&state, 0);
        assert!(model.is_empty());
        assert_eq!(model.subtitle(None, false), "No devices nearby");
    }

    #[test]
    fn no_interface_wins_over_the_device_count() {
        let model = PopupModel::from_state(&AppState::default(), 0);
        assert_eq!(model.subtitle(None, false), "No network interface");
    }

    #[test]
    fn subtitle_counts_live_and_other_devices() {
        let entry = |kind| Entry {
            id: Some(Uuid::new_v4()),
            key: DeviceKey("chromecast:TV".to_owned()),
            name: "TV".to_owned(),
            advertised: "TV".to_owned(),
            protocol: "chromecast".to_owned(),
            kind,
            pinned: false,
            audio_only_default: false,
            is_default: false,
        };
        let nearby = || {
            entry(EntryKind::Nearby {
                meta: String::new(),
                dimmed: false,
            })
        };
        let live = entry(EntryKind::Starting { started_at: 0 });
        let model = PopupModel {
            live: vec![live.clone()],
            nearby: vec![nearby(), nearby(), nearby(), nearby()],
            interfaces: vec!["wlan0".to_owned()],
            ..PopupModel::default()
        };
        assert_eq!(model.subtitle(None, false), "1 live · 4 others");
        assert_eq!(model.subtitle(live.id, false), "Casting · TV");
        assert_eq!(model.subtitle(None, true), "Codec fallback");
        let single = PopupModel {
            nearby: vec![nearby()],
            interfaces: vec!["wlan0".to_owned()],
            ..PopupModel::default()
        };
        assert_eq!(single.subtitle(None, false), "1 device nearby");
    }
}
