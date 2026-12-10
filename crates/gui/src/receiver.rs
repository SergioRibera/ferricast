//! Receiver surfaces: the fullscreen idle screen with its incoming-cast
//! confirm and offline card, and the live overlay the receiver window
//! draws over the picture.

mod cards;
mod hero;
mod live;
pub(crate) mod screen;

use std::time::Duration;

use freya::prelude::*;
use freya::radio::RadioStation;
use freya::winit::monitor::Fullscreen;
use uuid::Uuid;

use crate::state::{AppChannel, AppState};

pub use live::LiveOverlay;

/// How long a sender waits for Accept or Reject before it is turned away.
pub const CONFIRM_WINDOW: Duration = Duration::from_secs(15);

/// Open the receiver screen, or bring it to the front when it already is.
/// Must run on the UI thread.
pub fn show_screen(station: &RadioStation<AppState, AppChannel>) {
    if let Some(window) = station.peek().receiver.screen {
        Platform::get().focus_window(window);
        return;
    }
    let mut station = *station;
    spawn(async move {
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

/// The receiver screen's window: borderless fullscreen on the current
/// display, its state cleared when the user closes it.
#[must_use]
pub fn screen_config(mut station: RadioStation<AppState, AppChannel>) -> WindowConfig {
    let canvas = crate::services::Services::get().receiver_canvas();
    crate::services::app_window(WindowConfig::new_app(screen::ReceiverScreen))
        .with_title("ferricast receiver")
        .with_app_id("rs.sergioribera.ferricast.Receiver")
        .with_size(1200., 720.)
        .with_background(Color::from(canvas))
        .with_window_attributes(|attrs, _| attrs.with_fullscreen(Some(Fullscreen::Borderless(None))))
        .with_on_close(move |_, _| {
            station.write_channel(AppChannel::Receiver).receiver.screen = None;
            CloseDecision::Close
        })
}

/// Close the receiver screen if it is open.
fn close_screen(station: &mut RadioStation<AppState, AppChannel>) {
    let window = station.write_channel(AppChannel::Receiver).receiver.screen.take();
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

/// Whether a live window should cover the screen: it does while the
/// receiver screen is up, so the cast replaces the idle screen.
#[must_use]
pub fn fullscreen_live(station: &RadioStation<AppState, AppChannel>) -> bool {
    station.peek().receiver.screen.is_some()
}

/// Toggle the borderless fullscreen of the current window.
fn toggle_fullscreen() {
    Platform::get().with_window(Platform::window_id(), |window| {
        let next = if window.fullscreen().is_some() {
            None
        } else {
            Some(Fullscreen::Borderless(None))
        };
        window.set_fullscreen(next);
    });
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
