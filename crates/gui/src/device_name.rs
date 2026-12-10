//! Default device-name resolver.
//!
//! The receiver advertises `AdvertiseInfo.friendly_name`; when the user
//! has not typed an override in Settings · Receiver we build one here:
//!
//! ```text
//! Ferricast - <friendly host>
//! ```
//!
//! `<friendly host>` is the first of these that resolves:
//! 1. istmo's [`DeviceInfo::model`] (native-side publishers populate it
//!    on Android / Apple; left `None` on desktops).
//! 2. The OS "pretty" host name (`/etc/machine-info` `PRETTY_HOSTNAME=`
//!    on Linux, `scutil --get ComputerName` on macOS).
//! 3. [`gethostname::gethostname`] with any `.local` suffix trimmed.
//! 4. `"host"` — never fail.

use istmo_plugins::device_info::{DeviceInfo, rust_fallback};

/// Brand prefix every default name starts with.
pub const PREFIX: &str = "Ferricast";

/// The name this process's receivers advertise, fixed at start-up.
static ADVERTISED: std::sync::OnceLock<String> = std::sync::OnceLock::new();

/// Record the name the receivers were built with. Only the first call
/// counts: the receivers keep that name until the next launch.
pub fn set_advertised(name: &str) {
    if ADVERTISED.set(name.to_owned()).is_err() {
        tracing::debug!("advertised receiver name already recorded");
    }
}

/// The name peers see right now, once start-up recorded it.
#[must_use]
pub fn advertised() -> Option<&'static str> {
    ADVERTISED.get().map(String::as_str)
}

/// The default `AdvertiseInfo.friendly_name` for this host.
#[must_use]
pub fn default_display_name() -> String {
    build_name(&resolve_host())
}

/// Resolve `effective` against the user's override: a non-empty trimmed
/// override wins, else [`default_display_name`].
#[must_use]
pub fn effective(override_value: &str) -> String {
    let trimmed = override_value.trim();
    if trimmed.is_empty() {
        default_display_name()
    } else {
        trimmed.to_owned()
    }
}

/// The pretty host name alone, without the brand prefix.
#[must_use]
pub fn resolve_host() -> String {
    resolve_from_istmo()
        .or_else(pretty_name)
        .or_else(hostname)
        .unwrap_or_else(|| "host".to_owned())
}

/// Try the istmo `DeviceInfo` publisher's model field.
fn resolve_from_istmo() -> Option<String> {
    let info: DeviceInfo = rust_fallback();
    info.model
        .as_deref()
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .map(ToOwned::to_owned)
}

fn build_name(host: &str) -> String {
    let host = host.trim();
    if host.is_empty() {
        PREFIX.to_owned()
    } else {
        format!("{PREFIX} - {host}")
    }
}

#[cfg(target_os = "linux")]
fn pretty_name() -> Option<String> {
    let info = std::fs::read_to_string("/etc/machine-info").ok()?;
    info.lines()
        .find_map(|line| line.strip_prefix("PRETTY_HOSTNAME="))
        .map(|value| value.trim().trim_matches('"').to_owned())
        .filter(|name| !name.is_empty())
}

#[cfg(target_os = "macos")]
fn pretty_name() -> Option<String> {
    let output = std::process::Command::new("scutil")
        .args(["--get", "ComputerName"])
        .output()
        .ok()?;
    let name = String::from_utf8_lossy(&output.stdout).trim().to_owned();
    (output.status.success() && !name.is_empty()).then_some(name)
}

#[cfg(not(any(target_os = "linux", target_os = "macos")))]
const fn pretty_name() -> Option<String> {
    None
}

fn hostname() -> Option<String> {
    let raw = gethostname::gethostname();
    let name = raw.to_string_lossy();
    let trimmed = name.trim().trim_end_matches(".local").to_owned();
    (!trimmed.is_empty()).then_some(trimmed)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn empty_host_falls_back_to_the_prefix_only() {
        assert_eq!(build_name(""), "Ferricast");
        assert_eq!(build_name("  "), "Ferricast");
    }

    #[test]
    fn host_is_appended_with_a_separator() {
        assert_eq!(build_name("Studio"), "Ferricast - Studio");
    }

    #[test]
    fn empty_override_falls_back_to_the_default() {
        let default = default_display_name();
        assert_eq!(effective(""), default);
        assert_eq!(effective("   "), default);
    }

    #[test]
    fn override_wins_over_the_default() {
        assert_eq!(effective("Living Room Mac"), "Living Room Mac");
    }

    #[test]
    fn override_is_trimmed() {
        assert_eq!(effective("  Studio  "), "Studio");
    }

    #[test]
    fn default_name_starts_with_the_prefix() {
        let name = default_display_name();
        assert!(
            name.starts_with(PREFIX),
            "expected `{name}` to start with `{PREFIX}`",
        );
    }
}
