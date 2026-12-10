//! What the live receiver window draws over the picture: the sender pill
//! with its pull-down controls (Stop, Mute, Logs), the audio-only card,
//! the peer-silent card and a Ctrl+I counter strip.

use std::sync::Arc;
use std::sync::atomic::Ordering;
use std::time::{Duration, Instant};

use freya::prelude::*;
use uuid::Uuid;

use super::cards::SilentCard;
use super::hero::{Hero, HeroLayout, use_receiver_palette};
use crate::receiver_window::ReceiverCounters;
use crate::services::Services;
use crate::theme::{ReceiverPalette, ResolvedTheme, radius, size};
use crate::ui::{Button, ButtonKind, mono, text, use_palette};

/// The sender pill, flush with the top edge.
const PILL: (f32, f32) = (240., 36.);
/// The pull-down hint sits this far below the screen top.
const HINT_TOP: f32 = 44.;
/// The hint goes after this long.
const HINT_FOR: Duration = Duration::from_secs(2);
/// Pointer this close to the top reveals the controls.
const REVEAL_ZONE: f64 = 48.;
/// Pointer this far down hides controls it revealed.
const HIDE_BELOW: f64 = 180.;
/// A drag this long from the pill pulls the controls down.
const PULL: f64 = 24.;
/// How often the overlay checks that frames still arrive.
const SILENCE_POLL: Duration = Duration::from_millis(500);
/// Frames missing this long while playing make the sender "silent".
const SILENT_AFTER: Duration = Duration::from_secs(3);
/// A silent sender is dropped after this long.
const HOLD: Duration = Duration::from_secs(10);

/// The overlay of one receiver window.
#[derive(Clone)]
pub struct LiveOverlay {
    pub remote_id: Uuid,
    pub sender: String,
    pub audio_only: bool,
    /// Whether a pause in frames means the sender went quiet. Off for live
    /// mirroring, whose senders stop sending while the screen is still.
    pub watch_silence: bool,
    pub counters: Arc<ReceiverCounters>,
    /// Counter lines for the Ctrl+I strip.
    pub debug: Vec<String>,
}

impl PartialEq for LiveOverlay {
    fn eq(&self, other: &Self) -> bool {
        self.remote_id == other.remote_id
            && self.sender == other.sender
            && self.audio_only == other.audio_only
            && self.watch_silence == other.watch_silence
            && Arc::ptr_eq(&self.counters, &other.counters)
            && self.debug == other.debug
    }
}

/// How the controls came up: the pointer hides what it revealed, the
/// keyboard's stay until Space or Esc.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Controls {
    Hidden,
    ByPointer,
    ByKeyboard,
}

impl LiveOverlay {
    fn session(remote_id: Uuid) -> Option<Uuid> {
        Services::get().station.peek().receiver.session_of(remote_id)
    }

    fn stop(remote_id: Uuid) {
        let services = Services::get();
        if let Some(session) = Self::session(remote_id) {
            services.stop_receiver_session(session);
        } else {
            tracing::debug!(%remote_id, "stop: receiver session already gone");
        }
    }
}

impl Component for LiveOverlay {
    #[expect(
        clippy::too_many_lines,
        reason = "the overlay's layers and their input handling read top to bottom"
    )]
    fn render(&self) -> impl IntoElement {
        let p = use_palette();
        // The live canvas is black whatever the theme, so its quiet text
        // takes the AMOLED hint colour.
        let on_black = ReceiverPalette::for_theme(ResolvedTheme::Dark, true);
        let rp = use_receiver_palette();
        let mut controls = use_state(|| Controls::Hidden);
        let mut hint = use_state(|| true);
        let mut debug = use_state(|| false);
        let mut drag_from = use_state(|| None::<f64>);
        let mut muted = use_state(|| None::<f32>);
        let silent = use_silence(self.remote_id, self.watch_silence, self.counters.clone());

        use_hook(move || {
            spawn(async move {
                tokio::time::sleep(HINT_FOR).await;
                hint.set(false);
            });
        });

        let remote_id = self.remote_id;
        let counters = self.counters.clone();
        let on_mute = move |()| {
            let restore = *muted.read();
            if let Some(gain) = restore {
                counters.set_audio_gain(gain);
                muted.set(None);
            } else {
                muted.set(Some(counters.audio_gain()));
                counters.set_audio_gain(0.);
            }
        };

        let on_key = move |e: Event<KeyboardEventData>| match &e.key {
            Key::Character(c) if c == " " => {
                let next = if *controls.read() == Controls::Hidden {
                    Controls::ByKeyboard
                } else {
                    Controls::Hidden
                };
                controls.set(next);
            }
            Key::Character(c) if c.eq_ignore_ascii_case("i") && e.modifiers.ctrl() => {
                let next = !*debug.read();
                debug.set(next);
            }
            Key::Named(NamedKey::Escape) => {
                if *controls.read() == Controls::Hidden {
                    Platform::get().with_window(Platform::window_id(), |window| {
                        window.set_fullscreen(None);
                    });
                } else {
                    controls.set(Controls::Hidden);
                }
            }
            _ => {}
        };
        let on_move = move |e: Event<PointerEventData>| {
            let y = e.global_location().y;
            let pulled = drag_from.read().is_some_and(|from| y - from > PULL);
            let current = *controls.read();
            if (y < REVEAL_ZONE || pulled) && current == Controls::Hidden {
                controls.set(Controls::ByPointer);
            } else if y > HIDE_BELOW && current == Controls::ByPointer && drag_from.read().is_none() {
                controls.set(Controls::Hidden);
            }
        };

        let shown = *controls.read() != Controls::Hidden;
        let pill = rect()
            .position(Position::new_absolute().top(0.).left(0.))
            .width(Size::fill())
            .cross_align(Alignment::Center)
            .vertical()
            .child(
                rect()
                    .width(Size::px(PILL.0))
                    .height(Size::px(PILL.1))
                    .corner_radius(radius::PILL)
                    .background(Color::from(p.bg_surface))
                    .padding(Gaps::new(0., 16., 0., 16.))
                    .center()
                    .cursor(CursorIcon::Grab)
                    .on_pointer_down(move |e: Event<PointerEventData>| {
                        drag_from.set(Some(e.global_location().y));
                    })
                    .child(text(self.sender.clone(), size::LABEL, p.fg_default)),
            )
            .maybe(*hint.read() && !shown, |el| {
                el.child(
                    rect()
                        .margin(Gaps::new(HINT_TOP - PILL.1, 0., 0., 0.))
                        .child(text("⬇ pull down to control", size::CAPTION, on_black.hint)),
                )
            })
            .maybe(shown, |el| {
                el.child(
                    rect()
                        .margin(Gaps::new(8., 0., 0., 0.))
                        .padding(8.)
                        .corner_radius(radius::MD)
                        .background(Color::from(p.bg_surface))
                        .horizontal()
                        .spacing(8.)
                        .child(
                            Button::new("Stop")
                                .kind(ButtonKind::Danger)
                                .size(Size::px(96.), 36.)
                                .on_press(move |()| Self::stop(remote_id)),
                        )
                        .child(
                            Button::new(if muted.read().is_some() { "Unmute" } else { "Mute" })
                                .size(Size::px(96.), 36.)
                                .on_press(on_mute),
                        )
                        .child(
                            Button::new("Logs")
                                .size(Size::px(96.), 36.)
                                .on_press(|()| open_log_folder()),
                        ),
                )
            });

        rect()
            .position(Position::new_global().top(0.).left(0.))
            .layer(Layer::Overlay)
            .width(Size::window_percent(100.))
            .height(Size::window_percent(100.))
            .on_global_key_down(on_key)
            .on_global_pointer_move(on_move)
            .on_global_pointer_up(move |_| drag_from.set(None))
            .maybe(self.audio_only, |el| {
                el.child(
                    rect()
                        .expanded()
                        .center()
                        .vertical()
                        .spacing(8.)
                        .child(text(self.sender.clone(), size::H1, on_black.wordmark))
                        .child(text("Audio only", size::BODY_LG, on_black.hint)),
                )
            })
            .map(silent, |el, quiet| {
                let secs = quiet.as_secs();
                el.child(
                    rect()
                        .position(Position::new_global().top(0.).left(0.))
                        .width(Size::window_percent(100.))
                        .height(Size::window_percent(100.))
                        .background(Color::from(rp.canvas))
                        .child(Hero {
                            layout: HeroLayout::Lifted,
                        })
                        .child(
                            rect()
                                .position(Position::new_global().top(0.).left(0.))
                                .layer(Layer::Overlay)
                                .width(Size::window_percent(100.))
                                .height(Size::window_percent(100.))
                                .center()
                                .child(SilentCard {
                                    silent_for: super::clock(secs),
                                    hold_secs: HOLD.as_secs(),
                                    on_stop: EventHandler::new(move |()| Self::stop(remote_id)),
                                }),
                        ),
                )
            })
            .child(pill)
            .maybe(*debug.read(), |el| {
                el.child(
                    rect()
                        .position(Position::new_absolute().bottom(0.).left(0.))
                        .width(Size::fill())
                        .padding(12.)
                        .vertical()
                        .spacing(4.)
                        .background(crate::theme::Rgb(0, 0, 0).alpha(180))
                        .children(
                            self.debug
                                .iter()
                                .map(|line| mono(line.clone(), size::LABEL, on_black.hint).into_element()),
                        ),
                )
            })
    }
}

/// How long the sender has been quiet, once it counts as silent. Drops
/// the session when the hold runs out, so the idle screen comes back
/// instead of a frozen picture.
fn use_silence(
    remote_id: Uuid,
    watch: bool,
    counters: Arc<ReceiverCounters>,
) -> Option<Duration> {
    let mut quiet = use_state(|| None::<Duration>);
    use_hook(move || {
        if !watch {
            return;
        }
        spawn(async move {
            let frames = || {
                counters.video_frames.load(Ordering::Relaxed)
                    + counters.audio_frames.load(Ordering::Relaxed)
            };
            let mut seen = frames();
            let mut since = Instant::now();
            let mut dropped = false;
            loop {
                tokio::time::sleep(SILENCE_POLL).await;
                let now = frames();
                let playing = LiveOverlay::session(remote_id).is_some_and(|session| {
                    Services::get().station.peek().receiver.playing.contains(&session)
                });
                if now != seen || !playing {
                    seen = now;
                    since = Instant::now();
                    dropped = false;
                    quiet.set_if_modified(None);
                    continue;
                }
                let elapsed = since.elapsed();
                if elapsed < SILENT_AFTER {
                    continue;
                }
                quiet.set_if_modified(Some(Duration::from_secs(elapsed.as_secs())));
                if elapsed >= HOLD && !dropped {
                    dropped = true;
                    LiveOverlay::stop(remote_id);
                }
            }
        });
    });
    *quiet.read()
}

/// Folder the trace log is written to.
fn log_folder() -> Option<std::path::PathBuf> {
    let file = match std::env::var("FERRICAST_TRACE_LOG") {
        Ok(path) if !path.is_empty() => Some(std::path::PathBuf::from(path)),
        _ => Some(crate::default_trace_log_path()),
    }?;
    file.parent().map(std::path::Path::to_path_buf)
}

/// Show the log folder in the system file manager.
fn open_log_folder() {
    let Some(folder) = log_folder() else {
        tracing::warn!("no log folder on this platform");
        return;
    };
    let opener = if cfg!(windows) {
        "explorer"
    } else if cfg!(target_os = "macos") {
        "open"
    } else {
        "xdg-open"
    };
    if let Err(e) = std::process::Command::new(opener).arg(&folder).spawn() {
        tracing::warn!(%e, folder = %folder.display(), "could not open the log folder");
    }
}
