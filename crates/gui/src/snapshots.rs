//! Headless renders of the main window in each of its states, written to
//! `target/snapshots/*.png` for visual checks. Not part of the normal
//! test run: `cargo test -p ferricast-gui snapshots -- --ignored`.

use std::collections::HashMap;
use std::path::PathBuf;
use std::sync::Arc;
use std::time::{Duration, Instant};

use ferricast::prelude::*;
use freya::prelude::*;
use freya::radio::RadioStation;
use freya_testing::prelude::*;
use uuid::Uuid;

use crate::config::Settings;
use crate::library::{
    DeviceKey, Library, ManualDevice, ManualProtocol, Quality, SessionRecord, now_secs,
};
use crate::services::Services;
use crate::state::{
    AppChannel, AppState, CastContent, DevicesTab, Page, SettingsTab, StreamInfo, StreamStatus,
};
use crate::theme::{MONO, MONO_BYTES, SANS, SANS_BYTES, ThemeMode};

/// Content area of the 1280×800 window under a native title bar.
const WIDTH: f32 = 1280.;
const HEIGHT: f32 = 759.;

fn device(name: &str, protocol: &'static str, last: u8) -> Device {
    Device {
        id: Uuid::new_v4(),
        name: name.to_owned(),
        protocol,
        protocol_icon: bytes::Bytes::new(),
        addresses: std::net::SocketAddr::from(([10, 0, 0, last], 8009)).into(),
        model: None,
        capabilities: DeviceCapabilities::default(),
        metadata: HashMap::new(),
    }
}

fn nearby() -> Vec<Device> {
    vec![
        device("Living-room Chromecast", "chromecast", 10),
        device("Sala Samsung TV", "miracast", 11),
        device("Apple TV · Bedroom", "airplay", 12),
        device("Kitchen HomePod mini", "airplay", 13),
        device("Office projector", "chromecast", 14),
    ]
}

fn sessions() -> Vec<SessionRecord> {
    let now = now_secs();
    let row =
        |ago: u64, device: &str, protocol: &str, codec: &str, secs: u64, quality| SessionRecord {
            started: now - ago,
            device: device.to_owned(),
            protocol: protocol.to_owned(),
            codec: codec.to_owned(),
            duration_secs: secs,
            quality,
        };
    vec![
        row(
            120,
            "Living-room Chromecast",
            "Chromecast",
            "H.264 · AAC",
            134,
            Quality::Ok,
        ),
        row(
            3600,
            "Sala Samsung TV",
            "Miracast",
            "H.264 · AAC",
            2883,
            Quality::Ok,
        ),
        row(
            90_000,
            "Apple TV · Bedroom",
            "AirPlay 2",
            "Audio only · AAC",
            760,
            Quality::Ok,
        ),
        row(
            260_000,
            "Office projector",
            "Chromecast",
            "H.264 · AAC",
            502,
            Quality::Fallback,
        ),
    ]
}

/// A populated state: five nearby devices, one live, a paired history,
/// two manual entries and a week of sessions.
fn full_state() -> AppState {
    let mut state = AppState {
        settings: Some(Settings::default()),
        ..AppState::default()
    };
    state.library.onboarded = true;
    state.network.interfaces = vec!["wlan0".to_owned()];
    state.receiver.code = "7482".to_owned();
    let devices = nearby();
    let live = devices[0].id;
    for d in &devices {
        state.devices.insert(d.id, d.clone());
        let key = AppState::key_of(d);
        let known = state.library.known_mut(&key, &d.name, d.protocol);
        known.paired = true;
    }
    state.streams.insert(
        live,
        StreamInfo {
            status: StreamStatus::Streaming,
            content: CastContent::Screen,
            since: Instant::now().checked_sub(Duration::from_secs(134)),
            started_at: now_secs() - 134,
            degraded: false,
            warning: None,
        },
    );
    state.library.manual = vec![
        ManualDevice {
            id: Uuid::new_v4(),
            host: "work-projector.lan".to_owned(),
            protocol: ManualProtocol::Auto,
            port: None,
            added: now_secs(),
        },
        ManualDevice {
            id: Uuid::new_v4(),
            host: "10.0.0.44".to_owned(),
            protocol: ManualProtocol::AirPlay,
            port: Some(7000),
            added: now_secs(),
        },
    ];
    state.library.sessions = sessions();
    state.library.default_device = Some(DeviceKey::of("airplay", "Apple TV · Bedroom"));
    state
}

fn empty_state() -> AppState {
    let mut state = AppState {
        settings: Some(Settings::default()),
        library: Library {
            onboarded: true,
            ..Library::default()
        },
        ..AppState::default()
    };
    state.network.interfaces = vec!["wlan0".to_owned()];
    state
}

fn out_dir() -> PathBuf {
    let dir = PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("../../target/snapshots");
    std::fs::create_dir_all(&dir).expect("snapshot dir is creatable");
    dir
}

/// Render the main window over `state` and write `<name>.png`.
fn snap(name: &str, state: AppState) {
    snap_app(name, (WIDTH, HEIGHT), state, || crate::window::MainWindow);
}

/// Render `app` at `size` over `state` and write `<name>.png`.
fn snap_app<E: IntoElement>(
    name: &str,
    (width, height): (f32, f32),
    state: AppState,
    app: impl Fn() -> E + Clone + 'static,
) {
    let station = RadioStation::<AppState, AppChannel>::create_global(state);
    let services = Services {
        manager: Arc::new(tokio::sync::RwLock::new(StreamManager::default())),
        station,
        settings: None,
        library: None,
    };
    let (mut runner, ()) = TestingRunner::new(
        app,
        (width, height).into(),
        move |runner| {
            GlobalContexts::get().insert_context(services.clone());
            GlobalContexts::get().insert_context(station);
            runner.provide_root_context(move || station);
            runner.provide_root_context(move || services);
        },
        1.,
    );
    runner.set_fonts(HashMap::from([(SANS, SANS_BYTES), (MONO, MONO_BYTES)]));
    runner.set_default_fonts(&[SANS.into()]);
    for _ in 0..4 {
        runner.sync_and_update();
    }
    runner.render_to_file(out_dir().join(format!("{name}.png")));
}

fn with(mut state: AppState, edit: impl FnOnce(&mut AppState)) -> AppState {
    edit(&mut state);
    state
}

#[test]
#[ignore = "writes PNGs for visual review"]
fn main_window_snapshots() {
    let runtime = tokio::runtime::Runtime::new().expect("tokio runtime");
    let _guard = runtime.enter();
    // The Codecs tab shows the probe's result instead of its spinner.
    runtime.block_on(crate::window::codecs_inventory());

    snap("devices-nearby", full_state());
    snap("devices-nearby-empty", empty_state());
    for (name, tab) in [
        ("paired", DevicesTab::Paired),
        ("manual", DevicesTab::Manual),
    ] {
        snap(
            &format!("devices-{name}"),
            with(full_state(), |s| s.devices_tab = tab),
        );
        snap(
            &format!("devices-{name}-empty"),
            with(empty_state(), |s| s.devices_tab = tab),
        );
    }
    snap("activity", with(full_state(), |s| s.page = Page::Activity));
    snap(
        "activity-empty",
        with(empty_state(), |s| s.page = Page::Activity),
    );
    snap(
        "protocols",
        with(full_state(), |s| s.page = Page::Protocols),
    );
    snap(
        "protocols-cast-certificate-gone",
        with(full_state(), |s| {
            s.page = Page::Protocols;
            if let Some(settings) = s.settings.as_mut() {
                settings.receiver.cast_device_cert = Some("/nonexistent/device.pem".to_owned());
                settings.receiver.cast_device_key = Some("/nonexistent/device.key".to_owned());
            }
        }),
    );
    for tab in SettingsTab::ALL {
        snap(
            &format!("settings-{}", tab.label().to_lowercase()),
            with(full_state(), |s| {
                s.page = Page::Settings;
                s.settings_tab = tab;
            }),
        );
    }
    // Tall enough to show the Updates and Diagnostics sections unscrolled.
    snap_app(
        "settings-about-update",
        (WIDTH, 1100.),
        with(full_state(), |s| {
            s.page = Page::Settings;
            s.settings_tab = SettingsTab::About;
            s.update = Some(crate::state::Release {
                version: "0.2.0".to_owned(),
                url: "https://example.invalid/0.2.0".to_owned(),
            });
            if let Some(settings) = s.settings.as_mut() {
                settings.diagnostics.crash_reports = true;
                settings.diagnostics.remote = true;
            }
        }),
        || crate::window::MainWindow,
    );
    snap(
        "onboarding",
        with(empty_state(), |s| s.library.onboarded = false),
    );
    for (name, theme) in [
        ("dark", ThemeMode::Dark),
        ("hc-light", ThemeMode::HcLight),
        ("hc-dark", ThemeMode::HcDark),
    ] {
        snap(
            &format!("devices-nearby-{name}"),
            with(full_state(), |s| s.theme = theme),
        );
    }
}

#[test]
#[ignore = "writes PNGs for visual review"]
fn window_snapshots() {
    let runtime = tokio::runtime::Runtime::new().expect("tokio runtime");
    let _guard = runtime.enter();

    let receiver = |state: AppState| with(state, |s| s.receiver.host = "home-office".to_owned());
    let screen = || freya::prelude::App::render(&crate::receiver::screen::ReceiverScreen);
    let tv = (1200., 720.);
    snap_app("receiver-idle", tv, receiver(full_state()), screen);
    snap_app(
        "receiver-idle-dark",
        tv,
        receiver(with(full_state(), |s| s.theme = ThemeMode::Dark)),
        screen,
    );
    snap_app(
        "receiver-idle-amoled",
        tv,
        receiver(with(full_state(), |s| {
            s.theme = ThemeMode::Dark;
            if let Some(settings) = s.settings.as_mut() {
                settings.receiver.amoled = true;
            }
        })),
        screen,
    );
    snap_app(
        "receiver-incoming",
        tv,
        receiver(with(full_state(), |s| {
            s.theme = ThemeMode::Dark;
            s.receiver.incoming.push(crate::state::IncomingRequest {
                receiver_id: Uuid::new_v4(),
                sender: "Sergio's Mac".to_owned(),
                protocol: "airplay",
                addr: "10.0.0.20".to_owned(),
                confirm_within: Duration::from_secs(15),
            });
        })),
        screen,
    );

    let popup = || crate::tray::popup::Popup {
        chrome: crate::tray::popup::Chrome::Window,
    };
    snap_app("tray-popup", (360., 540.), full_state(), popup);
    snap_app("tray-popup-empty", (360., 540.), empty_state(), popup);

    let cards = || {
        use crate::window::settings::permissions::matrix::{CardCopy, Grant, MatrixCard, Platform};
        rect()
            .expanded()
            .padding(16.)
            .spacing(16.)
            .child(MatrixCard::new(CardCopy::matrix(Platform::Linux, Grant::Granted)))
            .child(MatrixCard::new(CardCopy::matrix(Platform::Linux, Grant::Needs)))
    };
    snap_app("permission-cards", (420., 640.), full_state(), cards);

    let picker = || crate::picker::view::SourcePicker {
        subtitle: "for Living-room Chromecast".to_owned(),
        on_reply: EventHandler::new(|_| {}),
    };
    // Reduced motion shows the dialog without its fade-in.
    snap_app(
        "picker",
        (682., 522.),
        with(full_state(), |s| s.reduced_motion = true),
        picker,
    );
}
