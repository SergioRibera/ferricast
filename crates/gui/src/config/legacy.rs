//! The istmo data-store the settings lived in up to 0.1.3, one key per
//! setting. Read once, to carry a user's settings over into the TOML
//! files; nothing writes here any more.

use std::sync::Arc;

use istmo_core::{IstmoError, Runtime};
use istmo_data_store::{DataStoreClient, DataStoreConfig};

use super::{
    Capture, Codecs, Diagnostics, General, Gpu, Protocols, Receiver, Settings, SourceKind, Updates,
    theme_from_key,
};

/// Namespace of the desktop app's settings.
pub(super) const NAMESPACE: &str = "ferricast.settings";

/// Namespace of the ferricast service's settings.
const SERVICE_NAMESPACE: &str = "ferricast.receiver-service.settings";

/// Set once the service's settings were seeded from the desktop app's.
const SEEDED_KEY: &str = "service.seeded";

/// The data-store the settings lived in before the TOML files.
pub(super) struct LegacyStore {
    pub(super) client: Arc<DataStoreClient>,
}

impl LegacyStore {
    /// The ferricast service's settings, if the service had seeded them.
    pub(super) async fn open_seeded_service(runtime: &Arc<Runtime>) -> Option<Self> {
        let old = Self::open_namespace(runtime, SERVICE_NAMESPACE)
            .await
            .ok()?;
        old.read_bool(SEEDED_KEY, false).await.then_some(old)
    }

    pub(super) async fn open_namespace(
        runtime: &Arc<Runtime>,
        namespace: &str,
    ) -> Result<Self, IstmoError> {
        let client =
            DataStoreClient::from_runtime_with(runtime, DataStoreConfig::new(namespace)).await?;
        Ok(Self {
            client: Arc::new(client),
        })
    }

    /// Read every setting; anything missing or unreadable keeps its
    /// default. The reader never fails.
    pub(super) async fn load(&self) -> Settings {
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

    pub(super) async fn read_optional_string(&self, key: &str) -> Option<String> {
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
}
