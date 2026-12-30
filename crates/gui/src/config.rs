//! Persisted user preferences, as TOML files merged in layers (confex):
//!
//! 1. the defaults in this module;
//! 2. what the system sets for every user, in [`SYSTEM_DIR`]: `settings.toml`,
//!    and for the ferricast service `service.toml` over it;
//! 3. the user's own file in istmo's config dir: `settings.toml` for the
//!    desktop app, `service.toml` for the ferricast service. Two files, so
//!    the two processes never write the same one.
//!
//! The user's file holds only what differs from the layers below it, so
//! a default the system changes later still reaches every user who did not
//! pick a value of their own.
//!
//! CLI flags (`crates/gui/src/cli.rs`) still override these values at
//! runtime for the current process without rewriting the files.

use std::path::{Path, PathBuf};
use std::sync::Arc;

use confex::{ConfigLoader, ConfigSchema, FileSource, TomlFormat};
use istmo_core::Runtime;
use serde::{Deserialize, Serialize};

use crate::theme::ThemeMode;

pub mod layout;
mod legacy;
mod reception;

pub use reception::{CacheKeep, CacheSize, DateFormat, Interval, Reception, TimeFormat, Waiting};

/// Where the system-wide defaults live (Linux and the BSDs: the
/// distribution or the administrator writes them).
pub const SYSTEM_DIR: &str = "/etc/ferricast";

/// The desktop app's settings file, in the user's and the system's dir.
const DESKTOP_FILE: &str = "settings.toml";

/// The ferricast service's settings file, in the user's and the system's
/// dir.
const SERVICE_FILE: &str = "service.toml";

// --- Field groups ---------------------------------------------------------

/// Window chrome + system integration.
#[expect(
    clippy::struct_excessive_bools,
    reason = "every bool here is an independent on/off toggle in Settings · General"
)]
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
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
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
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
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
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
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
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
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(from = "String", into = "&'static str")]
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

impl From<String> for SourceKind {
    fn from(key: String) -> Self {
        Self::from_key(&key)
    }
}

impl From<SourceKind> for &'static str {
    fn from(kind: SourceKind) -> Self {
        kind.key()
    }
}

/// Capture surface defaults.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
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
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
pub struct Gpu {
    pub preference: Option<String>,
}

/// Update checker preferences.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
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
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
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

/// Everything the Settings window drives. Each group is a table of the
/// TOML files, merged key by key across the layers.
#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize, ConfigSchema)]
#[config(app_name = "ferricast", version = 1)]
#[serde(default)]
pub struct Settings {
    #[config(merge = "deep")]
    pub general: General,
    #[config(merge = "deep")]
    pub receiver: Receiver,
    #[config(merge = "deep")]
    pub protocols: Protocols,
    #[config(merge = "deep")]
    pub codecs: Codecs,
    #[config(merge = "deep")]
    pub capture: Capture,
    #[config(merge = "deep")]
    pub gpu: Gpu,
    #[config(merge = "deep")]
    pub updates: Updates,
    #[config(merge = "deep")]
    pub diagnostics: Diagnostics,
    #[config(merge = "deep")]
    pub reception: Reception,
}

// --- Store ----------------------------------------------------------------

/// The settings files of one process: the system's, which it only reads,
/// and the user's, which it writes.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct SettingsStore {
    files: Arc<Files>,
}

#[derive(Debug, PartialEq, Eq)]
struct Files {
    /// Read in order, each over the one before.
    system: Vec<PathBuf>,
    /// Read last, over every system file.
    user: PathBuf,
}

/// A settings file that could not be written.
#[derive(Debug, thiserror::Error)]
pub enum SaveError {
    #[error("settings do not fit in TOML: {0}")]
    Encode(#[from] toml::ser::Error),
    #[error("write {path}: {source}")]
    Write {
        path: PathBuf,
        #[source]
        source: std::io::Error,
    },
}

impl SettingsStore {
    /// The desktop app's settings. The first time, they carry over what
    /// the app kept in istmo's data-store up to 0.1.3.
    pub async fn open(runtime: &Arc<Runtime>) -> Self {
        let store = Self::at(
            istmo_core::path::config_dir(),
            Path::new(SYSTEM_DIR),
            &[DESKTOP_FILE],
            DESKTOP_FILE,
        );
        if !store.files.user.exists() {
            store.import(runtime, legacy::NAMESPACE).await;
        }
        store
    }

    /// The ferricast service's settings, over the system's desktop and
    /// service defaults. The first time they start as the desktop app's,
    /// so the name and protocols chosen there carry over.
    pub async fn open_service(runtime: &Arc<Runtime>) -> Self {
        let store = Self::at(
            istmo_core::path::config_dir(),
            Path::new(SYSTEM_DIR),
            &[DESKTOP_FILE, SERVICE_FILE],
            SERVICE_FILE,
        );
        if store.files.user.exists() {
            return store;
        }
        let settings = match legacy::LegacyStore::open_seeded_service(runtime).await {
            Some(old) => old.load().await,
            None => Self::open(runtime).await.load(),
        };
        // Written even when it holds nothing: the file existing is what
        // says the service was seeded.
        store.store(&settings);
        store
    }

    /// The files `file` names under `user_dir`, over `system_files`
    /// under `system_dir`.
    fn at(user_dir: &Path, system_dir: &Path, system_files: &[&str], file: &str) -> Self {
        Self {
            files: Arc::new(Files {
                system: system_files.iter().map(|f| system_dir.join(f)).collect(),
                user: user_dir.join(file),
            }),
        }
    }

    /// Every setting, merged across the layers. A user file that does not
    /// parse is set aside (`.broken`), so the next save does not lose it,
    /// and the layers below it stand. The reader never fails.
    #[must_use]
    pub fn load(&self) -> Settings {
        match self.loader(true).load() {
            Ok(settings) => settings,
            Err(err) => {
                let user = &self.files.user;
                tracing::warn!("settings in {} unreadable: {err}", user.display());
                let aside = user.with_extension("toml.broken");
                if let Err(err) = std::fs::rename(user, &aside) {
                    tracing::warn!("{} not set aside: {err}", user.display());
                }
                self.below_user()
            }
        }
    }

    /// The settings without the user's file: what saving compares with.
    fn below_user(&self) -> Settings {
        self.loader(false).load().unwrap_or_else(|err| {
            tracing::warn!("system settings unreadable, using the defaults: {err}");
            Settings::default()
        })
    }

    fn loader(&self, with_user: bool) -> ConfigLoader<Settings> {
        let user = with_user.then(|| &self.files.user);
        self.files
            .system
            .iter()
            .chain(user)
            .fold(ConfigLoader::default(), |loader, path| {
                loader.with_source(FileSource::new([path.clone()], TomlFormat))
            })
    }

    /// Write `settings` off the async threads; failures are logged, the
    /// caller keeps its in-memory snapshot.
    pub async fn save(&self, settings: &Settings) {
        let store = self.clone();
        let settings = settings.clone();
        if let Err(err) = tokio::task::spawn_blocking(move || store.store(&settings)).await {
            tracing::warn!("settings write did not run: {err}");
        }
    }

    /// Write `settings` now, logging a failure.
    fn store(&self, settings: &Settings) {
        if let Err(err) = self.write(settings) {
            tracing::warn!("settings not saved: {err}");
        }
    }

    /// Write what in `settings` differs from the layers below the user's
    /// file into it, replacing it whole: a new file renamed over the old
    /// one, so a crash leaves either.
    ///
    /// # Errors
    /// The settings do not encode, or the file cannot be written.
    pub fn write(&self, settings: &Settings) -> Result<(), SaveError> {
        let mut current = toml::Table::try_from(settings)?;
        let mut below = toml::Table::try_from(self.below_user())?;
        current.iter_mut().for_each(|(_, v)| shortest_floats(v));
        below.iter_mut().for_each(|(_, v)| shortest_floats(v));
        let text = toml::to_string(&user_layer(current, &below))?;
        let path = &self.files.user;
        let failed = |source| SaveError::Write {
            path: path.clone(),
            source,
        };
        if let Some(dir) = path.parent() {
            std::fs::create_dir_all(dir).map_err(failed)?;
        }
        let tmp = path.with_extension("toml.tmp");
        std::fs::File::create(&tmp)
            .and_then(|mut file| {
                std::io::Write::write_all(&mut file, text.as_bytes())?;
                file.sync_all()
            })
            .and_then(|()| std::fs::rename(&tmp, path))
            .map_err(failed)
    }

    /// Carry the settings `namespace` held in istmo's data-store over into
    /// the user's file; nothing to carry leaves no file.
    async fn import(&self, runtime: &Arc<Runtime>, namespace: &str) {
        let old = match legacy::LegacyStore::open_namespace(runtime, namespace).await {
            Ok(old) => old,
            Err(err) => {
                tracing::debug!("no earlier settings to carry over: {err}");
                return;
            }
        };
        let settings = old.load().await;
        if settings == Settings::default() {
            return;
        }
        match self.write(&settings) {
            Ok(()) => tracing::info!("settings carried over into {}", self.files.user.display()),
            Err(err) => tracing::warn!("earlier settings not carried over: {err}"),
        }
    }
}

/// Every float of `value` that is an `f32` widened (layout positions and
/// sizes) as its shortest decimal, `-0.09` rather than
/// `-0.09000000357627869`: the file is for people to read too. Reading it
/// back gives the same `f32`.
fn shortest_floats(value: &mut toml::Value) {
    match value {
        #[expect(
            clippy::cast_possible_truncation,
            clippy::float_cmp,
            reason = "only a value an f32 holds exactly is rewritten"
        )]
        toml::Value::Float(float) => {
            let narrow = *float as f32;
            if f64::from(narrow) == *float {
                *float = narrow.to_string().parse().unwrap_or(*float);
            }
        }
        toml::Value::Array(items) => items.iter_mut().for_each(shortest_floats),
        toml::Value::Table(table) => table.iter_mut().for_each(|(_, v)| shortest_floats(v)),
        toml::Value::String(_)
        | toml::Value::Integer(_)
        | toml::Value::Boolean(_)
        | toml::Value::Datetime(_) => {}
    }
}

/// What of `current` differs from `below`, group by group. A group's keys
/// are compared whole: the layers merge them one by one, but a value
/// inside one (a layout, a source list) replaces the one below it.
fn user_layer(current: toml::Table, below: &toml::Table) -> toml::Table {
    current
        .into_iter()
        .filter_map(|(group, value)| match (value, below.get(&group)) {
            (toml::Value::Table(keys), Some(toml::Value::Table(below_keys))) => {
                let changed: toml::Table = keys
                    .into_iter()
                    .filter(|(key, value)| below_keys.get(key) != Some(value))
                    .collect();
                (!changed.is_empty()).then_some((group, toml::Value::Table(changed)))
            }
            (value, below) => (below != Some(&value)).then_some((group, value)),
        })
        .collect()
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

// --- ThemeMode <-> file value ---------------------------------------------

impl From<String> for ThemeMode {
    fn from(key: String) -> Self {
        theme_from_key(&key)
    }
}

impl From<ThemeMode> for String {
    fn from(mode: ThemeMode) -> Self {
        theme_to_key(mode)
    }
}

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

    /// A store over `system` (file name, TOML) in a scratch dir.
    fn store_in(dir: &Path, system: &[(&str, &str)]) -> SettingsStore {
        let system_dir = dir.join("etc");
        std::fs::create_dir_all(&system_dir).unwrap();
        for (name, text) in system {
            std::fs::write(system_dir.join(name), text).unwrap();
        }
        SettingsStore::at(
            &dir.join("user"),
            &system_dir,
            &[DESKTOP_FILE, SERVICE_FILE],
            SERVICE_FILE,
        )
    }

    fn user_file(dir: &Path) -> String {
        std::fs::read_to_string(dir.join("user").join(SERVICE_FILE)).unwrap()
    }

    #[test]
    fn with_no_files_the_defaults_stand() {
        let dir = tempfile::tempdir().unwrap();
        assert_eq!(store_in(dir.path(), &[]).load(), Settings::default());
    }

    #[test]
    fn the_user_file_keeps_only_what_the_user_changed() {
        let dir = tempfile::tempdir().unwrap();
        let store = store_in(dir.path(), &[]);
        let mut settings = Settings::default();
        settings.receiver.display_name = "Living room".to_owned();
        settings.reception.interval = Interval::Minutes5;
        store.write(&settings).unwrap();

        let text = user_file(dir.path());
        assert_eq!(
            toml::from_str::<toml::Table>(&text).unwrap(),
            toml::from_str::<toml::Table>(
                "[receiver]\ndisplay_name = \"Living room\"\n[reception]\ninterval_secs = 300\n"
            )
            .unwrap(),
        );
        assert_eq!(store.load(), settings);
    }

    #[test]
    fn system_defaults_reach_users_who_did_not_change_them() {
        let dir = tempfile::tempdir().unwrap();
        let system = |name: &str| {
            [
                (
                    DESKTOP_FILE,
                    format!("[receiver]\ndisplay_name = \"{name}\"\nadvertise_miracast = false\n"),
                ),
                (
                    SERVICE_FILE,
                    "[receiver]\nconfirm_incoming = false\n".to_owned(),
                ),
            ]
        };
        let first = system("Meeting room");
        let store = store_in(dir.path(), &first.each_ref().map(|(f, t)| (*f, t.as_str())));
        let mut settings = store.load();
        assert_eq!(settings.receiver.display_name, "Meeting room");
        assert!(!settings.receiver.advertise_miracast);
        assert!(!settings.receiver.confirm_incoming);

        settings.receiver.airplay_pin = true;
        store.write(&settings).unwrap();
        assert!(!user_file(dir.path()).contains("display_name"));

        let second = system("Board room");
        let store = store_in(
            dir.path(),
            &second.each_ref().map(|(f, t)| (*f, t.as_str())),
        );
        let settings = store.load();
        assert_eq!(settings.receiver.display_name, "Board room");
        assert!(settings.receiver.airplay_pin);
    }

    #[test]
    fn every_setting_survives_the_file() {
        let dir = tempfile::tempdir().unwrap();
        let store = store_in(dir.path(), &[]);
        let mut settings = Settings::default();
        settings.general.theme = ThemeMode::HcDark;
        settings.general.hotkey_cast = "Ctrl+Alt+C".to_owned();
        settings.receiver.cast_device_cert = Some("/etc/cert.pem".to_owned());
        settings.protocols.port_min = Some(7300);
        settings.protocols.port_max = Some(7331);
        settings.codecs.h265_decode_order = Some("nvdec,vaapi".to_owned());
        settings.capture.source_kind = SourceKind::Window;
        settings.gpu.preference = Some("nvidia".to_owned());
        settings.diagnostics.seen_crash_ns = 1_767_000_000_000_000_000;
        settings.reception.waiting = Waiting::Clock;
        settings.reception.cache_size = CacheSize::Unlimited;
        settings.reception.cache_keep = CacheKeep::Days7;
        settings.reception.monitor = Some("DP-1".to_owned());
        settings.reception.gallery_layout = layout::Layout::clock();
        settings.reception.recent_colours.clear();
        store.write(&settings).unwrap();
        assert_eq!(store.load(), settings);
    }

    #[test]
    fn values_a_release_does_not_know_keep_their_defaults() {
        let dir = tempfile::tempdir().unwrap();
        let store = store_in(
            dir.path(),
            &[(
                DESKTOP_FILE,
                "[general]\ntheme = \"neon\"\n[reception]\nwaiting = \"aquarium\"\ninterval_secs = 7\n[future]\nknob = 1\n",
            )],
        );
        assert_eq!(store.load(), Settings::default());
    }

    #[test]
    fn a_user_file_that_does_not_parse_is_set_aside() {
        let dir = tempfile::tempdir().unwrap();
        let store = store_in(dir.path(), &[]);
        let user = dir.path().join("user");
        std::fs::create_dir_all(&user).unwrap();
        std::fs::write(user.join(SERVICE_FILE), "[receiver\n").unwrap();
        assert_eq!(store.load(), Settings::default());
        assert!(user.join("service.toml.broken").exists());
        assert!(!user.join(SERVICE_FILE).exists());
    }
}
