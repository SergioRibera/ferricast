//! The popup's cards: searching, offline, negotiating, the expanded live
//! session, the codec-fallback toast and the overflow line.

use std::time::{Duration, Instant};

use freya::prelude::*;
use uuid::Uuid;

use super::model::{Entry, LiveInfo, clock};
use super::use_ticker;
use crate::library::now_secs;
use crate::services::Services;
use crate::state::Page;
use crate::theme::{MONO, radius, size};
use crate::tray::Tray;
use crate::ui::{
    Button, ButtonKind, Toast, ToastTone, mono, paragraph_text, progress_bar, stroke, text,
    use_interaction, use_palette,
};

/// Devices take up to this long to answer; the searching bar fills over it.
const SEARCH_WINDOW_SECS: f32 = 30.;
/// The negotiating bar fills over this; a start rarely takes longer.
const NEGOTIATE_SECS: f32 = 8.;
/// The fallback toast leaves after this.
const TOAST_SECS: u64 = 4;

/// Nothing found yet: what is listening, and for how long.
#[derive(Clone, PartialEq)]
pub struct Searching {
    pub paused: bool,
    pub interfaces: String,
    pub since: Option<Instant>,
}

impl Component for Searching {
    fn render(&self) -> impl IntoElement {
        let p = use_palette();
        let _tick = use_ticker();
        let mut protocols = use_state(Vec::<&'static str>::new);
        use_hook(move || {
            let manager = Services::get().manager.clone();
            spawn(async move {
                let list = manager.read().await.registered_protocols();
                protocols.set(list);
            });
        });

        if self.paused {
            return rect()
                .width(Size::fill())
                .corner_radius(radius::ROW)
                .background(Color::from(p.bg_surface_alt))
                .padding(Gaps::new(24., 16., 16., 16.))
                .spacing(6.)
                .child(text("Discovery paused", size::BODY_LG, p.fg_default))
                .child(text(
                    "Nothing new shows up until it resumes.",
                    size::CAPTION,
                    p.fg_muted,
                ))
                .child(
                    Button::new("Resume discovery")
                        .kind(ButtonKind::Plain)
                        .size(Size::px(160.), 32.)
                        .font_size(size::LABEL)
                        .on_press(|()| crate::tray::toggle_discovery())
                        .into_element(),
                );
        }

        let elapsed = self.since.map_or(0, |s| s.elapsed().as_secs());
        #[expect(
            clippy::cast_precision_loss,
            reason = "seconds of a search fit an f32 exactly"
        )]
        let fraction = elapsed as f32 / SEARCH_WINDOW_SECS;
        rect()
            .width(Size::fill())
            .corner_radius(radius::ROW)
            .background(Color::from(p.bg_surface_alt))
            .padding(Gaps::new(24., 16., 16., 16.))
            .child(text("Searching your network…", size::BODY_LG, p.fg_default))
            .child(
                text(
                    format!("mDNS · Bonjour · SSDP listening on {}", self.interfaces),
                    size::CAPTION,
                    p.fg_muted,
                )
                .margin(Gaps::new(6., 0., 0., 0.)),
            )
            .child(
                text(
                    "This is normal — some devices take 5–30 s.",
                    size::CAPTION,
                    p.fg_muted,
                )
                .margin(Gaps::new(5., 0., 0., 0.)),
            )
            .child(
                rect()
                    .horizontal()
                    .spacing(8.)
                    .margin(Gaps::new(25., 0., 0., 0.))
                    .children(protocols.read().iter().map(|id| {
                        rect()
                            .width(Size::px(60.))
                            .height(Size::px(24.))
                            .corner_radius(12.)
                            .background(Color::from(p.bg_surface))
                            .border(stroke(p.border, 1.))
                            .center()
                            .child(text(pill_label(id), size::CAPTION, p.fg_default))
                            .into_element()
                    })),
            )
            .child(
                progress_bar(p.bg_surface, p.accent, fraction, Size::fill())
                    .margin(Gaps::new(20., 0., 0., 0.)),
            )
            .child(
                mono(
                    format!("{elapsed} s · still searching"),
                    size::CAPTION,
                    p.fg_subtle,
                )
                .margin(Gaps::new(12., 0., 0., 0.)),
            )
    }
}

fn pill_label(protocol: &str) -> &'static str {
    match protocol {
        "airplay" => "AirPlay",
        "chromecast" => "Cast",
        "miracast" => "Mira",
        "ferricast" => "ferricast",
        _ => "Other",
    }
}

/// No interface with an address is up.
#[derive(Clone, Copy, PartialEq)]
pub struct Offline;

impl Component for Offline {
    fn render(&self) -> impl IntoElement {
        let p = use_palette();
        rect()
            .width(Size::fill())
            .height(Size::px(100.))
            .corner_radius(radius::ROW)
            .background(Color::from(p.bg_surface_alt))
            .padding(Gaps::new(10., 12., 0., 12.))
            .horizontal()
            .spacing(8.)
            .child(text("●", size::BODY, p.signal_warn).margin(Gaps::new(2., 0., 0., 0.)))
            .child(
                rect()
                    .width(Size::flex(1.))
                    .child(text("No network interface", size::BODY_LG, p.fg_default))
                    .child(
                        text(
                            "No interface with an address is up.",
                            size::CAPTION,
                            p.fg_muted,
                        )
                        .margin(Gaps::new(6., 0., 0., 0.)),
                    )
                    .child(
                        text(
                            "Discovery resumes when one comes back.",
                            size::CAPTION,
                            p.fg_muted,
                        )
                        .margin(Gaps::new(3., 0., 0., 0.)),
                    ),
            )
            .content(Content::Flex)
    }
}

/// A start in progress: capture, handshake, codec negotiation.
#[derive(Clone, PartialEq)]
pub struct Negotiating {
    pub entry: Entry,
    pub started_at: u64,
}

impl Component for Negotiating {
    fn render(&self) -> impl IntoElement {
        let p = use_palette();
        let _tick = use_ticker();
        let elapsed = now_secs().saturating_sub(self.started_at);
        #[expect(
            clippy::cast_precision_loss,
            reason = "seconds of a start fit an f32 exactly"
        )]
        let fraction = (elapsed as f32 / NEGOTIATE_SECS).min(0.95);
        let id = self.entry.id;
        let (video, audio) = codecs(&self.entry.protocol);
        rect()
            .width(Size::fill())
            .height(Size::px(180.))
            .corner_radius(radius::MD)
            .background(Color::from(p.bg_surface))
            .border(stroke(p.accent, 2.))
            .padding(Gaps::new(12., 16., 16., 16.))
            .child(text(self.entry.name.clone(), size::BODY_LG, p.fg_default))
            .child(
                text("Negotiating codecs…", size::LABEL, p.accent)
                    .margin(Gaps::new(2., 0., 0., 0.)),
            )
            .child(
                progress_bar(p.bg_surface_alt, p.accent, fraction, Size::fill())
                    .margin(Gaps::new(14., 0., 0., 0.)),
            )
            .child(
                mono(
                    format!("Video: {video}   Audio: {audio}…"),
                    size::CAPTION,
                    p.fg_muted,
                )
                .margin(Gaps::new(14., 0., 0., 0.)),
            )
            .child(
                rect().margin(Gaps::new(27., 0., 0., 0.)).child(
                    Button::new("Cancel")
                        .size(Size::px(100.), 36.)
                        .on_press(move |()| {
                            if let Some(id) = id {
                                Services::get().stop_stream(id);
                            }
                        }),
                ),
            )
    }
}

fn codecs(protocol: &str) -> (&'static str, &'static str) {
    match protocol {
        "ferricast" => ("H.264", "Opus"),
        "miracast" => ("H.264", "LPCM"),
        _ => ("H.264", "AAC-LC"),
    }
}

/// The expanded live session: clock, codec chips, stats, Stop and
/// Change source.
#[derive(Clone, PartialEq)]
pub struct LiveCard {
    pub entry: Entry,
    pub info: LiveInfo,
    pub expanded: State<Option<Uuid>>,
}

impl Component for LiveCard {
    fn render(&self) -> impl IntoElement {
        let p = use_palette();
        let _tick = use_ticker();
        let interaction = use_interaction();
        let mut expanded = self.expanded;
        let id = self.entry.id;
        let elapsed = self.info.since.map_or(0, |s| s.elapsed().as_secs());
        let status = match self.info.reconnecting {
            Some(attempt) => format!("Reconnecting · attempt {attempt}"),
            None => format!("Casting · {}", clock(elapsed)),
        };
        let chips = [Some(self.info.video), Some(self.info.audio)]
            .into_iter()
            .flatten()
            .map(str::to_owned)
            .chain(self.info.resolution.clone());
        let header = interaction.attach(
            rect()
                .width(Size::fill())
                .maybe(interaction.keyboard_focused(), |el| {
                    el.border(stroke(p.focus_ring, 2.))
                })
                .child(text(self.entry.name.clone(), size::BODY_LG, p.fg_default))
                .child(mono(status, size::LABEL, p.accent).margin(Gaps::new(2., 0., 0., 0.))),
            true,
            AccessibilityRole::Button,
            Some(EventHandler::new(move |()| expanded.set(None))),
        );
        rect()
            .width(Size::fill())
            .height(Size::px(180.))
            .corner_radius(radius::MD)
            .background(Color::from(p.bg_surface))
            .border(stroke(p.accent, 2.))
            .padding(Gaps::new(12., 16., 16., 16.))
            .child(header)
            .child(
                rect()
                    .horizontal()
                    .spacing(29.)
                    .margin(Gaps::new(11., 0., 0., 0.))
                    .children(chips.map(|label| {
                        rect()
                            .height(Size::px(22.))
                            .corner_radius(11.)
                            .background(Color::from(p.bg_surface_alt))
                            .padding(Gaps::new(0., 8., 0., 8.))
                            .main_align(Alignment::Center)
                            .child(text(label, size::CAPTION, p.fg_default))
                            .into_element()
                    })),
            )
            .child(
                label()
                    .text(self.info.stats.clone())
                    .font_family(MONO)
                    .font_size(size::CAPTION)
                    .line_height(1.2)
                    .color(Color::from(p.fg_muted))
                    .max_lines(1)
                    .text_overflow(TextOverflow::Ellipsis)
                    .margin(Gaps::new(10., 0., 0., 0.)),
            )
            .child(
                rect()
                    .width(Size::fill())
                    .horizontal()
                    .content(Content::Flex)
                    .spacing(12.)
                    .margin(Gaps::new(14., 0., 0., 0.))
                    .child(
                        Button::new("Stop")
                            .primary()
                            .size(Size::px(120.), 40.)
                            .on_press(move |()| {
                                if let Some(id) = id {
                                    Services::get().stop_stream(id);
                                }
                            }),
                    )
                    .child(
                        Button::new("Change source…")
                            .size(Size::flex(1.), 40.)
                            .on_press(move |()| {
                                if let Some(id) = id {
                                    Tray::get().change_source(id);
                                }
                            }),
                    ),
            )
    }
}

/// The codec-fallback toast; leaves after a few seconds.
#[derive(Clone, PartialEq)]
pub struct FallbackToast {
    pub id: Option<Uuid>,
    pub message: String,
    pub detail: Option<String>,
    pub dismissed: State<Vec<Uuid>>,
}

impl Component for FallbackToast {
    fn render(&self) -> impl IntoElement {
        let id = self.id;
        let mut dismissed = self.dismissed;
        use_hook(move || {
            spawn(async move {
                tokio::time::sleep(Duration::from_secs(TOAST_SECS)).await;
                if let Some(id) = id {
                    dismissed.write().push(id);
                }
            });
        });
        let toast = Toast::new(ToastTone::Warn, self.message.clone())
            .width(Size::fill())
            .action("Why?", |()| Tray::get().open_page(Page::Activity));
        match self.detail.clone() {
            Some(detail) => toast.detail(detail),
            None => toast,
        }
    }
}

/// `+ N more…`: shows the whole list.
#[derive(Clone, PartialEq)]
pub struct MoreLink {
    pub hidden: usize,
    pub on_press: EventHandler<()>,
}

impl Component for MoreLink {
    fn render(&self) -> impl IntoElement {
        let p = use_palette();
        let interaction = use_interaction();
        let color = if interaction.hovered() {
            p.fg_default
        } else {
            p.fg_muted
        };
        interaction.attach(
            rect()
                .margin(Gaps::new(4., 0., 0., 0.))
                .maybe(interaction.keyboard_focused(), |el| {
                    el.border(stroke(p.focus_ring, 2.))
                })
                .child(text(format!("+ {} more…", self.hidden), size::LABEL, color)),
            true,
            AccessibilityRole::Link,
            Some(self.on_press.clone()),
        )
    }
}

/// Why a start failed for want of an encoder: the full message, wrapped.
#[derive(Clone, PartialEq)]
pub struct WhyCard {
    pub message: String,
}

impl Component for WhyCard {
    fn render(&self) -> impl IntoElement {
        let p = use_palette();
        rect()
            .width(Size::fill())
            .corner_radius(radius::ROW)
            .background(Color::from(p.bg_surface))
            .border(stroke(p.signal_error, 1.))
            .padding(Gaps::new(12., 16., 12., 16.))
            .spacing(8.)
            .child(text("Why?", size::BODY, p.fg_default))
            .child(paragraph_text(
                self.message.clone(),
                size::CAPTION,
                p.fg_muted,
            ))
    }
}
