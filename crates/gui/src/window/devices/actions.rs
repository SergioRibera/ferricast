//! What the row buttons, the `⋯` menu and the shortcuts do. Each runs
//! from UI-thread code (handlers, tasks) through [`Services::get`].

use freya::prelude::{Platform, spawn_in_window};
use uuid::Uuid;

use super::manual;
use super::model::RowModel;
use crate::library::{DeviceKey, ManualDevice};
use crate::services::Services;
use crate::state::{AppChannel, CastContent, NoticeLevel};

/// Cast to `device_id` as it is set to: audio only right away, or the
/// screen once a source is picked.
pub fn cast(device_id: Uuid) {
    let content = Services::get().station.peek().default_content(device_id);
    start_cast(device_id, content);
}

/// Cast only the system sound to `device_id`, whatever it is set to.
pub fn cast_audio_only(device_id: Uuid) {
    start_cast(device_id, CastContent::AudioOnly);
}

fn start_cast(device_id: Uuid, content: CastContent) {
    let services = Services::get();
    // Rooted in the window so the picker's wait outlives the row that
    // asked (the row can unmount while the picker is open).
    spawn_in_window(async move {
        let mut station = services.station;
        crate::picker::start_cast(
            Platform::get(),
            services.manager.clone(),
            device_id,
            content,
            move |message| {
                station.write_channel(AppChannel::Notices).notify(
                    NoticeLevel::Error,
                    message,
                    Some(device_id),
                );
            },
        );
    });
}

/// Stop the stream of `device_id`, or cancel its start.
pub fn stop(device_id: Uuid) {
    Services::get().stop_stream(device_id);
}

/// Raise a notice not tied to a stream.
pub fn notify(level: NoticeLevel, text: impl Into<String>, device: Option<Uuid>) {
    let mut station = Services::get().station;
    station
        .write_channel(AppChannel::Notices)
        .notify(level, text, device);
}

/// Change the library entry of `row` and save.
fn edit_known(row: &RowModel, edit: impl FnOnce(&mut crate::library::KnownDevice)) {
    let services = Services::get();
    let mut station = services.station;
    {
        let mut state = station.write_channel(AppChannel::Library);
        edit(state.library.known_mut(&row.key, &row.name, &row.protocol));
    }
    station.write_channel(AppChannel::Devices);
    services.persist_library();
}

pub fn toggle_pinned(row: &RowModel) {
    edit_known(row, |k| k.pinned = !k.pinned);
}

pub fn toggle_audio_only(row: &RowModel) {
    edit_known(row, |k| k.audio_only = !k.audio_only);
}

/// Rename `row`; an empty or unchanged name drops the alias.
pub fn rename(row: &RowModel, alias: &str) {
    let alias = alias.trim();
    let name = row.name.clone();
    edit_known(row, |k| {
        k.alias = (!alias.is_empty() && alias != name).then(|| alias.to_owned());
    });
}

/// Make `row` the default device, or clear it when it already is.
pub fn toggle_default(row: &RowModel) {
    let services = Services::get();
    let mut station = services.station;
    {
        let mut state = station.write_channel(AppChannel::Library);
        let key = row.key.clone();
        state.library.known_mut(&row.key, &row.name, &row.protocol);
        state.library.default_device = if state.library.default_device.as_ref() == Some(&key) {
            None
        } else {
            Some(key)
        };
    }
    station.write_channel(AppChannel::Devices);
    services.persist_library();
}

/// Forget what the library knows about `row`. A hand-added entry is
/// also removed from the manager; a discovered device stays listed.
pub fn forget(row: &RowModel) {
    let services = Services::get();
    let mut station = services.station;
    let manual = row.manual.as_ref().map(|m| m.id);
    {
        let mut state = station.write_channel(AppChannel::Library);
        state.library.forget(&row.key);
        if let Some(id) = manual {
            state.library.manual.retain(|m| m.id != id);
        }
    }
    station.write_channel(AppChannel::Devices);
    services.persist_library();
    if let Some(id) = manual {
        let manager = services.manager.clone();
        tokio::spawn(async move {
            manager.read().await.remove_device(id).await;
        });
    }
}

/// Save a new hand-added entry and try to reach it.
pub fn add_manual(entry: ManualDevice) {
    let services = Services::get();
    let mut station = services.station;
    station
        .write_channel(AppChannel::Library)
        .library
        .manual
        .push(entry.clone());
    station.write_channel(AppChannel::Devices);
    services.persist_library();
    reach_manual(entry, false);
}

/// Resolve and probe a hand-added entry again; with `then_cast`, open
/// the picker once it answers. Failures become a notice.
pub fn reach_manual(entry: ManualDevice, then_cast: bool) {
    let services = Services::get();
    let mut station = services.station;
    if !station
        .write_channel(AppChannel::Devices)
        .connecting
        .insert(entry.id)
    {
        return;
    }
    spawn_in_window(async move {
        let host = entry.host.clone();
        let id = entry.id;
        let manager = services.manager.clone();
        let task = tokio::spawn(async move { manual::connect(&manager, &entry).await });
        let outcome = task.await;
        station
            .write_channel(AppChannel::Devices)
            .connecting
            .remove(&id);
        match outcome {
            Ok(Ok(device)) if then_cast => cast(device.id),
            Ok(Ok(_)) => {}
            Ok(Err(e)) => notify(
                NoticeLevel::Warning,
                format!("{host} can't be reached: {e}"),
                None,
            ),
            Err(e) => tracing::warn!(%e, "manual device probe task"),
        }
    });
}

/// A paired device that discovery does not see cannot be cast to.
pub fn unreachable(key: &DeviceKey, title: &str) {
    tracing::info!(key = %key.0, "cast to an offline paired device");
    notify(
        NoticeLevel::Warning,
        format!("{title} can't be reached. Turn it on or join its network."),
        None,
    );
}
