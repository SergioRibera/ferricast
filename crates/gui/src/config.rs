//! Persisted user preferences.
//!
//! Backed by the istmo `data_store` plugin (one key per setting under
//! the `ferricast.settings` namespace). The desktop host writes a
//! platform-native file through `istmo_data_store::DesktopDataStore`;
//! there is no `~/.config` path logic in this crate.
//!
//! CLI flags (`crates/gui/src/cli.rs`) still override these values at
//! runtime for the current process without rewriting the store.

// Wired into the Settings window by the Freya pass that lands in the
// next change; keep the module compilable in the meantime.
#![allow(
    dead_code,
    reason = "surface is wired into Settings by the Freya window pass"
)]

use std::sync::Arc;

use istmo_core::{IstmoError, Runtime};
use istmo_data_store::{DataStoreClient, DataStoreConfig};

use crate::theme::ThemeMode;

/// Namespace the settings live under in the data-store.
pub const NAMESPACE: &str = "ferricast.settings";

// --- Field groups ---------------------------------------------------------

/// Window chrome + system integration.
#[expect(
    clippy::struct_excessive_bools,
    reason = "every bool here is an independent on/off toggle in Settings · General"
)]
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct General {
    pub theme: ThemeMode,
    pub launch_at_login: bool,
    pub start_minimized: bool,
    pub keep_running: bool,
    pub reduced_motion: bool,
    /// Advertise this host as a receiver when ferricast starts.
    pub start_receiver: bool,
}

impl Default for General {
    fn default() -> Self {
        Self {
            theme: ThemeMode::default(),
            launch_at_login: false,
            start_minimized: false,
            keep_running: true,
            reduced_motion: false,
            start_receiver: false,
        }
    }
}

/// Receiver / advertising settings.
#[expect(
    clippy::struct_excessive_bools,
    reason = "one on/off per protocol — a bitflag would hurt readability for Settings · Receiver"
)]
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Receiver {
    /// Overrides `--receiver-name` for this process; empty means fall
    /// back to the CLI default.
    pub display_name: String,
    pub advertise_airplay: bool,
    pub advertise_chromecast: bool,
    pub advertise_ferricast: bool,
    pub advertise_miracast: bool,
    pub airplay_pin: bool,
    pub advertise_video: bool,
}

impl Default for Receiver {
    fn default() -> Self {
        Self {
            display_name: String::new(),
            advertise_airplay: true,
            advertise_chromecast: true,
            advertise_ferricast: true,
            advertise_miracast: true,
            airplay_pin: false,
            advertise_video: true,
        }
    }
}

/// Protocol knobs that are not pure advertise on/off toggles.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Protocols {
    pub airplay_interface: Option<String>,
    pub miracast_release_wifi: bool,
    pub port_min: Option<u16>,
    pub port_max: Option<u16>,
}

/// Codec backend preferences.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Codecs {
    pub video_encode_order: Option<String>,
    pub h264_decode_backend: Option<String>,
    pub aac_decoder: Option<String>,
    pub opus_encode_order: Option<String>,
}

/// Capture surface defaults.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Capture {
    pub default_monitor: Option<String>,
    pub include_audio: bool,
}

impl Default for Capture {
    fn default() -> Self {
        Self {
            default_monitor: None,
            include_audio: true,
        }
    }
}

/// GPU preference, matching the CLI `--gpu` grammar.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Gpu {
    pub preference: Option<String>,
}

/// Update checker preferences.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Updates {
    pub automatic: bool,
    pub skipped_version: Option<String>,
}

impl Default for Updates {
    fn default() -> Self {
        Self {
            automatic: true,
            skipped_version: None,
        }
    }
}

/// Everything the Settings window drives.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Settings {
    pub general: General,
    pub receiver: Receiver,
    pub protocols: Protocols,
    pub codecs: Codecs,
    pub capture: Capture,
    pub gpu: Gpu,
    pub updates: Updates,
}

// --- Store ----------------------------------------------------------------

/// The data-store client the settings live in.
#[derive(Clone)]
pub struct SettingsStore {
    client: Arc<DataStoreClient>,
}

impl std::fmt::Debug for SettingsStore {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("SettingsStore").finish_non_exhaustive()
    }
}

impl PartialEq for SettingsStore {
    fn eq(&self, _other: &Self) -> bool {
        // One store per process.
        true
    }
}

impl Eq for SettingsStore {}

impl SettingsStore {
    /// Open the store against the currently running istmo runtime.
    ///
    /// # Errors
    /// The data-store plugin is not available on this runtime.
    pub async fn open(runtime: &Arc<Runtime>) -> Result<Self, IstmoError> {
        let client = DataStoreClient::from_runtime_with(
            runtime,
            DataStoreConfig::new(NAMESPACE),
        )
        .await?;
        Ok(Self {
            client: Arc::new(client),
        })
    }

    /// Read every setting; anything missing or unreadable keeps its
    /// default. The reader never fails.
    pub async fn load(&self) -> Settings {
        let defaults = Settings::default();
        Settings {
            general: self.load_general(&defaults.general).await,
            receiver: self.load_receiver(&defaults.receiver).await,
            protocols: self.load_protocols(&defaults.protocols).await,
            codecs: self.load_codecs(&defaults.codecs).await,
            capture: self.load_capture(&defaults.capture).await,
            gpu: self.load_gpu(&defaults.gpu).await,
            updates: self.load_updates(&defaults.updates).await,
        }
    }

    /// Write every field; failures are logged, the caller keeps its
    /// in-memory snapshot.
    pub async fn save(&self, settings: &Settings) {
        self.save_general(&settings.general).await;
        self.save_receiver(&settings.receiver).await;
        self.save_protocols(&settings.protocols).await;
        self.save_codecs(&settings.codecs).await;
        self.save_capture(&settings.capture).await;
        self.save_gpu(&settings.gpu).await;
        self.save_updates(&settings.updates).await;
    }

    // --- per-group load helpers ------------------------------------------

    async fn load_general(&self, defaults: &General) -> General {
        General {
            theme: self
                .read_string("general.theme")
                .await
                .map_or(defaults.theme, |value| theme_from_key(&value)),
            launch_at_login: self.read_bool("general.launch_at_login", defaults.launch_at_login).await,
            start_minimized: self.read_bool("general.start_minimized", defaults.start_minimized).await,
            keep_running:    self.read_bool("general.keep_running",    defaults.keep_running).await,
            reduced_motion:  self.read_bool("general.reduced_motion",  defaults.reduced_motion).await,
            start_receiver:  self.read_bool("general.start_receiver",  defaults.start_receiver).await,
        }
    }

    async fn load_receiver(&self, defaults: &Receiver) -> Receiver {
        Receiver {
            display_name: self.read_string("receiver.display_name").await.unwrap_or_else(|| defaults.display_name.clone()),
            advertise_airplay:    self.read_bool("receiver.advertise_airplay",    defaults.advertise_airplay).await,
            advertise_chromecast: self.read_bool("receiver.advertise_chromecast", defaults.advertise_chromecast).await,
            advertise_ferricast:  self.read_bool("receiver.advertise_ferricast",  defaults.advertise_ferricast).await,
            advertise_miracast:   self.read_bool("receiver.advertise_miracast",   defaults.advertise_miracast).await,
            airplay_pin:          self.read_bool("receiver.airplay_pin",          defaults.airplay_pin).await,
            advertise_video:      self.read_bool("receiver.advertise_video",      defaults.advertise_video).await,
        }
    }

    async fn load_protocols(&self, defaults: &Protocols) -> Protocols {
        Protocols {
            airplay_interface: self.read_optional_string("protocols.airplay_interface").await
                .or_else(|| defaults.airplay_interface.clone()),
            miracast_release_wifi: self.read_bool("protocols.miracast_release_wifi", defaults.miracast_release_wifi).await,
            port_min: self.read_optional_port("protocols.port_min").await.or(defaults.port_min),
            port_max: self.read_optional_port("protocols.port_max").await.or(defaults.port_max),
        }
    }

    async fn load_codecs(&self, defaults: &Codecs) -> Codecs {
        Codecs {
            video_encode_order:  self.read_optional_string("codecs.video_encode_order").await.or_else(|| defaults.video_encode_order.clone()),
            h264_decode_backend: self.read_optional_string("codecs.h264_decode_backend").await.or_else(|| defaults.h264_decode_backend.clone()),
            aac_decoder:         self.read_optional_string("codecs.aac_decoder").await.or_else(|| defaults.aac_decoder.clone()),
            opus_encode_order:   self.read_optional_string("codecs.opus_encode_order").await.or_else(|| defaults.opus_encode_order.clone()),
        }
    }

    async fn load_capture(&self, defaults: &Capture) -> Capture {
        Capture {
            default_monitor: self.read_optional_string("capture.default_monitor").await.or_else(|| defaults.default_monitor.clone()),
            include_audio:   self.read_bool("capture.include_audio", defaults.include_audio).await,
        }
    }

    async fn load_gpu(&self, defaults: &Gpu) -> Gpu {
        Gpu {
            preference: self.read_optional_string("gpu.preference").await.or_else(|| defaults.preference.clone()),
        }
    }

    async fn load_updates(&self, defaults: &Updates) -> Updates {
        Updates {
            automatic:        self.read_bool("updates.automatic", defaults.automatic).await,
            skipped_version:  self.read_optional_string("updates.skipped_version").await.or_else(|| defaults.skipped_version.clone()),
        }
    }

    // --- per-group save helpers ------------------------------------------

    async fn save_general(&self, g: &General) {
        self.write_string("general.theme", theme_to_key(g.theme)).await;
        self.write_bool("general.launch_at_login", g.launch_at_login).await;
        self.write_bool("general.start_minimized", g.start_minimized).await;
        self.write_bool("general.keep_running", g.keep_running).await;
        self.write_bool("general.reduced_motion", g.reduced_motion).await;
        self.write_bool("general.start_receiver", g.start_receiver).await;
    }

    async fn save_receiver(&self, r: &Receiver) {
        self.write_string("receiver.display_name", r.display_name.clone()).await;
        self.write_bool("receiver.advertise_airplay",    r.advertise_airplay).await;
        self.write_bool("receiver.advertise_chromecast", r.advertise_chromecast).await;
        self.write_bool("receiver.advertise_ferricast",  r.advertise_ferricast).await;
        self.write_bool("receiver.advertise_miracast",   r.advertise_miracast).await;
        self.write_bool("receiver.airplay_pin",          r.airplay_pin).await;
        self.write_bool("receiver.advertise_video",      r.advertise_video).await;
    }

    async fn save_protocols(&self, p: &Protocols) {
        self.write_optional_string("protocols.airplay_interface", p.airplay_interface.as_deref()).await;
        self.write_bool("protocols.miracast_release_wifi", p.miracast_release_wifi).await;
        self.write_optional_port("protocols.port_min", p.port_min).await;
        self.write_optional_port("protocols.port_max", p.port_max).await;
    }

    async fn save_codecs(&self, c: &Codecs) {
        self.write_optional_string("codecs.video_encode_order",  c.video_encode_order.as_deref()).await;
        self.write_optional_string("codecs.h264_decode_backend", c.h264_decode_backend.as_deref()).await;
        self.write_optional_string("codecs.aac_decoder",         c.aac_decoder.as_deref()).await;
        self.write_optional_string("codecs.opus_encode_order",   c.opus_encode_order.as_deref()).await;
    }

    async fn save_capture(&self, c: &Capture) {
        self.write_optional_string("capture.default_monitor", c.default_monitor.as_deref()).await;
        self.write_bool("capture.include_audio", c.include_audio).await;
    }

    async fn save_gpu(&self, g: &Gpu) {
        self.write_optional_string("gpu.preference", g.preference.as_deref()).await;
    }

    async fn save_updates(&self, u: &Updates) {
        self.write_bool("updates.automatic", u.automatic).await;
        self.write_optional_string("updates.skipped_version", u.skipped_version.as_deref()).await;
    }

    // --- Primitive IO ----------------------------------------------------

    async fn read_string(&self, key: &str) -> Option<String> {
        self.client
            .get_string(key.to_owned())
            .await
            .inspect_err(|err| tracing::warn!("read setting {key}: {err}"))
            .ok()
            .flatten()
            .filter(|value| !value.is_empty())
    }

    async fn read_optional_string(&self, key: &str) -> Option<String> {
        self.client
            .get_string(key.to_owned())
            .await
            .ok()
            .flatten()
            .filter(|value| !value.is_empty())
    }

    async fn read_bool(&self, key: &str, default: bool) -> bool {
        self.client
            .get_bool(key.to_owned())
            .await
            .ok()
            .flatten()
            .unwrap_or(default)
    }

    async fn read_optional_port(&self, key: &str) -> Option<u16> {
        self.client
            .get_i64(key.to_owned())
            .await
            .ok()
            .flatten()
            .and_then(|value| u16::try_from(value).ok())
    }

    async fn write_string(&self, key: &str, value: String) {
        if let Err(err) = self.client.set_string(key.to_owned(), value).await {
            tracing::warn!("save setting {key}: {err}");
        }
    }

    async fn write_optional_string(&self, key: &str, value: Option<&str>) {
        let value = value.unwrap_or_default().to_owned();
        self.write_string(key, value).await;
    }

    async fn write_bool(&self, key: &str, value: bool) {
        if let Err(err) = self.client.set_bool(key.to_owned(), value).await {
            tracing::warn!("save setting {key}: {err}");
        }
    }

    async fn write_optional_port(&self, key: &str, value: Option<u16>) {
        let value = value.map_or(0_i64, i64::from);
        if let Err(err) = self.client.set_i64(key.to_owned(), value).await {
            tracing::warn!("save setting {key}: {err}");
        }
    }
}

// --- ThemeMode <-> store key ---------------------------------------------

fn theme_to_key(mode: ThemeMode) -> String {
    match mode {
        ThemeMode::System => "system",
        ThemeMode::Light => "light",
        ThemeMode::Dark => "dark",
        ThemeMode::HcLight => "hc-light",
        ThemeMode::HcDark => "hc-dark",
    }
    .to_owned()
}

fn theme_from_key(key: &str) -> ThemeMode {
    match key {
        "light" => ThemeMode::Light,
        "dark" => ThemeMode::Dark,
        "hc-light" => ThemeMode::HcLight,
        "hc-dark" => ThemeMode::HcDark,
        _ => ThemeMode::System,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn theme_mode_round_trips_through_store_keys() {
        for mode in [
            ThemeMode::System,
            ThemeMode::Light,
            ThemeMode::Dark,
            ThemeMode::HcLight,
            ThemeMode::HcDark,
        ] {
            assert_eq!(theme_from_key(&theme_to_key(mode)), mode);
        }
    }

    #[test]
    fn unknown_theme_keys_fall_back_to_system() {
        assert_eq!(theme_from_key("neon"), ThemeMode::System);
        assert_eq!(theme_from_key(""), ThemeMode::System);
    }

    #[test]
    fn defaults_make_sense_as_a_first_launch() {
        let defaults = Settings::default();
        assert_eq!(defaults.general.theme, ThemeMode::System);
        assert!(defaults.general.keep_running);
        assert!(!defaults.general.launch_at_login);
        assert!(defaults.receiver.advertise_airplay);
        assert!(defaults.updates.automatic);
    }
}
