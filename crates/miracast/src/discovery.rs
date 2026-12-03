//! Miracast sink discovery.
//!
//! Sinks reachable over the network announce `_display._tcp.local.`
//! (Miracast over Infrastructure). On Linux the Wi-Fi Direct peers
//! the supplicant sees are added to the same [`DiscoveryEvent`]
//! channel, so the device picker does not care how a sink is reached.

use std::collections::HashMap;
use std::sync::Arc;

use tokio::sync::{Mutex, mpsc};
use uuid::Uuid;

use ferricast_core::{
    Codec, Device, DeviceAddresses, DeviceCapabilities, Discovery, DiscoveryEvent, FerricastError,
    MdnsDiscovery, Result,
};

use crate::transport::mice::MICE_SERVICE_TYPE;

#[cfg(target_os = "linux")]
use crate::transport::linux_p2p::{DiscoveredPeer, LinuxP2pClient, LocalRole, PeerEvent};

#[derive(Default)]
pub struct MiracastDiscovery {
    running: Arc<Mutex<Option<tokio::task::JoinHandle<()>>>>,
    #[cfg(target_os = "linux")]
    p2p_task: Arc<Mutex<Option<tokio::task::JoinHandle<()>>>>,
}

impl MiracastDiscovery {
    #[must_use]
    pub fn new() -> Self {
        Self::default()
    }

    /// A sink as the picker lists it. What it really supports is only
    /// known once the session negotiates.
    fn sink(name: String, addresses: DeviceAddresses, metadata: HashMap<String, String>) -> Device {
        Device {
            id: Uuid::new_v4(),
            name,
            protocol: "miracast",
            protocol_icon: bytes::Bytes::new(),
            addresses,
            model: None,
            capabilities: DeviceCapabilities {
                supported_codecs: vec![Codec::H264],
                max_width: Some(1920),
                max_height: Some(1080),
                max_fps: Some(30),
                ..DeviceCapabilities::default()
            },
            metadata,
        }
    }
}

impl MdnsDiscovery for MiracastDiscovery {
    const SERVICE_TYPE: &'static str = MICE_SERVICE_TYPE;
}

impl Discovery for MiracastDiscovery {
    const PROTOCOL: &'static str = "miracast";

    async fn start(&mut self, tx: mpsc::Sender<DiscoveryEvent>) -> Result<()> {
        let daemon = mdns_sd::ServiceDaemon::new()
            .map_err(|e| FerricastError::Discovery(format!("mdns-sd: {e}")))?;
        let receiver = daemon
            .browse(Self::SERVICE_TYPE)
            .map_err(|e| FerricastError::Discovery(format!("browse: {e}")))?;
        let running = Arc::clone(&self.running);
        let tx_mdns = tx.clone();
        let handle = tokio::spawn(async move {
            let tx = tx_mdns;
            let mut listed: HashMap<String, Uuid> = HashMap::new();
            while let Ok(event) = receiver.recv_async().await {
                match event {
                    mdns_sd::ServiceEvent::ServiceResolved(service) => {
                        // Self-filter: a receiver advertiser in this
                        // same process registers its `id` here; skip
                        // records that match so the GUI picker doesn't
                        // list ourselves.
                        if let Some(id) = service.get_properties().get_property_val_str("id")
                            && crate::self_filter::contains(id)
                        {
                            tracing::debug!(id = %id, "miracast: skipping self-advertised sink");
                            continue;
                        }
                        let fullname = service.get_fullname().to_string();
                        if listed.contains_key(&fullname) {
                            continue;
                        }
                        let Some(addresses) = DeviceAddresses::from_mdns(&service) else {
                            tracing::debug!(name = %fullname, "miracast: no usable address");
                            continue;
                        };
                        // Our own receivers carry a friendly name;
                        // Windows only has the instance name.
                        let name = service
                            .get_properties()
                            .get_property_val_str("fn")
                            .map_or_else(
                                || {
                                    fullname
                                        .strip_suffix(Self::SERVICE_TYPE)
                                        .unwrap_or(&fullname)
                                        .trim_end_matches('.')
                                        .to_string()
                                },
                                str::to_string,
                            );
                        let device = Self::sink(name, addresses, HashMap::new());
                        listed.insert(fullname, device.id);
                        if tx.send(DiscoveryEvent::DeviceFound(device)).await.is_err() {
                            break;
                        }
                    }
                    mdns_sd::ServiceEvent::ServiceRemoved(_, fullname) => {
                        if let Some(id) = listed.remove(&fullname)
                            && tx.send(DiscoveryEvent::DeviceLost(id)).await.is_err()
                        {
                            break;
                        }
                    }
                    _ => {}
                }
            }
            let mut slot = running.lock().await;
            *slot = None;
        });
        let mut slot = self.running.lock().await;
        *slot = Some(handle);
        drop(slot);

        #[cfg(target_os = "linux")]
        {
            if let Err(e) = self.start_linux_p2p(tx.clone()).await {
                tracing::warn!(error = %e, "miracast p2p: Wi-Fi Direct discovery disabled");
            }
        }
        #[cfg(not(target_os = "linux"))]
        drop(tx);
        Ok(())
    }

    async fn stop(&mut self) -> Result<()> {
        let mut slot = self.running.lock().await;
        if let Some(handle) = slot.take() {
            handle.abort();
        }
        #[cfg(target_os = "linux")]
        {
            let mut p2p = self.p2p_task.lock().await;
            if let Some(h) = p2p.take() {
                h.abort();
            }
        }
        Ok(())
    }

    fn is_running(&self) -> bool {
        self.running
            .try_lock()
            .map(|slot| slot.is_some())
            .unwrap_or(true)
    }
}

#[cfg(target_os = "linux")]
impl MiracastDiscovery {
    async fn start_linux_p2p(&self, tx: mpsc::Sender<DiscoveryEvent>) -> Result<()> {
        let client = LinuxP2pClient::connect(LocalRole::Source)
            .await
            .map_err(|e| FerricastError::Discovery(format!("wpa_supplicant: {e}")))?;
        let mut peers = client
            .start_discovery()
            .await
            .map_err(|e| FerricastError::Discovery(format!("wpa_supplicant Find: {e}")))?;
        let handle = tokio::spawn(async move {
            // The host advertises as a source for as long as the
            // client lives.
            let _client = client;
            let mut listed: HashMap<String, Uuid> = HashMap::new();
            while let Some(event) = peers.recv().await {
                let event = match event {
                    PeerEvent::Found(peer) => {
                        if !peer.is_sink() || listed.contains_key(&peer.path) {
                            continue;
                        }
                        let Some(device) = Self::p2p_sink(&peer) else {
                            continue;
                        };
                        listed.insert(peer.path, device.id);
                        DiscoveryEvent::DeviceFound(device)
                    }
                    PeerEvent::Lost(path) => match listed.remove(&path) {
                        Some(id) => DiscoveryEvent::DeviceLost(id),
                        None => continue,
                    },
                };
                if tx.send(event).await.is_err() {
                    break;
                }
            }
        });
        *self.p2p_task.lock().await = Some(handle);
        Ok(())
    }

    /// A Wi-Fi Direct peer has no address until a group forms; the
    /// session finds it again through the supplicant path in the
    /// metadata.
    fn p2p_sink(peer: &DiscoveredPeer) -> Option<Device> {
        let unreachable = std::net::SocketAddr::from((
            std::net::Ipv4Addr::UNSPECIFIED,
            crate::transport::mice::WFD_RTSP_PORT,
        ));
        let addresses = DeviceAddresses::ranked(
            std::iter::once(unreachable),
            &ferricast_core::net::local_ipv4_subnets(),
        )?;
        let mut metadata = HashMap::new();
        metadata.insert("p2p_peer_path".to_string(), peer.path.clone());
        metadata.insert(
            "mac".to_string(),
            peer.address
                .iter()
                .map(|b| format!("{b:02x}"))
                .collect::<Vec<_>>()
                .join(":"),
        );
        Some(Self::sink(peer.name.clone(), addresses, metadata))
    }
}
