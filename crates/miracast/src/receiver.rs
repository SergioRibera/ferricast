//! Miracast sink.
//!
//! A source reaches the sink one of two ways. Over the LAN
//! ([MS-MICE]) it finds the `_display._tcp` record, connects to the
//! signalling port and says which port it listens on for RTSP. Over
//! Wi-Fi Direct it forms a group with the sink and listens on the
//! control port of its WFD IE. Either way the sink then connects to
//! the source, and the source drives the session setup from there; see
//! [`control`].
//!
//! [MS-MICE]: https://learn.microsoft.com/en-us/openspecs/windows_protocols/ms-mice/

mod control;

use std::collections::HashMap;
use std::net::SocketAddr;
use std::sync::Arc;

use bytes::Bytes;
use tokio::sync::{Mutex, mpsc, watch};
use uuid::Uuid;

use ferricast_core::{
    AdvertiseInfo, Advertiser, Codec, DeviceCapabilities, FerricastError, MdnsAdvertiser,
    MediaInfo, MediaPacket, MediaPuller, ReceiverProtocol, Result,
};

use crate::transport::mice::{MICE_CONTROL_PORT, MICE_SERVICE_TYPE};

pub use control::MiracastReceiverControl;

/// Where sources that arrived over Wi-Fi Direct are handed from the
/// advertiser, which forms the group, to the control session, which
/// connects to them.
#[derive(Debug, Clone)]
pub(crate) struct Rendezvous {
    arrivals: mpsc::UnboundedSender<SocketAddr>,
    waiting: Arc<Mutex<mpsc::UnboundedReceiver<SocketAddr>>>,
    /// The PIN a source pairing over Wi-Fi Direct has to be given.
    pins: watch::Sender<Option<String>>,
    /// The source whose session ended last.
    departures: watch::Sender<Option<SocketAddr>>,
}

impl Default for Rendezvous {
    fn default() -> Self {
        let (arrivals, waiting) = mpsc::unbounded_channel();
        Self {
            arrivals,
            waiting: Arc::new(Mutex::new(waiting)),
            pins: watch::Sender::default(),
            departures: watch::Sender::default(),
        }
    }
}

impl Rendezvous {
    /// Announces a source listening for RTSP at `rtsp`.
    #[cfg_attr(
        not(any(target_os = "linux", target_os = "windows")),
        expect(dead_code, reason = "only a Wi-Fi Direct path announces sources")
    )]
    fn announce(&self, rtsp: SocketAddr) {
        // The receiver lives as long as this handle does.
        let _ = self.arrivals.send(rtsp);
    }

    /// Shows the user the PIN to type on the source, or withdraws it.
    #[cfg_attr(
        not(any(target_os = "linux", target_os = "windows")),
        expect(dead_code, reason = "only a Wi-Fi Direct path pairs")
    )]
    fn offer(&self, pin: Option<String>) {
        self.pins.send_replace(pin);
    }

    /// The PINs offered from now on.
    fn pins(&self) -> watch::Receiver<Option<String>> {
        self.pins.subscribe()
    }

    /// Reports the session with the source at `rtsp` over. A source
    /// that came over Wi-Fi Direct leaves a group behind which only
    /// the side that formed it can take down.
    fn depart(&self, rtsp: SocketAddr) {
        self.departures.send_replace(Some(rtsp));
    }

    /// The sessions reported over from now on.
    #[cfg_attr(
        not(any(target_os = "linux", target_os = "windows")),
        expect(dead_code, reason = "only a Wi-Fi Direct path forms groups")
    )]
    fn departures(&self) -> watch::Receiver<Option<SocketAddr>> {
        self.departures.subscribe()
    }

    /// The next announced source. Cancellation safe.
    async fn next(&self) -> SocketAddr {
        match self.waiting.lock().await.recv().await {
            Some(rtsp) => rtsp,
            // Unreachable while `self` holds a sender.
            None => std::future::pending().await,
        }
    }
}

#[derive(Debug, Clone)]
pub struct MiracastReceiver {
    pub friendly_name: String,
    pub device_id: String,
    /// TCP port sources signal on over the LAN.
    pub bind_port: u16,
    #[cfg(any(target_os = "linux", target_os = "windows"))]
    pub pairing: crate::transport::p2p::PairingMode,
    #[cfg(target_os = "linux")]
    pub station: crate::transport::linux_p2p::StationLink,
    /// The UDP ports, first and last, the stream may be received on.
    pub media_ports: Option<(u16, u16)>,
    rendezvous: Rendezvous,
}

impl MiracastReceiver {
    #[must_use]
    pub fn new(friendly_name: impl Into<String>, device_id: impl Into<String>) -> Self {
        Self {
            friendly_name: friendly_name.into(),
            device_id: device_id.into(),
            bind_port: MICE_CONTROL_PORT,
            #[cfg(any(target_os = "linux", target_os = "windows"))]
            pairing: crate::transport::p2p::PairingMode::PushButton,
            #[cfg(target_os = "linux")]
            station: crate::transport::linux_p2p::StationLink::Keep,
            media_ports: None,
            rendezvous: Rendezvous::default(),
        }
    }

    /// Listens for sources on another port than 7250. Sources only
    /// look for the standard one unless they learn the port from the
    /// mDNS record.
    #[must_use]
    pub fn with_bind_port(mut self, port: u16) -> Self {
        self.bind_port = port;
        self
    }

    /// Receives the stream on a UDP port from `first` to `last`, so a
    /// firewall can let that range in. RTCP takes the port above the
    /// stream's, so the range should hold two. Any free port otherwise.
    #[must_use]
    pub const fn with_media_ports(mut self, first: u16, last: u16) -> Self {
        self.media_ports = Some((first, last));
        self
    }

    /// Override the Wi-Fi Direct WPS pairing mode (Linux and Windows).
    /// Default is Push-Button (no PIN). Set to
    /// [`PairingMode::DisplayPin`] when you want the GUI to display a
    /// PIN the sender types: the fixed one given on Linux, one Windows
    /// makes up for every pairing there.
    ///
    /// [`PairingMode::DisplayPin`]: crate::transport::p2p::PairingMode::DisplayPin
    #[cfg(any(target_os = "linux", target_os = "windows"))]
    #[must_use]
    pub fn with_pairing(mut self, mode: crate::transport::p2p::PairingMode) -> Self {
        self.pairing = mode;
        self
    }

    /// What to do with the Wi-Fi network while listening for Wi-Fi
    /// Direct sources (Linux only). The default keeps it; drivers
    /// that cannot run a group next to it need
    /// [`StationLink::Release`].
    ///
    /// Every Wi-Fi Direct client in the process follows the choice,
    /// since they share the radio.
    ///
    /// [`StationLink::Release`]: crate::transport::linux_p2p::StationLink::Release
    #[cfg(target_os = "linux")]
    #[must_use]
    pub fn with_station_link(mut self, station: crate::transport::linux_p2p::StationLink) -> Self {
        station.adopt();
        self.station = station;
        self
    }
}

impl Default for MiracastReceiver {
    fn default() -> Self {
        Self::new("Ferricast", Uuid::new_v4().to_string())
    }
}

impl ReceiverProtocol for MiracastReceiver {
    const PROTOCOL: &'static str = "miracast";
    const SUPPORTED_CODECS: &'static [Codec] = &[Codec::H264];

    type Advertiser = MiracastReceiverAdvertiser;
    type Control = MiracastReceiverControl;
    type Puller = MiracastPuller;

    fn create_advertiser(&self) -> Self::Advertiser {
        MiracastReceiverAdvertiser {
            daemon: None,
            fullname: None,
            device_id: None,
            #[cfg(any(target_os = "linux", target_os = "windows"))]
            p2p_task: None,
            #[cfg(any(target_os = "linux", target_os = "windows"))]
            pairing: self.pairing.clone(),
            #[cfg(target_os = "linux")]
            station: self.station,
            #[cfg(any(target_os = "linux", target_os = "windows"))]
            rendezvous: self.rendezvous.clone(),
        }
    }

    fn create_control(&self) -> Result<Self::Control> {
        Ok(MiracastReceiverControl::new(
            self.bind_port,
            self.media_ports,
            self.rendezvous.clone(),
        ))
    }

    fn create_puller(&self) -> Result<Self::Puller> {
        Ok(MiracastPuller)
    }

    fn advertise_info(&self) -> AdvertiseInfo {
        let mut txt = HashMap::new();
        txt.insert("mice".to_string(), "1".to_string());
        txt.insert("txtvers".to_string(), "1".to_string());
        txt.insert("fn".to_string(), self.friendly_name.clone());
        AdvertiseInfo {
            friendly_name: self.friendly_name.clone(),
            port: self.bind_port,
            capabilities: DeviceCapabilities {
                supported_codecs: vec![Codec::H264],
                max_width: Some(1920),
                max_height: Some(1080),
                max_fps: Some(60),
                ..DeviceCapabilities::default()
            },
            device_id: self.device_id.clone(),
            icon: Bytes::new(),
            txt,
        }
    }
}

pub struct MiracastReceiverAdvertiser {
    daemon: Option<mdns_sd::ServiceDaemon>,
    fullname: Option<String>,
    device_id: Option<String>,
    #[cfg(any(target_os = "linux", target_os = "windows"))]
    p2p_task: Option<tokio::task::JoinHandle<()>>,
    #[cfg(any(target_os = "linux", target_os = "windows"))]
    pairing: crate::transport::p2p::PairingMode,
    #[cfg(target_os = "linux")]
    station: crate::transport::linux_p2p::StationLink,
    #[cfg(any(target_os = "linux", target_os = "windows"))]
    rendezvous: Rendezvous,
}

impl Advertiser for MiracastReceiverAdvertiser {
    const PROTOCOL: &'static str = "miracast";

    async fn start(&mut self, info: AdvertiseInfo) -> Result<()> {
        let daemon = mdns_sd::ServiceDaemon::new()
            .map_err(|e| FerricastError::Receiver(format!("mdns-sd: {e}")))?;
        let host = crate::host_name();
        // Carry the stable per-device id in the TXT so the discovery
        // loop can short-circuit when it encounters our own record.
        let mut txt = info.txt.clone();
        txt.insert("id".to_string(), info.device_id.clone());
        // Windows only lists a sink found over mDNS that carries this
        // key (MS-MICE: a GUID that identifies the receiver).
        if let Ok(id) = Uuid::parse_str(&info.device_id) {
            txt.insert(
                "container_id".to_string(),
                format!("{{{}}}", id.hyphenated().to_string().to_uppercase()),
            );
        }
        let service = mdns_sd::ServiceInfo::new(
            MICE_SERVICE_TYPE,
            &info.friendly_name,
            &format!("{host}.local."),
            "",
            info.port,
            txt,
        )
        .map_err(|e| FerricastError::Receiver(format!("mdns service: {e}")))?
        .enable_addr_auto();
        let fullname = service.get_fullname().to_string();
        daemon
            .register(service)
            .map_err(|e| FerricastError::Receiver(format!("mdns register: {e}")))?;
        crate::self_filter::register(&info.device_id);
        self.daemon = Some(daemon);
        self.fullname = Some(fullname);
        self.device_id = Some(info.device_id.clone());

        #[cfg(any(target_os = "linux", target_os = "windows"))]
        {
            #[cfg(target_os = "linux")]
            let listening = self.listen_on_wifi_direct(info.friendly_name.clone()).await;
            #[cfg(target_os = "windows")]
            let listening = self.listen_on_wifi_direct(&info.friendly_name);
            match listening {
                Ok(handle) => self.p2p_task = Some(handle),
                Err(e) => tracing::warn!(
                    error = %e,
                    "miracast sink: not visible over Wi-Fi Direct, LAN sources can still connect"
                ),
            }
        }
        Ok(())
    }

    async fn stop(&mut self) -> Result<()> {
        if let (Some(daemon), Some(fullname)) = (self.daemon.take(), self.fullname.take()) {
            let _ = daemon.unregister(&fullname);
        }
        if let Some(id) = self.device_id.take() {
            crate::self_filter::unregister(&id);
        }
        #[cfg(any(target_os = "linux", target_os = "windows"))]
        if let Some(task) = self.p2p_task.take() {
            task.abort();
            self.rendezvous.offer(None);
        }
        Ok(())
    }

    fn is_running(&self) -> bool {
        self.daemon.is_some()
    }
}

#[cfg(target_os = "linux")]
impl MiracastReceiverAdvertiser {
    /// How long a source that joined our group gets to ask for an
    /// address.
    const SOURCE_ADDRESS_TIMEOUT: std::time::Duration = std::time::Duration::from_secs(30);

    /// Makes the sink visible to Wi-Fi Direct sources and, for every
    /// group one of them forms, brings the link up and announces the
    /// source to the control session.
    async fn listen_on_wifi_direct(
        &self,
        device_name: String,
    ) -> Result<tokio::task::JoinHandle<()>> {
        use crate::transport::dhcp::GroupLink;
        use crate::transport::linux_p2p::{GroupEvent, GroupStarted, LinuxP2pClient, LocalRole};

        let client = LinuxP2pClient::connect(LocalRole::Sink)
            .await
            .map_err(|e| FerricastError::Receiver(format!("wpa_supplicant: {e}")))?;
        let mut groups = client
            .listen_as_sink(&device_name, &self.pairing, self.station)
            .await
            .map_err(|e| FerricastError::Receiver(format!("Listen: {e}")))?;
        let rendezvous = self.rendezvous.clone();

        Ok(tokio::spawn(async move {
            // `client` lives in this task: the host advertises as a
            // sink for as long as it does.
            let mut link: Option<GroupLink> = None;
            let mut playing: Option<(GroupStarted, SocketAddr)> = None;
            let mut departures = rendezvous.departures();
            loop {
                let event = tokio::select! {
                    event = groups.recv() => match event {
                        Some(event) => event,
                        None => break,
                    },
                    Ok(()) = departures.changed() => {
                        let gone = *departures.borrow_and_update();
                        // A source may end the session and keep the
                        // group, or drop off it unannounced. Either
                        // way the sink stays out of every picker
                        // until the group is gone.
                        if let Some((group, _)) =
                            playing.take_if(|(_, source)| Some(*source) == gone)
                            && let Err(error) = client.leave(&group).await
                        {
                            tracing::debug!(%error, "miracast sink: Wi-Fi Direct group not left");
                        }
                        continue;
                    }
                };
                let (group, source_port) = match event {
                    GroupEvent::Started { group, source_port } => (group, source_port),
                    GroupEvent::Finished => {
                        link = None;
                        playing = None;
                        continue;
                    }
                    GroupEvent::Pin(pin) => {
                        rendezvous.offer(pin);
                        continue;
                    }
                };
                let up = async {
                    let ifname = client
                        .resolve_group_ifname(&group.interface_path)
                        .await
                        .map_err(|e| e.to_string())?;
                    client.warn_if_network_manager_owns(&ifname).await;
                    let mut link = GroupLink::bring_up(&ifname, group.role)
                        .await
                        .map_err(|e| e.to_string())?;
                    let source = link
                        .peer(Self::SOURCE_ADDRESS_TIMEOUT)
                        .await
                        .map_err(|e| e.to_string())?;
                    Ok::<_, String>((link, source))
                };
                match up.await {
                    Ok((up, source)) => {
                        tracing::info!(local = %up.local(), %source, role = ?group.role, "miracast sink: Wi-Fi Direct link up");
                        link = Some(up);
                        let rtsp = SocketAddr::new(source.into(), source_port);
                        playing = Some((group, rtsp));
                        rendezvous.announce(rtsp);
                    }
                    Err(error) => {
                        tracing::error!(%error, "miracast sink: no link on the Wi-Fi Direct group");
                        // Leaving it puts the sink back in the
                        // source's picker for another try.
                        if let Err(error) = client.leave(&group).await {
                            tracing::debug!(%error, "miracast sink: Wi-Fi Direct group not left");
                        }
                    }
                }
            }
            drop(link);
        }))
    }
}

#[cfg(target_os = "windows")]
impl MiracastReceiverAdvertiser {
    /// Makes the sink visible to Wi-Fi Direct sources and announces
    /// every source that connects to the control session. Windows
    /// brings the link up itself, addresses included.
    fn listen_on_wifi_direct(&self, device_name: &str) -> Result<tokio::task::JoinHandle<()>> {
        use crate::transport::p2p::LocalRole;
        use crate::transport::windows_p2p::{GroupEvent, WindowsP2pClient};

        let client = WindowsP2pClient::connect(LocalRole::Sink)
            .map_err(|e| FerricastError::Receiver(e.to_string()))?;
        let mut links = client
            .listen_as_sink(device_name, &self.pairing)
            .map_err(|e| FerricastError::Receiver(e.to_string()))?;
        let rendezvous = self.rendezvous.clone();

        Ok(tokio::spawn(async move {
            // `client` lives in this task: the host advertises as a
            // sink for as long as it does.
            let mut playing: Option<SocketAddr> = None;
            let mut departures = rendezvous.departures();
            loop {
                let event = tokio::select! {
                    event = links.recv() => match event {
                        Some(event) => event,
                        None => break,
                    },
                    Ok(()) = departures.changed() => {
                        let gone = *departures.borrow_and_update();
                        // A source may end the session and keep the
                        // connection. The sink takes no other source
                        // until it is closed.
                        if playing.take_if(|source| Some(*source) == gone).is_some() {
                            client.hang_up();
                        }
                        continue;
                    }
                };
                match event {
                    GroupEvent::Started {
                        addresses,
                        source_port,
                    } => {
                        let rtsp = SocketAddr::new(addresses.peer.into(), source_port);
                        tracing::info!(local = %addresses.local, source = %rtsp, "miracast sink: Wi-Fi Direct link up");
                        playing = Some(rtsp);
                        rendezvous.announce(rtsp);
                    }
                    GroupEvent::Finished => playing = None,
                    GroupEvent::Pin(pin) => rendezvous.offer(pin),
                }
            }
        }))
    }
}

impl MdnsAdvertiser for MiracastReceiverAdvertiser {
    const SERVICE_TYPE: &'static str = MICE_SERVICE_TYPE;
}

/// Miracast doesn't pull: the sink gets media pushed as a
/// [`PushedStream`](ferricast_core::PushedStream) embedded in a
/// [`MediaCommand::Push`](ferricast_core::MediaCommand::Push). The
/// trait still needs a type — this one errors on `open` so the manager
/// never accidentally kicks off a pull on it.
#[derive(Default, Clone)]
pub struct MiracastPuller;

impl MediaPuller for MiracastPuller {
    async fn open(&mut self, _spec: ferricast_core::PullSpec) -> Result<MediaInfo> {
        Err(FerricastError::Pull(
            "miracast is push-only: use the PushedStream from MediaCommand::Push".into(),
        ))
    }

    async fn next(&mut self) -> Result<MediaPacket> {
        Err(FerricastError::Pull("miracast puller is not used".into()))
    }

    async fn seek(&mut self, _position_us: u64) -> Result<()> {
        Err(FerricastError::Pull("miracast is not seekable".into()))
    }

    async fn close(&mut self) -> Result<()> {
        Ok(())
    }
}
