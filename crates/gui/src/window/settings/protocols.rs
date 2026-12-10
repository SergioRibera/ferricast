//! Settings · Protocols (also the sidebar's Protocols page): one card per
//! protocol, with whether it is live, its switch and the few choices it
//! has.

use std::borrow::Cow;

use freya::prelude::*;
use freya::radio::use_radio;

use super::{current, edit_settings};
use crate::config::Settings;
use crate::state::{AppChannel, AppState, StreamStatus};
use crate::system_sources;
use crate::theme::{Palette, size};
use crate::ui::{Chip, ChipTone, Select, Toggle, card, divider, text, use_palette};

const AIRPLAY: bool = cfg!(feature = "airplay");
const CHROMECAST: bool = cfg!(feature = "chromecast");
const CAST_STREAMING: bool =
    cfg!(all(feature = "chromecast", any(feature = "libopus", feature = "opus-rs")));
const LINUX: bool = cfg!(target_os = "linux");

/// The line under the page title.
#[must_use]
pub fn subtitle() -> String {
    "How ferricast talks to other screens. Turning one off hides its devices and stops \
     receiving through it."
        .to_owned()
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
        ];

        rect()
            .width(Size::fill())
            .spacing(12.)
            .children(cards.into_iter().map(IntoElement::into_element))
    }
}

/// What sits right of a choice's label.
#[derive(Clone, PartialEq)]
enum Control {
    Switch {
        on: bool,
        enabled: bool,
        on_change: EventHandler<bool>,
    },
    Select {
        options: Vec<(String, Cow<'static, str>)>,
        selected: String,
        on_change: EventHandler<String>,
    },
}

impl Control {
    fn switch(on: bool, change: impl Fn(&mut Settings, bool) + Copy + 'static) -> Self {
        Self::Switch {
            on,
            enabled: true,
            on_change: EventHandler::new(move |on| edit_settings(|s| change(s, on))),
        }
    }

    /// Shown off and fixed when this build cannot do it.
    fn available(self, available: bool) -> Self {
        match self {
            Self::Switch { on, on_change, .. } => Self::Switch {
                on: on && available,
                enabled: available,
                on_change,
            },
            select @ Self::Select { .. } => select,
        }
    }

    fn view(&self) -> Element {
        match self {
            Self::Switch {
                on,
                enabled,
                on_change,
            } => {
                let on_change = on_change.clone();
                Toggle::new(*on)
                    .enabled(*enabled)
                    .on_change(move |on| on_change.call(on))
                    .into_element()
            }
            Self::Select {
                options,
                selected,
                on_change,
            } => {
                let on_change = on_change.clone();
                Select::new(options.clone(), selected.clone(), move |v| on_change.call(v))
                    .width(200.)
                    .into_element()
            }
        }
    }
}

/// One choice a protocol offers.
#[derive(Clone, PartialEq)]
struct Choice {
    label: &'static str,
    hint: &'static str,
    control: Control,
}

#[derive(Clone, PartialEq)]
struct ProtocolCard {
    title: &'static str,
    /// What it is for, in one sentence.
    description: &'static str,
    /// Whether this system can run it at all.
    available: bool,
    on: bool,
    live: bool,
    on_change: EventHandler<bool>,
    choices: Vec<Choice>,
}

impl Component for ProtocolCard {
    fn render(&self) -> impl IntoElement {
        let p = use_palette();
        let on_change = self.on_change.clone();
        let header = rect()
            .width(Size::fill())
            .horizontal()
            .content(Content::Flex)
            .cross_align(Alignment::Center)
            .spacing(12.)
            .child(text(self.title, size::H2, p.fg_default))
            .maybe_child(
                self.live
                    .then(|| Chip::badge(&p, ChipTone::Ready, "LIVE", 56., 20., size::MICRO)),
            )
            .child(rect().width(Size::flex(1.)))
            .child(
                Toggle::new(self.available && self.on)
                    .enabled(self.available)
                    .on_change(move |on| on_change.call(on)),
            );
        let description = if self.available {
            self.description
        } else {
            "Not available on this system."
        };
        let choices = (self.available && self.on && !self.choices.is_empty()).then(|| {
            rect()
                .width(Size::fill())
                .margin(Gaps::new(14., 0., 0., 0.))
                .child(divider(&p))
                .children(
                    self.choices
                        .iter()
                        .map(|choice| choice_row(&p, choice).into_element()),
                )
        });
        card(&p)
            .padding(Gaps::new(16., 24., 16., 24.))
            .child(header)
            .child(
                rect()
                    .margin(Gaps::new(4., 0., 0., 0.))
                    .child(text(description, size::BODY, p.fg_muted)),
            )
            .maybe_child(choices)
    }
}

fn choice_row(p: &Palette, choice: &Choice) -> Rect {
    rect()
        .width(Size::fill())
        .padding(Gaps::new(12., 0., 0., 0.))
        .horizontal()
        .content(Content::Flex)
        .cross_align(Alignment::Center)
        .spacing(16.)
        .child(
            rect()
                .width(Size::flex(1.))
                .spacing(4.)
                .child(text(choice.label, size::BODY, p.fg_default))
                .child(text(choice.hint, size::CAPTION, p.fg_muted)),
        )
        .child(choice.control.view())
}

fn master(change: fn(&mut Settings, bool)) -> EventHandler<bool> {
    EventHandler::new(move |on| edit_settings(|s| change(s, on)))
}

fn airplay_card(
    settings: &Settings,
    live: bool,
    interfaces: Vec<(String, String)>,
) -> ProtocolCard {
    let receiver = &settings.receiver;
    let interface = settings.protocols.airplay_interface.clone().unwrap_or_default();
    let mut networks: Vec<(String, Cow<'static, str>)> = interfaces
        .into_iter()
        .map(|(key, label)| {
            let label = if key.is_empty() {
                "All networks".to_owned()
            } else {
                label
            };
            (key, Cow::Owned(label))
        })
        .collect();
    if !networks.iter().any(|(key, _)| *key == interface) {
        networks.push((interface.clone(), Cow::Owned(format!("{interface} (gone)"))));
    }
    ProtocolCard {
        title: "AirPlay",
        description: "Mirror to Apple TV and AirPlay speakers, and receive from iPhone, iPad and Mac.",
        available: AIRPLAY,
        on: settings.protocols.airplay,
        live,
        on_change: master(|s, on| s.protocols.airplay = on),
        choices: vec![
            Choice {
                label: "Ask for a PIN",
                hint: "Apple devices type a code shown on this screen the first time they connect.",
                control: Control::switch(receiver.airplay_pin, |s, on| {
                    s.receiver.airplay_pin = on;
                }),
            },
            Choice {
                label: "Play videos sent as links",
                hint: "For apps that cast a video instead of the screen.",
                control: Control::switch(receiver.advertise_video, |s, on| {
                    s.receiver.advertise_video = on;
                }),
            },
            Choice {
                label: "Network",
                hint: "Where Apple devices can find this computer.",
                control: Control::Select {
                    options: networks,
                    selected: interface,
                    on_change: EventHandler::new(move |key: String| {
                        edit_settings(|s| {
                            s.protocols.airplay_interface = (!key.is_empty()).then_some(key);
                        });
                    }),
                },
            },
        ],
    }
}

fn chromecast_card(settings: &Settings, live: bool) -> ProtocolCard {
    ProtocolCard {
        title: "Chromecast",
        description: "Mirror to Chromecast and Google TV, and receive from Android phones and Chrome.",
        available: CHROMECAST,
        on: settings.protocols.chromecast,
        live,
        on_change: master(|s, on| s.protocols.chromecast = on),
        choices: vec![Choice {
            label: "Low-latency mirroring",
            hint: "Cast Streaming on devices that have it; the others play a slower HLS stream.",
            control: Control::switch(settings.protocols.cast_streaming, |s, on| {
                s.protocols.cast_streaming = on;
            })
            .available(CAST_STREAMING),
        }],
    }
}

fn miracast_card(settings: &Settings, live: bool) -> ProtocolCard {
    let choices = if LINUX {
        vec![Choice {
            label: "Leave Wi-Fi while waiting",
            hint: "For Wi-Fi cards that cannot use Wi-Fi Direct and a network at once.",
            control: Control::switch(settings.protocols.miracast_release_wifi, |s, on| {
                s.protocols.miracast_release_wifi = on;
            }),
        }]
    } else {
        Vec::new()
    };
    ProtocolCard {
        title: "Miracast",
        description: "Mirror to smart TVs and Miracast adapters, and receive from Windows and Android.",
        available: true,
        on: settings.protocols.miracast,
        live,
        on_change: master(|s, on| s.protocols.miracast = on),
        choices,
    }
}
