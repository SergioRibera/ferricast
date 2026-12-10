// A GUI program on Windows: started from Explorer or the Start menu it
// opens no console window. `attach_parent_console` gives the command-line
// modes their output back.
#![cfg_attr(windows, windows_subsystem = "windows")]

use std::cell::RefCell;
use std::rc::Rc;
use std::sync::Arc;

use clap::Parser;
use ferricast::ManagerEvent;
use ferricast::prelude::*;
use freya::{prelude::*, radio::RadioStation};
use tokio::sync::mpsc;
use tracing_subscriber::{EnvFilter, Layer, layer::SubscriberExt, util::SubscriberInitExt};

use crate::app::ReceiverWindowReq;
#[cfg(target_os = "linux")]
use crate::daemon::PickerRequest;

mod app;
mod cli;
#[cfg(feature = "istmo")]
mod codec_plugin;
#[cfg(target_os = "linux")]
mod client;
#[cfg(target_os = "linux")]
mod daemon;
mod local;
mod log_file;
mod notify;
mod pairing;
mod picker;
mod receiver_window;
mod recorder;
mod autostart;
mod config;
mod device_name;
mod runtime;
mod theme;
mod library;
mod services;
#[cfg(test)]
mod snapshots;
mod state;
mod receiver;
mod tray;
mod window;
mod system_sources;
mod ui;
mod updates;

use crate::app::{AppState, FerricastApp, UiCommand};
use crate::services::{Services, SharedManager};
use crate::cli::{Cli, Command};

/// Connects the standard streams to the console of the shell that started
/// the process, so `--help`, `discover`, `cast` and `--list-gpus` print
/// there. A GUI-subsystem program gets none by default.
#[cfg(windows)]
fn attach_parent_console() {
    use windows_sys::Win32::System::Console::{ATTACH_PARENT_PROCESS, AttachConsole};
    // SAFETY: the call takes no pointer. It fails, and changes nothing,
    // when the parent has no console (Explorer, a shortcut) or the streams
    // are already redirected to a console of this process.
    unsafe {
        AttachConsole(ATTACH_PARENT_PROCESS);
    }
}

fn main() -> anyhow::Result<()> {
    #[cfg(windows)]
    attach_parent_console();
    let runtime = tokio::runtime::Builder::new_multi_thread()
        .enable_all()
        .build()?;
    let Some(mut daemon) = runtime.block_on(start())? else {
        return Ok(());
    };
    {
        // The window's event loop must run outside `block_on`. Inside
        // it, every tokio resource polled on this thread draws from the
        // one cooperative budget of the `block_on` future, which is
        // never refilled while the loop runs: once spent, each poll
        // returns `Pending` and wakes itself again, and the event pump
        // floods the loop with wake-ups (exponentially, as `join!`
        // wakes on both branches) until memory runs out.
        let _runtime = runtime.enter();
        run_window(&mut daemon);
    }
    runtime.block_on(shutdown_manager(&daemon.manager));
    Ok(())
}

/// What the window needs from the start-up, which runs on the runtime.
struct Daemon {
    manager: SharedManager,
    /// Taken by the window when it starts.
    ui_rx: Option<mpsc::Receiver<ManagerEvent>>,
    #[cfg(target_os = "linux")]
    picker_rx: Option<mpsc::Receiver<PickerRequest>>,
    receiver_window_rx: Option<mpsc::Receiver<ReceiverWindowReq>>,
    hidden: bool,
    /// Open the receiver screen once the window is up.
    receive: bool,
    /// Name this machine advertises as a receiver.
    receiver_name: String,
    /// Persisted preferences, read before the window opens so the first
    /// paint already uses the user's theme.
    settings: config::Settings,
    settings_store: Option<config::SettingsStore>,
    library: library::Library,
    library_store: Option<library::LibraryStore>,
    /// Owns the bus name for as long as the window runs.
    #[cfg(target_os = "linux")]
    _bus: zbus::Connection,
    /// istmo runtime, kept alive for the lifetime of the GUI. Settings
    /// + autostart surfaces reach it with `crate::runtime::current()`.
    _istmo: std::sync::Arc<istmo_core::Runtime>,
}

/// Sets up the manager, the D-Bus service, discovery and receivers, or
/// runs a client subcommand (returning `None`).
#[expect(
    clippy::too_many_lines,
    reason = "the daemon start-up sequence reads top to bottom"
)]
async fn start() -> anyhow::Result<Option<Daemon>> {
    let mut args = Cli::parse();

    if args.list_gpus {
        cli::print_gpus();
        return Ok(None);
    }

    if args.background && args.command.is_some() {
        // The two modes serve opposite roles — `--background` runs
        // the daemon side that owns the bus name; a subcommand is a
        // client that talks to a daemon that's already up. Trying
        // to combine them would either race the well-known name or
        // pointlessly stand up a second daemon. Bail with a hint
        // pointing at the workflow we actually expect.
        return Err(anyhow::anyhow!(
            "--background and subcommands are mutually exclusive: \
             `--background` starts the headless daemon (and owns the \
             D-Bus name), while subcommands like `list` / `stream` / \
             `monitors` are clients of an already-running daemon. \
             Start the daemon in one terminal with `ferricast-gui \
             --background`, then run the subcommand in another."
        ));
    }

    // Client subcommands don't need the heavy init that the daemon
    // does (no tls, no rustls provider, no stream-manager build) —
    // they're a thin proxy to the bus, so we short-circuit early.
    if let Some(cmd) = args.command.take() {
        init_tracing_for_client();
        let sender = local::SenderOptions {
            port_range: args.port_range()?,
            gpu: args.gpu.clone(),
        };
        return run_client(cmd, sender).await.map(|()| None);
    }

    init_tracing_for_daemon();
    tracing::info!("Ferricast starting");

    // Toasts need the app registered (AUMID, icon, the activator a click
    // starts) before the runtime: a click may be what launched ferricast.
    #[cfg(windows)]
    if let Err(err) = istmo_notifications::DesktopNotifications::install(
        &istmo_notifications::windows_app!(),
    ) {
        tracing::warn!("notifications unavailable: {err}");
    }

    // Bring up the istmo runtime first so the autostart publisher can
    // read the login state and the data-store plugin is available to
    // every code path below (Settings surfaces, device-name resolver).
    let istmo = runtime::start()?;
    if istmo.at_login {
        tracing::info!("launched at login → opening to the tray");
    }

    // Load persisted preferences next so the window-open decision sees
    // the user's "Start minimised" choice alongside the autostart hints.
    let settings_store = config::SettingsStore::open(&istmo.runtime)
        .await
        .inspect_err(|err| tracing::warn!("settings store unavailable: {err}; using defaults"))
        .ok();
    let persisted = match &settings_store {
        Some(store) => store.load().await,
        None => config::Settings::default(),
    };
    // Before anything else runs, so a crash from here on is recorded.
    recorder::apply(&persisted.diagnostics);
    #[cfg(feature = "istmo")]
    codec_plugin::install(&istmo.runtime, persisted.codecs.publish_plugin);
    let library_store = library::LibraryStore::open(&istmo.runtime)
        .await
        .inspect_err(|err| tracing::warn!("library store unavailable: {err}"))
        .ok();
    let library = match &library_store {
        Some(store) => store.load().await,
        None => library::Library::default(),
    };

    // `--autostart` is the hint-of-last-resort when the OS has no
    // login signal; the persisted `start_minimized` is the user's
    // explicit preference — either source hides the window.
    if args.autostart || istmo.at_login || persisted.general.start_minimized {
        args.background = true;
    }
    // When the user left the CLI default in place, fall back to the
    // persisted override (or the istmo-backed default). An explicit
    // `--receiver-name X` always wins over the file.
    if args.receiver_name == cli::DEFAULT_RECEIVER_NAME {
        let effective = device_name::effective(&persisted.receiver.display_name);
        if effective != args.receiver_name {
            tracing::debug!(name = %effective, "applying persisted receiver name");
            args.receiver_name = effective;
        }
    }
    // Persisted GPU preference applies only when neither `--gpu` nor
    // `FERRICAST_GPU` is set (clap already folds the env var into
    // `args.gpu`). The grammar matches the CLI, so a straight parse.
    if args.gpu.is_none()
        && let Some(raw) = persisted.gpu.preference.as_deref()
    {
        let trimmed = raw.trim();
        if !trimmed.is_empty() {
            match trimmed.parse::<ferricast::GpuPreference>() {
                Ok(pref) => {
                    tracing::debug!(gpu = %pref, "applying persisted GPU preference");
                    args.gpu = Some(pref);
                }
                Err(err) => {
                    tracing::warn!(
                        value = %trimmed,
                        "ignoring persisted GPU preference: {err}"
                    );
                }
            }
        }
    }

    rustls::crypto::ring::default_provider()
        .install_default()
        .expect("Failed to install rustls CryptoProvider");

    // Receiver-window channel: pump → App. App opens windows when
    // requests come in. Capacity 16 because casts come in bursts on
    // a busy LAN but don't realistically queue.
    let (receiver_window_tx, receiver_window_rx) = mpsc::channel::<ReceiverWindowReq>(16);
    let receiver_window_tx_factory = receiver_window_tx.clone();

    // SAFETY: nothing has been spawned yet that reads the environment:
    // the tokio workers are idle and no codec, receiver or discovery
    // task exists before the manager below is built.
    unsafe { config::apply_environment(&persisted) };
    let enabled = &persisted.protocols;

    // Settings · Receiver advertise toggles pick which receivers exist.
    device_name::set_advertised(&args.receiver_name);
    let advertise = persisted.receiver.clone();
    let manager_builder = StreamManager::builder();
    #[cfg(feature = "chromecast")]
    let manager_builder = if enabled.chromecast {
        let manager_builder = manager_builder.with_chromecast();
        if advertise.advertise_chromecast {
            manager_builder.with_chromecast_receiver()
        } else {
            manager_builder
        }
    } else {
        manager_builder
    };
    #[cfg(feature = "airplay")]
    let manager_builder = if enabled.airplay {
        manager_builder.with_airplay()
    } else {
        manager_builder
    };
    let manager_builder = if enabled.miracast {
        let manager_builder = manager_builder.with_miracast();
        if advertise.advertise_miracast {
            let miracast_sink = ferricast::miracast::MiracastReceiver::new(
                args.receiver_name.clone(),
                uuid::Uuid::new_v4().to_string(),
            );
            #[cfg(target_os = "linux")]
            let miracast_sink =
                if args.miracast_release_wifi || persisted.protocols.miracast_release_wifi {
                    miracast_sink.with_station_link(ferricast::miracast::StationLink::Release)
                } else {
                    miracast_sink
                };
            let miracast_sink = match args.port_range()? {
                Some((min, max)) => miracast_sink.with_media_ports(min, max),
                None => miracast_sink,
            };
            manager_builder.with_miracast_receiver(miracast_sink)
        } else {
            manager_builder
        }
    } else {
        manager_builder
    };
    #[cfg(feature = "airplay")]
    let manager_builder = if args.no_airplay_receiver
        || !enabled.airplay
        || !advertise.advertise_airplay
    {
        manager_builder
    } else {
        let receiver =
            ferricast::airplay::AirPlayReceiver::new(ferricast::airplay::AirPlayReceiverConfig {
                name: args.receiver_name.clone(),
                require_pin: args.airplay_pin || persisted.receiver.airplay_pin,
                video: !args.no_airplay_video && persisted.receiver.advertise_video,
                ..Default::default()
            })
            .await;
        manager_builder.with_airplay_receiver(receiver)
    };
    let manager_builder = manager_builder.with_h264_decoder();
    #[cfg(feature = "aac")]
    let manager_builder = manager_builder.with_aac_decoder();
    #[cfg(feature = "hevc-decode")]
    let manager_builder =
        manager_builder.register_video_decoder::<ferricast::decoder::H265Decoder>();
    #[cfg(feature = "vp8-decode")]
    let manager_builder =
        manager_builder.register_video_decoder::<ferricast::decoder::Vp8Decoder>();
    #[cfg(feature = "vp9-decode")]
    let manager_builder =
        manager_builder.register_video_decoder::<ferricast::decoder::Vp9Decoder>();
    #[cfg(feature = "av1-decode")]
    let manager_builder =
        manager_builder.register_video_decoder::<ferricast::decoder::Av1Decoder>();
    #[cfg(feature = "opus-decode")]
    let manager_builder =
        manager_builder.register_audio_decoder::<ferricast::decoder::OpusDecoder>();
    // Audio files the demuxer decodes itself (MP3, FLAC, Vorbis, WAV)
    // arrive as 16-bit PCM.
    let manager_builder =
        manager_builder.register_audio_decoder::<ferricast::decoder::PcmDecoder>();
    let mut manager_builder = manager_builder;

    if let Some((min, max)) = args.port_range()? {
        manager_builder = manager_builder.with_port_range(min, max);
        tracing::info!(port_min = min, port_max = max, "protocol port range set");
    }
    if let Some(gpu) = args.gpu.clone() {
        tracing::info!(%gpu, "GPU preference set");
        manager_builder = manager_builder.with_gpu(gpu);
    }
    // A sender waits for the user's Accept only when someone is there to
    // answer; `--background` keeps accepting every sender.
    if !args.background && persisted.receiver.confirm_incoming {
        manager_builder = manager_builder.with_incoming_confirmation(receiver::CONFIRM_WINDOW);
    }
    let receive = args.receive || persisted.general.start_receiver;

    let (manager, manager_events) = manager_builder
        // Sink factory: per-session, allocate video+audio channels
        // and immediately request a window via
        // `receiver_window_tx`. Returns a `WindowSink` that the
        // pipeline pumps into. Pairing the channel allocation with
        // the window open here (instead of via ReceiverStarted
        // event) keeps the rx halves on a single ownership path —
        // sink owns tx, window owns rx, no shared registry.
        .set_sink_factory(move |remote, info| {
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
            let counters = Arc::new(receiver_window::ReceiverCounters::default());
            // Channel depths sized to absorb window-startup latency
            // (Freya + Skia + rodio + alsa init takes several
            // hundred ms before the drain tasks start consuming).
            // Video is `try_send` on the sink side — capacity 4 is
            // just a tiny coalescing buffer, the latest frame wins.
            // Audio used to be `send().await` with capacity 64; that
            // path could backpressure the puller into stalling and
            // losing segments to ring eviction. We now `try_send`
            // audio too (with a generous 256-slot buffer ≈ 5 s of
            // playback), trading occasional audio dropouts under
            // sustained overload for a pipeline that never wedges.
            let (video_tx, video_rx) = receiver_window::video_channel(4);
            let (audio_tx, audio_rx) = mpsc::channel::<receiver_window::AudioBuf>(256);
            let req = ReceiverWindowReq {
                remote: remote.clone(),
                info: info.clone(),
                counters: counters.clone(),
                video_rx,
                audio_rx,
            };
            let tx = receiver_window_tx_factory.clone();
            async move {
                if tx.send(req).await.is_err() {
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
        })
        .build_with_events();
    let manager: SharedManager = Arc::new(tokio::sync::RwLock::new(manager));

    // Source enumerator: the screen-capture plugin's listing, or the stub
    // where nothing lists sources without a dialog (GNOME). The picker
    // and the D-Bus service list from it; the trait hides the backend.
    let enumerator = ferricast::capture::auto_enumerator();
    tracing::info!(
        backend = enumerator.backend_name(),
        capabilities = ?enumerator.capabilities(),
        "source enumerator selected"
    );
    local::install_sources(enumerator.clone());

    // The window sees the manager's events through `ui_rx`: forwarded
    // by the D-Bus service on Linux, so the window and the bus see the
    // same stream in the same order, and straight from the manager
    // elsewhere.
    let (ui_tx, ui_rx) = mpsc::channel::<ManagerEvent>(256);

    // The D-Bus service runs on Linux only; there is no session bus
    // elsewhere.
    #[cfg(target_os = "linux")]
    let (picker_rx, bus) = {
        // Picker delegation channel: the service's `StartStream` handler
        // pushes a request here when the D-Bus caller didn't pick a
        // concrete source, and the Freya app drains it to open the
        // picker window. Capacity 4 because requests are user-driven —
        // bursts higher than that mean a buggy client.
        let (picker_tx, picker_rx) = mpsc::channel::<PickerRequest>(4);
        let bus = daemon::start(
            manager.clone(),
            enumerator,
            manager_events,
            Some(ui_tx),
            Some(picker_tx),
        )
        .await
        .map_err(|e| anyhow::anyhow!("failed to publish D-Bus service: {e}"))?;
        tracing::info!(
            bus = ferricast_dbus::BUS_NAME,
            path = ferricast_dbus::OBJECT_PATH,
            "D-Bus service published"
        );
        (picker_rx, bus)
    };
    #[cfg(not(target_os = "linux"))]
    local::forward_events(manager_events, ui_tx);

    // Start discovery (both modes need it).
    {
        let sm = manager.clone();
        tokio::spawn(async move {
            if let Err(e) = sm.read().await.start_discovery().await {
                tracing::error!(%e, "Failed to start discovery");
            } else {
                tracing::info!("Discovery started for all protocols");
            }
        });
    }
    window::restore_manual_devices(&manager, library.manual.clone());

    // Start receivers (Chromecast advertise + accept). Idempotent;
    // running on its own task so a slow mDNS bind doesn't block the
    // window from coming up. Settings · General can leave them off.
    if persisted.general.start_receiver {
        let sm = manager.clone();
        tokio::spawn(async move {
            if let Err(e) = sm.write().await.start_receivers().await {
                tracing::error!(%e, "Failed to start receivers");
            } else {
                tracing::info!("Receivers advertising on the LAN");
            }
        });
    }

    // Both modes mount the Freya runtime so the picker window can
    // be opened on demand from the D-Bus path (Linux). `--background`
    // just hides the main window — the user only sees Ferricast UI
    // when the picker pops, which is what they want for headless
    // workflows that drive the daemon over the bus.
    if args.background {
        tracing::info!(
            "running with hidden main window — Freya alive to host the picker; \
             Ctrl-C to exit"
        );
    }
    Ok(Some(Daemon {
        manager,
        ui_rx: Some(ui_rx),
        #[cfg(target_os = "linux")]
        picker_rx: Some(picker_rx),
        receiver_window_rx: Some(receiver_window_rx),
        hidden: args.background,
        receive,
        receiver_name: args.receiver_name.clone(),
        settings: persisted,
        settings_store,
        library,
        library_store,
        #[cfg(target_os = "linux")]
        _bus: bus,
        _istmo: istmo.runtime.clone(),
    }))
}

/// Stop streams (receivers get a STOP, nothing keeps showing our
/// splash), receivers and discovery (mDNS goodbye) before exiting.
async fn shutdown_manager(manager: &SharedManager) {
    const WRITE_LOCK_GRACE: std::time::Duration = std::time::Duration::from_secs(5);
    tracing::info!("shutting down streams, receivers and discovery");
    // Cancels in-flight starts too, which releases their read locks.
    manager.read().await.stop_all_streams().await;
    if let Ok(mut m) = tokio::time::timeout(WRITE_LOCK_GRACE, manager.write()).await {
        if let Err(e) = m.shutdown().await {
            tracing::warn!(%e, "manager shutdown");
        }
    } else {
        tracing::warn!("manager still busy; stopping discovery only");
        if let Err(e) = manager.read().await.stop_discovery().await {
            tracing::warn!(%e, "stop discovery");
        }
    }
}

#[expect(
    clippy::too_many_lines,
    reason = "window bring-up wires the state, the window config, the event pump and the Ctrl-C handler; split would just move the pieces"
)]
fn run_window(daemon: &mut Daemon) {
    let Some(mut ui_rx) = daemon.ui_rx.take() else {
        return;
    };
    let mut state = AppState {
        theme: daemon.settings.general.theme,
        reduced_motion: daemon.settings.general.reduced_motion,
        settings: Some(daemon.settings.clone()),
        library: std::mem::take(&mut daemon.library),
        ..AppState::default()
    };
    state.network.interfaces = system_sources::listening_interfaces();
    state.network.discovery_since = Some(std::time::Instant::now());
    state.receiver.code = pairing::idle_code();
    state.receiver.host = std::mem::take(&mut daemon.receiver_name);
    state.main_visible = !daemon.hidden;
    let receive = daemon.receive;
    let theme_mode = state.theme;
    let station = RadioStation::create_global(state);
    let mut pump_station = station;
    let services = Services {
        manager: daemon.manager.clone(),
        station,
        settings: daemon.settings_store.clone(),
        library: daemon.library_store.clone(),
    };
    let pump_services = services.clone();
    // Pump → window listener: pairing prompts and receiver lifecycle.
    let (ui_cmd_tx, ui_cmd_rx) = mpsc::channel::<UiCommand>(16);

    let canvas = theme::resolve(theme_mode, false).palette().bg_canvas;
    let tray = tray::Tray::default();
    let close_tray = tray.clone();
    let mut window_config = WindowConfig::new_app(FerricastApp {
        #[cfg(target_os = "linux")]
        picker_requests: Rc::new(RefCell::new(daemon.picker_rx.take())),
        receiver_windows: Rc::new(RefCell::new(daemon.receiver_window_rx.take())),
        ui_commands: Rc::new(RefCell::new(Some(ui_cmd_rx))),
    })
    .with_title("ferricast")
    .with_app_id("rs.sergioribera.ferricast")
    .with_size(1280., 800.)
    .with_min_size(960., 600.)
    .with_background(freya::prelude::Color::from(canvas))
    .with_root_context(station)
    .with_root_context(services.clone())
    .with_on_close(move |ctx, id| close_tray.on_main_close(station, ctx, id));
    if daemon.hidden {
        // `--background`: the main window exists but never shows; the
        // tray, the picker and receiver windows are separate top-levels.
        window_config = window_config.with_window_attributes(|attrs, _| attrs.with_visible(false));
    }

    let launch_config = tray.install(
        LaunchConfig::new()
            .with_font(theme::SANS, theme::SANS_BYTES)
            .with_font(theme::MONO, theme::MONO_BYTES)
            .with_default_font(theme::SANS)
            .with_global_context(services)
            .with_global_context(station)
            .with_task(move |proxy| async move {
                if receive {
                    let mut station = station;
                    let _ = proxy
                        .post_callback(move |ctx| {
                            let window = ctx.launch_window(receiver::screen_config(station));
                            station.write_channel(state::AppChannel::Receiver).receiver.screen =
                                Some(window);
                        })
                        .await;
                }
                // Drain manager events into the state, and exit cleanly
                // on Ctrl-C so `--background` can still be stopped from
                // the launching terminal.
                let ctrl_c = async {
                    let _ = tokio::signal::ctrl_c().await;
                    tracing::info!("Ctrl-C received, exiting");
                    #[expect(
                        clippy::redundant_closure_for_method_calls,
                        reason = "the method path is not general over the context lifetime"
                    )]
                    let _ = proxy.post_callback(|ctx| ctx.exit()).await;
                };
                let clicks = notify::follow_clicks(proxy.clone(), pump_services.clone());
                let pump = async {
                    while let Some(event) = ui_rx.recv().await {
                        notify::on_event(&event, &pump_station.peek());
                        let command = match &event {
                            ManagerEvent::PairingRequired {
                                device_id,
                                challenge,
                                respond,
                            } => pump_station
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
                            ManagerEvent::ReceiverPin { receiver_id, pin } => {
                                Some(UiCommand::ReceiverPin {
                                    receiver_id: *receiver_id,
                                    pin: pin.clone(),
                                })
                            }
                            ManagerEvent::ReceiverStopped { receiver_id }
                            | ManagerEvent::ReceiverError { receiver_id, .. } => {
                                Some(UiCommand::ReceiverEnded {
                                    receiver_id: *receiver_id,
                                })
                            }
                            _ => None,
                        };
                        let channels = pump_station.peek().channels_for(&event);
                        if let Some((first, rest)) = channels.split_first() {
                            let library_changed = {
                                let mut state = pump_station.write_channel(*first);
                                state.apply(&event)
                            };
                            for channel in rest {
                                pump_station.write_channel(*channel);
                            }
                            if library_changed {
                                pump_services.persist_library();
                            }
                        }
                        if let Some(command) = command
                            && ui_cmd_tx.send(command).await.is_err()
                        {
                            tracing::warn!("window listener gone; dropping UI command");
                        }
                    }
                };
                tokio::join!(ctrl_c, pump, clicks);
            })
            .with_window(window_config),
    );
    launch(launch_config);
}

async fn run_client(cmd: Command, sender: local::SenderOptions) -> anyhow::Result<()> {
    match cmd {
        Command::Discover { seconds } => local::discover(&sender, seconds).await,
        Command::Cast {
            device,
            monitor,
            audio,
            seconds,
            discover_seconds,
        } => {
            local::cast(
                &sender,
                local::CastRequest {
                    device,
                    monitor,
                    audio,
                    seconds,
                    discover_seconds,
                },
            )
            .await
        }
        #[cfg(target_os = "linux")]
        Command::List { watch } => client::list(watch).await,
        #[cfg(target_os = "linux")]
        Command::Stream { device, source } => client::stream(device, source).await,
        #[cfg(target_os = "linux")]
        Command::Stop { device } => client::stop(device).await,
        #[cfg(target_os = "linux")]
        Command::Monitors { watch } => client::monitors(watch).await,
        #[cfg(target_os = "linux")]
        Command::Windows { watch } => client::windows(watch).await,
        #[cfg(target_os = "linux")]
        Command::Thumb {
            kind,
            id,
            max_width,
            max_height,
            output,
        } => client::thumb(kind, id, max_width, max_height, output).await,
        #[cfg(target_os = "linux")]
        Command::Introspect => {
            client::introspect();
            Ok(())
        }
    }
}

fn init_tracing_for_daemon() {
    // Shared filter: `RUST_LOG` drives BOTH console and file layers.
    // Without `RUST_LOG` we fall back to a quiet default suitable for
    // interactive use.
    let default_filter = "warn,freya=off,freya_core=off,freya_winit=off,\
                          ragnarok=off,ferricast=info,ferricast_chromecast=info,\
                          ferricast_encoder=info,ferricast_gui=info,\
                          ferricast_hls=info,ferricast_muxer=info,\
                          ferricast_capture=info,ferricast_airplay=info,\
                          ferricast_decoder=info,ferricast_demuxer=info";
    let make_filter =
        || EnvFilter::try_from_default_env().unwrap_or_else(|_| EnvFilter::new(default_filter));

    let console_layer = tracing_subscriber::fmt::layer()
        .with_writer(std::io::stderr)
        .with_filter(make_filter());

    // File path resolution:
    //   * `FERRICAST_TRACE_LOG=` (empty)     → disable file output
    //   * `FERRICAST_TRACE_LOG=/path/file`  → explicit path
    //   * otherwise                          → OS cache dir
    //       Linux:   $XDG_CACHE_HOME or $HOME/.cache,  + /ferricast/ferricast.log
    //       macOS:   $HOME/Library/Caches/ferricast/ferricast.log
    //       Windows: alongside the running executable
    let file_path: Option<std::path::PathBuf> = match std::env::var("FERRICAST_TRACE_LOG") {
        Ok(p) if p.is_empty() => None,
        Ok(p) => Some(std::path::PathBuf::from(p)),
        Err(_) => default_trace_log_path(),
    };

    let file_layer = file_path.as_ref().and_then(|path| {
        let parent = path.parent().unwrap_or_else(|| std::path::Path::new("."));
        if let Err(e) = std::fs::create_dir_all(parent) {
            eprintln!(
                "ferricast: cannot create trace log dir {}: {e}",
                parent.display()
            );
            return None;
        }
        let appender = match log_file::RotatingFile::open(path, log_file::MAX_LOG_BYTES) {
            Ok(file) => file,
            Err(e) => {
                eprintln!("ferricast: cannot open trace log {}: {e}", path.display());
                return None;
            }
        };
        log_file::set_active(path);
        let (writer, guard) = tracing_appender::non_blocking(appender);
        // Leak the guard so the worker thread lives for the whole
        // process; otherwise it drops at function exit and flushes
        // stop firing.
        Box::leak(Box::new(guard));
        Some(
            tracing_subscriber::fmt::layer()
                .with_writer(writer)
                .with_ansi(false)
                .with_target(true)
                .with_thread_ids(true)
                .with_filter(make_filter()),
        )
    });

    // The in-app recorder keeps its own copy, by its own filter, while
    // Settings · About › Diagnostics has it on.
    let registry = tracing_subscriber::registry()
        .with(console_layer)
        .with(sismo::SismoLayer);
    if let Some(file) = file_layer {
        registry.with(file).init();
    } else {
        registry.init();
    }

    if let Some(p) = file_path {
        tracing::info!(trace_log = %p.display(), "trace log file enabled");
    }
}

/// Default trace-log path per platform. `None` only on platforms
/// where we couldn't resolve a sensible location.
fn default_trace_log_path() -> Option<std::path::PathBuf> {
    let dir = if cfg!(windows) {
        // Windows: same dir as the running .exe so the log is next to
        // the binary the user launched.
        std::env::current_exe()
            .ok()
            .and_then(|p| p.parent().map(std::path::Path::to_path_buf))?
    } else if cfg!(target_os = "macos") {
        let home = std::env::var_os("HOME")?;
        std::path::PathBuf::from(home).join("Library/Caches/ferricast")
    } else {
        // Linux / BSD / other Unix → XDG cache.
        std::env::var_os("XDG_CACHE_HOME")
            .map(std::path::PathBuf::from)
            .or_else(|| {
                std::env::var_os("HOME").map(|h| std::path::PathBuf::from(h).join(".cache"))
            })?
            .join("ferricast")
    };
    Some(dir.join("ferricast.log"))
}

fn init_tracing_for_client() {
    // Quieter default — a CLI client shouldn't paint the terminal
    // green by default. Users can still bump it with RUST_LOG.
    tracing_subscriber::fmt()
        .with_env_filter(
            EnvFilter::try_from_default_env().unwrap_or_else(|_| EnvFilter::new("error")),
        )
        .init();
}
