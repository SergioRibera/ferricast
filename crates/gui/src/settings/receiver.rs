//! Receiver tab — display name (with the istmo-backed default) + the
//! per-protocol advertise switches + AirPlay PIN gate + AirPlay video.

use std::rc::Rc;

use freya::prelude::*;

use super::{Loaded, NoticeLevel, WindowState, notify, palette_rgb, save_in_background};
use crate::config::Receiver;
use crate::device_name;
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
        .child(display_name_group(p, state, loaded))
        .child(advertise_group(p, state, loaded))
        .child(airplay_group(p, state, loaded))
}

// ── Display name ──────────────────────────────────────────────────

#[expect(
    clippy::too_many_lines,
    reason = "display_name_group reads top to bottom: load, submit handler, input row, preview card"
)]
fn display_name_group(p: &Palette, state: State<WindowState>, loaded: &Loaded) -> Rect {
    let override_value = loaded.settings.receiver.display_name.clone();
    let field_state = use_state::<String>(move || override_value.clone());
    // Keep the field in sync when the store reloads (e.g. on first open).
    let initial = loaded.settings.receiver.display_name.clone();
    use_hook({
        let mut field_state = field_state;
        move || {
            field_state.set(initial.clone());
        }
    });

    let current_text = field_state.read().clone();
    let default_default = device_name::default_display_name();
    let effective = device_name::effective(&current_text);

    let loaded_for_submit = loaded.clone();
    let on_submit: EventHandler<String> =
        EventHandler::new(move |value: String| {
            let mut settings = loaded_for_submit.settings.clone();
            value.trim().clone_into(&mut settings.receiver.display_name);
            save_in_background(&loaded_for_submit, settings, state);
            notify(
                state,
                NoticeLevel::Info,
                "Device name saved. Receivers re-advertise at the next start.",
            );
        });

    super::super::settings::general::card(
        p,
        "Display name",
        "What peers see when they discover this host. Leave empty to use the istmo-backed default.",
        rect()
            .vertical()
            .spacing(12.)
            .child(
                rect()
                    .width(Size::fill())
                    .horizontal()
                    .cross_align(Alignment::center())
                    .content(Content::Flex)
                    .spacing(12.)
                    .child(
                        rect()
                            .width(Size::flex(1.))
                            .child(
                                crate::ui::text_input(p, field_state, default_default.clone()),
                            ),
                    )
                    .child(
                        rect()
                            .width(Size::px(88.))
                            .height(Size::px(40.))
                            .corner_radius(8.)
                            .background(palette_rgb(p.bg_surface))
                            .border(Border::new().fill(palette_rgb(p.border)).width(1.))
                            .center()
                            .on_press({
                                let loaded = loaded.clone();
                                let mut field_state = field_state;
                                move |_| {
                                    field_state.set(String::new());
                                    let mut settings = loaded.settings.clone();
                                    settings.receiver.display_name = String::new();
                                    save_in_background(&loaded, settings, state);
                                }
                            })
                            .child(
                                label()
                                    .text("Reset")
                                    .font_size(13.)
                                    .color(palette_rgb(p.fg_default)),
                            ),
                    )
                    .child(
                        rect()
                            .width(Size::px(88.))
                            .height(Size::px(40.))
                            .corner_radius(8.)
                            .background(palette_rgb(p.accent))
                            .center()
                            .on_press(move |_| {
                                on_submit.call(field_state.peek_state().clone());
                            })
                            .child(
                                label()
                                    .text("Save")
                                    .font_size(13.)
                                    .color(palette_rgb(p.fg_on_accent)),
                            ),
                    ),
            )
            .child(
                rect()
                    .width(Size::fill())
                    .background(palette_rgb(p.bg_surface_alt))
                    .corner_radius(10.)
                    .padding(Gaps::new(16., 16., 16., 16.))
                    .vertical()
                    .spacing(4.)
                    .child(
                        label()
                            .text("PEERS WILL SEE")
                            .font_size(11.)
                            .color(palette_rgb(p.fg_muted)),
                    )
                    .child(
                        label()
                            .text(effective.clone())
                            .font_size(15.)
                            .color(palette_rgb(p.fg_default)),
                    )
                    .child(
                        label()
                            .text(format!(
                                "Default: istmo DeviceInfo (model → pretty hostname → hostname). Resolved: {default_default}"
                            ))
                            .font_size(11.)
                            .color(palette_rgb(p.fg_subtle)),
                    ),
            ),
    )
}

// ── Advertise group ───────────────────────────────────────────────

fn advertise_group(p: &Palette, state: State<WindowState>, loaded: &Loaded) -> Rect {
    let r = loaded.settings.receiver.clone();
    let loaded_airplay = loaded.clone();
    let loaded_chromecast = loaded.clone();
    let loaded_ferricast = loaded.clone();
    let loaded_miracast = loaded.clone();
    super::super::settings::general::card(
        p,
        "Advertise",
        "Which protocols this host offers on the LAN. Each switch toggles the mDNS service that peers scan for.",
        rect()
            .vertical()
            .spacing(16.)
            .child(toggle_row(
                p,
                "AirPlay 2",
                "_airplay._tcp + _raop._tcp — TCP 7000/7100 + UDP 6000/6001/7011.",
                r.advertise_airplay,
                Rc::new(move |value| {
                    update_receiver(state, &loaded_airplay, |rec| rec.advertise_airplay = value);
                }),
            ))
            .child(toggle_row(
                p,
                "Chromecast",
                "_googlecast._tcp — HLS + Cast Streaming RTP.",
                r.advertise_chromecast,
                Rc::new(move |value| {
                    update_receiver(state, &loaded_chromecast, |rec| {
                        rec.advertise_chromecast = value;
                    });
                }),
            ))
            .child(toggle_row(
                p,
                "ferricast native",
                "_ferricast._tcp — low-latency RTP mirror between ferricast instances.",
                r.advertise_ferricast,
                Rc::new(move |value| {
                    update_receiver(state, &loaded_ferricast, |rec| {
                        rec.advertise_ferricast = value;
                    });
                }),
            ))
            .child(toggle_row(
                p,
                "Miracast",
                "Requires Wi-Fi Direct hardware on Linux / Windows; macOS falls back to MS-MICE only.",
                r.advertise_miracast,
                Rc::new(move |value| {
                    update_receiver(state, &loaded_miracast, |rec| rec.advertise_miracast = value);
                }),
            )),
    )
}

// ── AirPlay sub-options ───────────────────────────────────────────

fn airplay_group(p: &Palette, state: State<WindowState>, loaded: &Loaded) -> Rect {
    let r = loaded.settings.receiver.clone();
    let loaded_pin = loaded.clone();
    let loaded_video = loaded.clone();
    super::super::settings::general::card(
        p,
        "AirPlay 2 sub-options",
        "Fine-tune what senders get to do on this receiver.",
        rect()
            .vertical()
            .spacing(16.)
            .child(toggle_row(
                p,
                "Require 4-digit PIN",
                "Senders must type a code shown on this host the first time they connect (CLI --airplay-pin).",
                r.airplay_pin,
                Rc::new(move |value| {
                    update_receiver(state, &loaded_pin, |rec| rec.airplay_pin = value);
                }),
            ))
            .child(toggle_row(
                p,
                "Accept AirPlay video URLs",
                "Off = screen mirroring + audio only; on = also accept the video URLs apps that cast movies hand over (CLI --no-airplay-video).",
                r.advertise_video,
                Rc::new(move |value| {
                    update_receiver(state, &loaded_video, |rec| rec.advertise_video = value);
                }),
            )),
    )
}

fn update_receiver(state: State<WindowState>, loaded: &Loaded, mutate: impl FnOnce(&mut Receiver)) {
    let mut settings = loaded.settings.clone();
    mutate(&mut settings.receiver);
    save_in_background(loaded, settings, state);
}

// ── Local reuse of the General tab's toggle row ───────────────────

fn toggle_row(
    p: &Palette,
    title: &str,
    blurb: &str,
    value: bool,
    on_change: Rc<dyn Fn(bool)>,
) -> Rect {
    super::general::toggle_row(p, title, blurb, value, on_change)
}
