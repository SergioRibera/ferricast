use std::collections::{HashMap, HashSet};
use std::future::Future;
use std::pin::Pin;
use std::sync::Arc;
use std::time::Duration;

use tokio::sync::{Mutex, RwLock, mpsc};
use tokio::task::JoinHandle;
use uuid::Uuid;

use crate::stream::{CancelRx, ErasedSession, SessionFactory, StreamEnd, StreamRequest};
use ferricast_core::{
    AudioDecoder, CaptureSource, Device, Discovery, DiscoveryEvent, FerricastError, FrameSink,
    GpuPreference, MediaInfo, PairingChallenge, PairingResponse, PlaybackState, ProtocolHandler,
    ReceiverProtocol, RemoteSender, Result, ScreenCapture, StreamConfig, VideoDecoder,
    VideoEncoder,
};

use crate::receiver::{IncomingDecision, ReceiverHost};

type BoxFut<'a, T> = Pin<Box<dyn Future<Output = T> + Send + 'a>>;

/// How long `stop_stream` waits for a stream task to clean up before
/// aborting it.
const STOP_TIMEOUT: Duration = Duration::from_secs(5);

trait ErasedDiscovery: Send + Sync {
    fn start(&mut self, tx: mpsc::Sender<DiscoveryEvent>) -> BoxFut<'_, Result<()>>;
    fn stop(&mut self) -> BoxFut<'_, Result<()>>;
}

impl<T: Discovery> ErasedDiscovery for T {
    fn start(&mut self, tx: mpsc::Sender<DiscoveryEvent>) -> BoxFut<'_, Result<()>> {
        Box::pin(Discovery::start(self, tx))
    }
    fn stop(&mut self) -> BoxFut<'_, Result<()>> {
        Box::pin(Discovery::stop(self))
    }
}

struct RegisteredProtocol {
    protocol: &'static str,
    create_discovery: Box<dyn Fn() -> Box<dyn ErasedDiscovery> + Send + Sync>,
    /// Wrapped in `Arc` instead of `Box` so the streaming task can
    /// hold its own clone — needed for auto-reconnect, which builds
    /// a fresh session on `is_alive()` going false (chromecast 301,
    /// receiver-app crash) without tearing down capture/encoder.
    /// Takes `&Device` so the factory can pick the right session type
    /// per-device (e.g. Cast Streaming vs. HLS on Chromecast).
    create_session: SessionFactory,
}

/// One stream, from the moment its start is accepted until its task
/// has cleaned up.
struct ActiveStream {
    device: Device,
    /// Distinguishes this stream from a later one on the same device,
    /// so a finishing task only ever removes its own entry.
    generation: u64,
    /// Dropping it (or sending on it) stops the stream, during
    /// start-up as well as while running.
    cancel_tx: mpsc::Sender<()>,
    /// `None` while the stream is still starting.
    task: Option<JoinHandle<()>>,
}

/// Streams by device. Behind a `std` mutex: every critical section is
/// short and never awaits.
#[derive(Default)]
struct StreamRegistry {
    next_generation: u64,
    streams: HashMap<Uuid, ActiveStream>,
}

impl StreamRegistry {
    /// Claim `device` for a new stream.
    fn reserve(&mut self, device: &Device) -> Result<(u64, CancelRx)> {
        if self.streams.contains_key(&device.id) {
            return Err(FerricastError::SessionAlreadyActive(device.name.clone()));
        }
        self.next_generation += 1;
        let generation = self.next_generation;
        let (cancel_tx, cancel_rx) = mpsc::channel(1);
        self.streams.insert(
            device.id,
            ActiveStream {
                device: device.clone(),
                generation,
                cancel_tx,
                task: None,
            },
        );
        Ok((generation, CancelRx::new(cancel_rx)))
    }

    fn is_current(&self, id: Uuid, generation: u64) -> bool {
        self.streams
            .get(&id)
            .is_some_and(|s| s.generation == generation)
    }

    /// Attach the running task to its reservation; `false` when the
    /// reservation is gone (stopped while starting).
    fn attach(&mut self, id: Uuid, generation: u64, task: JoinHandle<()>) -> bool {
        match self.streams.get_mut(&id) {
            Some(s) if s.generation == generation => {
                s.task = Some(task);
                true
            }
            _ => false,
        }
    }

    /// Remove the entry only if it still belongs to `generation`.
    fn release(&mut self, id: Uuid, generation: u64) -> bool {
        if self.is_current(id, generation) {
            self.streams.remove(&id);
            true
        } else {
            false
        }
    }

    fn take(&mut self, id: Uuid) -> Option<ActiveStream> {
        self.streams.remove(&id)
    }

    fn devices(&self) -> Vec<Device> {
        self.streams.values().map(|s| s.device.clone()).collect()
    }

    fn ids(&self) -> Vec<Uuid> {
        self.streams.keys().copied().collect()
    }
}

fn lock_registry(
    registry: &std::sync::Mutex<StreamRegistry>,
) -> std::sync::MutexGuard<'_, StreamRegistry> {
    // The registry holds plain bookkeeping that stays consistent
    // even if a holder panicked.
    registry
        .lock()
        .unwrap_or_else(std::sync::PoisonError::into_inner)
}

/// Releases a stream reservation if start-up does not get as far as
/// handing it to a running task (error, cancellation, or the
/// `start_stream` future being dropped).
struct Reservation {
    registry: Arc<std::sync::Mutex<StreamRegistry>>,
    id: Uuid,
    generation: u64,
    armed: bool,
}

impl Drop for Reservation {
    fn drop(&mut self) {
        if self.armed {
            lock_registry(&self.registry).release(self.id, self.generation);
        }
    }
}

#[derive(Default)]
struct DiscoveryState {
    /// Running discoveries, by protocol.
    handles: Vec<(&'static str, Box<dyn ErasedDiscovery>)>,
    /// Where the discoveries report while discovery runs; a protocol
    /// turned on meanwhile starts reporting to it too.
    events: Option<mpsc::Sender<DiscoveryEvent>>,
    /// Devices added with [`StreamManager::add_device`]; discovery
    /// stopping does not lose them.
    added: HashSet<Uuid>,
    /// Added devices of a protocol that is turned off, given back when
    /// it is turned on again.
    parked: HashMap<Uuid, Device>,
}

/// The sender protocols turned off with
/// [`StreamManager::set_protocol_enabled`]. Shared with the discovery
/// task, which drops what a turned-off protocol still reports.
#[derive(Clone, Default)]
struct ProtocolSwitches(Arc<std::sync::RwLock<HashSet<&'static str>>>);

impl ProtocolSwitches {
    fn is_off(&self, protocol: &str) -> bool {
        self.0
            .read()
            .unwrap_or_else(std::sync::PoisonError::into_inner)
            .contains(protocol)
    }

    /// Returns whether the switch changed.
    fn set(&self, protocol: &'static str, enabled: bool) -> bool {
        let mut off = self
            .0
            .write()
            .unwrap_or_else(std::sync::PoisonError::into_inner);
        if enabled {
            off.remove(protocol)
        } else {
            off.insert(protocol)
        }
    }
}

#[derive(Debug, Clone)]
pub enum ManagerEvent {
    DeviceFound(Device),
    DeviceLost(Uuid),
    StreamStarted {
        device_id: Uuid,
        device_name: String,
    },
    StreamStopped {
        device_id: Uuid,
        /// Why the receiver ended it, when it did (another app took
        /// over, the user pressed "stop casting" on the TV). `None`
        /// when stopped from this side or after a `StreamError`.
        reason: Option<String>,
    },
    /// A stream start was accepted; capture (and possibly the portal
    /// dialog), the device handshake and pairing are in progress.
    /// Ends with `StreamStarted` or `StreamStopped`.
    StreamStarting {
        device_id: Uuid,
    },
    /// Non-fatal problem on a running stream (e.g. audio could not be
    /// captured or encoded; video continues).
    StreamWarning {
        device_id: Uuid,
        message: String,
    },
    /// Fatal stream error — the stream task has terminated and won't
    /// recover on its own. Apps typically surface this to the user
    /// (toast, retry button) since at this point the manager has
    /// already exhausted its own auto-reconnect budget.
    StreamError {
        device_id: Uuid,
        message: String,
    },
    /// Non-fatal: the receiver session went away mid-stream (e.g.
    /// Chromecast `detailedErrorCode=301`, app exit), and the
    /// manager is attempting to recreate it. Capture/encoder keep
    /// running; the receiver will go dark for a few seconds.
    /// Apps can use this to show a "reconnecting…" indicator
    /// without tearing down their own state.
    StreamReconnecting {
        device_id: Uuid,
        attempt: u32,
        reason: String,
    },
    DiscoveryError {
        protocol: &'static str,
        message: String,
    },

    /// The protocol requires user input before streaming can begin
    /// (e.g. AirPlay PIN shown on the TV screen). The UI should show
    /// the appropriate widget and send the response by calling
    /// `respond.lock().await.take()` and sending through the inner
    /// sender. `PairingResponse::Cancelled` aborts the stream attempt.
    ///
    /// `respond` is wrapped in `Arc<Mutex<Option>>` so the event stays
    /// `Clone` (needed for the in-process forward channel), while still
    /// transferring the oneshot sender to exactly one consumer.
    PairingRequired {
        device_id: Uuid,
        challenge: PairingChallenge,
        respond: std::sync::Arc<
            tokio::sync::Mutex<Option<tokio::sync::oneshot::Sender<PairingResponse>>>,
        >,
    },

    // ── receiver-side events ──────────────────────────────────────
    /// A remote sender connected on a registered receiver protocol's
    /// control channel. Fired before any LOAD command arrives — at
    /// this point we know who connected but not what they want to
    /// play. UI can open a "Connecting…" placeholder.
    ///
    /// `confirm_within` is set when the manager asks for confirmation
    /// ([`StreamManager::set_incoming_confirmation`]): the session
    /// holds the sender until [`StreamManager::answer_incoming`] is
    /// called with its `receiver_id`, and rejects it when that window
    /// runs out. `None`: the sender is already accepted.
    ReceiverIncoming {
        receiver_id: Uuid,
        protocol: &'static str,
        remote: RemoteSender,
        confirm_within: Option<Duration>,
    },
    /// A sender asks to pair with a PIN (AirPlay `pair-pin-start`, Wi-Fi
    /// Direct provisioning): show `Some(pin)` to the user, who types it
    /// on the sender. `None` withdraws a PIN shown before (pairing
    /// finished or was abandoned); the session ending withdraws it too.
    /// `receiver_id` is the session of a connected sender, or an id of
    /// its own for a sender that pairs before it connects.
    ReceiverPin {
        receiver_id: Uuid,
        pin: Option<String>,
    },
    /// The remote sender's first LOAD has been processed and the
    /// puller has resolved [`MediaInfo`]. UI uses this to decide
    /// between a video window and an audio-only card view
    /// (`info.video.is_none()` ⇒ audio only).
    ReceiverStarted {
        receiver_id: Uuid,
        remote: RemoteSender,
        info: MediaInfo,
    },
    /// Playback state changed (PLAY/PAUSE/STOP from remote, EOS, …).
    /// Mirrors what the manager reports back to the sender through
    /// [`ferricast_core::ControlSession::report_state`] so the GUI stays in sync
    /// without polling.
    ReceiverStateChanged {
        receiver_id: Uuid,
        state: PlaybackState,
    },
    /// Remote disconnected cleanly or the puller hit EOS.
    ReceiverStopped {
        receiver_id: Uuid,
    },
    /// Fatal receiver error — pipeline task terminated. Distinct
    /// from `ReceiverStopped` so the UI can surface a toast / retry
    /// affordance.
    ReceiverError {
        receiver_id: Uuid,
        message: String,
    },
}

pub struct StreamManager {
    protocols: Vec<RegisteredProtocol>,
    switches: ProtocolSwitches,
    devices: Arc<RwLock<HashMap<Uuid, Device>>>,
    streams: Arc<std::sync::Mutex<StreamRegistry>>,
    discovery: Mutex<DiscoveryState>,
    event_tx: mpsc::Sender<ManagerEvent>,
    event_rx: Option<mpsc::Receiver<ManagerEvent>>,

    // ── receiver-side state ──────────────────────────────────────
    receiver: ReceiverHost,

    /// Port range applied to every new stream session. `None` = OS
    /// picks an ephemeral port (default). Set via
    /// `StreamManagerBuilder::with_port_range` or
    /// [`StreamManager::set_port_range`] so firewall rules can target a
    /// fixed range regardless of protocol.
    port_range: Option<(u16, u16)>,

    /// Which GPU the encoders of new streams run on (the decoders'
    /// preference lives with the receiver state). Set via
    /// `StreamManagerBuilder::with_gpu` or [`StreamManager::set_gpu`].
    gpu: GpuPreference,
}

impl Default for StreamManager {
    fn default() -> Self {
        let (event_tx, event_rx) = mpsc::channel(256);
        Self {
            protocols: Vec::new(),
            switches: ProtocolSwitches::default(),
            devices: Arc::new(RwLock::new(HashMap::new())),
            streams: Arc::default(),
            discovery: Mutex::default(),
            event_tx,
            event_rx: Some(event_rx),
            receiver: ReceiverHost::default(),
            port_range: None,
            gpu: GpuPreference::Auto,
        }
    }
}

impl StreamManager {
    pub fn register<H>(&mut self)
    where
        H: ProtocolHandler + Clone + Default + 'static,
    {
        let h_sess = H::default();
        let h_disc = h_sess.clone();

        self.protocols.push(RegisteredProtocol {
            protocol: H::PROTOCOL,
            create_discovery: Box::new(move || {
                Box::new(h_disc.create_discovery()) as Box<dyn ErasedDiscovery>
            }),
            create_session: Arc::new(move |device: &Device| {
                let session = h_sess.create_session_for_device(device)?;
                Ok(Box::new(session) as Box<dyn ErasedSession>)
            }),
        });
    }

    pub fn take_event_rx(&mut self) -> Option<mpsc::Receiver<ManagerEvent>> {
        self.event_rx.take()
    }

    pub fn registered_protocols(&self) -> Vec<&'static str> {
        self.protocols.iter().map(|p| p.protocol).collect()
    }

    /// The registered sender protocols that are turned on.
    #[must_use]
    pub fn enabled_protocols(&self) -> Vec<&'static str> {
        self.protocols
            .iter()
            .map(|p| p.protocol)
            .filter(|protocol| !self.switches.is_off(protocol))
            .collect()
    }

    /// Whether `protocol` is registered and turned on.
    #[must_use]
    pub fn is_protocol_enabled(&self, protocol: &str) -> bool {
        self.protocols.iter().any(|p| p.protocol == protocol) && !self.switches.is_off(protocol)
    }

    /// Turn the registered sender protocol `protocol` on or off; every
    /// protocol starts on. Turning one off stops its discovery, stops
    /// the streams to its devices and forgets its devices, each
    /// reported as [`ManagerEvent::DeviceLost`]; devices added with
    /// [`Self::add_device`] are kept aside, and [`Self::start_stream`]
    /// to one fails with [`FerricastError::ProtocolDisabled`]. Turning
    /// it back on starts its discovery when discovery is running and
    /// reports the kept devices with [`ManagerEvent::DeviceFound`].
    /// Setting the state it already has does nothing.
    ///
    /// # Errors
    ///
    /// [`FerricastError::Protocol`] when no handler for `protocol` is
    /// registered.
    pub async fn set_protocol_enabled(&self, protocol: &str, enabled: bool) -> Result<()> {
        let proto = self
            .protocols
            .iter()
            .find(|p| p.protocol == protocol)
            .ok_or_else(|| FerricastError::Protocol(format!("No handler for {protocol}")))?;
        let protocol = proto.protocol;
        let mut state = self.discovery.lock().await;
        if !self.switches.set(protocol, enabled) {
            return Ok(());
        }
        if enabled {
            tracing::info!(protocol, "protocol turned on");
            if let Some(tx) = state.events.clone() {
                self.start_protocol_discovery(&mut state, proto, tx).await;
            }
            let restored: Vec<Device> = state
                .parked
                .extract_if(|_, device| device.protocol == protocol)
                .map(|(_, device)| device)
                .collect();
            drop(state);
            let mut devices = self.devices.write().await;
            for device in &restored {
                devices.insert(device.id, device.clone());
            }
            drop(devices);
            for device in restored {
                let _ = self.event_tx.send(ManagerEvent::DeviceFound(device)).await;
            }
            return Ok(());
        }

        tracing::info!(protocol, "protocol turned off");
        let (stopping, running): (Vec<_>, Vec<_>) = std::mem::take(&mut state.handles)
            .into_iter()
            .partition(|(p, _)| *p == protocol);
        state.handles = running;
        for (_, mut discovery) in stopping {
            if let Err(e) = discovery.stop().await {
                tracing::warn!(protocol, %e, "discovery stop failed");
            }
        }
        // Under the device lock, after the switch: the discovery task
        // checks the switch under the same lock, so nothing the stopped
        // discovery still had in flight comes back.
        let mut devices = self.devices.write().await;
        let lost: Vec<Device> = devices
            .extract_if(|_, device| device.protocol == protocol)
            .map(|(_, device)| device)
            .collect();
        drop(devices);
        for device in &lost {
            if state.added.contains(&device.id) {
                state.parked.insert(device.id, device.clone());
            }
        }
        drop(state);
        for device in &lost {
            let _ = self
                .event_tx
                .send(ManagerEvent::DeviceLost(device.id))
                .await;
        }

        let streaming: Vec<Uuid> = lock_registry(&self.streams)
            .devices()
            .into_iter()
            .filter(|device| device.protocol == protocol)
            .map(|device| device.id)
            .collect();
        for device_id in streaming {
            let _ = self.stop_stream(device_id).await;
        }
        Ok(())
    }

    /// Start `proto`'s discovery reporting to `tx`; a failure is
    /// reported as [`ManagerEvent::DiscoveryError`].
    async fn start_protocol_discovery(
        &self,
        state: &mut DiscoveryState,
        proto: &RegisteredProtocol,
        tx: mpsc::Sender<DiscoveryEvent>,
    ) {
        let mut discovery = (proto.create_discovery)();
        match discovery.start(tx).await {
            Ok(()) => state.handles.push((proto.protocol, discovery)),
            Err(e) => {
                tracing::warn!(
                    protocol = proto.protocol,
                    %e,
                    "Failed to start discovery, skipping"
                );
                let _ = self
                    .event_tx
                    .send(ManagerEvent::DiscoveryError {
                        protocol: proto.protocol,
                        message: e.to_string(),
                    })
                    .await;
            }
        }
    }

    /// Register a receiver-side protocol (advertiser + control +
    /// puller). Mirror of [`Self::register`] for senders.
    pub fn register_receiver<P>(&mut self)
    where
        P: ReceiverProtocol + Clone + Default + 'static,
    {
        self.receiver.register_receiver::<P>();
    }

    /// Register a configured receiver-side protocol instance (custom
    /// port, friendly name, …).
    pub fn register_receiver_instance<P>(&mut self, protocol: P)
    where
        P: ReceiverProtocol + 'static,
    {
        self.receiver.register_receiver_instance(protocol);
    }

    /// Register a video decoder. Pipeline picks one per session by
    /// `D::CODEC`. Last registration for a given codec wins —
    /// register the preferred backend last (the builder's `with_*`
    /// helpers do this in NVDEC → VA-API → sw order, same priority
    /// the encoder uses).
    pub fn register_video_decoder<D>(&mut self)
    where
        D: VideoDecoder + Default + 'static,
    {
        self.receiver.register_video_decoder::<D>();
    }

    pub fn register_audio_decoder<D>(&mut self)
    where
        D: AudioDecoder + Default + 'static,
    {
        self.receiver.register_audio_decoder::<D>();
    }

    /// Install the callback the pipeline uses to ask the host
    /// application for a [`FrameSink`] whenever a new receiver
    /// session resolves its `MediaInfo`. The GUI typically opens a
    /// new window here (video) or a transport-control card (audio
    /// only) and returns the sink the window owns. Required before
    /// [`Self::start_receivers`] — without it the pipeline rejects
    /// inbound sessions because it has nowhere to put decoded
    /// frames.
    pub fn set_sink_factory<F, Fut>(&mut self, factory: F)
    where
        F: Fn(&RemoteSender, &MediaInfo) -> Fut + Send + Sync + 'static,
        Fut: Future<Output = Result<Box<dyn FrameSink>>> + Send + 'static,
    {
        self.receiver.set_sink_factory(factory);
    }

    pub fn registered_receivers(&self) -> Vec<&'static str> {
        self.receiver.registered_receivers()
    }

    /// Start discovery on every registered protocol that is turned on.
    /// Idempotent.
    ///
    /// # Errors
    ///
    /// Never fails today: a protocol whose discovery can't start is
    /// skipped and reported as [`ManagerEvent::DiscoveryError`].
    pub async fn start_discovery(&self) -> Result<()> {
        let mut state = self.discovery.lock().await;
        if state.events.is_some() {
            return Ok(());
        }

        let (disc_tx, mut disc_rx) = mpsc::channel::<DiscoveryEvent>(256);

        for proto in &self.protocols {
            if !self.switches.is_off(proto.protocol) {
                self.start_protocol_discovery(&mut state, proto, disc_tx.clone())
                    .await;
            }
        }

        let devices = self.devices.clone();
        let switches = self.switches.clone();
        let event_tx = self.event_tx.clone();

        tokio::spawn(async move {
            while let Some(event) = disc_rx.recv().await {
                match event {
                    DiscoveryEvent::DeviceFound(device) => {
                        // mDNS re-resolves a device on every announcement;
                        // only a new or changed device is news.
                        let previous = {
                            let mut devices = devices.write().await;
                            if switches.is_off(device.protocol) {
                                continue;
                            }
                            devices.insert(device.id, device.clone())
                        };
                        if previous.as_ref() == Some(&device) {
                            tracing::trace!(name = %device.name, "Device re-announced unchanged");
                            continue;
                        }
                        tracing::info!(name = %device.name, protocol = device.protocol, "Device found");
                        let _ = event_tx.send(ManagerEvent::DeviceFound(device)).await;
                    }
                    DiscoveryEvent::DeviceLost(id) => {
                        tracing::info!(?id, "Device lost");
                        devices.write().await.remove(&id);
                        let _ = event_tx.send(ManagerEvent::DeviceLost(id)).await;
                    }
                    DiscoveryEvent::Error { protocol, message } => {
                        tracing::warn!(protocol, %message, "Discovery error");
                        let _ = event_tx
                            .send(ManagerEvent::DiscoveryError { protocol, message })
                            .await;
                    }
                }
            }
        });

        state.events = Some(disc_tx);
        Ok(())
    }

    /// Stop every protocol's discovery and forget the known devices
    /// (each one is reported as [`ManagerEvent::DeviceLost`]).
    ///
    /// # Errors
    ///
    /// The first discovery stop error; the others are still stopped
    /// and logged.
    pub async fn stop_discovery(&self) -> Result<()> {
        let mut state = self.discovery.lock().await;
        let mut first_error = None;
        for (_, mut discovery) in state.handles.drain(..) {
            if let Err(e) = discovery.stop().await {
                tracing::warn!(%e, "discovery stop failed");
                first_error.get_or_insert(e);
            }
        }
        state.events = None;
        let added = state.added.clone();
        drop(state);

        let mut devices = self.devices.write().await;
        let lost: Vec<Uuid> = devices
            .keys()
            .filter(|id| !added.contains(id))
            .copied()
            .collect();
        for id in &lost {
            devices.remove(id);
        }
        drop(devices);
        for id in lost {
            let _ = self.event_tx.send(ManagerEvent::DeviceLost(id)).await;
        }
        first_error.map_or(Ok(()), Err)
    }

    /// Start every registered receiver protocol's advertiser and
    /// per-protocol accept supervisor. Requires
    /// [`Self::set_sink_factory`] to have been called.
    ///
    /// # Errors
    /// [`ferricast_core::FerricastError::Receiver`] when no sink factory
    /// is set. Protocols that fail to bind or advertise are reported as
    /// [`ManagerEvent::ReceiverError`] instead.
    pub async fn start_receivers(&mut self) -> Result<()> {
        self.receiver.start_receivers(&self.event_tx).await
    }

    /// Stop every receiver protocol's advertiser and accept loop.
    ///
    /// # Errors
    /// None today: advertisers and accept loops that fail to stop are
    /// logged; the `Result` is kept for protocols that may report it.
    pub async fn stop_receivers(&mut self) -> Result<()> {
        self.receiver.stop_receivers().await
    }

    /// Whether [`Self::start_receivers`] ran and [`Self::stop_receivers`]
    /// has not since.
    #[must_use]
    pub fn receivers_running(&self) -> bool {
        self.receiver.receivers_running()
    }

    /// Put `protocol` in place of the registered receiver with the same
    /// [`ReceiverProtocol::PROTOCOL`], or register it when there is none
    /// (to change a receiver's name, port or options at run time). While
    /// receivers run, only that protocol is restarted: its advertisement
    /// is withdrawn, its sessions end and the new instance binds and
    /// advertises, a failure being reported as
    /// [`ManagerEvent::ReceiverError`]. Other protocols are untouched.
    ///
    /// The decoders the new instance needs must already be registered
    /// (see [`StreamManagerBuilder::with_airplay_decoders`] and
    /// [`StreamManagerBuilder::with_miracast_decoders`]).
    pub async fn replace_receiver<P>(&mut self, protocol: P)
    where
        P: ReceiverProtocol + 'static,
    {
        self.receiver
            .replace_receiver(protocol, &self.event_tx)
            .await;
    }

    /// Stop the receiver registered for `protocol` (its advertisement
    /// and sessions) and unregister it. Returns whether one was
    /// registered.
    pub async fn remove_receiver(&mut self, protocol: &str) -> bool {
        self.receiver.remove_receiver(protocol).await
    }

    /// Receiver sessions (accepted sender connections) currently
    /// running, across every receiver protocol.
    #[must_use]
    pub fn receiver_session_count(&self) -> usize {
        self.receiver.session_count()
    }

    /// Make every new sender wait up to `window` for the user to accept
    /// it ([`ManagerEvent::ReceiverIncoming`] carries the window, and
    /// silence until it ends is a rejection). `None`, the default,
    /// accepts senders at once, which is what headless hosts want.
    /// Applies to senders that connect from now on.
    pub fn set_incoming_confirmation(&self, window: Option<Duration>) {
        self.receiver.set_confirm_window(window);
    }

    /// Accept or reject the sender of receiver session `receiver_id`.
    /// A rejected sender's control connection is closed and the session
    /// ends with [`ManagerEvent::ReceiverStopped`]. Returns `false` when
    /// the session is gone (the sender left, the window ran out).
    pub fn answer_incoming(&self, receiver_id: Uuid, decision: IncomingDecision) -> bool {
        self.receiver.answer_incoming(receiver_id, decision)
    }

    /// End receiver session `receiver_id` from this side: playback
    /// stops, the sender's connection is closed and
    /// [`ManagerEvent::ReceiverStopped`] follows. Returns `false` when
    /// the session is already gone.
    pub fn stop_receiver_session(&self, receiver_id: Uuid) -> bool {
        self.receiver.stop_session(receiver_id)
    }

    /// Add a receiver discovery does not see, such as one entered by
    /// address. It is reported as [`ManagerEvent::DeviceFound`] like a
    /// discovered one and stays until [`Self::remove_device`], also
    /// across [`Self::stop_discovery`]. Adding it again replaces it.
    /// A device of a protocol that is turned off is kept aside and
    /// reported once the protocol is turned on.
    ///
    /// # Errors
    ///
    /// [`FerricastError::Protocol`] when no handler for the device's
    /// protocol is registered, since it could never be cast to.
    pub async fn add_device(&self, device: Device) -> Result<()> {
        if !self.protocols.iter().any(|p| p.protocol == device.protocol) {
            return Err(FerricastError::Protocol(format!(
                "No handler for {}",
                device.protocol
            )));
        }
        let mut state = self.discovery.lock().await;
        state.added.insert(device.id);
        if self.switches.is_off(device.protocol) {
            state.parked.insert(device.id, device);
            return Ok(());
        }
        drop(state);
        let previous = self
            .devices
            .write()
            .await
            .insert(device.id, device.clone());
        if previous.as_ref() != Some(&device) {
            tracing::info!(name = %device.name, protocol = device.protocol, "Device added");
            let _ = self.event_tx.send(ManagerEvent::DeviceFound(device)).await;
        }
        Ok(())
    }

    /// Remove a device, reporting [`ManagerEvent::DeviceLost`]. Returns
    /// whether it was known.
    pub async fn remove_device(&self, device_id: Uuid) -> bool {
        let mut state = self.discovery.lock().await;
        state.added.remove(&device_id);
        if state.parked.remove(&device_id).is_some() {
            // Reported lost when its protocol was turned off.
            return true;
        }
        drop(state);
        let removed = self.devices.write().await.remove(&device_id).is_some();
        if removed {
            tracing::info!(?device_id, "Device removed");
            let _ = self.event_tx.send(ManagerEvent::DeviceLost(device_id)).await;
        }
        removed
    }

    pub async fn devices(&self) -> Vec<Device> {
        self.devices.read().await.values().cloned().collect()
    }

    /// Devices with a stream that is starting or running.
    pub fn active_streams(&self) -> Vec<Device> {
        lock_registry(&self.streams).devices()
    }

    /// Start streaming `source` to `device_id`.
    ///
    /// Resolves once the stream is up (capture running, encoder sized
    /// to the device, receiver session set up); the stream then runs
    /// on its own task until [`Self::stop_stream`], a receiver-side
    /// stop, or an unrecoverable error. Progress and the outcome are
    /// also published as `StreamStarting` → `StreamStarted` /
    /// `StreamError` → `StreamStopped` events. A `stop_stream` while
    /// starting aborts the start.
    ///
    /// # Errors
    ///
    /// [`FerricastError::SessionAlreadyActive`] when the device already
    /// has a stream, [`FerricastError::DeviceNotFound`] for an unknown
    /// device, [`FerricastError::ProtocolDisabled`] for a device whose
    /// protocol is turned off, otherwise whatever capture, encoder or
    /// the receiver handshake failed with.
    pub async fn start_stream(
        &self,
        device_id: Uuid,
        source: CaptureSource,
        capture: impl ScreenCapture + 'static,
        encoder: impl VideoEncoder + 'static,
        mut config: StreamConfig,
    ) -> Result<()> {
        if config.port_range.is_none() {
            config.port_range = self.port_range;
        }
        let known = self.devices.read().await.get(&device_id).cloned();
        let Some(device) = known else {
            return Err(match self.discovery.lock().await.parked.get(&device_id) {
                Some(parked) => FerricastError::ProtocolDisabled(parked.protocol),
                None => FerricastError::DeviceNotFound(device_id.to_string()),
            });
        };
        let proto = self
            .protocols
            .iter()
            .find(|p| p.protocol == device.protocol)
            .ok_or_else(|| {
                FerricastError::Protocol(format!("No handler for {}", device.protocol))
            })?;

        let (generation, mut cancel) = lock_registry(&self.streams).reserve(&device)?;
        let mut reservation = Reservation {
            registry: self.streams.clone(),
            id: device_id,
            generation,
            armed: true,
        };
        // Checked once reserved: turning the protocol off from now on
        // finds this stream and stops it.
        if self.switches.is_off(proto.protocol) {
            return Err(FerricastError::ProtocolDisabled(proto.protocol));
        }
        let _ = self
            .event_tx
            .send(ManagerEvent::StreamStarting { device_id })
            .await;

        let request = StreamRequest {
            device,
            source,
            capture,
            encoder,
            config,
            gpu: self.gpu.clone(),
            create_session: proto.create_session.clone(),
            event_tx: self.event_tx.clone(),
        };
        let prepared = tokio::select! {
            biased;
            () = cancel.cancelled() => None,
            r = request.prepare() => Some(r),
        };
        let task = match prepared {
            Some(Ok(task)) => task,
            Some(Err(e)) => {
                drop(reservation);
                StreamEnd::Failed(e.to_string())
                    .report(&self.event_tx, device_id)
                    .await;
                return Err(e);
            }
            None => {
                drop(reservation);
                StreamEnd::Cancelled.report(&self.event_tx, device_id).await;
                return Err(FerricastError::Streaming(
                    "stream stopped while starting".into(),
                ));
            }
        };

        // Spawn and attach under the registry lock so the task can't
        // finish and release its entry before it is attached.
        let attached = {
            let mut registry = lock_registry(&self.streams);
            registry.is_current(device_id, generation) && {
                let streams = self.streams.clone();
                let event_tx = self.event_tx.clone();
                let handle = tokio::spawn(async move {
                    let end = task.run(cancel).await;
                    lock_registry(&streams).release(device_id, generation);
                    end.report(&event_tx, device_id).await;
                });
                registry.attach(device_id, generation, handle)
            }
        };
        if !attached {
            drop(reservation);
            StreamEnd::Cancelled.report(&self.event_tx, device_id).await;
            return Err(FerricastError::Streaming(
                "stream stopped while starting".into(),
            ));
        }
        reservation.armed = false;
        Ok(())
    }

    /// Stop the stream on `device_id` (also aborts one that is still
    /// starting) and wait for its cleanup, at most 5 s.
    ///
    /// # Errors
    ///
    /// [`FerricastError::NoActiveSession`] when the device has no
    /// stream.
    pub async fn stop_stream(&self, device_id: Uuid) -> Result<()> {
        let stream = lock_registry(&self.streams)
            .take(device_id)
            .ok_or(FerricastError::NoActiveSession)?;
        tracing::info!(name = %stream.device.name, "Stopping stream");
        // Dropping the sender is the stop signal.
        drop(stream.cancel_tx);
        let Some(task) = stream.task else {
            // Still starting: `start_stream` sees the signal, cleans up
            // and reports the outcome itself.
            return Ok(());
        };
        let abort = task.abort_handle();
        match tokio::time::timeout(STOP_TIMEOUT, task).await {
            Ok(Ok(())) => {}
            Ok(Err(e)) => tracing::warn!(?e, "stream task panicked during shutdown"),
            Err(_) => {
                tracing::warn!(name = %stream.device.name, "stream task did not finish in time; aborting");
                abort.abort();
                let _ = self
                    .event_tx
                    .send(ManagerEvent::StreamStopped {
                        device_id,
                        reason: None,
                    })
                    .await;
            }
        }
        Ok(())
    }

    /// Stop every stream.
    pub async fn stop_all_streams(&self) {
        let ids = lock_registry(&self.streams).ids();
        for id in ids {
            let _ = self.stop_stream(id).await;
        }
    }

    /// Stop streams, receivers and discovery.
    ///
    /// # Errors
    ///
    /// The discovery stop error, if any.
    pub async fn shutdown(&mut self) -> Result<()> {
        self.stop_all_streams().await;
        let _ = self.stop_receivers().await;
        self.stop_discovery().await
    }
}

impl StreamManager {
    /// Start a builder for ergonomic construction.
    ///
    /// ```no_run
    /// use ferricast::StreamManager;
    /// let (manager, events) = StreamManager::builder()
    ///     .with_chromecast()
    ///     .build_with_events();
    /// # drop((manager, events));
    /// ```
    #[must_use]
    pub fn builder() -> StreamManagerBuilder {
        StreamManagerBuilder::default()
    }

    /// This machine's GPUs (sysfs; empty off Linux), each with the compiled
    /// hardware video encoders and decoders that run on it: the choices
    /// for [`StreamManagerBuilder::with_gpu`] (`--list-gpus`).
    #[must_use]
    pub fn gpus() -> Vec<ferricast_codec::GpuReport> {
        use ferricast_decoder::{Av1Decoder, H264Decoder, H265Decoder, Vp8Decoder, Vp9Decoder};
        use ferricast_encoder::h264::H264Encoder;
        use ferricast_encoder::h265::H265Encoder;
        ferricast_codec::GpuReport::scan(
            &[H264Encoder::registry(), H265Encoder::registry()],
            &[
                H264Decoder::registry(),
                H265Decoder::registry(),
                Vp8Decoder::registry(),
                Vp9Decoder::registry(),
                Av1Decoder::registry(),
            ],
        )
    }

    /// Which GPU the hardware encoders and decoders run on.
    #[must_use]
    pub fn gpu(&self) -> &GpuPreference {
        &self.gpu
    }

    /// The port range new streams' server sockets use, `None` for
    /// ports the OS picks.
    #[must_use]
    pub fn port_range(&self) -> Option<(u16, u16)> {
        self.port_range
    }

    /// Changes the port range of streams started from now on (running
    /// ones keep their sockets). A stream whose
    /// `StreamConfig::port_range` is set keeps its own.
    pub fn set_port_range(&mut self, range: Option<(u16, u16)>) {
        self.port_range = range;
    }

    /// Changes the GPU preference for streams and receiver sessions
    /// started from now on (running ones keep their GPU; receivers pick it
    /// up when they are started again).
    pub fn set_gpu(&mut self, gpu: GpuPreference) {
        self.receiver.gpu = gpu.clone();
        self.gpu = gpu;
    }
}

/// Fluent builder for [`StreamManager`].
///
/// Each `with_*` helper registers a protocol handler. The generic
/// [`Self::register`] method takes any [`ProtocolHandler`] for
/// protocols that aren't exposed as a first-class convenience yet
/// (or that live outside the workspace).
#[derive(Default)]
pub struct StreamManagerBuilder {
    manager: StreamManager,
}

impl StreamManagerBuilder {
    /// Register an arbitrary protocol handler.
    #[must_use]
    pub fn register<H>(mut self) -> Self
    where
        H: ProtocolHandler + Clone + Default + 'static,
    {
        self.manager.register::<H>();
        self
    }

    /// Register the Chromecast (`CASTv2`) handler.
    #[cfg(feature = "chromecast")]
    #[must_use]
    pub fn with_chromecast(self) -> Self {
        self.register::<ferricast_chromecast::ChromecastHandler>()
    }

    #[cfg(feature = "airplay")]
    #[must_use]
    pub fn with_airplay(self) -> Self {
        self.register::<ferricast_airplay::AirPlayHandler>()
    }

    /// Register the Miracast (Wi-Fi Display) sender.
    ///
    /// Discovers MS-MICE sinks over mDNS and drives WFD M1-M7 + MPEG2-TS
    /// over RTP against them. On Linux the handler additionally runs
    /// Wi-Fi Direct discovery via `wpa_supplicant`; on Windows it does
    /// so through WinRT's `Windows.Devices.WiFiDirect`. macOS has no
    /// Wi-Fi Direct, which [`ProtocolHandler::availability`] reports;
    /// a radio that cannot do it (no P2P support, IWD-managed wifi,
    /// missing WDI driver) leaves the MS-MICE sinks and a warning in
    /// the log.
    #[must_use]
    pub fn with_miracast(self) -> Self {
        self.register::<ferricast_miracast::MiracastHandler>()
    }

    /// Register a Miracast *receiver* — advertise this process as a
    /// `_display._tcp` MS-MICE sink and accept WFD M1-M7 from Windows
    /// "Cast to" / Android Smart View.
    #[must_use]
    pub fn with_miracast_receiver(self, receiver: ferricast_miracast::MiracastReceiver) -> Self {
        self.with_receiver(receiver).with_miracast_decoders()
    }

    /// Register the decoders the Miracast receiver needs (H.264), for a
    /// manager that registers the receiver later with
    /// [`StreamManager::replace_receiver`].
    #[must_use]
    pub fn with_miracast_decoders(self) -> Self {
        self.register_video_decoder::<ferricast_decoder::H264Decoder>()
    }

    /// Register the Chromecast *receiver* — advertise this process
    /// as a Cast target and accept LOAD / PLAY / PAUSE / SEEK from
    /// senders.
    #[cfg(feature = "chromecast")]
    #[must_use]
    pub fn with_chromecast_receiver(self) -> Self {
        self.register_receiver::<ferricast_chromecast::ChromecastReceiver>()
    }

    /// [`Self::with_chromecast_receiver`] advertising `name` instead of
    /// the default one.
    #[cfg(feature = "chromecast")]
    #[must_use]
    pub fn with_chromecast_receiver_named(self, name: impl Into<String>) -> Self {
        self.with_receiver(ferricast_chromecast::ChromecastReceiver::new(name))
    }

    /// Register the AirPlay *receiver* — advertise this process as an
    /// AirPlay target and play the screen and audio Apple devices (and
    /// ferricast's AirPlay sender) mirror to it. Also registers the audio
    /// decoders AirPlay needs (AAC-ELD with `fdk-aac`, ALAC). Build the
    /// receiver with [`ferricast_airplay::AirPlayReceiver::new`], which
    /// loads its persisted identity.
    #[cfg(feature = "airplay")]
    #[must_use]
    pub fn with_airplay_receiver(self, receiver: ferricast_airplay::AirPlayReceiver) -> Self {
        self.with_receiver(receiver).with_airplay_decoders()
    }

    /// Register the audio decoders the AirPlay receiver needs (AAC-ELD
    /// with `fdk-aac`, ALAC), for a manager that registers the receiver
    /// later with [`StreamManager::replace_receiver`].
    #[cfg(feature = "airplay")]
    #[must_use]
    pub fn with_airplay_decoders(self) -> Self {
        #[cfg(feature = "fdk-aac")]
        let builder = self.register_audio_decoder::<ferricast_decoder::AacEldDecoder>();
        #[cfg(not(feature = "fdk-aac"))]
        let builder = self;
        builder.register_audio_decoder::<ferricast_decoder::AlacDecoder>()
    }

    /// Register the bundled H.264 video decoder facade
    /// ([`ferricast_decoder::H264Decoder`]).
    #[must_use]
    pub fn with_h264_decoder(self) -> Self {
        self.register_video_decoder::<ferricast_decoder::H264Decoder>()
    }

    /// Register the bundled AAC audio decoder
    /// ([`ferricast_decoder::AacDecoder`]).
    #[cfg(feature = "aac")]
    #[must_use]
    pub fn with_aac_decoder(self) -> Self {
        self.register_audio_decoder::<ferricast_decoder::AacDecoder>()
    }

    /// Register a receiver-side protocol handler.
    #[must_use]
    pub fn register_receiver<P>(mut self) -> Self
    where
        P: ReceiverProtocol + Clone + Default + 'static,
    {
        self.manager.register_receiver::<P>();
        self
    }

    /// Register a configured receiver-side protocol instance (custom
    /// port, friendly name, …).
    #[must_use]
    pub fn with_receiver<P>(mut self, protocol: P) -> Self
    where
        P: ReceiverProtocol + 'static,
    {
        self.manager.register_receiver_instance(protocol);
        self
    }

    /// Register a video decoder factory. See
    /// [`StreamManager::register_video_decoder`] for ordering.
    #[must_use]
    pub fn register_video_decoder<D>(mut self) -> Self
    where
        D: VideoDecoder + Default + 'static,
    {
        self.manager.register_video_decoder::<D>();
        self
    }

    #[must_use]
    pub fn register_audio_decoder<D>(mut self) -> Self
    where
        D: AudioDecoder + Default + 'static,
    {
        self.manager.register_audio_decoder::<D>();
        self
    }

    /// Set the sink factory the receiver pipeline asks for a
    /// destination whenever a new transmission arrives. The GUI
    /// typically opens a new window inside this callback.
    #[must_use]
    pub fn set_sink_factory<F, Fut>(mut self, factory: F) -> Self
    where
        F: Fn(&RemoteSender, &MediaInfo) -> Fut + Send + Sync + 'static,
        Fut: Future<Output = Result<Box<dyn FrameSink>>> + Send + 'static,
    {
        self.manager.set_sink_factory(factory);
        self
    }

    /// Restrict every protocol's server sockets to ports in
    /// `start..=end`. Applied to all future `start_stream` calls
    /// (callers that explicitly set `StreamConfig::port_range` take
    /// precedence). Useful for firewall-managed hosts: open exactly
    /// this range and nothing else reaches the device.
    #[must_use]
    pub fn with_port_range(mut self, start: u16, end: u16) -> Self {
        self.manager.port_range = Some((start, end));
        self
    }

    /// Make new senders wait up to `window` for the user's Accept or
    /// Reject. See [`StreamManager::set_incoming_confirmation`].
    #[must_use]
    pub fn with_incoming_confirmation(self, window: Duration) -> Self {
        self.manager.set_incoming_confirmation(Some(window));
        self
    }

    /// Run the hardware encoders and decoders on `gpu` (see
    /// [`GpuPreference`]; `FERRICAST_GPU` overrides `Auto` at run time).
    #[must_use]
    pub fn with_gpu(mut self, gpu: GpuPreference) -> Self {
        self.manager.set_gpu(gpu);
        self
    }

    /// Finalize the builder and return the manager. The event
    /// receiver stays inside the manager; call
    /// [`StreamManager::take_event_rx`] when you need it.
    pub fn build(self) -> StreamManager {
        self.manager
    }

    /// Finalize and split out the event receiver in one step — the
    /// common shape for apps that wrap the manager in `Arc<Mutex<_>>`
    /// and need the rx accessible from a separate task.
    ///
    /// # Panics
    /// Never: a freshly built manager still owns its event receiver.
    pub fn build_with_events(
        mut self,
    ) -> (StreamManager, tokio::sync::mpsc::Receiver<ManagerEvent>) {
        let rx = self
            .manager
            .take_event_rx()
            .expect("freshly built manager always has its event_rx");
        (self.manager, rx)
    }
}

#[cfg(test)]
mod tests {
    use ferricast_core::DeviceCapabilities;

    use super::*;
    use crate::test_support::{FakeCapture, FakeEncoder, SessionScript, device, session_factory};

    struct NoDiscovery;

    impl ErasedDiscovery for NoDiscovery {
        fn start(&mut self, _tx: mpsc::Sender<DiscoveryEvent>) -> BoxFut<'_, Result<()>> {
            Box::pin(async { Ok(()) })
        }
        fn stop(&mut self) -> BoxFut<'_, Result<()>> {
            Box::pin(async { Ok(()) })
        }
    }

    async fn manager_with(scripts: Vec<SessionScript>) -> (StreamManager, Device) {
        let mut manager = StreamManager::default();
        let (factory, _log) = session_factory(scripts);
        manager.protocols.push(RegisteredProtocol {
            protocol: "fake",
            create_discovery: Box::new(|| Box::new(NoDiscovery) as Box<dyn ErasedDiscovery>),
            create_session: factory,
        });
        let device = device(DeviceCapabilities::default());
        manager
            .devices
            .write()
            .await
            .insert(device.id, device.clone());
        (manager, device)
    }

    fn source() -> CaptureSource {
        CaptureSource::FullScreen { monitor: None }
    }

    fn drain(rx: &mut mpsc::Receiver<ManagerEvent>) -> Vec<ManagerEvent> {
        std::iter::from_fn(|| rx.try_recv().ok()).collect()
    }

    /// Announces the same device `times` times, then a changed copy.
    struct RepeatingDiscovery {
        device: Device,
        times: usize,
    }

    impl ErasedDiscovery for RepeatingDiscovery {
        fn start(&mut self, tx: mpsc::Sender<DiscoveryEvent>) -> BoxFut<'_, Result<()>> {
            let device = self.device.clone();
            let times = self.times;
            Box::pin(async move {
                for _ in 0..times {
                    let _ = tx.send(DiscoveryEvent::DeviceFound(device.clone())).await;
                }
                let mut renamed = device;
                renamed.name = "renamed".into();
                let _ = tx.send(DiscoveryEvent::DeviceFound(renamed)).await;
                Ok(())
            })
        }
        fn stop(&mut self) -> BoxFut<'_, Result<()>> {
            Box::pin(async { Ok(()) })
        }
    }

    #[tokio::test]
    async fn added_devices_are_reported_and_survive_discovery_stop() {
        let (mut manager, discovered) = manager_with(Vec::new()).await;
        let mut events = manager.take_event_rx().unwrap();
        let added = device(DeviceCapabilities::default());
        manager.add_device(added.clone()).await.unwrap();
        manager.add_device(added.clone()).await.unwrap();
        let found: Vec<_> = drain(&mut events)
            .into_iter()
            .filter_map(|e| match e {
                ManagerEvent::DeviceFound(d) => Some(d.id),
                _ => None,
            })
            .collect();
        assert_eq!(found, [added.id], "an unchanged re-add is not news");

        manager.stop_discovery().await.unwrap();
        let ids: Vec<_> = manager.devices().await.iter().map(|d| d.id).collect();
        assert_eq!(ids, [added.id]);
        assert!(
            drain(&mut events)
                .iter()
                .any(|e| matches!(e, ManagerEvent::DeviceLost(id) if *id == discovered.id))
        );

        assert!(manager.remove_device(added.id).await);
        assert!(!manager.remove_device(added.id).await);
        assert!(manager.devices().await.is_empty());
        let lost: Vec<_> = drain(&mut events)
            .into_iter()
            .filter_map(|e| match e {
                ManagerEvent::DeviceLost(id) => Some(id),
                _ => None,
            })
            .collect();
        assert_eq!(lost, [added.id]);
    }

    #[tokio::test]
    async fn adding_a_device_without_a_handler_fails() {
        let manager = StreamManager::default();
        let mut orphan = device(DeviceCapabilities::default());
        orphan.protocol = "nobody";
        assert!(manager.add_device(orphan).await.is_err());
        assert!(manager.devices().await.is_empty());
    }

    #[tokio::test]
    async fn unchanged_reannouncements_are_not_reported_again() {
        let mut manager = StreamManager::default();
        let device = device(DeviceCapabilities::default());
        let announced = device.clone();
        manager.protocols.push(RegisteredProtocol {
            protocol: "fake",
            create_discovery: Box::new(move || {
                Box::new(RepeatingDiscovery {
                    device: announced.clone(),
                    times: 40,
                }) as Box<dyn ErasedDiscovery>
            }),
            create_session: session_factory(Vec::new()).0,
        });
        let mut events = manager.take_event_rx().unwrap();
        manager.start_discovery().await.unwrap();
        let mut names = Vec::new();
        while names.len() < 2 {
            let ev = tokio::time::timeout(Duration::from_secs(5), events.recv())
                .await
                .expect("discovery events")
                .expect("event channel open");
            if let ManagerEvent::DeviceFound(d) = ev {
                names.push(d.name);
            }
        }
        assert_eq!(names, [device.name.clone(), "renamed".to_string()]);
        assert!(drain(&mut events).is_empty());
        assert_eq!(manager.devices().await.len(), 1);
    }

    #[test]
    fn registry_rejects_a_second_reservation() {
        let mut reg = StreamRegistry::default();
        let d = device(DeviceCapabilities::default());
        assert!(reg.reserve(&d).is_ok());
        assert!(matches!(
            reg.reserve(&d),
            Err(FerricastError::SessionAlreadyActive(_))
        ));
    }

    #[test]
    fn registry_release_only_removes_its_own_generation() {
        let mut reg = StreamRegistry::default();
        let d = device(DeviceCapabilities::default());
        let (old, _rx) = reg.reserve(&d).unwrap();
        assert!(reg.take(d.id).is_some());
        let (new, _rx2) = reg.reserve(&d).unwrap();
        assert_ne!(old, new);
        // The old task finishing must not remove the new stream.
        assert!(!reg.release(d.id, old));
        assert!(reg.is_current(d.id, new));
        assert!(reg.release(d.id, new));
        assert!(reg.devices().is_empty());
    }

    #[tokio::test]
    async fn registry_refuses_to_attach_after_stop() {
        let mut reg = StreamRegistry::default();
        let d = device(DeviceCapabilities::default());
        let (generation, _rx) = reg.reserve(&d).unwrap();
        reg.take(d.id);
        assert!(!reg.attach(d.id, generation, tokio::spawn(async {})));
    }

    #[test]
    fn dropped_reservation_frees_the_device() {
        let registry = Arc::new(std::sync::Mutex::new(StreamRegistry::default()));
        let d = device(DeviceCapabilities::default());
        let (generation, _rx) = lock_registry(&registry).reserve(&d).unwrap();
        drop(Reservation {
            registry: registry.clone(),
            id: d.id,
            generation,
            armed: true,
        });
        assert!(lock_registry(&registry).devices().is_empty());
    }

    #[tokio::test(start_paused = true)]
    async fn duplicate_start_is_rejected_and_stop_cleans_up() {
        let (mut manager, device) = manager_with(vec![SessionScript::default()]).await;
        let mut events = manager.take_event_rx().unwrap();
        let start = || {
            manager.start_stream(
                device.id,
                source(),
                FakeCapture::new(&[(64, 36)]),
                FakeEncoder::default(),
                StreamConfig::default(),
            )
        };
        start().await.unwrap();
        assert_eq!(manager.active_streams().len(), 1);
        assert!(matches!(
            start().await,
            Err(FerricastError::SessionAlreadyActive(_))
        ));

        manager.stop_stream(device.id).await.unwrap();
        assert!(manager.active_streams().is_empty());
        let events = drain(&mut events);
        assert!(
            events
                .iter()
                .any(|e| matches!(e, ManagerEvent::StreamStopped { reason: None, .. }))
        );

        // The device is free again.
        start().await.unwrap();
        manager.stop_all_streams().await;
        assert!(manager.active_streams().is_empty());
    }

    #[tokio::test(start_paused = true)]
    async fn stop_while_starting_aborts_the_start() {
        let (manager, device) = manager_with(vec![SessionScript::default()]).await;
        let manager = Arc::new(manager);
        let starting = {
            let manager = manager.clone();
            tokio::spawn(async move {
                manager
                    .start_stream(
                        device.id,
                        source(),
                        FakeCapture::new(&[(64, 36)])
                            .with_first_frame_delay(Duration::from_secs(20)),
                        FakeEncoder::default(),
                        StreamConfig::default(),
                    )
                    .await
            })
        };
        tokio::time::sleep(Duration::from_secs(1)).await;
        assert_eq!(manager.active_streams().len(), 1);
        manager.stop_stream(device.id).await.unwrap();
        assert!(starting.await.unwrap().is_err());
        assert!(manager.active_streams().is_empty());
    }

    #[tokio::test(start_paused = true)]
    async fn remote_stop_frees_the_device_and_reports_the_reason() {
        let (mut manager, device) = manager_with(vec![SessionScript {
            remote_stop_after: Some(3),
            ..SessionScript::default()
        }])
        .await;
        let mut events = manager.take_event_rx().unwrap();
        manager
            .start_stream(
                device.id,
                source(),
                FakeCapture::new(&[(64, 36)]),
                FakeEncoder::default(),
                StreamConfig::default(),
            )
            .await
            .unwrap();
        let reason = loop {
            match events.recv().await {
                Some(ManagerEvent::StreamStopped { reason, .. }) => break reason,
                Some(_) => {}
                None => panic!("event channel closed"),
            }
        };
        assert_eq!(reason.as_deref(), Some("stopped on the TV"));
        assert!(manager.active_streams().is_empty());
        assert!(matches!(
            manager.stop_stream(device.id).await,
            Err(FerricastError::NoActiveSession)
        ));
    }

    #[tokio::test(start_paused = true)]
    async fn turning_a_protocol_off_drops_its_devices_and_refuses_streams() {
        let (mut manager, discovered) = manager_with(vec![SessionScript::default()]).await;
        let mut events = manager.take_event_rx().unwrap();
        let mut added = device(DeviceCapabilities::default());
        added.name = "entered by address".into();
        manager.add_device(added.clone()).await.unwrap();
        manager
            .start_stream(
                discovered.id,
                source(),
                FakeCapture::new(&[(64, 36)]),
                FakeEncoder::default(),
                StreamConfig::default(),
            )
            .await
            .unwrap();
        drain(&mut events);

        manager.set_protocol_enabled("fake", false).await.unwrap();
        assert!(manager.active_streams().is_empty());
        assert!(manager.devices().await.is_empty());
        assert!(manager.enabled_protocols().is_empty());
        assert!(!manager.is_protocol_enabled("fake"));
        let lost: HashSet<Uuid> = drain(&mut events)
            .into_iter()
            .filter_map(|e| match e {
                ManagerEvent::DeviceLost(id) => Some(id),
                _ => None,
            })
            .collect();
        assert_eq!(lost, HashSet::from([discovered.id, added.id]));
        let start = |id| {
            manager.start_stream(
                id,
                source(),
                FakeCapture::new(&[(64, 36)]),
                FakeEncoder::default(),
                StreamConfig::default(),
            )
        };
        assert!(matches!(
            start(added.id).await,
            Err(FerricastError::ProtocolDisabled("fake"))
        ));
        assert!(matches!(
            start(discovered.id).await,
            Err(FerricastError::DeviceNotFound(_))
        ));

        // Turning it back on gives back only the device added by hand.
        manager.set_protocol_enabled("fake", true).await.unwrap();
        assert_eq!(manager.enabled_protocols(), ["fake"]);
        assert_eq!(manager.devices().await, [added.clone()]);
        assert!(
            drain(&mut events)
                .iter()
                .any(|e| matches!(e, ManagerEvent::DeviceFound(d) if d.id == added.id))
        );
        assert!(matches!(
            manager.set_protocol_enabled("nope", false).await,
            Err(FerricastError::Protocol(_))
        ));
    }

    #[tokio::test]
    async fn a_protocol_turned_on_while_discovering_starts_its_discovery() {
        let mut manager = StreamManager::default();
        let device = device(DeviceCapabilities::default());
        let announced = device.clone();
        manager.protocols.push(RegisteredProtocol {
            protocol: "fake",
            create_discovery: Box::new(move || {
                Box::new(RepeatingDiscovery {
                    device: announced.clone(),
                    times: 1,
                }) as Box<dyn ErasedDiscovery>
            }),
            create_session: session_factory(Vec::new()).0,
        });
        let mut events = manager.take_event_rx().unwrap();
        let mut found = async || loop {
            let ev = tokio::time::timeout(Duration::from_secs(5), events.recv())
                .await
                .expect("discovery events")
                .expect("event channel open");
            if let ManagerEvent::DeviceFound(d) = ev {
                break d.id;
            }
        };

        manager.set_protocol_enabled("fake", false).await.unwrap();
        manager.start_discovery().await.unwrap();
        assert!(manager.discovery.lock().await.handles.is_empty());
        manager.set_protocol_enabled("fake", true).await.unwrap();
        assert_eq!(found().await, device.id);
        assert_eq!(manager.discovery.lock().await.handles.len(), 1);
        manager.set_protocol_enabled("fake", false).await.unwrap();
        assert!(manager.discovery.lock().await.handles.is_empty());
        assert!(manager.devices().await.is_empty());
        manager.stop_discovery().await.unwrap();
    }

    #[tokio::test]
    async fn the_port_range_applies_to_streams_started_later() {
        let (mut manager, _) = manager_with(Vec::new()).await;
        assert_eq!(manager.port_range(), None);
        manager.set_port_range(Some((7300, 7331)));
        assert_eq!(manager.port_range(), Some((7300, 7331)));
    }

    /// A receiver protocol whose senders are scripted by the test: each
    /// [`FakeConn`] sent on `incoming` is one sender connecting.
    mod fake_receiver {
        use std::sync::atomic::{AtomicBool, AtomicUsize, Ordering};

        use ferricast_core::{
            AdvertiseInfo, Advertiser, Codec, ControlSession, MediaCommand, MediaInfo,
            MediaPacket, MediaPuller, PlaybackState, PullSpec, ReceiverProtocol,
        };

        use super::*;

        pub(super) struct FakeConn {
            pub(super) remote: RemoteSender,
            pub(super) commands: mpsc::Receiver<MediaCommand>,
            pub(super) closed: Arc<AtomicBool>,
        }

        /// Counts the advertisements it starts.
        pub(super) struct FakeAdvertiser(Arc<AtomicUsize>);

        impl Advertiser for FakeAdvertiser {
            const PROTOCOL: &'static str = "fake";
            async fn start(&mut self, _info: AdvertiseInfo) -> Result<()> {
                self.0.fetch_add(1, Ordering::SeqCst);
                Ok(())
            }
            async fn stop(&mut self) -> Result<()> {
                Ok(())
            }
            fn is_running(&self) -> bool {
                true
            }
        }

        pub(super) struct FakeControl {
            incoming: Arc<Mutex<mpsc::Receiver<FakeConn>>>,
            conn: Option<FakeConn>,
        }

        impl ControlSession for FakeControl {
            async fn accept(&mut self) -> Result<RemoteSender> {
                let conn = self.incoming.lock().await.recv().await;
                let conn =
                    conn.ok_or_else(|| FerricastError::Receiver("no more senders".into()))?;
                let remote = conn.remote.clone();
                self.conn = Some(conn);
                Ok(remote)
            }
            async fn next_command(&mut self) -> Result<MediaCommand> {
                let Some(conn) = self.conn.as_mut() else {
                    return std::future::pending().await;
                };
                conn.commands
                    .recv()
                    .await
                    .ok_or_else(|| FerricastError::RemoteStopped("sender left".into()))
            }
            async fn report_state(&mut self, _state: PlaybackState) -> Result<()> {
                Ok(())
            }
            async fn close(&mut self) -> Result<()> {
                if let Some(conn) = &self.conn {
                    conn.closed.store(true, Ordering::SeqCst);
                }
                Ok(())
            }
            fn is_alive(&self) -> bool {
                self.conn.is_some()
            }
        }

        pub(super) struct FakePuller;

        impl MediaPuller for FakePuller {
            async fn open(&mut self, _spec: PullSpec) -> Result<MediaInfo> {
                Err(FerricastError::Receiver("nothing to pull".into()))
            }
            async fn next(&mut self) -> Result<MediaPacket> {
                Err(FerricastError::Receiver("nothing to pull".into()))
            }
            async fn seek(&mut self, _position_us: u64) -> Result<()> {
                Ok(())
            }
            async fn close(&mut self) -> Result<()> {
                Ok(())
            }
        }

        pub(super) struct FakeReceiver {
            pub(super) incoming: Arc<Mutex<mpsc::Receiver<FakeConn>>>,
            pub(super) adverts: Arc<AtomicUsize>,
        }

        impl FakeReceiver {
            /// A receiver and the sender that connects senders to it.
            pub(super) fn new() -> (Self, mpsc::Sender<FakeConn>) {
                let (connect, incoming) = mpsc::channel(4);
                let receiver = Self {
                    incoming: Arc::new(Mutex::new(incoming)),
                    adverts: Arc::default(),
                };
                (receiver, connect)
            }
        }

        impl ReceiverProtocol for FakeReceiver {
            const PROTOCOL: &'static str = "fake";
            const SUPPORTED_CODECS: &'static [Codec] = &[Codec::H264];
            type Advertiser = FakeAdvertiser;
            type Control = FakeControl;
            type Puller = FakePuller;

            fn create_advertiser(&self) -> FakeAdvertiser {
                FakeAdvertiser(self.adverts.clone())
            }
            fn create_control(&self) -> Result<FakeControl> {
                Ok(FakeControl {
                    incoming: self.incoming.clone(),
                    conn: None,
                })
            }
            fn create_puller(&self) -> Result<FakePuller> {
                Ok(FakePuller)
            }
            fn advertise_info(&self) -> AdvertiseInfo {
                AdvertiseInfo {
                    friendly_name: "fake".into(),
                    port: 0,
                    capabilities: DeviceCapabilities::default(),
                    device_id: "fake".into(),
                    icon: bytes::Bytes::new(),
                    txt: HashMap::new(),
                }
            }
        }

        /// [`FakeReceiver`] under another protocol name.
        pub(super) struct OtherReceiver(pub(super) FakeReceiver);

        impl ReceiverProtocol for OtherReceiver {
            const PROTOCOL: &'static str = "other";
            const SUPPORTED_CODECS: &'static [Codec] = &[Codec::H264];
            type Advertiser = FakeAdvertiser;
            type Control = FakeControl;
            type Puller = FakePuller;

            fn create_advertiser(&self) -> FakeAdvertiser {
                self.0.create_advertiser()
            }
            fn create_control(&self) -> Result<FakeControl> {
                self.0.create_control()
            }
            fn create_puller(&self) -> Result<FakePuller> {
                self.0.create_puller()
            }
            fn advertise_info(&self) -> AdvertiseInfo {
                self.0.advertise_info()
            }
        }
    }

    use std::sync::atomic::{AtomicBool, Ordering};

    use fake_receiver::{FakeConn, FakeReceiver, OtherReceiver};
    use ferricast_core::MediaCommand;

    /// One connected sender: feed it commands, see whether we closed it.
    struct Sender {
        commands: mpsc::Sender<MediaCommand>,
        closed: Arc<AtomicBool>,
    }

    struct ReceiverHarness {
        manager: StreamManager,
        events: mpsc::Receiver<ManagerEvent>,
        connect: mpsc::Sender<FakeConn>,
    }

    impl ReceiverHarness {
        async fn start(confirm: Option<Duration>) -> Self {
            let (receiver, connect) = FakeReceiver::new();
            let mut manager = StreamManager::default();
            manager.register_receiver_instance(receiver);
            manager.set_sink_factory(|_, _| async {
                Err::<Box<dyn FrameSink>, _>(FerricastError::Receiver("no sink".into()))
            });
            manager.set_incoming_confirmation(confirm);
            let events = manager.take_event_rx().unwrap();
            manager.start_receivers().await.unwrap();
            Self {
                manager,
                events,
                connect,
            }
        }

        async fn connect(&self) -> Sender {
            Self::connect_to(&self.connect).await
        }

        async fn connect_to(connect: &mpsc::Sender<FakeConn>) -> Sender {
            let (commands, rx) = mpsc::channel(8);
            let closed = Arc::new(AtomicBool::new(false));
            connect
                .send(FakeConn {
                    remote: RemoteSender {
                        id: Uuid::new_v4(),
                        addr: std::net::IpAddr::from([192, 168, 1, 20]),
                        name: Some("Sergio's Mac".into()),
                    },
                    commands: rx,
                    closed: closed.clone(),
                })
                .await
                .unwrap();
            Sender { commands, closed }
        }

        async fn next_event(&mut self) -> ManagerEvent {
            tokio::time::timeout(Duration::from_mins(1), self.events.recv())
                .await
                .expect("an event in time")
                .expect("event channel open")
        }

        /// The incoming event of the next sender: its id and window.
        async fn incoming(&mut self) -> (Uuid, Option<Duration>) {
            loop {
                if let ManagerEvent::ReceiverIncoming {
                    receiver_id,
                    confirm_within,
                    ..
                } = self.next_event().await
                {
                    return (receiver_id, confirm_within);
                }
            }
        }

        async fn stopped(&mut self) -> Uuid {
            loop {
                match self.next_event().await {
                    ManagerEvent::ReceiverStopped { receiver_id } => return receiver_id,
                    ManagerEvent::ReceiverError { message, .. } => panic!("error: {message}"),
                    _ => {}
                }
            }
        }
    }

    #[tokio::test]
    async fn without_confirmation_senders_are_accepted_at_once() {
        let mut h = ReceiverHarness::start(None).await;
        let sender = h.connect().await;
        let (_, confirm_within) = h.incoming().await;
        assert_eq!(confirm_within, None);
        // The session reads commands right away: a disconnect ends it.
        drop(sender.commands);
        h.stopped().await;
        h.manager.stop_receivers().await.unwrap();
    }

    #[tokio::test]
    async fn rejected_sender_is_closed_and_the_session_ends() {
        let mut h = ReceiverHarness::start(Some(Duration::from_secs(15))).await;
        let sender = h.connect().await;
        let (id, confirm_within) = h.incoming().await;
        assert_eq!(confirm_within, Some(Duration::from_secs(15)));
        assert_eq!(h.manager.receiver_session_count(), 1);
        assert!(h.manager.answer_incoming(id, IncomingDecision::Reject));
        assert_eq!(h.stopped().await, id);
        assert!(sender.closed.load(Ordering::SeqCst));
        assert_eq!(h.manager.receiver_session_count(), 0);
        assert!(!h.manager.answer_incoming(id, IncomingDecision::Accept));
        h.manager.stop_receivers().await.unwrap();
    }

    #[tokio::test]
    async fn accepted_sender_keeps_its_session_until_stopped_here() {
        let mut h = ReceiverHarness::start(Some(Duration::from_secs(15))).await;
        let sender = h.connect().await;
        let (id, _) = h.incoming().await;
        // Commands sent while the user decides wait for the answer.
        sender.commands.send(MediaCommand::GetStatus).await.unwrap();
        assert!(h.manager.answer_incoming(id, IncomingDecision::Accept));
        tokio::time::sleep(Duration::from_millis(50)).await;
        assert!(!sender.closed.load(Ordering::SeqCst));
        assert_eq!(h.manager.receiver_session_count(), 1);
        assert!(h.manager.stop_receiver_session(id));
        assert_eq!(h.stopped().await, id);
        assert!(sender.closed.load(Ordering::SeqCst));
        h.manager.stop_receivers().await.unwrap();
    }

    #[tokio::test(start_paused = true)]
    async fn unanswered_sender_is_rejected_when_the_window_ends() {
        let mut h = ReceiverHarness::start(Some(Duration::from_secs(15))).await;
        let sender = h.connect().await;
        let (id, _) = h.incoming().await;
        tokio::time::sleep(Duration::from_secs(14)).await;
        assert!(!sender.closed.load(Ordering::SeqCst));
        assert_eq!(h.stopped().await, id);
        assert!(sender.closed.load(Ordering::SeqCst));
        h.manager.stop_receivers().await.unwrap();
    }

    #[tokio::test]
    async fn pairing_codes_reach_the_user_while_the_cast_waits() {
        let mut h = ReceiverHarness::start(Some(Duration::from_secs(15))).await;
        let sender = h.connect().await;
        let (id, _) = h.incoming().await;
        sender
            .commands
            .send(MediaCommand::PairingPin(Some("4821".into())))
            .await
            .unwrap();
        let pin = loop {
            if let ManagerEvent::ReceiverPin { receiver_id, pin } = h.next_event().await {
                assert_eq!(receiver_id, id);
                break pin;
            }
        };
        assert_eq!(pin.as_deref(), Some("4821"));
        // The sender leaving while the user decides ends the session.
        drop(sender.commands);
        assert_eq!(h.stopped().await, id);
        h.manager.stop_receivers().await.unwrap();
    }

    #[tokio::test]
    async fn replacing_a_receiver_restarts_only_that_protocol() {
        let mut h = ReceiverHarness::start(None).await;
        let (other, connect_other) = FakeReceiver::new();
        let other_adverts = other.adverts.clone();
        h.manager.replace_receiver(OtherReceiver(other)).await;
        assert!(h.manager.receivers_running());
        assert_eq!(h.manager.registered_receivers(), ["fake", "other"]);
        assert_eq!(other_adverts.load(Ordering::SeqCst), 1);

        let fake_sender = h.connect().await;
        h.incoming().await;
        let other_sender = ReceiverHarness::connect_to(&connect_other).await;
        h.incoming().await;
        assert_eq!(h.manager.receiver_session_count(), 2);

        let (fake, connect_fake) = FakeReceiver::new();
        let fake_adverts = fake.adverts.clone();
        h.manager.replace_receiver(fake).await;
        assert_eq!(h.manager.registered_receivers(), ["fake", "other"]);
        assert_eq!(fake_adverts.load(Ordering::SeqCst), 1);
        assert_eq!(other_adverts.load(Ordering::SeqCst), 1);
        assert!(fake_sender.closed.load(Ordering::SeqCst));
        assert!(!other_sender.closed.load(Ordering::SeqCst));
        assert_eq!(h.manager.receiver_session_count(), 1);
        // The new instance accepts senders.
        let _new_sender = ReceiverHarness::connect_to(&connect_fake).await;
        h.incoming().await;

        assert!(h.manager.remove_receiver("other").await);
        assert!(!h.manager.remove_receiver("other").await);
        assert!(other_sender.closed.load(Ordering::SeqCst));
        assert_eq!(h.manager.registered_receivers(), ["fake"]);
        h.manager.stop_receivers().await.unwrap();
        assert!(!h.manager.receivers_running());
    }
}
