//! Applying settings to the running process: codec backend orders, the
//! selection cache, Cast Streaming, the sender protocols, the stream port
//! range and the receivers, each as soon as it changes.
//!
//! Command-line flags and environment variables the user set still win
//! over the settings, as at start-up.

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
    let chromecast = (cfg!(feature = "chromecast") && p.chromecast && r.advertise_chromecast)
        .then(|| ReceiverSpec::Chromecast { name: name.clone() });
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
        ReceiverSpec::Chromecast { name } => {
            manager
                .replace_receiver(ferricast::protocols::ChromecastReceiver::new(name))
                .await;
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
