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

use crate::config::Settings;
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
