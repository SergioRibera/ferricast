//! Thin wrapper over the istmo `autostart` client.
//!
//! The crate's own host (`DesktopAutostart`) lives on a background
//! istmo worker; this wrapper exposes a short async surface for the
//! "Open at login" switch in Settings · General. State is cached in
//! the config store (`crate::config::General::launch_at_login`); the
//! source of truth is the OS, so every read re-queries the backend.

// The Settings · General switch wires this in by the Freya window pass;
// keep the module compiling until then.
#![allow(
    dead_code,
    reason = "surface is wired into Settings · General by the Freya window pass"
)]

use std::sync::Arc;

use istmo_autostart::{AutostartClient, AutostartError, AutostartOptions, AutostartState};
use istmo_core::Runtime;

/// Everything the UI needs to know about the autostart state.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Status {
    /// Whether the OS says the app starts at login right now.
    pub enabled: bool,
    /// `false` on the platforms istmo cannot drive (iOS, web). The
    /// switch in the UI stays read-only there.
    pub supported: bool,
}

impl From<AutostartState> for Status {
    fn from(state: AutostartState) -> Self {
        match state {
            AutostartState::Enabled => Self {
                enabled: true,
                supported: true,
            },
            AutostartState::Disabled => Self {
                enabled: false,
                supported: true,
            },
            // `AutostartState` is `#[non_exhaustive]` and `Unsupported`
            // falls under this arm; any future variant lands here as
            // "not supported here" until the UI knows how to show it.
            _ => Self {
                enabled: false,
                supported: false,
            },
        }
    }
}

/// Open the autostart client against the already-bootstrapped runtime.
///
/// # Errors
/// The runtime does not have the autostart plugin registered, or the
/// client could not acquire the plugin's native handle.
pub fn client(runtime: &Arc<Runtime>) -> Result<AutostartClient, AutostartError> {
    Ok(AutostartClient::from_runtime(runtime)?)
}

/// Read the current autostart state.
///
/// # Errors
/// The host could not query the backend (misread registry, permission
/// denied, …).
pub async fn status(runtime: &Arc<Runtime>) -> Result<Status, AutostartError> {
    let client = client(runtime)?;
    Ok(client.status().await?.into())
}

/// Turn "Open at login" on. Uses the launch marker declared in
/// `istmo.toml` so `main` can tell a login start from a user-triggered
/// one.
///
/// # Errors
/// The system settings refused the change (user override on macOS),
/// the backend failed, or the autostart plugin is unavailable.
pub async fn enable(runtime: &Arc<Runtime>) -> Result<Status, AutostartError> {
    let client = client(runtime)?;
    let options = AutostartOptions { args: Vec::new() };
    Ok(client.enable(options).await?.into())
}

/// Turn "Open at login" off.
///
/// # Errors
/// Same as [`enable`].
pub async fn disable(runtime: &Arc<Runtime>) -> Result<Status, AutostartError> {
    let client = client(runtime)?;
    Ok(client.disable().await?.into())
}

/// Open the OS "Login items" settings page — macOS redirects the user
/// here when the app was previously disabled by hand.
///
/// # Errors
/// The backend has no way to open the settings page on this platform.
pub async fn open_settings(runtime: &Arc<Runtime>) -> Result<(), AutostartError> {
    let client = client(runtime)?;
    client.open_settings().await?;
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn autostart_state_round_trips_to_status() {
        assert_eq!(
            Status::from(AutostartState::Enabled),
            Status {
                enabled: true,
                supported: true
            }
        );
        assert_eq!(
            Status::from(AutostartState::Disabled),
            Status {
                enabled: false,
                supported: true
            }
        );
        assert_eq!(
            Status::from(AutostartState::Unsupported),
            Status {
                enabled: false,
                supported: false
            }
        );
    }
}
