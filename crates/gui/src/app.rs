//! The main window app: listeners that bridge the daemon to Freya, and
//! the window shell.

use std::cell::RefCell;
use std::collections::HashMap;
use std::rc::Rc;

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

/// One-shot receivers the first render takes. `App::render` only sees
/// `&self` and a receiver is not `Clone`.
type Once<T> = Rc<RefCell<Option<T>>>;

pub struct FerricastApp {
    #[cfg(target_os = "linux")]
    pub picker_requests: Once<mpsc::Receiver<PickerRequest>>,
    pub receiver_windows: Once<mpsc::Receiver<ReceiverWindowReq>>,
    pub ui_commands: Once<mpsc::Receiver<UiCommand>>,
}

impl App for FerricastApp {
    fn render(&self) -> impl IntoElement {
        let platform = Platform::get();

        // Answer each D-Bus `StartStream` that needs a source with the
        // user's pick.
        #[cfg(target_os = "linux")]
        {
            let picker_req_rx = self.picker_requests.clone();
            let platform = platform.clone();
            use_hook(move || {
                if let Some(mut rx) = picker_req_rx.borrow_mut().take() {
                    spawn(async move {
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
                    });
                }
            });
        }

        let receiver_req_rx = self.receiver_windows.clone();
        let ui_cmd_rx = self.ui_commands.clone();
        use_hook(move || {
            let windows_rx = receiver_req_rx.borrow_mut().take();
            let cmd_rx = ui_cmd_rx.borrow_mut().take();
            if let (Some(windows_rx), Some(cmd_rx)) = (windows_rx, cmd_rx) {
                spawn(run_window_listener(platform, windows_rx, cmd_rx));
            }
        });

        use_hook(|| {
            spawn(crate::gallery::run(
                crate::services::Services::get().station,
            ));
        });
        crate::tray::use_tray();
        crate::updates::use_automatic_check();
        crate::recorder::use_crash_notice();

        crate::window::MainWindow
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
