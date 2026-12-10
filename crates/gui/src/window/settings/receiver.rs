//! Settings · Receiver: the name peers see, which protocols advertise
//! this host, and the idle screen.

use std::rc::Rc;

use freya::prelude::*;
use freya::radio::{Radio, use_radio};

use super::gpu::use_debounced_commit;
use crate::config;
use crate::device_name;
use crate::services::Services;
use crate::state::{AppChannel, AppState};
use crate::theme::{Palette, radius, size};
use crate::ui::{
    Button, ButtonKind, TextField, Toggle, caption, mono, paragraph_text, text, use_palette,
};

/// The longest mDNS label: 63 bytes.
const MAX_NAME_BYTES: usize = 63;

/// What the override field holds.
#[derive(Clone, Debug, PartialEq, Eq)]
enum NameInput {
    /// Empty: the default name applies.
    Default,
    /// A usable name, trimmed.
    Name(String),
    /// Not usable, and why.
    Invalid(String),
}

impl NameInput {
    fn parse(raw: &str) -> Self {
        let trimmed = raw.trim();
        if trimmed.is_empty() {
            return Self::Default;
        }
        if trimmed.chars().any(char::is_control) {
            return Self::Invalid("Control characters are not allowed.".to_owned());
        }
        let bytes = trimmed.len();
        if bytes > MAX_NAME_BYTES {
            return Self::Invalid(format!(
                "{bytes} bytes: an mDNS label holds {MAX_NAME_BYTES} at most."
            ));
        }
        Self::Name(trimmed.to_owned())
    }

    /// The text to persist; `None` while invalid.
    fn stored(&self) -> Option<String> {
        match self {
            Self::Default => Some(String::new()),
            Self::Name(name) => Some(name.clone()),
            Self::Invalid(_) => None,
        }
    }
}

/// One advertise toggle: the receiver it keeps and its mDNS record.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Advert {
    AirPlay,
    Chromecast,
    Native,
    Miracast,
}

impl Advert {
    const ALL: [Self; 4] = [
        Self::AirPlay,
        Self::Chromecast,
        Self::Native,
        Self::Miracast,
    ];

    const fn label(self) -> &'static str {
        match self {
            Self::AirPlay => "AirPlay 2",
            Self::Chromecast => "Chromecast",
            Self::Native => "ferricast native",
            Self::Miracast => "Miracast",
        }
    }

    const fn hint(self) -> &'static str {
        match self {
            Self::AirPlay => "_airplay._tcp + _raop._tcp · TCP 7000/7100 + UDP 6000/6001/7011",
            Self::Chromecast => "_googlecast._tcp · castv2 with Google CA",
            Self::Native => "_googlecast._tcp · openscreen wire (Cast Streaming mirror)",
            Self::Miracast => {
                "_display._tcp · TCP 7236/7250 · requires WiFi-Direct on Linux/Windows · macOS = MS-MICE only"
            }
        }
    }

    /// Whether this build has the receiver at all.
    const fn compiled(self) -> bool {
        match self {
            Self::AirPlay => cfg!(feature = "airplay"),
            Self::Chromecast | Self::Native => cfg!(feature = "chromecast"),
            Self::Miracast => true,
        }
    }

    const fn get(self, receiver: &config::Receiver) -> bool {
        match self {
            Self::AirPlay => receiver.advertise_airplay,
            Self::Chromecast => receiver.advertise_chromecast,
            Self::Native => receiver.advertise_ferricast,
            Self::Miracast => receiver.advertise_miracast,
        }
    }

    const fn set(self, receiver: &mut config::Receiver, on: bool) {
        match self {
            Self::AirPlay => receiver.advertise_airplay = on,
            Self::Chromecast => receiver.advertise_chromecast = on,
            Self::Native => receiver.advertise_ferricast = on,
            Self::Miracast => receiver.advertise_miracast = on,
        }
    }
}

/// The receivers start-up builds (see `main.rs`): a protocol switched on
/// in Settings · Protocols whose advertise toggle is on, by the manager's
/// protocol names.
fn wanted_receivers(
    receiver: &config::Receiver,
    protocols: &config::Protocols,
) -> Vec<&'static str> {
    let mut wanted = Vec::new();
    if Advert::AirPlay.compiled() && protocols.airplay && receiver.advertise_airplay {
        wanted.push("airplay");
    }
    if Advert::Chromecast.compiled()
        && protocols.chromecast
        && (receiver.advertise_chromecast || receiver.advertise_ferricast)
    {
        wanted.push("chromecast");
    }
    if protocols.miracast && receiver.advertise_miracast {
        wanted.push("miracast");
    }
    wanted
}

/// The mDNS service types those receivers publish.
fn service_types(receivers: &[&str]) -> String {
    let types: Vec<&str> = receivers
        .iter()
        .map(|protocol| match *protocol {
            "airplay" => "_airplay._tcp / _raop._tcp",
            "chromecast" => "_googlecast._tcp",
            "miracast" => "_display._tcp",
            other => other,
        })
        .collect();
    if types.is_empty() {
        "nothing advertised".to_owned()
    } else {
        types.join(" · ")
    }
}

/// Change the receiver settings and save them.
fn update(mut radio: Radio<AppState, AppChannel>, change: impl FnOnce(&mut config::Receiver)) {
    change(&mut radio.write().settings.get_or_insert_default().receiver);
    Services::get().persist_settings();
}

#[derive(Clone, Copy, PartialEq)]
pub struct ReceiverTab;

impl Component for ReceiverTab {
    fn render(&self) -> impl IntoElement {
        let p = use_palette();
        let radio = use_radio::<AppState, AppChannel>(AppChannel::Settings);
        let network = use_radio::<AppState, AppChannel>(AppChannel::Network);
        let (receiver, protocols) = radio
            .read()
            .settings
            .as_ref()
            .map(|s| (s.receiver.clone(), s.protocols.clone()))
            .unwrap_or_default();
        let name_text = use_state(|| receiver.display_name.clone());
        let default_name = use_hook(device_name::default_display_name);
        let mut running = use_state(|| None::<Vec<&'static str>>);
        use_hook(move || {
            let manager = Services::get().manager;
            spawn(async move {
                let registered = manager.read().await.registered_receivers();
                running.set(Some(registered));
            });
        });
        use_debounced_commit(
            name_text,
            Rc::new(move |raw: String| {
                let Some(stored) = NameInput::parse(&raw).stored() else {
                    return;
                };
                let unchanged = radio
                    .read()
                    .settings
                    .as_ref()
                    .is_some_and(|s| s.receiver.display_name == stored);
                if !unchanged {
                    update(radio, |r| r.display_name = stored);
                }
            }),
        );

        let input = NameInput::parse(&name_text.read());
        let preview = match &input {
            NameInput::Name(name) => name.clone(),
            NameInput::Default | NameInput::Invalid(_) => {
                device_name::effective(&receiver.display_name)
            }
        };
        let today = device_name::advertised().map_or_else(
            || device_name::effective(&receiver.display_name),
            str::to_owned,
        );
        let wanted = wanted_receivers(&receiver, &protocols);
        let interfaces = network.read().network.interfaces.join(", ");
        let status = match running.read().as_ref() {
            None => "Reading the running receivers…".to_owned(),
            Some(running) if *running != wanted || preview != today => {
                "Restart ferricast to apply: receivers keep the name and records they started with."
                    .to_owned()
            }
            Some(running) if running.is_empty() => "No receiver is running.".to_owned(),
            Some(_) if interfaces.is_empty() => {
                "Advertised now · no network interface is up.".to_owned()
            }
            Some(_) => format!("Advertised now on {interfaces}."),
        };

        ScrollView::new()
            .width(Size::fill())
            .height(Size::fill())
            .child(
                rect()
                    .width(Size::fill())
                    .padding(Gaps::new(0., 0., 24., 0.))
                    .child(text("Display name", size::H2, p.fg_default))
                    .child(rect().margin(Gaps::new(6., 0., 0., 0.)).child(text(
                        "What sender pickers show when they discover this host on the LAN.",
                        size::BODY,
                        p.fg_muted,
                    )))
                    .child(name_columns(&p, &today, &default_name))
                    .child(override_row(&p, name_text, &input))
                    .child(
                        rect()
                            .margin(Gaps::new(24., 0., 6., 0.))
                            .child(caption("PEERS WILL SEE", &p)),
                    )
                    .child(peers_card(&p, preview, &wanted, status))
                    .child(advertise_section(&p, &receiver, radio)),
            )
    }
}

/// The muted card previewing the name and records peers will see.
fn peers_card(p: &Palette, name: String, wanted: &[&str], status: String) -> Rect {
    rect()
        .width(Size::fill())
        .height(Size::px(72.))
        .corner_radius(radius::ROW)
        .background(Color::from(p.bg_surface_alt))
        .padding(Gaps::new(10., 16., 0., 16.))
        .child(text(name, size::BODY_LG, p.fg_default))
        .child(rect().margin(Gaps::new(8., 0., 0., 0.)).child(mono(
            service_types(wanted),
            size::CAPTION,
            p.fg_muted,
        )))
        .child(rect().margin(Gaps::new(4., 0., 0., 0.)).child(text(
            status,
            size::CAPTION,
            p.fg_subtle,
        )))
}

/// The advertise toggles and the idle-screen toggle.
fn advertise_section(
    p: &Palette,
    receiver: &config::Receiver,
    radio: Radio<AppState, AppChannel>,
) -> Rect {
    rect()
        .width(Size::fill())
        .child(rect().margin(Gaps::new(20., 0., 6., 0.)).child(text(
            "Advertise",
            size::H2,
            p.fg_default,
        )))
        .children(Advert::ALL.into_iter().map(|advert| {
            let compiled = advert.compiled();
            toggle_row(
                p,
                advert.label(),
                if compiled {
                    advert.hint()
                } else {
                    "Not in this build"
                },
                Toggle::new(compiled && advert.get(receiver))
                    .enabled(compiled)
                    .on_change(move |on| update(radio, |r| advert.set(r, on))),
            )
            .into_element()
        }))
        .child(rect().margin(Gaps::new(20., 0., 6., 0.)).child(text(
            "Idle screen",
            size::H2,
            p.fg_default,
        )))
        .child(toggle_row(
            p,
            "AMOLED idle screen",
            "True black for OLED panels",
            Toggle::new(receiver.amoled).on_change(move |on| update(radio, |r| r.amoled = on)),
        ))
        .child(toggle_row(
            p,
            "Confirm incoming casts",
            "Ask before a sender takes this screen · auto-rejects after 15 s",
            Toggle::new(receiver.confirm_incoming).on_change(move |on| {
                update(radio, |r| r.confirm_incoming = on);
                Services::get().set_confirm_incoming(on);
            }),
        ))
        .child(
            rect().margin(Gaps::new(12., 0., 0., 0.)).child(
                Button::new("Open receiver screen")
                    .kind(ButtonKind::Quiet)
                    .size(Size::px(200.), 32.)
                    .on_press(|()| Services::get().open_receiver_screen()),
            ),
        )
}

/// TODAY and DEFAULT side by side.
fn name_columns(p: &Palette, today: &str, default_name: &str) -> Rect {
    let column = |key: &'static str, key_color, value: String, value_color, hint: &'static str| {
        rect()
            .width(Size::px(506.))
            .spacing(4.)
            .child(text(key, size::CAPTION, key_color))
            .child(mono(value, size::BODY, value_color))
            .child(paragraph_text(hint, size::CAPTION, p.fg_muted))
    };
    rect()
        .width(Size::fill())
        .margin(Gaps::new(20., 0., 0., 0.))
        .horizontal()
        .spacing(22.)
        .child(column(
            "TODAY",
            p.fg_muted,
            format!("\"{today}\""),
            p.fg_default,
            "What every receiver advertises in this session.",
        ))
        .child(column(
            "DEFAULT",
            p.accent,
            format!("\"{default_name}\""),
            p.accent,
            "This device's model name, else its host name. Used while the override is empty.",
        ))
}

/// The override field with its label, hint and validation line.
fn override_row(p: &Palette, value: State<String>, input: &NameInput) -> Rect {
    rect()
        .width(Size::fill())
        .margin(Gaps::new(20., 0., 0., 0.))
        .horizontal()
        .content(Content::Flex)
        .child(
            rect()
                .width(Size::px(288.))
                .spacing(4.)
                .child(text("Device name (override)", size::BODY, p.fg_default))
                .child(text(
                    "mDNS label · 1–63 bytes · trimmed · no control chars.",
                    size::CAPTION,
                    p.fg_muted,
                )),
        )
        .child(
            rect()
                .width(Size::px(600.))
                .spacing(6.)
                .child(TextField::new(value, "Empty uses the default name").size(Size::fill(), 40.))
                .maybe_child(match input {
                    NameInput::Invalid(reason) => {
                        Some(text(reason.clone(), size::CAPTION, p.signal_error))
                    }
                    NameInput::Default | NameInput::Name(_) => None,
                }),
        )
}

/// A settings row: label and hint on the left, a toggle on the right.
fn toggle_row(p: &Palette, label: &'static str, hint: &'static str, toggle: Toggle) -> Rect {
    rect()
        .width(Size::fill())
        .height(Size::px(52.))
        .padding(Gaps::new(8., 14., 0., 0.))
        .horizontal()
        .content(Content::Flex)
        .child(
            rect()
                .width(Size::flex(1.))
                .spacing(4.)
                .child(text(label, size::BODY, p.fg_default))
                .child(text(hint, size::CAPTION, p.fg_muted)),
        )
        .child(toggle)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_override_is_trimmed_and_empty_means_default() {
        assert_eq!(NameInput::parse("   "), NameInput::Default);
        assert_eq!(
            NameInput::parse("  Studio  "),
            NameInput::Name("Studio".to_owned())
        );
        assert_eq!(NameInput::Default.stored(), Some(String::new()));
    }

    #[test]
    fn the_override_must_fit_an_mdns_label() {
        assert!(matches!(
            NameInput::parse(&"a".repeat(64)),
            NameInput::Invalid(_)
        ));
        assert!(matches!(
            NameInput::parse(&"a".repeat(63)),
            NameInput::Name(_)
        ));
        // Multi-byte characters count in bytes, not chars.
        assert!(matches!(
            NameInput::parse(&"é".repeat(32)),
            NameInput::Invalid(_)
        ));
        assert!(matches!(
            NameInput::parse("Tab\there"),
            NameInput::Invalid(_)
        ));
        assert_eq!(NameInput::parse("Tab\there").stored(), None);
    }

    #[test]
    fn native_keeps_the_cast_receiver() {
        let receiver = config::Receiver {
            advertise_airplay: false,
            advertise_chromecast: false,
            advertise_ferricast: true,
            advertise_miracast: false,
            ..config::Receiver::default()
        };
        let protocols = config::Protocols::default();
        let wanted = wanted_receivers(&receiver, &protocols);
        assert_eq!(wanted.contains(&"chromecast"), cfg!(feature = "chromecast"));
        assert!(!wanted.contains(&"miracast"));
        let off = config::Protocols {
            chromecast: false,
            ..config::Protocols::default()
        };
        assert!(!wanted_receivers(&receiver, &off).contains(&"chromecast"));
    }

    #[test]
    fn service_types_name_the_real_records() {
        assert_eq!(service_types(&[]), "nothing advertised");
        assert_eq!(
            service_types(&["chromecast", "miracast"]),
            "_googlecast._tcp · _display._tcp"
        );
    }
}
