//! Capture tab — defaults the picker falls back to when the user does
//! not override per-session.
//!
//! The capture provider itself is `istmo-screen-capture` (crates.io
//! 0.1.1-alpha.8); there is nothing to toggle at that level today.

use std::rc::Rc;

use freya::prelude::*;

use super::{Loaded, NoticeLevel, WindowState, notify, palette_rgb, save_in_background};
use crate::config::Capture;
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
        .child(provider_group(p))
        .child(defaults_group(p, state, loaded))
}

fn provider_group(p: &Palette) -> Rect {
    super::general::card(
        p,
        "Capture provider",
        "The screen-capture surface the sender records from.",
        rect()
            .vertical()
            .spacing(4.)
            .child(
                label()
                    .text("istmo-screen-capture · 0.1.1-alpha.8")
                    .font_size(14.)
                    .color(palette_rgb(p.accent)),
            )
            .child(
                label()
                    .text("Portal, wlroots foreign-toplevel and wlr-screencopy are implementation details of this crate; no root feature flags.")
                    .font_size(11.)
                    .color(palette_rgb(p.fg_muted)),
            ),
    )
}

fn defaults_group(p: &Palette, state: State<WindowState>, loaded: &Loaded) -> Rect {
    let capture = loaded.settings.capture.clone();
    let monitor_initial = capture.default_monitor.clone().unwrap_or_default();
    let monitor_field = use_state::<String>(move || monitor_initial.clone());
    let monitor_initial = capture.default_monitor.clone().unwrap_or_default();
    use_hook({
        let mut monitor_field = monitor_field;
        move || monitor_field.set(monitor_initial.clone())
    });

    let loaded_for_monitor = loaded.clone();
    let on_monitor: EventHandler<String> = EventHandler::new(move |value: String| {
        let trimmed = value.trim();
        let mut settings = loaded_for_monitor.settings.clone();
        settings.capture.default_monitor = if trimmed.is_empty() {
            None
        } else {
            Some(trimmed.to_owned())
        };
        save_in_background(&loaded_for_monitor, settings, state);
        notify(
            state,
            NoticeLevel::Info,
            "Default monitor saved. The picker falls back to it next cast.",
        );
    });

    let loaded_for_audio = loaded.clone();
    let audio_toggle = super::general::toggle_row(
        p,
        "Include system audio by default",
        "Pre-ticks `cast --audio`; each session can still override it in the picker.",
        capture.include_audio,
        Rc::new(move |value| {
            update(state, &loaded_for_audio, |c| c.include_audio = value);
        }),
    );

    super::general::card(
        p,
        "Defaults",
        "Values the picker starts with when the user does not change them per session.",
        rect()
            .vertical()
            .spacing(16.)
            .child(
                rect()
                    .vertical()
                    .spacing(6.)
                    .child(
                        label()
                            .text("Default monitor name")
                            .font_size(13.)
                            .color(palette_rgb(p.fg_default)),
                    )
                    .child(
                        Input::new(monitor_field)
                            .placeholder("e.g. HDMI-A-1 · leave empty for primary")
                            .width(Size::fill())
                            .on_submit(on_monitor),
                    )
                    .child(
                        label()
                            .text("Must match what the capture backend lists (`ferricast monitors` on Linux).")
                            .font_size(11.)
                            .color(palette_rgb(p.fg_subtle)),
                    ),
            )
            .child(audio_toggle),
    )
}

fn update(state: State<WindowState>, loaded: &Loaded, mutate: impl FnOnce(&mut Capture)) {
    let mut settings = loaded.settings.clone();
    mutate(&mut settings.capture);
    save_in_background(loaded, settings, state);
}
