//! Wi-Fi Direct through WinRT.
//!
//! Drives `Windows.Devices.WiFiDirect`, which a desktop process can use
//! without a package identity: publishes the WFD element that makes
//! peers list this host as a Miracast device, finds the peers that are
//! sinks, and connects to one or accepts the connection a source asks
//! for. Windows forms the group and hands out its addresses itself, so
//! what comes out is a [`P2pLink`] with both ends' addresses on it.
//!
//! The radio advertises one set of elements for the whole process.
//! `Presence` keeps it describing every client here.

use std::collections::HashMap;
use std::future::IntoFuture;
use std::sync::{Arc, Mutex, MutexGuard, PoisonError};
use std::time::Duration;

use thiserror::Error;
use tokio::sync::{Notify, mpsc, watch};
use windows::Devices::Enumeration::{
    DeviceInformation, DeviceInformationCustomPairing, DeviceInformationKind,
    DeviceInformationUpdate, DevicePairingKinds, DevicePairingProtectionLevel,
    DevicePairingRequestedEventArgs, DevicePairingResult, DevicePairingResultStatus, DeviceWatcher,
};
use windows::Devices::WiFiDirect::{
    WiFiDirectAdvertisementListenStateDiscoverability, WiFiDirectAdvertisementPublisher,
    WiFiDirectAdvertisementPublisherStatus, WiFiDirectAdvertisementPublisherStatusChangedEventArgs,
    WiFiDirectConfigurationMethod, WiFiDirectConnectionListener, WiFiDirectConnectionParameters,
    WiFiDirectConnectionRequest, WiFiDirectConnectionRequestedEventArgs,
    WiFiDirectConnectionStatus, WiFiDirectDevice, WiFiDirectDeviceSelectorType, WiFiDirectError,
    WiFiDirectInformationElement, WiFiDirectPairingProcedure,
};
use windows::Foundation::TypedEventHandler;
use windows::Storage::Streams::{DataReader, DataWriter, IBuffer};
use windows::core::{HSTRING, IInspectable, RuntimeType};
use windows_collections::IIterable;
use windows_future::IAsyncOperation;

use super::TransportError;
use super::p2p::VendorElement;
pub use super::p2p::{DiscoveredPeer, LinkAddresses, LocalRole, PairingMode, PeerEvent};
use crate::ie::DeviceRole;

/// The property a device watcher has to ask for to be given a peer's
/// information elements.
const ELEMENTS_PROPERTY: &str = "System.Devices.WiFiDirect.InformationElements";
/// How long a sink's user gets to accept the connection on its screen.
const JOIN_TIMEOUT: Duration = Duration::from_secs(60);
/// How long Windows gets to describe a peer it already listed.
const LOOKUP_TIMEOUT: Duration = Duration::from_secs(10);
/// Whether this end wants to own the group, from 0 to 15. A source
/// leaves it open, the way the Linux backend does.
const SOURCE_OWNER_INTENT: i16 = 7;
/// A sink asks to own it, short of insisting: two ends that both
/// insist never agree.
const SINK_OWNER_INTENT: i16 = 14;

/// Why the Wi-Fi Direct backend could not do what it was asked.
#[derive(Debug, Error)]
pub enum WindowsP2pError {
    #[error("{operation}: {source}")]
    WinRt {
        operation: &'static str,
        #[source]
        source: windows::core::Error,
    },
    #[error("{operation}: nothing happened within {after:?}")]
    Timeout {
        operation: &'static str,
        after: Duration,
    },
    /// Carries the `DevicePairingResultStatus` Windows reported.
    #[error("pairing ended without the devices paired (status {status})")]
    NotPaired { status: i32 },
    #[error("the connection has no IPv4 address on both ends")]
    NoAddresses,
}

/// Names the step a WinRT call failed in.
trait During<T> {
    fn during(self, operation: &'static str) -> Result<T, WindowsP2pError>;
}

impl<T> During<T> for windows::core::Result<T> {
    fn during(self, operation: &'static str) -> Result<T, WindowsP2pError> {
        self.map_err(|source| WindowsP2pError::WinRt { operation, source })
    }
}

/// A WinRT operation that is cancelled unless it is seen through.
/// Dropping the future that waits for one leaves it running: a pairing
/// nobody waits for would keep the prompt on the peer's screen.
struct Pending<T: RuntimeType + 'static>(Option<IAsyncOperation<T>>);

impl<T: RuntimeType + 'static> Pending<T> {
    /// Waits for an operation that just started, `limit` at most.
    async fn within(
        limit: Duration,
        operation: &'static str,
        started: windows::core::Result<IAsyncOperation<T>>,
    ) -> Result<T, WindowsP2pError> {
        let running = started.during(operation)?;
        let mut pending = Self(Some(running.clone()));
        let done = tokio::time::timeout(limit, running.into_future())
            .await
            .map_err(|_| WindowsP2pError::Timeout {
                operation,
                after: limit,
            })?;
        pending.0 = None;
        done.during(operation)
    }
}

impl<T: RuntimeType + 'static> Drop for Pending<T> {
    fn drop(&mut self) {
        if let Some(operation) = self.0.take()
            && let Err(error) = operation.Cancel()
        {
            tracing::debug!(%error, "wifi direct: operation not cancelled");
        }
    }
}

/// Runs an event handler's body. WinRT drops what a handler returns,
/// so a failure is logged here or nowhere.
fn handled(event: &'static str, body: impl FnOnce() -> windows::core::Result<()>) {
    if let Err(error) = body() {
        tracing::debug!(%error, event, "wifi direct: event handler failed");
    }
}

fn buffer_of(bytes: &[u8]) -> windows::core::Result<IBuffer> {
    let writer = DataWriter::new()?;
    writer.WriteBytes(bytes)?;
    writer.DetachBuffer()
}

fn bytes_of(buffer: &IBuffer) -> windows::core::Result<Vec<u8>> {
    let mut bytes = vec![0u8; usize::try_from(buffer.Length()?).unwrap_or(0)];
    if !bytes.is_empty() {
        DataReader::FromBuffer(buffer)?.ReadBytes(&mut bytes)?;
    }
    Ok(bytes)
}

/// The configuration method a pairing offers, named from this end:
/// `DisplayPin` shows a PIN here. Only the configured one is offered: a
/// push button next to a PIN would let a peer pair without knowing it.
const fn configuration_methods(pairing: &PairingMode) -> &'static [WiFiDirectConfigurationMethod] {
    match pairing {
        PairingMode::PushButton => &[WiFiDirectConfigurationMethod::PushButton],
        PairingMode::DisplayPin(_) => &[WiFiDirectConfigurationMethod::DisplayPin],
        PairingMode::EnterPin(_) => &[WiFiDirectConfigurationMethod::ProvidePin],
    }
}

fn connection_parameters(
    pairing: &PairingMode,
    owner_intent: i16,
) -> windows::core::Result<WiFiDirectConnectionParameters> {
    let parameters = WiFiDirectConnectionParameters::new()?;
    parameters.SetGroupOwnerIntent(owner_intent)?;
    let methods = parameters.PreferenceOrderedConfigurationMethods()?;
    methods.Clear()?;
    for method in configuration_methods(pairing) {
        methods.Append(*method)?;
    }
    parameters.SetPreferredPairingProcedure(WiFiDirectPairingProcedure::GroupOwnerNegotiation)?;
    Ok(parameters)
}

/// Reads a peer off what Windows knows about it. The elements are
/// there when the device came from a watcher that asked for
/// [`ELEMENTS_PROPERTY`], and missing otherwise.
fn peer_of(info: &DeviceInformation) -> windows::core::Result<DiscoveredPeer> {
    let id = info.Id()?.to_string();
    let mut elements = Vec::new();
    if let Ok(found) = WiFiDirectInformationElement::CreateFromDeviceInformation(info) {
        for element in &found {
            elements.push(VendorElement {
                oui: bytes_of(&element.Oui()?)?,
                oui_type: element.OuiType()?,
                value: bytes_of(&element.Value()?)?,
            });
        }
    }
    Ok(DiscoveredPeer {
        address: DiscoveredPeer::address_in(&id),
        id,
        name: info.Name()?.to_string(),
        wfd: VendorElement::wfd(&elements),
    })
}

/// The advertisement that carries this host's WFD element, on the air
/// until dropped.
#[derive(Debug)]
struct Publisher {
    inner: WiFiDirectAdvertisementPublisher,
    status_changed: i64,
}

impl Publisher {
    fn start(role: DeviceRole, sink: Option<&PairingMode>) -> Result<Self, WindowsP2pError> {
        let inner = WiFiDirectAdvertisementPublisher::new().during("creating the publisher")?;
        Self::describe(&inner, role, sink).during("describing this device")?;
        let status_changed = inner
            .StatusChanged(&TypedEventHandler::<
                WiFiDirectAdvertisementPublisher,
                WiFiDirectAdvertisementPublisherStatusChangedEventArgs,
            >::new(|_, args| {
                handled("publisher status", || {
                    let args = args.ok()?;
                    let status = args.Status()?;
                    if status == WiFiDirectAdvertisementPublisherStatus::Aborted {
                        let reason = match args.Error()? {
                            WiFiDirectError::RadioNotAvailable => {
                                "the Wi-Fi radio is not available"
                            }
                            WiFiDirectError::ResourceInUse => {
                                "the radio is in use by something else"
                            }
                            _ => "no reason given",
                        };
                        tracing::warn!(
                            reason,
                            "wifi direct: Windows stopped advertising this device"
                        );
                    } else {
                        tracing::debug!(status = status.0, "wifi direct: publisher status");
                    }
                    Ok(())
                });
                Ok(())
            }))
            .during("watching the publisher")?;
        let publisher = Self {
            inner,
            status_changed,
        };
        publisher.inner.Start().during("starting the publisher")?;
        Ok(publisher)
    }

    fn describe(
        publisher: &WiFiDirectAdvertisementPublisher,
        role: DeviceRole,
        sink: Option<&PairingMode>,
    ) -> windows::core::Result<()> {
        let advertisement = publisher.Advertisement()?;
        let wfd = VendorElement::advertising(role);
        let element = WiFiDirectInformationElement::new()?;
        element.SetOui(&buffer_of(&wfd.oui)?)?;
        element.SetOuiType(wfd.oui_type)?;
        element.SetValue(&buffer_of(&wfd.value)?)?;
        advertisement.InformationElements()?.Append(&element)?;
        // A source looks for sinks and nobody has to find it. A sink
        // has to answer the sources that scan for it.
        let discoverability = if sink.is_some() {
            WiFiDirectAdvertisementListenStateDiscoverability::Normal
        } else {
            WiFiDirectAdvertisementListenStateDiscoverability::None
        };
        advertisement.SetListenStateDiscoverability(discoverability)?;
        // A group of its own would be up before any peer asked for one.
        advertisement.SetIsAutonomousGroupOwnerEnabled(false)?;
        if let Some(pairing) = sink {
            let methods = advertisement.SupportedConfigurationMethods()?;
            methods.Clear()?;
            for method in configuration_methods(pairing) {
                methods.Append(*method)?;
            }
        }
        Ok(())
    }
}

impl Drop for Publisher {
    fn drop(&mut self) {
        if let Err(error) = self.inner.RemoveStatusChanged(self.status_changed) {
            tracing::debug!(%error, "wifi direct: publisher handler not removed");
        }
        // Fails on a publisher Windows aborted, which is stopped already.
        if let Err(error) = self.inner.Stop() {
            tracing::debug!(%error, "wifi direct: publisher not stopped");
        }
    }
}

/// What this process is on the radio: the clients alive right now and
/// the one advertisement that speaks for all of them.
#[derive(Debug)]
struct Presence {
    sources: usize,
    sinks: usize,
    /// How the sink here pairs, which the advertisement announces.
    pairing: PairingMode,
    /// What the publisher on the air was started with.
    published: Option<(DeviceRole, Option<PairingMode>)>,
    publisher: Option<Publisher>,
}

static PRESENCE: Mutex<Presence> = Mutex::new(Presence {
    sources: 0,
    sinks: 0,
    pairing: PairingMode::PushButton,
    published: None,
    publisher: None,
});

impl Presence {
    fn lock() -> MutexGuard<'static, Self> {
        // Counters stay meaningful whatever a panicking holder did.
        PRESENCE.lock().unwrap_or_else(PoisonError::into_inner)
    }

    fn count(&mut self, role: LocalRole) -> &mut usize {
        match role {
            LocalRole::Source => &mut self.sources,
            LocalRole::Sink => &mut self.sinks,
        }
    }

    /// Puts on the air what the clients now are, and leaves a publisher
    /// that already says so alone: restarting it takes a listening sink
    /// off the air for a moment.
    fn publish(&mut self) -> Result<(), WindowsP2pError> {
        let wanted = LocalRole::advertised(self.sources, self.sinks)
            .map(|role| (role, (self.sinks > 0).then(|| self.pairing.clone())));
        if wanted == self.published && self.publisher.is_some() == wanted.is_some() {
            return Ok(());
        }
        // The old one goes first: two publishers would both answer.
        self.publisher = None;
        self.published = None;
        if let Some((role, sink)) = wanted {
            self.publisher = Some(Publisher::start(role, sink.as_ref())?);
            tracing::info!(?role, "wifi direct: advertising this device");
            self.published = Some((role, sink));
        }
        Ok(())
    }
}

/// One client's share of [`Presence`], given back when dropped.
#[derive(Debug)]
struct Membership {
    role: LocalRole,
}

impl Membership {
    fn enter(role: LocalRole) -> Result<Self, WindowsP2pError> {
        let mut presence = Presence::lock();
        *presence.count(role) += 1;
        // From here on dropping it takes the count back.
        let membership = Self { role };
        match presence.publish() {
            Ok(()) => Ok(membership),
            Err(error) => {
                // The drop below locks again.
                drop(presence);
                Err(error)
            }
        }
    }
}

impl Drop for Membership {
    fn drop(&mut self) {
        let mut presence = Presence::lock();
        let count = presence.count(self.role);
        *count = count.saturating_sub(1);
        if let Err(error) = presence.publish() {
            tracing::debug!(%error, "wifi direct: advertisement not updated");
        }
    }
}

/// A running search for peers. Stops when dropped.
struct Watch {
    watcher: DeviceWatcher,
    added: i64,
    updated: i64,
    removed: i64,
    completed: i64,
    stopped: i64,
}

impl Watch {
    fn start(events: mpsc::UnboundedSender<PeerEvent>) -> windows::core::Result<Self> {
        let selector = WiFiDirectDevice::GetDeviceSelector2(
            WiFiDirectDeviceSelectorType::AssociationEndpoint,
        )?;
        let properties = IIterable::<HSTRING>::from(vec![HSTRING::from(ELEMENTS_PROPERTY)]);
        let watcher = DeviceInformation::CreateWatcherWithKindAqsFilterAndAdditionalProperties(
            &selector,
            &properties,
            DeviceInformationKind::AssociationEndpoint,
        )?;
        // An update carries what changed only, and is applied to the
        // device it is about before that can be read again.
        let known: Arc<Mutex<HashMap<String, DeviceInformation>>> = Arc::default();

        let added = watcher.Added(&TypedEventHandler::<DeviceWatcher, DeviceInformation>::new(
            {
                let known = Arc::clone(&known);
                let events = events.clone();
                move |_, info| {
                    handled("peer added", || {
                        let info = info.ok()?;
                        let peer = peer_of(info)?;
                        known
                            .lock()
                            .unwrap_or_else(PoisonError::into_inner)
                            .insert(peer.id.clone(), info.clone());
                        if peer.is_miracast() {
                            let _ = events.send(PeerEvent::Found(peer));
                        }
                        Ok(())
                    });
                    Ok(())
                }
            },
        ))?;
        let updated = watcher.Updated(&TypedEventHandler::<
            DeviceWatcher,
            DeviceInformationUpdate,
        >::new({
            let known = Arc::clone(&known);
            let events = events.clone();
            move |_, update| {
                handled("peer updated", || {
                    let update = update.ok()?;
                    let id = update.Id()?.to_string();
                    let known = known.lock().unwrap_or_else(PoisonError::into_inner);
                    let Some(info) = known.get(&id) else {
                        return Ok(());
                    };
                    info.Update(update)?;
                    let peer = peer_of(info)?;
                    // A peer's elements can arrive after the peer.
                    if peer.is_miracast() {
                        let _ = events.send(PeerEvent::Found(peer));
                    }
                    Ok(())
                });
                Ok(())
            }
        }))?;
        let removed = watcher.Removed(&TypedEventHandler::<
            DeviceWatcher,
            DeviceInformationUpdate,
        >::new({
            let known = Arc::clone(&known);
            move |_, update| {
                handled("peer removed", || {
                    let id = update.ok()?.Id()?.to_string();
                    known
                        .lock()
                        .unwrap_or_else(PoisonError::into_inner)
                        .remove(&id);
                    let _ = events.send(PeerEvent::Lost(id));
                    Ok(())
                });
                Ok(())
            }
        }))?;
        let completed = watcher.EnumerationCompleted(&TypedEventHandler::<
            DeviceWatcher,
            IInspectable,
        >::new(|_, _| {
            tracing::debug!("wifi direct: known peers listed, watching for more");
            Ok(())
        }))?;
        let stopped = watcher.Stopped(&TypedEventHandler::<DeviceWatcher, IInspectable>::new(
            |_, _| {
                tracing::debug!("wifi direct: peer search stopped");
                Ok(())
            },
        ))?;
        let watch = Self {
            watcher,
            added,
            updated,
            removed,
            completed,
            stopped,
        };
        watch.watcher.Start()?;
        Ok(watch)
    }
}

impl Drop for Watch {
    fn drop(&mut self) {
        let detached = [
            self.watcher.RemoveAdded(self.added),
            self.watcher.RemoveUpdated(self.updated),
            self.watcher.RemoveRemoved(self.removed),
            self.watcher.RemoveEnumerationCompleted(self.completed),
            self.watcher.RemoveStopped(self.stopped),
            // Fails on a watcher that never got to run.
            self.watcher.Stop(),
        ];
        for error in detached.into_iter().filter_map(Result::err) {
            tracing::debug!(%error, "wifi direct: peer search not torn down cleanly");
        }
    }
}

/// One pairing with a peer Windows has not paired with yet.
struct Pairing<'a> {
    mode: &'a PairingMode,
    /// Where the PIN to show the peer's user goes; a source has nobody
    /// to show one to and logs it.
    pins: Option<&'a mpsc::Sender<GroupEvent>>,
}

impl Pairing<'_> {
    /// Pairs unless Windows remembers the peer.
    async fn run(
        &self,
        info: &DeviceInformation,
        parameters: &WiFiDirectConnectionParameters,
    ) -> Result<(), WindowsP2pError> {
        let (shown, _) = watch::channel(false);
        let Some((asked, started)) = self
            .begin(info, parameters, &shown)
            .during("starting to pair")?
        else {
            return Ok(());
        };
        let paired = Pending::within(JOIN_TIMEOUT, "pairing", Ok(started)).await;
        drop(asked);
        if *shown.borrow()
            && let Some(pins) = self.pins
        {
            // Over either way, and the PIN with it.
            let _ = pins.send(GroupEvent::Pin(None)).await;
        }
        let status = paired?.Status().during("reading the pairing result")?;
        if status == DevicePairingResultStatus::Paired
            || status == DevicePairingResultStatus::AlreadyPaired
        {
            Ok(())
        } else {
            Err(WindowsP2pError::NotPaired { status: status.0 })
        }
    }

    /// Starts the pairing and the handler that answers what Windows
    /// asks during it. `None` when the peer is paired already.
    fn begin(
        &self,
        info: &DeviceInformation,
        parameters: &WiFiDirectConnectionParameters,
        shown: &watch::Sender<bool>,
    ) -> windows::core::Result<Option<(Asked, IAsyncOperation<DevicePairingResult>)>> {
        let state = info.Pairing()?;
        if state.IsPaired()? {
            return Ok(None);
        }
        let custom = state.Custom()?;
        let entered = match self.mode {
            PairingMode::EnterPin(pin) => Some(HSTRING::from(pin.as_str())),
            PairingMode::PushButton | PairingMode::DisplayPin(_) => None,
        };
        let shows_pin = matches!(self.mode, PairingMode::DisplayPin(_));
        let push_button = matches!(self.mode, PairingMode::PushButton);
        let pins = self.pins.cloned();
        let shown = shown.clone();
        let token = custom.PairingRequested(&TypedEventHandler::<
            DeviceInformationCustomPairing,
            DevicePairingRequestedEventArgs,
        >::new(move |_, args| {
            handled("pairing requested", || {
                let args = args.ok()?;
                let kind = args.PairingKind()?;
                if kind == DevicePairingKinds::DisplayPin && shows_pin {
                    // Windows makes this PIN up; the one configured is
                    // not used.
                    let pin = args.Pin()?.to_string();
                    tracing::info!(%pin, "wifi direct: PIN to type on the other device");
                    shown.send_replace(true);
                    if let Some(pins) = &pins {
                        let _ = pins.try_send(GroupEvent::Pin(Some(pin)));
                    }
                    args.Accept()
                } else if kind == DevicePairingKinds::ProvidePin {
                    match &entered {
                        Some(pin) => args.AcceptWithPin(pin),
                        None => {
                            // Left unanswered the pairing fails, which
                            // is what a PIN nobody knows comes to.
                            tracing::warn!("wifi direct: the peer wants its PIN typed here and none is configured");
                            Ok(())
                        }
                    }
                } else if kind == DevicePairingKinds::ConfirmOnly && push_button {
                    args.Accept()
                } else {
                    // Left unanswered the pairing fails: the peer asked
                    // for a weaker pairing than the one configured.
                    tracing::warn!(
                        kind = kind.0,
                        "wifi direct: the peer asked for a pairing that is not the configured one, refused"
                    );
                    Ok(())
                }
            });
            Ok(())
        }))?;
        let asked = Asked { custom, token };
        let mut kinds = DevicePairingKinds::None;
        for method in configuration_methods(self.mode) {
            kinds |= WiFiDirectConnectionParameters::GetDevicePairingKinds(*method)?;
        }
        let started = asked.custom.PairWithProtectionLevelAndSettingsAsync(
            kinds,
            DevicePairingProtectionLevel::Default,
            parameters,
        )?;
        Ok(Some((asked, started)))
    }
}

/// The handler answering a pairing's questions, removed when dropped.
struct Asked {
    custom: DeviceInformationCustomPairing,
    token: i64,
}

impl Drop for Asked {
    fn drop(&mut self) {
        if let Err(error) = self.custom.RemovePairingRequested(self.token) {
            tracing::debug!(%error, "wifi direct: pairing handler not removed");
        }
    }
}

/// A Wi-Fi Direct connection and the IP link Windows put on it.
/// Dropping it disconnects.
#[derive(Debug)]
pub struct P2pLink {
    device: WiFiDirectDevice,
    addresses: LinkAddresses,
    status_changed: i64,
    up: watch::Receiver<bool>,
}

impl P2pLink {
    fn over(device: WiFiDirectDevice) -> Result<Self, WindowsP2pError> {
        let names = Self::host_names(&device).during("reading the connection's addresses")?;
        let addresses =
            LinkAddresses::from_host_names(names).ok_or(WindowsP2pError::NoAddresses)?;
        let (went, up) = watch::channel(true);
        let status_changed = device
            .ConnectionStatusChanged(&TypedEventHandler::<WiFiDirectDevice, IInspectable>::new(
                move |device, _| {
                    handled("connection status", || {
                        if device.ok()?.ConnectionStatus()?
                            == WiFiDirectConnectionStatus::Disconnected
                        {
                            went.send_replace(false);
                        }
                        Ok(())
                    });
                    Ok(())
                },
            ))
            .during("watching the connection")?;
        tracing::info!(local = %addresses.local, peer = %addresses.peer, "wifi direct: connected");
        Ok(Self {
            device,
            addresses,
            status_changed,
            up,
        })
    }

    fn host_names(device: &WiFiDirectDevice) -> windows::core::Result<Vec<(String, String)>> {
        let mut names = Vec::new();
        for pair in &device.GetConnectionEndpointPairs()? {
            names.push((
                pair.LocalHostName()?.RawName()?.to_string(),
                pair.RemoteHostName()?.RawName()?.to_string(),
            ));
        }
        Ok(names)
    }

    /// This host's address on the link, and the peer's.
    #[must_use]
    pub const fn addresses(&self) -> LinkAddresses {
        self.addresses
    }

    /// Whether Windows still reports the peer connected.
    #[must_use]
    pub fn is_up(&self) -> bool {
        *self.up.borrow()
    }

    /// Returns once the peer has disconnected.
    pub async fn down(&mut self) {
        // The sender lives in the handler, as long as this does.
        let _ = self.up.wait_for(|up| !up).await;
    }
}

impl Drop for P2pLink {
    fn drop(&mut self) {
        if let Err(error) = self
            .device
            .RemoveConnectionStatusChanged(self.status_changed)
        {
            tracing::debug!(%error, "wifi direct: connection handler not removed");
        }
        if let Err(error) = self.device.Close() {
            tracing::debug!(%error, "wifi direct: connection not closed");
        }
    }
}

/// What a listening sink reports.
#[derive(Debug, Clone)]
pub enum GroupEvent {
    /// A source connected. The sink keeps the connection; the listener
    /// holds it until [`WindowsP2pClient::hang_up`] or the source going.
    Started {
        addresses: LinkAddresses,
        /// The RTSP port the source said it listens on.
        source_port: u16,
    },
    /// The connection is gone and the sink is listening again.
    Finished,
    /// The PIN the source's user has to type, `None` once pairing is
    /// over either way.
    Pin(Option<String>),
}

/// The connection requests of sources, taken while this lives.
struct Listener {
    inner: WiFiDirectConnectionListener,
    requested: i64,
}

impl Listener {
    fn start(
        requests: mpsc::UnboundedSender<WiFiDirectConnectionRequest>,
    ) -> windows::core::Result<Self> {
        let inner = WiFiDirectConnectionListener::new()?;
        let requested = inner.ConnectionRequested(&TypedEventHandler::<
            WiFiDirectConnectionListener,
            WiFiDirectConnectionRequestedEventArgs,
        >::new(move |_, args| {
            handled("connection requested", || {
                let _ = requests.send(args.ok()?.GetConnectionRequest()?);
                Ok(())
            });
            Ok(())
        }))?;
        Ok(Self { inner, requested })
    }
}

impl Drop for Listener {
    fn drop(&mut self) {
        if let Err(error) = self.inner.RemoveConnectionRequested(self.requested) {
            tracing::debug!(%error, "wifi direct: listener handler not removed");
        }
    }
}

/// A sink waiting for sources, one connection at a time.
struct Sink {
    pairing: PairingMode,
    events: mpsc::Sender<GroupEvent>,
    hang_up: Arc<Notify>,
    connected: Option<P2pLink>,
}

impl Sink {
    async fn run(
        mut self,
        _listener: Listener,
        mut requests: mpsc::UnboundedReceiver<WiFiDirectConnectionRequest>,
        _membership: Arc<Membership>,
    ) {
        loop {
            tokio::select! {
                Some(request) = requests.recv() => {
                    self.answer(&request).await;
                    // Windows keeps the request's resources until then.
                    if let Err(error) = request.Close() {
                        tracing::debug!(%error, "sink: connection request not closed");
                    }
                }
                () = async {
                    match &mut self.connected {
                        Some(link) => link.down().await,
                        None => std::future::pending().await,
                    }
                } => {
                    tracing::info!("sink: the source disconnected");
                    self.finish().await;
                }
                () = self.hang_up.notified() => self.finish().await,
                () = self.events.closed() => break,
            }
        }
    }

    async fn finish(&mut self) {
        if self.connected.take().is_some() {
            let _ = self.events.send(GroupEvent::Finished).await;
        }
    }

    async fn answer(&mut self, request: &WiFiDirectConnectionRequest) {
        if self.connected.is_some() {
            tracing::info!("sink: a source asked to connect while another is connected, ignored");
            return;
        }
        match self.accept(request).await {
            Ok((link, source_port)) => {
                let started = GroupEvent::Started {
                    addresses: link.addresses(),
                    source_port,
                };
                self.connected = Some(link);
                let _ = self.events.send(started).await;
            }
            Err(error) => tracing::warn!(%error, "sink: the source did not get connected"),
        }
    }

    async fn accept(
        &self,
        request: &WiFiDirectConnectionRequest,
    ) -> Result<(P2pLink, u16), WindowsP2pError> {
        let info = request
            .DeviceInformation()
            .during("reading the connection request")?;
        let source = peer_of(&info).during("reading the source")?;
        tracing::info!(name = %source.name, id = %source.id, "sink: a source asks to connect");
        let parameters = connection_parameters(&self.pairing, SINK_OWNER_INTENT)
            .during("preparing the connection")?;
        Pairing {
            mode: &self.pairing,
            pins: Some(&self.events),
        }
        .run(&info, &parameters)
        .await?;
        let connecting = info
            .Id()
            .and_then(|id| WiFiDirectDevice::FromIdAsync2(&id, &parameters));
        let device = Pending::within(JOIN_TIMEOUT, "accepting the source", connecting).await?;
        Ok((P2pLink::over(device)?, source.control_port()))
    }
}

/// A client of the Wi-Fi Direct radio. The host is advertised as a
/// Miracast device of its role for as long as it, or what it started,
/// lives.
#[derive(Debug)]
pub struct WindowsP2pClient {
    membership: Arc<Membership>,
    hang_up: Arc<Notify>,
}

impl WindowsP2pClient {
    /// Joins the radio as `role`.
    ///
    /// # Errors
    ///
    /// When Windows refuses to advertise this device.
    pub fn connect(role: LocalRole) -> Result<Self, TransportError> {
        Ok(Self {
            membership: Arc::new(Membership::enter(role)?),
            hang_up: Arc::default(),
        })
    }

    /// Searches for peers until the receiver is dropped. Needs a tokio
    /// runtime to forward what it finds.
    ///
    /// # Errors
    ///
    /// When Windows refuses to start the search.
    pub fn start_discovery(&self) -> Result<mpsc::Receiver<PeerEvent>, TransportError> {
        // Handlers run on threads of Windows' own and must not wait.
        let (found, mut raw) = mpsc::unbounded_channel();
        let watch = Watch::start(found).during("starting the peer search")?;
        let (events, peers) = mpsc::channel(32);
        let membership = Arc::clone(&self.membership);
        tokio::spawn(async move {
            let _membership = membership;
            let _watch = watch;
            loop {
                tokio::select! {
                    Some(event) = raw.recv() => {
                        if events.send(event).await.is_err() {
                            break;
                        }
                    }
                    () = events.closed() => break,
                }
            }
        });
        Ok(peers)
    }

    /// Connects to the peer Windows lists under `id`, pairing first
    /// when the two never did. The sink's user usually has to accept on
    /// its screen.
    ///
    /// # Errors
    ///
    /// When the peer is gone, declines, or nothing happens within the
    /// time a user gets to accept; when the connection comes up
    /// without IPv4 addresses.
    pub async fn connect_peer(
        &self,
        id: &str,
        pairing: &PairingMode,
    ) -> Result<P2pLink, TransportError> {
        let id = HSTRING::from(id);
        let parameters = connection_parameters(pairing, SOURCE_OWNER_INTENT)
            .during("preparing the connection")?;
        let lookup = Self::look_up(&id);
        let info = Pending::within(LOOKUP_TIMEOUT, "looking the peer up", lookup).await?;
        Pairing {
            mode: pairing,
            pins: None,
        }
        .run(&info, &parameters)
        .await?;
        let connecting = WiFiDirectDevice::FromIdAsync2(&id, &parameters);
        let device = Pending::within(JOIN_TIMEOUT, "connecting to the peer", connecting).await?;
        Ok(P2pLink::over(device)?)
    }

    fn look_up(id: &HSTRING) -> windows::core::Result<IAsyncOperation<DeviceInformation>> {
        let properties = IIterable::<HSTRING>::from(vec![HSTRING::from(ELEMENTS_PROPERTY)]);
        DeviceInformation::CreateFromIdAsyncWithKindAndAdditionalProperties(
            id,
            &properties,
            DeviceInformationKind::AssociationEndpoint,
        )
    }

    /// Accepts the sources that ask to connect, one at a time, until
    /// the receiver is dropped. Peers see this computer's own name:
    /// Windows offers no way to advertise `device_name` instead.
    ///
    /// # Errors
    ///
    /// When Windows refuses to listen for connection requests.
    pub fn listen_as_sink(
        &self,
        device_name: &str,
        pairing: &PairingMode,
    ) -> Result<mpsc::Receiver<GroupEvent>, TransportError> {
        {
            let mut presence = Presence::lock();
            presence.pairing = pairing.clone();
            presence.publish()?;
        }
        let (asked, requests) = mpsc::unbounded_channel();
        let listener = Listener::start(asked).during("listening for sources")?;
        tracing::info!(
            name = %device_name,
            "sink: listening over Wi-Fi Direct, under this computer's name"
        );
        let (events, groups) = mpsc::channel(4);
        let sink = Sink {
            pairing: pairing.clone(),
            events,
            hang_up: Arc::clone(&self.hang_up),
            connected: None,
        };
        tokio::spawn(sink.run(listener, requests, Arc::clone(&self.membership)));
        Ok(groups)
    }

    /// Disconnects the source the sink started by
    /// [`Self::listen_as_sink`] is connected to.
    pub fn hang_up(&self) {
        self.hang_up.notify_one();
    }
}
