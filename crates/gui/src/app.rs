use ferricast::prelude::*;
use ferricast::{ManagerEvent, PairingChallenge, PairingResponse};
use freya::{
    prelude::*,
    radio::{RadioChannel, RadioStation, use_radio},
};
use std::cell::RefCell;
use std::collections::{HashMap, HashSet};
use std::rc::Rc;
use std::sync::Arc;
use uuid::Uuid;

#[cfg(target_os = "linux")]
use crate::daemon::PickerRequest;
use crate::pairing::{self, PairingResponder};
use crate::picker;
use crate::receiver_window;

/// Request to spawn a receiver window for an incoming transmission.
/// Pumped from the manager's sink factory to the App's render loop
/// (which holds `Platform`) over a tokio mpsc — same shape the picker
/// uses to bridge daemon → UI.
///
/// Carries the `rx` halves of the per-session video / audio
/// channels: the sink (manager-side) holds the `tx`, the window
/// (Freya-side) holds the `rx`. One window per session.
pub struct ReceiverWindowReq {
    pub remote: ferricast::RemoteSender,
    pub info: ferricast::MediaInfo,
    pub counters: Arc<receiver_window::ReceiverCounters>,
    pub video_rx: receiver_window::VideoReceiver,
    pub audio_rx: tokio::sync::mpsc::Receiver<receiver_window::AudioBuf>,
}

/// Work for the App's window listener (it owns `Platform`).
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

/// Where a device's stream is. Devices without an entry are idle.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum StreamStatus {
    Starting,
    Streaming,
    Reconnecting { attempt: u32 },
    Failed(String),
}

impl StreamStatus {
    /// A stream exists in the manager (clicking the card stops it).
    pub fn is_active(&self) -> bool {
        match self {
            StreamStatus::Starting
            | StreamStatus::Streaming
            | StreamStatus::Reconnecting { .. } => true,
            StreamStatus::Failed(_) => false,
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum NoticeLevel {
    Info,
    Warning,
    Error,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Notice {
    pub id: u64,
    pub level: NoticeLevel,
    pub text: String,
    /// How many times in a row the same notice was raised.
    pub repeats: u32,
}

/// Notices kept on screen; older ones are dropped.
const MAX_NOTICES: usize = 4;

#[derive(Default)]
pub struct AppState {
    pub devices: HashMap<Uuid, Device>,
    /// Devices discovery lost while they still had a stream; their
    /// card stays (so the stream can be stopped) until it ends.
    pub lost: HashSet<Uuid>,
    pub streams: HashMap<Uuid, StreamStatus>,
    pub notices: Vec<Notice>,
    next_notice: u64,
}

impl AppState {
    pub fn notify(&mut self, level: NoticeLevel, text: impl Into<String>) {
        let text = text.into();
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
            repeats: 1,
        });
        let excess = self.notices.len().saturating_sub(MAX_NOTICES);
        self.notices.drain(..excess);
    }

    pub fn dismiss(&mut self, id: u64) {
        self.notices.retain(|n| n.id != id);
    }

    /// Whether folding `event` in would change what the main window
    /// shows. Events that change nothing must not re-render it: a
    /// casting app on the LAN produces them every second or so.
    pub fn changed_by(&self, event: &ManagerEvent) -> bool {
        match event {
            ManagerEvent::DeviceFound(device) => {
                self.lost.contains(&device.id) || self.devices.get(&device.id) != Some(device)
            }
            ManagerEvent::DeviceLost(id) => self.devices.contains_key(id),
            ManagerEvent::PairingRequired { .. }
            | ManagerEvent::ReceiverIncoming { .. }
            | ManagerEvent::ReceiverPin { .. }
            | ManagerEvent::ReceiverStarted { .. }
            | ManagerEvent::ReceiverStateChanged { .. }
            | ManagerEvent::ReceiverStopped { .. } => false,
            ManagerEvent::StreamStarting { .. }
            | ManagerEvent::StreamStarted { .. }
            | ManagerEvent::StreamReconnecting { .. }
            | ManagerEvent::StreamError { .. }
            | ManagerEvent::StreamWarning { .. }
            | ManagerEvent::StreamStopped { .. }
            | ManagerEvent::DiscoveryError { .. }
            | ManagerEvent::ReceiverError { .. } => true,
        }
    }

    fn device_name(&self, id: Uuid) -> String {
        self.devices
            .get(&id)
            .map_or_else(|| id.to_string(), |d| d.name.clone())
    }

    /// Fold a manager event into the UI state.
    pub fn apply(&mut self, event: &ManagerEvent) {
        match event {
            ManagerEvent::DeviceFound(device) => {
                self.lost.remove(&device.id);
                self.devices.insert(device.id, device.clone());
            }
            ManagerEvent::DeviceLost(id) => {
                if self.streams.get(id).is_some_and(StreamStatus::is_active) {
                    self.lost.insert(*id);
                } else {
                    self.devices.remove(id);
                    self.streams.remove(id);
                }
            }
            ManagerEvent::StreamStarting { device_id } => {
                self.streams.insert(*device_id, StreamStatus::Starting);
            }
            ManagerEvent::StreamStarted { device_id, .. } => {
                self.streams.insert(*device_id, StreamStatus::Streaming);
            }
            ManagerEvent::StreamReconnecting {
                device_id,
                attempt,
                reason,
            } => {
                self.streams
                    .insert(*device_id, StreamStatus::Reconnecting { attempt: *attempt });
                if *attempt == 1 {
                    let name = self.device_name(*device_id);
                    self.notify(
                        NoticeLevel::Warning,
                        format!("Lost {name}, reconnecting: {reason}"),
                    );
                }
            }
            ManagerEvent::StreamError { device_id, message } => {
                self.streams
                    .insert(*device_id, StreamStatus::Failed(message.clone()));
                let name = self.device_name(*device_id);
                self.notify(NoticeLevel::Error, format!("{name}: {message}"));
            }
            ManagerEvent::StreamWarning { device_id, message } => {
                let name = self.device_name(*device_id);
                self.notify(NoticeLevel::Warning, format!("{name}: {message}"));
            }
            ManagerEvent::StreamStopped { device_id, reason } => {
                // A failure stays visible on the card until the next
                // attempt.
                if self
                    .streams
                    .get(device_id)
                    .is_some_and(StreamStatus::is_active)
                {
                    self.streams.remove(device_id);
                }
                if let Some(reason) = reason {
                    let name = self.device_name(*device_id);
                    self.notify(NoticeLevel::Info, format!("{name} stopped: {reason}"));
                }
                if self.lost.remove(device_id) {
                    self.devices.remove(device_id);
                    self.streams.remove(device_id);
                }
            }
            ManagerEvent::DiscoveryError { protocol, message } => {
                self.notify(
                    NoticeLevel::Warning,
                    format!("{protocol} discovery: {message}"),
                );
            }
            ManagerEvent::ReceiverError { message, .. } => {
                self.notify(
                    NoticeLevel::Error,
                    format!("Incoming cast failed: {message}"),
                );
            }
            ManagerEvent::PairingRequired { .. }
            | ManagerEvent::ReceiverIncoming { .. }
            | ManagerEvent::ReceiverPin { .. }
            | ManagerEvent::ReceiverStarted { .. }
            | ManagerEvent::ReceiverStateChanged { .. }
            | ManagerEvent::ReceiverStopped { .. } => {}
        }
    }

    /// Route a pairing challenge: a PIN or password goes to the dialog,
    /// the rest is answered here.
    pub fn pairing_prompt(
        &mut self,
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

#[derive(PartialEq, Eq, Clone, Debug, Copy, Hash)]
pub enum AppChannel {
    Devices,
    Streaming,
    Notices,
}

impl RadioChannel<AppState> for AppChannel {
    // The main window reads every part of the state, and one manager
    // event can touch devices, streams and notices at once.
    fn derive_channel(self, _state: &AppState) -> Vec<Self> {
        vec![
            AppChannel::Devices,
            AppChannel::Streaming,
            AppChannel::Notices,
        ]
    }
}

/// The manager shared by the window, the picker and, on Linux, the
/// D-Bus service. Stream and discovery calls take the read lock and run
/// concurrently (the manager locks internally); the write lock is only
/// for receiver start-up and shutdown.
pub type SharedManager = Arc<tokio::sync::RwLock<StreamManager>>;

pub struct FerricastApp {
    pub stream_manager: SharedManager,
    pub radio_station: RadioStation<AppState, AppChannel>,
    /// Theme the window renders with. Comes from the persisted
    /// `general.theme` at boot; resolved against the OS preference.
    pub theme_mode: crate::theme::ThemeMode,
    /// Receiver for picker requests coming from the daemon's
    /// D-Bus path (e.g. `--background` mode where there's no
    /// in-process share button to trigger the picker). Wrapped in
    /// `Rc<RefCell<Option<_>>>` because `App::render` only sees
    /// `&self` and the receiver isn't `Clone` — the first render
    /// `.take()`s it and starts the listener task.
    #[cfg(target_os = "linux")]
    pub picker_req_rx: Rc<RefCell<Option<tokio::sync::mpsc::Receiver<PickerRequest>>>>,
    /// Receiver-window requests from the pump. Same one-shot-take
    /// pattern as the picker requests.
    pub receiver_req_rx: Rc<RefCell<Option<tokio::sync::mpsc::Receiver<ReceiverWindowReq>>>>,
    /// Pairing prompts and receiver lifecycle, same pattern.
    pub ui_cmd_rx: Rc<RefCell<Option<tokio::sync::mpsc::Receiver<UiCommand>>>>,
}

impl App for FerricastApp {
    fn render(&self) -> impl IntoElement {
        let stream_manager = self.stream_manager.clone();
        use_provide_context(|| self.radio_station);

        let devices_radio = use_radio::<AppState, AppChannel>(AppChannel::Devices);
        let streaming_radio = use_radio::<AppState, AppChannel>(AppChannel::Streaming);
        let mut notices_radio = use_radio::<AppState, AppChannel>(AppChannel::Notices);
        let binding = devices_radio.read();

        // `Platform::get()` consumes a root context that's only valid
        // from inside a component body.
        let platform = Platform::get();

        // Picker-request listener: drive the daemon→freya channel
        // exactly once, on first mount, and answer each D-Bus
        // `StartStream` that needs a source with the user's pick.
        #[cfg(target_os = "linux")]
        {
            let picker_req_rx_init = self.picker_req_rx.clone();
            let picker_platform = platform.clone();
            use_hook(move || {
                if let Some(mut rx) = picker_req_rx_init.borrow_mut().take() {
                    let platform = picker_platform;
                    spawn(async move {
                        while let Some(req) = rx.recv().await {
                            tracing::debug!(
                                device_id = ?req.device_id,
                                "daemon picker request — opening picker window"
                            );
                            let (picked_tx, picked_rx) = tokio::sync::oneshot::channel();
                            picker::pick_source(platform.clone(), picked_tx);
                            let _ = req.reply.send(picked_rx.await.ok().flatten());
                        }
                    });
                }
            });
        }

        // Window listener: receiver windows (one per incoming session,
        // closed when that session ends) and pairing prompts.
        let receiver_req_rx_init = self.receiver_req_rx.clone();
        let ui_cmd_rx_init = self.ui_cmd_rx.clone();
        let window_platform = platform.clone();
        use_hook(move || {
            let windows_rx = receiver_req_rx_init.borrow_mut().take();
            let cmd_rx = ui_cmd_rx_init.borrow_mut().take();
            if let (Some(windows_rx), Some(cmd_rx)) = (windows_rx, cmd_rx) {
                spawn(run_window_listener(window_platform, windows_rx, cmd_rx));
            }
        });

        let notices = notices_radio.read().notices.clone();

        let mut cards: Vec<(Uuid, Device)> = binding
            .devices
            .iter()
            .map(|(id, d)| (*id, d.clone()))
            .collect();
        cards.sort_by(|a, b| a.1.name.cmp(&b.1.name));

        let palette = crate::theme::palette(crate::theme::resolve(self.theme_mode, true));
        let device_count = binding.devices.len();
        let streaming_now = streaming_radio.read().streams.len();

        let section_state = use_state::<HomeSection>(HomeSection::default);
        let current_section = *section_state.read();

        rect()
            .expanded()
            .background(palette_rgb(palette.bg_canvas))
            .horizontal()
            .content(Content::Flex)
            .child(sidebar(&palette, section_state, device_count, streaming_now))
            .child(
                rect()
                    .width(Size::flex(1.))
                    .height(Size::fill())
                    .vertical()
                    .content(Content::Flex)
                    .child(match current_section {
                        HomeSection::Devices => devices_body(
                            &palette,
                            platform.clone(),
                            stream_manager.clone(),
                            notices_radio,
                            &binding,
                            &streaming_radio,
                            cards,
                        ),
                        HomeSection::Settings => crate::settings::settings_body(&palette),
                    })
                    .maybe_child((!notices.is_empty()).then(|| {
                        rect()
                            .width(Size::fill())
                            .padding(Gaps::new(0., 32., 16., 32.))
                            .vertical()
                            .spacing(6.)
                            .children(notices.into_iter().map(|notice| {
                                let id = notice.id;
                                notice_banner(&palette, notice, move || {
                                    notices_radio.write().dismiss(id);
                                })
                            }))
                    })),
            )
    }
}

/// Which top-level section the home window shows. Matches the design's
/// sidebar nav (Devices | Settings as a tab, not a separate window).
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum HomeSection {
    #[default]
    Devices,
    Settings,
}

#[expect(
    clippy::needless_pass_by_value,
    reason = "Platform / SharedManager are cloned into every DeviceCard's closures"
)]
fn devices_body(
    p: &crate::theme::Palette,
    platform: Platform,
    stream_manager: SharedManager,
    mut notices_radio: freya::radio::Radio<AppState, AppChannel>,
    binding: &AppState,
    streaming_radio: &freya::radio::Radio<AppState, AppChannel>,
    cards: Vec<(Uuid, Device)>,
) -> Rect {
    let device_count = binding.devices.len();
    let devices_empty = binding.devices.is_empty();
    let lost = binding.lost.clone();
    let streaming_radio = *streaming_radio;
    rect()
        .width(Size::fill())
        .height(Size::flex(1.))
        .padding(Gaps::new(24., 32., 24., 32.))
        .vertical()
        .spacing(16.)
        .content(Content::Flex)
        .child(section_header(p, device_count))
        .child(
            rect()
                .width(Size::fill())
                .height(Size::flex(1.))
                .maybe_child(devices_empty.then(|| empty_state(p)))
                .maybe(!devices_empty, |r| {
                    r.child(
                        ScrollView::new()
                            .expanded()
                            .direction(Direction::Vertical)
                            .children(cards.into_iter().map(|(device_id, device)| {
                                let status = streaming_radio
                                    .read()
                                    .streams
                                    .get(&device_id)
                                    .cloned();
                                let lost = lost.contains(&device_id);
                                let sm = stream_manager.clone();
                                let palette_copy = *p;
                                DeviceCard {
                                    device,
                                    status,
                                    lost,
                                    palette: palette_copy,
                                    on_request_picker: Rc::new({
                                        let sm = sm.clone();
                                        let platform = platform.clone();
                                        move || {
                                            picker::open_picker(
                                                platform.clone(),
                                                sm.clone(),
                                                device_id,
                                                move |e| {
                                                    notices_radio
                                                        .write()
                                                        .notify(NoticeLevel::Error, e);
                                                },
                                            );
                                        }
                                    }),
                                    on_stop: Rc::new(move || {
                                        let sm = sm.clone();
                                        tokio::spawn(async move {
                                            let sm = sm.read().await;
                                            if let Err(e) = sm.stop_stream(device_id).await {
                                                tracing::error!(
                                                    %e, ?device_id, "stop_stream"
                                                );
                                            }
                                        });
                                    }),
                                    key: DiffKey::default(),
                                }
                                .key(device_id)
                            })),
                    )
                }),
        )
}

/// Convert a semantic colour into the tuple Freya accepts.
#[inline]
fn palette_rgb(c: crate::theme::Rgb) -> (u8, u8, u8) {
    c.into()
}

/// Avatar chip: 40×40 rounded square, holds a two-letter glyph from the
/// device name. Idle devices render on `bg_surface_alt` with
/// `fg_default`; while casting, the chip flips to `accent` +
/// `fg_on_accent` (per win.A `d.0/g`).
fn avatar_chip(p: &crate::theme::Palette, name: &str, casting: bool) -> Rect {
    let glyph: String = name
        .split_whitespace()
        .filter_map(|w| w.chars().next())
        .take(2)
        .collect::<String>()
        .to_uppercase();
    let (bg, fg) = if casting {
        (p.accent, p.fg_on_accent)
    } else {
        (p.bg_surface_alt, p.fg_default)
    };
    rect()
        .width(Size::px(40.))
        .height(Size::px(40.))
        .corner_radius(8.)
        .background(palette_rgb(bg))
        .center()
        .child(
            label()
                .text(if glyph.is_empty() {
                    "··".to_owned()
                } else {
                    glyph
                })
                .font_size(11.)
                .color(palette_rgb(fg)),
        )
}

/// Empty state card (win.B): 996-wide block with a title + sub + CTA.
/// `bg.surfaceAlt` radius 12. Copy follows `design/DESIGN.md` voice
/// (short, no caveats).
fn empty_state(p: &crate::theme::Palette) -> Rect {
    rect()
        .width(Size::fill())
        .height(Size::px(200.))
        .background(palette_rgb(p.bg_surface_alt))
        .corner_radius(12.)
        .padding(Gaps::new(24., 24., 24., 24.))
        .vertical()
        .spacing(8.)
        .child(
            label()
                .text("Searching your network…")
                .font_size(15.)
                .color(palette_rgb(p.fg_default)),
        )
        .child(
            label()
                .text(
                    "mDNS, Bonjour and SSDP are active. Some devices take 5–30 s.",
                )
                .font_size(13.)
                .color(palette_rgb(p.fg_muted)),
        )
}

/// Opens receiver windows and pairing prompts; closes a receiver's
/// window when its session ends.
async fn run_window_listener(
    platform: Platform,
    mut windows_rx: tokio::sync::mpsc::Receiver<ReceiverWindowReq>,
    mut cmd_rx: tokio::sync::mpsc::Receiver<UiCommand>,
) {
    let mut windows: HashMap<Uuid, freya::winit::window::WindowId> = HashMap::new();
    let mut sessions: HashMap<Uuid, Uuid> = HashMap::new();
    let mut pins: HashMap<Uuid, freya::winit::window::WindowId> = HashMap::new();
    loop {
        tokio::select! {
            // Window requests first: a session's end must not be
            // handled before its window exists.
            biased;
            req = windows_rx.recv() => {
                let Some(req) = req else { break };
                tracing::info!(
                    sender = %req.remote.addr,
                    audio = req.info.audio.is_some(),
                    video = req.info.video.is_some(),
                    "opening receiver window"
                );
                let remote_id = req.remote.id;
                let wid = receiver_window::open_receiver_window(
                    platform.clone(),
                    req.remote,
                    req.info,
                    req.counters,
                    req.video_rx,
                    req.audio_rx,
                )
                .await;
                if let Some(old) = windows.insert(remote_id, wid) {
                    platform.close_window(old);
                }
            }
            cmd = cmd_rx.recv() => match cmd {
                None => break,
                Some(UiCommand::PairingPrompt { device_name, secret, respond }) => {
                    pairing::open_pairing_dialog(platform.clone(), device_name, secret, respond);
                }
                Some(UiCommand::ReceiverSession { receiver_id, remote_id }) => {
                    sessions.insert(receiver_id, remote_id);
                }
                Some(UiCommand::ReceiverPin { receiver_id, pin }) => {
                    if let Some(old) = pins.remove(&receiver_id) {
                        platform.close_window(old);
                    }
                    if let Some(pin) = pin {
                        let wid = pairing::open_pin_window(&platform, pin).await;
                        pins.insert(receiver_id, wid);
                    }
                }
                Some(UiCommand::ReceiverEnded { receiver_id }) => {
                    if let Some(wid) = pins.remove(&receiver_id) {
                        platform.close_window(wid);
                    }
                    if let Some(remote_id) = sessions.remove(&receiver_id)
                        && let Some(wid) = windows.remove(&remote_id)
                    {
                        platform.close_window(wid);
                    }
                }
            },
        }
    }
}

fn notice_banner(
    p: &crate::theme::Palette,
    notice: Notice,
    mut on_dismiss: impl FnMut() + 'static,
) -> Rect {
    let border = match notice.level {
        NoticeLevel::Info => p.accent,
        NoticeLevel::Warning => p.signal_warn,
        NoticeLevel::Error => p.signal_error,
    };
    rect()
        .key(notice.id)
        .width(Size::fill())
        .background(palette_rgb(p.bg_surface_alt))
        .corner_radius(8.)
        .border(Border::new().fill(palette_rgb(border)).width(1.))
        .padding(Gaps::new(10., 14., 10., 14.))
        .on_press(move |_| on_dismiss())
        .child(
            label()
                .text(if notice.repeats > 1 {
                    format!("{} (×{})", notice.text, notice.repeats)
                } else {
                    notice.text
                })
                .font_size(13.)
                .color(palette_rgb(p.fg_default)),
        )
}

// --- DeviceCard component ---

#[derive(Clone)]
struct DeviceCard {
    device: Device,
    status: Option<StreamStatus>,
    /// Discovery no longer sees the device; the card stays while its
    /// stream runs.
    lost: bool,
    palette: crate::theme::Palette,
    /// Open the picker in a separate top-level window.
    on_request_picker: Rc<dyn Fn()>,
    /// Stop (or cancel the start of) the device's stream.
    on_stop: Rc<dyn Fn()>,
    key: DiffKey,
}

impl KeyExt for DeviceCard {
    fn key_mut(&mut self) -> &mut DiffKey {
        &mut self.key
    }
}

impl PartialEq for DeviceCard {
    fn eq(&self, other: &Self) -> bool {
        self.device == other.device
            && self.status == other.status
            && self.lost == other.lost
            && self.palette == other.palette
    }
}

impl DeviceCard {
    /// Second line under the device name. The bool at the end is
    /// `monospace?` — only the live-stream lines read as code (per
    /// win.A `d.0/m` `Casting · 02:14` in `JetBrains Mono`).
    fn status_line(&self) -> (String, (u8, u8, u8), bool) {
        let p = &self.palette;
        let muted = palette_rgb(p.fg_muted);
        match &self.status {
            None => (protocol_label(self.device.protocol).to_owned(), muted, false),
            Some(StreamStatus::Starting) => ("Starting…".into(), muted, true),
            Some(StreamStatus::Streaming) if self.lost => (
                "Streaming · device no longer announced".into(),
                palette_rgb(p.signal_warn),
                true,
            ),
            Some(StreamStatus::Streaming) => (
                "Casting".into(),
                palette_rgb(p.accent),
                true,
            ),
            Some(StreamStatus::Reconnecting { attempt }) => (
                format!("Reconnecting · attempt {attempt}"),
                palette_rgb(p.signal_warn),
                true,
            ),
            Some(StreamStatus::Failed(message)) => (
                format!("Failed · {message}"),
                palette_rgb(p.signal_error),
                false,
            ),
        }
    }
}

/// Protocol → human label (per win.A `d.*/m` lines: `Miracast · WiFi
/// Direct`, `AirPlay 2`, `Chromecast`, `ferricast receiver`).
fn protocol_label(protocol: &'static str) -> &'static str {
    match protocol {
        "chromecast" => "Chromecast",
        "airplay" => "AirPlay 2",
        "miracast" => "Miracast · WiFi Direct",
        "ferricast" => "ferricast receiver",
        other => other,
    }
}

impl Component for DeviceCard {
    fn render(&self) -> impl IntoElement {
        let p = &self.palette;
        let active = self.status.as_ref().is_some_and(StreamStatus::is_active);
        let streaming = matches!(self.status, Some(StreamStatus::Streaming));
        let failed = matches!(self.status, Some(StreamStatus::Failed(_)));
        let on_request_picker = self.on_request_picker.clone();
        let on_stop = self.on_stop.clone();
        let (status_text, status_color, status_mono) = self.status_line();

        let (border_color, border_w) = match &self.status {
            Some(StreamStatus::Failed(_)) => (p.signal_error, 2.),
            _ if streaming => (p.accent, 2.),
            _ if active => (p.signal_warn, 2.),
            _ => (p.border, 1.),
        };
        let avatar = avatar_chip(p, &self.device.name, streaming);
        let action_label = if active { "Stop" } else { "Cast" };
        let action_filled = streaming;
        let action_disabled = failed;

        rect()
            .width(Size::fill())
            .height(Size::px(72.))
            .background(palette_rgb(p.bg_surface))
            .corner_radius(10.)
            .border(Border::new().fill(palette_rgb(border_color)).width(border_w))
            .padding(Gaps::new(0., 16., 0., 16.))
            .cross_align(Alignment::center())
            .horizontal()
            .content(Content::Flex)
            .spacing(16.)
            .child(avatar)
            .child(
                rect()
                    .width(Size::flex(1.))
                    .vertical()
                    .spacing(4.)
                    .child(
                        label()
                            .text(self.device.name.clone())
                            .font_size(15.)
                            .max_lines(1)
                            .text_overflow(TextOverflow::Ellipsis)
                            .color(palette_rgb(p.fg_default)),
                    )
                    .child(
                        label()
                            .text(status_text)
                            .font_size(12.)
                            .max_lines(1)
                            .text_overflow(TextOverflow::Ellipsis)
                            .font_family(if status_mono {
                                "JetBrains Mono"
                            } else {
                                "Inter"
                            })
                            .color(status_color),
                    ),
            )
            .child(action_button(
                p,
                action_label,
                action_filled,
                action_disabled,
                {
                    let on_request_picker = on_request_picker.clone();
                    let on_stop = on_stop.clone();
                    move || {
                        if action_disabled {
                            return;
                        }
                        if active {
                            (on_stop)();
                        } else {
                            (on_request_picker)();
                        }
                    }
                },
            ))
    }
}

/// Rounded button used for the right-side action on a `DeviceCard` and
/// in a few other spots. `filled` = accent background with
/// `fg_on_accent`; `disabled` = surface-alt background with
/// `signal.error` text (matches win.A `d.5/cast` "No encoder").
fn action_button(
    p: &crate::theme::Palette,
    label_text: &'static str,
    filled: bool,
    disabled: bool,
    mut on_click: impl FnMut() + 'static,
) -> Rect {
    let (bg, fg, border) = if disabled {
        (p.bg_surface_alt, p.signal_error, p.bg_surface_alt)
    } else if filled {
        (p.accent, p.fg_on_accent, p.accent)
    } else {
        (p.bg_surface, p.fg_default, p.border)
    };
    rect()
        .width(Size::px(96.))
        .height(Size::px(32.))
        .corner_radius(8.)
        .background(palette_rgb(bg))
        .border(Border::new().fill(palette_rgb(border)).width(1.))
        .center()
        .on_press(move |_| on_click())
        .child(
            label()
                .text(label_text)
                .font_size(13.)
                .color(palette_rgb(fg)),
        )
}

/// Left nav, matches win.A `side`. Fixed 220 px wide, 1 px right
/// separator, brand + `cast hub` subtitle, nav rows for each
/// `HomeSection`, status at the bottom.
fn sidebar(
    p: &crate::theme::Palette,
    section_state: State<HomeSection>,
    device_count: usize,
    streaming_count: usize,
) -> Rect {
    let devices_badge = if device_count == 0 {
        String::new()
    } else {
        device_count.to_string()
    };
    let session_line = if streaming_count == 0 {
        "no sessions".to_owned()
    } else if streaming_count == 1 {
        "1 session".to_owned()
    } else {
        format!("{streaming_count} sessions")
    };
    let current = *section_state.read();
    rect()
        .width(Size::px(220.))
        .height(Size::fill())
        .background(palette_rgb(p.bg_canvas))
        .border(Border::right(palette_rgb(p.border), 1.))
        .vertical()
        .content(Content::Flex)
        .padding(Gaps::new(20., 12., 20., 12.))
        .child(
            rect()
                .padding(Gaps::new(0., 8., 0., 8.))
                .vertical()
                .spacing(2.)
                .child(
                    label()
                        .text("ferricast")
                        .font_size(15.)
                        .color(palette_rgb(p.fg_default)),
                )
                .child(
                    label()
                        .text("cast hub")
                        .font_size(11)
                        .color(palette_rgb(p.fg_muted)),
                ),
        )
        .child(
            rect()
                .height(Size::px(28.))
                .width(Size::fill()),
        )
        .child(nav_row(
            p,
            "Devices",
            &devices_badge,
            current == HomeSection::Devices,
            {
                let mut s = section_state;
                move || s.set(HomeSection::Devices)
            },
        ))
        .child(nav_row(
            p,
            "Settings",
            "",
            current == HomeSection::Settings,
            {
                let mut s = section_state;
                move || s.set(HomeSection::Settings)
            },
        ))
        .child(rect().width(Size::fill()).height(Size::flex(1.)))
        .child(
            rect()
                .padding(Gaps::new(0., 8., 0., 8.))
                .vertical()
                .spacing(2.)
                .child(
                    label()
                        .text("Listening on LAN")
                        .font_size(11.)
                        .color(palette_rgb(p.fg_muted)),
                )
                .child(
                    label()
                        .text(session_line)
                        .font_size(11.)
                        .color(palette_rgb(p.fg_subtle)),
                ),
        )
}

/// Sidebar row (win.A `nav.*`): 196×36 pill, `bg.surfaceAlt` when
/// active, blank otherwise. Badge on the right shows the count when
/// non-empty.
fn nav_row(
    p: &crate::theme::Palette,
    text: &'static str,
    badge: &str,
    active: bool,
    mut on_click: impl FnMut() + 'static,
) -> Rect {
    let (bg, fg) = if active {
        (p.bg_surface_alt, p.fg_default)
    } else {
        (p.bg_canvas, p.fg_muted)
    };
    let badge_text = badge.to_owned();
    rect()
        .width(Size::fill())
        .height(Size::px(36.))
        .corner_radius(8.)
        .background(palette_rgb(bg))
        .padding(Gaps::new(0., 12., 0., 12.))
        .horizontal()
        .cross_align(Alignment::center())
        .content(Content::Flex)
        .on_press(move |_| on_click())
        .child(
            label()
                .text(text)
                .font_size(13.)
                .color(palette_rgb(fg)),
        )
        .child(rect().width(Size::flex(1.)))
        .maybe(!badge_text.is_empty(), move |r| {
            r.child(
                label()
                    .text(badge_text.clone())
                    .font_size(11.)
                    .color(palette_rgb(p.fg_muted)),
            )
        })
}

/// Right-pane header (win.A body): H1 "Devices" + "N nearby" sub.
fn section_header(p: &crate::theme::Palette, device_count: usize) -> Rect {
    let sub = match device_count {
        0 => "searching your network".to_owned(),
        1 => "1 nearby".to_owned(),
        n => format!("{n} nearby"),
    };
    rect()
        .width(Size::fill())
        .vertical()
        .spacing(4.)
        .child(
            label()
                .text("Devices")
                .font_size(24.)
                .color(palette_rgb(p.fg_default)),
        )
        .child(
            label()
                .text(sub)
                .font_size(13.)
                .color(palette_rgb(p.fg_muted)),
        )
}

#[cfg(test)]
mod tests {
    use super::*;

    fn device(name: &str) -> Device {
        Device {
            id: Uuid::new_v4(),
            name: name.into(),
            protocol: "chromecast",
            protocol_icon: bytes::Bytes::new(),
            addresses: std::net::SocketAddr::from(([127, 0, 0, 1], 8009)).into(),
            model: None,
            capabilities: DeviceCapabilities::default(),
            metadata: HashMap::new(),
        }
    }

    #[test]
    fn stream_lifecycle_updates_status() {
        let mut s = AppState::default();
        let d = device("tv");
        let id = d.id;
        s.apply(&ManagerEvent::DeviceFound(d));
        s.apply(&ManagerEvent::StreamStarting { device_id: id });
        assert_eq!(s.streams.get(&id), Some(&StreamStatus::Starting));
        s.apply(&ManagerEvent::StreamStarted {
            device_id: id,
            device_name: "tv".into(),
        });
        s.apply(&ManagerEvent::StreamReconnecting {
            device_id: id,
            attempt: 1,
            reason: "gone".into(),
        });
        assert_eq!(
            s.streams.get(&id),
            Some(&StreamStatus::Reconnecting { attempt: 1 })
        );
        assert_eq!(s.notices.len(), 1);
        s.apply(&ManagerEvent::StreamStopped {
            device_id: id,
            reason: None,
        });
        assert!(!s.streams.contains_key(&id));
    }

    #[test]
    fn failure_stays_visible_after_stop() {
        let mut s = AppState::default();
        let d = device("tv");
        let id = d.id;
        s.apply(&ManagerEvent::DeviceFound(d));
        s.apply(&ManagerEvent::StreamError {
            device_id: id,
            message: "boom".into(),
        });
        s.apply(&ManagerEvent::StreamStopped {
            device_id: id,
            reason: None,
        });
        assert_eq!(
            s.streams.get(&id),
            Some(&StreamStatus::Failed("boom".into()))
        );
        assert_eq!(s.notices[0].level, NoticeLevel::Error);
    }

    #[test]
    fn lost_device_keeps_its_card_while_streaming() {
        let mut s = AppState::default();
        let d = device("tv");
        let id = d.id;
        s.apply(&ManagerEvent::DeviceFound(d));
        s.apply(&ManagerEvent::StreamStarted {
            device_id: id,
            device_name: "tv".into(),
        });
        s.apply(&ManagerEvent::DeviceLost(id));
        assert!(s.devices.contains_key(&id));
        assert_eq!(s.streams.get(&id), Some(&StreamStatus::Streaming));
        s.apply(&ManagerEvent::StreamStopped {
            device_id: id,
            reason: Some("other app".into()),
        });
        assert!(!s.devices.contains_key(&id));
        assert_eq!(s.notices.last().map(|n| n.level), Some(NoticeLevel::Info));
    }

    #[test]
    fn idle_lost_device_is_removed() {
        let mut s = AppState::default();
        let d = device("tv");
        let id = d.id;
        s.apply(&ManagerEvent::DeviceFound(d));
        s.apply(&ManagerEvent::DeviceLost(id));
        assert!(s.devices.is_empty());
    }

    #[test]
    fn repeated_notice_is_counted_not_stacked() {
        let mut s = AppState::default();
        s.notify(NoticeLevel::Info, "other");
        for _ in 0..1000 {
            s.apply(&ManagerEvent::ReceiverError {
                receiver_id: Uuid::new_v4(),
                message: "peer closed".into(),
            });
        }
        assert_eq!(s.notices.len(), 2);
        assert_eq!(s.notices[0].text, "other");
        assert_eq!(s.notices[1].repeats, 1000);
    }

    #[test]
    fn churn_events_do_not_touch_the_window_state() {
        let mut s = AppState::default();
        let d = device("tv");
        assert!(s.changed_by(&ManagerEvent::DeviceFound(d.clone())));
        s.apply(&ManagerEvent::DeviceFound(d.clone()));
        assert!(!s.changed_by(&ManagerEvent::DeviceFound(d.clone())));
        let remote = ferricast::RemoteSender {
            id: Uuid::new_v4(),
            addr: std::net::IpAddr::from([192, 168, 0, 2]),
            name: None,
        };
        let receiver_id = Uuid::new_v4();
        assert!(!s.changed_by(&ManagerEvent::ReceiverIncoming {
            receiver_id,
            protocol: "chromecast",
            remote,
        }));
        assert!(!s.changed_by(&ManagerEvent::ReceiverStopped { receiver_id }));
        assert!(!s.changed_by(&ManagerEvent::DeviceLost(Uuid::new_v4())));
        assert!(s.changed_by(&ManagerEvent::DeviceLost(d.id)));
    }

    #[test]
    fn notices_are_capped() {
        let mut s = AppState::default();
        for i in 0..10 {
            s.notify(NoticeLevel::Info, format!("n{i}"));
        }
        assert_eq!(s.notices.len(), MAX_NOTICES);
        assert_eq!(s.notices.last().map(|n| n.text.as_str()), Some("n9"));
        let id = s.notices[0].id;
        s.dismiss(id);
        assert_eq!(s.notices.len(), MAX_NOTICES - 1);
    }

    #[test]
    fn pin_and_password_challenges_go_to_the_dialog() {
        let mut s = AppState::default();
        let (tx, mut rx) = tokio::sync::oneshot::channel();
        let respond: PairingResponder = Arc::new(tokio::sync::Mutex::new(Some(tx)));
        let id = Uuid::new_v4();
        assert!(matches!(
            s.pairing_prompt(id, &PairingChallenge::Pin { digits: 4 }, &respond),
            Some(UiCommand::PairingPrompt {
                secret: pairing::Secret::Pin { digits: 4 },
                ..
            })
        ));
        assert!(matches!(
            s.pairing_prompt(
                id,
                &PairingChallenge::Credential { rejected: true },
                &respond
            ),
            Some(UiCommand::PairingPrompt {
                secret: pairing::Secret::Password { rejected: true },
                ..
            })
        ));
        assert!(rx.try_recv().is_err());
        assert!(
            s.pairing_prompt(id, &PairingChallenge::None, &respond)
                .is_none()
        );
        assert!(matches!(rx.try_recv(), Ok(PairingResponse::Confirmed)));
        assert!(s.notices.is_empty());
    }
}
