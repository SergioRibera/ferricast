//! Settings · Receiver: the name peers see, which protocols advertise
//! this host, the reception screen with its gallery and clock, and what
//! happens when someone casts.

mod gallery;
mod reception;
pub(crate) mod source_dialog;

use std::rc::Rc;

use freya::prelude::*;
use freya::radio::use_radio;

use super::gpu::use_debounced_commit;
use crate::config;
use crate::device_name;
use crate::services::Services;
use crate::state::{AppChannel, AppState};
use crate::theme::{Palette, size};
use crate::ui::{TextField, Toggle, text, use_palette};

use self::reception::ReceptionSections;
use self::source_dialog::{Editing, SourceDialog};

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
            return Self::Invalid("Tabs and line breaks are not allowed.".to_owned());
        }
        let bytes = trimmed.len();
        if bytes > MAX_NAME_BYTES {
            return Self::Invalid(format!(
                "Too long: {bytes} bytes, {MAX_NAME_BYTES} at most."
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
    Miracast,
}

impl Advert {
    const ALL: [Self; 3] = [Self::AirPlay, Self::Chromecast, Self::Miracast];

    const fn label(self) -> &'static str {
        match self {
            Self::AirPlay => "AirPlay 2",
            Self::Chromecast => "Chromecast",
            Self::Miracast => "Miracast",
        }
    }

    /// Who casts through it.
    const fn hint(self) -> &'static str {
        match self {
            Self::AirPlay => "iPhone, iPad and Mac",
            Self::Chromecast => "Android phones and Chrome",
            Self::Miracast => "Windows and Android · needs Wi-Fi Direct",
        }
    }

    /// Whether this build has the receiver at all.
    const fn compiled(self) -> bool {
        match self {
            Self::AirPlay => cfg!(feature = "airplay"),
            Self::Chromecast => cfg!(feature = "chromecast"),
            Self::Miracast => true,
        }
    }

    const fn get(self, receiver: &config::Receiver) -> bool {
        match self {
            Self::AirPlay => receiver.advertise_airplay,
            Self::Chromecast => receiver.advertise_chromecast,
            Self::Miracast => receiver.advertise_miracast,
        }
    }

    const fn set(self, receiver: &mut config::Receiver, on: bool) {
        match self {
            Self::AirPlay => receiver.advertise_airplay = on,
            Self::Chromecast => receiver.advertise_chromecast = on,
            Self::Miracast => receiver.advertise_miracast = on,
        }
    }
}

/// The receivers that run: a protocol switched on in Settings · Protocols
/// whose advertise toggle is on, by the manager's protocol names.
fn wanted_receivers(
    receiver: &config::Receiver,
    protocols: &config::Protocols,
) -> Vec<&'static str> {
    let mut wanted = Vec::new();
    if Advert::AirPlay.compiled() && protocols.airplay && receiver.advertise_airplay {
        wanted.push("airplay");
    }
    if Advert::Chromecast.compiled() && protocols.chromecast && receiver.advertise_chromecast {
        wanted.push("chromecast");
    }
    if protocols.miracast && receiver.advertise_miracast {
        wanted.push("miracast");
    }
    wanted
}

/// Change the receiver settings and save them.
fn update(change: impl FnOnce(&mut config::Receiver)) {
    super::edit_settings(|s| change(&mut s.receiver));
}

/// Change the reception screen settings and save them.
fn update_reception(change: impl FnOnce(&mut config::Reception)) {
    super::edit_settings(|s| change(&mut s.reception));
}

/// Change gallery source `id`.
fn update_source(id: uuid::Uuid, change: impl FnOnce(&mut crate::gallery::Source)) {
    update_reception(|r| {
        if let Some(source) = r.sources.iter_mut().find(|s| s.id == id) {
            change(source);
        }
    });
}

/// Add `source`, or replace the one with its id.
fn save_source(source: crate::gallery::Source) {
    update_reception(|r| match r.sources.iter_mut().find(|s| s.id == source.id) {
        Some(slot) => *slot = source,
        None => r.sources.push(source),
    });
}

/// Remove gallery source `id`, and its key when no other source uses it.
fn remove_source(id: uuid::Uuid) {
    let mut removed = None;
    let mut remaining = Vec::new();
    update_reception(|r| {
        removed = r.sources.iter().find(|s| s.id == id).cloned();
        r.sources.retain(|s| s.id != id);
        remaining.clone_from(&r.sources);
    });
    if let Some(removed) = removed {
        // Called from the source dialog, which closes right after.
        spawn_in_window(async move {
            crate::gallery::keys::Keys::get()
                .release(&removed, &remaining)
                .await;
        });
    }
}

/// Tell the user a key lasts only this session: there is no keyring.
fn key_not_remembered() {
    let mut station = Services::get().station;
    station.write_channel(AppChannel::Notices).notify(
        crate::state::NoticeLevel::Warning,
        "No system keyring: the key works until ferricast quits, then it has to be entered again.",
        None,
    );
}

/// A section heading with the space the page puts above it.
fn section_title(p: &Palette, title: &'static str) -> Rect {
    rect()
        .margin(Gaps::new(28., 0., 6., 0.))
        .child(text(title, size::H2, p.fg_default))
}

#[derive(Clone, Copy, PartialEq)]
pub struct ReceiverTab;

impl Component for ReceiverTab {
    fn render(&self) -> impl IntoElement {
        let p = use_palette();
        let radio = use_radio::<AppState, AppChannel>(AppChannel::Settings);
        let network = use_radio::<AppState, AppChannel>(AppChannel::Network);
        let (receiver, protocols, reception) = radio
            .read()
            .settings
            .as_ref()
            .map(|s| (s.receiver.clone(), s.protocols.clone(), s.reception.clone()))
            .unwrap_or_default();
        let editing = use_state(|| None::<Editing>);
        let name_text = use_state(|| receiver.display_name.clone());
        let default_name = use_hook(device_name::default_display_name);
        let mut running = use_state(|| None::<bool>);
        use_hook(move || {
            let manager = Services::get().manager;
            spawn(async move {
                let started = manager.read().await.receivers_running();
                running.set(Some(started));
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
                    update(|r| r.display_name = stored);
                }
            }),
        );

        let input = NameInput::parse(&name_text.read());
        let wanted = wanted_receivers(&receiver, &protocols);
        let interfaces = network.read().network.interfaces.join(", ");
        let status = match *running.read() {
            None => String::new(),
            Some(_) if wanted.is_empty() => "Nothing can cast to this computer.".to_owned(),
            Some(false) => "Off · turn on Start receiver too in General.".to_owned(),
            Some(true) if interfaces.is_empty() => "On · no network connection.".to_owned(),
            Some(true) => format!("On · visible on {interfaces}."),
        };

        ScrollView::new()
            .width(Size::fill())
            .height(Size::fill())
            .child(
                rect()
                    .width(Size::fill())
                    .padding(Gaps::new(0., 16., 24., 0.))
                    .child(name_section(&p, name_text, &input, &default_name))
                    .child(advertise_section(&p, &receiver, status))
                    .child(ReceptionSections {
                        receiver: receiver.clone(),
                        reception,
                        editing,
                    }),
            )
            .maybe_child(editing.read().clone().map(|current| {
                rect().key(current.source.id).child(SourceDialog {
                    editing: current,
                    open: editing,
                })
            }))
    }
}

/// The name other devices list this computer under.
fn name_section(p: &Palette, value: State<String>, input: &NameInput, default_name: &str) -> Rect {
    let hint = match input {
        NameInput::Invalid(reason) => text(reason.clone(), size::CAPTION, p.signal_error),
        NameInput::Default | NameInput::Name(_) => text(
            format!(
                "What phones and computers show when they look for a screen. Empty uses \"{default_name}\"."
            ),
            size::CAPTION,
            p.fg_muted,
        ),
    };
    rect()
        .width(Size::fill())
        .spacing(8.)
        .child(text("Name", size::H2, p.fg_default))
        .child(TextField::new(value, default_name.to_owned()).size(Size::px(480.), 40.))
        .child(hint)
}

/// The advertise toggles.
fn advertise_section(p: &Palette, receiver: &config::Receiver, status: String) -> Rect {
    rect()
        .width(Size::fill())
        .child(rect().margin(Gaps::new(28., 0., 4., 0.)).child(text(
            "Receive from",
            size::H2,
            p.fg_default,
        )))
        .child(rect().margin(Gaps::new(0., 0., 8., 0.)).child(text(
            status,
            size::CAPTION,
            p.fg_muted,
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
                    .on_change(move |on| update(|r| advert.set(r, on))),
            )
            .into_element()
        }))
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
    fn a_receiver_needs_its_protocol_and_its_advert() {
        let receiver = config::Receiver {
            advertise_airplay: false,
            advertise_chromecast: true,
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
}
