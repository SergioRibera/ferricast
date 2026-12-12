//! The state every window reads, split into radio channels so a manager
//! event only re-renders what it touches.

use std::collections::{HashMap, HashSet};
use std::time::{Duration, Instant};

use ferricast::prelude::*;
use ferricast::{ManagerEvent, PairingChallenge, PairingResponse, PlaybackState};
use freya::radio::RadioChannel;
use uuid::Uuid;

use crate::config::Settings;
use crate::library::{DeviceKey, Library, Quality, SessionRecord, now_secs};
use crate::pairing::{self, PairingResponder};
use crate::theme::ThemeMode;

/// Work for the window listener, which owns `Platform`.
pub enum UiCommand {
    /// Ask the user for a PIN or password.
    PairingPrompt {
        device_name: String,
        secret: pairing::Secret,
        respond: PairingResponder,
    },
    /// A remote sender connected on a receiver.
    ReceiverSession { receiver_id: Uuid, remote_id: Uuid },
    /// That receiver's session ended: close its window.
    ReceiverEnded { receiver_id: Uuid },
    /// Show (`Some`) or withdraw (`None`) the pairing PIN a sender asked
    /// for on that receiver session.
    ReceiverPin {
        receiver_id: Uuid,
        pin: Option<String>,
    },
}

/// Top-level page of the main window, one per sidebar entry.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Hash)]
pub enum Page {
    #[default]
    Devices,
    Protocols,
    Activity,
    Settings,
}

impl Page {
    pub const ALL: [Self; 4] = [
        Self::Devices,
        Self::Protocols,
        Self::Activity,
        Self::Settings,
    ];

    #[must_use]
    pub const fn label(self) -> &'static str {
        match self {
            Self::Devices => "Devices",
            Self::Protocols => "Protocols",
            Self::Activity => "Activity",
            Self::Settings => "Settings",
        }
    }
}

/// Tabs of the Devices page.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Hash)]
pub enum DevicesTab {
    #[default]
    Nearby,
    Paired,
    Manual,
}

/// Tabs of the Settings page.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Hash)]
pub enum SettingsTab {
    #[default]
    General,
    Protocols,
    Codecs,
    Capture,
    Gpu,
    Receiver,
    Permissions,
    About,
}

impl SettingsTab {
    pub const ALL: [Self; 8] = [
        Self::General,
        Self::Protocols,
        Self::Codecs,
        Self::Capture,
        Self::Gpu,
        Self::Receiver,
        Self::Permissions,
        Self::About,
    ];

    #[must_use]
    pub const fn label(self) -> &'static str {
        match self {
            Self::General => "General",
            Self::Protocols => "Protocols",
            Self::Codecs => "Codecs",
            Self::Capture => "Capture",
            Self::Gpu => "GPU",
            Self::Receiver => "Receiver",
            Self::Permissions => "Permissions",
            Self::About => "About",
        }
    }
}

/// Where a device's stream is. Devices without an entry are idle.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum StreamStatus {
    Starting,
    Streaming,
    Reconnecting { attempt: u32 },
    Failed(String),
}

impl StreamStatus {
    /// A stream exists in the manager (the row offers Stop/Cancel).
    #[must_use]
    pub const fn is_active(&self) -> bool {
        matches!(
            self,
            Self::Starting | Self::Streaming | Self::Reconnecting { .. }
        )
    }
}

/// What a cast sends.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub enum CastContent {
    /// A picked screen or window, with the system sound when asked.
    #[default]
    Screen,
    /// The system sound alone, under a still black picture.
    AudioOnly,
}

/// A device's stream and what the Activity log needs from it.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct StreamInfo {
    pub status: StreamStatus,
    pub content: CastContent,
    /// When frames started flowing; drives the `Casting · 02:14` clock.
    pub since: Option<Instant>,
    /// Unix seconds the cast started, for the log.
    pub started_at: u64,
    /// A warning was raised on the way (codec fallback, lost audio).
    pub degraded: bool,
    /// The latest warning text, for the fallback toast.
    pub warning: Option<String>,
}

impl StreamInfo {
    fn starting() -> Self {
        Self {
            status: StreamStatus::Starting,
            content: CastContent::Screen,
            since: None,
            started_at: now_secs(),
            degraded: false,
            warning: None,
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum NoticeLevel {
    Info,
    Warning,
    Error,
}

/// A toast. `device` links it to a device row (codec fallback, failure).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Notice {
    pub id: u64,
    pub level: NoticeLevel,
    pub text: String,
    pub device: Option<Uuid>,
    /// How many times in a row the same notice was raised.
    pub repeats: u32,
    /// The toast's button; `None` shows Dismiss.
    pub action: Option<NoticeAction>,
}

/// A toast button that opens URLs or folders with the desktop's handler.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct NoticeAction {
    pub label: &'static str,
    /// Opened in order.
    pub open: Vec<String>,
}

/// A newer ferricast release than this build.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Release {
    pub version: String,
    pub url: String,
}

/// Notices kept on screen; older ones are dropped.
const MAX_NOTICES: usize = 3;

/// A sender waiting for the receiver's Accept/Reject.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct IncomingRequest {
    pub receiver_id: Uuid,
    pub sender: String,
    pub protocol: &'static str,
    pub addr: String,
    /// How long the manager holds the sender for an answer.
    pub confirm_within: Duration,
}

/// What the receiver side shows.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct ReceiverState {
    /// Sessions currently playing, by receiver id, with the sender name.
    pub live: HashMap<Uuid, String>,
    /// Senders waiting for Accept/Reject.
    pub incoming: Vec<IncomingRequest>,
    /// Protocol of every receiver session a sender opened, until it ends.
    pub protocols: HashMap<Uuid, &'static str>,
    /// Name this machine advertises, shown top-left on the idle screen.
    pub host: String,
    /// Remote sender id of every connected session, by receiver id; a
    /// receiver window knows its remote, the manager wants the session.
    pub remotes: HashMap<Uuid, Uuid>,
    /// Sessions whose sender last reported them playing.
    pub playing: HashSet<Uuid>,
    /// The fullscreen receiver screen, while it is open.
    pub screen: Option<freya::winit::window::WindowId>,
    /// The remote sender whose cast the reception screen shows, while it
    /// shows one (the view itself: `crate::receiver::screen_cast`).
    pub on_screen: Option<Uuid>,
    /// Name of every connected sender, by receiver session.
    pub senders: HashMap<Uuid, String>,
    /// The PIN a sender asked this screen to show, while it waits.
    pub pin: Option<PinRequest>,
    /// Open the reception editor on the screen, as asked from Settings.
    pub edit: Option<crate::receiver::editor::Request>,
}

/// A PIN shown for a sender to type (`AirPlay` "Ask for a PIN").
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct PinRequest {
    pub receiver_id: Uuid,
    pub pin: String,
    /// Who asked, when it already said its name.
    pub sender: Option<String>,
}

impl ReceiverState {
    /// Whether a sender is playing on a receiver of `protocol`.
    #[must_use]
    pub fn is_live(&self, protocol: &str) -> bool {
        self.live
            .keys()
            .any(|id| self.protocols.get(id).is_some_and(|p| *p == protocol))
    }

    /// Session of the remote sender `remote_id`, while connected.
    #[must_use]
    pub fn session_of(&self, remote_id: Uuid) -> Option<Uuid> {
        self.remotes
            .iter()
            .find_map(|(session, remote)| (*remote == remote_id).then_some(*session))
    }

    fn forget(&mut self, receiver_id: Uuid) {
        self.incoming.retain(|r| r.receiver_id != receiver_id);
        self.live.remove(&receiver_id);
        self.remotes.remove(&receiver_id);
        self.playing.remove(&receiver_id);
        self.protocols.remove(&receiver_id);
        self.senders.remove(&receiver_id);
        if self
            .pin
            .as_ref()
            .is_some_and(|p| p.receiver_id == receiver_id)
        {
            self.pin = None;
        }
    }
}

/// Network status for the sidebar footer and the no-network state.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct NetworkState {
    /// Interfaces discovery listens on (`wlan0`).
    pub interfaces: Vec<String>,
    /// Discovery was stopped from the tray.
    pub discovery_paused: bool,
    /// When discovery last (re)started: the `5 s · still searching` clock.
    pub discovery_since: Option<Instant>,
}

#[derive(Default)]
pub struct AppState {
    pub theme: ThemeMode,
    /// Whether the system asks for dark mode; resolves [`ThemeMode::System`].
    pub os_dark: bool,
    pub reduced_motion: bool,
    pub page: Page,
    pub devices_tab: DevicesTab,
    pub settings_tab: SettingsTab,
    pub devices: HashMap<Uuid, Device>,
    /// Devices discovery lost while they still had a stream; their row
    /// stays (so the stream can be stopped) until it ends.
    pub lost: HashSet<Uuid>,
    /// Hand-added devices being looked up and probed right now.
    pub connecting: HashSet<Uuid>,
    pub streams: HashMap<Uuid, StreamInfo>,
    /// Devices whose next stream start is an audio-only cast; taken by
    /// that start's `StreamStarting`, since manager events do not say.
    pub audio_only_starts: HashSet<Uuid>,
    pub notices: Vec<Notice>,
    pub library: Library,
    pub settings: Option<Settings>,
    pub receiver: ReceiverState,
    pub network: NetworkState,
    /// The newest release, once a check found one newer than this build.
    pub update: Option<Release>,
    /// Whether the main window is on screen (not hidden to the tray).
    pub main_visible: bool,
    /// The reception screen's pictures and each gallery source's status.
    pub gallery: crate::gallery::GalleryState,
    pub(crate) next_notice: u64,
}

#[derive(PartialEq, Eq, Clone, Debug, Copy, Hash)]
pub enum AppChannel {
    Theme,
    Navigation,
    Devices,
    Streaming,
    Notices,
    Library,
    Settings,
    Receiver,
    Network,
    Gallery,
}

impl RadioChannel<AppState> for AppChannel {}

impl AppState {
    pub fn notify(&mut self, level: NoticeLevel, text: impl Into<String>, device: Option<Uuid>) {
        self.push_notice(level, text.into(), device, None);
    }

    /// A notice whose button runs `action` instead of dismissing it.
    pub fn notify_with(
        &mut self,
        level: NoticeLevel,
        text: impl Into<String>,
        action: NoticeAction,
    ) {
        self.push_notice(level, text.into(), None, Some(action));
    }

    fn push_notice(
        &mut self,
        level: NoticeLevel,
        text: String,
        device: Option<Uuid>,
        action: Option<NoticeAction>,
    ) {
        // A failure that keeps happening is counted on one notice
        // instead of pushing the others off screen.
        if let Some(last) = self.notices.last_mut()
            && last.level == level
            && last.text == text
        {
            last.repeats = last.repeats.saturating_add(1);
            return;
        }
        self.next_notice += 1;
        self.notices.push(Notice {
            id: self.next_notice,
            level,
            text,
            device,
            repeats: 1,
            action,
        });
        let excess = self.notices.len().saturating_sub(MAX_NOTICES);
        self.notices.drain(..excess);
    }

    pub fn dismiss(&mut self, id: u64) {
        self.notices.retain(|n| n.id != id);
    }

    /// Key the library knows `device` by.
    #[must_use]
    pub fn key_of(device: &Device) -> DeviceKey {
        DeviceKey::of(device.protocol, &device.name)
    }

    /// Name shown for a device: its alias when renamed.
    #[must_use]
    pub fn display_name(&self, device: &Device) -> String {
        self.library
            .known(&Self::key_of(device))
            .and_then(|k| k.alias.clone())
            .unwrap_or_else(|| device.name.clone())
    }

    /// What casting to `device_id` sends unless asked otherwise: audio
    /// only when the device is set to `Audio-only by default`.
    #[must_use]
    pub fn default_content(&self, device_id: Uuid) -> CastContent {
        let audio_only = self.devices.get(&device_id).is_some_and(|device| {
            self.library
                .known(&Self::key_of(device))
                .is_some_and(|known| known.audio_only)
        });
        if audio_only {
            CastContent::AudioOnly
        } else {
            CastContent::Screen
        }
    }

    fn device_name(&self, id: Uuid) -> String {
        self.devices
            .get(&id)
            .map_or_else(|| id.to_string(), |d| self.display_name(d))
    }

    /// Channels folding `event` in would change. Events that change
    /// nothing must not re-render: a casting LAN produces one a second.
    #[must_use]
    pub fn channels_for(&self, event: &ManagerEvent) -> Vec<AppChannel> {
        match event {
            ManagerEvent::DeviceFound(device) => {
                if self.lost.contains(&device.id) || self.devices.get(&device.id) != Some(device) {
                    vec![AppChannel::Devices]
                } else {
                    vec![]
                }
            }
            ManagerEvent::DeviceLost(id) => {
                if self.devices.contains_key(id) {
                    vec![AppChannel::Devices]
                } else {
                    vec![]
                }
            }
            ManagerEvent::StreamStarting { .. }
            | ManagerEvent::StreamStarted { .. }
            | ManagerEvent::StreamReconnecting { .. } => vec![AppChannel::Streaming],
            ManagerEvent::StreamError { .. }
            | ManagerEvent::StreamWarning { .. }
            | ManagerEvent::StreamStopped { .. } => vec![
                AppChannel::Streaming,
                AppChannel::Notices,
                AppChannel::Library,
                AppChannel::Devices,
            ],
            ManagerEvent::DiscoveryError { .. } => vec![AppChannel::Notices],
            ManagerEvent::ReceiverIncoming { .. }
            | ManagerEvent::ReceiverStarted { .. }
            | ManagerEvent::ReceiverStopped { .. }
            | ManagerEvent::ReceiverPin { .. } => vec![AppChannel::Receiver],
            ManagerEvent::ReceiverError { .. } => vec![AppChannel::Receiver, AppChannel::Notices],
            ManagerEvent::ReceiverStateChanged { receiver_id, state } => {
                let playing = matches!(state, PlaybackState::Playing);
                if self.receiver.playing.contains(receiver_id) == playing {
                    vec![]
                } else {
                    vec![AppChannel::Receiver]
                }
            }
            ManagerEvent::PairingRequired { .. } => vec![],
        }
    }

    /// Fold a manager event into the state. Returns whether the library
    /// changed and should be saved.
    #[expect(
        clippy::too_many_lines,
        reason = "one arm per manager event; splitting would scatter the event table"
    )]
    pub fn apply(&mut self, event: &ManagerEvent) -> bool {
        match event {
            ManagerEvent::DeviceFound(device) => {
                self.lost.remove(&device.id);
                self.devices.insert(device.id, device.clone());
                let key = Self::key_of(device);
                if let Some(known) = self.library.known.iter_mut().find(|k| k.key == key) {
                    known.last_seen = now_secs();
                }
                false
            }
            ManagerEvent::DeviceLost(id) => {
                if self.streams.get(id).is_some_and(|s| s.status.is_active()) {
                    self.lost.insert(*id);
                } else {
                    self.devices.remove(id);
                    self.streams.remove(id);
                }
                false
            }
            ManagerEvent::StreamStarting { device_id } => {
                let content = if self.audio_only_starts.remove(device_id) {
                    CastContent::AudioOnly
                } else {
                    CastContent::Screen
                };
                self.streams.insert(
                    *device_id,
                    StreamInfo {
                        content,
                        ..StreamInfo::starting()
                    },
                );
                false
            }
            ManagerEvent::StreamStarted { device_id, .. } => {
                let info = self
                    .streams
                    .entry(*device_id)
                    .or_insert_with(StreamInfo::starting);
                info.status = StreamStatus::Streaming;
                info.since.get_or_insert_with(Instant::now);
                if let Some(device) = self.devices.get(device_id).cloned() {
                    let known = self.library.known_mut(
                        &Self::key_of(&device),
                        &device.name,
                        device.protocol,
                    );
                    known.paired = true;
                    known.last_seen = now_secs();
                    return true;
                }
                false
            }
            ManagerEvent::StreamReconnecting {
                device_id,
                attempt,
                reason,
            } => {
                if let Some(info) = self.streams.get_mut(device_id) {
                    info.status = StreamStatus::Reconnecting { attempt: *attempt };
                }
                if *attempt == 1 {
                    let name = self.device_name(*device_id);
                    self.notify(
                        NoticeLevel::Warning,
                        format!("Lost {name}, reconnecting: {reason}"),
                        Some(*device_id),
                    );
                }
                false
            }
            ManagerEvent::StreamError { device_id, message } => {
                let saved = self.close_session(*device_id, Quality::Failed);
                self.streams.insert(
                    *device_id,
                    StreamInfo {
                        status: StreamStatus::Failed(message.clone()),
                        ..StreamInfo::starting()
                    },
                );
                let name = self.device_name(*device_id);
                self.notify(
                    NoticeLevel::Error,
                    format!("{name}: {message}"),
                    Some(*device_id),
                );
                saved
            }
            ManagerEvent::StreamWarning { device_id, message } => {
                if let Some(info) = self.streams.get_mut(device_id) {
                    info.degraded = true;
                    info.warning = Some(message.clone());
                }
                self.notify(NoticeLevel::Warning, message.clone(), Some(*device_id));
                false
            }
            ManagerEvent::StreamStopped { device_id, reason } => {
                let quality = if self.streams.get(device_id).is_some_and(|s| s.degraded) {
                    Quality::Fallback
                } else {
                    Quality::Ok
                };
                let saved = self.close_session(*device_id, quality);
                // A failure stays on the row until the next attempt.
                if self
                    .streams
                    .get(device_id)
                    .is_some_and(|s| s.status.is_active())
                {
                    self.streams.remove(device_id);
                }
                if let Some(reason) = reason {
                    let name = self.device_name(*device_id);
                    self.notify(
                        NoticeLevel::Info,
                        format!("{name} stopped: {reason}"),
                        Some(*device_id),
                    );
                }
                if self.lost.remove(device_id) {
                    self.devices.remove(device_id);
                    self.streams.remove(device_id);
                }
                saved
            }
            ManagerEvent::DiscoveryError { protocol, message } => {
                self.notify(
                    NoticeLevel::Warning,
                    format!("{protocol} discovery: {message}"),
                    None,
                );
                false
            }
            ManagerEvent::ReceiverIncoming {
                receiver_id,
                protocol,
                remote,
                confirm_within,
            } => {
                self.receiver.protocols.insert(*receiver_id, protocol);
                self.receiver.remotes.insert(*receiver_id, remote.id);
                if let Some(name) = &remote.name {
                    self.receiver.senders.insert(*receiver_id, name.clone());
                }
                if let Some(confirm_within) = confirm_within {
                    self.receiver.incoming.push(IncomingRequest {
                        receiver_id: *receiver_id,
                        sender: remote
                            .name
                            .clone()
                            .unwrap_or_else(|| remote.addr.to_string()),
                        protocol,
                        addr: remote.addr.to_string(),
                        confirm_within: *confirm_within,
                    });
                }
                false
            }
            ManagerEvent::ReceiverStarted {
                receiver_id,
                remote,
                ..
            } => {
                self.receiver
                    .incoming
                    .retain(|r| r.receiver_id != *receiver_id);
                self.receiver.live.insert(
                    *receiver_id,
                    remote
                        .name
                        .clone()
                        .unwrap_or_else(|| remote.addr.to_string()),
                );
                false
            }
            ManagerEvent::ReceiverStopped { receiver_id } => {
                self.receiver.forget(*receiver_id);
                false
            }
            ManagerEvent::ReceiverStateChanged { receiver_id, state } => {
                if matches!(state, PlaybackState::Playing) {
                    self.receiver.playing.insert(*receiver_id);
                } else {
                    self.receiver.playing.remove(receiver_id);
                }
                false
            }
            ManagerEvent::ReceiverError {
                receiver_id,
                message,
            } => {
                self.receiver.forget(*receiver_id);
                self.notify(
                    NoticeLevel::Error,
                    format!("Incoming cast failed: {message}"),
                    None,
                );
                false
            }
            ManagerEvent::ReceiverPin { receiver_id, pin } => {
                self.receiver.pin = pin.as_ref().map(|pin| PinRequest {
                    receiver_id: *receiver_id,
                    pin: pin.clone(),
                    sender: self.receiver.senders.get(receiver_id).cloned(),
                });
                false
            }
            ManagerEvent::PairingRequired { .. } => false,
        }
    }

    /// Log the session of `device_id` if one ran. Returns whether one
    /// was recorded.
    fn close_session(&mut self, device_id: Uuid, quality: Quality) -> bool {
        // A start refused because this stream was running never got its
        // `StreamStarting`.
        self.audio_only_starts.remove(&device_id);
        let Some(info) = self.streams.get(&device_id) else {
            return false;
        };
        let Some(since) = info.since else {
            return false;
        };
        let Some(device) = self.devices.get(&device_id) else {
            return false;
        };
        let record = SessionRecord {
            started: info.started_at,
            device: self.display_name(device),
            protocol: protocol_label(device.protocol).to_owned(),
            codec: session_codec(device, info.content),
            duration_secs: since.elapsed().as_secs(),
            quality,
        };
        self.library.record(record);
        true
    }

    /// Route a pairing challenge: a PIN or password goes to the dialog,
    /// the rest is answered here.
    pub fn pairing_prompt(
        &self,
        device_id: Uuid,
        challenge: &PairingChallenge,
        respond: &PairingResponder,
    ) -> Option<UiCommand> {
        match challenge {
            PairingChallenge::Pin { digits } => Some(UiCommand::PairingPrompt {
                device_name: self.device_name(device_id),
                secret: pairing::Secret::Pin { digits: *digits },
                respond: respond.clone(),
            }),
            PairingChallenge::None => {
                pairing::answer(respond, PairingResponse::Confirmed);
                None
            }
            PairingChallenge::Credential { rejected } => Some(UiCommand::PairingPrompt {
                device_name: self.device_name(device_id),
                secret: pairing::Secret::Password {
                    rejected: *rejected,
                },
                respond: respond.clone(),
            }),
        }
    }
}

/// Human protocol name for a discovery protocol id.
#[must_use]
pub fn protocol_label(protocol: &str) -> &'static str {
    match protocol {
        "chromecast" => "Chromecast",
        "airplay" => "AirPlay 2",
        "miracast" => "Miracast",
        _ => "Cast",
    }
}

/// Two-letter tile code for a protocol (`CC`, `AP`, `MC`).
#[must_use]
pub fn protocol_code(protocol: &str) -> &'static str {
    match protocol {
        "chromecast" => "CC",
        "airplay" => "AP",
        "miracast" => "MC",
        _ => "··",
    }
}

/// Codec pair a session to `device` runs with, as the log shows it.
fn session_codec(device: &Device, content: CastContent) -> String {
    let audio = match device.protocol {
        "miracast" => "LPCM",
        _ => "AAC",
    };
    match content {
        CastContent::Screen => format!("H.264 · {audio}"),
        CastContent::AudioOnly => format!("Audio only · {audio}"),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn repeated_notices_collapse_into_one() {
        let mut state = AppState::default();
        state.notify(NoticeLevel::Error, "boom", None);
        state.notify(NoticeLevel::Error, "boom", None);
        assert_eq!(state.notices.len(), 1);
        assert_eq!(state.notices[0].repeats, 2);
    }

    #[test]
    fn notices_keep_only_the_newest() {
        let mut state = AppState::default();
        for i in 0..5 {
            state.notify(NoticeLevel::Info, format!("n{i}"), None);
        }
        assert_eq!(state.notices.len(), MAX_NOTICES);
        assert_eq!(state.notices[0].text, "n2");
    }

    fn incoming(confirm_within: Option<Duration>) -> (ManagerEvent, Uuid, Uuid) {
        let receiver_id = Uuid::new_v4();
        let remote_id = Uuid::new_v4();
        let event = ManagerEvent::ReceiverIncoming {
            receiver_id,
            protocol: "airplay",
            remote: ferricast::RemoteSender {
                id: remote_id,
                addr: std::net::IpAddr::from([192, 168, 1, 20]),
                name: Some("Sergio's Mac".into()),
            },
            confirm_within,
        };
        (event, receiver_id, remote_id)
    }

    #[test]
    fn only_senders_waiting_for_an_answer_raise_the_confirm_card() {
        let mut state = AppState::default();
        let (accepted, _, remote) = incoming(None);
        state.apply(&accepted);
        assert!(state.receiver.incoming.is_empty());
        assert!(state.receiver.session_of(remote).is_some());

        let (waiting, id, _) = incoming(Some(Duration::from_secs(15)));
        state.apply(&waiting);
        assert_eq!(state.receiver.incoming.len(), 1);
        assert_eq!(state.receiver.incoming[0].sender, "Sergio's Mac");
        state.apply(&ManagerEvent::ReceiverStopped { receiver_id: id });
        assert!(state.receiver.incoming.is_empty());
        assert!(!state.receiver.remotes.contains_key(&id));
    }

    #[test]
    fn playing_state_rerenders_only_when_it_flips() {
        let mut state = AppState::default();
        let (event, id, _) = incoming(None);
        state.apply(&event);
        let playing = ManagerEvent::ReceiverStateChanged {
            receiver_id: id,
            state: PlaybackState::Playing,
        };
        assert_eq!(state.channels_for(&playing), vec![AppChannel::Receiver]);
        state.apply(&playing);
        assert!(state.channels_for(&playing).is_empty());
        let paused = ManagerEvent::ReceiverStateChanged {
            receiver_id: id,
            state: PlaybackState::Paused,
        };
        assert_eq!(state.channels_for(&paused), vec![AppChannel::Receiver]);
        state.apply(&paused);
        assert!(!state.receiver.playing.contains(&id));
    }

    #[test]
    fn a_pin_names_its_sender_and_goes_with_the_session() {
        let mut state = AppState::default();
        let (event, id, _) = incoming(None);
        state.apply(&event);
        let pin = ManagerEvent::ReceiverPin {
            receiver_id: id,
            pin: Some("4821".to_owned()),
        };
        assert_eq!(state.channels_for(&pin), vec![AppChannel::Receiver]);
        state.apply(&pin);
        let shown = state.receiver.pin.clone().expect("the PIN is shown");
        assert_eq!(
            (shown.pin.as_str(), shown.sender.as_deref()),
            ("4821", Some("Sergio's Mac"))
        );
        state.apply(&ManagerEvent::ReceiverStopped { receiver_id: id });
        assert_eq!(state.receiver.pin, None);
    }

    fn chromecast() -> Device {
        Device {
            id: Uuid::new_v4(),
            name: "Living room".to_owned(),
            protocol: "chromecast",
            protocol_icon: bytes::Bytes::new(),
            addresses: std::net::SocketAddr::from(([10, 0, 0, 2], 8009)).into(),
            model: None,
            capabilities: DeviceCapabilities::default(),
            metadata: HashMap::new(),
        }
    }

    /// Runs one stream of `device` start to stop.
    fn cast_once(state: &mut AppState, device: &Device) {
        let device_id = device.id;
        state.apply(&ManagerEvent::StreamStarting { device_id });
        state.apply(&ManagerEvent::StreamStarted {
            device_id,
            device_name: device.name.clone(),
        });
        state.apply(&ManagerEvent::StreamStopped {
            device_id,
            reason: None,
        });
    }

    #[test]
    fn audio_only_casts_are_logged_as_audio_only() {
        let mut state = AppState::default();
        let device = chromecast();
        state.apply(&ManagerEvent::DeviceFound(device.clone()));

        state.audio_only_starts.insert(device.id);
        cast_once(&mut state, &device);
        assert!(state.audio_only_starts.is_empty());
        assert_eq!(state.library.sessions[0].codec, "Audio only · AAC");

        cast_once(&mut state, &device);
        assert_eq!(state.library.sessions[0].codec, "H.264 · AAC");
    }

    #[test]
    fn the_library_sets_what_a_cast_sends_by_default() {
        let mut state = AppState::default();
        let device = chromecast();
        state.apply(&ManagerEvent::DeviceFound(device.clone()));
        assert_eq!(state.default_content(device.id), CastContent::Screen);
        state
            .library
            .known_mut(&AppState::key_of(&device), &device.name, device.protocol)
            .audio_only = true;
        assert_eq!(state.default_content(device.id), CastContent::AudioOnly);
        assert_eq!(state.default_content(Uuid::new_v4()), CastContent::Screen);
    }

    #[test]
    fn protocol_codes_match_the_avatar_tiles() {
        assert_eq!(protocol_code("chromecast"), "CC");
        assert_eq!(protocol_code("airplay"), "AP");
        assert_eq!(protocol_code("miracast"), "MC");
    }
}
