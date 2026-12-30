//! `rs.sergioribera.ferricast.Receiver1` on the session bus: the
//! service's settings as read-write properties, its sessions and the
//! senders waiting for an answer.

use std::collections::HashMap;

use ferricast::{IncomingDecision, ManagerEvent, RemoteSender};
use ferricast_dbus::{
    IncomingDto, RECEIVER_BUS_NAME, RECEIVER_OBJECT_PATH, SessionDto, state as wire_state,
};
use tokio::sync::mpsc;
use uuid::Uuid;
use zbus::fdo;
use zbus::fdo::RequestNameFlags;
use zbus::object_server::{InterfaceRef, SignalEmitter};

use crate::config::layout::Layout;
use crate::config::{CacheKeep, CacheSize, Interval, Settings, SourceKind, Waiting};
use crate::gallery::Source;
use crate::live;
use crate::services::SharedManager;

/// A settings change for the UI thread, which owns the shared state,
/// saves it and applies it to the running receivers.
pub type SettingsEdit = Box<dyn FnOnce(&mut Settings) + Send>;

/// The served object. Its copy of the settings answers reads at once;
/// the UI thread applies the same edits to the real ones.
pub struct ReceiverBus {
    manager: SharedManager,
    settings: Settings,
    edits: mpsc::Sender<SettingsEdit>,
    /// Protocol of each receiver session, from the sender's arrival.
    protocols: HashMap<Uuid, &'static str>,
    sessions: Vec<(Uuid, SessionDto)>,
    pending: Vec<(Uuid, IncomingDto)>,
}

/// Serve the receiver object and take the bus name, then mirror the
/// manager's `events` on the bus and pass each on to `forward`.
///
/// # Errors
/// No session bus, or another receiver service owns the name.
pub async fn start(
    manager: SharedManager,
    settings: Settings,
    events: mpsc::Receiver<ManagerEvent>,
    forward: mpsc::Sender<ManagerEvent>,
    edits: mpsc::Sender<SettingsEdit>,
) -> anyhow::Result<zbus::Connection> {
    let bus = ReceiverBus {
        manager,
        settings,
        edits,
        protocols: HashMap::new(),
        sessions: Vec::new(),
        pending: Vec::new(),
    };
    let conn = zbus::connection::Builder::session()?
        .serve_at(RECEIVER_OBJECT_PATH, bus)?
        .build()
        .await?;
    // The name last, once the object answers: a caller that activated
    // the service waits for the name, then calls straight away.
    let owned = conn
        .request_name_with_flags(RECEIVER_BUS_NAME, RequestNameFlags::DoNotQueue.into())
        .await;
    match owned {
        Ok(fdo::RequestNameReply::PrimaryOwner) => {}
        Ok(_) | Err(zbus::Error::NameTaken) => {
            anyhow::bail!("the receiver service is already running ({RECEIVER_BUS_NAME} is taken)");
        }
        Err(e) => return Err(e.into()),
    }
    let iface = conn
        .object_server()
        .interface::<_, ReceiverBus>(RECEIVER_OBJECT_PATH)
        .await?;
    tokio::spawn(follow_events(iface, events, forward));
    Ok(conn)
}

async fn follow_events(
    iface: InterfaceRef<ReceiverBus>,
    mut events: mpsc::Receiver<ManagerEvent>,
    forward: mpsc::Sender<ManagerEvent>,
) {
    while let Some(event) = events.recv().await {
        if let Err(e) = mirror(&iface, &event).await {
            tracing::warn!(%e, "receiver event not announced on the bus");
        }
        if forward.send(event).await.is_err() {
            break;
        }
    }
}

/// Announce what `event` changes for bus clients.
async fn mirror(iface: &InterfaceRef<ReceiverBus>, event: &ManagerEvent) -> zbus::Result<()> {
    let emitter = iface.signal_emitter();
    match event {
        ManagerEvent::ReceiverIncoming {
            receiver_id,
            protocol,
            remote,
            confirm_within,
        } => {
            let request = confirm_within.map(|within| IncomingDto {
                id: receiver_id.to_string(),
                sender: sender_name(remote),
                protocol: (*protocol).to_owned(),
                address: remote.addr.to_string(),
                timeout_secs: u32::try_from(within.as_secs()).unwrap_or(u32::MAX),
            });
            {
                let mut bus = iface.get_mut().await;
                bus.protocols.insert(*receiver_id, protocol);
                if let Some(request) = &request {
                    bus.pending.push((*receiver_id, request.clone()));
                }
            }
            if let Some(request) = request {
                ReceiverBus::incoming_request(emitter, request).await?;
                iface.get().await.pending_changed(emitter).await?;
            }
        }
        ManagerEvent::ReceiverStarted {
            receiver_id,
            remote,
            ..
        } => {
            let session = {
                let mut bus = iface.get_mut().await;
                bus.pending.retain(|(id, _)| id != receiver_id);
                let session = SessionDto {
                    id: receiver_id.to_string(),
                    sender: sender_name(remote),
                    protocol: bus
                        .protocols
                        .get(receiver_id)
                        .copied()
                        .unwrap_or_default()
                        .to_owned(),
                    address: remote.addr.to_string(),
                };
                bus.sessions.retain(|(id, _)| id != receiver_id);
                bus.sessions.push((*receiver_id, session.clone()));
                session
            };
            ReceiverBus::session_started(emitter, session).await?;
            let bus = iface.get().await;
            bus.pending_changed(emitter).await?;
            bus.sessions_changed(emitter).await?;
            bus.state_changed(emitter).await?;
        }
        ManagerEvent::ReceiverStopped { receiver_id }
        | ManagerEvent::ReceiverError { receiver_id, .. } => {
            let (was_session, was_pending) = {
                let mut bus = iface.get_mut().await;
                bus.protocols.remove(receiver_id);
                let sessions = bus.sessions.len();
                let pending = bus.pending.len();
                bus.sessions.retain(|(id, _)| id != receiver_id);
                bus.pending.retain(|(id, _)| id != receiver_id);
                (bus.sessions.len() != sessions, bus.pending.len() != pending)
            };
            if was_session {
                ReceiverBus::session_ended(emitter, receiver_id.to_string()).await?;
                let bus = iface.get().await;
                bus.sessions_changed(emitter).await?;
                bus.state_changed(emitter).await?;
            }
            if was_pending {
                iface.get().await.pending_changed(emitter).await?;
            }
        }
        ManagerEvent::ReceiverPin { receiver_id, pin } => {
            let id = receiver_id.to_string();
            match pin {
                Some(pin) => ReceiverBus::pin_shown(emitter, id, pin.clone()).await?,
                None => ReceiverBus::pin_cleared(emitter, id).await?,
            }
        }
        _ => {}
    }
    Ok(())
}

fn sender_name(remote: &RemoteSender) -> String {
    remote
        .name
        .clone()
        .unwrap_or_else(|| remote.addr.to_string())
}

/// A setting that is a name or an order list, empty when unset.
fn order(value: Option<&String>) -> String {
    value.cloned().unwrap_or_default()
}

/// Unset for empty text, so the automatic choice applies.
fn optional(value: &str) -> Option<String> {
    let value = value.trim();
    (!value.is_empty()).then(|| value.to_owned())
}

fn invalid(expected: &str, got: &impl std::fmt::Display) -> fdo::Error {
    fdo::Error::InvalidArgs(format!("expected {expected}, got {got}"))
}

/// A setting with a few allowed numbers, as the wire carries it.
fn wire_number(value: impl Into<i64>) -> u32 {
    u32::try_from(value.into()).unwrap_or(0)
}

/// The choice among `all` that is `value` on the wire.
fn choose<T: Copy + Into<i64>>(all: &[T], value: u32, expected: &str) -> fdo::Result<T> {
    all.iter()
        .copied()
        .find(|choice| (*choice).into() == i64::from(value))
        .ok_or_else(|| invalid(expected, &value))
}

/// A structured setting as the wire carries it: JSON text.
fn to_json(value: &impl serde::Serialize) -> String {
    serde_json::to_string(value).unwrap_or_else(|e| {
        tracing::warn!("setting not encoded: {e}");
        String::new()
    })
}

fn from_json<T: serde::de::DeserializeOwned>(text: &str) -> fdo::Result<T> {
    serde_json::from_str(text).map_err(|e| fdo::Error::InvalidArgs(format!("not valid: {e}")))
}

fn session_id(id: &str) -> fdo::Result<Uuid> {
    id.parse()
        .map_err(|_| fdo::Error::InvalidArgs(format!("not a session id: {id}")))
}

impl ReceiverBus {
    /// Change the settings here and on the UI thread.
    fn edit(&mut self, change: impl Fn(&mut Settings) + Send + 'static) {
        change(&mut self.settings);
        if self.edits.try_send(Box::new(change)).is_err() {
            tracing::warn!("settings change not applied: the UI thread is gone or busy");
        }
    }

    async fn answer(&self, id: &str, decision: IncomingDecision) -> fdo::Result<()> {
        let id = session_id(id)?;
        if self.manager.read().await.answer_incoming(id, decision) {
            Ok(())
        } else {
            Err(fdo::Error::InvalidArgs(format!(
                "nobody is waiting as {id}"
            )))
        }
    }

    fn current_state(&self) -> &'static str {
        if !live::advertises(&self.settings) {
            wire_state::OFF
        } else if self.sessions.is_empty() {
            wire_state::ADVERTISING
        } else {
            wire_state::RECEIVING
        }
    }
}

#[zbus::interface(name = "rs.sergioribera.ferricast.Receiver1")]
impl ReceiverBus {
    async fn accept(&self, id: &str) -> fdo::Result<()> {
        self.answer(id, IncomingDecision::Accept).await
    }

    async fn reject(&self, id: &str) -> fdo::Result<()> {
        self.answer(id, IncomingDecision::Reject).await
    }

    async fn stop_session(&self, id: &str) -> fdo::Result<()> {
        let id = session_id(id)?;
        if self.manager.read().await.stop_receiver_session(id) {
            Ok(())
        } else {
            Err(fdo::Error::InvalidArgs(format!("no session {id}")))
        }
    }

    #[zbus(property)]
    fn advertising(&self) -> bool {
        self.settings.general.start_receiver
    }

    #[zbus(property)]
    async fn set_advertising(
        &mut self,
        value: bool,
        #[zbus(signal_emitter)] emitter: SignalEmitter<'_>,
    ) -> zbus::Result<()> {
        self.edit(move |s| s.general.start_receiver = value);
        let manager = self.manager.clone();
        tokio::spawn(async move {
            let mut manager = manager.write().await;
            let result = if value {
                manager.start_receivers().await
            } else {
                manager.stop_receivers().await
            };
            if let Err(e) = result {
                tracing::warn!(%e, value, "receivers not switched");
            }
        });
        self.state_changed(&emitter).await
    }

    #[zbus(property)]
    fn display_name(&self) -> String {
        self.settings.receiver.display_name.clone()
    }

    #[zbus(property)]
    async fn set_display_name(
        &mut self,
        value: String,
        #[zbus(signal_emitter)] emitter: SignalEmitter<'_>,
    ) -> zbus::Result<()> {
        let name = value.trim().to_owned();
        self.edit(move |s| s.receiver.display_name.clone_from(&name));
        self.advertised_name_changed(&emitter).await
    }

    #[zbus(property)]
    fn advertised_name(&self) -> String {
        live::receiver_name(&self.settings)
    }

    #[zbus(property(emits_changed_signal = "const"))]
    #[expect(
        clippy::unused_self,
        reason = "a D-Bus property getter takes the object"
    )]
    fn protocols(&self) -> Vec<String> {
        let mut protocols = Vec::new();
        if cfg!(feature = "airplay") {
            protocols.push("airplay".to_owned());
        }
        if cfg!(feature = "chromecast") {
            protocols.push("chromecast".to_owned());
        }
        protocols.push("miracast".to_owned());
        protocols
    }

    #[zbus(property, name = "AirPlay")]
    fn airplay(&self) -> bool {
        self.settings.protocols.airplay && self.settings.receiver.advertise_airplay
    }

    #[zbus(property, name = "AirPlay")]
    async fn set_airplay(
        &mut self,
        value: bool,
        #[zbus(signal_emitter)] emitter: SignalEmitter<'_>,
    ) -> zbus::Result<()> {
        self.edit(move |s| {
            s.receiver.advertise_airplay = value;
            s.protocols.airplay |= value;
        });
        self.state_changed(&emitter).await
    }

    #[zbus(property)]
    fn chromecast(&self) -> bool {
        self.settings.protocols.chromecast && self.settings.receiver.advertise_chromecast
    }

    #[zbus(property)]
    async fn set_chromecast(
        &mut self,
        value: bool,
        #[zbus(signal_emitter)] emitter: SignalEmitter<'_>,
    ) -> zbus::Result<()> {
        self.edit(move |s| {
            s.receiver.advertise_chromecast = value;
            s.protocols.chromecast |= value;
        });
        self.state_changed(&emitter).await
    }

    #[zbus(property)]
    fn miracast(&self) -> bool {
        self.settings.protocols.miracast && self.settings.receiver.advertise_miracast
    }

    #[zbus(property)]
    async fn set_miracast(
        &mut self,
        value: bool,
        #[zbus(signal_emitter)] emitter: SignalEmitter<'_>,
    ) -> zbus::Result<()> {
        self.edit(move |s| {
            s.receiver.advertise_miracast = value;
            s.protocols.miracast |= value;
        });
        self.state_changed(&emitter).await
    }

    #[zbus(property, name = "AirPlayPin")]
    fn airplay_pin(&self) -> bool {
        self.settings.receiver.airplay_pin
    }

    #[zbus(property, name = "AirPlayPin")]
    fn set_airplay_pin(&mut self, value: bool) {
        self.edit(move |s| s.receiver.airplay_pin = value);
    }

    #[zbus(property, name = "AirPlayVideo")]
    fn airplay_video(&self) -> bool {
        self.settings.receiver.advertise_video
    }

    #[zbus(property, name = "AirPlayVideo")]
    fn set_airplay_video(&mut self, value: bool) {
        self.edit(move |s| s.receiver.advertise_video = value);
    }

    #[zbus(property)]
    fn confirm_incoming(&self) -> bool {
        self.settings.receiver.confirm_incoming
    }

    #[zbus(property)]
    async fn set_confirm_incoming(&mut self, value: bool) {
        self.edit(move |s| s.receiver.confirm_incoming = value);
        let window = value.then_some(crate::receiver::CONFIRM_WINDOW);
        self.manager.read().await.set_incoming_confirmation(window);
    }

    #[zbus(property)]
    fn amoled(&self) -> bool {
        self.settings.receiver.amoled
    }

    #[zbus(property)]
    fn set_amoled(&mut self, value: bool) {
        self.edit(move |s| s.receiver.amoled = value);
    }

    #[zbus(property)]
    fn miracast_release_wifi(&self) -> bool {
        self.settings.protocols.miracast_release_wifi
    }

    #[zbus(property)]
    fn set_miracast_release_wifi(&mut self, value: bool) {
        self.edit(move |s| s.protocols.miracast_release_wifi = value);
    }

    #[zbus(property)]
    fn port_range(&self) -> (u16, u16) {
        live::port_range(&self.settings).unwrap_or((0, 0))
    }

    #[zbus(property)]
    fn set_port_range(&mut self, value: (u16, u16)) -> fdo::Result<()> {
        let range = match value {
            (0, 0) => None,
            (min, max) if min == 0 || min > max => {
                return Err(fdo::Error::InvalidArgs(format!(
                    "not a port range: {min}-{max}"
                )));
            }
            (min, max) => Some((min, max)),
        };
        self.edit(move |s| {
            s.protocols.port_min = range.map(|(min, _)| min);
            s.protocols.port_max = range.map(|(_, max)| max);
        });
        Ok(())
    }

    #[zbus(property)]
    fn cast_streaming(&self) -> bool {
        self.settings.protocols.cast_streaming
    }

    #[zbus(property)]
    fn set_cast_streaming(&mut self, value: bool) {
        self.edit(move |s| s.protocols.cast_streaming = value);
    }

    #[zbus(property)]
    fn video_encode_order(&self) -> String {
        order(self.settings.codecs.video_encode_order.as_ref())
    }

    #[zbus(property)]
    fn set_video_encode_order(&mut self, value: &str) {
        let value = optional(value);
        self.edit(move |s| s.codecs.video_encode_order.clone_from(&value));
    }

    #[zbus(property)]
    fn h265_encode_order(&self) -> String {
        order(self.settings.codecs.h265_encode_order.as_ref())
    }

    #[zbus(property)]
    fn set_h265_encode_order(&mut self, value: &str) {
        let value = optional(value);
        self.edit(move |s| s.codecs.h265_encode_order.clone_from(&value));
    }

    #[zbus(property)]
    fn opus_encode_order(&self) -> String {
        order(self.settings.codecs.opus_encode_order.as_ref())
    }

    #[zbus(property)]
    fn set_opus_encode_order(&mut self, value: &str) {
        let value = optional(value);
        self.edit(move |s| s.codecs.opus_encode_order.clone_from(&value));
    }

    #[zbus(property)]
    fn capture_monitor(&self) -> String {
        order(self.settings.capture.default_monitor.as_ref())
    }

    #[zbus(property)]
    fn set_capture_monitor(&mut self, value: &str) {
        let value = optional(value);
        self.edit(move |s| s.capture.default_monitor.clone_from(&value));
    }

    #[zbus(property)]
    fn capture_audio(&self) -> bool {
        self.settings.capture.include_audio
    }

    #[zbus(property)]
    fn set_capture_audio(&mut self, value: bool) {
        self.edit(move |s| s.capture.include_audio = value);
    }

    #[zbus(property)]
    fn capture_source(&self) -> String {
        <&'static str>::from(self.settings.capture.source_kind).to_owned()
    }

    #[zbus(property)]
    fn set_capture_source(&mut self, value: &str) -> fdo::Result<()> {
        let kind = match value {
            "screen" => SourceKind::Screen,
            "window" => SourceKind::Window,
            _ => return Err(invalid("screen or window", &value)),
        };
        self.edit(move |s| s.capture.source_kind = kind);
        Ok(())
    }

    #[zbus(property)]
    fn h264_decode_order(&self) -> String {
        order(self.settings.codecs.h264_decode_backend.as_ref())
    }

    #[zbus(property)]
    fn set_h264_decode_order(&mut self, value: &str) {
        let value = optional(value);
        self.edit(move |s| s.codecs.h264_decode_backend.clone_from(&value));
    }

    #[zbus(property)]
    fn h265_decode_order(&self) -> String {
        order(self.settings.codecs.h265_decode_order.as_ref())
    }

    #[zbus(property)]
    fn set_h265_decode_order(&mut self, value: &str) {
        let value = optional(value);
        self.edit(move |s| s.codecs.h265_decode_order.clone_from(&value));
    }

    #[zbus(property)]
    fn aac_decoder(&self) -> String {
        order(self.settings.codecs.aac_decoder.as_ref())
    }

    #[zbus(property)]
    fn set_aac_decoder(&mut self, value: &str) {
        let value = optional(value);
        self.edit(move |s| s.codecs.aac_decoder.clone_from(&value));
    }

    #[zbus(property)]
    fn codec_selection_cache(&self) -> bool {
        self.settings.codecs.selection_cache
    }

    #[zbus(property)]
    fn set_codec_selection_cache(&mut self, value: bool) {
        self.edit(move |s| s.codecs.selection_cache = value);
    }

    #[zbus(property)]
    fn gpu(&self) -> String {
        order(self.settings.gpu.preference.as_ref())
    }

    #[zbus(property)]
    fn set_gpu(&mut self, value: &str) {
        let value = optional(value);
        self.edit(move |s| s.gpu.preference.clone_from(&value));
    }

    #[zbus(property)]
    fn reception_monitor(&self) -> String {
        order(self.settings.reception.monitor.as_ref())
    }

    #[zbus(property)]
    fn set_reception_monitor(&mut self, value: &str) {
        let value = optional(value);
        self.edit(move |s| s.reception.monitor.clone_from(&value));
    }

    #[zbus(property)]
    fn reception_open_at_start(&self) -> bool {
        self.settings.reception.open_at_start
    }

    #[zbus(property)]
    fn set_reception_open_at_start(&mut self, value: bool) {
        self.edit(move |s| s.reception.open_at_start = value);
    }

    #[zbus(property)]
    fn reception_waiting(&self) -> String {
        <&'static str>::from(self.settings.reception.waiting).to_owned()
    }

    #[zbus(property)]
    fn set_reception_waiting(&mut self, value: &str) -> fdo::Result<()> {
        let waiting = match value {
            "gallery" => Waiting::Gallery,
            "clock" => Waiting::Clock,
            _ => return Err(invalid("gallery or clock", &value)),
        };
        self.edit(move |s| s.reception.waiting = waiting);
        Ok(())
    }

    #[zbus(property)]
    fn reception_interval(&self) -> u32 {
        wire_number(self.settings.reception.interval)
    }

    #[zbus(property)]
    fn set_reception_interval(&mut self, value: u32) -> fdo::Result<()> {
        let interval = choose(&Interval::ALL, value, "10, 30, 60 or 300")?;
        self.edit(move |s| s.reception.interval = interval);
        Ok(())
    }

    #[zbus(property)]
    fn reception_shuffle(&self) -> bool {
        self.settings.reception.shuffle
    }

    #[zbus(property)]
    fn set_reception_shuffle(&mut self, value: bool) {
        self.edit(move |s| s.reception.shuffle = value);
    }

    #[zbus(property)]
    fn reception_video_sound(&self) -> bool {
        self.settings.reception.video_sound
    }

    #[zbus(property)]
    fn set_reception_video_sound(&mut self, value: bool) {
        self.edit(move |s| s.reception.video_sound = value);
    }

    #[zbus(property)]
    fn gallery_cache_size(&self) -> u32 {
        wire_number(self.settings.reception.cache_size)
    }

    #[zbus(property)]
    fn set_gallery_cache_size(&mut self, value: u32) -> fdo::Result<()> {
        let size = choose(&CacheSize::ALL, value, "512, 1024, 2048, 5120 or 0")?;
        self.edit(move |s| s.reception.cache_size = size);
        Ok(())
    }

    #[zbus(property)]
    fn gallery_cache_days(&self) -> u32 {
        wire_number(self.settings.reception.cache_keep)
    }

    #[zbus(property)]
    fn set_gallery_cache_days(&mut self, value: u32) -> fdo::Result<()> {
        let keep = choose(&CacheKeep::ALL, value, "7, 30, 90 or 0")?;
        self.edit(move |s| s.reception.cache_keep = keep);
        Ok(())
    }

    #[zbus(property)]
    fn gallery_sources(&self) -> String {
        to_json(&self.settings.reception.sources)
    }

    #[zbus(property)]
    fn set_gallery_sources(&mut self, value: &str) -> fdo::Result<()> {
        let sources: Vec<Source> = from_json(value)?;
        self.edit(move |s| s.reception.sources.clone_from(&sources));
        Ok(())
    }

    #[zbus(property)]
    fn gallery_layout(&self) -> String {
        to_json(&self.settings.reception.gallery_layout)
    }

    #[zbus(property)]
    fn set_gallery_layout(&mut self, value: &str) -> fdo::Result<()> {
        let layout: Layout = from_json(value)?;
        self.edit(move |s| s.reception.gallery_layout = layout.clone());
        Ok(())
    }

    #[zbus(property)]
    fn clock_layout(&self) -> String {
        to_json(&self.settings.reception.clock_layout)
    }

    #[zbus(property)]
    fn set_clock_layout(&mut self, value: &str) -> fdo::Result<()> {
        let layout: Layout = from_json(value)?;
        self.edit(move |s| s.reception.clock_layout = layout.clone());
        Ok(())
    }

    #[zbus(property)]
    fn state(&self) -> String {
        self.current_state().to_owned()
    }

    #[zbus(property)]
    fn sessions(&self) -> Vec<SessionDto> {
        self.sessions.iter().map(|(_, s)| s.clone()).collect()
    }

    #[zbus(property)]
    fn pending(&self) -> Vec<IncomingDto> {
        self.pending.iter().map(|(_, r)| r.clone()).collect()
    }

    #[zbus(signal)]
    async fn incoming_request(
        emitter: &SignalEmitter<'_>,
        request: IncomingDto,
    ) -> zbus::Result<()>;

    #[zbus(signal)]
    async fn pin_shown(emitter: &SignalEmitter<'_>, id: String, pin: String) -> zbus::Result<()>;

    #[zbus(signal)]
    async fn pin_cleared(emitter: &SignalEmitter<'_>, id: String) -> zbus::Result<()>;

    #[zbus(signal)]
    async fn session_started(emitter: &SignalEmitter<'_>, session: SessionDto) -> zbus::Result<()>;

    #[zbus(signal)]
    async fn session_ended(emitter: &SignalEmitter<'_>, id: String) -> zbus::Result<()>;
}
