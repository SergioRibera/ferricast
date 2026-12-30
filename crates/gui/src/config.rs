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

pub mod layout;
mod reception;

pub use reception::{CacheKeep, CacheSize, DateFormat, Interval, Reception, TimeFormat, Waiting};

/// Namespace the settings live under in the data-store.
pub const NAMESPACE: &str = "ferricast.settings";

/// Namespace of the receiver service's settings. Its own file: the
/// store keeps a whole copy in memory per process and writes it back
/// whole, so two processes sharing one would undo each other.
pub const SERVICE_NAMESPACE: &str = "ferricast.receiver-service.settings";

/// Set once the service's settings were seeded from the desktop app's.
const SEEDED_KEY: &str = "service.seeded";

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
    /// The main window's close button minimizes it instead.
    pub minimize_on_close: bool,
    pub reduced_motion: bool,
    /// Advertise this host as a receiver when ferricast starts.
    pub start_receiver: bool,
    /// System notifications for incoming and failed casts while the
    /// window is hidden.
    pub notifications: bool,
    /// Global shortcut that casts to the default device, `Ctrl+Shift+C`
    /// form (`Ctrl` is Command on macOS).
    pub hotkey_cast: String,
    /// Global shortcut that stops every cast.
    pub hotkey_stop: String,
}

/// Default of [`General::hotkey_cast`].
pub const DEFAULT_HOTKEY_CAST: &str = "Ctrl+Shift+C";
/// Default of [`General::hotkey_stop`].
pub const DEFAULT_HOTKEY_STOP: &str = "Ctrl+Shift+X";

impl Default for General {
    fn default() -> Self {
        Self {
            theme: ThemeMode::default(),
            launch_at_login: false,
            start_minimized: false,
            keep_running: true,
            minimize_on_close: false,
            reduced_motion: false,
            start_receiver: true,
            notifications: true,
            hotkey_cast: DEFAULT_HOTKEY_CAST.to_owned(),
            hotkey_stop: DEFAULT_HOTKEY_STOP.to_owned(),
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
    pub advertise_miracast: bool,
    pub airplay_pin: bool,
    pub advertise_video: bool,
    /// True-black receiver screen for OLED panels.
    pub amoled: bool,
    /// Ask before a sender may cast to this machine (desktop app only;
    /// `--background` always accepts).
    pub confirm_incoming: bool,
    /// Device certificate (with its intermediates) the Chromecast
    /// receiver answers device authentication with; `None` leaves it
    /// unsigned.
    pub cast_device_cert: Option<String>,
    /// RSA private key of `cast_device_cert`.
    pub cast_device_key: Option<String>,
    /// Revocation list sent along with the certificate, if any.
    pub cast_crl: Option<String>,
}

impl Default for Receiver {
    fn default() -> Self {
        Self {
            display_name: String::new(),
            advertise_airplay: true,
            advertise_chromecast: true,
            advertise_miracast: true,
            airplay_pin: false,
            advertise_video: true,
            amoled: false,
            confirm_incoming: true,
            cast_device_cert: None,
            cast_device_key: None,
            cast_crl: None,
        }
    }
}

/// Protocol knobs that are not pure advertise on/off toggles. The
/// per-protocol switches register (or leave out) the sender and the
/// receiver of that protocol at start-up.
#[expect(
    clippy::struct_excessive_bools,
    reason = "one independent switch per protocol card in Settings · Protocols"
)]
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Protocols {
    pub airplay: bool,
    pub chromecast: bool,
    pub miracast: bool,
    /// Offer Cast Streaming (RTP mirror) to Chromecasts that support it;
    /// off sends every session over HLS.
    pub cast_streaming: bool,
    pub airplay_interface: Option<String>,
    pub miracast_release_wifi: bool,
    pub port_min: Option<u16>,
    pub port_max: Option<u16>,
}

impl Default for Protocols {
    fn default() -> Self {
        Self {
            airplay: true,
            chromecast: true,
            miracast: true,
            cast_streaming: true,
            airplay_interface: None,
            miracast_release_wifi: false,
            port_min: None,
            port_max: None,
        }
    }
}

/// Codec backend preferences. Each order is a comma-separated list of
/// backend names in the grammar of the job's `FERRICAST_*_BACKEND`
/// variable; `None` keeps automatic selection.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Codecs {
    /// H.264 encode.
    pub video_encode_order: Option<String>,
    pub h264_decode_backend: Option<String>,
    pub h265_encode_order: Option<String>,
    pub h265_decode_order: Option<String>,
    pub aac_decoder: Option<String>,
    pub opus_encode_order: Option<String>,
    /// Remember the backend that opened for a configuration and try it
    /// first next time.
    pub selection_cache: bool,
}

impl Default for Codecs {
    fn default() -> Self {
        Self {
            video_encode_order: None,
            h264_decode_backend: None,
            h265_encode_order: None,
            h265_decode_order: None,
            aac_decoder: None,
            opus_encode_order: None,
            selection_cache: true,
        }
    }
}

/// What a cast captures when nothing else says.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum SourceKind {
    #[default]
    Screen,
    Window,
}

impl SourceKind {
    #[must_use]
    pub const fn key(self) -> &'static str {
        match self {
            Self::Screen => "screen",
            Self::Window => "window",
        }
    }

    #[must_use]
    pub fn from_key(key: &str) -> Self {
        if key == "window" {
            Self::Window
        } else {
            Self::Screen
        }
    }
}

/// Capture surface defaults.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Capture {
    pub default_monitor: Option<String>,
    pub include_audio: bool,
    pub source_kind: SourceKind,
}

impl Default for Capture {
    fn default() -> Self {
        Self {
            default_monitor: None,
            include_audio: true,
            source_kind: SourceKind::Screen,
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

/// What the in-app recorder keeps, both off by default: nothing is
/// recorded unless the user asks.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Diagnostics {
    /// Keep the last minutes of logs in memory and write them to disk
    /// when ferricast panics or dies on a fatal signal.
    pub crash_reports: bool,
    /// Stream logs and spans to a sismo viewer on the LAN.
    pub remote: bool,
    /// Newest crash report already announced, by when it was written
    /// (nanoseconds since the Unix epoch).
    pub seen_crash_ns: u64,
}

/// Everything the Settings window drives.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct Settings {
    pub general: General,
    pub receiver: Receiver,
    pub protocols: Protocols,
    pub codecs: Codecs,
    pub capture: Capture,
    pub gpu: Gpu,
    pub updates: Updates,
    pub diagnostics: Diagnostics,
    pub reception: Reception,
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
        Self::open_namespace(runtime, NAMESPACE).await
    }

    /// Open the receiver service's own store.
    ///
    /// # Errors
    /// The data-store plugin is not available on this runtime.
    pub async fn open_service(runtime: &Arc<Runtime>) -> Result<Self, IstmoError> {
        Self::open_namespace(runtime, SERVICE_NAMESPACE).await
    }

    async fn open_namespace(runtime: &Arc<Runtime>, namespace: &str) -> Result<Self, IstmoError> {
        let client =
            DataStoreClient::from_runtime_with(runtime, DataStoreConfig::new(namespace)).await?;
        Ok(Self {
            client: Arc::new(client),
        })
    }

    /// Read the service's settings. The first time they start as the
    /// desktop app's, so the name and protocols chosen there carry over.
    pub async fn load_seeded(&self, runtime: &Arc<Runtime>) -> Settings {
        if self.read_bool(SEEDED_KEY, false).await {
            return self.load().await;
        }
        let settings = match Self::open(runtime).await {
            Ok(desktop) => desktop.load().await,
            Err(err) => {
                tracing::debug!("desktop settings not read: {err}");
                Settings::default()
            }
        };
        self.save(&settings).await;
        self.write_bool(SEEDED_KEY, true).await;
        settings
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
            diagnostics: self.load_diagnostics(&defaults.diagnostics).await,
            reception: self.load_reception().await,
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
        self.save_diagnostics(&settings.diagnostics).await;
        self.save_reception(&settings.reception).await;
    }

    // --- per-group load helpers ------------------------------------------

    async fn load_general(&self, defaults: &General) -> General {
        General {
            theme: self
                .read_string("general.theme")
                .await
                .map_or(defaults.theme, |value| theme_from_key(&value)),
            launch_at_login: self
                .read_bool("general.launch_at_login", defaults.launch_at_login)
                .await,
            start_minimized: self
                .read_bool("general.start_minimized", defaults.start_minimized)
                .await,
            keep_running: self
                .read_bool("general.keep_running", defaults.keep_running)
                .await,
            minimize_on_close: self
                .read_bool("general.minimize_on_close", defaults.minimize_on_close)
                .await,
            reduced_motion: self
                .read_bool("general.reduced_motion", defaults.reduced_motion)
                .await,
            start_receiver: self
                .read_bool("general.start_receiver", defaults.start_receiver)
                .await,
            notifications: self
                .read_bool("general.notifications", defaults.notifications)
                .await,
            hotkey_cast: self
                .read_string("general.hotkey_cast")
                .await
                .unwrap_or_else(|| defaults.hotkey_cast.clone()),
            hotkey_stop: self
                .read_string("general.hotkey_stop")
                .await
                .unwrap_or_else(|| defaults.hotkey_stop.clone()),
        }
    }

    async fn load_receiver(&self, defaults: &Receiver) -> Receiver {
        Receiver {
            display_name: self
                .read_string("receiver.display_name")
                .await
                .unwrap_or_else(|| defaults.display_name.clone()),
            advertise_airplay: self
                .read_bool("receiver.advertise_airplay", defaults.advertise_airplay)
                .await,
            advertise_chromecast: self
                .read_bool(
                    "receiver.advertise_chromecast",
                    defaults.advertise_chromecast,
                )
                .await,
            advertise_miracast: self
                .read_bool("receiver.advertise_miracast", defaults.advertise_miracast)
                .await,
            airplay_pin: self
                .read_bool("receiver.airplay_pin", defaults.airplay_pin)
                .await,
            advertise_video: self
                .read_bool("receiver.advertise_video", defaults.advertise_video)
                .await,
            amoled: self.read_bool("receiver.amoled", defaults.amoled).await,
            confirm_incoming: self
                .read_bool("receiver.confirm_incoming", defaults.confirm_incoming)
                .await,
            cast_device_cert: self
                .read_optional_string("receiver.cast_device_cert")
                .await
                .or_else(|| defaults.cast_device_cert.clone()),
            cast_device_key: self
                .read_optional_string("receiver.cast_device_key")
                .await
                .or_else(|| defaults.cast_device_key.clone()),
            cast_crl: self
                .read_optional_string("receiver.cast_crl")
                .await
                .or_else(|| defaults.cast_crl.clone()),
        }
    }

    async fn load_protocols(&self, defaults: &Protocols) -> Protocols {
        Protocols {
            airplay: self.read_bool("protocols.airplay", defaults.airplay).await,
            chromecast: self
                .read_bool("protocols.chromecast", defaults.chromecast)
                .await,
            miracast: self
                .read_bool("protocols.miracast", defaults.miracast)
                .await,
            cast_streaming: self
                .read_bool("protocols.cast_streaming", defaults.cast_streaming)
                .await,
            airplay_interface: self
                .read_optional_string("protocols.airplay_interface")
                .await
                .or_else(|| defaults.airplay_interface.clone()),
            miracast_release_wifi: self
                .read_bool(
                    "protocols.miracast_release_wifi",
                    defaults.miracast_release_wifi,
                )
                .await,
            port_min: self
                .read_optional_port("protocols.port_min")
                .await
                .or(defaults.port_min),
            port_max: self
                .read_optional_port("protocols.port_max")
                .await
                .or(defaults.port_max),
        }
    }

    async fn load_codecs(&self, defaults: &Codecs) -> Codecs {
        Codecs {
            video_encode_order: self
                .read_optional_string("codecs.video_encode_order")
                .await
                .or_else(|| defaults.video_encode_order.clone()),
            h264_decode_backend: self
                .read_optional_string("codecs.h264_decode_backend")
                .await
                .or_else(|| defaults.h264_decode_backend.clone()),
            aac_decoder: self
                .read_optional_string("codecs.aac_decoder")
                .await
                .or_else(|| defaults.aac_decoder.clone()),
            opus_encode_order: self
                .read_optional_string("codecs.opus_encode_order")
                .await
                .or_else(|| defaults.opus_encode_order.clone()),
            h265_encode_order: self
                .read_optional_string("codecs.h265_encode_order")
                .await
                .or_else(|| defaults.h265_encode_order.clone()),
            h265_decode_order: self
                .read_optional_string("codecs.h265_decode_order")
                .await
                .or_else(|| defaults.h265_decode_order.clone()),
            selection_cache: self
                .read_bool("codecs.selection_cache", defaults.selection_cache)
                .await,
        }
    }

    async fn load_capture(&self, defaults: &Capture) -> Capture {
        Capture {
            default_monitor: self
                .read_optional_string("capture.default_monitor")
                .await
                .or_else(|| defaults.default_monitor.clone()),
            include_audio: self
                .read_bool("capture.include_audio", defaults.include_audio)
                .await,
            source_kind: self
                .read_string("capture.source_kind")
                .await
                .map_or(defaults.source_kind, |key| SourceKind::from_key(&key)),
        }
    }

    async fn load_gpu(&self, defaults: &Gpu) -> Gpu {
        Gpu {
            preference: self
                .read_optional_string("gpu.preference")
                .await
                .or_else(|| defaults.preference.clone()),
        }
    }

    async fn load_updates(&self, defaults: &Updates) -> Updates {
        Updates {
            automatic: self
                .read_bool("updates.automatic", defaults.automatic)
                .await,
            skipped_version: self
                .read_optional_string("updates.skipped_version")
                .await
                .or_else(|| defaults.skipped_version.clone()),
        }
    }

    async fn load_diagnostics(&self, defaults: &Diagnostics) -> Diagnostics {
        Diagnostics {
            crash_reports: self
                .read_bool("diagnostics.crash_reports", defaults.crash_reports)
                .await,
            remote: self.read_bool("diagnostics.remote", defaults.remote).await,
            seen_crash_ns: self
                .read_u64("diagnostics.seen_crash_ns")
                .await
                .unwrap_or(defaults.seen_crash_ns),
        }
    }

    // --- per-group save helpers ------------------------------------------

    async fn save_general(&self, g: &General) {
        self.write_string("general.theme", theme_to_key(g.theme))
            .await;
        self.write_bool("general.launch_at_login", g.launch_at_login)
            .await;
        self.write_bool("general.start_minimized", g.start_minimized)
            .await;
        self.write_bool("general.keep_running", g.keep_running)
            .await;
        self.write_bool("general.minimize_on_close", g.minimize_on_close)
            .await;
        self.write_bool("general.reduced_motion", g.reduced_motion)
            .await;
        self.write_bool("general.start_receiver", g.start_receiver)
            .await;
        self.write_bool("general.notifications", g.notifications)
            .await;
        self.write_string("general.hotkey_cast", g.hotkey_cast.clone())
            .await;
        self.write_string("general.hotkey_stop", g.hotkey_stop.clone())
            .await;
    }

    async fn save_receiver(&self, r: &Receiver) {
        self.write_string("receiver.display_name", r.display_name.clone())
            .await;
        self.write_bool("receiver.advertise_airplay", r.advertise_airplay)
            .await;
        self.write_bool("receiver.advertise_chromecast", r.advertise_chromecast)
            .await;
        self.write_bool("receiver.advertise_miracast", r.advertise_miracast)
            .await;
        self.write_bool("receiver.airplay_pin", r.airplay_pin).await;
        self.write_bool("receiver.advertise_video", r.advertise_video)
            .await;
        self.write_bool("receiver.amoled", r.amoled).await;
        self.write_bool("receiver.confirm_incoming", r.confirm_incoming)
            .await;
        self.write_optional_string("receiver.cast_device_cert", r.cast_device_cert.as_deref())
            .await;
        self.write_optional_string("receiver.cast_device_key", r.cast_device_key.as_deref())
            .await;
        self.write_optional_string("receiver.cast_crl", r.cast_crl.as_deref())
            .await;
    }

    async fn save_protocols(&self, p: &Protocols) {
        self.write_bool("protocols.airplay", p.airplay).await;
        self.write_bool("protocols.chromecast", p.chromecast).await;
        self.write_bool("protocols.miracast", p.miracast).await;
        self.write_bool("protocols.cast_streaming", p.cast_streaming)
            .await;
        self.write_optional_string(
            "protocols.airplay_interface",
            p.airplay_interface.as_deref(),
        )
        .await;
        self.write_bool("protocols.miracast_release_wifi", p.miracast_release_wifi)
            .await;
        self.write_optional_port("protocols.port_min", p.port_min)
            .await;
        self.write_optional_port("protocols.port_max", p.port_max)
            .await;
    }

    async fn save_codecs(&self, c: &Codecs) {
        self.write_optional_string("codecs.video_encode_order", c.video_encode_order.as_deref())
            .await;
        self.write_optional_string(
            "codecs.h264_decode_backend",
            c.h264_decode_backend.as_deref(),
        )
        .await;
        self.write_optional_string("codecs.aac_decoder", c.aac_decoder.as_deref())
            .await;
        self.write_optional_string("codecs.opus_encode_order", c.opus_encode_order.as_deref())
            .await;
        self.write_optional_string("codecs.h265_encode_order", c.h265_encode_order.as_deref())
            .await;
        self.write_optional_string("codecs.h265_decode_order", c.h265_decode_order.as_deref())
            .await;
        self.write_bool("codecs.selection_cache", c.selection_cache)
            .await;
    }

    async fn save_capture(&self, c: &Capture) {
        self.write_optional_string("capture.default_monitor", c.default_monitor.as_deref())
            .await;
        self.write_bool("capture.include_audio", c.include_audio)
            .await;
        self.write_string("capture.source_kind", c.source_kind.key().to_owned())
            .await;
    }

    async fn save_gpu(&self, g: &Gpu) {
        self.write_optional_string("gpu.preference", g.preference.as_deref())
            .await;
    }

    async fn save_updates(&self, u: &Updates) {
        self.write_bool("updates.automatic", u.automatic).await;
        self.write_optional_string("updates.skipped_version", u.skipped_version.as_deref())
            .await;
    }

    async fn save_diagnostics(&self, d: &Diagnostics) {
        self.write_bool("diagnostics.crash_reports", d.crash_reports)
            .await;
        self.write_bool("diagnostics.remote", d.remote).await;
        self.write_u64("diagnostics.seen_crash_ns", d.seen_crash_ns)
            .await;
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

    async fn read_u64(&self, key: &str) -> Option<u64> {
        self.client
            .get_i64(key.to_owned())
            .await
            .ok()
            .flatten()
            .and_then(|value| u64::try_from(value).ok())
    }

    async fn write_u64(&self, key: &str, value: u64) {
        let value = i64::try_from(value).unwrap_or(i64::MAX);
        if let Err(err) = self.client.set_i64(key.to_owned(), value).await {
            tracing::warn!("save setting {key}: {err}");
        }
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

// --- Codec orders --------------------------------------------------------

/// Codec jobs whose backend order Settings · Codecs persists, with the
/// order stored for each.
#[must_use]
pub fn codec_orders(codecs: &Codecs) -> [(ferricast::CodecTarget, Option<&str>); 6] {
    use ferricast::{AudioCodec, Codec, CodecTarget};
    [
        (
            CodecTarget::encode(Codec::H264),
            codecs.video_encode_order.as_deref(),
        ),
        (
            CodecTarget::decode(Codec::H264),
            codecs.h264_decode_backend.as_deref(),
        ),
        (
            CodecTarget::encode(Codec::H265),
            codecs.h265_encode_order.as_deref(),
        ),
        (
            CodecTarget::decode(Codec::H265),
            codecs.h265_decode_order.as_deref(),
        ),
        (
            CodecTarget::decode(AudioCodec::Aac),
            codecs.aac_decoder.as_deref(),
        ),
        (
            CodecTarget::encode(AudioCodec::Opus),
            codecs.opus_encode_order.as_deref(),
        ),
    ]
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
