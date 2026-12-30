//! Bootstraps the istmo runtime the GUI uses for persisted settings and
//! for "Open at login".
//!
//! Creates an inline runtime, registers the desktop hosts
//! ([`DesktopDataStoreFactory`] for key / value persistence,
//! [`DesktopAutostart`] for login integration and [`DesktopFilePicker`]
//! for file dialogs) and stays available over the lifetime of the
//! process through a one-shot `OnceLock`.
//!
//! Headless subcommands (`list`, `stream`, `stop`, `discover`, `cast`)
//! do not need this: only the window + daemon modes call [`start`].

// Wired into main.rs by the Settings pass in a later change; the module
// stays reachable in the meantime.
#![allow(
    dead_code,
    reason = "surface is wired into main.rs by the Settings integration pass"
)]

use std::sync::{Arc, OnceLock};

use istmo_autostart::{
    AutostartConfig, AutostartHost, AutostartPublisher, DesktopAutostart, LaunchReason,
    LaunchReasonClient,
};
use istmo_core::{Runtime, RuntimeConfig, RuntimeInit};
use istmo_data_store::{DataStoreHost, DesktopDataStoreFactory};
use istmo_file_picker::{DesktopFilePicker, FilePickerHost};
use istmo_notifications::{DesktopNotifications, NotificationsHost};
use istmo_plugins::theme_preference::{ColorScheme, ThemePreferenceClient};
use istmo_plugins::theme_preference_publisher::ThemePreferencePublisher;

/// `[app] id` in `istmo.toml`: the autostart plugin reads it to name the
/// desktop entry, `LaunchAgent` or Run-key value it writes.
pub const APP_ID: &str = "rs.sergioribera.ferricast";

/// The CLI argument the autostart manifest appends to the login
/// command, used in `main` to decide whether to open to the tray.
pub const AUTOSTART_MARKER: &str = "--autostart";

/// The process-wide istmo runtime.
static RUNTIME: OnceLock<Arc<Runtime>> = OnceLock::new();

/// What the runtime bootstrap hands back to the caller.
#[derive(Debug)]
pub struct Started {
    /// Shared runtime handle (kept alive by `RUNTIME` + this struct).
    pub runtime: Arc<Runtime>,
    /// Command-line arguments with the autostart marker stripped out.
    pub args: Vec<std::ffi::OsString>,
    /// `true` when the OS (or the marker) says this launch was triggered
    /// by "Open at login".
    pub at_login: bool,
}

/// Everything that can go wrong starting the runtime.
#[derive(Debug, thiserror::Error)]
pub enum StartError {
    #[error("istmo runtime init: {0}")]
    Runtime(#[source] istmo_core::IstmoError),
    #[error("istmo autostart publisher: {0}")]
    Publisher(#[source] istmo_core::IstmoError),
    #[error("istmo autostart launch-reason client: {0}")]
    Launch(#[source] istmo_core::IstmoError),
}

/// Initialise the runtime for the window + daemon modes.
///
/// # Errors
/// The istmo runtime fails to start or the autostart publisher cannot
/// install itself on this platform.
pub fn start() -> Result<Started, StartError> {
    let runtime = start_without_autostart()?;

    let config = autostart_config();
    let args = AutostartPublisher::install(&runtime, &config, std::env::args_os().skip(1))
        .map_err(StartError::Publisher)?;
    runtime.register_host(AutostartHost::new(DesktopAutostart::new(config)));
    let at_login = LaunchReasonClient::from_runtime(&runtime)
        .map_err(StartError::Launch)?
        .current()
        .map_err(StartError::Launch)?
        .is_some_and(LaunchReason::is_login);

    Ok(Started {
        runtime,
        args: args.into_iter().collect(),
        at_login,
    })
}

/// Initialise the runtime for the background service, which systemd
/// starts. The autostart plugin points the "Open at login" entry at
/// whatever program runs it, so here it would replace the desktop app.
///
/// # Errors
/// The istmo runtime fails to start.
pub fn start_without_autostart() -> Result<Arc<Runtime>, StartError> {
    let RuntimeInit { runtime, outbound } =
        Runtime::init(RuntimeConfig::inline()).map_err(StartError::Runtime)?;

    runtime.register_host(DataStoreHost::new(DesktopDataStoreFactory));
    let notifications = notifications();
    runtime.register_host(NotificationsHost::new(notifications.clone()));
    let file_picker = DesktopFilePicker::new();
    // Forgets a picked file's path once the client drops its handle.
    file_picker.install_release_hook(&runtime);
    runtime.register_host(FilePickerHost::new(file_picker));
    // Now, not on the first call: a click that started the app is
    // delivered before the UI subscribes.
    // Attaching opens the D-Bus connection with blocking calls, which
    // panic on the tokio thread this runs on.
    std::thread::scope(|scope| {
        scope.spawn(|| notifications.attach(&runtime));
    });

    drain_outbound(outbound);
    start_theme_sampler(&runtime);

    let _ = RUNTIME.set(runtime.clone());
    Ok(runtime)
}

/// How often the light/dark preference is sampled; the publisher caps
/// itself at once every two seconds.
const THEME_SAMPLE_INTERVAL: std::time::Duration = std::time::Duration::from_secs(2);

/// The desktop has no native observer: sample the light/dark preference
/// on a thread of its own (the Linux sampler talks to D-Bus with
/// blocking calls) and publish it on change.
fn start_theme_sampler(runtime: &Arc<Runtime>) {
    let mut theme = match ThemePreferencePublisher::install(runtime) {
        Ok(theme) => theme,
        Err(err) => {
            tracing::warn!("theme preference unavailable: {err}");
            return;
        }
    };
    // First sample before the window opens, so it starts in the right
    // theme.
    std::thread::scope(|scope| {
        scope.spawn(|| theme.tick());
    });
    let spawned = std::thread::Builder::new()
        .name("ferricast-theme".into())
        .spawn(move || {
            loop {
                std::thread::sleep(THEME_SAMPLE_INTERVAL);
                theme.tick();
            }
        });
    if let Err(err) = spawned {
        tracing::warn!("theme sampler thread: {err}");
    }
}

/// Whether the system asks for dark mode, as istmo last sampled it.
#[must_use]
pub fn system_prefers_dark() -> bool {
    current()
        .and_then(|rt| ThemePreferenceClient::from_runtime(&rt).ok())
        .and_then(|client| client.current().ok().flatten())
        .is_some_and(|pref| pref.color_scheme == ColorScheme::Dark)
}

/// Every change of the system's light/dark preference, for the life of
/// the app.
pub async fn follow_system_theme(mut on_change: impl FnMut(bool)) {
    let Some(client) = current().and_then(|rt| ThemePreferenceClient::from_runtime(&rt).ok())
    else {
        return;
    };
    let stream = client.stream();
    while let Ok(pref) = stream.recv_async().await {
        on_change(pref.color_scheme == ColorScheme::Dark);
    }
}

/// The runtime bootstrapped by [`start`], if any.
#[must_use]
pub fn current() -> Option<Arc<Runtime>> {
    RUNTIME.get().cloned()
}

/// The notification host, under ferricast's app id: the default is the
/// executable name, which matches no desktop entry.
#[cfg(target_os = "linux")]
fn notifications() -> DesktopNotifications {
    DesktopNotifications::builder(
        istmo_notifications::desktop::linux::LinuxOptions::new()
            .with_app_id(APP_ID)
            .start(),
    )
    .build()
}

/// The notification host. Windows takes the registration `main` made.
#[cfg(not(target_os = "linux"))]
fn notifications() -> DesktopNotifications {
    DesktopNotifications::default()
}

/// Build the autostart config from `istmo.toml` via `istmo_build::emit()`.
fn autostart_config() -> AutostartConfig {
    istmo_autostart::autostart_config!()
}

/// Spawn a worker thread that drains frames istmo cannot fulfil locally.
/// On the desktop there is no mobile companion app to receive calls, so
/// outbound envelopes get rejected with a plugin error and the client
/// sees a clean `IstmoError::PluginError` instead of a hang.
fn drain_outbound(outbound: flume::Receiver<istmo_core::Envelope>) {
    let spawned = std::thread::Builder::new()
        .name("ferricast-istmo-outbound".into())
        .spawn(move || {
            while let Ok(envelope) = outbound.recv() {
                emulate(envelope);
            }
        });
    if let Err(err) = spawned {
        tracing::warn!("istmo outbound drain thread: {err}");
    }
}

fn emulate(envelope: istmo_core::Envelope) {
    let (call_id, what) = match envelope.frame {
        istmo_core::Frame::Call {
            call_id,
            plugin_id,
            method,
            ..
        } => (call_id, format!("{plugin_id}::{method}")),
        istmo_core::Frame::CreateInstance {
            call_id, plugin_id, ..
        } => (call_id, format!("{plugin_id} instance")),
        other => {
            tracing::debug!("istmo outbound ignored: {other:?}");
            return;
        }
    };
    tracing::debug!("{what} has no desktop backend; rejecting the call");
    let reply = istmo_core::Envelope::new(istmo_core::Frame::Respond {
        call_id,
        result: Err(Vec::new()),
    });
    if let Some(runtime) = current()
        && let Err(err) = runtime.dispatch_inbound(reply)
    {
        tracing::debug!("istmo outbound reply for {what} dropped: {err}");
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn app_id_matches_istmo_toml() {
        assert_eq!(APP_ID, "rs.sergioribera.ferricast");
    }

    #[test]
    fn autostart_plugin_id_is_a_known_constant() {
        assert_eq!(istmo_autostart::AUTOSTART_PLUGIN_ID, "istmo.autostart");
    }
}
