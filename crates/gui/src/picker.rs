//! Source picker in its own top-level, always-on-top window.
//!
//! A separate window (not an overlay inside the main window) so the
//! picker is reachable while the main window is minimised or hidden in
//! the tray. On Wayland "always on top" is only a hint the compositor may
//! ignore; the window is still an independent toplevel.
//!
//! [`pick_source`] opens the window and answers with the user's choice;
//! [`start_cast`] also starts the stream with it, or starts an audio-only
//! cast without asking. The dialog itself is [`view::SourcePicker`].

pub(crate) mod view;

use std::cell::RefCell;
use std::rc::Rc;
use std::time::Duration;

use bytes::Bytes;
use ferricast::capture::{STILL_FPS, StillCapture};
use ferricast::prelude::*;
use ferricast::{MonitorInfo, SourceEnumerator, WindowIdentifier, WindowInfo};
use freya::prelude::*;
use freya::winit::window::WindowLevel;
use tokio::sync::oneshot;
use tracing::warn;
use uuid::Uuid;

use crate::services::{Services, SharedManager};
use crate::state::{AppChannel, CastContent};

/// What the user chose in the picker.
#[derive(Debug, Clone)]
pub struct PickedSource {
    pub source: CaptureSource,
    /// Send the system sound next to the picture.
    pub audio: bool,
}

/// A cast to start, its content decided.
#[derive(Debug, Clone)]
pub enum Cast {
    /// The picked screen or window.
    Screen(PickedSource),
    /// The system sound alone: no screen is captured, receivers get a
    /// still black picture under it.
    AudioOnly,
}

/// Bitrate of the still picture of an audio-only cast: it never changes,
/// so its frames after a keyframe are a few bytes each.
const AUDIO_ONLY_VIDEO_KBPS: u32 = 250;

/// A listed window id as a capture identifier: a number is an X11 XID,
/// anything else a source id as the enumerator lists it (`toplevel:…`,
/// `window:0x…`).
pub(crate) fn window_identifier(id: String) -> WindowIdentifier {
    id.parse::<u64>()
        .map_or_else(|_| WindowIdentifier::Source(id), WindowIdentifier::Id)
}

/// Who asked for the picker; names the target under the title.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Requester {
    /// A share button of this app, for this device.
    Device(Uuid),
    /// A D-Bus `StartStream` without a source, for this device.
    #[cfg_attr(
        not(target_os = "linux"),
        expect(dead_code, reason = "the D-Bus service runs on Linux only")
    )]
    DBus(Uuid),
}

impl Requester {
    const fn device(self) -> Uuid {
        match self {
            Self::Device(id) | Self::DBus(id) => id,
        }
    }

    /// The `for …` line under the dialog title.
    fn subtitle(self) -> String {
        let station = Services::get().station;
        let state = station.peek();
        let name = state
            .devices
            .get(&self.device())
            .map(|d| state.display_name(d));
        match (self, name) {
            (_, Some(name)) => format!("for {name}"),
            (Self::Device(id), None) => format!("for {id}"),
            (Self::DBus(_), None) => "for a D-Bus request".to_owned(),
        }
    }
}

/// Size of the dialog card.
const CARD_W: f32 = 680.;
const CARD_H: f32 = 520.;
/// The card's 1 px outer stroke needs a pixel of window on every side.
const CARD_STROKE: f32 = 1.;

/// Open the picker in a new top-level window and answer on `reply_tx`
/// with the user's choice, `None` when they cancel or close it. Returns
/// at once; each call opens its own window.
///
/// The in-app share buttons go through [`start_cast`]; the D-Bus
/// `StartStream` without a source awaits the reply and starts the stream
/// itself.
pub fn pick_source(
    platform: Platform,
    requester: Requester,
    reply_tx: oneshot::Sender<Option<PickedSource>>,
) {
    spawn_global(async move {
        let (tx, rx) = oneshot::channel::<Option<PickedSource>>();
        let app = PickerWindowApp {
            subtitle: requester.subtitle(),
            sender: Rc::new(RefCell::new(Some(tx))),
        };
        let window = 2. * CARD_STROKE;
        let config = crate::services::app_window(WindowConfig::new_app(app))
            .with_title("Pick a source")
            .with_size(f64::from(CARD_W + window), f64::from(CARD_H + window))
            .with_background(Color::TRANSPARENT)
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
        // The caller may have stopped waiting; the pick is then dropped.
        let _ = reply_tx.send(picked);
    });
}

/// Cast `content` to `device_id` in-process: an audio-only cast starts
/// at once, a screen cast once the user picks a source in the picker.
/// `on_error` gets the reason a start was refused.
pub fn start_cast(
    platform: Platform,
    stream_manager: SharedManager,
    device_id: Uuid,
    content: CastContent,
    on_error: impl FnOnce(String) + 'static,
) {
    match content {
        CastContent::AudioOnly => {
            spawn_global(launch(stream_manager, device_id, Cast::AudioOnly, on_error));
        }
        CastContent::Screen => {
            let (tx, rx) = oneshot::channel::<Option<PickedSource>>();
            pick_source(platform, Requester::Device(device_id), tx);
            spawn_global(async move {
                let Ok(Some(picked)) = rx.await else {
                    return;
                };
                launch(stream_manager, device_id, Cast::Screen(picked), on_error).await;
            });
        }
    }
}

/// Note on the state that the next start of `device_id` is an audio-only
/// cast, for its session record. Runs on the UI thread, before the start.
pub(crate) fn expect_audio_only(device_id: Uuid) {
    let mut station = Services::get().station;
    station
        .write_channel(AppChannel::Streaming)
        .audio_only_starts
        .insert(device_id);
}

/// Starts `cast` from a UI task and reports a refused start to `on_error`.
async fn launch(
    stream_manager: SharedManager,
    device_id: Uuid,
    cast: Cast,
    on_error: impl FnOnce(String) + 'static,
) {
    if matches!(cast, Cast::AudioOnly) {
        expect_audio_only(device_id);
    }
    // The start runs on the Tokio runtime, not on this UI task: it
    // captures, initialises the encoder and negotiates with the
    // receiver for seconds, partly with blocking calls, and every
    // window shares the UI thread. Progress shows on the device card
    // through the stream events.
    let start = tokio::spawn(start_stream(stream_manager, device_id, cast));
    let outcome = start.await;
    if !matches!(outcome, Ok(Ok(()))) {
        // A start refused before its `StreamStarting` leaves the note.
        Services::get()
            .station
            .write_channel(AppChannel::Streaming)
            .audio_only_starts
            .remove(&device_id);
    }
    let e = match outcome {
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
}

/// Starts `cast` to `device_id` through the local `StreamManager`.
pub(crate) async fn start_stream(
    stream_manager: SharedManager,
    device_id: Uuid,
    cast: Cast,
) -> Result<()> {
    let sm = stream_manager.read().await;
    let encoder = H264Encoder::default();
    let audio = match &cast {
        Cast::Screen(picked) => picked.audio,
        Cast::AudioOnly => true,
    };
    let mut config = StreamConfig::default();
    if audio {
        // Bitrate comes from the target device's capability table. The
        // manager keeps its own clone of the mute handle for the life of
        // the audio task, so dropping ours does not disable capture.
        let mute = AudioMuteHandle::default();
        config.audio = Some(
            match sm.devices().await.into_iter().find(|d| d.id == device_id) {
                Some(d) => AudioStreamConfig::for_device(&d.capabilities, mute),
                None => AudioStreamConfig {
                    mute,
                    ..AudioStreamConfig::default()
                },
            },
        );
    }
    match cast {
        Cast::Screen(picked) => {
            sm.start_stream(
                device_id,
                picked.source,
                NativeCapture::new(),
                encoder,
                config,
            )
            .await
        }
        Cast::AudioOnly => {
            let config = StreamConfig {
                fps: STILL_FPS,
                bitrate_kbps: AUDIO_ONLY_VIDEO_KBPS,
                ..config
            };
            // The still capture shows no source; any will do.
            let source = CaptureSource::FullScreen { monitor: None };
            sm.start_stream(device_id, source, StillCapture::new(), encoder, config)
                .await
        }
    }
}

/// The app inside the picker window.
pub struct PickerWindowApp {
    subtitle: String,
    /// `oneshot::Sender::send` takes `self` while `render` only sees
    /// `&self`; whichever of share and cancel fires first takes it.
    sender: Rc<RefCell<Option<oneshot::Sender<Option<PickedSource>>>>>,
}

impl PickerWindowApp {
    fn reply(&self) -> EventHandler<Option<PickedSource>> {
        let sender = self.sender.clone();
        EventHandler::new(move |picked: Option<PickedSource>| {
            if let Some(tx) = sender.borrow_mut().take() {
                let _ = tx.send(picked);
            }
        })
    }
}

impl App for PickerWindowApp {
    fn render(&self) -> impl IntoElement {
        view::SourcePicker {
            subtitle: self.subtitle.clone(),
            on_reply: self.reply(),
        }
    }
}

// ── Source listing ────────────────────────────────────────────────

/// Longest the picker waits for one listing call before reporting the
/// enumerator as unresponsive instead of showing "Loading" forever.
const LISTING_TIMEOUT: Duration = Duration::from_secs(5);

/// Longest a card waits for its preview. Longer than the backend's own
/// capture deadline so a slow capture still lands.
const THUMBNAIL_TIMEOUT: Duration = Duration::from_secs(8);

/// How often a monitor preview is taken again while the picker is open.
const THUMBNAIL_REFRESH: Duration = Duration::from_secs(3);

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

/// The picker's tabs.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
enum Tab {
    #[default]
    Monitors,
    Windows,
    /// A region of the desktop. The capture path takes whole monitors
    /// and windows only, so the tab explains that instead of listing.
    Areas,
}

/// What the enumerator listed.
#[derive(Debug, Default, Clone, PartialEq)]
struct Entries {
    monitors: Vec<MonitorInfo>,
    windows: Vec<WindowInfo>,
    loaded: bool,
    /// The enumerator lists windows in this session.
    lists_windows: bool,
    /// Outputs are captured through wlr-screencopy, with the portal as
    /// the fallback.
    direct_capture: bool,
    /// The listing did not answer.
    error: Option<String>,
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
        let direct_capture = bounded(
            LISTING_TIMEOUT,
            "capture backends",
            ferricast::capture::wayland_direct_capture(),
        )
        .await
        .unwrap_or(false);
        Ok(Self {
            monitors,
            windows,
            loaded: true,
            lists_windows: enumerator
                .capabilities()
                .contains(&ferricast::EnumerationCapability::Windows),
            direct_capture,
            error: None,
        })
    }

    /// The monitor that stays selected: the one the user chose while it
    /// is listed, else the configured default, the primary, the first.
    fn monitor_choice(&self, chosen: Option<&str>, preferred: Option<&str>) -> Option<usize> {
        let position = |id: &str| self.monitors.iter().position(|m| m.id == id);
        chosen
            .and_then(position)
            .or_else(|| preferred.and_then(position))
            .or_else(|| self.monitors.iter().position(|m| m.primary))
            .or_else(|| (!self.monitors.is_empty()).then_some(0))
    }

    /// The window the user chose, while it is listed and capturable.
    fn window_choice(&self, chosen: Option<&str>) -> Option<usize> {
        let chosen = chosen?;
        self.windows
            .iter()
            .position(|w| w.id == chosen && w.capturable)
    }

    /// What Share streams on `tab`, `None` while there is nothing to share.
    /// A session that lists no monitor still shares: with no monitor named
    /// the capture asks the system (the portal dialog on Wayland).
    fn share_target(
        &self,
        tab: Tab,
        monitor: Option<usize>,
        window: Option<usize>,
    ) -> Option<CaptureSource> {
        if !self.loaded {
            return None;
        }
        match tab {
            Tab::Monitors if self.monitors.is_empty() => {
                Some(CaptureSource::FullScreen { monitor: None })
            }
            Tab::Monitors => self
                .monitors
                .get(monitor?)
                .map(|m| CaptureSource::FullScreen {
                    monitor: Some(m.id.clone()),
                }),
            Tab::Windows => self.windows.get(window?).map(|w| CaptureSource::Window {
                identifier: Some(window_identifier(w.id.clone())),
            }),
            Tab::Areas => None,
        }
    }
}

/// The next selectable index `delta` steps from `current` in a list of
/// `len`, skipping entries `selectable` refuses; `current` when there is
/// none that way.
fn step(
    current: Option<usize>,
    len: usize,
    delta: isize,
    selectable: impl Fn(usize) -> bool,
) -> Option<usize> {
    let Some(current) = current else {
        return if delta >= 0 {
            (0..len).find(|&i| selectable(i))
        } else {
            (0..len).rev().find(|&i| selectable(i))
        };
    };
    let mut at = current;
    loop {
        at = at.checked_add_signed(delta).filter(|&i| i < len)?;
        if selectable(at) {
            return Some(at);
        }
    }
}

/// Lists once into `entries`.
async fn reload_entries(mut entries: State<Entries>) {
    let Some(enumerator) = crate::local::sources() else {
        entries.set(Entries::failed("no source enumerator".to_owned()));
        return;
    };
    match Entries::load(enumerator.as_ref()).await {
        Ok(loaded) => entries.set(loaded),
        Err(e) => entries.set(Entries::failed(e)),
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
            Err(e) if entries.peek().loaded && entries.peek().error.is_none() => {
                warn!(%e, "refreshing sources failed");
            }
            Err(e) => entries.set(Entries::failed(e)),
        }
        if let Err(tokio::sync::broadcast::error::RecvError::Closed) = changes.recv().await {
            return;
        }
        tokio::time::sleep(REFRESH_DEBOUNCE).await;
        changes = changes.resubscribe();
    }
}

/// What a preview shows.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
enum PreviewKind {
    Monitor,
    Window,
}

/// Preview of one source.
#[derive(Clone, PartialEq)]
enum Thumbnail {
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
    async fn fetch(kind: PreviewKind, id: &str, max_w: u32, max_h: u32) -> Self {
        let Some(enumerator) = crate::local::sources() else {
            return Self::Unavailable;
        };
        let request = async {
            match kind {
                PreviewKind::Monitor => enumerator.monitor_thumbnail(id, max_w, max_h).await,
                PreviewKind::Window => enumerator.window_thumbnail(id, max_w, max_h).await,
            }
        };
        match bounded(THUMBNAIL_TIMEOUT, "thumbnail", request).await {
            Ok(Ok(png)) => png.into(),
            Ok(Err(e)) => {
                tracing::debug!(?kind, id, %e, "no thumbnail");
                Self::Unavailable
            }
            Err(e) => {
                tracing::debug!(?kind, id, %e, "no thumbnail");
                Self::Unavailable
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use ferricast::Geometry;

    use super::*;

    fn monitor(id: &str, primary: bool) -> MonitorInfo {
        MonitorInfo {
            id: id.to_owned(),
            name: id.to_owned(),
            make: None,
            model: None,
            geometry: Geometry {
                x: 0,
                y: 0,
                width: 1920,
                height: 1080,
            },
            scale: 1.,
            refresh_mhz: Some(60_000),
            primary,
        }
    }

    fn window(id: &str, capturable: bool) -> WindowInfo {
        WindowInfo {
            id: id.to_owned(),
            title: id.to_owned(),
            app_id: None,
            pid: None,
            geometry: None,
            on_monitor: None,
            minimised: false,
            capturable,
        }
    }

    fn listed() -> Entries {
        Entries {
            monitors: vec![monitor("DP-1", false), monitor("HDMI-A-1", true)],
            windows: vec![window("a", true), window("b", false), window("c", true)],
            loaded: true,
            ..Entries::default()
        }
    }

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

    #[test]
    fn monitor_selection_falls_back_to_default_then_primary_then_first() {
        let entries = listed();
        assert_eq!(
            entries.monitor_choice(Some("DP-1"), Some("HDMI-A-1")),
            Some(0)
        );
        assert_eq!(entries.monitor_choice(Some("gone"), Some("DP-1")), Some(0));
        assert_eq!(entries.monitor_choice(None, None), Some(1));
        let no_primary = Entries {
            monitors: vec![monitor("DP-1", false)],
            ..Entries::default()
        };
        assert_eq!(no_primary.monitor_choice(None, Some("gone")), Some(0));
        assert_eq!(Entries::default().monitor_choice(None, None), None);
    }

    #[test]
    fn a_window_no_backend_captures_cannot_stay_selected() {
        let entries = listed();
        assert_eq!(entries.window_choice(Some("c")), Some(2));
        assert_eq!(entries.window_choice(Some("b")), None);
        assert_eq!(entries.window_choice(None), None);
    }

    #[test]
    fn arrows_skip_what_cannot_be_selected() {
        let ok = |i: usize| i != 1;
        assert_eq!(step(Some(0), 3, 1, ok), Some(2));
        assert_eq!(step(Some(2), 3, -1, ok), Some(0));
        assert_eq!(step(Some(2), 3, 1, ok), None);
        assert_eq!(step(None, 3, 1, ok), Some(0));
        assert_eq!(step(None, 3, -1, ok), Some(2));
        assert_eq!(step(Some(0), 4, 2, |_| true), Some(2));
    }

    #[test]
    fn share_needs_a_listing_and_a_selection() {
        let entries = listed();
        assert!(
            Entries::default()
                .share_target(Tab::Monitors, None, None)
                .is_none()
        );
        assert!(matches!(
            entries.share_target(Tab::Monitors, Some(1), None),
            Some(CaptureSource::FullScreen { monitor: Some(id) }) if id == "HDMI-A-1"
        ));
        assert!(entries.share_target(Tab::Windows, None, None).is_none());
        assert!(matches!(
            entries.share_target(Tab::Windows, None, Some(0)),
            Some(CaptureSource::Window {
                identifier: Some(_)
            })
        ));
        assert!(entries.share_target(Tab::Areas, Some(0), Some(0)).is_none());
    }

    #[test]
    fn no_listed_monitor_lets_the_system_pick() {
        let entries = Entries {
            loaded: true,
            ..Entries::default()
        };
        assert!(matches!(
            entries.share_target(Tab::Monitors, None, None),
            Some(CaptureSource::FullScreen { monitor: None })
        ));
    }
}
