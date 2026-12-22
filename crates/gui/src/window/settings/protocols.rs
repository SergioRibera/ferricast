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
use crate::ui::{
    Button, ButtonKind, Chip, ChipTone, Select, Toggle, card, divider, paragraph_text, text,
    use_palette,
};

const AIRPLAY: bool = cfg!(feature = "airplay");
const CHROMECAST: bool = cfg!(feature = "chromecast");
const CAST_STREAMING: bool = cfg!(all(
    feature = "chromecast",
    any(feature = "libopus", feature = "opus-rs")
));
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
                    && devices
                        .devices
                        .get(id)
                        .is_some_and(|d| d.protocol == protocol)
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
    /// A row of small buttons.
    Buttons(Vec<Action>),
}

/// A button of a [`Control::Buttons`] row.
#[derive(Clone, PartialEq)]
struct Action {
    label: &'static str,
    on_press: EventHandler<()>,
}

impl Action {
    fn new(label: &'static str, on_press: impl FnMut(()) + 'static) -> Self {
        Self {
            label,
            on_press: EventHandler::new(on_press),
        }
    }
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
            other @ (Self::Select { .. } | Self::Buttons(_)) => other,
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
                Select::new(options.clone(), selected.clone(), move |v| {
                    on_change.call(v);
                })
                .width(200.)
                .into_element()
            }
            Self::Buttons(actions) => rect()
                .horizontal()
                .spacing(8.)
                .children(actions.iter().map(|action| {
                    let on_press = action.on_press.clone();
                    Button::new(action.label)
                        .kind(ButtonKind::Quiet)
                        .size(Size::px(96.), 32.)
                        .on_press(move |()| on_press.call(()))
                        .into_element()
                }))
                .into_element(),
        }
    }
}

/// One choice a protocol offers.
#[derive(Clone, PartialEq)]
struct Choice {
    label: &'static str,
    hint: &'static str,
    /// A line on the current state, under the hint.
    status: Option<String>,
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
                    .width(Size::fill())
                    .margin(Gaps::new(4., 0., 0., 0.))
                    .child(paragraph_text(description, size::BODY, p.fg_muted)),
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
                .child(paragraph_text(choice.hint, size::CAPTION, p.fg_muted))
                .maybe_child(
                    choice
                        .status
                        .clone()
                        .map(|status| text(status, size::CAPTION, p.fg_default)),
                ),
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
    let interface = settings
        .protocols
        .airplay_interface
        .clone()
        .unwrap_or_default();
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
                status: None,
                control: Control::switch(receiver.airplay_pin, |s, on| {
                    s.receiver.airplay_pin = on;
                }),
            },
            Choice {
                label: "Play videos sent as links",
                hint: "For apps that cast a video instead of the screen.",
                status: None,
                control: Control::switch(receiver.advertise_video, |s, on| {
                    s.receiver.advertise_video = on;
                }),
            },
            Choice {
                label: "Network",
                hint: "Where Apple devices can find this computer.",
                status: None,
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
        choices: vec![
            Choice {
                label: "Low-latency mirroring",
                hint: "Cast Streaming on devices that have it; the others play a slower HLS stream.",
                status: None,
                control: Control::switch(settings.protocols.cast_streaming, |s, on| {
                    s.protocols.cast_streaming = on;
                })
                .available(CAST_STREAMING),
            },
            cast_device_choice(settings),
        ],
    }
}

/// "Device certificate": what signs this receiver for Android and Chrome.
fn cast_device_choice(settings: &Settings) -> Choice {
    let files = crate::live::cast_device(settings);
    let status = files
        .as_ref()
        .map_or_else(|| "Not signed".to_owned(), cast_device::status);
    let control = if crate::live::cast_device_from_flags() {
        Control::Buttons(Vec::new())
    } else if files.is_some() {
        Control::Buttons(vec![
            Action::new("Change", |()| cast_device::choose()),
            Action::new("Remove", |()| {
                edit_settings(|s| {
                    s.receiver.cast_device_cert = None;
                    s.receiver.cast_device_key = None;
                    s.receiver.cast_crl = None;
                });
            }),
        ])
    } else {
        Control::Buttons(vec![Action::new("Choose…", |()| cast_device::choose())])
    };
    Choice {
        label: "Device certificate",
        hint: "Lets Android and Chrome trust this receiver. Use the certificate and key of a \
               Cast device you own.",
        status: Some(if crate::live::cast_device_from_flags() {
            format!("{status} · set on the command line")
        } else {
            status
        }),
        control,
    }
}

/// Choosing the Cast device certificate and showing its state.
#[cfg(feature = "chromecast")]
mod cast_device {
    use std::path::PathBuf;

    use freya::prelude::spawn;
    use istmo_file_picker::{FilePickerClient, PickConfig};

    use crate::live::{CastDeviceFiles, cast_auth};
    use crate::services::Services;
    use crate::state::{AppChannel, NoticeLevel};

    /// "Signed as …", or why it is not.
    pub(super) fn status(files: &CastDeviceFiles) -> String {
        match cast_auth::load(files) {
            Ok(auth) => {
                let name = auth.common_name().unwrap_or("a Cast device");
                let until =
                    chrono::DateTime::<chrono::Local>::from(auth.not_after()).format("%-d %b %Y");
                if auth.is_expired() {
                    format!("Signed as {name} · expired on {until}")
                } else {
                    format!("Signed as {name} · valid until {until}")
                }
            }
            Err(reason) => format!("Not signed · {reason}"),
        }
    }

    /// Ask for the certificate, then for its key (unless the same file
    /// holds it), and keep them if they work together.
    pub(super) fn choose() {
        spawn(async move {
            let Ok(Some(files)) = tokio::spawn(pick()).await else {
                return;
            };
            let check = files.clone();
            let loaded = tokio::task::spawn_blocking(move || cast_auth::load(&check))
                .await
                .unwrap_or_else(|e| Err(e.to_string()));
            match loaded {
                Ok(_) => super::edit_settings(|s| {
                    s.receiver.cast_device_cert = Some(files.cert.display().to_string());
                    s.receiver.cast_device_key = Some(files.key.display().to_string());
                }),
                Err(reason) => {
                    let mut station = Services::get().station;
                    station.write_channel(AppChannel::Notices).notify(
                        NoticeLevel::Warning,
                        format!("That certificate cannot sign this receiver: {reason}"),
                        None,
                    );
                }
            }
        });
    }

    async fn pick() -> Option<CastDeviceFiles> {
        let runtime = crate::runtime::current()?;
        let picker = FilePickerClient::from_runtime(&runtime)
            .inspect_err(|e| tracing::warn!("file picker unavailable: {e}"))
            .ok()?;
        let cert = pick_one(&picker, "Choose the device certificate").await?;
        let probe = CastDeviceFiles {
            cert: cert.clone(),
            key: cert.clone(),
            crl: None,
        };
        // A PEM file with the key next to the certificate needs no
        // second dialog.
        let holds_key = tokio::task::spawn_blocking(move || cast_auth::load(&probe).is_ok())
            .await
            .unwrap_or(false);
        let key = if holds_key {
            cert.clone()
        } else {
            pick_one(&picker, "Choose the device key").await?
        };
        Some(CastDeviceFiles {
            cert,
            key,
            crl: None,
        })
    }

    async fn pick_one(picker: &FilePickerClient, title: &str) -> Option<PathBuf> {
        let config = PickConfig {
            dialog_title: Some(title.to_owned()),
            ..PickConfig::default()
        };
        let file = picker
            .pick_file(config)
            .await
            .inspect_err(|e| tracing::warn!("file picker failed: {e}"))
            .ok()??;
        let path = picker
            .path(file.handle)
            .await
            .inspect_err(|e| tracing::warn!("picked file has no path: {e}"))
            .ok()??;
        Some(PathBuf::from(path))
    }
}

/// Builds without Chromecast never show the card's choices.
#[cfg(not(feature = "chromecast"))]
mod cast_device {
    use crate::live::CastDeviceFiles;

    pub(super) fn status(_files: &CastDeviceFiles) -> String {
        String::new()
    }

    pub(super) fn choose() {}
}

fn miracast_card(settings: &Settings, live: bool) -> ProtocolCard {
    let choices = if LINUX {
        vec![Choice {
            label: "Leave Wi-Fi while waiting",
            hint: "For Wi-Fi cards that cannot use Wi-Fi Direct and a network at once.",
            status: None,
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
