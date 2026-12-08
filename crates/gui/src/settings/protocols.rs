//! Protocols tab — knobs that are not pure advertise toggles: AirPlay
//! interface binding, Miracast Wi-Fi-release hack, port range.

use freya::prelude::*;

use super::{Loaded, NoticeLevel, WindowState, notify, palette_rgb, save_in_background};
use crate::config::Protocols;
use crate::theme::Palette;

#[derive(Clone, PartialEq)]
pub(crate) struct Tab {
    pub state: State<WindowState>,
    pub palette: Palette,
    pub loaded: Loaded,
}

impl Component for Tab {
    fn render(&self) -> impl IntoElement {
        render(&self.palette, self.state, &self.loaded)
    }
}

pub(crate) fn render(p: &Palette, state: State<WindowState>, loaded: &Loaded) -> Rect {
    rect()
        .vertical()
        .spacing(24.)
        .child(airplay_group(p, state, loaded))
        .child(miracast_group(p, state, loaded))
        .child(ports_group(p, state, loaded))
}

// ── AirPlay ────────────────────────────────────────────────────────

fn airplay_group(p: &Palette, state: State<WindowState>, loaded: &Loaded) -> Rect {
    let proto = loaded.settings.protocols.clone();
    let initial = proto.airplay_interface.clone().unwrap_or_default();
    let field = use_state::<String>(move || initial.clone());
    let initial = proto.airplay_interface.clone().unwrap_or_default();
    use_hook({
        let mut field = field;
        move || field.set(initial.clone())
    });

    let loaded_for_submit = loaded.clone();
    let on_submit: EventHandler<String> = EventHandler::new(move |value: String| {
        let trimmed = value.trim();
        let mut settings = loaded_for_submit.settings.clone();
        settings.protocols.airplay_interface = if trimmed.is_empty() {
            None
        } else {
            Some(trimmed.to_owned())
        };
        save_in_background(&loaded_for_submit, settings, state);
        notify(
            state,
            NoticeLevel::Info,
            "Interface saved. ferricast re-binds AirPlay at the next start.",
        );
    });

    super::general::card(
        p,
        "AirPlay 2 interface",
        "Bind AirPlay to a specific network interface (`eth0`, `wlan0`). Empty means auto.",
        rect()
            .vertical()
            .spacing(8.)
            .child(
                Input::new(field)
                    .placeholder("auto · leave empty to let the OS pick")
                    .width(Size::fill())
                    .on_submit(on_submit),
            )
            .child(
                label()
                    .text("Overrides FERRICAST_AIRPLAY_INTERFACE. Enter to save.")
                    .font_size(11.)
                    .color(palette_rgb(p.fg_subtle)),
            ),
    )
}

// ── Miracast ───────────────────────────────────────────────────────

fn miracast_group(p: &Palette, state: State<WindowState>, loaded: &Loaded) -> Rect {
    let proto = loaded.settings.protocols.clone();
    let loaded_for_toggle = loaded.clone();
    super::general::card(
        p,
        "Miracast",
        "Wi-Fi-Direct is required for Miracast on Linux and Windows. macOS can only act as MS-MICE sink.",
        super::general::toggle_row(
            p,
            "Release Wi-Fi during P2P (Linux)",
            "For adapters that cannot hold two interfaces at once (mt7925e). CLI --miracast-release-wifi.",
            proto.miracast_release_wifi,
            std::rc::Rc::new(move |value| {
                update(state, &loaded_for_toggle, |p| p.miracast_release_wifi = value);
            }),
        ),
    )
}

// ── Port range ─────────────────────────────────────────────────────

fn ports_group(p: &Palette, state: State<WindowState>, loaded: &Loaded) -> Rect {
    let proto = loaded.settings.protocols.clone();

    let min_initial = proto.port_min.map_or_else(String::new, |v| v.to_string());
    let max_initial = proto.port_max.map_or_else(String::new, |v| v.to_string());
    let min_field = use_state::<String>(move || min_initial.clone());
    let max_field = use_state::<String>(move || max_initial.clone());

    let loaded_min = loaded.clone();
    let on_min: EventHandler<String> = EventHandler::new(move |value: String| {
        apply_port(state, &loaded_min, &value, true);
    });
    let loaded_max = loaded.clone();
    let on_max: EventHandler<String> = EventHandler::new(move |value: String| {
        apply_port(state, &loaded_max, &value, false);
    });

    super::general::card(
        p,
        "Protocol port range",
        "First and last port the HLS / Cast Streaming / AirPlay / Miracast servers may bind to. The firewall rule uses this range.",
        rect()
            .vertical()
            .spacing(12.)
            .child(
                rect()
                    .horizontal()
                    .spacing(12.)
                    .child(
                        rect()
                            .vertical()
                            .spacing(4.)
                            .child(
                                label()
                                    .text("Port min")
                                    .font_size(12.)
                                    .color(palette_rgb(p.fg_muted)),
                            )
                            .child(
                                Input::new(min_field)
                                    .placeholder("e.g. 7300")
                                    .width(Size::px(180.))
                                    .on_submit(on_min),
                            ),
                    )
                    .child(
                        rect()
                            .vertical()
                            .spacing(4.)
                            .child(
                                label()
                                    .text("Port max")
                                    .font_size(12.)
                                    .color(palette_rgb(p.fg_muted)),
                            )
                            .child(
                                Input::new(max_field)
                                    .placeholder("e.g. 7331")
                                    .width(Size::px(180.))
                                    .on_submit(on_max),
                            ),
                    ),
            )
            .child(
                label()
                    .text("Empty = let the OS assign ephemeral ports. Matches CLI --port-min / --port-max and env FERRICAST_PORT_MIN / FERRICAST_PORT_MAX.")
                    .font_size(11.)
                    .color(palette_rgb(p.fg_subtle)),
            ),
    )
}

fn apply_port(state: State<WindowState>, loaded: &Loaded, raw: &str, is_min: bool) {
    let trimmed = raw.trim();
    let parsed = if trimmed.is_empty() {
        Ok(None)
    } else {
        trimmed
            .parse::<u16>()
            .map(Some)
            .map_err(|err| err.to_string())
    };
    match parsed {
        Ok(value) => {
            update(state, loaded, |p| {
                if is_min {
                    p.port_min = value;
                } else {
                    p.port_max = value;
                }
            });
            notify(
                state,
                NoticeLevel::Info,
                "Port range saved. Protocol servers re-bind at the next start.",
            );
        }
        Err(err) => notify(
            state,
            NoticeLevel::Error,
            format!("Not a valid port (1-65535): {err}"),
        ),
    }
}

fn update(state: State<WindowState>, loaded: &Loaded, mutate: impl FnOnce(&mut Protocols)) {
    let mut settings = loaded.settings.clone();
    mutate(&mut settings.protocols);
    save_in_background(loaded, settings, state);
}
