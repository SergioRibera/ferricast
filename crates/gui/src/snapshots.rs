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
    size: (f32, f32),
    state: AppState,
    app: impl Fn() -> E + Clone + 'static,
) {
    snap_settled(name, size, state, app, Duration::ZERO);
}

/// [`snap_app`], running the app's tasks for `settle` before the render.
fn snap_settled<E: IntoElement>(
    name: &str,
    (width, height): (f32, f32),
    state: AppState,
    app: impl Fn() -> E + Clone + 'static,
    settle: Duration,
) {
    let (mut runner, _) = runner((width, height), state, app);
    if !settle.is_zero() {
        // Pictures decode on tokio's blocking pool and fade in.
        runner.poll(Duration::from_millis(50), settle);
    }
    runner.render_to_file(out_dir().join(format!("{name}.png")));
}

/// A headless runner of `app` at `size` over `state`, laid out, and the
/// station it shares.
fn runner<E: IntoElement>(
    (width, height): (f32, f32),
    state: AppState,
    app: impl Fn() -> E + Clone + 'static,
) -> (TestingRunner, RadioStation<AppState, AppChannel>) {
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
    (runner, station)
}

/// The clock layout as Settings holds it now.
fn clock_layout(station: RadioStation<AppState, AppChannel>) -> crate::config::layout::Layout {
    station
        .peek()
        .settings
        .as_ref()
        .map(|s| s.reception.clock_layout.clone())
        .expect("settings are loaded")
}

#[test]
fn the_editor_selects_drags_removes_and_saves() {
    use crate::config::layout::{Anchor, Layout};
    use crate::receiver::editor::Request;
    let runtime = tokio::runtime::Runtime::new().expect("tokio runtime");
    let _guard = runtime.enter();
    let state = with(full_state(), |s| {
        s.receiver.host = "Living room".to_owned();
        if let Some(settings) = s.settings.as_mut() {
            settings.reception.waiting = crate::config::Waiting::Clock;
        }
        s.receiver.edit = Some(Request::default());
    });
    let screen = || freya::prelude::App::render(&crate::receiver::screen::ReceiverScreen);
    let (mut runner, station) = runner((1200., 720.), state, screen);
    let step = |runner: &mut TestingRunner| {
        for _ in 0..3 {
            runner.sync_and_update();
        }
    };

    // "Living room" sits centred at 429: grab it and drag it to the left.
    runner.move_cursor((600., 429.));
    step(&mut runner);
    runner.press_cursor((600., 429.));
    step(&mut runner);
    for x in [560., 450., 300., 200.] {
        runner.move_cursor((x, 429.));
        step(&mut runner);
    }
    runner.release_cursor((200., 429.));
    step(&mut runner);

    // The time is selected by a click and removed with Delete.
    runner.click_cursor((600., 313.));
    step(&mut runner);
    runner.press_key(Key::Named(NamedKey::Delete));
    step(&mut runner);
    // Nothing is saved before Done.
    assert_eq!(clock_layout(station), Layout::clock());

    runner.press_key(Key::Character("e".into()));
    step(&mut runner);
    let saved = clock_layout(station);
    assert!(saved.get(1).is_none(), "the time was removed: {saved:#?}");
    let name = saved.get(2).expect("the name stays");
    assert_eq!(name.placement.anchor, Anchor::Left);
    let (x, _) = name.placement.point((1200., 720.));
    assert!(x < 300., "the name moved left, its centre is at {x}");
    assert_eq!(saved.get(3), Layout::clock().get(3));
}

#[test]
fn typing_in_the_inspector_is_not_a_shortcut() {
    use crate::receiver::editor::Request;
    let runtime = tokio::runtime::Runtime::new().expect("tokio runtime");
    let _guard = runtime.enter();
    let state = with(full_state(), |s| {
        if let Some(settings) = s.settings.as_mut() {
            settings.reception.waiting = crate::config::Waiting::Clock;
        }
        s.receiver.edit = Some(Request {
            selected: Some(2),
            ..Request::default()
        });
    });
    let screen = || freya::prelude::App::render(&crate::receiver::screen::ReceiverScreen);
    let (mut runner, station) = runner((1200., 720.), state, screen);
    let step = |runner: &mut TestingRunner| {
        for _ in 0..3 {
            runner.sync_and_update();
        }
    };
    // The name is centred, so the inspector docks left; its content field
    // is the first field.
    runner.click_cursor((210., 200.));
    step(&mut runner);
    runner.write_text("ye");
    step(&mut runner);
    assert_eq!(
        clock_layout(station),
        crate::config::layout::Layout::clock()
    );
    // Escape deselects, then leaves keeping the edit.
    runner.press_key(Key::Named(NamedKey::Escape));
    step(&mut runner);
    runner.press_key(Key::Named(NamedKey::Escape));
    step(&mut runner);
    let saved = clock_layout(station);
    assert_eq!(saved.get(2).map(|e| e.content.as_str()), Some("{name}ye"));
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

/// The main window's pages at the widths a tiled or half-screen window
/// takes, down to the minimum size.
#[test]
#[ignore = "writes PNGs for visual review"]
fn narrow_snapshots() {
    let runtime = tokio::runtime::Runtime::new().expect("tokio runtime");
    let _guard = runtime.enter();
    runtime.block_on(crate::window::codecs_inventory());

    let pages = || {
        let fixed = [
            ("devices-nearby", full_state()),
            ("devices-nearby-empty", empty_state()),
            (
                "devices-manual",
                with(full_state(), |s| s.devices_tab = DevicesTab::Manual),
            ),
            ("activity", with(full_state(), |s| s.page = Page::Activity)),
            (
                "protocols",
                with(full_state(), |s| s.page = Page::Protocols),
            ),
            (
                "onboarding",
                with(empty_state(), |s| s.library.onboarded = false),
            ),
        ]
        .map(|(name, state)| (name.to_owned(), state));
        let tabs = SettingsTab::ALL.map(|tab| {
            (
                format!("settings-{}", tab.label().to_lowercase()),
                with(full_state(), |s| {
                    s.page = Page::Settings;
                    s.settings_tab = tab;
                }),
            )
        });
        fixed.into_iter().chain(tabs)
    };
    for width in [1280., 860., 720., 600.] {
        for (name, state) in pages() {
            snap_app(
                &format!("narrow-{width}-{name}"),
                (width, 600.),
                state,
                || crate::window::MainWindow,
            );
        }
    }
}

/// The tray popup in both chromes: busy, empty and only a paired device.
#[test]
#[ignore = "writes PNGs for visual review"]
fn tray_snapshots() {
    let runtime = tokio::runtime::Runtime::new().expect("tokio runtime");
    let _guard = runtime.enter();

    // The settings button's label after the pointer rests on it.
    let (mut hovered, _) = runner((360., 540.), full_state(), || crate::tray::popup::Popup {
        chrome: crate::tray::popup::Chrome::Window,
        on_height: None,
    });
    hovered.move_cursor((280., 20.));
    hovered.poll(Duration::from_millis(50), Duration::from_millis(600));
    hovered.render_to_file(out_dir().join("tray-popup-tooltip.png"));
    for chrome in [
        crate::tray::popup::Chrome::Window,
        crate::tray::popup::Chrome::Anchored,
    ] {
        let popup = move || crate::tray::popup::Popup {
            chrome,
            on_height: None,
        };
        let suffix = match chrome {
            crate::tray::popup::Chrome::Window => "",
            crate::tray::popup::Chrome::Anchored => "-anchored",
        };
        snap_app(
            &format!("tray-popup{suffix}"),
            (360., 540.),
            full_state(),
            popup,
        );
        snap_app(
            &format!("tray-popup-empty{suffix}"),
            (360., 540.),
            empty_state(),
            popup,
        );
        // Nothing around, one device cast to before.
        let paired = with(empty_state(), |s| {
            let device = &nearby()[3];
            let known =
                s.library
                    .known_mut(&AppState::key_of(device), &device.name, device.protocol);
            known.paired = true;
        });
        snap_app(
            &format!("tray-popup-paired{suffix}"),
            (360., 540.),
            paired,
            popup,
        );
    }
}

#[test]
#[ignore = "writes PNGs for visual review"]
fn window_snapshots() {
    let runtime = tokio::runtime::Runtime::new().expect("tokio runtime");
    let _guard = runtime.enter();

    reception_snapshots();
    tray_snapshots();

    let cards = || {
        use crate::window::settings::permissions::matrix::{CardCopy, Grant, MatrixCard, Platform};
        rect()
            .expanded()
            .padding(16.)
            .spacing(16.)
            .child(MatrixCard::new(CardCopy::matrix(
                Platform::Linux,
                Grant::Granted,
            )))
            .child(MatrixCard::new(CardCopy::matrix(
                Platform::Linux,
                Grant::Needs,
            )))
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

/// A 1920 × 1080 dusk gradient standing in for a wallpaper.
fn test_photo() -> PathBuf {
    gradient_photo(
        "fixture-uyuni.png",
        [
            (0., [47., 74., 102.]),
            (0.45, [124., 141., 166.]),
            (0.72, [217., 162., 122.]),
            (1., [59., 50., 38.]),
        ],
    )
}

/// Night sky over snow: dark at the top, near white from the middle
/// down, where the name and the credit sit.
fn snow_photo() -> PathBuf {
    gradient_photo(
        "fixture-snow.png",
        [
            (0., [8., 38., 58.]),
            (0.4, [40., 150., 150.]),
            (0.6, [228., 238., 244.]),
            (1., [250., 252., 253.]),
        ],
    )
}

/// An overcast sky: bright everywhere, the clock included.
fn white_photo() -> PathBuf {
    gradient_photo(
        "fixture-overcast.png",
        [
            (0., [236., 238., 240.]),
            (0.4, [246., 247., 248.]),
            (0.7, [240., 240., 236.]),
            (1., [252., 252., 250.]),
        ],
    )
}

/// A vertical gradient through `stops`, written as `name`.
fn gradient_photo(name: &str, stops: [(f32, [f32; 3]); 4]) -> PathBuf {
    let (cols, rows) = (1920_i32, 1080_i32);
    let mut surface = skia_safe::surfaces::raster_n32_premul((cols, rows)).expect("raster surface");
    let canvas = surface.canvas();
    for y in 0..rows {
        #[expect(clippy::cast_precision_loss, reason = "a row index fits an f32")]
        let (at, row, width) = (y as f32 / (rows - 1) as f32, y as f32, cols as f32);
        let band = stops
            .windows(2)
            .position(|pair| at <= pair[1].0)
            .unwrap_or(2);
        let ((from, c0), (to, c1)) = (stops[band], stops[band + 1]);
        let mix = (at - from) / (to - from);
        #[expect(
            clippy::cast_possible_truncation,
            clippy::cast_sign_loss,
            reason = "channels stay in 0..=255"
        )]
        let channel = |n: usize| (c0[n] + (c1[n] - c0[n]) * mix).round() as u8;
        let paint = skia_safe::Paint::new(
            skia_safe::Color4f::from(skia_safe::Color::from_rgb(
                channel(0),
                channel(1),
                channel(2),
            )),
            None,
        );
        canvas.draw_rect(skia_safe::Rect::from_xywh(0., row, width, 1.), &paint);
    }
    let png = surface
        .image_snapshot()
        .encode(None, skia_safe::EncodedImageFormat::PNG, None)
        .expect("png encodes");
    let path = out_dir().join(name);
    std::fs::write(&path, png.as_bytes()).expect("fixture is writable");
    path
}

/// The sources Settings › Receiver lists in the snapshots.
struct Sources {
    wallpapers: crate::gallery::Source,
    bing: crate::gallery::Source,
    trips: crate::gallery::Source,
    unsplash: crate::gallery::Source,
    museum: crate::gallery::Source,
    photo: PathBuf,
}

impl Sources {
    fn new() -> Self {
        use crate::gallery::{Source, SourceKind};
        let mut trips = Source::new(
            "Trips 2025",
            SourceKind::Immich {
                server: "https://photos.example".to_owned(),
                album: "2b0a6b8e-8c1a-4d55-9d7e-6a0b0f6c1e22".to_owned(),
            },
        );
        trips.enabled = false;
        Self {
            wallpapers: Source::new(
                "Wallpapers",
                SourceKind::Folder {
                    path: out_dir(),
                    subfolders: true,
                    videos: false,
                },
            ),
            bing: Source::new("Bing image of the day", SourceKind::Bing),
            trips,
            unsplash: Source::new(
                "Mountains",
                SourceKind::Unsplash {
                    collection: "unsplash.com/collections/1319040".to_owned(),
                },
            ),
            museum: Source::new(
                "Art Institute of Chicago",
                SourceKind::ArtInstitute {
                    search: "landscape".to_owned(),
                },
            ),
            photo: test_photo(),
        }
    }

    /// These sources showing `photo` instead.
    fn with_photo(&self, photo: PathBuf) -> Self {
        Self {
            wallpapers: self.wallpapers.clone(),
            bing: self.bing.clone(),
            trips: self.trips.clone(),
            unsplash: self.unsplash.clone(),
            museum: self.museum.clone(),
            photo,
        }
    }

    /// `state` with these sources, their statuses and one photo.
    fn apply(&self, state: AppState) -> AppState {
        use crate::gallery::{Item, MediaKind, Status};
        with(state, |s| {
            s.receiver.host = "Living room".to_owned();
            s.gallery.set_items(
                self.wallpapers.id,
                vec![Item {
                    path: self.photo.clone(),
                    kind: MediaKind::Photo,
                    title: "Salar de Uyuni".to_owned(),
                }],
            );
            s.gallery.set_status(
                self.wallpapers.id,
                Status::Ready {
                    photos: 128,
                    videos: 0,
                },
            );
            s.gallery.set_status(
                self.bing.id,
                Status::Ready {
                    photos: 8,
                    videos: 0,
                },
            );
            s.gallery.set_status(
                self.trips.id,
                Status::Ready {
                    photos: 342,
                    videos: 0,
                },
            );
            s.gallery.set_status(
                self.museum.id,
                Status::Ready {
                    photos: 12,
                    videos: 0,
                },
            );
            s.gallery.set_status(
                self.unsplash.id,
                Status::Failed("Couldn't reach Unsplash: the key was refused".to_owned()),
            );
            if let Some(settings) = s.settings.as_mut() {
                settings.reception.shuffle = false;
                settings.reception.sources = vec![
                    self.wallpapers.clone(),
                    self.bing.clone(),
                    self.trips.clone(),
                    self.unsplash.clone(),
                    self.museum.clone(),
                ];
            }
        })
    }
}

/// The reception screen and its settings: gallery, clock, PIN, confirm,
/// Settings › Receiver with sources and the source dialog.
#[expect(
    clippy::too_many_lines,
    reason = "one shot per screen state, listed in the order they appear"
)]
fn reception_snapshots() {
    let sources = Sources::new();
    let screen = || freya::prelude::App::render(&crate::receiver::screen::ReceiverScreen);
    let tv = (1200., 720.);
    let settle = Duration::from_millis(2500);
    let clock = |amoled: bool| {
        move |s: &mut AppState| {
            if let Some(settings) = s.settings.as_mut() {
                settings.reception.waiting = crate::config::Waiting::Clock;
                settings.receiver.amoled = amoled;
            }
        }
    };

    snap_settled(
        "reception-gallery",
        tv,
        sources.apply(full_state()),
        screen,
        settle,
    );
    snap_settled(
        "reception-gallery-1080p",
        (1920., 1080.),
        sources.apply(full_state()),
        screen,
        settle,
    );
    // A landscape photo on a portrait screen: framed whole.
    snap_settled(
        "reception-gallery-portrait",
        (1080., 1920.),
        sources.apply(full_state()),
        screen,
        settle,
    );
    for (name, photo) in [("snow", snow_photo()), ("overcast", white_photo())] {
        snap_settled(
            &format!("reception-gallery-{name}"),
            (1920., 1080.),
            sources.with_photo(photo).apply(full_state()),
            screen,
            settle,
        );
    }
    snap_settled(
        "reception-gallery-video",
        tv,
        with(sources.apply(full_state()), |s| {
            use crate::gallery::{Item, MediaKind};
            s.gallery.set_items(
                sources.wallpapers.id,
                vec![Item {
                    path: PathBuf::from(env!("CARGO_MANIFEST_DIR"))
                        .join("../demuxer/tests/fixtures/h264.mp4"),
                    kind: MediaKind::Video,
                    title: "Test pattern".to_owned(),
                }],
            );
        }),
        screen,
        settle,
    );
    snap_app(
        "reception-clock",
        tv,
        with(sources.apply(full_state()), clock(false)),
        screen,
    );
    snap_app(
        "reception-clock-true-black",
        tv,
        with(sources.apply(full_state()), clock(true)),
        screen,
    );
    snap_settled(
        "reception-pin",
        tv,
        with(sources.apply(full_state()), |s| {
            s.receiver.pin = Some(crate::state::PinRequest {
                receiver_id: Uuid::new_v4(),
                pin: "7482".to_owned(),
                sender: Some("Sergio's iPhone".to_owned()),
            });
        }),
        screen,
        settle,
    );
    snap_settled(
        "reception-incoming",
        tv,
        with(sources.apply(full_state()), |s| {
            s.receiver.incoming.push(crate::state::IncomingRequest {
                receiver_id: Uuid::new_v4(),
                sender: "Sergio's Mac".to_owned(),
                protocol: "airplay",
                addr: "10.0.0.20".to_owned(),
                confirm_within: Duration::from_secs(15),
            });
        }),
        screen,
        settle,
    );

    editor_snapshots(&sources);

    // Tall enough for every section unscrolled.
    snap_settled(
        "settings-receiver-reception",
        (WIDTH, 2060.),
        with(sources.apply(full_state()), settings_receiver),
        || crate::window::MainWindow,
        Duration::from_millis(800),
    );
    source_dialog_snapshots(&sources);
}

/// Layouts moved and restyled away from the shipped ones, with a line of
/// the user's own.
fn custom_layouts(s: &mut AppState) {
    use crate::config::layout::{Align, Anchor, Element, Placement};
    use crate::theme::{MONO, Rgba};
    let Some(settings) = s.settings.as_mut() else {
        return;
    };
    let reception = &mut settings.reception;
    if let Some(name) = reception.gallery_layout.get_mut(3) {
        name.placement = Placement {
            anchor: Anchor::TopLeft,
            x: 0.05,
            y: 0.05,
        };
        name.weight = 700;
        name.colour = Rgba::new(0xF2, 0xC1, 0x4E, 255);
    }
    if let Some(status) = reception.gallery_layout.get_mut(4) {
        status.placement = Placement {
            anchor: Anchor::TopLeft,
            x: 0.05,
            y: 0.13,
        };
        status.font = MONO.to_owned();
    }
    reception.gallery_layout.elements.push(Element {
        id: 6,
        content: "Welcome home · {date}".to_owned(),
        size: 28.,
        align: Align::Centre,
        placement: Placement {
            anchor: Anchor::Bottom,
            x: 0.,
            y: -0.12,
        },
        ..Element::default()
    });
    if let Some(time) = reception.clock_layout.get_mut(1) {
        time.weight = 200;
        time.size = 160.;
        time.align = Align::Left;
        time.placement = Placement {
            anchor: Anchor::Left,
            x: 0.08,
            y: -0.05,
        };
    }
    for id in [2, 3] {
        if let Some(element) = reception.clock_layout.get_mut(id) {
            element.align = Align::Left;
            element.placement.anchor = Anchor::Left;
            element.placement.x = 0.085;
        }
    }
    reception.clock_layout.elements.push(Element {
        id: 4,
        content: "{date}".to_owned(),
        size: 24.,
        colour: Rgba::new(0xE8, 0x80, 0x57, 255),
        align: Align::Right,
        placement: Placement {
            anchor: Anchor::BottomRight,
            x: -0.05,
            y: -0.05,
        },
        ..Element::default()
    });
}

/// The reception editor over the gallery: an element selected with the
/// inspector, the font list, the Add menu, the time with its format,
/// the colour picker; and screens G and H with changed layouts.
fn editor_snapshots(sources: &Sources) {
    use crate::receiver::editor::{Popover, Request};
    let screen = || freya::prelude::App::render(&crate::receiver::screen::ReceiverScreen);
    let settle = Duration::from_millis(2500);
    let editing = |selected: Option<u32>, popover: Popover| {
        move |s: &mut AppState| {
            s.receiver.edit = Some(Request {
                mode: None,
                selected,
                popover,
            });
        }
    };
    for (name, size, selected, popover) in [
        ("reception-editor", (1200., 720.), Some(3), Popover::None),
        (
            "reception-editor-1080p",
            (1920., 1080.),
            Some(3),
            Popover::None,
        ),
        (
            "reception-editor-portrait",
            (1080., 1920.),
            Some(3),
            Popover::None,
        ),
        (
            "reception-editor-portrait-time",
            (1080., 1920.),
            Some(1),
            Popover::None,
        ),
        (
            "reception-editor-fonts",
            (1200., 720.),
            Some(3),
            Popover::Font,
        ),
        ("reception-editor-add", (1200., 720.), None, Popover::Add),
        (
            "reception-editor-time",
            (1200., 720.),
            Some(1),
            Popover::None,
        ),
        (
            "reception-editor-time-format",
            (1200., 720.),
            Some(1),
            Popover::Time,
        ),
        (
            "reception-editor-colour",
            (1200., 720.),
            Some(1),
            Popover::Colour,
        ),
    ] {
        snap_settled(
            name,
            size,
            with(sources.apply(full_state()), editing(selected, popover)),
            screen,
            settle,
        );
    }
    snap_settled(
        "reception-gallery-custom",
        (1200., 720.),
        with(sources.apply(full_state()), custom_layouts),
        screen,
        settle,
    );
    snap_settled(
        "reception-gallery-custom-1080p",
        (1920., 1080.),
        with(sources.apply(full_state()), custom_layouts),
        screen,
        settle,
    );
    snap_app(
        "reception-clock-custom",
        (1200., 720.),
        with(sources.apply(full_state()), |s| {
            custom_layouts(s);
            if let Some(settings) = s.settings.as_mut() {
                settings.reception.waiting = crate::config::Waiting::Clock;
            }
        }),
        screen,
    );
}

/// Settings › Receiver.
fn settings_receiver(s: &mut AppState) {
    s.page = Page::Settings;
    s.settings_tab = SettingsTab::Receiver;
}

/// The source dialog editing a folder, a source with a key and one with a
/// search.
fn source_dialog_snapshots(sources: &Sources) {
    use crate::window::settings::receiver::source_dialog::{Editing, SourceDialog};

    for (name, source) in [
        ("folder", sources.wallpapers.clone()),
        ("online", sources.unsplash.clone()),
        ("search", sources.museum.clone()),
    ] {
        snap_settled(
            &format!("settings-receiver-edit-{name}"),
            (WIDTH, HEIGHT),
            with(sources.apply(full_state()), settings_receiver),
            move || {
                let open = use_state(|| None::<Editing>);
                rect()
                    .expanded()
                    .child(crate::window::MainWindow)
                    .child(SourceDialog {
                        editing: Editing {
                            source: source.clone(),
                            is_new: false,
                        },
                        open,
                    })
            },
            Duration::from_millis(800),
        );
    }
}
