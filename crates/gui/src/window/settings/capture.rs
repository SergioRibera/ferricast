//! Settings · Capture: the capture provider, the default source kind and
//! the capture defaults a cast starts with.

use std::borrow::Cow;

use freya::prelude::*;
use freya::radio::use_radio;

use super::{Control, current, edit_settings, setting_row};
use crate::config::SourceKind;
use crate::state::{AppChannel, AppState};
use crate::theme::{Palette, size};
use crate::ui::{Select, Toggle, caption, card, mono, stroke, text, use_interaction, use_palette};

/// The crate every capture goes through.
const PROVIDER: &str = "istmo-screen-capture";
/// Its version as the workspace lockfile resolved it.
const PROVIDER_VERSION: &str = match option_env!("FERRICAST_CAPTURE_PROVIDER_VERSION") {
    Some(version) => version,
    None => "",
};

/// The platform backends the provider picks from on this OS, in its
/// order of preference.
const fn platform_backends() -> &'static str {
    if cfg!(target_os = "linux") {
        "ext-image-copy · wlr-screencopy · X11 (XShm) · Portal (xdg-desktop-portal + PipeWire)"
    } else if cfg!(target_os = "windows") {
        "Windows.Graphics.Capture · DXGI Desktop Duplication"
    } else if cfg!(target_os = "macos") {
        "ScreenCaptureKit"
    } else if cfg!(target_os = "android") {
        "MediaProjection"
    } else {
        "no capture backend on this platform"
    }
}

fn provider_label() -> String {
    if PROVIDER_VERSION.is_empty() {
        PROVIDER.to_owned()
    } else {
        format!("{PROVIDER} {PROVIDER_VERSION}")
    }
}

/// The subtitle of the tab.
#[must_use]
pub fn subtitle() -> String {
    format!("Capture · provider = {}", provider_label())
}

/// The monitors the default can be chosen from, as `(id, label)`.
#[derive(Clone, PartialEq)]
enum Monitors {
    Loading,
    Ready(Vec<(String, String)>),
}

#[derive(Clone, Copy, PartialEq)]
pub struct CaptureTab;

impl Component for CaptureTab {
    #[expect(
        clippy::too_many_lines,
        reason = "the column reads top to bottom: provider, source kind, defaults"
    )]
    fn render(&self) -> impl IntoElement {
        let p = use_palette();
        let settings_radio = use_radio::<AppState, AppChannel>(AppChannel::Settings);
        let capture = current(&settings_radio.read()).capture;
        let release_wifi = current(&settings_radio.read()).protocols.miracast_release_wifi;
        let mut monitors = use_state(|| Monitors::Loading);
        use_hook(move || {
            spawn(async move {
                monitors.set(Monitors::Ready(crate::system_sources::monitors().await));
            });
        });
        let enumerated = crate::local::sources()
            .map(|s| {
                s.capabilities()
                    .iter()
                    .map(|c| format!("{c:?}").to_lowercase())
                    .collect::<Vec<_>>()
            })
            .unwrap_or_default();

        let selected_monitor = capture.default_monitor.clone().unwrap_or_default();
        let monitor_options: Vec<(String, Cow<'static, str>)> = match &*monitors.read() {
            Monitors::Loading => vec![(
                selected_monitor.clone(),
                Cow::Borrowed("Looking for monitors…"),
            )],
            Monitors::Ready(list) => {
                let mut options: Vec<(String, Cow<'static, str>)> = list
                    .iter()
                    .map(|(id, label)| (id.clone(), Cow::Owned(label.clone())))
                    .collect();
                if !options.iter().any(|(id, _)| *id == selected_monitor) {
                    options.push((
                        selected_monitor.clone(),
                        Cow::Owned(format!("{selected_monitor} (not connected)")),
                    ));
                }
                options
            }
        };
        let monitor = Select::new(monitor_options, selected_monitor, |id: String| {
            edit_settings(|s| s.capture.default_monitor = (!id.is_empty()).then_some(id));
        })
        .width(240.);
        let audio = Toggle::new(capture.include_audio)
            .on_change(|on| edit_settings(|s| s.capture.include_audio = on));
        let release = Toggle::new(release_wifi).on_change(|on| {
            edit_settings(|s| s.protocols.miracast_release_wifi = on);
        });

        let ports = ports_select(settings_ports(&current(&settings_radio.read())));

        rect()
            .width(Size::fill())
            .child(
                card(&p)
                    .height(Size::px(128.))
                    .padding(Gaps::new(14., 24., 0., 24.))
                    .child(text("Capture provider", size::BODY_LG, p.fg_default))
                    .child(
                        rect()
                            .margin(Gaps::new(6., 0., 0., 0.))
                            .child(mono(provider_label(), size::BODY_LG, p.accent)),
                    )
                    .child(
                        rect()
                            .margin(Gaps::new(4., 0., 0., 0.))
                            .child(text(platform_backends(), size::LABEL, p.fg_muted)),
                    )
                    .child(
                        rect().margin(Gaps::new(7., 0., 0., 0.)).child(text(
                            if enumerated.is_empty() {
                                "This session lists no sources up front: the system picker chooses at cast time.".to_owned()
                            } else {
                                format!("This session lists: {}.", enumerated.join(", "))
                            },
                            size::CAPTION,
                            p.fg_subtle,
                        )),
                    ),
            )
            .child(
                rect()
                    .margin(Gaps::new(20., 0., 8., 0.))
                    .child(caption("SOURCE KIND · at cast time", &p)),
            )
            .child(
                rect()
                    .width(Size::fill())
                    .horizontal()
                    .content(Content::Flex)
                    .spacing(16.)
                    .child(SourceCard {
                        kind: SourceKind::Screen,
                        selected: capture.source_kind == SourceKind::Screen,
                    })
                    .child(SourceCard {
                        kind: SourceKind::Window,
                        selected: capture.source_kind == SourceKind::Window,
                    }),
            )
            .child(
                rect()
                    .margin(Gaps::new(20., 0., 8., 0.))
                    .child(caption("DEFAULTS", &p)),
            )
            .child(setting_row(
                &p,
                "Default monitor",
                "Falls back to primary if the chosen one disappears.",
                (Control::Select, monitor.into_element()),
                56.,
            ))
            .child(setting_row(
                &p,
                "Send system audio by default",
                "Matches `cast --audio`. Can be overridden per session.",
                (Control::Toggle, audio.into_element()),
                56.,
            ))
            .maybe_child(cfg!(target_os = "linux").then(|| {
                setting_row(
                    &p,
                    "Miracast: release WiFi for P2P (Linux)",
                    "For WiFi adapters that can't hold a second interface (mt7925e).",
                    (Control::Toggle, release.into_element()),
                    56.,
                )
            }))
            .child(setting_row(
                &p,
                "Stream ports",
                "Where casts and the Miracast receiver listen · `--port-min/--port-max` win",
                (Control::Select, ports.into_element()),
                56.,
            ))
    }
}

/// The range the firewall rules ferricast ships open (`nix/ports.nix`).
const PINNED_PORTS: (u16, u16) = (7300, 7331);

/// The stored range, when both ends are set.
fn settings_ports(settings: &crate::config::Settings) -> Option<(u16, u16)> {
    settings.protocols.port_min.zip(settings.protocols.port_max)
}

/// Any free port, the shipped firewall range, or a range set elsewhere.
fn ports_select(stored: Option<(u16, u16)>) -> Select<String> {
    let key = |range: Option<(u16, u16)>| {
        range.map_or_else(String::new, |(min, max)| format!("{min}-{max}"))
    };
    let mut options = vec![
        (String::new(), Cow::Borrowed("Any free port")),
        (
            key(Some(PINNED_PORTS)),
            Cow::Owned(format!(
                "{}–{} (firewall rules)",
                PINNED_PORTS.0, PINNED_PORTS.1
            )),
        ),
    ];
    if let Some((min, max)) = stored
        && (min, max) != PINNED_PORTS
    {
        options.push((key(stored), Cow::Owned(format!("{min}–{max}"))));
    }
    Select::new(options, key(stored), |picked: String| {
        let range = picked
            .split_once('-')
            .and_then(|(min, max)| Some((min.parse().ok()?, max.parse().ok()?)));
        edit_settings(|s| {
            s.protocols.port_min = range.map(|(min, _)| min);
            s.protocols.port_max = range.map(|(_, max)| max);
        });
    })
    .width(240.)
}

/// One of the two source-kind cards; the selected one has a 2 px
/// accent stroke.
#[derive(Clone, Copy, PartialEq)]
struct SourceCard {
    kind: SourceKind,
    selected: bool,
}

impl Component for SourceCard {
    fn render(&self) -> impl IntoElement {
        let p = use_palette();
        let interaction = use_interaction();
        let kind = self.kind;
        let (title, flag, desc) = match kind {
            SourceKind::Screen => (
                "Full screen",
                "--source screen",
                "The monitor set in Settings · Capture or the primary one.",
            ),
            SourceKind::Window => (
                "Window",
                "--source window",
                "Portal picks the window on Wayland · wlroots enumerates on X.",
            ),
        };
        let border = source_border(&p, self.selected, interaction.keyboard_focused(), interaction.hovered());
        let el = rect()
            .width(Size::flex(1.))
            .height(Size::px(100.))
            .corner_radius(crate::theme::radius::ROW)
            .background(Color::from(p.bg_surface))
            .border(border)
            .padding(Gaps::new(12., 16., 0., 16.))
            .child(text(title, size::BODY_LG, p.fg_default))
            .child(
                rect()
                    .margin(Gaps::new(4., 0., 0., 0.))
                    .child(mono(flag, size::CAPTION, p.accent)),
            )
            .child(
                rect()
                    .margin(Gaps::new(12., 0., 0., 0.))
                    .child(text(desc, size::LABEL, p.fg_muted)),
            );
        interaction.attach(
            el,
            true,
            AccessibilityRole::RadioButton,
            Some(EventHandler::new(move |()| {
                edit_settings(|s| s.capture.source_kind = kind);
            })),
        )
    }
}

fn source_border(p: &Palette, selected: bool, focused: bool, hovered: bool) -> Border {
    if focused {
        stroke(p.focus_ring, 2.)
    } else if selected {
        stroke(p.accent, 2.)
    } else if hovered {
        stroke(p.border_strong, p.card_stroke)
    } else {
        stroke(p.border, p.card_stroke)
    }
}
