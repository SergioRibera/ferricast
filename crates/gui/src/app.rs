//! The main window, and the listeners that bridge the daemon to Freya.

use std::collections::HashMap;

use freya::prelude::*;
use tokio::sync::mpsc;
use uuid::Uuid;

#[cfg(target_os = "linux")]
use crate::daemon::PickerRequest;
use crate::pairing;
#[cfg(target_os = "linux")]
use crate::picker;
use crate::receiver_window;
pub use crate::state::{AppChannel, AppState, UiCommand};

/// Request to spawn a receiver window for an incoming transmission.
/// Carries the `rx` halves of the per-session video and audio channels:
/// the sink holds the `tx`, the window the `rx`.
pub struct ReceiverWindowReq {
    pub remote: ferricast::RemoteSender,
    pub info: ferricast::MediaInfo,
    pub counters: std::sync::Arc<receiver_window::ReceiverCounters>,
    pub video_rx: receiver_window::VideoReceiver,
    pub audio_rx: mpsc::Receiver<receiver_window::AudioBuf>,
}

impl ReceiverWindowReq {
    /// The sink a receiver session plays into, with its window asked
    /// for on `windows`. Allocating the channels and requesting the
    /// window together keeps the halves on one ownership path: the sink
    /// owns the `tx`, the window the `rx`, with no shared registry.
    pub fn open_sink(
        windows: mpsc::Sender<Self>,
        remote: &ferricast::RemoteSender,
        info: &ferricast::MediaInfo,
    ) -> impl Future<Output = ferricast::Result<Box<dyn ferricast::FrameSink>>> + Send + use<> {
        let label = format!(
            "{}{}",
            remote
                .name
                .clone()
                .unwrap_or_else(|| remote.addr.to_string()),
            if info.video.is_some() {
                " (video)"
            } else {
                " (audio)"
            },
        );
        let counters = std::sync::Arc::new(receiver_window::ReceiverCounters::default());
        // Channel depths absorb the window's start-up (Freya, Skia,
        // rodio and ALSA take several hundred ms before draining).
        // Both sides `try_send`: video keeps a tiny coalescing buffer
        // where the latest frame wins, audio ~5 s of playback, so an
        // overloaded window drops audio instead of wedging the puller.
        let (video_tx, video_rx) = receiver_window::video_channel(4);
        let (audio_tx, audio_rx) = mpsc::channel::<receiver_window::AudioBuf>(256);
        let req = Self {
            remote: remote.clone(),
            info: info.clone(),
            counters: counters.clone(),
            video_rx,
            audio_rx,
        };
        async move {
            if windows.send(req).await.is_err() {
                tracing::warn!(
                    receiver = %label,
                    "sink_factory: window request channel closed — \
                     pipeline will run without a window"
                );
            }
            Ok(Box::new(receiver_window::WindowSink::new(
                label, counters, video_tx, audio_tx,
            )) as Box<dyn ferricast::FrameSink>)
        }
    }
}

/// Apply the manager's events to the shared state, notify about them,
/// and hand the listeners the windows they ask for. Runs for the life
/// of the app.
pub async fn pump_events(
    mut events: mpsc::Receiver<ferricast::ManagerEvent>,
    services: crate::services::Services,
    commands: mpsc::Sender<UiCommand>,
) {
    use ferricast::ManagerEvent;
    let mut station = services.station;
    while let Some(event) = events.recv().await {
        crate::notify::on_event(&event, &station.peek());
        let command = match &event {
            ManagerEvent::PairingRequired {
                device_id,
                challenge,
                respond,
            } => station
                .peek()
                .pairing_prompt(*device_id, challenge, respond),
            ManagerEvent::ReceiverIncoming {
                receiver_id,
                protocol,
                remote,
                ..
            } => {
                tracing::info!(protocol, sender = %remote.addr, "receiver: sender connected");
                Some(UiCommand::ReceiverSession {
                    receiver_id: *receiver_id,
                    remote_id: remote.id,
                })
            }
            ManagerEvent::ReceiverPin { receiver_id, pin } => Some(UiCommand::ReceiverPin {
                receiver_id: *receiver_id,
                pin: pin.clone(),
            }),
            ManagerEvent::ReceiverStopped { receiver_id }
            | ManagerEvent::ReceiverError { receiver_id, .. } => Some(UiCommand::ReceiverEnded {
                receiver_id: *receiver_id,
            }),
            _ => None,
        };
        let channels = station.peek().channels_for(&event);
        if let Some((first, rest)) = channels.split_first() {
            let library_changed = {
                let mut state = station.write_channel(*first);
                state.apply(&event)
            };
            for channel in rest {
                station.write_channel(*channel);
            }
            if library_changed {
                services.persist_library();
            }
        }
        if let Some(command) = command
            && commands.send(command).await.is_err()
        {
            tracing::warn!("window listener gone; dropping UI command");
        }
    }
}

/// The main window. It can close while ferricast keeps running in the
/// tray: everything it shows lives in the global station, and the
/// daemon listeners run in [`run_listeners`], outside any window.
#[derive(PartialEq)]
pub struct FerricastApp;

impl App for FerricastApp {
    fn render(&self) -> impl IntoElement {
        crate::tray::use_main_window();
        crate::recorder::use_crash_notice();

        crate::window::MainWindow
    }
}

/// The main window as it opens, at launch or again from the tray.
#[must_use]
pub fn main_window() -> WindowConfig {
    let services = crate::services::Services::get();
    let station = services.station;
    let canvas = {
        let state = station.peek();
        crate::theme::resolve(state.theme, state.os_dark)
            .palette()
            .bg_canvas
    };
    WindowConfig::new_app(FerricastApp)
        .with_title("ferricast")
        .with_app_id("rs.sergioribera.ferricast")
        .with_size(1280., 800.)
        .with_min_size(600., 480.)
        .with_background(Color::from(canvas))
        .with_root_context(station)
        .with_root_context(services)
        .with_on_close(move |ctx, id| crate::tray::Tray::get().on_main_close(station, ctx, id))
}

/// The daemon's requests that end in a window: source pickers for D-Bus
/// casts, receiver windows, pairing prompts and PINs. Runs for the life
/// of the app, whether the main window is open or not.
/// Close the app once `signal` resolves.
pub async fn exit_on(proxy: &freya::prelude::LaunchHandle, signal: impl Future<Output = ()>) {
    signal.await;
    #[expect(
        clippy::redundant_closure_for_method_calls,
        reason = "the method path is not general over the context lifetime"
    )]
    let _ = proxy.post_callback(|ctx| ctx.exit()).await;
}

pub async fn run_listeners(
    #[cfg(target_os = "linux")] picker_requests: Option<mpsc::Receiver<PickerRequest>>,
    receiver_windows: mpsc::Receiver<ReceiverWindowReq>,
    ui_commands: mpsc::Receiver<UiCommand>,
) {
    let platform = Platform::get();
    #[cfg(target_os = "linux")]
    let pickers = answer_pickers(platform.clone(), picker_requests);
    #[cfg(not(target_os = "linux"))]
    let pickers = std::future::ready(());
    tokio::join!(
        pickers,
        run_window_listener(platform, receiver_windows, ui_commands)
    );
}

/// Answer each D-Bus `StartStream` that needs a source with the user's
/// pick.
#[cfg(target_os = "linux")]
async fn answer_pickers(platform: Platform, rx: Option<mpsc::Receiver<PickerRequest>>) {
    let Some(mut rx) = rx else {
        return;
    };
    while let Some(req) = rx.recv().await {
        tracing::debug!(device_id = ?req.device_id, "daemon picker request");
        let content = crate::services::Services::get()
            .station
            .peek()
            .default_content(req.device_id);
        if content == crate::state::CastContent::AudioOnly {
            picker::expect_audio_only(req.device_id);
            let _ = req.reply.send(Some(picker::Cast::AudioOnly));
            continue;
        }
        let (picked_tx, picked_rx) = tokio::sync::oneshot::channel();
        picker::pick_source(
            platform.clone(),
            picker::Requester::DBus(req.device_id),
            picked_tx,
        );
        let picked = picked_rx.await.ok().flatten();
        let _ = req.reply.send(picked.map(picker::Cast::Screen));
    }
}

/// Opens receiver windows and pairing prompts; closes a receiver's
/// window when its session ends.
async fn run_window_listener(
    platform: Platform,
    mut windows_rx: mpsc::Receiver<ReceiverWindowReq>,
    mut cmd_rx: mpsc::Receiver<UiCommand>,
) {
    let mut windows: HashMap<Uuid, freya::winit::window::WindowId> = HashMap::new();
    let mut sessions: HashMap<Uuid, Uuid> = HashMap::new();
    let mut pins: HashMap<Uuid, freya::winit::window::WindowId> = HashMap::new();
    loop {
        tokio::select! {
            // Window requests first: a session's end must not be
            // handled before its window exists.
            biased;
            req = windows_rx.recv() => {
                let Some(req) = req else { break };
                tracing::info!(
                    sender = %req.remote.addr,
                    audio = req.info.audio.is_some(),
                    video = req.info.video.is_some(),
                    "opening receiver window"
                );
                let remote_id = req.remote.id;
                let view = receiver_window::LiveView::new(
                    req.remote,
                    req.info,
                    req.counters,
                    req.video_rx,
                    req.audio_rx,
                );
                // On the reception screen when it is open and free, else in
                // a window of its own.
                let station = crate::services::Services::get().station;
                if let Some(view) = crate::receiver::cast_on_screen(&station, view) {
                    let wid = receiver_window::open_receiver_window(platform.clone(), view).await;
                    if let Some(old) = windows.insert(remote_id, wid) {
                        platform.close_window(old);
                    }
                }
            }
            cmd = cmd_rx.recv() => match cmd {
                None => break,
                Some(UiCommand::PairingPrompt { device_name, secret, respond }) => {
                    pairing::open_pairing_dialog(platform.clone(), device_name, secret, respond);
                }
                Some(UiCommand::ReceiverSession { receiver_id, remote_id }) => {
                    sessions.insert(receiver_id, remote_id);
                    crate::receiver::on_session(&crate::services::Services::get().station, receiver_id);
                }
                Some(UiCommand::ReceiverPin { receiver_id, pin }) => {
                    if let Some(old) = pins.remove(&receiver_id) {
                        platform.close_window(old);
                    }
                    // An open reception screen shows the PIN itself (state.rs).
                    let on_screen = crate::services::Services::get().station.peek().receiver.screen.is_some();
                    if let Some(pin) = pin.filter(|_| !on_screen) {
                        let wid = pairing::open_pin_window(&platform, pin).await;
                        pins.insert(receiver_id, wid);
                    }
                }
                Some(UiCommand::ReceiverEnded { receiver_id }) => {
                    if let Some(wid) = pins.remove(&receiver_id) {
                        platform.close_window(wid);
                    }
                    if let Some(remote_id) = sessions.remove(&receiver_id) {
                        if let Some(wid) = windows.remove(&remote_id) {
                            platform.close_window(wid);
                        }
                        crate::receiver::cast_ended(&crate::services::Services::get().station, remote_id);
                    }
                }
            },
        }
    }
}
