//! Settings · Protocols (also the sidebar's Protocols page): one card per
//! protocol with what this build compiled, whether it is live, and the
//! switches that decide how ferricast starts it.

use std::borrow::Cow;

use freya::prelude::*;
use freya::radio::use_radio;

use super::{current, edit_settings, notify_restart};
use crate::config::Settings;
use crate::state::{AppChannel, AppState, StreamStatus};
use crate::system_sources;
use crate::theme::{Palette, radius, size};
use crate::ui::{Select, Toggle, card, mono, text, use_palette};

const AIRPLAY: bool = cfg!(feature = "airplay");
const CHROMECAST: bool = cfg!(feature = "chromecast");
const CAST_STREAMING: bool =
    cfg!(all(feature = "chromecast", any(feature = "libopus", feature = "opus-rs")));
const LINUX: bool = cfg!(target_os = "linux");

/// The subtitle of the tab: how many protocols this build has, and the
/// build.
#[must_use]
pub fn subtitle() -> String {
    let compiled = 1 + usize::from(AIRPLAY) + usize::from(CHROMECAST);
    format!(
        "Protocols · {compiled} compiled · build {}",
        env!("CARGO_PKG_VERSION")
    )
}

#[derive(Clone, Copy, PartialEq)]
pub struct ProtocolsTab;

impl Component for ProtocolsTab {
    fn render(&self) -> impl IntoElement {
        let settings_radio = use_radio::<AppState, AppChannel>(AppChannel::Settings);
        let streams = use_radio::<AppState, AppChannel>(AppChannel::Streaming);
        let devices = use_radio::<AppState, AppChannel>(AppChannel::Devices);
        let receiver = use_radio::<AppState, AppChannel>(AppChannel::Receiver);
        let interfaces = use_hook(system_sources::interfaces);
        let settings = current(&settings_radio.read());

        let live = |protocol: &str| {
            let devices = devices.read();
            let casting = streams.read().streams.iter().any(|(id, info)| {
                info.status == StreamStatus::Streaming
                    && devices.devices.get(id).is_some_and(|d| d.protocol == protocol)
            });
            casting || receiver.read().receiver.is_live(protocol)
        };

        let cards = [
            airplay_card(&settings, live("airplay"), interfaces),
            chromecast_card(&settings, live("chromecast")),
            miracast_card(&settings, live("miracast")),
            native_card(),
        ];

        rect()
            .width(Size::fill())
            .spacing(12.)
            .children(cards.into_iter().map(IntoElement::into_element))
    }
}

/// A switch of a card: its state, whether it can change, and what
/// changing it does.
#[derive(Clone, PartialEq)]
struct Switch {
    on: bool,
    enabled: bool,
    on_change: Option<EventHandler<bool>>,
}

impl Switch {
    fn new(on: bool, change: impl FnMut(bool) + 'static) -> Self {
        Self {
            on,
            enabled: true,
            on_change: Some(EventHandler::new(change)),
        }
    }

    /// Shown, but fixed by the build or the platform.
    fn fixed(on: bool) -> Self {
        Self {
            on,
            enabled: false,
            on_change: None,
        }
    }

    fn enabled(mut self, enabled: bool) -> Self {
        self.enabled = enabled;
        self
    }

    fn toggle(&self) -> Toggle {
        let toggle = Toggle::new(self.on).enabled(self.enabled);
        match (&self.on_change, self.enabled) {
            (Some(handler), true) => {
                let handler = handler.clone();
                toggle.on_change(move |on| handler.call(on))
            }
            _ => toggle,
        }
    }
}

/// What sits right of a sub-option's label.
#[derive(Clone, PartialEq)]
enum ItemControl {
    Switch(Switch),
    Select {
        options: Vec<(String, Cow<'static, str>)>,
        selected: String,
        on_change: EventHandler<String>,
    },
}

#[derive(Clone, PartialEq)]
struct Item {
    label: &'static str,
    value: Cow<'static, str>,
    control: ItemControl,
}

#[derive(Clone, Copy, PartialEq)]
enum Badge {
    Gpl3,
    Live,
}

#[derive(Clone, PartialEq)]
struct ProtocolCard {
    title: &'static str,
    description: &'static str,
    tag: String,
    badge: Option<Badge>,
    master: Switch,
    items: Vec<Item>,
}

impl Component for ProtocolCard {
    fn render(&self) -> impl IntoElement {
        let p = use_palette();
        let grid: Vec<Element> = self.items.chunks(2).map(|pair| {
            rect()
                .width(Size::fill())
                .height(Size::px(34.))
                .horizontal()
                .spacing(16.)
                .children(
                    pair.iter()
                        .map(|item| item_view(&p, item).into_element())
                        .chain((pair.len() == 1).then(|| {
                            rect().width(Size::flex(1.)).into_element()
                        })),
                )
                .into_element()
        }).collect();
        card(&p)
            .height(Size::px(164.))
            .child(
                rect()
                    .position(Position::new_absolute().top(14.).left(24.))
                    .child(text(self.title, size::H2, p.fg_default)),
            )
            .child(
                rect()
                    .position(Position::new_absolute().top(42.).left(24.))
                    .padding(Gaps::new(0., 220., 0., 0.))
                    .width(Size::fill())
                    .child(text(self.description, size::LABEL, p.fg_muted)),
            )
            .child(
                rect()
                    .position(Position::new_absolute().top(62.).left(24.))
                    .child(mono(self.tag.clone(), size::MICRO, p.fg_subtle)),
            )
            .child(
                rect()
                    .position(Position::new_absolute().top(16.).right(36.))
                    .horizontal()
                    .spacing(20.)
                    .maybe_child(self.badge.map(|b| badge(&p, b)))
                    .child(self.master.toggle()),
            )
            .child(
                rect()
                    .position(Position::new_absolute().top(86.).left(0.))
                    .width(Size::fill())
                    .padding(Gaps::new(0., 148., 0., 24.))
                    .children(grid),
            )
    }
}

fn badge(p: &Palette, badge: Badge) -> Rect {
    let (fill, fg, label) = match badge {
        Badge::Gpl3 => (p.signal_warn, p.fg_default, "GPL-3"),
        Badge::Live => (p.signal_ready, p.fg_on_accent, "LIVE"),
    };
    rect()
        .width(Size::px(80.))
        .height(Size::px(20.))
        .corner_radius(radius::PILL)
        .background(Color::from(fill))
        .center()
        .child(text(label, size::MICRO, fg))
}

fn item_view(p: &Palette, item: &Item) -> Rect {
    let control = match &item.control {
        ItemControl::Switch(switch) => rect()
            .margin(Gaps::new(8., 0., 0., 0.))
            .child(switch.toggle()),
        ItemControl::Select {
            options,
            selected,
            on_change,
        } => {
            let on_change = on_change.clone();
            rect().child(
                Select::new(options.clone(), selected.clone(), move |v| on_change.call(v))
                    .width(180.),
            )
        }
    };
    rect()
        .width(Size::flex(1.))
        .height(Size::fill())
        .horizontal()
        .content(Content::Flex)
        .child(
            rect()
                .width(Size::flex(1.))
                .spacing(1.)
                .child(text(item.label, size::CAPTION, p.fg_muted))
                .child(text(item.value.clone(), size::LABEL, p.fg_default)),
        )
        .child(control)
}

/// Switch for a value that applies when ferricast next starts.
fn restart_switch(
    on: bool,
    what: &'static str,
    change: impl Fn(&mut Settings, bool) + Copy + 'static,
) -> Switch {
    Switch::new(on, move |on| {
        edit_settings(|s| change(s, on));
        notify_restart(what);
    })
}

fn not_compiled(feature: &str) -> String {
    format!("not in this build · feature: {feature}")
}

fn airplay_card(
    settings: &Settings,
    live: bool,
    interfaces: Vec<(String, String)>,
) -> ProtocolCard {
    let receiver = &settings.receiver;
    let interface = settings.protocols.airplay_interface.clone().unwrap_or_default();
    let mut options: Vec<(String, Cow<'static, str>)> = interfaces
        .into_iter()
        .map(|(key, label)| {
            let label = if key.is_empty() { "auto".to_owned() } else { label };
            (key, Cow::Owned(label))
        })
        .collect();
    if !options.iter().any(|(key, _)| *key == interface) {
        options.push((interface.clone(), Cow::Owned(format!("{interface} (absent)"))));
    }
    ProtocolCard {
        title: "AirPlay 2",
        description: "Sender + receiver · TCP 7000/7100 + UDP 6000/6001/7011 · pairing in OS keyring (oo7).",
        tag: if AIRPLAY {
            "crate: ferricast-airplay · feature: airplay + fairplay".to_owned()
        } else {
            not_compiled("airplay")
        },
        badge: if live {
            Some(Badge::Live)
        } else {
            AIRPLAY.then_some(Badge::Gpl3)
        },
        master: restart_switch(settings.protocols.airplay && AIRPLAY, "AirPlay", |s, on| {
            s.protocols.airplay = on;
        })
        .enabled(AIRPLAY),
        items: vec![
            Item {
                label: "FairPlay DRM",
                value: Cow::Borrowed(if AIRPLAY {
                    "fp-setup via precomputed key · set at build time"
                } else {
                    "not in this build"
                }),
                control: ItemControl::Switch(Switch::fixed(AIRPLAY)),
            },
            Item {
                label: "4-digit PIN gate",
                value: Cow::Borrowed("--airplay-pin"),
                control: ItemControl::Switch(
                    restart_switch(receiver.airplay_pin, "The AirPlay PIN gate", |s, on| {
                        s.receiver.airplay_pin = on;
                    })
                    .enabled(AIRPLAY),
                ),
            },
            Item {
                label: "AirPlay video URLs",
                value: Cow::Borrowed(if receiver.advertise_video {
                    "--no-airplay-video off"
                } else {
                    "--no-airplay-video on"
                }),
                control: ItemControl::Switch(
                    restart_switch(receiver.advertise_video, "AirPlay video", |s, on| {
                        s.receiver.advertise_video = on;
                    })
                    .enabled(AIRPLAY),
                ),
            },
            Item {
                label: "Interface override",
                value: Cow::Borrowed(crate::config::AIRPLAY_INTERFACE_VAR),
                control: ItemControl::Select {
                    options,
                    selected: interface,
                    on_change: EventHandler::new(move |key: String| {
                        edit_settings(|s| {
                            s.protocols.airplay_interface = (!key.is_empty()).then_some(key);
                        });
                        notify_restart("The AirPlay interface");
                    }),
                },
            },
        ],
    }
}

fn chromecast_card(settings: &Settings, live: bool) -> ProtocolCard {
    let opus: Vec<&str> = [
        cfg!(feature = "libopus").then_some("libopus"),
        cfg!(feature = "opus-rs").then_some("opus-rs"),
    ]
    .into_iter()
    .flatten()
    .collect();
    ProtocolCard {
        title: "Chromecast",
        description: "Sender (HLS + Cast Streaming RTP mirror) + receiver · castv2 TLS with Google CA.",
        tag: if CHROMECAST {
            if opus.is_empty() {
                "crate: ferricast-chromecast · feature: chromecast".to_owned()
            } else {
                format!(
                    "crate: ferricast-chromecast · feature: chromecast + {}",
                    opus.join(" + ")
                )
            }
        } else {
            not_compiled("chromecast")
        },
        badge: live.then_some(Badge::Live),
        master: restart_switch(
            settings.protocols.chromecast && CHROMECAST,
            "Chromecast",
            |s, on| s.protocols.chromecast = on,
        )
        .enabled(CHROMECAST),
        items: vec![
            Item {
                label: "Cast Streaming (RTP)",
                value: Cow::Borrowed(if CAST_STREAMING {
                    "RTP mirror with Opus audio"
                } else {
                    "needs the libopus or opus-rs feature"
                }),
                control: ItemControl::Switch(
                    restart_switch(
                        settings.protocols.cast_streaming && CAST_STREAMING,
                        "Cast Streaming",
                        |s, on| s.protocols.cast_streaming = on,
                    )
                    .enabled(CAST_STREAMING),
                ),
            },
            Item {
                label: "HLS fallback",
                value: Cow::Borrowed("always on"),
                control: ItemControl::Switch(Switch::fixed(CHROMECAST)),
            },
            Item {
                label: "mDNS icon advert",
                value: Cow::Borrowed("no receiver publishes an icon yet"),
                control: ItemControl::Switch(Switch::fixed(false)),
            },
        ],
    }
}

fn miracast_card(settings: &Settings, live: bool) -> ProtocolCard {
    ProtocolCard {
        title: "Miracast",
        description: "WiFi-Direct + MS-MICE · Linux wpa_supplicant D-Bus · Windows WinRT · macOS MS-MICE-only · TCP 7236/7250.",
        tag: "crate: ferricast-miracast · unconditional dep".to_owned(),
        badge: live.then_some(Badge::Live),
        master: restart_switch(settings.protocols.miracast, "Miracast", |s, on| {
            s.protocols.miracast = on;
        }),
        items: vec![
            Item {
                label: "Release WiFi for P2P",
                value: Cow::Borrowed(if LINUX {
                    "--miracast-release-wifi · Linux"
                } else {
                    "Linux only"
                }),
                control: ItemControl::Switch(
                    restart_switch(
                        settings.protocols.miracast_release_wifi && LINUX,
                        "Releasing WiFi for Miracast",
                        |s, on| s.protocols.miracast_release_wifi = on,
                    )
                    .enabled(LINUX),
                ),
            },
            Item {
                label: "MS-MICE transport",
                value: Cow::Borrowed("port 7250 TCP · always on"),
                control: ItemControl::Switch(Switch::fixed(true)),
            },
            Item {
                label: "Sink gate",
                value: Cow::Borrowed("accept only the chosen sink · always on"),
                control: ItemControl::Switch(Switch::fixed(true)),
            },
        ],
    }
}

fn native_card() -> ProtocolCard {
    ProtocolCard {
        title: "ferricast native",
        description: "Low-latency RTP mirror between two ferricast instances.",
        tag: "not in this build · no native protocol is registered".to_owned(),
        badge: None,
        master: Switch::fixed(false),
        items: vec![
            Item {
                label: "Advertise on mDNS",
                value: Cow::Borrowed("_ferricast._tcp · needs the native protocol"),
                control: ItemControl::Switch(Switch::fixed(false)),
            },
            Item {
                label: "4-digit code",
                value: Cow::Borrowed("shown on receiver idle · needs the native protocol"),
                control: ItemControl::Switch(Switch::fixed(false)),
            },
        ],
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn subtitle_counts_the_compiled_protocols() {
        let s = subtitle();
        assert!(s.contains(env!("CARGO_PKG_VERSION")), "{s}");
        assert!(s.starts_with("Protocols · "), "{s}");
    }
}
