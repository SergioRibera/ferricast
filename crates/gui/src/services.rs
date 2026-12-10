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
        tokio::spawn(async move { store.save(&library).await });
    }

    /// Write the settings as they are now.
    pub fn persist_settings(&self) {
        let Some(store) = self.settings.clone() else {
            return;
        };
        let Some(settings) = self.station.peek().settings.clone() else {
            return;
        };
        tokio::spawn(async move { store.save(&settings).await });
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
        crate::theme::resolve(self.station.peek().theme, false).palette()
    }
}
