//! Wi-Fi Direct through `wpa_supplicant` on D-Bus.
//!
//! Drives the `fi.w1.wpa_supplicant1` system-bus service: publishes
//! the WFD subelements that make peers list this host as a Miracast
//! device, finds the peers that are sinks, and forms the group either
//! side asks for. What comes out is a group interface without
//! addresses; [`super::dhcp::GroupLink`] takes it from there.
//!
//! The supplicant has one P2P device per radio, so every client in
//! the process shares it. `Radio` keeps what they each need from it
//! consistent.

use std::collections::HashMap;
use std::sync::{Arc, Mutex, MutexGuard, PoisonError, Weak};
use std::time::Duration;

use futures_util::StreamExt;
use tokio::sync::mpsc;
use tokio::time::Instant;
use zbus::proxy::SignalStream;
use zbus::zvariant::{ObjectPath, OwnedObjectPath, OwnedValue, Value};
use zbus::{Connection, Proxy};

use super::TransportError;
use super::mice::WFD_RTSP_PORT;
pub use super::p2p::{DiscoveredPeer, LocalRole, PairingMode, PeerEvent};
use crate::ie::{DeviceInformation, DeviceRole, WfdIe};

const SUPPLICANT_BUS: &str = "fi.w1.wpa_supplicant1";
const SUPPLICANT_ROOT_PATH: &str = "/fi/w1/wpa_supplicant1";
const ROOT_IFACE: &str = "fi.w1.wpa_supplicant1";
const INTERFACE_IFACE: &str = "fi.w1.wpa_supplicant1.Interface";
const P2P_IFACE: &str = "fi.w1.wpa_supplicant1.Interface.P2PDevice";
const WPS_IFACE: &str = "fi.w1.wpa_supplicant1.Interface.WPS";
const PEER_IFACE: &str = "fi.w1.wpa_supplicant1.Peer";
const BSS_IFACE: &str = "fi.w1.wpa_supplicant1.BSS";
const NETWORK_MANAGER_BUS: &str = "org.freedesktop.NetworkManager";
const NETWORK_MANAGER_PATH: &str = "/org/freedesktop/NetworkManager";
const NETWORK_MANAGER_DEVICE_IFACE: &str = "org.freedesktop.NetworkManager.Device";

/// How long a sink's user gets to accept the connection on its screen.
const JOIN_TIMEOUT: Duration = Duration::from_secs(60);
/// How long a source gets to finish a negotiation it started.
const NEGOTIATION_TIMEOUT: Duration = Duration::from_secs(15);
/// How long an invitation waits for the negotiation request that
/// usually follows it.
const INVITATION_GRACE: Duration = Duration::from_secs(3);
/// The 2.4 GHz social channel the sink listens on, and its operating
/// class.
const SOCIAL_CHANNEL: u32 = 6;
const SOCIAL_REG_CLASS: u32 = 81;
const SOCIAL_FREQ_MHZ: i32 = 2437;
/// WPS methods the sink offers: push button first, the one a phone can
/// finish without its user typing anything.
const SINK_CONFIG_METHODS: &str = "virtual_push_button virtual_display keypad";
/// The supplicant drops out of listen and find on its own (a `Connect`
/// clears both, and its reported state is not reliable), so both are
/// asked for again this often.
const REARM_EVERY: Duration = Duration::from_secs(20);
/// With a sink here a source searches in bursts this far apart: a
/// search leaves the listen channel two thirds of the time, and a
/// phone gives its user's tap about 30 s to become a picture, most of
/// which went on reaching a sink that was away scanning.
const SEARCH_EVERY: Duration = Duration::from_secs(30);
/// How long one such burst searches.
const SEARCH_BURST: Duration = Duration::from_secs(5);
/// How long past its end a burst may go unreported before the radio
/// is parked again anyway.
const SEARCH_BURST_SLACK: Duration = Duration::from_secs(2);
/// Phones repeat a provision discovery request and the supplicant
/// makes a new PIN for each; the phone expects the last one.
const PIN_SETTLE: Duration = Duration::from_millis(800);
/// How long the `GroupStarted` signal gets to follow a new group
/// interface before the interface alone is taken as the group.
const GROUP_SIGNAL_GRACE: Duration = Duration::from_secs(2);

/// What this process is doing on the radio. The supplicant holds one
/// WFD IE and one P2P state machine for all of it, so the IE has to
/// describe every client and nobody may restart the search while
/// another is forming a group.
#[derive(Debug)]
struct Radio {
    sources: usize,
    sinks: usize,
    /// Groups a source here is forming or has formed.
    outgoing: usize,
    /// A source out there is forming, or has formed, a group with the
    /// sink here.
    incoming: bool,
    /// When the last search burst began.
    searched_at: Option<Instant>,
    /// A burst was started and its end not seen yet.
    bursting: bool,
    /// What the clients do with the Wi-Fi network the radio is on.
    station: StationLink,
}

/// What the radio does between groups.
#[derive(Debug, Clone, Copy)]
enum Search {
    /// Sits on the listen channel.
    Parked,
    /// Searches until told otherwise.
    Unending,
    /// Searches for [`SEARCH_BURST`].
    Burst,
    /// A burst is under way and is left alone.
    Running,
}

static RADIO: Mutex<Radio> = Mutex::new(Radio {
    sources: 0,
    sinks: 0,
    outgoing: 0,
    incoming: false,
    searched_at: None,
    bursting: false,
    station: StationLink::Keep,
});

impl Radio {
    fn lock() -> MutexGuard<'static, Self> {
        // Counters stay meaningful whatever a panicking holder did.
        RADIO.lock().unwrap_or_else(PoisonError::into_inner)
    }

    /// The role to advertise: everything a client here is.
    const fn role(&self) -> Option<DeviceRole> {
        LocalRole::advertised(self.sources, self.sinks)
    }

    const fn busy(&self) -> bool {
        self.outgoing > 0 || self.incoming
    }

    /// Picks what to do now. A source alone searches without end; a
    /// sink alone stays parked; together the sink's listening comes
    /// first.
    fn next_search(&mut self, now: Instant) -> Search {
        match (self.sources, self.sinks) {
            (0, _) => Search::Parked,
            (_, 0) => Search::Unending,
            _ => match self.searched_at {
                Some(at) if self.bursting && now < at + SEARCH_BURST + SEARCH_BURST_SLACK => {
                    Search::Running
                }
                Some(at) if now < at + SEARCH_EVERY => {
                    self.bursting = false;
                    Search::Parked
                }
                _ => {
                    self.searched_at = Some(now);
                    self.bursting = true;
                    Search::Burst
                }
            },
        }
    }

    /// Whether a search that just stopped was a burst of ours, which
    /// leaves the radio idle until it is armed again.
    fn burst_over() -> bool {
        std::mem::take(&mut Self::lock().bursting)
    }

    /// Whether the interface is on its way into a network. Rejoining a
    /// stored group raises no signal before the group is up, and it is
    /// cancelled like a negotiation.
    async fn joining(conn: &Connection, p2p: &Proxy<'_>) -> bool {
        let Ok(interface) =
            Proxy::new(conn, SUPPLICANT_BUS, p2p.path().clone(), INTERFACE_IFACE).await
        else {
            return false;
        };
        interface
            .get_property::<String>("State")
            .await
            .is_ok_and(|state| {
                matches!(
                    state.as_str(),
                    "scanning"
                        | "authenticating"
                        | "associating"
                        | "associated"
                        | "4way_handshake"
                        | "group_handshake"
                )
            })
    }

    /// Makes the radio visible to peers, and searching for them when a
    /// source here wants a list. Does nothing while a group is forming
    /// or up: `Find` and `Listen` both cancel a negotiation.
    async fn arm(conn: &Connection, p2p: &Proxy<'_>) -> Result<(), TransportError> {
        let (role, search) = {
            let mut radio = Self::lock();
            if radio.busy() {
                return Ok(());
            }
            (radio.role(), radio.next_search(Instant::now()))
        };
        if Self::joining(conn, p2p).await {
            return Ok(());
        }
        if let Some(role) = role {
            // Bare subelements: the supplicant wraps them in the
            // vendor IE itself. It can drop them along with the
            // listen state, hence every time.
            let subelements = WfdIe::new(DeviceInformation::available(role)).to_subelements();
            Proxy::new(conn, SUPPLICANT_BUS, SUPPLICANT_ROOT_PATH, ROOT_IFACE)
                .await
                .map_err(|e| TransportError::LinuxP2p(format!("root proxy: {e}")))?
                .set_property("WFDIEs", Value::from(subelements.to_vec()))
                .await
                .map_err(|e| TransportError::LinuxP2p(format!("set WFDIEs: {e}")))?;
        }
        let mut find: HashMap<&str, Value<'_>> = HashMap::new();
        match search {
            Search::Running => return Ok(()),
            Search::Parked => {
                // Parked on the listen channel a sink never blinks in and
                // out of a phone's picker the way it does between scans.
                return p2p
                    .call_method("Listen", &(0i32,))
                    .await
                    .map(drop)
                    .map_err(|e| TransportError::LinuxP2p(format!("Listen: {e}")));
            }
            // Without a timeout a find never ends.
            Search::Unending => {}
            Search::Burst => {
                let seconds = i32::try_from(SEARCH_BURST.as_secs()).unwrap_or(i32::MAX);
                find.insert("Timeout", Value::from(seconds));
            }
        }
        p2p.call_method("Find", &(find,))
            .await
            .map_err(|e| TransportError::LinuxP2p(format!("Find: {e}")))?;
        Ok(())
    }
}

/// One client's place on the radio, for as long as the client lives.
#[derive(Debug)]
struct Presence(LocalRole);

impl Presence {
    fn register(role: LocalRole) -> Self {
        let mut radio = Radio::lock();
        match role {
            LocalRole::Source => radio.sources += 1,
            LocalRole::Sink => radio.sinks += 1,
        }
        Self(role)
    }
}

impl Drop for Presence {
    fn drop(&mut self) {
        let mut radio = Radio::lock();
        match self.0 {
            LocalRole::Source => radio.sources = radio.sources.saturating_sub(1),
            LocalRole::Sink => radio.sinks = radio.sinks.saturating_sub(1),
        }
    }
}

/// A group a source here is forming or holds. While one exists a sink
/// in the same process leaves the group signals to that source.
#[derive(Debug)]
struct Outgoing;

impl Outgoing {
    fn begin() -> Self {
        Radio::lock().outgoing += 1;
        Self
    }

    fn active() -> bool {
        Radio::lock().outgoing > 0
    }
}

impl Drop for Outgoing {
    fn drop(&mut self) {
        let mut radio = Radio::lock();
        radio.outgoing = radio.outgoing.saturating_sub(1);
    }
}

/// What a listening sink reports.
#[derive(Debug, Clone)]
pub enum GroupEvent {
    Started {
        group: GroupStarted,
        /// The RTSP port the source said it listens on.
        source_port: u16,
    },
    /// The group is gone and the sink is listening again.
    Finished,
    /// The PIN the source's user has to type, `None` once pairing is
    /// over either way.
    Pin(Option<String>),
}

/// The group a negotiation produced.
#[derive(Debug, Clone)]
pub struct GroupStarted {
    /// supplicant object path of the interface the group runs on
    /// (e.g. `/fi/w1/wpa_supplicant1/Interfaces/5`).
    pub interface_path: String,
    pub role: GroupRole,
}

impl GroupStarted {
    fn from_signal(dict: &HashMap<String, OwnedValue>) -> Option<Self> {
        let path = dict
            .get("interface_object")?
            .try_clone()
            .ok()
            .and_then(|value| ObjectPath::try_from(value).ok())?;
        let role = dict
            .get("role")
            .and_then(|value| value.downcast_ref::<&str>().ok());
        Some(Self {
            interface_path: path.to_string(),
            role: GroupRole::from_supplicant(role.unwrap_or("client")),
        })
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum GroupRole {
    Owner,
    Client,
}

impl GroupRole {
    fn from_supplicant(role: &str) -> Self {
        if role == "GO" {
            Self::Owner
        } else {
            Self::Client
        }
    }
}

/// A group a source here formed. The sink in this process stays out
/// of the radio's way until it is dropped.
#[derive(Debug)]
pub struct JoinedGroup {
    pub group: GroupStarted,
    _outgoing: Outgoing,
}

/// What a listening sink does with the Wi-Fi network the radio is on.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub enum StationLink {
    /// Stay connected; the group gets an interface of its own.
    #[default]
    Keep,
    /// Disconnect and run the group on the station interface. For
    /// drivers that cannot hold a second interface: mt7925e takes the
    /// supplicant down when asked for a `p2p-*` one while associated.
    Release,
}

impl StationLink {
    /// Makes this the choice of every client that connects from here
    /// on. They share one radio: a client that had kept the station
    /// would lose its interface to the one that releases it.
    pub(crate) fn adopt(self) {
        Radio::lock().station = self;
    }
}

/// The Wi-Fi interface taken out of NetworkManager's hands while
/// clients here run groups on it. Left in charge it reconnects the
/// network within seconds of every disconnect and, between attempts,
/// scans from a random address: the radio leaves the listen channel,
/// the scans take the results a group being formed waits for, and a
/// group on an address other than the radio's own gets no traffic.
#[derive(Debug)]
struct StationHold {
    device: OwnedObjectPath,
}

/// The hold the clients alive right now share.
static STATION: tokio::sync::Mutex<Weak<StationHold>> = tokio::sync::Mutex::const_new(Weak::new());

impl StationHold {
    /// How long NetworkManager gets to let go of the interface.
    const HANDOVER: Duration = Duration::from_secs(3);

    /// The hold of every client, taken by the first. `None` when the
    /// station is kept or NetworkManager does not manage it.
    async fn shared(conn: &Connection) -> Option<Arc<Self>> {
        let released = Radio::lock().station == StationLink::Release;
        if !released {
            return None;
        }
        let mut shared = STATION.lock().await;
        if let Some(hold) = shared.upgrade() {
            return Some(hold);
        }
        let hold = Arc::new(Self::take(conn).await?);
        *shared = Arc::downgrade(&hold);
        Some(hold)
    }

    async fn take(conn: &Connection) -> Option<Self> {
        let root = Proxy::new(conn, SUPPLICANT_BUS, SUPPLICANT_ROOT_PATH, ROOT_IFACE)
            .await
            .ok()?;
        let mut radio = None;
        for path in root
            .get_property::<Vec<OwnedObjectPath>>("Interfaces")
            .await
            .ok()?
        {
            if supports_p2p(conn, &path).await {
                radio = Some(path);
                break;
            }
        }
        let radio = radio?;
        let ifname: String = Proxy::new(conn, SUPPLICANT_BUS, radio.clone(), INTERFACE_IFACE)
            .await
            .ok()?
            .get_property("Ifname")
            .await
            .ok()?;
        let device: OwnedObjectPath = Proxy::new(
            conn,
            NETWORK_MANAGER_BUS,
            NETWORK_MANAGER_PATH,
            NETWORK_MANAGER_BUS,
        )
        .await
        .ok()?
        .call("GetDeviceByIpIface", &(ifname.as_str(),))
        .await
        .ok()?;
        let managed = Proxy::new(
            conn,
            NETWORK_MANAGER_BUS,
            device.clone(),
            NETWORK_MANAGER_DEVICE_IFACE,
        )
        .await
        .ok()?;
        // A client that was killed leaves the interface as it held it.
        let inherited = managed
            .get_property::<bool>("Managed")
            .await
            .is_ok_and(|managed| !managed);
        if let Err(error) = managed.set_property("Managed", false).await {
            tracing::warn!(%error, ifname, "miracast: NetworkManager keeps the station");
            return None;
        }
        let hold = Self { device };

        // NetworkManager takes the link down and its supplicant
        // interface with it on the way out.
        // Asked for by name each time: the property a proxy reads is
        // a copy that can still list an interface already gone.
        let removed = async {
            while root
                .call::<_, _, OwnedObjectPath>("GetInterface", &(ifname.as_str(),))
                .await
                .is_ok()
            {
                tokio::time::sleep(Duration::from_millis(100)).await;
            }
        };
        if !inherited && tokio::time::timeout(Self::HANDOVER, removed).await.is_ok() {
            let mut args: HashMap<&str, Value> = HashMap::new();
            args.insert("Ifname", Value::from(ifname.as_str()));
            args.insert("Driver", Value::from("nl80211"));
            if let Err(error) = root.call_method("CreateInterface", &(args,)).await {
                tracing::warn!(%error, ifname, "miracast: CreateInterface after the handover");
            }
        } else if let Err(error) = super::dhcp::Link::raise(&ifname).await {
            tracing::warn!(%error, ifname, "miracast: station interface left down");
        }
        tracing::info!(
            ifname,
            "miracast: station taken from NetworkManager until Wi-Fi Direct stops"
        );
        Some(hold)
    }
}

impl Drop for StationHold {
    /// Hands the interface back, and NetworkManager reconnects.
    fn drop(&mut self) {
        let device = self.device.clone();
        // On a thread and a connection of its own: this also runs
        // while the runtime the clients used is shutting down, where
        // nothing spawned on it would get to run.
        let handed_back = std::thread::Builder::new()
            .name("miracast-station-release".into())
            .spawn(move || {
                let runtime = tokio::runtime::Builder::new_current_thread()
                    .enable_all()
                    .build()
                    .ok()?;
                runtime.block_on(async {
                    let conn = Connection::system().await.ok()?;
                    Proxy::new(
                        &conn,
                        NETWORK_MANAGER_BUS,
                        device,
                        NETWORK_MANAGER_DEVICE_IFACE,
                    )
                    .await
                    .ok()?
                    .set_property("Managed", true)
                    .await
                    .ok()
                })
            })
            .ok()
            .and_then(|thread| thread.join().ok())
            .flatten();
        match handed_back {
            Some(()) => tracing::info!("miracast: station handed back to NetworkManager"),
            None => tracing::warn!("miracast: station not handed back to NetworkManager"),
        }
    }
}

async fn signal(
    proxy: &Proxy<'static>,
    name: &'static str,
) -> Result<SignalStream<'static>, TransportError> {
    proxy
        .receive_signal(name)
        .await
        .map_err(|e| TransportError::LinuxP2p(format!("subscribe {name}: {e}")))
}

/// What a failure signal carries, for a log line or an error.
fn detail(message: &zbus::Message) -> String {
    let body = message.body();
    if let Ok(dict) = body.deserialize::<HashMap<String, OwnedValue>>() {
        format!("{dict:?}")
    } else if let Ok(reason) = body.deserialize::<String>() {
        reason
    } else {
        "no detail".to_owned()
    }
}

/// Resolves at `deadline`, or never without one.
async fn until(deadline: Option<Instant>) {
    match deadline {
        Some(at) => tokio::time::sleep_until(at).await,
        None => std::future::pending().await,
    }
}

/// High-level client for the Wi-Fi Direct Miracast subsystem.
#[derive(Debug)]
pub struct LinuxP2pClient {
    conn: Connection,
    interface_path: OwnedObjectPath,
    _station: Option<Arc<StationHold>>,
    _presence: Presence,
}

impl LinuxP2pClient {
    /// Connects to the system `wpa_supplicant` and takes its first
    /// interface that can do Wi-Fi Direct. From here on the host
    /// advertises `role` along with what other clients in the process
    /// registered.
    ///
    /// # Errors
    ///
    /// When the supplicant is not reachable on the system bus (it is
    /// usually root-only) or has no interface.
    pub async fn connect(role: LocalRole) -> Result<Self, TransportError> {
        let conn = Connection::system()
            .await
            .map_err(|e| TransportError::LinuxP2p(format!("system bus: {e}")))?;
        // Before the interface is looked up: the hold replaces it.
        let station = StationHold::shared(&conn).await;
        let interface_path = resolve_or_create_interface(&conn).await?;
        tracing::info!(iface = %interface_path.as_str(), ?role, "miracast linux p2p: ready");
        Ok(Self {
            conn,
            interface_path,
            _station: station,
            _presence: Presence::register(role),
        })
    }

    /// Searches for peers for as long as the returned channel is read:
    /// those the supplicant already knows first, then each one as it
    /// appears or goes out of range. Only Miracast devices are
    /// reported.
    ///
    /// # Errors
    ///
    /// When the supplicant refuses the search.
    pub async fn start_discovery(&self) -> Result<mpsc::Receiver<PeerEvent>, TransportError> {
        let p2p = self.p2p_proxy().await?;
        let mut found = signal(&p2p, "DeviceFound").await?;
        let mut lost = signal(&p2p, "DeviceLost").await?;
        let known = p2p
            .get_property::<Vec<OwnedObjectPath>>("Peers")
            .await
            .unwrap_or_default();
        Radio::arm(&self.conn, &p2p).await?;

        let (events, peers) = mpsc::channel(16);
        let conn = self.conn.clone();
        tokio::spawn(async move {
            let report = async |path: OwnedObjectPath| match read_peer(&conn, &path).await {
                Ok(peer) if peer.is_miracast() => events.send(PeerEvent::Found(peer)).await.is_ok(),
                Ok(_) => true,
                Err(error) => {
                    tracing::debug!(%error, "linux p2p: peer read");
                    true
                }
            };
            for path in known {
                if !report(path).await {
                    return;
                }
            }
            let mut rearm = tokio::time::interval_at(Instant::now() + REARM_EVERY, REARM_EVERY);
            loop {
                tokio::select! {
                    Some(message) = found.next() => {
                        if let Ok(path) = message.body().deserialize::<OwnedObjectPath>()
                            && !report(path).await
                        {
                            return;
                        }
                    }
                    Some(message) = lost.next() => {
                        if let Ok(path) = message.body().deserialize::<OwnedObjectPath>()
                            && events.send(PeerEvent::Lost(path.to_string())).await.is_err()
                        {
                            return;
                        }
                    }
                    _ = rearm.tick() => {
                        if let Err(error) = Radio::arm(&conn, &p2p).await {
                            tracing::debug!(%error, "linux p2p: search not restarted");
                        }
                    }
                    () = events.closed() => return,
                    else => return,
                }
            }
        });

        Ok(peers)
    }

    /// Advertises the host as a Miracast sink and accepts the sources
    /// that ask for a group. Each group that forms, and its end, is
    /// reported on the returned channel; the sink is listening again
    /// after every one of them, until the channel is dropped.
    ///
    /// # Errors
    ///
    /// When the supplicant refuses to listen.
    pub async fn listen_as_sink(
        &self,
        device_name: &str,
        pairing: &PairingMode,
        station: StationLink,
    ) -> Result<mpsc::Receiver<GroupEvent>, TransportError> {
        // Primary Device Type (WPS 2.0 Appendix B):
        //   category(u16 BE) = 0x0005  (Display)
        //   OUI(u8[3])       = 50:6F:9A (Wi-Fi Alliance)
        //   OUI type(u8)     = 0x04    (WPS Device Category)
        //   sub-category(u16 BE) = 0x0001 (Television)
        // Android Smart View files anything else under other devices.
        const PRIMARY_DEVICE_TYPE_DISPLAY_TV: [u8; 8] =
            [0x00, 0x05, 0x50, 0x6F, 0x9A, 0x04, 0x00, 0x01];

        let p2p = self.p2p_proxy().await?;
        // The supplicant merges this into its config, and rejects the
        // whole dict over one key it does not know (`ConfigMethod` is
        // not one), which leaves the device unnamed in every picker.
        let mut cfg: HashMap<&str, Value> = HashMap::new();
        cfg.insert("DeviceName", Value::from(device_name.to_owned()));
        cfg.insert(
            "PrimaryDeviceType",
            Value::from(PRIMARY_DEVICE_TYPE_DISPLAY_TV.to_vec()),
        );
        // Sources look for sinks on the social channels only: a phone
        // meets one listening elsewhere by chance, in a full scan, and
        // loses it again.
        cfg.insert("ListenRegClass", Value::from(SOCIAL_REG_CLASS));
        cfg.insert("ListenChannel", Value::from(SOCIAL_CHANNEL));
        // With the station kept, the group goes where it is: a single
        // radio cannot serve two channels. With it released the group
        // stays on the social channel, the one band every country
        // allows: the kernel takes the country a source's group
        // announces, and a minute later leaves a channel that country
        // forbids. Another 5 GHz channel is no way out: a phone whose
        // own station sits on 5 GHz refuses any but that one.
        let followed = match station {
            StationLink::Keep => {
                detect_sta_channel(&self.conn, &self.interface_path.as_ref()).await
            }
            StationLink::Release => None,
        };
        let (ch, reg) = followed.unwrap_or((SOCIAL_CHANNEL, SOCIAL_REG_CLASS));
        cfg.insert("OperRegClass", Value::from(reg));
        cfg.insert("OperChannel", Value::from(ch));
        // Used when the supplicant answers a negotiation before the
        // request reaches us: owning the group then keeps it on the
        // channel above.
        cfg.insert("GOIntent", Value::from(15u32));
        cfg.insert("NoGroupIface", Value::from(station == StationLink::Release));
        // A source that connected before invites us back into the group
        // both sides stored, and waits for a yes. Without this the
        // supplicant answers "ask me later" and nothing ever asks.
        cfg.insert("PersistentReconnect", Value::from(true));
        // Left alone the supplicant offers PIN methods only, and a
        // phone that sees no push button asks for a PIN it never lets
        // its user type.
        match Proxy::new(
            &self.conn,
            SUPPLICANT_BUS,
            self.interface_path.clone(),
            WPS_IFACE,
        )
        .await
        {
            Ok(wps) => {
                if let Err(error) = wps.set_property("ConfigMethods", SINK_CONFIG_METHODS).await {
                    tracing::warn!(%error, "sink: WPS ConfigMethods not set, sources may insist on a PIN");
                }
            }
            Err(error) => tracing::warn!(%error, "sink: WPS proxy"),
        }
        // The supplicant puts off a new listen channel until it is idle,
        // which a search by a source here never lets it be.
        if let Err(error) = p2p.call_method("StopFind", &()).await {
            tracing::debug!(%error, "sink: StopFind before configuring");
        }
        if let Err(e) = p2p.set_property("P2PDeviceConfig", Value::from(cfg)).await {
            tracing::error!(error = %e, "miracast sink: P2PDeviceConfig set FAILED — peers will see us as unnamed");
        } else {
            tracing::info!(
                name = %device_name,
                listen_channel = SOCIAL_CHANNEL,
                group_channel = ch,
                reg_class = reg,
                "miracast sink: P2PDeviceConfig set"
            );
        }

        if station == StationLink::Release {
            // Now, not when a negotiation request arrives: the answer
            // is due within about 500 ms, less than the driver takes
            // to retune, and a phone that hears nothing gives up
            // silently.
            let station_iface = Proxy::new(
                &self.conn,
                SUPPLICANT_BUS,
                self.interface_path.clone(),
                INTERFACE_IFACE,
            )
            .await
            .map_err(|e| TransportError::LinuxP2p(format!("iface proxy: {e}")))?;
            match station_iface.call_method("Disconnect", &()).await {
                Ok(_) => tracing::info!("sink: station disconnected, radio free for the group"),
                // Not connected in the first place.
                Err(e) => tracing::debug!(error = %e, "sink: Interface.Disconnect"),
            }
        }

        let root = Proxy::new(&self.conn, SUPPLICANT_BUS, SUPPLICANT_ROOT_PATH, ROOT_IFACE)
            .await
            .map_err(|e| TransportError::LinuxP2p(format!("root proxy: {e}")))?;
        let signals = SinkSignals {
            request: signal(&p2p, "GONegotiationRequest").await?,
            started: signal(&p2p, "GroupStarted").await?,
            finished: signal(&p2p, "GroupFinished").await?,
            pin_shown: signal(&p2p, "ProvisionDiscoveryRequestDisplayPin").await?,
            pin_asked: signal(&p2p, "ProvisionDiscoveryRequestEnterPin").await?,
            push_button: signal(&p2p, "ProvisionDiscoveryPBCRequest").await?,
            provision_failed: signal(&p2p, "ProvisionDiscoveryFailure").await?,
            formation_failed: signal(&p2p, "GroupFormationFailure").await?,
            wps_failed: signal(&p2p, "WpsFailed").await?,
            negotiation_failed: signal(&p2p, "GONegotiationFailure").await?,
            invited: signal(&p2p, "InvitationReceived").await?,
            find_stopped: signal(&p2p, "FindStopped").await?,
            interface_added: signal(&root, "InterfaceAdded").await?,
        };
        Radio::arm(&self.conn, &p2p).await?;

        let (events, groups) = mpsc::channel(4);
        let sink = Sink {
            conn: self.conn.clone(),
            p2p,
            pairing: pairing.clone(),
            events,
            offered_pin: None,
            pin_due: None,
            pin_shown: false,
            answered: None,
            negotiating: false,
            give_up_at: None,
            group_freq: (station == StationLink::Release).then_some(SOCIAL_FREQ_MHZ),
            invitation: None,
            group_up: false,
            unclaimed: None,
            source_port: WFD_RTSP_PORT,
        };
        tokio::spawn(sink.run(signals));
        Ok(groups)
    }

    /// Stop P2P discovery / listen. Idempotent.
    ///
    /// # Errors
    ///
    /// When the supplicant is not reachable.
    pub async fn stop_discovery(&self) -> Result<(), TransportError> {
        let p2p = self.p2p_proxy().await?;
        if let Err(error) = p2p.call_method("StopFind", &()).await {
            tracing::debug!(%error, "linux p2p: StopFind");
        }
        Ok(())
    }

    /// Asks the peer for a group, by push button, and waits for it to
    /// form. The sink's user usually has to accept on its screen.
    ///
    /// # Errors
    ///
    /// When the peer declines, the provisioning fails, or nothing
    /// happens within [`JOIN_TIMEOUT`].
    pub async fn connect_peer(&self, peer_path: &str) -> Result<JoinedGroup, TransportError> {
        let p2p = self.p2p_proxy().await?;
        let mut started = signal(&p2p, "GroupStarted").await?;
        let mut negotiation_failed = signal(&p2p, "GONegotiationFailure").await?;
        let mut formation_failed = signal(&p2p, "GroupFormationFailure").await?;
        let mut wps_failed = signal(&p2p, "WpsFailed").await?;

        let peer = ObjectPath::try_from(peer_path)
            .map_err(|e| TransportError::LinuxP2p(format!("peer path {peer_path}: {e}")))?;
        let outgoing = Outgoing::begin();
        let mut args: HashMap<&str, Value> = HashMap::new();
        args.insert("peer", Value::ObjectPath(peer));
        args.insert("wps_method", Value::from("pbc"));
        p2p.call_method("Connect", &(args,))
            .await
            .map_err(|e| TransportError::LinuxP2p(format!("Connect: {e}")))?;

        let failed = |what: &str, message: &zbus::Message| {
            TransportError::LinuxP2p(format!("{what}: {}", detail(message)))
        };
        let formed = async {
            loop {
                tokio::select! {
                    Some(message) = started.next() => {
                        if let Ok(dict) = message.body().deserialize::<HashMap<String, OwnedValue>>()
                            && let Some(group) = GroupStarted::from_signal(&dict)
                        {
                            return Ok(group);
                        }
                    }
                    Some(message) = negotiation_failed.next() => {
                        return Err(failed("the peer declined the group", &message));
                    }
                    Some(message) = formation_failed.next() => {
                        return Err(failed("the group did not form", &message));
                    }
                    Some(message) = wps_failed.next() => {
                        return Err(failed("provisioning failed", &message));
                    }
                    else => {
                        return Err(TransportError::LinuxP2p(
                            "the supplicant went away during the negotiation".into(),
                        ));
                    }
                }
            }
        };
        match tokio::time::timeout(JOIN_TIMEOUT, formed).await {
            Ok(Ok(group)) => {
                tracing::info!(iface = %group.interface_path, role = ?group.role, "source: group started");
                Ok(JoinedGroup {
                    group,
                    _outgoing: outgoing,
                })
            }
            Ok(Err(error)) => Err(error),
            Err(_) => {
                // Otherwise the supplicant keeps asking the peer.
                if let Err(error) = p2p.call_method("Cancel", &()).await {
                    tracing::debug!(%error, "source: Cancel");
                }
                Err(TransportError::LinuxP2p(format!(
                    "the peer did not accept within {JOIN_TIMEOUT:?}"
                )))
            }
        }
    }

    /// Takes the group down. A group nobody leaves stays up, and
    /// keeps the radio off its network when it shares the interface.
    ///
    /// # Errors
    ///
    /// When the supplicant refuses; the group is usually gone already.
    pub async fn leave(&self, group: &GroupStarted) -> Result<(), TransportError> {
        let path = ObjectPath::try_from(group.interface_path.as_str())
            .map_err(|e| TransportError::LinuxP2p(format!("bad iface path: {e}")))?;
        Proxy::new(&self.conn, SUPPLICANT_BUS, path, P2P_IFACE)
            .await
            .map_err(|e| TransportError::LinuxP2p(format!("group proxy: {e}")))?
            .call_method("Disconnect", &())
            .await
            .map_err(|e| TransportError::LinuxP2p(format!("Disconnect: {e}")))?;
        Ok(())
    }

    /// The kernel name of the interface a group runs on: the station
    /// interface when the group reused it, `p2p-<station>-<n>`
    /// otherwise.
    ///
    /// # Errors
    ///
    /// When the interface is gone, as after the group ended.
    pub async fn resolve_group_ifname(
        &self,
        interface_path: &str,
    ) -> Result<String, TransportError> {
        let path = ObjectPath::try_from(interface_path.to_string())
            .map_err(|e| TransportError::LinuxP2p(format!("bad iface path: {e}")))?;
        let iface = Proxy::new(&self.conn, SUPPLICANT_BUS, path, INTERFACE_IFACE)
            .await
            .map_err(|e| TransportError::LinuxP2p(format!("iface proxy: {e}")))?;
        iface
            .get_property::<String>("Ifname")
            .await
            .map_err(|e| TransportError::LinuxP2p(format!("Ifname: {e}")))
    }

    /// Warns when NetworkManager manages the group interface `ifname`.
    /// It leaves interfaces of the Wi-Fi Direct kinds alone; one a
    /// driver created as a plain station it takes, and while it does it
    /// takes the link down to scan from random addresses. Letting go of
    /// it at this point would not help: on the way out it removes the
    /// interface from the supplicant, and the group with it.
    pub async fn warn_if_network_manager_owns(&self, ifname: &str) {
        let owned = async {
            let device: OwnedObjectPath = Proxy::new(
                &self.conn,
                NETWORK_MANAGER_BUS,
                NETWORK_MANAGER_PATH,
                NETWORK_MANAGER_BUS,
            )
            .await
            .ok()?
            .call("GetDeviceByIpIface", &(ifname,))
            .await
            .ok()?;
            Proxy::new(
                &self.conn,
                NETWORK_MANAGER_BUS,
                device,
                NETWORK_MANAGER_DEVICE_IFACE,
            )
            .await
            .ok()?
            .get_property::<bool>("Managed")
            .await
            .ok()
        };
        if owned.await == Some(true) {
            tracing::warn!(
                ifname,
                "miracast: NetworkManager manages the Wi-Fi Direct group interface and will take \
                 it down; exclude it with `unmanaged-devices=interface-name:p2p-*` in \
                 /etc/NetworkManager/conf.d"
            );
        }
    }

    async fn p2p_proxy(&self) -> Result<Proxy<'static>, TransportError> {
        Proxy::new(
            &self.conn,
            SUPPLICANT_BUS,
            self.interface_path.clone(),
            P2P_IFACE,
        )
        .await
        .map_err(|e| TransportError::LinuxP2p(format!("p2p proxy: {e}")))
    }
}

/// The supplicant signals a listening sink acts on.
struct SinkSignals {
    request: SignalStream<'static>,
    started: SignalStream<'static>,
    finished: SignalStream<'static>,
    pin_shown: SignalStream<'static>,
    pin_asked: SignalStream<'static>,
    push_button: SignalStream<'static>,
    provision_failed: SignalStream<'static>,
    formation_failed: SignalStream<'static>,
    wps_failed: SignalStream<'static>,
    negotiation_failed: SignalStream<'static>,
    invited: SignalStream<'static>,
    find_stopped: SignalStream<'static>,
    interface_added: SignalStream<'static>,
}

/// A listening sink: answers the sources that ask for a group.
struct Sink {
    conn: Connection,
    p2p: Proxy<'static>,
    pairing: PairingMode,
    events: mpsc::Sender<GroupEvent>,
    /// The PIN the peer in provisioning was last shown or asked for.
    offered_pin: Option<(OwnedObjectPath, String)>,
    /// When to tell the user that PIN.
    pin_due: Option<Instant>,
    /// A PIN was reported and not withdrawn yet.
    pin_shown: bool,
    /// The peer last answered. The supplicant can report one request
    /// twice, and a second `Connect` aborts the first.
    answered: Option<(OwnedObjectPath, Instant)>,
    /// A source is in provisioning or negotiation. Arming the radio
    /// now would cancel it and the phone would close its dialog.
    negotiating: bool,
    /// When an answered negotiation counts as abandoned by the peer.
    give_up_at: Option<Instant>,
    /// The source that invited us to its group, and when to join it
    /// unless it asks to negotiate one first.
    invitation: Option<(OwnedObjectPath, Instant)>,
    /// The frequency a negotiated group is held to, when not left to
    /// the source.
    group_freq: Option<i32>,
    group_up: bool,
    /// A group interface that appeared without a `GroupStarted` yet,
    /// and until when to wait for one.
    unclaimed: Option<(OwnedObjectPath, Instant)>,
    source_port: u16,
}

impl Drop for Sink {
    fn drop(&mut self) {
        Radio::lock().incoming = false;
    }
}

impl Sink {
    async fn run(mut self, mut signals: SinkSignals) {
        let mut rearm = tokio::time::interval_at(Instant::now() + REARM_EVERY, REARM_EVERY);
        rearm.set_missed_tick_behavior(tokio::time::MissedTickBehavior::Delay);
        loop {
            tokio::select! {
                Some(message) = signals.pin_shown.next() => {
                    // The phone asked for a PIN to type and the
                    // supplicant made one up; without it on screen the
                    // user has a keypad and nothing to enter.
                    if let Ok((peer, pin)) = message.body().deserialize::<(OwnedObjectPath, String)>() {
                        self.offered_pin = Some((peer, pin));
                        self.pin_due = Some(Instant::now() + PIN_SETTLE);
                        self.set_negotiating(true);
                    }
                }
                () = until(self.pin_due) => {
                    self.pin_due = None;
                    if let Some((peer, pin)) = &self.offered_pin {
                        tracing::warn!(peer = %peer.as_str(), %pin, "miracast sink: PIN to type on the source → **{pin}** ←");
                        let pin = pin.clone();
                        self.show_pin(pin).await;
                    }
                }
                Some(message) = signals.pin_asked.next() => {
                    // Windows and some Android sources want to type a
                    // PIN of our choosing. The request that follows is
                    // answered with the same one.
                    if let Ok(peer) = message.body().deserialize::<OwnedObjectPath>() {
                        let pin = generate_wps_pin();
                        tracing::warn!(peer = %peer.as_str(), %pin, "miracast sink: PIN to type on the source → **{pin}** ←");
                        self.show_pin(pin.clone()).await;
                        self.offered_pin = Some((peer, pin));
                        self.set_negotiating(true);
                    }
                }
                Some(message) = signals.push_button.next() => {
                    if let Ok(peer) = message.body().deserialize::<OwnedObjectPath>() {
                        tracing::info!(peer = %peer.as_str(), "sink: push button requested");
                    }
                }
                Some(message) = signals.provision_failed.next() => {
                    tracing::warn!(detail = %detail(&message), "miracast sink: provision discovery failed");
                    self.negotiation_over().await;
                }
                Some(message) = signals.formation_failed.next() => {
                    tracing::error!(detail = %detail(&message), "miracast sink: group formation failed");
                    self.negotiation_over().await;
                }
                Some(message) = signals.wps_failed.next() => {
                    tracing::error!(detail = %detail(&message), "miracast sink: provisioning failed (wrong PIN or timeout)");
                    self.negotiation_over().await;
                }
                Some(message) = signals.negotiation_failed.next() => {
                    tracing::error!(detail = %detail(&message), "miracast sink: group owner negotiation failed");
                    self.negotiation_over().await;
                }
                () = until(self.give_up_at) => {
                    tracing::warn!("sink: the source went quiet mid-negotiation, resetting");
                    if let Err(error) = self.p2p.call_method("Cancel", &()).await {
                        tracing::debug!(%error, "sink: Cancel");
                    }
                    self.negotiation_over().await;
                }
                _ = rearm.tick() => self.arm().await,
                Some(_) = signals.find_stopped.next() => {
                    if Radio::burst_over() {
                        self.arm().await;
                    }
                }
                () = until(self.invitation.as_ref().map(|(_, deadline)| *deadline)) => {
                    if let Some((peer, _)) = self.invitation.take() {
                        self.join_invited(peer).await;
                    }
                }
                Some(message) = signals.invited.next() => {
                    if let Ok(invitation) = message.body().deserialize::<HashMap<String, OwnedValue>>() {
                        self.invited(&invitation);
                    }
                }
                Some(message) = signals.request.next() => {
                    if let Ok((peer, password_id, _go_intent)) =
                        message.body().deserialize::<(OwnedObjectPath, u16, u8)>()
                    {
                        self.answer(peer, password_id).await;
                    }
                }
                Some(message) = signals.interface_added.next() => {
                    // A supplicant that reports the group on another
                    // interface object than ours only shows it here.
                    if let Ok((path, properties)) = message
                        .body()
                        .deserialize::<(OwnedObjectPath, HashMap<String, OwnedValue>)>()
                        && properties
                            .get("Ifname")
                            .and_then(|name| name.downcast_ref::<&str>().ok())
                            .is_some_and(|name| name.starts_with("p2p-"))
                        && !self.group_up
                        && !Outgoing::active()
                    {
                        self.unclaimed = Some((path, Instant::now() + GROUP_SIGNAL_GRACE));
                    }
                }
                () = until(self.unclaimed.as_ref().map(|(_, deadline)| *deadline)) => {
                    if let Some((path, _)) = self.unclaimed.take() {
                        let role = self.role_on(&path).await;
                        let group = GroupStarted { interface_path: path.to_string(), role };
                        if !self.group_started(group).await {
                            return;
                        }
                    }
                }
                Some(message) = signals.started.next() => {
                    // A source in this process formed that one.
                    if !Outgoing::active()
                        && let Ok(dict) = message.body().deserialize::<HashMap<String, OwnedValue>>()
                        && let Some(group) = GroupStarted::from_signal(&dict)
                        && !self.group_started(group).await
                    {
                        return;
                    }
                }
                Some(_) = signals.finished.next() => {
                    if self.group_up {
                        tracing::info!("sink: group finished, listening again");
                        self.group_up = false;
                        if self.events.send(GroupEvent::Finished).await.is_err() {
                            return;
                        }
                    }
                    self.negotiation_over().await;
                }
                () = self.events.closed() => return,
                else => return,
            }
        }
    }

    fn set_negotiating(&mut self, negotiating: bool) {
        self.negotiating = negotiating;
        if !negotiating {
            self.give_up_at = None;
        }
        Radio::lock().incoming = self.negotiating || self.group_up;
    }

    /// Losing one re-arm is better than ending the sink over it.
    async fn arm(&self) {
        if let Err(error) = Radio::arm(&self.conn, &self.p2p).await {
            tracing::debug!(%error, "sink: not listening again yet");
        }
    }

    /// Puts the PIN the source's user has to type in front of ours.
    async fn show_pin(&mut self, pin: String) {
        self.pin_shown = true;
        // A closed channel ends the sink from its loop.
        let _ = self.events.send(GroupEvent::Pin(Some(pin))).await;
    }

    async fn withdraw_pin(&mut self) {
        if std::mem::take(&mut self.pin_shown) {
            let _ = self.events.send(GroupEvent::Pin(None)).await;
        }
    }

    async fn negotiation_over(&mut self) {
        self.set_negotiating(false);
        // A source that asks again after a failure is making a new
        // attempt, not repeating the request already answered.
        self.answered = None;
        self.withdraw_pin().await;
        self.arm().await;
    }

    /// The role the supplicant reports on a group interface.
    async fn role_on(&self, group_interface: &OwnedObjectPath) -> GroupRole {
        let role = match Proxy::new(
            &self.conn,
            SUPPLICANT_BUS,
            group_interface.clone(),
            P2P_IFACE,
        )
        .await
        {
            Ok(group) => group.get_property::<String>("Role").await.ok(),
            Err(_) => None,
        };
        GroupRole::from_supplicant(role.as_deref().unwrap_or("client"))
    }

    /// Reports a group, once. `false` when nobody listens any more.
    async fn group_started(&mut self, group: GroupStarted) -> bool {
        if self.group_up {
            return true;
        }
        tracing::info!(iface = %group.interface_path, role = ?group.role, "sink: group started");
        self.group_up = true;
        self.unclaimed = None;
        self.set_negotiating(false);
        self.withdraw_pin().await;
        let started = GroupEvent::Started {
            group,
            source_port: self.source_port,
        };
        self.events.send(started).await.is_ok()
    }

    /// Notes an invitation. Most are a source reviving a group we no
    /// longer know: the supplicant declines those and the source asks
    /// to negotiate a new one right after, so the invitation is only
    /// taken up when nothing else follows.
    fn invited(&mut self, invitation: &HashMap<String, OwnedValue>) {
        let address = |key: &str| {
            invitation
                .get(key)
                .and_then(|value| value.try_clone().ok())
                .and_then(|value| Vec::<u8>::try_from(value).ok())
                .filter(|address| address.len() == 6)
        };
        let Some(owner) = address("go_dev_addr").or_else(|| address("sa")) else {
            tracing::debug!(?invitation, "sink: invitation without an address");
            return;
        };
        if self.group_up || self.negotiating {
            tracing::debug!("sink: invitation ignored, already busy with a source");
            return;
        }
        let hex: String = owner.iter().map(|byte| format!("{byte:02x}")).collect();
        if let Ok(peer) = OwnedObjectPath::try_from(format!("{}/Peers/{hex}", self.p2p.path())) {
            tracing::debug!(peer = %peer.as_str(), "sink: invited to a group");
            self.invitation = Some((peer, Instant::now() + INVITATION_GRACE));
        }
    }

    /// Joins the group of a source that invited us and did not ask to
    /// negotiate one, when it does run a group to join.
    async fn join_invited(&mut self, peer: OwnedObjectPath) {
        /// P2P Group Capability bit of a device that owns a group.
        const GROUP_OWNER: u8 = 0x01;

        if self.group_up || self.negotiating {
            return;
        }
        let capability =
            match Proxy::new(&self.conn, SUPPLICANT_BUS, peer.clone(), PEER_IFACE).await {
                Ok(proxy) => proxy.get_property::<u8>("groupcapability").await.ok(),
                Err(_) => None,
            };
        if capability.is_none_or(|capability| capability & GROUP_OWNER == 0) {
            tracing::debug!(peer = %peer.as_str(), ?capability, "sink: the inviting source runs no group, waiting for its request");
            return;
        }
        self.set_negotiating(true);
        self.source_port = match read_peer(&self.conn, &peer).await {
            Ok(source) => source.control_port(),
            Err(_) => WFD_RTSP_PORT,
        };
        let (wps_method, pin) = self.pin_exchange(&peer).await;
        tracing::info!(peer = %peer.as_str(), wps_method, "sink: joining the group we were invited to");

        let mut args: HashMap<&str, Value> = HashMap::new();
        args.insert("peer", Value::ObjectPath(peer.as_ref().to_owned()));
        args.insert("wps_method", Value::from(wps_method));
        args.insert("pin", Value::from(pin));
        args.insert("join", Value::from(true));
        let now = Instant::now();
        self.answered = Some((peer, now));
        match self.p2p.call_method("Connect", &(args,)).await {
            Ok(_) => self.give_up_at = Some(now + NEGOTIATION_TIMEOUT),
            Err(error) => {
                tracing::warn!(%error, "sink: joining the source's group");
                self.negotiation_over().await;
            }
        }
    }

    /// How a PIN is exchanged with `peer`, and the PIN. The one from
    /// provisioning is what the source's user is looking at or typing,
    /// whatever the configured pairing says.
    async fn pin_exchange(&mut self, peer: &OwnedObjectPath) -> (&'static str, String) {
        let offered = self
            .offered_pin
            .as_ref()
            .filter(|(offered_to, _)| offered_to == peer)
            .map(|(_, pin)| pin.clone());
        match (&self.pairing, offered) {
            (_, Some(pin)) => ("display", pin),
            (PairingMode::PushButton, None) => {
                let pin = generate_wps_pin();
                tracing::warn!(%pin, "miracast sink: PIN to type on the source → **{pin}** ←");
                self.show_pin(pin.clone()).await;
                ("display", pin)
            }
            (PairingMode::DisplayPin(pin), None) => {
                let pin = pin.clone();
                self.show_pin(pin.clone()).await;
                ("display", pin)
            }
            (PairingMode::EnterPin(pin), None) => ("keypad", pin.clone()),
        }
    }

    /// Accepts a source's request to negotiate a group.
    async fn answer(&mut self, peer: OwnedObjectPath, password_id: u16) {
        /// WSC Device Password ID for push button.
        const PUSH_BUTTON: u16 = 0x0004;
        const SAME_REQUEST: Duration = Duration::from_secs(5);

        self.invitation = None;
        self.set_negotiating(true);
        let now = Instant::now();
        if let Some((last, at)) = &self.answered
            && *last == peer
            && now.duration_since(*at) < SAME_REQUEST
        {
            tracing::debug!(peer = %peer.as_str(), "sink: request repeated, already answered");
            return;
        }

        self.source_port = match read_peer(&self.conn, &peer).await {
            Ok(source) => source.control_port(),
            Err(_) => WFD_RTSP_PORT,
        };

        let (wps_method, pin) = if password_id == PUSH_BUTTON {
            ("pbc", None)
        } else {
            let (wps_method, pin) = self.pin_exchange(&peer).await;
            (wps_method, Some(pin))
        };
        tracing::info!(
            peer = %peer.as_str(),
            password_id = format_args!("0x{password_id:04x}"),
            wps_method,
            "sink: accepting the negotiation request"
        );

        let mut args: HashMap<&str, Value> = HashMap::new();
        // The explicit object path variant: the supplicant's handler
        // matches on the `o` signature.
        args.insert("peer", Value::ObjectPath(peer.as_ref().to_owned()));
        args.insert("wps_method", Value::from(wps_method));
        if let Some(pin) = pin {
            args.insert("pin", Value::from(pin));
        }
        // Let the source own the group. Xiaomi's Smart View insists
        // on 15 and a tie fails the negotiation with status 9; a
        // source that owns the group also picks a channel it can
        // stay on.
        args.insert("go_intent", Value::from(0i32));
        if let Some(freq) = self.group_freq {
            args.insert("frequency", Value::from(freq));
        }
        // Before the call, so a repeat is skipped even when it fails.
        self.answered = Some((peer, now));
        match self.p2p.call_method("Connect", &(args,)).await {
            Ok(_) => self.give_up_at = Some(now + NEGOTIATION_TIMEOUT),
            Err(error) => {
                tracing::warn!(%error, "sink: Connect");
                self.negotiation_over().await;
            }
        }
    }
}

/// Generate a valid 8-digit WPS PIN (7 random digits + mod-10 checksum).
/// Wi-Fi Protected Setup §C.1 — supplicant rejects PINs whose checksum
/// doesn't verify.
fn generate_wps_pin() -> String {
    let base: u32 = rand::random::<u32>() % 10_000_000;
    let checksum = wps_pin_checksum(base);
    format!("{base:07}{checksum}")
}

fn wps_pin_checksum(pin_7: u32) -> u8 {
    let p = u64::from(pin_7) * 10;
    let accum = 3 * ((p / 10_000_000) % 10)
        + ((p / 1_000_000) % 10)
        + 3 * ((p / 100_000) % 10)
        + ((p / 10_000) % 10)
        + 3 * ((p / 1_000) % 10)
        + ((p / 100) % 10)
        + 3 * ((p / 10) % 10);
    ((10 - (accum % 10)) % 10) as u8
}

#[cfg(test)]
mod pin_tests {
    use super::*;

    #[test]
    fn checksum_reference_vectors() {
        // WPS spec §C.1 worked examples.
        assert_eq!(wps_pin_checksum(1234567), 0);
        assert_eq!(wps_pin_checksum(0), 0);
        // Self-consistency: every generated PIN must validate.
        for _ in 0..100 {
            let pin = generate_wps_pin();
            let (base, cs) = pin.split_at(7);
            let base: u32 = base.parse().unwrap();
            let cs: u8 = cs.parse().unwrap();
            assert_eq!(wps_pin_checksum(base), cs);
        }
    }
}

/// Read the current STA association's channel + Wi-Fi Alliance
/// regulatory class via wpa_supplicant D-Bus. Returns `None` when the
/// interface isn't associated to an infrastructure Wi-Fi.
async fn detect_sta_channel(
    conn: &Connection,
    interface_path: &ObjectPath<'_>,
) -> Option<(u32, u32)> {
    let freq = detect_sta_frequency(conn, interface_path).await?;
    let (ch, reg) = freq_to_channel_class(freq);
    tracing::info!(
        freq_mhz = freq,
        channel = ch,
        reg_class = reg,
        "sink: the group channel follows the station"
    );
    Some((ch, reg))
}

/// Raw STA centre frequency (MHz) via D-Bus, used both for channel
/// mapping and for `Connect(frequency=...)` so GON settles on the
/// freq the radio is already tuned to.
async fn detect_sta_frequency(conn: &Connection, interface_path: &ObjectPath<'_>) -> Option<u16> {
    let iface = Proxy::new(
        conn,
        SUPPLICANT_BUS,
        interface_path.to_owned(),
        INTERFACE_IFACE,
    )
    .await
    .ok()?;
    let bss_path: OwnedObjectPath = iface.get_property("CurrentBSS").await.ok()?;
    if bss_path.as_str() == "/" {
        return None;
    }
    let bss = Proxy::new(conn, SUPPLICANT_BUS, bss_path, BSS_IFACE)
        .await
        .ok()?;
    bss.get_property::<u16>("Frequency").await.ok()
}

/// Map centre frequency in MHz to (channel, Wi-Fi Alliance regulatory
/// class). Picks the P2P-usable class for each band — DFS channels
/// (52-144) are deliberately excluded because P2P can't use them.
fn freq_to_channel_class(freq: u16) -> (u32, u32) {
    match freq {
        // 2.4 GHz: channels 1-13. Reg class 81 (global).
        2412..=2472 => (u32::from((freq - 2407) / 5), 81),
        // 5 GHz UNII-1 (36/40/44/48). Reg class 115.
        5180..=5240 => (u32::from((freq - 5000) / 5), 115),
        // 5 GHz UNII-3 (149/153/157/161/165). Reg class 124 (US) /
        // 125 (global). Pick 125 so the regdomain check doesn't drop
        // the whole group on non-US hosts.
        5745..=5825 => (u32::from((freq - 5000) / 5), 125),
        // Anything else (DFS, 6 GHz): fall back to social ch 1.
        _ => {
            tracing::warn!(
                freq_mhz = freq,
                "sink: STA on a channel P2P can't share (DFS or 6 GHz); forcing 2.4 GHz ch 1"
            );
            (1, 81)
        }
    }
}

/// The supplicant interface to run Wi-Fi Direct on: the first that
/// can, so a wired interface managed by the same supplicant is not
/// picked.
async fn resolve_or_create_interface(conn: &Connection) -> Result<OwnedObjectPath, TransportError> {
    let root = Proxy::new(conn, SUPPLICANT_BUS, SUPPLICANT_ROOT_PATH, ROOT_IFACE)
        .await
        .map_err(|e| TransportError::LinuxP2p(format!("root proxy: {e}")))?;

    // Prefer an already-existing interface so we coexist with
    // NetworkManager (which keeps the sole wpa_supplicant around).
    let existing = match supplicant_interfaces(conn).await {
        Ok(paths) => paths,
        Err(e) if denied(&e) => return Err(TransportError::SupplicantDenied),
        Err(_) => Vec::new(),
    };
    for path in &existing {
        if supports_p2p(conn, path).await {
            return Ok(path.clone());
        }
    }
    if let Some(path) = existing.into_iter().next() {
        return Ok(path);
    }

    // No interface at all: the supplicant runs unmanaged. `wlan0` is
    // what such setups name the radio.
    let mut args: HashMap<&str, Value> = HashMap::new();
    args.insert("Ifname", Value::from("wlan0"));
    let reply = root
        .call_method("CreateInterface", &(args,))
        .await
        .map_err(|e| TransportError::LinuxP2p(format!("CreateInterface: {e}")))?;
    let path: OwnedObjectPath = reply
        .body()
        .deserialize()
        .map_err(|e| TransportError::LinuxP2p(format!("CreateInterface reply: {e}")))?;
    Ok(path)
}

/// The interfaces the supplicant runs. Read with a plain `Get`: a
/// caching proxy would first try `GetAll` and log its refusal.
async fn supplicant_interfaces(conn: &Connection) -> zbus::Result<Vec<OwnedObjectPath>> {
    let reply = conn
        .call_method(
            Some(SUPPLICANT_BUS),
            SUPPLICANT_ROOT_PATH,
            Some("org.freedesktop.DBus.Properties"),
            "Get",
            &(ROOT_IFACE, "Interfaces"),
        )
        .await?;
    let value: OwnedValue = reply.body().deserialize()?;
    Ok(Vec::<OwnedObjectPath>::try_from(value)?)
}

/// The bus error name of a refused call, if `error` is one.
fn error_name(error: &zbus::Error) -> Option<&str> {
    match error {
        zbus::Error::MethodError(name, ..) => Some(name.as_str()),
        _ => None,
    }
}

/// Whether the bus policy kept the call from reaching the supplicant.
fn denied(error: &zbus::Error) -> bool {
    error_name(error) == Some("org.freedesktop.DBus.Error.AccessDenied")
}

/// Whether this process may drive Wi-Fi Direct through `wpa_supplicant`.
///
/// Its D-Bus policy lets only root in by default; the .deb, .rpm and
/// the NixOS module install one more that lets in the members of the
/// [`SUPPLICANT_GROUP`] group.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum SupplicantAccess {
    /// The supplicant answers and runs an interface that can do P2P.
    Ready {
        /// That interface's name, such as `wlp2s0`.
        ifname: String,
    },
    /// The supplicant answers but none of its interfaces does P2P.
    NoP2pRadio,
    /// The bus policy keeps this user away from the supplicant.
    Denied,
    /// No supplicant is on the system bus.
    NotRunning,
    /// The system bus failed in some other way.
    Unreachable(String),
}

/// The group the D-Bus policy shipped with ferricast lets drive the
/// supplicant.
pub const SUPPLICANT_GROUP: &str = "ferricast";

impl SupplicantAccess {
    /// Ask the supplicant, without changing anything.
    pub async fn probe() -> Self {
        let conn = match Connection::system().await {
            Ok(conn) => conn,
            Err(e) => return Self::Unreachable(e.to_string()),
        };
        let paths = match supplicant_interfaces(&conn).await {
            Ok(paths) => paths,
            Err(e) if denied(&e) => return Self::Denied,
            Err(e) if error_name(&e) == Some("org.freedesktop.DBus.Error.ServiceUnknown") => {
                return Self::NotRunning;
            }
            Err(e) => return Self::Unreachable(e.to_string()),
        };
        for path in &paths {
            if !supports_p2p(&conn, path).await {
                continue;
            }
            let ifname =
                match Proxy::new(&conn, SUPPLICANT_BUS, path.clone(), INTERFACE_IFACE).await {
                    Ok(iface) => iface.get_property::<String>("Ifname").await.ok(),
                    Err(_) => None,
                };
            return Self::Ready {
                ifname: ifname.unwrap_or_else(|| path.to_string()),
            };
        }
        Self::NoP2pRadio
    }
}

/// Whether the interface lists `p2p` among the modes its driver runs.
async fn supports_p2p(conn: &Connection, interface_path: &OwnedObjectPath) -> bool {
    let Ok(iface) = Proxy::new(
        conn,
        SUPPLICANT_BUS,
        interface_path.clone(),
        INTERFACE_IFACE,
    )
    .await
    else {
        return false;
    };
    let Ok(capabilities) = iface
        .get_property::<HashMap<String, OwnedValue>>("Capabilities")
        .await
    else {
        return false;
    };
    capabilities
        .get("Modes")
        .and_then(|modes| modes.try_clone().ok())
        .and_then(|modes| Vec::<String>::try_from(modes).ok())
        .is_some_and(|modes| modes.iter().any(|mode| mode == "p2p"))
}

async fn read_peer(
    conn: &Connection,
    path: &ObjectPath<'_>,
) -> Result<DiscoveredPeer, TransportError> {
    let proxy = Proxy::new(conn, SUPPLICANT_BUS, path.to_owned(), PEER_IFACE)
        .await
        .map_err(|e| TransportError::LinuxP2p(format!("peer proxy: {e}")))?;

    let name: String = proxy
        .get_property("DeviceName")
        .await
        .unwrap_or_else(|_| "Unknown".to_string());
    let address: Vec<u8> = proxy
        .get_property("DeviceAddress")
        .await
        .map_err(|e| TransportError::LinuxP2p(format!("DeviceAddress: {e}")))?;
    let address_arr: [u8; 6] = address
        .as_slice()
        .try_into()
        .map_err(|_| TransportError::LinuxP2p("DeviceAddress is not 6 bytes".into()))?;

    // `IEs` holds the peer's WFD subelements, already taken out of the
    // vendor IEs that carried them. It is empty for a peer that is not
    // a Wi-Fi Display device.
    let subelements: Vec<u8> = proxy.get_property("IEs").await.unwrap_or_default();
    let wfd = WfdIe::parse(&subelements)
        .ok()
        .filter(|ie| ie.device_information.is_some());

    Ok(DiscoveredPeer {
        id: path.to_string(),
        name,
        address: Some(address_arr),
        wfd,
    })
}

#[cfg(test)]
mod radio_tests {
    use super::*;

    #[test]
    fn advertises_every_role_a_client_holds() {
        // The only test that touches the process-wide radio state.
        assert_eq!(Radio::lock().role(), None);
        let sink = Presence::register(LocalRole::Sink);
        assert_eq!(Radio::lock().role(), Some(DeviceRole::PrimarySink));
        let discovery = Presence::register(LocalRole::Source);
        let session = Presence::register(LocalRole::Source);
        assert_eq!(Radio::lock().role(), Some(DeviceRole::DualRole));
        drop(sink);
        drop(session);
        assert_eq!(Radio::lock().role(), Some(DeviceRole::Source));
        drop(discovery);
        assert_eq!(Radio::lock().role(), None);

        assert!(!Outgoing::active());
        let forming = Outgoing::begin();
        assert!(Outgoing::active());
        drop(forming);
        assert!(!Outgoing::active());
    }
}
