//! Reception belongs to one process per host. While the receiver
//! service (`ferricast-service`) owns its bus name, the desktop app
//! keeps its own receivers off; they would fight over the ports, the
//! mDNS names and the Wi-Fi Direct radio. When the service goes away
//! the desktop app takes reception back, as its settings ask.

use std::sync::LazyLock;
use std::sync::atomic::{AtomicBool, Ordering};
use std::time::Duration;

use ferricast_dbus::SERVICE_BUS_NAME;
use futures_util::StreamExt as _;
use tokio::sync::watch;
use zbus::fdo::DBusProxy;
use zbus::names::BusName;

use crate::services::SharedManager;

pub mod settings;

/// Whether the ferricast service runs reception now.
static HANDED_OVER: LazyLock<watch::Sender<bool>> = LazyLock::new(|| watch::Sender::new(false));

/// Whether the ferricast service runs reception now, so this process
/// must leave its receivers off.
pub fn handed_over() -> bool {
    *HANDED_OVER.borrow()
}

/// Record whether the service runs reception; whether that changed.
fn set_handed_over(present: bool) -> bool {
    HANDED_OVER.send_replace(present) != present
}

/// Follow whether the service runs reception.
fn follow_service() -> watch::Receiver<bool> {
    HANDED_OVER.subscribe()
}

/// Start the receivers when `wanted` and nothing else runs reception,
/// then follow the ferricast service for the life of the process.
pub async fn run(manager: SharedManager, bus: zbus::Connection, wanted: bool) {
    set_wanted(wanted);
    let watched = async {
        let dbus = DBusProxy::new(&bus).await?;
        let mut owners = dbus
            .receive_name_owner_changed_with_args(&[(0, SERVICE_BUS_NAME)])
            .await?;
        let name = BusName::try_from(SERVICE_BUS_NAME)?;
        let present = dbus.name_has_owner(name).await?;
        set_handed_over(present);
        if present {
            tracing::info!("the ferricast service runs reception; receivers stay off here");
        } else if wanted {
            start(&manager).await;
        }
        while let Some(change) = owners.next().await {
            let present = change.args()?.new_owner().is_some();
            if !set_handed_over(present) {
                continue;
            }
            if present {
                tracing::info!("the ferricast service took over reception");
                stop(&manager).await;
            } else if wanted_now() {
                tracing::info!("the ferricast service is gone; taking reception back");
                start(&manager).await;
            }
        }
        Ok::<_, zbus::Error>(())
    };
    if let Err(e) = watched.await {
        tracing::warn!(%e, "ferricast service not followed");
        if wanted && !handed_over() {
            start(&manager).await;
        }
    }
}

/// Mirror of Settings · General "start receiver", kept by the window.
static WANTED: AtomicBool = AtomicBool::new(true);

/// Whether the settings ask for reception, as they are now.
fn wanted_now() -> bool {
    WANTED.load(Ordering::Relaxed)
}

/// Record whether the settings ask for reception.
pub fn set_wanted(wanted: bool) {
    WANTED.store(wanted, Ordering::Relaxed);
}

async fn start(manager: &SharedManager) {
    match manager.write().await.start_receivers().await {
        Ok(()) => tracing::info!("Receivers advertising on the LAN"),
        Err(e) => tracing::error!(%e, "Failed to start receivers"),
    }
}

async fn stop(manager: &SharedManager) {
    if let Err(e) = manager.write().await.stop_receivers().await {
        tracing::warn!(%e, "receivers not stopped for the ferricast service");
    }
}

/// For the service: give a desktop app that runs reception a moment to
/// let go once it sees the service's name, before binding the ports.
pub async fn let_desktop_release(bus: &zbus::Connection) {
    const RELEASE: Duration = Duration::from_secs(2);
    let desktop = async {
        let dbus = DBusProxy::new(bus).await?;
        let name = BusName::try_from(ferricast_dbus::BUS_NAME)?;
        Ok::<_, zbus::Error>(dbus.name_has_owner(name).await?)
    };
    if desktop.await.unwrap_or(false) {
        tracing::info!("the desktop app is running; waiting for it to release reception");
        tokio::time::sleep(RELEASE).await;
    }
}
