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
        .with_min_size(960., 600.)
        .with_background(Color::from(canvas))
        .with_root_context(station)
        .with_root_context(services)
        .with_on_close(move |ctx, id| crate::tray::Tray::get().on_main_close(station, ctx, id))
}

/// The daemon's requests that end in a window: source pickers for D-Bus
/// casts, receiver windows, pairing prompts and PINs. Runs for the life
/// of the app, whether the main window is open or not.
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
