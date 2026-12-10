//! Out-of-process source picker — runs in its own OS-level window.
//!
//! Why a separate window (vs an in-app `Popup` overlay): the user
//! wants the picker reachable even when the main Ferricast window is
//! minimised / backgrounded. A `Popup` is just a child element of
//! the host window — when that window isn't on screen, the popup
//! isn't either. A standalone window has its own surface and the
//! compositor / window manager treats it independently.
//!
//! Stay-on-top: we request `WindowLevel::AlwaysOnTop` via winit's
//! `WindowAttributes`. On X11 / Windows / macOS that's honoured;
//! on Wayland the protocol doesn't expose "always on top" to apps,
//! so it's a best-effort soft-request that the compositor may
//! ignore. The window is still independent (top-level), reachable
//! through Alt-Tab and the compositor's task switcher.
//!
//! ## Wiring
//!
//! [`open_picker`] is the entry point used by [`crate::app`]:
//!
//! 1. Allocates a `tokio::sync::oneshot::channel`.
//! 2. Builds a [`PickerWindowApp`] holding the sender, then calls
//!    `Platform::launch_window` to spawn the window asynchronously.
//! 3. Awaits the user's selection on the receiver.
//! 4. Closes the window via `Platform::close_window` and dispatches
//!    the chosen [`PickedSource`] (or no-op on cancel).
//!
//! The picker UI itself is the [`SourcePicker`] component — same
//! component the prior in-window popup used. Now it lives at the
//! root of [`PickerWindowApp::render`] instead of inside a `Popup`.

use std::cell::RefCell;
use std::rc::Rc;
use std::time::Duration;

use bytes::Bytes;
use ferricast::prelude::*;
use ferricast::{MonitorInfo, SourceEnumerator, WindowIdentifier, WindowInfo};
use freya::prelude::*;
use freya::winit::window::WindowLevel;
use tokio::sync::oneshot;
use tracing::warn;
use uuid::Uuid;

use crate::services::SharedManager;
use crate::services::Services;
use crate::theme::{Palette, Rgb};

#[inline]
fn palette_rgb(c: Rgb) -> (u8, u8, u8) {
    c.into()
}

// ── Entry point used by the main app ──────────────────────────────

/// What the user chose in the picker.
#[derive(Debug, Clone)]
pub struct PickedSource {
    pub source: CaptureSource,
    /// Send the system sound next to the picture.
    pub audio: bool,
}

/// A listed window id as a capture identifier: a number is an X11 XID,
/// anything else a source id as the enumerator lists it (`toplevel:…`,
/// `window:0x…`).
pub(crate) fn window_identifier(id: String) -> WindowIdentifier {
    id.parse::<u64>()
        .map_or_else(|_| WindowIdentifier::Source(id), WindowIdentifier::Id)
}

/// Launch the picker in a new top-level window, await the user's
/// selection, and return it via the supplied `oneshot::Sender`.
/// Returns immediately — the actual window lifecycle runs on a
/// freya-local task spawned here. Multiple concurrent calls open
/// independent windows; cancelling one doesn't affect the others.
///
/// The caller decides what to do with the picked source:
///
/// - In-process flow (main app share button): see [`open_picker`]
///   which wraps this and starts the stream through the local
///   `StreamManager`.
/// - Daemon-driven flow (D-Bus `StartStream` with empty source, Linux):
///   the daemon awaits the reply in its own request handler, then runs
///   `start_stream` itself.
///
/// `None` on the reply channel means "user cancelled / closed the
/// window".
pub fn pick_source(platform: Platform, reply_tx: oneshot::Sender<Option<PickedSource>>) {
    spawn(async move {
        let (tx, rx) = oneshot::channel::<Option<PickedSource>>();
        let app = PickerWindowApp {
            sender: Rc::new(RefCell::new(Some(tx))),
        };

        let p = Services::get().palette();
        let config = crate::services::app_window(WindowConfig::new_app(app))
            .with_title("Pick a source")
            .with_size(680., 520.)
            .with_background(palette_rgb(p.bg_surface))
            .with_transparency(true)
            .with_decorations(false)
            .with_app_id("rs.sergioribera.ferricast.Picker")
            .with_window_attributes(|attrs, _| {
                attrs
                    .with_window_level(WindowLevel::AlwaysOnTop)
                    .with_blur(true)
            });

        let wid = platform.launch_window(config).await;
        platform.focus_window(wid);

        let picked = rx.await.ok().flatten();
        platform.close_window(wid);
        // Best-effort: the caller might have lost interest (e.g.
        // dropped its receiver because of a timeout) — that's fine,
        // we just discard the pick.
        let _ = reply_tx.send(picked);
    });
}

/// Launch the picker and start the stream in-process when the user
/// confirms. Convenience wrapper used by the main app's share
/// buttons. The daemon path uses [`pick_source`] directly because it
/// does the `start_stream` work itself.
pub fn open_picker(
    platform: Platform,
    stream_manager: SharedManager,
    device_id: Uuid,
    on_error: impl FnOnce(String) + 'static,
) {
    let (tx, rx) = oneshot::channel::<Option<PickedSource>>();
    pick_source(platform, tx);
    spawn(async move {
        let Ok(Some(picked)) = rx.await else {
            return;
        };
        // The start runs on the Tokio runtime, not on this UI task: it
        // captures, initialises the encoder and negotiates with the
        // receiver for seconds, partly with blocking calls, and every
        // window shares the UI thread. The picker is already closed;
        // progress shows on the device card through the stream events.
        let start = tokio::spawn(start_stream(stream_manager, device_id, picked));
        let e = match start.await {
            Ok(Ok(())) => return,
            Ok(Err(e)) => e,
            Err(join) => {
                tracing::error!(%join, ?device_id, "start_stream task failed");
                on_error(format!("Could not start: {join}"));
                return;
            }
        };
        tracing::error!(%e, ?device_id, "start_stream");
        // Failures after the start was accepted arrive as
        // StreamError events; only rejections need a notice here.
        if matches!(
            e,
            FerricastError::SessionAlreadyActive(_) | FerricastError::DeviceNotFound(_)
        ) {
            on_error(format!("Could not start: {e}"));
        }
    });
}

/// Starts the stream of `picked` to `device_id` through the local
/// `StreamManager`.
pub(crate) async fn start_stream(
    stream_manager: SharedManager,
    device_id: Uuid,
    picked: PickedSource,
) -> Result<()> {
    let sm = stream_manager.read().await;
    let capture = NativeCapture::new();
    let encoder = H264Encoder::default();
    let config = if picked.audio {
        // Opt the new stream into system audio capture. Bitrate comes
        // from the target device's capability table — see
        // `AudioStreamConfig::for_device`.
        // The mute handle is dropped here for now — once the UI
        // grows a mute toggle the handle needs to be threaded back
        // out into AppState. The manager keeps its own clone for
        // the lifetime of the audio task, so dropping ours doesn't
        // disable capture.
        let mute = AudioMuteHandle::default();
        let audio_cfg = match sm.devices().await.into_iter().find(|d| d.id == device_id) {
            Some(d) => AudioStreamConfig::for_device(&d.capabilities, mute.clone()),
            None => AudioStreamConfig {
                mute: mute.clone(),
                ..AudioStreamConfig::default()
            },
        };
        StreamConfig {
            audio: Some(audio_cfg),
            ..StreamConfig::default()
        }
    } else {
        StreamConfig::default()
    };
    sm.start_stream(device_id, picked.source, capture, encoder, config)
        .await
}

// ── PickerWindowApp ───────────────────────────────────────────────

/// The freya `App` that runs inside the picker window. Holds a
/// one-shot sender that the picker's select/cancel callbacks fire
/// to communicate the user's choice back to [`open_picker`].
pub struct PickerWindowApp {
    /// `RefCell<Option<_>>` because `oneshot::Sender::send` takes
    /// `self`, but `App::render` only sees `&self`. Wrapped in
    /// `Rc` so both `on_select` and `on_cancel` can hold a clone;
    /// whichever fires first `.take()`s the sender and the other
    /// becomes a no-op.
    sender: Rc<RefCell<Option<oneshot::Sender<Option<PickedSource>>>>>,
}

impl App for PickerWindowApp {
    fn render(&self) -> impl IntoElement {
        let sender_select = self.sender.clone();
        let sender_cancel = self.sender.clone();

        let on_select: Rc<dyn Fn(PickedSource)> = Rc::new(move |picked: PickedSource| {
            if let Some(tx) = sender_select.borrow_mut().take() {
                let _ = tx.send(Some(picked));
            }
        });
        let on_cancel: Rc<dyn Fn()> = Rc::new(move || {
            if let Some(tx) = sender_cancel.borrow_mut().take() {
                let _ = tx.send(None);
            }
        });

        SourcePicker {
            on_select,
            on_cancel,
        }
    }
}

// ── SourcePicker (UI body, no Popup wrapper) ──────────────────────

/// Picker UI. Used as the root of the standalone picker window;
/// also reusable from any other surface that wants the same
/// "choose what to share" flow (just instantiate it with the
/// appropriate callbacks).
#[derive(Clone)]
pub struct SourcePicker {
    pub on_select: Rc<dyn Fn(PickedSource)>,
    pub on_cancel: Rc<dyn Fn()>,
}

impl PartialEq for SourcePicker {
    fn eq(&self, other: &Self) -> bool {
        Rc::ptr_eq(&self.on_select, &other.on_select)
            && Rc::ptr_eq(&self.on_cancel, &other.on_cancel)
    }
}

#[derive(Clone, Copy, PartialEq, Eq, Default)]
enum Tab {
    #[default]
    Monitors,
    Windows,
}

#[derive(Default, Clone)]
struct Entries {
    monitors: Vec<MonitorInfo>,
    windows: Vec<WindowInfo>,
    loaded: bool,
    /// Whether the streaming side can actually honour a window
    /// pick. When `false` the picker hides the Windows tab — there
    /// would be no point in selecting a window the capture path
    /// would just fall back to portal-asking-again on. Driven by
    /// the enumerator's capabilities.
    can_capture_window: bool,
    /// `Some` when the listing did not answer. We render the message
    /// instead of an empty grid.
    error: Option<String>,
}

impl Component for SourcePicker {
    fn render(&self) -> impl IntoElement {
        let on_select = self.on_select.clone();
        let on_cancel = self.on_cancel.clone();

        let tab = use_state::<Tab>(Default::default);
        let entries = use_state::<Entries>(Default::default);
        // Audio toggle, off by default; the choice rides in
        // `PickedSource::audio`.
        let audio = use_state::<bool>(|| false);

        // List the sources on mount and again whenever the enumerator
        // reports a change, for as long as the picker is open.
        use_side_effect_with_deps(&(), move |(): &()| {
            spawn(watch_entries(entries));
        });

        let snapshot = entries.read().clone();
        let current_tab = *tab.read();

        // Wrap `on_select` so every emission carries the current
        // audio choice — the grid cards stay oblivious to it.
        let on_select_with_audio: Rc<dyn Fn(CaptureSource)> = {
            let on_select = on_select.clone();
            Rc::new(move |source: CaptureSource| {
                (on_select)(PickedSource {
                    source,
                    audio: *audio.peek_state(),
                });
            })
        };

        // Compact-mode rendering is decided by `snapshot.can_capture_window`:
        // - true  → grid with thumbnail cards (the rich view).
        // - false → bare name list (compositor doesn't expose
        //   ext-foreign-toplevel-image-capture-source, so previews
        //   would be empty placeholders anyway — show the data we
        //   *do* have instead of pretending).
        // Selection paths through start_stream as usual; if the
        // streaming side can't honour the pick either it falls
        // back to the portal flow.
        let compact_windows = !snapshot.can_capture_window;

        let palette = crate::ui::use_palette();
        rect()
            .expanded()
            .background(palette_rgb(palette.bg_surface))
            .corner_radius(16.)
            .border(Border::new().fill(palette_rgb(palette.border)).width(1.))
            .vertical()
            .padding(Gaps::new(24., 24., 20., 24.))
            .spacing(16.)
            .content(Content::Flex)
            .child(header(&palette, on_cancel.clone()))
            .child(tabs_row(&palette, current_tab, tab))
            .child(grid(
                &palette,
                current_tab,
                snapshot,
                on_select_with_audio,
                compact_windows,
            ))
            .child(footer(&palette, on_cancel, audio))
    }
}

fn header(p: &Palette, on_cancel: Rc<dyn Fn()>) -> Rect {
    rect()
        .width(Size::fill())
        .horizontal()
        .cross_align(Alignment::center())
        .content(Content::Flex)
        .child(
            rect()
                .vertical()
                .spacing(4.)
                .child(
                    label()
                        .text("Pick a source")
                        .font_size(18.)
                        .color(palette_rgb(p.fg_default)),
                )
                .child(
                    label()
                        .text("the cast starts as soon as you tap a thumbnail")
                        .font_size(13.)
                        .color(palette_rgb(p.fg_muted)),
                ),
        )
        .child(rect().width(Size::flex(1.)))
        .child(
            rect()
                .height(Size::px(24.))
                .corner_radius(999.)
                .background(palette_rgb(p.bg_surface_alt))
                .padding(Gaps::new(0., 12., 0., 12.))
                .cross_align(Alignment::center())
                .on_press(move |_| (on_cancel)())
                .child(
                    label()
                        .text("Esc to cancel")
                        .font_size(11.)
                        .color(palette_rgb(p.fg_muted)),
                ),
        )
}

fn footer(p: &Palette, on_cancel: Rc<dyn Fn()>, audio_state: State<bool>) -> Rect {
    let audio_on = *audio_state.read();
    // Click target: the whole row toggles. Box-shaped indicator on
    // the left mirrors the state so the affordance reads "checkbox".
    let toggle_row = {
        let bg_indicator = if audio_on { p.accent } else { p.bg_surface_alt };
        let fg_indicator = if audio_on {
            p.fg_on_accent
        } else {
            p.fg_subtle
        };
        rect()
            .horizontal()
            .spacing(10.)
            .cross_align(Alignment::center())
            .on_press(move |_| {
                let mut s = audio_state;
                let cur = *s.peek_state();
                s.set(!cur);
            })
            .child(
                rect()
                    .width(Size::px(18.))
                    .height(Size::px(18.))
                    .corner_radius(4.)
                    .background(palette_rgb(bg_indicator))
                    .border(Border::new().fill(palette_rgb(p.border_strong)).width(1.))
                    .center()
                    .maybe_child(audio_on.then(|| {
                        label()
                            .text("✓")
                            .color(palette_rgb(fg_indicator))
                            .font_size(13.)
                    })),
            )
            .child(
                label()
                    .text("Include audio")
                    .color(palette_rgb(p.fg_default))
                    .font_size(13.),
            )
    };

    rect()
        .width(Size::fill())
        .horizontal()
        .cross_align(Alignment::center())
        .content(Content::Flex)
        .child(toggle_row)
        .child(rect().width(Size::flex(1.)))
        .child(
            rect()
                .padding(Gaps::new(6., 14., 6., 14.))
                .corner_radius(8.)
                .background(palette_rgb(p.bg_surface_alt))
                .on_press(move |_| (on_cancel)())
                .child(
                    label()
                        .text("Cancel")
                        .color(palette_rgb(p.fg_default))
                        .font_size(13.),
                ),
        )
}

// ── Tabs ──────────────────────────────────────────────────────────

/// Segmented tab bar (page 07 `tabs`): outer bar bg `surfaceAlt`
/// radius 10; each inner pill fills its slot, 28 px tall, radius 8,
/// white when active, transparent when not.
fn tabs_row(p: &Palette, current: Tab, tab_state: State<Tab>) -> Rect {
    let monitor_btn = tab_button(p, "Monitors", current == Tab::Monitors, move |_| {
        let mut t = tab_state;
        t.set(Tab::Monitors);
    });
    let window_btn = tab_button(p, "Windows", current == Tab::Windows, move |_| {
        let mut t = tab_state;
        t.set(Tab::Windows);
    });
    rect()
        .width(Size::fill())
        .height(Size::px(36.))
        .corner_radius(10.)
        .background(palette_rgb(p.bg_surface_alt))
        .padding(Gaps::new(4., 4., 4., 4.))
        .horizontal()
        .content(Content::Flex)
        .spacing(4.)
        .child(monitor_btn)
        .child(window_btn)
}

fn tab_button(
    p: &Palette,
    text: &'static str,
    active: bool,
    on_press: impl Fn(Event<PressEventData>) + 'static,
) -> Rect {
    let (bg, fg) = if active {
        (p.bg_surface, p.fg_default)
    } else {
        (p.bg_surface_alt, p.fg_muted)
    };
    rect()
        .width(Size::flex(1.))
        .height(Size::fill())
        .corner_radius(8.)
        .background(palette_rgb(bg))
        .center()
        .on_press(on_press)
        .child(label().text(text).color(palette_rgb(fg)).font_size(12.))
}

// ── Grid ──────────────────────────────────────────────────────────

#[expect(
    clippy::too_many_lines,
    reason = "the grid branches over tab + populated/empty + compact-list/rich-cards and reads top to bottom"
)]
fn grid(
    p: &Palette,
    current: Tab,
    entries: Entries,
    on_select: Rc<dyn Fn(CaptureSource)>,
    compact_windows: bool,
) -> Rect {
    let body = rect()
        .width(Size::fill())
        .height(Size::flex(1.))
        .background(palette_rgb(p.bg_surface))
        .corner_radius(12.)
        .border(Border::new().fill(palette_rgb(p.border)).width(1.))
        .padding(10.);

    if !entries.loaded {
        return body.center().child(
            label()
                .text("Loading sources…")
                .color(palette_rgb(p.fg_muted))
                .font_size(13.),
        );
    }
    if let Some(err) = entries.error.as_ref() {
        return body.center().child(
            label()
                .text(format!("Sources: {err}"))
                .color(palette_rgb(p.signal_error))
                .font_size(13.),
        );
    }

    match current {
        Tab::Monitors => {
            if entries.monitors.is_empty() {
                return body.center().child(empty_msg(
                    p,
                    "No monitors enumerable on this compositor — picker will fall back to the portal at stream time.",
                ));
            }
            let palette = *p;
            let cards = entries.monitors.into_iter().map(move |m| {
                rect().key(m.id.clone()).child(MonitorCard {
                    info: m,
                    palette,
                    on_select: on_select.clone(),
                })
            });
            body.child(
                ScrollView::new()
                    .expanded()
                    .direction(Direction::Vertical)
                    .child(
                        rect()
                            .horizontal()
                            .spacing(8.)
                            .max_width(Size::fill())
                            .content(Content::wrap_spacing(8.))
                            .children(cards),
                    ),
            )
        }
        Tab::Windows => {
            if entries.windows.is_empty() {
                return body.center().child(empty_msg(
                    p,
                    "No windows enumerable on this compositor — pick a monitor or fall back to the portal.",
                ));
            }
            if compact_windows {
                let palette = *p;
                let rows = entries.windows.into_iter().map(move |w| {
                    rect()
                        .key(w.id.clone())
                        .width(Size::fill())
                        .child(WindowRow {
                            info: w,
                            palette,
                            on_select: on_select.clone(),
                        })
                });
                body.child(
                    ScrollView::new()
                        .expanded()
                        .direction(Direction::Vertical)
                        .child(
                            rect()
                                .vertical()
                                .spacing(4.)
                                .width(Size::fill())
                                .children(rows),
                        ),
                )
            } else {
                let palette = *p;
                let cards = entries.windows.into_iter().map(move |w| {
                    rect().key(w.id.clone()).child(WindowCard {
                        info: w,
                        palette,
                        on_select: on_select.clone(),
                    })
                });
                body.child(
                    ScrollView::new()
                        .expanded()
                        .direction(Direction::Vertical)
                        .child(
                            rect()
                                .horizontal()
                                .spacing(8.)
                                .max_width(Size::fill())
                                .content(Content::wrap_spacing(8.))
                                .children(cards),
                        ),
                )
            }
        }
    }
}

fn empty_msg(p: &Palette, text: &str) -> Label {
    label()
        .text(text.to_string())
        .color(palette_rgb(p.fg_muted))
        .font_size(13.)
}

// ── Cards ─────────────────────────────────────────────────────────

const THUMB_W: u16 = 220;
const THUMB_H: u16 = 124;

#[derive(Clone)]
struct MonitorCard {
    info: MonitorInfo,
    palette: Palette,
    on_select: Rc<dyn Fn(CaptureSource)>,
}

impl PartialEq for MonitorCard {
    fn eq(&self, other: &Self) -> bool {
        self.info.id == other.info.id
            && self.info.geometry.width == other.info.geometry.width
            && self.info.geometry.height == other.info.geometry.height
            && self.palette == other.palette
    }
}

impl Component for MonitorCard {
    fn render(&self) -> impl IntoElement {
        let id = self.info.id.clone();
        let label_text = if self.info.name.is_empty() {
            id.clone()
        } else {
            format!("{} ({})", self.info.name, id)
        };
        let geom = format!("{}×{}", self.info.geometry.width, self.info.geometry.height);
        let on_select = self.on_select.clone();
        let id_for_select = id.clone();

        card_shell(
            &self.palette,
            label_text,
            geom,
            &id,
            "monitor",
            THUMB_W,
            THUMB_H,
            move |_| {
                (on_select)(CaptureSource::FullScreen {
                    monitor: Some(id_for_select.clone()),
                });
            },
        )
    }
}

#[derive(Clone)]
struct WindowCard {
    info: WindowInfo,
    palette: Palette,
    on_select: Rc<dyn Fn(CaptureSource)>,
}

impl PartialEq for WindowCard {
    fn eq(&self, other: &Self) -> bool {
        self.info.id == other.info.id
            && self.info.title == other.info.title
            && self.palette == other.palette
    }
}

impl Component for WindowCard {
    fn render(&self) -> impl IntoElement {
        let id = self.info.id.clone();
        let title = if self.info.title.is_empty() {
            "(untitled)".to_string()
        } else {
            self.info.title.clone()
        };
        let app_id = self
            .info
            .app_id
            .clone()
            .filter(|app_id| !app_id.is_empty())
            .unwrap_or_else(|| "—".to_string());
        let on_select = self.on_select.clone();
        let id_for_select = id.clone();

        card_shell(
            &self.palette,
            title,
            app_id,
            &id,
            "window",
            THUMB_W,
            THUMB_H,
            move |_| {
                (on_select)(CaptureSource::Window {
                    identifier: Some(window_identifier(id_for_select.clone())),
                });
            },
        )
    }
}

/// Compact list-row variant of `WindowCard` used when the enumerator
/// reports no window-preview capability. No thumbnail, just a row
/// of text the user can scan and click. Selection routes through
/// the same window source as the card path, so click
/// behavior is identical — only the visual is different.
#[derive(Clone)]
struct WindowRow {
    info: WindowInfo,
    palette: Palette,
    on_select: Rc<dyn Fn(CaptureSource)>,
}

impl PartialEq for WindowRow {
    fn eq(&self, other: &Self) -> bool {
        self.info.id == other.info.id
            && self.info.title == other.info.title
            && self.palette == other.palette
    }
}

impl Component for WindowRow {
    fn render(&self) -> impl IntoElement {
        let p = &self.palette;
        let id = self.info.id.clone();
        let title = if self.info.title.is_empty() {
            "(untitled)".to_string()
        } else {
            self.info.title.clone()
        };
        let app_id = self
            .info
            .app_id
            .clone()
            .filter(|app_id| !app_id.is_empty())
            .unwrap_or_else(|| "—".to_string());
        let on_select = self.on_select.clone();
        let id_for_select = id.clone();

        rect()
            .width(Size::fill())
            .background(palette_rgb(p.bg_surface_alt))
            .corner_radius(8.)
            .border(Border::new().fill(palette_rgb(p.border)).width(1.))
            .padding(Gaps::new(10., 12., 10., 12.))
            .horizontal()
            .cross_align(Alignment::center())
            .spacing(12.)
            .on_press(move |_| {
                (on_select)(CaptureSource::Window {
                    identifier: Some(window_identifier(id_for_select.clone())),
                });
            })
            .child(
                rect()
                    .vertical()
                    .width(Size::flex(1.))
                    .spacing(2.)
                    .child(
                        label()
                            .text(title)
                            .color(palette_rgb(p.fg_default))
                            .font_size(14.)
                            .max_lines(1)
                            .text_overflow(TextOverflow::Ellipsis),
                    )
                    .child(
                        label()
                            .text(app_id)
                            .color(palette_rgb(p.fg_muted))
                            .font_size(11.)
                            .max_lines(1)
                            .text_overflow(TextOverflow::Ellipsis),
                    ),
            )
    }
}

/// Shared visual shell for monitor + window cards. Holds the lazy
/// thumbnail fetch so the layout code stays close to the data.
///
/// The thumbnail is fed into `ImageViewer` which handles async PNG
/// decoding via Freya's asset cache — same path Freya itself uses
/// for any byte-blob image source. Re-renders that re-fetch the same
/// `(cache_key, bytes)` tuple deduplicate via the asset cache.
#[expect(
    clippy::too_many_arguments,
    reason = "card_shell is the shared shell for Monitor and Window cards; packing into a struct would just rename the fields"
)]
fn card_shell(
    p: &Palette,
    title: String,
    subtitle: String,
    cache_key: &str,
    kind: &'static str,
    thumb_w: u16,
    thumb_h: u16,
    on_press: impl Fn(Event<PressEventData>) + 'static,
) -> Rect {
    let thumb = use_state(|| Thumbnail::Loading);
    let cache_key_for_effect = cache_key.to_owned();
    use_side_effect_with_deps(&cache_key_for_effect, move |key: &String| {
        let mut thumb = thumb;
        let k = key.clone();
        spawn(async move {
            thumb.set(Thumbnail::fetch(kind, &k, u32::from(thumb_w), u32::from(thumb_h)).await);
        });
    });

    // Outer thumb frame: always exactly `thumb_w × thumb_h` so the
    // grid stays uniform regardless of what the enumerator
    // returned. The ImageViewer / placeholder lives inside, centered.
    //
    // `AspectRatio::Min` + `ImageCover::Center` make the image
    // scale uniformly until it fills the smaller dimension, then
    // letterbox / pillarbox along the other. Portrait monitors
    // become a centered vertical strip inside the landscape card
    // frame instead of being stretched horizontally; landscape
    // monitors fill the frame; square monitors land in the middle.
    let preview_frame = rect()
        .width(Size::px(f32::from(thumb_w)))
        .height(Size::px(f32::from(thumb_h)))
        .corner_radius(6.)
        .background(palette_rgb(p.bg_canvas))
        .center()
        .overflow(Overflow::Clip)
        .child(match thumb.read().clone() {
            Thumbnail::Ready(bytes) => {
                let source: ImageSource = ((kind, cache_key.to_owned()), bytes).into();
                let viewer: Element = ImageViewer::new(source)
                    .width(Size::px(f32::from(thumb_w)))
                    .height(Size::px(f32::from(thumb_h)))
                    .aspect_ratio(AspectRatio::Min)
                    .image_cover(ImageCover::Center)
                    .into();
                viewer
            }
            state @ (Thumbnail::Loading | Thumbnail::Unavailable) => {
                // No thumbnail bytes yet, or none coming: the backend
                // can't preview this item (e.g. no window capture
                // protocol on the compositor), the request failed or
                // it timed out. For windows we surface the subtitle
                // (app_id) prominently as a fallback identifier; for
                // monitors we show the id text.
                let status = if state == Thumbnail::Loading {
                    "loading preview…"
                } else {
                    "no preview"
                };
                let big = if kind == "window" && subtitle != "—" {
                    subtitle.clone()
                } else {
                    cache_key.to_owned()
                };
                rect()
                    .expanded()
                    .center()
                    .vertical()
                    .spacing(4.)
                    .child(
                        label()
                            .text(big)
                            .color(palette_rgb(p.fg_muted))
                            .font_size(18.)
                            .max_lines(1)
                            .text_overflow(TextOverflow::Ellipsis),
                    )
                    .child(
                        label()
                            .text(status)
                            .color(palette_rgb(p.fg_subtle))
                            .font_size(11.),
                    )
                    .into()
            }
        });

    rect()
        .width(Size::px(f32::from(thumb_w) + 12.))
        .background(palette_rgb(p.bg_surface_alt))
        .corner_radius(10.)
        .padding(6.)
        .vertical()
        .spacing(4.)
        .border(Border::new().fill(palette_rgb(p.border)).width(1.))
        .on_press(on_press)
        .child(preview_frame)
        .child(
            label()
                .text(title)
                .color(palette_rgb(p.fg_default))
                .font_size(13.)
                .max_lines(1)
                .text_overflow(TextOverflow::Ellipsis),
        )
        .child(
            label()
                .text(subtitle)
                .color(palette_rgb(p.fg_muted))
                .font_size(11.)
                .max_lines(1)
                .text_overflow(TextOverflow::Ellipsis),
        )
}

// ── Source listing ────────────────────────────────────────────────

/// Longest the picker waits for one listing call before reporting the
/// enumerator as unresponsive instead of showing "Loading" forever.
const LISTING_TIMEOUT: Duration = Duration::from_secs(5);

/// Longest a card waits for its preview. Longer than the backend's own
/// capture deadline so a slow capture still lands.
const THUMBNAIL_TIMEOUT: Duration = Duration::from_secs(8);

/// Change signals arrive in bursts (a window retitling, several outputs
/// reconfiguring); wait this long and coalesce before listing again.
const REFRESH_DEBOUNCE: Duration = Duration::from_millis(250);

/// Awaits `call`, giving up after `deadline`.
async fn bounded<T>(
    deadline: Duration,
    what: &str,
    call: impl Future<Output = T>,
) -> std::result::Result<T, String> {
    tokio::time::timeout(deadline, call)
        .await
        .map_err(|_| format!("{what}: no answer within {}s", deadline.as_secs()))
}

impl Entries {
    fn failed(error: String) -> Self {
        Self {
            loaded: true,
            error: Some(error),
            ..Self::default()
        }
    }

    /// Lists monitors and windows.
    ///
    /// # Errors
    ///
    /// When the enumerator doesn't answer within [`LISTING_TIMEOUT`].
    /// A call that answers with an error counts as an empty list.
    async fn load(enumerator: &dyn SourceEnumerator) -> std::result::Result<Self, String> {
        let monitors = bounded(LISTING_TIMEOUT, "monitors", enumerator.list_monitors())
            .await?
            .unwrap_or_else(|e| {
                warn!(%e, "list_monitors failed");
                Vec::new()
            });
        let windows = bounded(LISTING_TIMEOUT, "windows", enumerator.list_windows())
            .await?
            .unwrap_or_else(|e| {
                warn!(%e, "list_windows failed");
                Vec::new()
            });
        Ok(Self {
            monitors,
            windows,
            loaded: true,
            // Whether the capture path can stream a window selection
            // without falling back to a portal dialog. Without it the
            // Windows tab shows a plain list instead of preview cards.
            can_capture_window: enumerator
                .capabilities()
                .contains(&ferricast::EnumerationCapability::Windows),
            error: None,
        })
    }
}

/// Keeps `entries` in sync with the source enumerator while the picker
/// is open: lists once, then again after each change it reports. Ends
/// with the picker window, which drops the task.
async fn watch_entries(mut entries: State<Entries>) {
    let Some(enumerator) = crate::local::sources() else {
        entries.set(Entries::failed("no source enumerator".to_owned()));
        return;
    };
    // Subscribe before the first listing so a change in between is not
    // lost.
    let mut changes = enumerator.subscribe();
    loop {
        match Entries::load(enumerator.as_ref()).await {
            Ok(loaded) => entries.set(loaded),
            // Keep showing the last good listing on a failed refresh.
            Err(e) if entries.peek().loaded => warn!(%e, "refreshing sources failed"),
            Err(e) => entries.set(Entries::failed(e)),
        }
        if let Err(tokio::sync::broadcast::error::RecvError::Closed) = changes.recv().await {
            return;
        }
        tokio::time::sleep(REFRESH_DEBOUNCE).await;
        changes = changes.resubscribe();
    }
}

/// Preview state of one picker card.
#[derive(Clone, PartialEq)]
enum Thumbnail {
    Loading,
    Ready(Bytes),
    /// The backend can't preview this source, the request failed or it
    /// timed out.
    Unavailable,
}

impl From<Vec<u8>> for Thumbnail {
    /// The enumerator answers `[]` when the backend can't preview a
    /// source.
    fn from(png: Vec<u8>) -> Self {
        if png.is_empty() {
            Self::Unavailable
        } else {
            Self::Ready(Bytes::from(png))
        }
    }
}

impl Thumbnail {
    async fn fetch(kind: &str, id: &str, max_w: u32, max_h: u32) -> Self {
        let Some(enumerator) = crate::local::sources() else {
            return Self::Unavailable;
        };
        let request = async {
            match kind {
                "monitor" => enumerator.monitor_thumbnail(id, max_w, max_h).await,
                _ => enumerator.window_thumbnail(id, max_w, max_h).await,
            }
        };
        match bounded(THUMBNAIL_TIMEOUT, "thumbnail", request).await {
            Ok(Ok(png)) => png.into(),
            Ok(Err(e)) => {
                tracing::debug!(kind, id, %e, "no thumbnail");
                Self::Unavailable
            }
            Err(e) => {
                tracing::debug!(kind, id, %e, "no thumbnail");
                Self::Unavailable
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[tokio::test(start_paused = true)]
    async fn unanswered_call_times_out_instead_of_waiting_forever() {
        let never = std::future::pending::<()>();
        let err = bounded(LISTING_TIMEOUT, "monitors", never)
            .await
            .unwrap_err();
        assert!(err.contains("monitors"), "{err}");
    }

    #[test]
    fn a_picked_window_keeps_its_listed_id() {
        for (id, expected) in [
            ("toplevel:2", "Source(\"toplevel:2\")"),
            ("window:0x2a00007", "Source(\"window:0x2a00007\")"),
            ("44040199", "Id(44040199)"),
        ] {
            assert_eq!(format!("{:?}", window_identifier(id.to_owned())), expected);
        }
    }

    #[tokio::test(start_paused = true)]
    async fn answered_call_passes_through() {
        assert_eq!(bounded(LISTING_TIMEOUT, "x", async { 7 }).await, Ok(7));
    }

    #[test]
    fn empty_thumbnail_reply_means_no_preview() {
        assert!(Thumbnail::from(Vec::new()) == Thumbnail::Unavailable);
        assert!(matches!(Thumbnail::from(vec![1]), Thumbnail::Ready(_)));
    }
}
