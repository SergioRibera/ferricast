//! The receiver service (`ferricast-receiver`): this host as a cast
//! target with no tray and no main window, configured over D-Bus
//! ([`ferricast_dbus::RECEIVER_INTERFACE`]). A sender waiting for
//! Accept shows up as a notification; the only windows are the ones a
//! cast opens.

mod bus;

use std::sync::Arc;

use clap::Parser;
use ferricast::ManagerEvent;
use ferricast::prelude::*;
use freya::{prelude::*, radio::RadioStation};
use tokio::sync::mpsc;

use crate::app::{AppState, ReceiverWindowReq, UiCommand};
use crate::config::{Settings, SettingsStore};
use crate::services::{Services, SharedManager};
use crate::{app, device_name, live, log_file, notify, receiver, recorder, runtime, state, theme};

/// The service's trace log, next to the desktop app's.
const SERVICE_LOG: &str = "ferricast-receiver.log";

/// Receive casts on this host, configured over D-Bus.
#[derive(Debug, Parser)]
#[command(name = "ferricast-receiver", version, about, long_about = None)]
struct Args {}

/// What the window loop needs from the start-up.
struct Service {
    manager: SharedManager,
    settings: Settings,
    settings_store: Option<SettingsStore>,
    windows: mpsc::Receiver<ReceiverWindowReq>,
    events: mpsc::Receiver<ManagerEvent>,
    edits: mpsc::Receiver<bus::SettingsEdit>,
}

/// Runs the receiver service until it is told to stop.
///
/// # Errors
/// Start-up failed, or another receiver service owns the bus name.
pub fn main() -> anyhow::Result<()> {
    // The desktop app's id: both read and write the same settings.
    istmo_core::path::set_app_info(option_env!("ISTMO_APP_BUNDLE_ID"), env!("CARGO_PKG_NAME"));
    Args::parse();
    let tokio = tokio::runtime::Builder::new_multi_thread()
        .enable_all()
        .build()?;
    let (service, bus, istmo) = tokio.block_on(start())?;
    let manager = service.manager.clone();
    {
        // Outside `block_on`, as the desktop window (see `desktop::main`).
        let _tokio = tokio.enter();
        run(service);
    }
    tokio.block_on(async {
        crate::services::flush_saves().await;
        crate::desktop::shutdown_manager(&manager).await;
    });
    drop((bus, istmo));
    Ok(())
}

async fn start() -> anyhow::Result<(Service, zbus::Connection, Arc<istmo_core::Runtime>)> {
    log_file::init_daemon_tracing(SERVICE_LOG);
    tracing::info!("ferricast receiver service starting");

    let istmo = runtime::start()?;
    let settings_store = SettingsStore::open_service(&istmo.runtime)
        .await
        .inspect_err(|err| tracing::warn!("settings store unavailable: {err}; using defaults"))
        .ok();
    let mut settings = match &settings_store {
        Some(store) => store.load_seeded(&istmo.runtime).await,
        None => Settings::default(),
    };
    // A notification is how the service asks whether to accept a cast; it
    // has no window to ask from instead.
    settings.general.notifications = true;
    recorder::apply(&settings.diagnostics);
    live::set_flags(live::Flags::default());
    live::apply_process(&settings);
    device_name::set_advertised(&live::receiver_name(&settings));

    rustls::crypto::ring::default_provider()
        .install_default()
        .map_err(|_| anyhow::anyhow!("a rustls crypto provider was already installed"))?;

    let (windows_tx, windows) = mpsc::channel::<ReceiverWindowReq>(16);
    let mut builder = live::with_decoders(StreamManager::builder());
    if let Some(gpu) = live::gpu_preference(&settings) {
        builder = builder.with_gpu(gpu);
    }
    if settings.receiver.confirm_incoming {
        builder = builder.with_incoming_confirmation(receiver::CONFIRM_WINDOW);
    }
    let (manager, manager_events) = builder
        .set_sink_factory(move |remote, info| {
            ReceiverWindowReq::open_sink(windows_tx.clone(), remote, info)
        })
        .build_with_events();
    let manager: SharedManager = Arc::new(tokio::sync::RwLock::new(manager));

    let (events_tx, events) = mpsc::channel::<ManagerEvent>(256);
    let (edits_tx, edits) = mpsc::channel::<bus::SettingsEdit>(16);
    let bus = bus::start(
        manager.clone(),
        settings.clone(),
        manager_events,
        events_tx,
        edits_tx,
    )
    .await?;
    tracing::info!(
        bus = ferricast_dbus::RECEIVER_BUS_NAME,
        path = ferricast_dbus::RECEIVER_OBJECT_PATH,
        "receiver service published"
    );
    // Only once the name is ours: a second instance stops before it
    // touches the receivers' ports and identities.
    live::configure_receivers(&mut *manager.write().await, &settings).await;

    if settings.general.start_receiver {
        let manager = manager.clone();
        let bus = bus.clone();
        tokio::spawn(async move {
            crate::handover::let_desktop_release(&bus).await;
            match manager.write().await.start_receivers().await {
                Ok(()) => tracing::info!("receivers advertising on the LAN"),
                Err(e) => tracing::error!(%e, "receivers did not start"),
            }
        });
    }

    let service = Service {
        manager,
        settings,
        settings_store,
        windows,
        events,
        edits,
    };
    Ok((service, bus, istmo.runtime))
}

/// The Freya loop, with no window until a cast opens one.
fn run(service: Service) {
    let Service {
        manager,
        settings,
        settings_store,
        windows,
        events,
        mut edits,
    } = service;
    let mut state = AppState {
        theme: settings.general.theme,
        reduced_motion: settings.general.reduced_motion,
        ..AppState::default()
    };
    state.receiver.host = live::receiver_name(&settings);
    state.settings = Some(settings);
    state.main_visible = false;
    state.os_dark = runtime::system_prefers_dark();
    let station = RadioStation::create_global(state);
    let services = Services {
        manager,
        station,
        settings: settings_store,
        library: None,
    };
    let task_services = services.clone();
    let (commands_tx, commands) = mpsc::channel::<UiCommand>(16);

    let config = LaunchConfig::new()
        .with_font(theme::SANS, theme::SANS_BYTES)
        .with_font(theme::MONO, theme::MONO_BYTES)
        .with_default_font(theme::SANS)
        .with_global_context(services)
        .with_global_context(station)
        // The last cast window closing leaves the service running.
        .with_exit_on_close(false)
        .with_task(move |proxy| async move {
            let exit = async {
                stopped().await;
                #[expect(
                    clippy::redundant_closure_for_method_calls,
                    reason = "the method path is not general over the context lifetime"
                )]
                let _ = proxy.post_callback(|ctx| ctx.exit()).await;
            };
            let clicks = notify::follow_clicks(
                proxy.clone(),
                task_services.clone(),
                notify::OnOpen::Nothing,
            );
            let mut theme_station = station;
            let system_theme = runtime::follow_system_theme(move |dark| {
                if theme_station.peek().os_dark != dark {
                    theme_station
                        .write_channel(state::AppChannel::Theme)
                        .os_dark = dark;
                }
            });
            let pump = app::pump_events(events, task_services, commands_tx);
            let listeners = app::run_listeners(None, windows, commands);
            let settings = async {
                while let Some(edit) = edits.recv().await {
                    crate::window::settings::edit_settings(edit);
                }
            };
            tokio::join!(exit, clicks, system_theme, pump, listeners, settings);
        });
    launch(config);
}

/// Resolves on SIGTERM (`systemctl stop`) or Ctrl-C.
async fn stopped() {
    let terminate = async {
        match tokio::signal::unix::signal(tokio::signal::unix::SignalKind::terminate()) {
            Ok(mut terminate) => {
                terminate.recv().await;
            }
            Err(err) => {
                tracing::warn!("SIGTERM not watched: {err}");
                std::future::pending::<()>().await;
            }
        }
    };
    tokio::select! {
        _ = tokio::signal::ctrl_c() => {}
        () = terminate => {}
    }
    tracing::info!("receiver service stopping");
}
