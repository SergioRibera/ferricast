//! Codecs tab — comma-separated backend priority lists + the AAC and
//! H.264 decode overrides that match the `FERRICAST_*` env variables.

use freya::prelude::*;

use super::{Loaded, NoticeLevel, WindowState, notify, palette_rgb, save_in_background};
use crate::config::Codecs;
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
        .child(priority_group(p, state, loaded))
        .child(overrides_group(p, state, loaded))
}

// ── Priority lists ─────────────────────────────────────────────────

fn priority_group(p: &Palette, state: State<WindowState>, loaded: &Loaded) -> Rect {
    let video = loaded
        .settings
        .codecs
        .video_encode_order
        .clone()
        .unwrap_or_default();
    let opus = loaded
        .settings
        .codecs
        .opus_encode_order
        .clone()
        .unwrap_or_default();
    let video_initial = video.clone();
    let opus_initial = opus.clone();
    let video_field = use_state::<String>(move || video_initial.clone());
    let opus_field = use_state::<String>(move || opus_initial.clone());
    use_hook({
        let mut video_field = video_field;
        move || video_field.set(video.clone())
    });
    use_hook({
        let mut opus_field = opus_field;
        move || opus_field.set(opus.clone())
    });

    let loaded_video = loaded.clone();
    let loaded_opus = loaded.clone();
    let on_video_submit: EventHandler<String> = EventHandler::new(move |value: String| {
        update(state, &loaded_video, |c| {
            c.video_encode_order = normalise_order(&value);
        });
        notify(
            state,
            NoticeLevel::Info,
            "Video encoder priority saved. The next cast uses it.",
        );
    });
    let on_opus_submit: EventHandler<String> = EventHandler::new(move |value: String| {
        update(state, &loaded_opus, |c| {
            c.opus_encode_order = normalise_order(&value);
        });
        notify(
            state,
            NoticeLevel::Info,
            "Opus encoder priority saved. The next cast uses it.",
        );
    });

    super::general::card(
        p,
        "Encoder priority",
        "Comma-separated backend names, highest priority first. The facade walks the list and picks the first backend that probes OK at cast time. Unknown names are ignored.",
        rect()
            .vertical()
            .spacing(16.)
            .child(priority_row(
                p,
                "Video (H.264 / HEVC)",
                "e.g. nvenc,vaapi,x264",
                video_field,
                on_video_submit,
            ))
            .child(priority_row(
                p,
                "Opus",
                "e.g. libopus,opus-rs",
                opus_field,
                on_opus_submit,
            )),
    )
}

fn priority_row(
    p: &Palette,
    title: &str,
    placeholder_text: &str,
    field: State<String>,
    on_submit: EventHandler<String>,
) -> Rect {
    let title = title.to_owned();
    let placeholder_text = placeholder_text.to_owned();
    let field_for_save = field;
    rect()
        .vertical()
        .spacing(6.)
        .child(
            label()
                .text(title)
                .font_size(13.)
                .color(palette_rgb(p.fg_default)),
        )
        .child(
            rect()
                .width(Size::fill())
                .horizontal()
                .cross_align(Alignment::center())
                .content(Content::Flex)
                .spacing(8.)
                .child(
                    rect()
                        .width(Size::flex(1.))
                        .child(crate::ui::text_input(p, field, placeholder_text)),
                )
                .child(
                    rect()
                        .width(Size::px(88.))
                        .height(Size::px(40.))
                        .corner_radius(8.)
                        .background(palette_rgb(p.accent))
                        .center()
                        .on_press(move |_| {
                            on_submit.call(field_for_save.peek_state().clone());
                        })
                        .child(
                            label()
                                .text("Save")
                                .font_size(13.)
                                .color(palette_rgb(p.fg_on_accent)),
                        ),
                ),
        )
}

// ── Decode overrides ───────────────────────────────────────────────

fn overrides_group(p: &Palette, state: State<WindowState>, loaded: &Loaded) -> Rect {
    let c = loaded.settings.codecs.clone();

    let h264_initial = c.h264_decode_backend.clone().unwrap_or_default();
    let aac_initial = c.aac_decoder.clone().unwrap_or_default();
    let h264_field = use_state::<String>(move || h264_initial.clone());
    let aac_field = use_state::<String>(move || aac_initial.clone());

    let loaded_h264 = loaded.clone();
    let loaded_aac = loaded.clone();
    let on_h264: EventHandler<String> = EventHandler::new(move |value: String| {
        update(state, &loaded_h264, |c| {
            c.h264_decode_backend = none_if_empty(&value);
        });
        notify(state, NoticeLevel::Info, "H.264 decoder override saved.");
    });
    let on_aac: EventHandler<String> = EventHandler::new(move |value: String| {
        update(state, &loaded_aac, |c| {
            c.aac_decoder = none_if_empty(&value);
        });
        notify(state, NoticeLevel::Info, "AAC decoder override saved.");
    });

    super::general::card(
        p,
        "Decoder overrides",
        "Force a specific decoder backend for the receiver pipeline. Empty restores auto. Matches FERRICAST_H264_DECODE_BACKEND and FERRICAST_AAC_DECODER.",
        rect()
            .vertical()
            .spacing(16.)
            .child(priority_row(
                p,
                "H.264 decoder",
                "auto · nvdec · vaapi-decode · openh264-decode",
                h264_field,
                on_h264,
            ))
            .child(priority_row(
                p,
                "AAC decoder",
                "auto · fdk-aac · symphonia",
                aac_field,
                on_aac,
            )),
    )
}

fn normalise_order(raw: &str) -> Option<String> {
    let cleaned: Vec<&str> = raw
        .split(',')
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .collect();
    if cleaned.is_empty() {
        None
    } else {
        Some(cleaned.join(","))
    }
}

fn none_if_empty(value: &str) -> Option<String> {
    let trimmed = value.trim();
    if trimmed.is_empty() {
        None
    } else {
        Some(trimmed.to_owned())
    }
}

fn update(state: State<WindowState>, loaded: &Loaded, mutate: impl FnOnce(&mut Codecs)) {
    let mut settings = loaded.settings.clone();
    mutate(&mut settings.codecs);
    save_in_background(loaded, settings, state);
}
