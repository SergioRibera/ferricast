//! Applying settings to the running process: codec backend orders, the
//! selection cache, Cast Streaming, the sender protocols, the stream port
//! range and the receivers, each as soon as it changes.
//!
//! Command-line flags and environment variables the user set still win
//! over the settings, as at start-up.

use std::path::PathBuf;
use std::sync::{Arc, OnceLock};

use ferricast::prelude::*;

use crate::config::Settings;
use crate::device_name;
use crate::services::SharedManager;

/// What the command line fixed for this process.
#[expect(
    clippy::struct_excessive_bools,
    reason = "one field per command-line switch"
)]
#[derive(Clone, Debug, Default)]
pub struct Flags {
    /// `--receiver-name`, when given.
    pub receiver_name: Option<String>,
    pub airplay_pin: bool,
    pub no_airplay_receiver: bool,
    pub no_airplay_video: bool,
    pub miracast_release_wifi: bool,
    /// `--port-min` / `--port-max`.
    pub port_range: Option<(u16, u16)>,
    /// `--cast-device-cert` / `--cast-device-key` / `--cast-crl`.
    pub cast_device: Option<CastDeviceFiles>,
}

/// The files of the Cast device certificate the Chromecast receiver
/// signs device authentication with.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct CastDeviceFiles {
    /// Device certificate and its intermediates.
    pub cert: PathBuf,
    /// The device certificate's private key.
    pub key: PathBuf,
    /// Revocation list sent along, if any.
    pub crl: Option<PathBuf>,
}

impl CastDeviceFiles {
    /// The files Settings holds, when both certificate and key are set.
    #[must_use]
    pub fn from_settings(receiver: &crate::config::Receiver) -> Option<Self> {
        let path = |value: &Option<String>| {
            value
                .as_deref()
                .filter(|v| !v.is_empty())
                .map(PathBuf::from)
        };
        Some(Self {
            cert: path(&receiver.cast_device_cert)?,
            key: path(&receiver.cast_device_key)?,
            crl: path(&receiver.cast_crl),
        })
    }
}

static FLAGS: OnceLock<Flags> = OnceLock::new();

/// Record the command-line flags; only the first call counts.
pub fn set_flags(flags: Flags) {
    if FLAGS.set(flags).is_err() {
        tracing::debug!("command-line flags already recorded");
    }
}

fn flags() -> Flags {
    FLAGS.get().cloned().unwrap_or_default()
}

/// The name the receivers advertise under.
#[must_use]
pub fn receiver_name(settings: &Settings) -> String {
    flags()
        .receiver_name
        .unwrap_or_else(|| device_name::effective(&settings.receiver.display_name))
}

/// The Cast device certificate the Chromecast receiver uses: the
/// command line's, else the one chosen in Settings.
#[must_use]
pub fn cast_device(settings: &Settings) -> Option<CastDeviceFiles> {
    flags()
        .cast_device
        .or_else(|| CastDeviceFiles::from_settings(&settings.receiver))
}

/// Whether the Cast device certificate comes from the command line,
/// which Settings cannot change.
#[must_use]
pub fn cast_device_from_flags() -> bool {
    flags().cast_device.is_some()
}

/// The port range streams and the Miracast receiver bind in.
#[must_use]
pub fn port_range(settings: &Settings) -> Option<(u16, u16)> {
    flags().port_range.or(match settings.protocols {
        crate::config::Protocols {
            port_min: Some(min),
            port_max: Some(max),
            ..
        } if min > 0 && max >= min => Some((min, max)),
        _ => None,
    })
}

/// Apply what the codec and protocol crates read for every new session:
/// backend orders, the selection cache and Cast Streaming.
pub fn apply_process(settings: &Settings) {
    for (target, order) in crate::config::codec_orders(&settings.codecs) {
        if let Err(e) = ferricast::BackendSelection::set_override_text(target, order) {
            tracing::warn!(job = %target.env_var(), "ignoring the stored backend order: {e}");
        }
    }
    if std::env::var_os(ferricast::codec::cache::CACHE_ENV_VAR).is_none() {
        if settings.codecs.selection_cache {
            ferricast::codec::cache::install_default();
        } else {
            ferricast::codec::cache::install(Arc::new(ferricast::codec::NoCache));
        }
    }
    #[cfg(feature = "chromecast")]
    ferricast::protocols::set_cast_streaming(settings.protocols.cast_streaming);
}

/// The sender protocols this build has, by manager name, and whether
/// `settings` keeps each on.
fn senders(settings: &Settings) -> Vec<(&'static str, bool)> {
    let p = &settings.protocols;
    let mut senders = Vec::with_capacity(3);
    if cfg!(feature = "chromecast") {
        senders.push(("chromecast", p.chromecast));
    }
    if cfg!(feature = "airplay") {
        senders.push(("airplay", p.airplay));
    }
    senders.push(("miracast", p.miracast));
    senders
}

/// How many sender protocols `settings` keeps on.
#[must_use]
pub fn enabled_senders(settings: &Settings) -> usize {
    senders(settings).iter().filter(|(_, on)| *on).count()
}

/// How one receiver is built; `None` when it should not run.
#[derive(Clone, Debug, PartialEq, Eq)]
enum ReceiverSpec {
    Chromecast {
        name: String,
        device: Option<CastDeviceFiles>,
    },
    AirPlay {
        name: String,
        require_pin: bool,
        video: bool,
        interface: Option<String>,
    },
    Miracast {
        name: String,
        release_wifi: bool,
        ports: Option<(u16, u16)>,
    },
}

/// The receivers `settings` asks for, by manager protocol name.
fn receiver_specs(settings: &Settings) -> [(&'static str, Option<ReceiverSpec>); 3] {
    let flags = flags();
    let name = receiver_name(settings);
    let (p, r) = (&settings.protocols, &settings.receiver);
    let chromecast =
        (cfg!(feature = "chromecast") && p.chromecast && r.advertise_chromecast).then(|| {
            ReceiverSpec::Chromecast {
                name: name.clone(),
                device: cast_device(settings),
            }
        });
    let airplay = (cfg!(feature = "airplay")
        && p.airplay
        && r.advertise_airplay
        && !flags.no_airplay_receiver)
        .then(|| ReceiverSpec::AirPlay {
            name: name.clone(),
            require_pin: flags.airplay_pin || r.airplay_pin,
            video: !flags.no_airplay_video && r.advertise_video,
            interface: p.airplay_interface.clone().filter(|i| !i.is_empty()),
        });
    let miracast = (p.miracast && r.advertise_miracast).then(|| ReceiverSpec::Miracast {
        name,
        release_wifi: flags.miracast_release_wifi || p.miracast_release_wifi,
        ports: port_range(settings),
    });
    [
        ("chromecast", chromecast),
        ("airplay", airplay),
        ("miracast", miracast),
    ]
}

/// Register (or swap in) the receiver `spec` describes.
async fn install_receiver(manager: &mut StreamManager, spec: ReceiverSpec) {
    match spec {
        #[cfg(feature = "chromecast")]
        ReceiverSpec::Chromecast { name, device } => {
            let receiver = ferricast::protocols::ChromecastReceiver::new(name);
            let auth = match device {
                Some(files) => tokio::task::spawn_blocking(move || cast_auth::load(&files))
                    .await
                    .unwrap_or_else(|e| Err(format!("loading the certificate stopped: {e}")))
                    .inspect_err(|e| {
                        tracing::warn!("Chromecast receiver stays unsigned: {e}");
                    })
                    .ok(),
                None => None,
            };
            let receiver = match auth {
                Some(auth) => receiver.with_device_auth(auth),
                None => receiver,
            };
            manager.replace_receiver(receiver).await;
        }
        #[cfg(feature = "airplay")]
        ReceiverSpec::AirPlay {
            name,
            require_pin,
            video,
            interface,
        } => {
            let receiver = ferricast::airplay::AirPlayReceiver::new(
                ferricast::airplay::AirPlayReceiverConfig {
                    name,
                    require_pin,
                    video,
                    interface,
                    ..Default::default()
                },
            )
            .await;
            manager.replace_receiver(receiver).await;
        }
        ReceiverSpec::Miracast {
            name,
            release_wifi,
            ports,
        } => {
            let receiver =
                ferricast::miracast::MiracastReceiver::new(name, uuid::Uuid::new_v4().to_string());
            #[cfg(target_os = "linux")]
            let receiver = if release_wifi {
                receiver.with_station_link(ferricast::miracast::StationLink::Release)
            } else {
                receiver
            };
            #[cfg(not(target_os = "linux"))]
            let _ = release_wifi;
            let receiver = match ports {
                Some((min, max)) => receiver.with_media_ports(min, max),
                None => receiver,
            };
            manager.replace_receiver(receiver).await;
        }
        #[cfg(not(all(feature = "chromecast", feature = "airplay")))]
        other => tracing::debug!(?other, "receiver not in this build"),
    }
}

/// Bring a freshly built manager in line with `settings`: switch off the
/// sender protocols the user turned off, set the port range and register
/// the wanted receivers (started later, with the others).
pub async fn configure(manager: &mut StreamManager, settings: &Settings) {
    for (protocol, on) in senders(settings) {
        if !on && let Err(e) = manager.set_protocol_enabled(protocol, false).await {
            tracing::warn!(protocol, "turning off: {e}");
        }
    }
    manager.set_port_range(port_range(settings));
    for (_, spec) in receiver_specs(settings) {
        if let Some(spec) = spec {
            install_receiver(manager, spec).await;
        }
    }
}

/// Every sender protocol and every receiver decoder of this build;
/// [`configure`] switches off what the settings leave out, so they can be
/// turned back on without a restart.
#[must_use]
pub fn with_protocols(builder: ferricast::StreamManagerBuilder) -> ferricast::StreamManagerBuilder {
    #[cfg(feature = "chromecast")]
    let builder = builder.with_chromecast();
    #[cfg(feature = "airplay")]
    let builder = builder.with_airplay();
    with_decoders(builder.with_miracast())
}

/// Every receiver decoder of this build: what a cast to this host may
/// carry, whichever receiver takes it.
#[must_use]
pub fn with_decoders(builder: ferricast::StreamManagerBuilder) -> ferricast::StreamManagerBuilder {
    #[cfg(feature = "airplay")]
    let builder = builder.with_airplay_decoders();
    let builder = builder.with_miracast_decoders().with_h264_decoder();
    #[cfg(feature = "aac")]
    let builder = builder.with_aac_decoder();
    #[cfg(feature = "hevc-decode")]
    let builder = builder.register_video_decoder::<ferricast::decoder::H265Decoder>();
    #[cfg(feature = "vp8-decode")]
    let builder = builder.register_video_decoder::<ferricast::decoder::Vp8Decoder>();
    #[cfg(feature = "vp9-decode")]
    let builder = builder.register_video_decoder::<ferricast::decoder::Vp9Decoder>();
    #[cfg(feature = "av1-decode")]
    let builder = builder.register_video_decoder::<ferricast::decoder::Av1Decoder>();
    #[cfg(feature = "opus-decode")]
    let builder = builder.register_audio_decoder::<ferricast::decoder::OpusDecoder>();
    // Audio files the demuxer decodes itself (MP3, FLAC, Vorbis, WAV)
    // arrive as 16-bit PCM.
    builder.register_audio_decoder::<ferricast::decoder::PcmDecoder>()
}

/// The GPU preference Settings holds; `None` when unset or unreadable.
#[must_use]
pub fn gpu_preference(settings: &Settings) -> Option<ferricast::GpuPreference> {
    let raw = settings.gpu.preference.as_deref()?.trim();
    if raw.is_empty() {
        return None;
    }
    raw.parse::<ferricast::GpuPreference>()
        .inspect(|pref| tracing::debug!(gpu = %pref, "applying persisted GPU preference"))
        .inspect_err(|err| tracing::warn!(value = %raw, "ignoring persisted GPU preference: {err}"))
        .ok()
}

/// Whether `settings` has any receiver advertised.
#[must_use]
pub fn advertises(settings: &Settings) -> bool {
    settings.general.start_receiver
        && receiver_specs(settings)
            .iter()
            .any(|(_, spec)| spec.is_some())
}

/// Apply what changed between `old` and `new` to the running process.
pub fn apply(manager: &SharedManager, old: &Settings, new: &Settings) {
    if old.codecs != new.codecs || old.protocols.cast_streaming != new.protocols.cast_streaming {
        apply_process(new);
    }
    let senders: Vec<_> = senders(new)
        .into_iter()
        .zip(senders(old))
        .filter(|(now, before)| now.1 != before.1)
        .map(|(now, _)| now)
        .collect();
    let ports = (port_range(old) != port_range(new)).then(|| port_range(new));
    let receivers: Vec<_> = receiver_specs(new)
        .into_iter()
        .zip(receiver_specs(old))
        .filter(|(now, before)| now.1 != before.1)
        .map(|(now, _)| now)
        .collect();
    #[cfg(feature = "chromecast")]
    for (_, spec) in &receivers {
        if let Some(ReceiverSpec::Chromecast {
            device: Some(files),
            ..
        }) = spec
            && let Err(e) = cast_auth::load(files)
        {
            let mut station = crate::services::Services::get().station;
            station
                .write_channel(crate::state::AppChannel::Notices)
                .notify(
                    crate::state::NoticeLevel::Warning,
                    format!("Chromecast receiver is not signed: {e}"),
                    None,
                );
        }
    }
    let renamed = receiver_name(old) != receiver_name(new);
    if renamed {
        device_name::set_advertised(&receiver_name(new));
    }
    if senders.is_empty() && ports.is_none() && receivers.is_empty() {
        return;
    }
    let manager = manager.clone();
    tokio::spawn(async move {
        let mut manager = manager.write().await;
        for (protocol, on) in senders {
            if let Err(e) = manager.set_protocol_enabled(protocol, on).await {
                tracing::warn!(protocol, on, "switching protocol: {e}");
            }
        }
        if let Some(range) = ports {
            manager.set_port_range(range);
        }
        for (protocol, spec) in receivers {
            match spec {
                Some(spec) => install_receiver(&mut manager, spec).await,
                None => {
                    manager.remove_receiver(protocol).await;
                }
            }
        }
    });
}

/// Loading the Cast device certificate, cached by file and modification
/// time: Settings shows its state on every render and the receiver
/// loads it again when it is replaced.
#[cfg(feature = "chromecast")]
pub mod cast_auth {
    use std::sync::{Mutex, PoisonError};
    use std::time::SystemTime;

    use ferricast::protocols::{DeviceAuth, DeviceAuthError, DeviceAuthFiles};

    use super::CastDeviceFiles;

    type Stamp = Vec<Option<SystemTime>>;

    /// The last load, and what it was loaded from.
    struct Cached {
        files: CastDeviceFiles,
        stamp: Stamp,
        result: Result<DeviceAuth, String>,
    }

    static CACHE: Mutex<Option<Cached>> = Mutex::new(None);

    fn stamp(files: &CastDeviceFiles) -> Stamp {
        std::iter::once(&files.cert)
            .chain(std::iter::once(&files.key))
            .chain(files.crl.as_ref())
            .map(|path| std::fs::metadata(path).and_then(|m| m.modified()).ok())
            .collect()
    }

    /// The device authentication `files` hold, or why it cannot load,
    /// in plain words.
    ///
    /// # Errors
    ///
    /// The loader's reason, as text for a toast or the settings row.
    pub fn load(files: &CastDeviceFiles) -> Result<DeviceAuth, String> {
        let stamp = stamp(files);
        let mut cache = CACHE.lock().unwrap_or_else(PoisonError::into_inner);
        if let Some(cached) = cache.as_ref()
            && cached.files == *files
            && cached.stamp == stamp
        {
            return cached.result.clone();
        }
        let result = DeviceAuth::load(&DeviceAuthFiles {
            certificates: files.cert.clone(),
            key: files.key.clone(),
            crl: files.crl.clone(),
        })
        .map_err(|e| {
            tracing::warn!("Cast device certificate: {e}");
            plain_reason(&e)
        });
        *cache = Some(Cached {
            files: files.clone(),
            stamp,
            result: result.clone(),
        });
        result
    }

    /// Why the certificate cannot be used, without paths or jargon.
    fn plain_reason(e: &DeviceAuthError) -> String {
        match e {
            DeviceAuthError::Read { kind, source, .. }
                if source.kind() == std::io::ErrorKind::NotFound =>
            {
                format!("the {kind} file is gone")
            }
            DeviceAuthError::Read { kind, .. } => format!("the {kind} file cannot be read"),
            DeviceAuthError::Pem { kind, .. } => format!("the {kind} file is damaged"),
            DeviceAuthError::NoCertificate => "the file holds no certificate".to_owned(),
            DeviceAuthError::Certificate { .. } => "the certificate is damaged".to_owned(),
            DeviceAuthError::NoKey => "the key file holds no key".to_owned(),
            DeviceAuthError::NotRsa | DeviceAuthError::Key { .. } => {
                "the key is not a Cast device key".to_owned()
            }
            DeviceAuthError::KeyMismatch => "the key belongs to another certificate".to_owned(),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_receiver_runs_only_with_its_protocol_and_its_advert() {
        let mut settings = Settings::default();
        settings.receiver.display_name = "Studio".to_owned();
        let specs = receiver_specs(&settings);
        assert!(specs[2].1.is_some());
        settings.protocols.miracast = false;
        assert!(receiver_specs(&settings)[2].1.is_none());
        settings.protocols.miracast = true;
        settings.receiver.advertise_miracast = false;
        assert!(receiver_specs(&settings)[2].1.is_none());
    }

    #[test]
    fn a_rename_changes_every_running_receiver() {
        let old = Settings::default();
        let mut new = old.clone();
        new.receiver.display_name = "Living room".to_owned();
        let changed = receiver_specs(&new)
            .into_iter()
            .zip(receiver_specs(&old))
            .filter(|(now, before)| now.1 != before.1)
            .count();
        let running = receiver_specs(&old)
            .iter()
            .filter(|(_, s)| s.is_some())
            .count();
        assert_eq!(changed, running);
    }

    #[test]
    fn a_cast_device_certificate_needs_its_key() {
        let mut settings = Settings::default();
        assert_eq!(CastDeviceFiles::from_settings(&settings.receiver), None);
        settings.receiver.cast_device_cert = Some("/certs/device.pem".to_owned());
        assert_eq!(CastDeviceFiles::from_settings(&settings.receiver), None);
        settings.receiver.cast_device_key = Some("/certs/device.key".to_owned());
        assert_eq!(
            CastDeviceFiles::from_settings(&settings.receiver),
            Some(CastDeviceFiles {
                cert: PathBuf::from("/certs/device.pem"),
                key: PathBuf::from("/certs/device.key"),
                crl: None,
            })
        );
    }

    #[test]
    fn choosing_a_cast_device_certificate_replaces_the_chromecast_receiver() {
        let old = Settings::default();
        let mut new = old.clone();
        new.receiver.cast_device_cert = Some("/certs/device.pem".to_owned());
        new.receiver.cast_device_key = Some("/certs/device.key".to_owned());
        let changed: Vec<_> = receiver_specs(&new)
            .into_iter()
            .zip(receiver_specs(&old))
            .filter(|(now, before)| now.1 != before.1)
            .map(|(now, _)| now.0)
            .collect();
        let expected: &[&str] = if cfg!(feature = "chromecast") {
            &["chromecast"]
        } else {
            &[]
        };
        assert_eq!(changed, expected);
    }

    #[cfg(feature = "chromecast")]
    #[test]
    fn a_missing_cast_device_certificate_says_so_plainly() {
        let files = CastDeviceFiles {
            cert: PathBuf::from("/nonexistent/device.pem"),
            key: PathBuf::from("/nonexistent/device.key"),
            crl: None,
        };
        assert_eq!(
            cast_auth::load(&files).unwrap_err(),
            "the certificate file is gone"
        );
    }

    #[test]
    fn the_stored_port_range_needs_both_ends_in_order() {
        let mut settings = Settings::default();
        assert_eq!(port_range(&settings), None);
        settings.protocols.port_min = Some(7300);
        assert_eq!(port_range(&settings), None);
        settings.protocols.port_max = Some(7331);
        assert_eq!(port_range(&settings), Some((7300, 7331)));
        settings.protocols.port_max = Some(7000);
        assert_eq!(port_range(&settings), None);
    }
}
