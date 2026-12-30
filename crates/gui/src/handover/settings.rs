//! Settings · Receiver while the ferricast service runs reception: the
//! tab shows the service's settings and its edits go to the service over
//! D-Bus, so what the user changes there takes effect.

use ferricast_dbus::{RECEIVER_INTERFACE, RECEIVER_OBJECT_PATH, ReceiverProxy, SERVICE_BUS_NAME};
use freya::radio::RadioStation;
use futures_util::StreamExt as _;
use std::sync::OnceLock;
use tokio::sync::mpsc;
use zbus::fdo::PropertiesProxy;
use zbus::proxy::CacheProperties;

use crate::config::layout::Layout;
use crate::config::{CacheKeep, CacheSize, Interval, Receiver, Reception, Settings, Waiting};
use crate::gallery::Source;
use crate::state::{AppChannel, AppState};

/// One edit of the settings: before and after.
type Edit = (Box<Settings>, Box<Settings>);

/// Edits for the service, while it runs.
static EDITS: OnceLock<mpsc::UnboundedSender<Edit>> = OnceLock::new();

/// Hand an edit of the settings to the service, if it runs reception.
pub fn push(old: &Settings, new: &Settings) {
    if super::handed_over()
        && let Some(edits) = EDITS.get()
    {
        let _ = edits.send((Box::new(old.clone()), Box::new(new.clone())));
    }
}

/// Keep the settings in `station` on the service's and hand it the edits,
/// for as long as the app runs. Runs on the UI thread.
pub async fn follow(bus: zbus::Connection, mut station: RadioStation<AppState, AppChannel>) {
    let (sender, mut edits) = mpsc::unbounded_channel();
    if EDITS.set(sender).is_err() {
        return;
    }
    let mut service = super::follow_service();
    loop {
        if *service.borrow_and_update()
            && let Err(e) = mirror(&bus, &mut station, &mut edits, &mut service).await
        {
            tracing::warn!(%e, "ferricast service settings not followed");
        }
        // Nothing to hand edits to: they apply here only.
        tokio::select! {
            changed = service.changed() => if changed.is_err() { return },
            _ = edits.recv() => {}
        }
    }
}

/// Mirror the service until it goes away.
async fn mirror(
    bus: &zbus::Connection,
    station: &mut RadioStation<AppState, AppChannel>,
    edits: &mut mpsc::UnboundedReceiver<Edit>,
    service: &mut tokio::sync::watch::Receiver<bool>,
) -> zbus::Result<()> {
    let receiver = ReceiverProxy::builder(bus)
        .cache_properties(CacheProperties::No)
        .build()
        .await?;
    let properties = PropertiesProxy::builder(bus)
        .destination(SERVICE_BUS_NAME)?
        .path(RECEIVER_OBJECT_PATH)?
        .build()
        .await?;
    let mut announced = properties.receive_properties_changed().await?;
    pull(&receiver, station).await?;
    loop {
        tokio::select! {
            changed = service.changed() => {
                if changed.is_err() || !*service.borrow_and_update() {
                    return Ok(());
                }
            }
            Some(change) = announced.next() => {
                if change.args().is_ok_and(|a| a.interface_name() == RECEIVER_INTERFACE) {
                    pull(&receiver, station).await?;
                }
            }
            Some((old, new)) = edits.recv() => {
                if let Err(e) = send(&receiver, &old, &new).await {
                    tracing::warn!(%e, "setting not handed to the ferricast service");
                    pull(&receiver, station).await?;
                }
            }
        }
    }
}

/// What Settings · Receiver shows, as the service has it.
struct Remote {
    receiver: Receiver,
    reception: Reception,
}

impl Remote {
    async fn fetch(
        service: &ReceiverProxy<'_>,
        mut receiver: Receiver,
        mut reception: Reception,
    ) -> zbus::Result<Self> {
        receiver.display_name = service.display_name().await?;
        receiver.advertise_airplay = service.airplay().await?;
        receiver.advertise_chromecast = service.chromecast().await?;
        receiver.advertise_miracast = service.miracast().await?;
        receiver.airplay_pin = service.airplay_pin().await?;
        receiver.advertise_video = service.airplay_video().await?;
        receiver.confirm_incoming = service.confirm_incoming().await?;
        receiver.amoled = service.amoled().await?;
        reception.monitor = Some(service.reception_monitor().await?).filter(|m| !m.is_empty());
        reception.open_at_start = service.reception_open_at_start().await?;
        reception.waiting = Waiting::from(service.reception_waiting().await?);
        reception.interval = Interval::from(i64::from(service.reception_interval().await?));
        reception.shuffle = service.reception_shuffle().await?;
        reception.video_sound = service.reception_video_sound().await?;
        reception.cache_size = CacheSize::from(i64::from(service.gallery_cache_size().await?));
        reception.cache_keep = CacheKeep::from(i64::from(service.gallery_cache_days().await?));
        if let Some(sources) = parse::<Vec<Source>>(&service.gallery_sources().await?) {
            reception.sources = sources;
        }
        if let Some(layout) = parse::<Layout>(&service.gallery_layout().await?) {
            reception.gallery_layout = layout;
        }
        if let Some(layout) = parse::<Layout>(&service.clock_layout().await?) {
            reception.clock_layout = layout;
        }
        Ok(Self {
            receiver,
            reception,
        })
    }
}

fn parse<T: serde::de::DeserializeOwned>(json: &str) -> Option<T> {
    serde_json::from_str(json)
        .inspect_err(|e| tracing::warn!("ferricast service setting unreadable: {e}"))
        .ok()
}

fn json(value: &impl serde::Serialize) -> zbus::Result<String> {
    serde_json::to_string(value).map_err(|e| zbus::Error::Failure(e.to_string()))
}

/// Show the service's settings in the tab.
async fn pull(
    service: &ReceiverProxy<'_>,
    station: &mut RadioStation<AppState, AppChannel>,
) -> zbus::Result<()> {
    let current = station.peek().settings.clone().unwrap_or_default();
    let remote = Remote::fetch(service, current.receiver, current.reception).await?;
    tracing::debug!(
        name = %remote.receiver.display_name,
        "Settings · Receiver shows the ferricast service's settings"
    );
    let mut state = station.write_channel(AppChannel::Settings);
    let settings = state.settings.get_or_insert_with(Settings::default);
    settings.receiver = remote.receiver;
    settings.reception = remote.reception;
    Ok(())
}

/// Hand the service what an edit changed of what it runs.
async fn send(service: &ReceiverProxy<'_>, old: &Settings, new: &Settings) -> zbus::Result<()> {
    let (r, n) = (&old.receiver, &new.receiver);
    if r.display_name != n.display_name {
        service.set_display_name(&n.display_name).await?;
    }
    if r.advertise_airplay != n.advertise_airplay {
        service.set_airplay(n.advertise_airplay).await?;
    }
    if r.advertise_chromecast != n.advertise_chromecast {
        service.set_chromecast(n.advertise_chromecast).await?;
    }
    if r.advertise_miracast != n.advertise_miracast {
        service.set_miracast(n.advertise_miracast).await?;
    }
    if r.airplay_pin != n.airplay_pin {
        service.set_airplay_pin(n.airplay_pin).await?;
    }
    if r.advertise_video != n.advertise_video {
        service.set_airplay_video(n.advertise_video).await?;
    }
    if r.confirm_incoming != n.confirm_incoming {
        service.set_confirm_incoming(n.confirm_incoming).await?;
    }
    if r.amoled != n.amoled {
        service.set_amoled(n.amoled).await?;
    }
    let (r, n) = (&old.reception, &new.reception);
    if r.monitor != n.monitor {
        service
            .set_reception_monitor(n.monitor.as_deref().unwrap_or_default())
            .await?;
    }
    if r.open_at_start != n.open_at_start {
        service.set_reception_open_at_start(n.open_at_start).await?;
    }
    if r.waiting != n.waiting {
        service.set_reception_waiting(n.waiting.into()).await?;
    }
    if r.interval != n.interval {
        service.set_reception_interval(wire(n.interval)).await?;
    }
    if r.shuffle != n.shuffle {
        service.set_reception_shuffle(n.shuffle).await?;
    }
    if r.video_sound != n.video_sound {
        service.set_reception_video_sound(n.video_sound).await?;
    }
    if r.cache_size != n.cache_size {
        service.set_gallery_cache_size(wire(n.cache_size)).await?;
    }
    if r.cache_keep != n.cache_keep {
        service.set_gallery_cache_days(wire(n.cache_keep)).await?;
    }
    if r.sources != n.sources {
        service.set_gallery_sources(&json(&n.sources)?).await?;
    }
    if r.gallery_layout != n.gallery_layout {
        service
            .set_gallery_layout(&json(&n.gallery_layout)?)
            .await?;
    }
    if r.clock_layout != n.clock_layout {
        service.set_clock_layout(&json(&n.clock_layout)?).await?;
    }
    Ok(())
}

/// A setting with a few allowed numbers, as the wire carries it.
fn wire(value: impl Into<i64>) -> u32 {
    u32::try_from(value.into()).unwrap_or(0)
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Run inside `dbus-run-session` with `ferricast-service` on the bus.
    #[tokio::test]
    #[ignore = "needs ferricast-service on the session bus"]
    async fn edits_reach_the_service_and_come_back() {
        let bus = zbus::Connection::session().await.unwrap();
        let service = ReceiverProxy::builder(&bus)
            .cache_properties(CacheProperties::No)
            .build()
            .await
            .unwrap();
        let old = Settings::default();
        let mut new = old.clone();
        new.receiver.display_name = "Studio".to_owned();
        new.receiver.amoled = true;
        new.receiver.advertise_miracast = false;
        new.reception.waiting = Waiting::Clock;
        new.reception.cache_keep = CacheKeep::Forever;
        new.reception.monitor = Some("HDMI-A-1".to_owned());
        new.reception.clock_layout = Layout {
            elements: Vec::new(),
        };
        send(&service, &old, &new).await.unwrap();

        let back = Remote::fetch(&service, old.receiver.clone(), old.reception.clone())
            .await
            .unwrap();
        assert_eq!(back.receiver, new.receiver);
        assert_eq!(back.reception, new.reception);
    }
}
