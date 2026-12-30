//! Handles every window gets as a root context: the stream manager, the
//! persisted stores and the shared state station.

use std::sync::Arc;

use ferricast::prelude::*;
use freya::radio::RadioStation;
use uuid::Uuid;

use crate::config::SettingsStore;
use crate::library::LibraryStore;
use crate::state::{AppChannel, AppState};

/// The manager shared by the windows, the tray and, on Linux, the D-Bus
/// service. Stream and discovery calls take the read lock; the write
/// lock is only for receiver start-up and shutdown.
pub type SharedManager = Arc<tokio::sync::RwLock<StreamManager>>;

#[derive(Clone)]
pub struct Services {
    pub manager: SharedManager,
    pub station: RadioStation<AppState, AppChannel>,
    pub settings: Option<SettingsStore>,
    pub library: Option<LibraryStore>,
}

impl PartialEq for Services {
    fn eq(&self, other: &Self) -> bool {
        Arc::ptr_eq(&self.manager, &other.manager)
    }
}

impl Services {
    /// Write the library as it is now. Runs on the tokio runtime.
    pub fn persist_library(&self) {
        let Some(store) = self.library.clone() else {
            return;
        };
        let library = self.station.peek().library.clone();
        queue_save(async move { store.save(&library).await });
    }

    /// Write the settings as they are now.
    pub fn persist_settings(&self) {
        let Some(store) = self.settings.clone() else {
            return;
        };
        let Some(settings) = self.station.peek().settings.clone() else {
            return;
        };
        queue_save(async move { store.save(&settings).await });
    }

    /// Stop (or cancel the start of) a device's stream.
    pub fn stop_stream(&self, device_id: Uuid) {
        let manager = self.manager.clone();
        tokio::spawn(async move {
            if let Err(e) = manager.read().await.stop_stream(device_id).await {
                tracing::warn!(%e, ?device_id, "stop_stream");
            }
        });
    }

    /// Stop every stream this process runs (tray `Stop`, hotkey).
    pub fn stop_all(&self) {
        let manager = self.manager.clone();
        tokio::spawn(async move { manager.read().await.stop_all_streams().await });
    }

    /// Accept or reject a sender waiting on the receiver screen. The card
    /// goes at once; the manager confirms with its own events.
    pub fn answer_incoming(&self, receiver_id: Uuid, decision: ferricast::IncomingDecision) {
        let mut station = self.station;
        station
            .write_channel(AppChannel::Receiver)
            .receiver
            .incoming
            .retain(|r| r.receiver_id != receiver_id);
        let manager = self.manager.clone();
        tokio::spawn(async move {
            if !manager.read().await.answer_incoming(receiver_id, decision) {
                tracing::debug!(%receiver_id, "incoming cast already gone");
            }
        });
    }

    /// End a receiver session from this side (the live screen's Stop).
    pub fn stop_receiver_session(&self, receiver_id: Uuid) {
        let manager = self.manager.clone();
        tokio::spawn(async move {
            if !manager.read().await.stop_receiver_session(receiver_id) {
                tracing::debug!(%receiver_id, "receiver session already gone");
            }
        });
    }

    /// Whether new senders wait for the user's Accept/Reject (Settings ·
    /// Receiver). Applies to the next sender.
    pub fn set_confirm_incoming(&self, confirm: bool) {
        let window = confirm.then_some(crate::receiver::CONFIRM_WINDOW);
        let manager = self.manager.clone();
        tokio::spawn(async move { manager.read().await.set_incoming_confirmation(window) });
    }

    /// Open (or bring back) the fullscreen receiver screen.
    pub fn open_receiver_screen(&self) {
        crate::receiver::show_screen(&self.station);
    }

    /// Open the receiver screen (if it is not) with its editor.
    pub fn edit_reception_screen(&self) {
        let mut station = self.station;
        station.write_channel(AppChannel::Receiver).receiver.edit =
            Some(crate::receiver::editor::Request::default());
        crate::receiver::show_screen(&self.station);
    }
}

/// The last write queued to the stores. A store write rewrites a whole
/// file once per key, so it takes a while: writes run one at a time, in
/// order, and the process waits for them before it exits.
static LAST_SAVE: std::sync::Mutex<Option<tokio::task::JoinHandle<()>>> =
    std::sync::Mutex::new(None);

fn queue_save(save: impl Future<Output = ()> + Send + 'static) {
    let mut last = LAST_SAVE
        .lock()
        .unwrap_or_else(std::sync::PoisonError::into_inner);
    let previous = last.take();
    *last = Some(tokio::spawn(async move {
        if let Some(previous) = previous {
            let _ = previous.await;
        }
        save.await;
    }));
}

/// Wait for every queued store write to land.
pub async fn flush_saves() {
    let last = LAST_SAVE
        .lock()
        .unwrap_or_else(std::sync::PoisonError::into_inner)
        .take();
    if let Some(last) = last
        && let Err(e) = last.await
    {
        tracing::warn!(%e, "a settings write did not finish");
    }
}

/// Give a new top-level window the shared state and services, so its
/// components read the same theme and data as the main window.
#[must_use]
pub fn app_window(config: freya::prelude::WindowConfig) -> freya::prelude::WindowConfig {
    let globals = freya::prelude::GlobalContexts::get();
    let services = globals.get_context::<Services>();
    config
        .with_root_context(services.station)
        .with_root_context(services)
}

impl Services {
    /// Services of the running app, from any code on the UI thread.
    #[must_use]
    pub fn get() -> Self {
        freya::prelude::GlobalContexts::get().get_context::<Self>()
    }

    /// Palette of the user's theme, for window backgrounds set before
    /// any component renders.
    #[must_use]
    pub fn palette(&self) -> crate::theme::Palette {
        {
            let state = self.station.peek();
            crate::theme::resolve(state.theme, state.os_dark).palette()
        }
    }
}
