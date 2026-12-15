//! Receiver surfaces: the full-screen reception screen with its gallery
//! or clock, its PIN, confirm and offline cards, and the live overlay
//! the receiver window draws over the picture.

pub(crate) mod ambient;
mod cards;
pub(crate) mod editor;
mod live;
pub(crate) mod screen;
mod shader;
pub(crate) mod tv;
mod veil;

use std::time::Duration;

use freya::prelude::*;
use freya::radio::RadioStation;
use freya::winit::event_loop::ActiveEventLoop;
use freya::winit::monitor::{Fullscreen, MonitorHandle};
use uuid::Uuid;

use crate::receiver_window::LiveView;
use crate::state::{AppChannel, AppState};

pub use live::LiveOverlay;

/// How long a sender waits for Accept or Reject before it is turned away.
pub const CONFIRM_WINDOW: Duration = Duration::from_secs(15);

/// Open the reception screen, or bring it to the front when it already
/// is. Must run on the UI thread.
pub fn show_screen(station: &RadioStation<AppState, AppChannel>) {
    if let Some(window) = station.peek().receiver.screen {
        Platform::get().focus_window(window);
        return;
    }
    let mut station = *station;
    spawn_global(async move {
        // Another caller may have opened it while this task waited.
        if station.peek().receiver.screen.is_some() {
            return;
        }
        let platform = Platform::get();
        let config = screen_config(station);
        let window = platform.launch_window(config).await;
        station.write_channel(AppChannel::Receiver).receiver.screen = Some(window);
        platform.focus_window(window);
    });
}

/// The monitor the user picked for the reception screen, by name.
#[must_use]
pub fn chosen_monitor(station: &RadioStation<AppState, AppChannel>) -> Option<String> {
    station
        .peek()
        .settings
        .as_ref()
        .and_then(|s| s.reception.monitor.clone())
}

/// The monitor called `name`; the primary one when it is not connected
/// (or none was picked).
#[must_use]
pub fn find_monitor(event_loop: &dyn ActiveEventLoop, name: Option<&str>) -> Option<MonitorHandle> {
    name.and_then(|name| {
        event_loop
            .available_monitors()
            .find(|monitor| monitor.name().is_some_and(|n| n == name))
    })
    .or_else(|| event_loop.primary_monitor())
}

/// Names of the connected monitors, the primary one first.
pub async fn monitor_names() -> Vec<String> {
    Platform::get()
        .post_callback(|ctx| {
            let primary = ctx
                .active_event_loop
                .primary_monitor()
                .and_then(|m| m.name().map(std::borrow::Cow::into_owned));
            let mut names: Vec<String> = ctx
                .active_event_loop
                .available_monitors()
                .filter_map(|m| m.name().map(std::borrow::Cow::into_owned))
                .collect();
            names.sort_by_key(|name| Some(name) != primary.as_ref());
            names.dedup();
            names
        })
        .await
        .unwrap_or_default()
}

/// Borderless full screen on the reception screen's monitor: the screen
/// itself, and every cast while the screen is open, so the cast covers it.
#[must_use]
pub fn reception_fullscreen(event_loop: &dyn ActiveEventLoop, monitor: Option<&str>) -> Fullscreen {
    Fullscreen::Borderless(find_monitor(event_loop, monitor))
}

/// Move an open reception screen to monitor `name` (the primary one for
/// `None`), full screen there.
pub fn move_screen(station: &RadioStation<AppState, AppChannel>, name: Option<String>) {
    let Some(window) = station.peek().receiver.screen else {
        return;
    };
    Platform::get().with_window(window, move |window| {
        let monitor = name
            .as_deref()
            .and_then(|name| {
                window
                    .available_monitors()
                    .find(|m| m.name().is_some_and(|n| n == name))
            })
            .or_else(|| window.primary_monitor());
        window.set_fullscreen(Some(Fullscreen::Borderless(monitor)));
    });
}

/// The reception screen's window: borderless full screen on the chosen
/// monitor, its state cleared when the user closes it.
#[must_use]
pub fn screen_config(mut station: RadioStation<AppState, AppChannel>) -> WindowConfig {
    let monitor = chosen_monitor(&station);
    // Casts are drawn here too: the renderer their frames are best on.
    let mut config = crate::services::app_window(WindowConfig::new_app(screen::ReceiverScreen));
    if let Some(renderer) = crate::receiver_window::VideoReceiver::preferred_renderer() {
        config = config.with_renderer(renderer);
    }
    config
        .with_title("ferricast receiver")
        .with_app_id("rs.sergioribera.ferricast.Receiver")
        .with_size(1200., 720.)
        .with_background(Color::from(tv::CANVAS))
        .with_window_attributes(move |attrs, event_loop| {
            attrs.with_fullscreen(Some(reception_fullscreen(event_loop, monitor.as_deref())))
        })
        .with_on_close(move |_, _| {
            // A cast shown here ends with the screen.
            clear_screen_cast(&mut station);
            station.write_channel(AppChannel::Receiver).receiver.screen = None;
            CloseDecision::Close
        })
}

/// Close the reception screen if it is open.
fn close_screen(station: &mut RadioStation<AppState, AppChannel>) {
    let window = station
        .write_channel(AppChannel::Receiver)
        .receiver
        .screen
        .take();
    if let Some(window) = window {
        Platform::get().close_window(window);
    }
}

/// A sender connected: one that waits for an answer needs the screen
/// that asks for it.
pub fn on_session(station: &RadioStation<AppState, AppChannel>, receiver_id: Uuid) {
    let waiting = station
        .peek()
        .receiver
        .incoming
        .iter()
        .any(|r| r.receiver_id == receiver_id);
    if waiting {
        show_screen(station);
    }
}

thread_local! {
    /// The cast the reception screen shows, while it shows one. UI thread
    /// only: the view holds the cast's receivers.
    static ON_SCREEN: std::cell::RefCell<Option<LiveView>> = const { std::cell::RefCell::new(None) };
}

/// Show `view` on the open reception screen. `view` back, for a window
/// of its own, when there is no screen or it already shows a cast.
#[must_use]
pub fn cast_on_screen(
    station: &RadioStation<AppState, AppChannel>,
    view: LiveView,
) -> Option<LiveView> {
    let mut station = *station;
    let free = {
        let state = station.peek();
        state.receiver.screen.is_some() && state.receiver.on_screen.is_none()
    };
    if !free {
        return Some(view);
    }
    let remote = view.remote_id();
    ON_SCREEN.with(|slot| *slot.borrow_mut() = Some(view));
    station
        .write_channel(AppChannel::Receiver)
        .receiver
        .on_screen = Some(remote);
    None
}

/// The cast of remote sender `remote_id` ended: the reception screen
/// goes back to waiting if it showed it.
pub fn cast_ended(station: &RadioStation<AppState, AppChannel>, remote_id: Uuid) {
    let mut station = *station;
    if station.peek().receiver.on_screen == Some(remote_id) {
        clear_screen_cast(&mut station);
    }
}

/// The cast the reception screen shows, while it shows one.
#[must_use]
pub fn screen_cast() -> Option<LiveView> {
    ON_SCREEN.with(|slot| slot.borrow().clone())
}

fn clear_screen_cast(station: &mut RadioStation<AppState, AppChannel>) {
    ON_SCREEN.with(|slot| slot.borrow_mut().take());
    station
        .write_channel(AppChannel::Receiver)
        .receiver
        .on_screen = None;
}

/// The monitor an open reception screen is on, by name (`None`: the
/// primary one).
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ReceptionMonitor(pub Option<String>);

/// Where a live window should go full screen: on the reception screen's
/// monitor while that screen is up, so the cast covers it there.
#[must_use]
pub fn fullscreen_live(station: &RadioStation<AppState, AppChannel>) -> Option<ReceptionMonitor> {
    station
        .peek()
        .receiver
        .screen
        .is_some()
        .then(|| ReceptionMonitor(chosen_monitor(station)))
}

/// Toggle the borderless full screen of the current window.
fn toggle_fullscreen() {
    Platform::get().with_window(Platform::window_id(), |window| {
        let next = if window.fullscreen().is_some() {
            None
        } else {
            Some(Fullscreen::Borderless(window.current_monitor()))
        };
        window.set_fullscreen(next);
    });
}

/// Leave full screen; the screen itself stays until it is closed.
fn leave_fullscreen() {
    Platform::get().with_window(Platform::window_id(), |window| window.set_fullscreen(None));
}

/// Seconds as `m:ss`, the way the silence counter reads.
#[must_use]
fn clock(secs: u64) -> String {
    format!("{}:{:02}", secs / 60, secs % 60)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn clock_reads_minutes_and_padded_seconds() {
        assert_eq!(clock(4), "0:04");
        assert_eq!(clock(65), "1:05");
    }
}
