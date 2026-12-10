//! The picker dialog: header, tabs, source lists and footer.

use std::borrow::Cow;

use bytes::Bytes;
use ferricast::prelude::*;
use ferricast::{MonitorInfo, WindowInfo};
use freya::animation::{AnimNum, Ease, Function, OnCreation, use_animation};
use freya::prelude::*;
use freya::radio::use_radio;

use super::{
    CARD_H, CARD_STROKE, CARD_W, Entries, PickedSource, PreviewKind, THUMBNAIL_REFRESH, Tab,
    Thumbnail, reload_entries, step, watch_entries,
};
use crate::config::SourceKind;
use crate::state::{AppChannel, AppState};
use crate::theme::{Palette, motion, radius, size};
use crate::ui::{
    Button, ButtonKind, Segmented, Toggle, mono, paragraph_text, stroke, text, use_interaction,
    use_palette,
};

/// Width of the source area, 24 px short of the card's right padding.
const LIST_W: f32 = 608.;
/// Height between the tabs and the footer.
const LIST_H: f32 = 300.;
const GAP: f32 = 20.;

const MONITOR_W: f32 = 296.;
const MONITOR_H: f32 = 204.;
const MONITOR_GAP: f32 = 16.;
const MONITOR_COLUMNS: usize = 2;
const MONITOR_THUMB: (u16, u16) = (272, 148);

const HINT_H: f32 = 72.;

const ROW_H: f32 = 60.;
const ROW_GAP: f32 = 8.;
const ROW_THUMB: (u16, u16) = (64, 36);

/// Opacity of the black scrim behind the card (65 %).
const SCRIM_ALPHA: u8 = 166;

/// Height of the monitor grid's viewport, with or without the hint card.
fn monitor_viewport(hint: bool) -> f32 {
    if hint { LIST_H - HINT_H - GAP } else { LIST_H }
}

/// The dialog.
#[derive(Clone, PartialEq)]
pub struct SourcePicker {
    pub subtitle: String,
    /// The device is set to cast audio only, which streams cannot do
    /// yet: system audio starts on and the header says why.
    pub audio_only: bool,
    pub on_reply: EventHandler<Option<PickedSource>>,
}

/// Picker state shared by the handlers.
#[derive(Clone, Copy, PartialEq)]
struct Picker {
    tab: State<Tab>,
    entries: State<Entries>,
    monitor: State<Option<String>>,
    window: State<Option<String>>,
    audio: State<bool>,
    preferred: State<Option<String>>,
    scroll: ScrollController,
}

impl Picker {
    fn monitor_index(&self) -> Option<usize> {
        self.entries.peek().monitor_choice(
            self.monitor.peek().as_deref(),
            self.preferred.peek().as_deref(),
        )
    }

    fn window_index(&self) -> Option<usize> {
        self.entries
            .peek()
            .window_choice(self.window.peek().as_deref())
    }

    fn target(&self) -> Option<CaptureSource> {
        self.entries.peek().share_target(
            *self.tab.peek(),
            self.monitor_index(),
            self.window_index(),
        )
    }

    fn share(&self, reply: &EventHandler<Option<PickedSource>>) {
        if let Some(source) = self.target() {
            reply.call(Some(PickedSource {
                source,
                audio: *self.audio.peek(),
            }));
        }
    }

    fn set_tab(&mut self, tab: Tab) {
        self.tab.set(tab);
        self.scroll.scroll_to_y(0.);
    }

    /// Moves the selection by `delta` entries (a grid row is
    /// [`MONITOR_COLUMNS`] entries) and scrolls it into view.
    fn step(&mut self, delta: isize) {
        let entries = self.entries.peek().clone();
        let tab = *self.tab.peek();
        match tab {
            Tab::Monitors => {
                if let Some(at) = step(self.monitor_index(), entries.monitors.len(), delta, |_| true)
                {
                    self.monitor.set(entries.monitors.get(at).map(|m| m.id.clone()));
                    let row = at / MONITOR_COLUMNS;
                    #[expect(
                        clippy::cast_precision_loss,
                        reason = "a row index is a handful of monitors"
                    )]
                    let top = row as f32 * (MONITOR_H + MONITOR_GAP);
                    let hint = entries.direct_capture;
                    self.reveal(top, MONITOR_H, monitor_viewport(hint));
                }
            }
            Tab::Windows => {
                let selectable = |i: usize| entries.windows.get(i).is_some_and(|w| w.capturable);
                if let Some(at) = step(self.window_index(), entries.windows.len(), delta, selectable)
                {
                    self.window.set(entries.windows.get(at).map(|w| w.id.clone()));
                    #[expect(
                        clippy::cast_precision_loss,
                        reason = "a window index is far below 2^23"
                    )]
                    let top = at as f32 * (ROW_H + ROW_GAP);
                    self.reveal(top, ROW_H, LIST_H);
                }
            }
            Tab::Areas => {}
        }
    }

    /// Esc cancels, Enter shares, arrows move the selection.
    fn key(&mut self, key: &Key, on_reply: &EventHandler<Option<PickedSource>>) {
        let row = if *self.tab.peek() == Tab::Monitors {
            2
        } else {
            1
        };
        match key {
            Key::Named(NamedKey::Escape) => on_reply.call(None),
            Key::Named(NamedKey::Enter) if !focus_takes_enter() => {
                // After the focused card's own press has selected it.
                let (picker, on_reply) = (*self, on_reply.clone());
                spawn(async move { picker.share(&on_reply) });
            }
            Key::Named(NamedKey::ArrowLeft) => self.step(-1),
            Key::Named(NamedKey::ArrowRight) => self.step(1),
            Key::Named(NamedKey::ArrowUp) => self.step(-row),
            Key::Named(NamedKey::ArrowDown) => self.step(row),
            _ => {}
        }
    }

    /// Scrolls so the entry at `top` of height `height` is visible in a
    /// viewport of `viewport`.
    fn reveal(&mut self, top: f32, height: f32, viewport: f32) {
        let (_, y) = <(f64, f64)>::from(self.scroll);
        let (top, height, viewport) = (f64::from(top), f64::from(height), f64::from(viewport));
        if top < y {
            self.scroll.scroll_to_y(top);
        } else if top + height > y + viewport {
            self.scroll.scroll_to_y(top + height - viewport);
        }
    }
}

/// Whether the focused control takes Enter itself (a button, the switch,
/// a tab) instead of it meaning Share.
fn focus_takes_enter() -> bool {
    let window = Platform::get().current_window();
    let node = window.focused_accessibility_node.peek();
    matches!(
        node.role(),
        AccessibilityRole::Button | AccessibilityRole::Switch | AccessibilityRole::Tab
    )
}

impl From<SourceKind> for Tab {
    fn from(kind: SourceKind) -> Self {
        match kind {
            SourceKind::Screen => Self::Monitors,
            SourceKind::Window => Self::Windows,
        }
    }
}

impl SourcePicker {
    /// The line under the title, with why audio is on for an audio-only
    /// device.
    fn header_line(&self) -> String {
        if self.audio_only {
            format!(
                "{} · audio-only casts are not supported yet, system audio is on",
                self.subtitle
            )
        } else {
            self.subtitle.clone()
        }
    }
}

impl Component for SourcePicker {
    fn render(&self) -> impl IntoElement {
        let p = use_palette();
        let state = use_radio::<AppState, AppChannel>(AppChannel::Settings);
        let reduced_motion = state.read().reduced_motion;
        let capture = state
            .read()
            .settings
            .as_ref()
            .map(|s| s.capture.clone())
            .unwrap_or_default();

        let audio_only = self.audio_only;
        let mut picker = Picker {
            tab: use_state(|| Tab::from(capture.source_kind)),
            entries: use_state(Entries::default),
            monitor: use_state(|| None),
            window: use_state(|| None),
            audio: use_state(|| capture.include_audio || audio_only),
            preferred: use_state(|| capture.default_monitor.clone()),
            scroll: use_scroll_controller(ScrollConfig::default),
        };
        let entries = picker.entries;
        use_hook(move || spawn(watch_entries(entries)));

        let enter = use_animation(move |conf| {
            conf.on_creation(if reduced_motion {
                OnCreation::Finish
            } else {
                OnCreation::Run
            });
            AnimNum::new(0., 1.)
                .time(motion::ENTER_MS)
                .ease(Ease::Out)
                .function(Function::Expo)
        });

        let root = *Platform::get().current_window().root_size.read();
        let scrim = f64::from(root.width) > f64::from(CARD_W + 2. * CARD_STROKE) + 0.5
            || f64::from(root.height) > f64::from(CARD_H + 2. * CARD_STROKE) + 0.5;

        let on_reply = self.on_reply.clone();
        let on_key = move |e: Event<KeyboardEventData>| picker.key(&e.key, &on_reply);

        let tab = *picker.tab.read();
        let listing = picker.entries.read().clone();
        let monitor = listing.monitor_choice(
            picker.monitor.read().as_deref(),
            picker.preferred.read().as_deref(),
        );
        let window = listing.window_choice(picker.window.read().as_deref());
        let can_share = listing.share_target(tab, monitor, window).is_some();

        let subtitle = self.header_line();
        let body = tab_body(&p, tab, &listing, monitor, window, &picker);

        let opacity = enter.read().value();
        rect()
            .expanded()
            .center()
            .maybe(scrim, |el| el.background(Color::BLACK.with_a(SCRIM_ALPHA)))
            .on_global_key_down(on_key)
            .child(
                rect()
                    .width(Size::px(CARD_W))
                    .height(Size::px(CARD_H))
                    .background(Color::from(p.bg_surface))
                    .border(
                        Border::new()
                            .fill(Color::from(p.border))
                            .width(CARD_STROKE)
                            .alignment(BorderAlignment::Outer),
                    )
                    .corner_radius(radius::LG)
                    .opacity(opacity)
                    .padding(Gaps::new(20., 24., 28., 24.))
                    .vertical()
                    .spacing(GAP)
                    .child(header(&p, &subtitle, self.on_reply.clone()))
                    .child(
                        Segmented::new(
                            vec![
                                (Tab::Monitors, Cow::Borrowed("Monitors")),
                                (Tab::Windows, Cow::Borrowed("Windows")),
                                (Tab::Areas, Cow::Borrowed("Areas")),
                            ],
                            tab,
                            move |tab| picker.set_tab(tab),
                        )
                        .stretch()
                        .width(Size::fill())
                        .height(36.)
                        .font_size(size::LABEL),
                    )
                    .child(
                        rect()
                            .width(Size::px(LIST_W))
                            .height(Size::px(LIST_H))
                            .child(body),
                    )
                    .child(footer(&p, &picker, can_share, self.on_reply.clone())),
            )
    }
}

fn tab_body(
    p: &Palette,
    tab: Tab,
    listing: &Entries,
    monitor: Option<usize>,
    window: Option<usize>,
    picker: &Picker,
) -> Element {
    match tab {
        Tab::Monitors => monitors_body(p, listing, monitor, picker),
        Tab::Windows => windows_body(p, listing, window, picker),
        Tab::Areas => empty_box(
            p,
            "Area capture is not available",
            "ferricast streams whole monitors and windows. Pick one of those instead.",
        )
        .into_element(),
    }
}

fn header(p: &Palette, subtitle: &str, on_reply: EventHandler<Option<PickedSource>>) -> Rect {
    rect()
        .width(Size::fill())
        .height(Size::px(40.))
        .horizontal()
        .content(Content::Flex)
        .child(
            rect()
                .width(Size::flex(1.))
                .vertical()
                .spacing(2.)
                .child(text("Pick a source", size::H2, p.fg_default).width(Size::fill()))
                .child(text(subtitle.to_owned(), size::BODY, p.fg_muted).width(Size::fill())),
        )
        .child(
            rect()
                .width(Size::px(112.))
                .height(Size::px(24.))
                .margin(Gaps::new(0., 8., 0., 0.))
                .corner_radius(radius::PILL)
                .background(Color::from(p.bg_surface_alt))
                .center()
                .cursor(CursorIcon::Pointer)
                .on_press(move |_| on_reply.call(None))
                .child(text("Esc to cancel", size::CAPTION, p.fg_muted)),
        )
}

fn footer(
    p: &Palette,
    picker: &Picker,
    can_share: bool,
    on_reply: EventHandler<Option<PickedSource>>,
) -> Rect {
    let picker = *picker;
    let mut audio = picker.audio;
    let cancel = on_reply.clone();
    rect()
        .width(Size::fill())
        .height(Size::px(36.))
        .horizontal()
        .content(Content::Flex)
        .cross_align(Alignment::Center)
        .child(
            rect()
                .width(Size::px(220.))
                .height(Size::fill())
                .corner_radius(radius::SM)
                .background(Color::from(p.bg_canvas))
                .padding(Gaps::new(0., 8., 0., 20.))
                .horizontal()
                .content(Content::Flex)
                .cross_align(Alignment::Center)
                .child(text("Include system audio", size::BODY, p.fg_default).width(Size::flex(1.)))
                .child(
                    Toggle::new(*audio.read())
                        .compact()
                        .on_change(move |on| audio.set(on)),
                ),
        )
        .child(rect().width(Size::flex(1.)))
        .child(
            Button::new("Cancel")
                .size(Size::px(100.), 36.)
                .on_press(move |()| cancel.call(None)),
        )
        .child(rect().width(Size::px(8.)))
        .child(
            Button::new("Share")
                .kind(if can_share {
                    ButtonKind::Primary
                } else {
                    ButtonKind::Disabled
                })
                .size(Size::px(112.), 36.)
                .on_press(move |()| picker.share(&on_reply)),
        )
}

// ── Monitors ──────────────────────────────────────────────────────

fn monitors_body(
    p: &Palette,
    listing: &Entries,
    selected: Option<usize>,
    picker: &Picker,
) -> Element {
    if !listing.loaded {
        return rect()
            .horizontal()
            .spacing(MONITOR_GAP)
            .child(SkeletonCard)
            .child(SkeletonCard)
            .into_element();
    }
    if let Some(error) = &listing.error {
        return error_box(p, error, picker.entries).into_element();
    }
    if listing.monitors.is_empty() {
        return empty_box(
            p,
            "No monitors listed",
            "This desktop does not list its monitors to ferricast. Share lets the system pick the screen.",
        )
        .into_element();
    }
    let hint = listing.direct_capture;
    let cards = listing.monitors.iter().enumerate().map(|(index, info)| {
        let mut chosen = picker.monitor;
        let id = info.id.clone();
        rect()
            .key(info.id.clone())
            .child(MonitorCard {
                info: info.clone(),
                number: index + 1,
                selected: selected == Some(index),
                on_select: EventHandler::new(move |()| chosen.set(Some(id.clone()))),
            })
            .into_element()
    });
    rect()
        .vertical()
        .spacing(GAP)
        .child(
            ScrollView::new_controlled(picker.scroll)
                .width(Size::px(LIST_W))
                .height(Size::px(monitor_viewport(hint)))
                .scroll_with_arrows(false)
                .child(
                    rect()
                        .width(Size::px(LIST_W))
                        .horizontal()
                        .content(Content::wrap_spacing(MONITOR_GAP))
                        .spacing(MONITOR_GAP)
                        .children(cards),
                ),
        )
        .maybe_child(hint.then(|| {
            rect()
                .width(Size::px(LIST_W))
                .height(Size::px(HINT_H))
                .corner_radius(radius::ROW)
                .background(Color::from(p.bg_surface_alt))
                .padding(Gaps::new(16., 16., 16., 16.))
                .vertical()
                .spacing(6.)
                .child(text("Wayland direct capture available", size::BODY, p.fg_default))
                .child(text(
                    "Falls back to PipeWire portal if wlr-screencopy refuses.",
                    size::CAPTION,
                    p.fg_muted,
                ))
        }))
        .into_element()
}

/// `W×H`, or `None` for an unknown size.
fn dimensions(width: u32, height: u32) -> Option<String> {
    (width > 0 && height > 0).then(|| format!("{width}×{height}"))
}

/// The monitor's mode in physical pixels and its refresh rate.
fn monitor_mode(info: &MonitorInfo) -> String {
    let scaled = |logical: u32| {
        let physical = (f64::from(logical) * f64::from(info.scale)).round();
        #[expect(
            clippy::cast_possible_truncation,
            clippy::cast_sign_loss,
            reason = "a scaled monitor side is a small positive pixel count"
        )]
        let physical = physical.max(0.) as u32;
        physical
    };
    let size = dimensions(scaled(info.geometry.width), scaled(info.geometry.height));
    let rate = info
        .refresh_mhz
        .map(|mhz| format!("{} Hz", (mhz + 500) / 1000));
    let parts: Vec<String> = size.into_iter().chain(rate).collect();
    if parts.is_empty() {
        "mode unknown".to_owned()
    } else {
        parts.join(" · ")
    }
}

#[derive(Clone, PartialEq)]
struct MonitorCard {
    info: MonitorInfo,
    number: usize,
    selected: bool,
    on_select: EventHandler<()>,
}

impl Component for MonitorCard {
    fn render(&self) -> impl IntoElement {
        let p = use_palette();
        let interaction = use_interaction();
        let info = &self.info;
        let title = [Some(format!("Monitor {}", self.number)), Some(info.id.clone())]
            .into_iter()
            .chain(std::iter::once(dimensions(
                info.geometry.width,
                info.geometry.height,
            )))
            .flatten()
            .collect::<Vec<_>>()
            .join(" · ");
        let border = if self.selected {
            stroke(p.accent, 3.)
        } else if interaction.keyboard_focused() {
            stroke(p.focus_ring, 2.)
        } else {
            stroke(p.border, p.card_stroke)
        };
        let bg = if interaction.hovered() && !self.selected {
            p.bg_canvas
        } else {
            p.bg_surface
        };
        let el = rect()
            .width(Size::px(MONITOR_W))
            .height(Size::px(MONITOR_H))
            .corner_radius(radius::ROW)
            .background(Color::from(bg))
            .border(border)
            .padding(Gaps::new(12., 12., 12., 12.))
            .vertical()
            .child(LiveThumb {
                kind: PreviewKind::Monitor,
                id: info.id.clone(),
                size: MONITOR_THUMB,
                radius: radius::THUMB,
                live: true,
            })
            .child(
                rect()
                    .width(Size::fill())
                    .padding(Gaps::new(8., 0., 0., 0.))
                    .vertical()
                    .spacing(1.)
                    .child(text(title, size::LABEL, p.fg_default).width(Size::fill()))
                    .child(text(monitor_mode(info), size::MICRO, p.fg_muted).width(Size::fill())),
            );
        interaction.attach(
            el,
            true,
            AccessibilityRole::ListBoxOption,
            Some(self.on_select.clone()),
        )
    }
}

#[derive(Clone, Copy, PartialEq)]
struct SkeletonCard;

impl Component for SkeletonCard {
    fn render(&self) -> impl IntoElement {
        let p = use_palette();
        let bar = |width: f32, height: f32| {
            rect()
                .width(Size::px(width))
                .height(Size::px(height))
                .corner_radius(radius::XS)
                .background(Color::from(p.bg_surface_alt))
        };
        rect()
            .width(Size::px(MONITOR_W))
            .height(Size::px(MONITOR_H))
            .corner_radius(radius::ROW)
            .background(Color::from(p.bg_surface))
            .border(stroke(p.border, p.card_stroke))
            .padding(Gaps::new(12., 12., 12., 12.))
            .vertical()
            .spacing(8.)
            .child(
                rect()
                    .width(Size::px(f32::from(MONITOR_THUMB.0)))
                    .height(Size::px(f32::from(MONITOR_THUMB.1)))
                    .corner_radius(radius::THUMB)
                    .background(Color::from(p.bg_surface_alt)),
            )
            .child(bar(180., 10.))
            .child(bar(96., 8.))
    }
}

// ── Windows ───────────────────────────────────────────────────────

fn windows_body(
    p: &Palette,
    listing: &Entries,
    selected: Option<usize>,
    picker: &Picker,
) -> Element {
    if !listing.loaded {
        return rect()
            .vertical()
            .spacing(ROW_GAP)
            .children((0..4).map(|i| rect().key(i).child(SkeletonRow).into_element()))
            .into_element();
    }
    if let Some(error) = &listing.error {
        return error_box(p, error, picker.entries).into_element();
    }
    if !listing.lists_windows {
        return empty_box(
            p,
            "Windows are not listed here",
            "This desktop does not list its windows to ferricast. Pick a monitor instead.",
        )
        .into_element();
    }
    if listing.windows.is_empty() {
        return empty_box(
            p,
            "No windows open",
            "Open the window you want to share; it shows up here.",
        )
        .into_element();
    }
    let rows = listing.windows.iter().enumerate().map(|(index, info)| {
        let mut chosen = picker.window;
        let id = info.id.clone();
        rect()
            .key(info.id.clone())
            .child(WindowRow {
                info: info.clone(),
                selected: selected == Some(index),
                on_select: EventHandler::new(move |()| chosen.set(Some(id.clone()))),
            })
            .into_element()
    });
    ScrollView::new_controlled(picker.scroll)
        .width(Size::px(LIST_W))
        .height(Size::px(LIST_H))
        .scroll_with_arrows(false)
        .spacing(ROW_GAP)
        .children(rows)
        .into_element()
}

/// The row's mono sub-line and whether it reads as a failure.
fn window_meta(info: &WindowInfo) -> (String, bool) {
    if !info.capturable {
        return ("no capture backend available".to_owned(), true);
    }
    if info.minimised {
        return ("offscreen · will send black".to_owned(), false);
    }
    let size = info
        .geometry
        .and_then(|g| dimensions(g.width, g.height));
    let app = info.app_id.clone().filter(|app| !app.is_empty());
    let meta: Vec<String> = app.into_iter().chain(size).collect();
    if meta.is_empty() {
        ("size unknown".to_owned(), false)
    } else {
        (meta.join(" "), false)
    }
}

#[derive(Clone, PartialEq)]
struct WindowRow {
    info: WindowInfo,
    selected: bool,
    on_select: EventHandler<()>,
}

impl Component for WindowRow {
    fn render(&self) -> impl IntoElement {
        let p = use_palette();
        let interaction = use_interaction();
        let info = &self.info;
        let title = if info.title.is_empty() {
            "(untitled)".to_owned()
        } else {
            info.title.clone()
        };
        let (meta, failed) = window_meta(info);
        let border = if self.selected {
            stroke(p.accent, 2.)
        } else if interaction.keyboard_focused() {
            stroke(p.focus_ring, 2.)
        } else {
            stroke(p.border, p.card_stroke)
        };
        let bg = if interaction.hovered() && !self.selected && info.capturable {
            p.bg_canvas
        } else {
            p.bg_surface
        };
        let el = rect()
            .width(Size::px(LIST_W))
            .height(Size::px(ROW_H))
            .corner_radius(radius::SM)
            .background(Color::from(bg))
            .border(border)
            .padding(Gaps::new(0., 12., 0., 12.))
            .horizontal()
            .content(Content::Flex)
            .spacing(12.)
            .child(
                rect().padding(Gaps::new(12., 0., 0., 0.)).child(LiveThumb {
                    kind: PreviewKind::Window,
                    id: info.id.clone(),
                    size: ROW_THUMB,
                    radius: radius::XS,
                    live: false,
                }),
            )
            .child(
                rect()
                    .width(Size::flex(1.))
                    .padding(Gaps::new(10., 0., 0., 0.))
                    .vertical()
                    .spacing(2.)
                    .child(text(title, size::BODY_LG, p.fg_default).width(Size::fill()))
                    .child(
                        mono(
                            meta,
                            size::CAPTION,
                            if failed { p.signal_error } else { p.fg_muted },
                        )
                        .width(Size::fill()),
                    ),
            );
        interaction.attach(
            el,
            info.capturable,
            AccessibilityRole::ListBoxOption,
            Some(self.on_select.clone()),
        )
    }
}

#[derive(Clone, Copy, PartialEq)]
struct SkeletonRow;

impl Component for SkeletonRow {
    fn render(&self) -> impl IntoElement {
        let p = use_palette();
        let block = |width: f32, height: f32, r: f32| {
            rect()
                .width(Size::px(width))
                .height(Size::px(height))
                .corner_radius(r)
                .background(Color::from(p.bg_surface_alt))
        };
        rect()
            .width(Size::px(LIST_W))
            .height(Size::px(ROW_H))
            .corner_radius(radius::SM)
            .background(Color::from(p.bg_surface))
            .border(stroke(p.border, p.card_stroke))
            .padding(Gaps::new(12., 12., 12., 12.))
            .horizontal()
            .spacing(12.)
            .child(block(
                f32::from(ROW_THUMB.0),
                f32::from(ROW_THUMB.1),
                radius::XS,
            ))
            .child(
                rect()
                    .vertical()
                    .spacing(8.)
                    .child(block(220., 12., radius::XS))
                    .child(block(120., 8., radius::XS)),
            )
    }
}

// ── Shared pieces ─────────────────────────────────────────────────

/// Tinted card for a tab with nothing to list.
fn empty_box(p: &Palette, title: &'static str, detail: &'static str) -> Rect {
    rect()
        .width(Size::px(LIST_W))
        .corner_radius(radius::ROW)
        .background(Color::from(p.bg_surface_alt))
        .padding(Gaps::new(20., 16., 20., 16.))
        .vertical()
        .spacing(8.)
        .child(text(title, size::BODY_LG, p.fg_default).width(Size::fill()))
        .child(paragraph_text(detail, size::CAPTION, p.fg_muted))
}

/// The listing failed: why, the fallback, and a retry.
fn error_box(p: &Palette, error: &str, entries: State<Entries>) -> Rect {
    rect()
        .width(Size::px(LIST_W))
        .corner_radius(radius::ROW)
        .background(Color::from(p.bg_surface))
        .border(stroke(p.signal_error, p.card_stroke))
        .padding(Gaps::new(12., 16., 16., 16.))
        .vertical()
        .spacing(6.)
        .child(text("Sources could not be listed", size::BODY, p.fg_default))
        .child(paragraph_text(error.to_owned(), size::CAPTION, p.fg_muted))
        .child(paragraph_text(
            "Share on Monitors still works: the system picks the screen.",
            size::CAPTION,
            p.fg_muted,
        ))
        .child(
            rect().padding(Gaps::new(6., 0., 0., 0.)).child(
                Button::new("Try again")
                    .kind(ButtonKind::Quiet)
                    .size(Size::px(160.), 32.)
                    .font_size(size::LABEL)
                    .on_press(move |()| {
                        spawn(reload_entries(entries));
                    }),
            ),
        )
}

/// A source preview: a dark placeholder until the first capture lands,
/// then the capture, taken again every [`THUMBNAIL_REFRESH`] when `live`.
#[derive(Clone, PartialEq)]
struct LiveThumb {
    kind: PreviewKind,
    id: String,
    size: (u16, u16),
    radius: f32,
    live: bool,
}

/// The newest previews, oldest first. The older one stays underneath
/// while the newer one decodes, so a refresh never flashes empty.
type Frames = Vec<(u64, Bytes)>;

async fn follow_thumbnail(
    mut frames: State<Frames>,
    kind: PreviewKind,
    id: String,
    (width, height): (u16, u16),
    live: bool,
) {
    // Twice the box, for HiDPI screens.
    let (max_w, max_h) = (u32::from(width) * 2, u32::from(height) * 2);
    let mut generation = 0_u64;
    loop {
        if let Thumbnail::Ready(png) = Thumbnail::fetch(kind, &id, max_w, max_h).await {
            generation += 1;
            let mut frames = frames.write();
            frames.push((generation, png));
            if frames.len() > 2 {
                frames.remove(0);
            }
        }
        if !live {
            return;
        }
        tokio::time::sleep(THUMBNAIL_REFRESH).await;
    }
}

impl Component for LiveThumb {
    fn render(&self) -> impl IntoElement {
        let p = use_palette();
        let frames = use_state(Frames::new);
        let (kind, id, size, live) = (self.kind, self.id.clone(), self.size, self.live);
        use_hook(move || spawn(follow_thumbnail(frames, kind, id, size, live)));

        let (width, height) = (f32::from(self.size.0), f32::from(self.size.1));
        let shown = frames.read().clone();
        rect()
            .width(Size::px(width))
            .height(Size::px(height))
            .corner_radius(self.radius)
            .background(Color::from(p.thumb))
            .overflow(Overflow::Clip)
            .children(shown.into_iter().map(|(generation, png)| {
                let source: ImageSource = ((self.kind, self.id.clone(), generation), png).into();
                rect()
                    .key(generation)
                    .position(Position::new_absolute().top(0.).left(0.))
                    .width(Size::px(width))
                    .height(Size::px(height))
                    .child(
                        ImageViewer::new(source)
                            .width(Size::px(width))
                            .height(Size::px(height))
                            .aspect_ratio(AspectRatio::Min)
                            .image_cover(ImageCover::Center)
                            .loading_placeholder(rect()),
                    )
                    .into_element()
            }))
    }
}
