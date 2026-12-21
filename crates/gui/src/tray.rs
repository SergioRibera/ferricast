//! System tray icon, its native menu, the rich popup window and the
//! global shortcuts.
//!
//! Every input (icon clicks, menu picks, shortcut presses) lands in one
//! channel drained on the UI thread, so all three surfaces act through
//! the same code and see the same state.

use std::cell::RefCell;
use std::rc::Rc;
use std::time::{Duration, Instant};

use freya::prelude::*;
use freya::radio::RadioStation;
use freya::tray::menu::MenuId;
use freya::tray::{
    MouseButton, MouseButtonState, TrayEvent, TrayIcon, TrayIconBuilder, TrayIconEvent,
};
use freya::winit::window::WindowId;
use tokio::sync::mpsc::{UnboundedReceiver, UnboundedSender, unbounded_channel};
use uuid::Uuid;

use crate::picker::Cast;
use crate::services::Services;
use crate::state::{AppChannel, AppState, CastContent, NoticeLevel, Page};

mod hotkeys;
mod icon;
mod menu;
pub(crate) mod popup;

use hotkeys::{Hotkey, Hotkeys};
use icon::IconState;
use menu::{MenuAction, TrayModel};
pub use popup::Anchor;

/// How often the listening interfaces are re-read.
const NETWORK_POLL: Duration = Duration::from_secs(5);
/// A click on the icon right after the popup closed itself (it lost
/// focus to that very click) must not reopen it.
const REOPEN_GUARD: Duration = Duration::from_millis(400);

/// Something the user did on a tray surface.
#[derive(Debug)]
pub enum TrayInput {
    Icon(TrayIconEvent),
    Menu(MenuId),
    Hotkey(u32),
}

/// Handle to the tray, shared through a global context. Lives on the UI
/// thread only.
#[derive(Clone)]
pub struct Tray(Rc<RefCell<Inner>>);

struct Inner {
    icon: Option<TrayIcon>,
    shown: Option<TrayModel>,
    main_window: Option<WindowId>,
    main_pending: bool,
    popup: Option<WindowId>,
    popup_pending: bool,
    popup_closed: Option<Instant>,
    scale: f64,
    events: UnboundedSender<TrayInput>,
    inbox: Option<UnboundedReceiver<TrayInput>>,
    hotkeys: Option<Hotkeys>,
}

impl Default for Tray {
    fn default() -> Self {
        let (events, inbox) = unbounded_channel();
        Self(Rc::new(RefCell::new(Inner {
            icon: None,
            shown: None,
            main_window: None,
            main_pending: false,
            popup: None,
            popup_pending: false,
            popup_closed: None,
            scale: 1.,
            events,
            inbox: Some(inbox),
            hotkeys: None,
        })))
    }
}

impl Tray {
    /// The tray of the running app, from any code on the UI thread.
    #[must_use]
    pub fn get() -> Self {
        GlobalContexts::get().get_context::<Self>()
    }

    /// Register the tray with the launch: the icon, its event handler
    /// and the handle as a global context.
    #[must_use]
    pub fn install(self, config: LaunchConfig) -> LaunchConfig {
        let handler = self.clone();
        let on_event = move |event: TrayEvent, _: RendererContext| {
            let input = match event {
                TrayEvent::Icon(event) => TrayInput::Icon(event),
                TrayEvent::Menu(event) => TrayInput::Menu(event.id),
            };
            let _ = handler.0.borrow().events.send(input);
        };
        let config = config.with_global_context(self.clone());
        // macOS hands out status items only once the event loop runs, so
        // the icon is built when Freya asks for it; elsewhere
        // `with_icon` built it before.
        #[cfg(target_os = "macos")]
        {
            let tray = self.clone();
            config.with_tray(
                move || {
                    let icon = builder()
                        .build()
                        .expect("invariant: NSStatusBar always hands out a status item");
                    tray.0.borrow_mut().icon = Some(icon.clone());
                    icon
                },
                on_event,
            )
        }
        #[cfg(not(target_os = "macos"))]
        {
            let icon = self.0.borrow().icon.clone();
            match icon {
                Some(icon) => config.with_tray(move || icon, on_event),
                None => config,
            }
        }
    }

    /// Build the icon now, which [`Tray::install`] then registers. A
    /// failure leaves the app without a tray instead of aborting it.
    ///
    /// Call it outside the tokio runtime's context: on Linux the icon
    /// opens its D-Bus connection here and serves it from a thread of its
    /// own, and zbus binds a connection opened inside the context to
    /// tokio, which panics on that thread.
    #[cfg(not(target_os = "macos"))]
    #[must_use]
    pub fn with_icon(self) -> Self {
        match builder().build() {
            Ok(icon) => self.0.borrow_mut().icon = Some(icon),
            Err(e) => {
                tracing::warn!(%e, "no tray icon; the main window and shortcuts still work");
            }
        }
        self
    }

    /// Whether the app can live without its main window: the tray icon
    /// is there to bring it back.
    #[must_use]
    pub fn can_hide(&self) -> bool {
        self.0.borrow().icon.is_some() || cfg!(target_os = "macos")
    }

    /// Closing the main window minimizes it when the user asked for that
    /// and the desktop can (Wayland gives clients no way to), otherwise
    /// closes it to the tray when the user keeps ferricast running, or
    /// quits.
    pub fn on_main_close(
        &self,
        mut station: RadioStation<AppState, AppChannel>,
        mut ctx: RendererContext,
        id: WindowId,
    ) -> CloseDecision {
        let (minimize, keep_running) =
            station.peek().settings.as_ref().map_or((false, true), |s| {
                (s.general.minimize_on_close, s.general.keep_running)
            });
        if minimize
            && !is_wayland(&ctx)
            && let Some(window) = ctx.windows_mut().get_mut(&id)
        {
            window.window_mut().set_minimized(true);
            return CloseDecision::KeepOpen;
        }
        if (minimize || keep_running) && self.can_hide() {
            self.0.borrow_mut().main_window = None;
            station.write_channel(AppChannel::Settings).main_visible = false;
            return CloseDecision::Close;
        }
        ctx.exit();
        CloseDecision::Close
    }

    /// Apply a new snapshot to the icon, the menu and the shortcuts.
    fn sync(&self, model: TrayModel) {
        let mut inner = self.0.borrow_mut();
        if inner.shown.as_ref() == Some(&model) {
            return;
        }
        if let Some(icon) = &inner.icon {
            let previous = inner.shown.as_ref().map(|m| m.icon);
            if previous != Some(model.icon) {
                set_icon(icon, model.icon);
            }
            icon.set_menu(Some(Box::new(model.menu())));
            if let Err(e) = icon.set_tooltip(Some(model.tooltip())) {
                tracing::debug!(%e, "tray tooltip");
            }
        }
        let failures = inner
            .hotkeys
            .as_mut()
            .map(|h| h.apply(&model.hotkeys.0, &model.hotkeys.1))
            .unwrap_or_default();
        inner.shown = Some(model);
        drop(inner);
        if !failures.is_empty() {
            let mut state = Services::get().station.write_channel(AppChannel::Notices);
            for e in failures {
                state.notify(NoticeLevel::Warning, e.to_string(), None);
            }
        }
    }

    fn handle(&self, input: TrayInput) {
        match input {
            TrayInput::Icon(TrayIconEvent::Click {
                button: MouseButton::Left,
                button_state: MouseButtonState::Up,
                position,
                rect,
                ..
            }) => self.toggle_popup(Some(Anchor::from_click(position, rect))),
            TrayInput::Icon(TrayIconEvent::DoubleClick {
                button: MouseButton::Left,
                ..
            }) => self.show_main_window(),
            TrayInput::Icon(_) => {}
            TrayInput::Menu(id) => match MenuAction::parse(&id) {
                Some(MenuAction::Stop(device)) => Services::get().stop_stream(device),
                Some(MenuAction::Cast(device)) => self.cast(device),
                Some(MenuAction::Open) => self.show_main_window(),
                Some(MenuAction::Discovery) => toggle_discovery(),
                Some(MenuAction::Settings) => self.open_page(Page::Settings),
                Some(MenuAction::Quit) => Platform::get().exit(),
                None => {}
            },
            TrayInput::Hotkey(id) => {
                let action = self.0.borrow().hotkeys.as_ref().and_then(|h| h.action(id));
                match action {
                    Some(Hotkey::Cast) => self.cast_default(),
                    Some(Hotkey::Stop) => Services::get().stop_all(),
                    None => {}
                }
            }
        }
    }

    /// Show, un-minimise and raise the main window, or open it again
    /// when it was closed to the tray or never opened (`--background`).
    pub fn show_main_window(&self) {
        self.close_popup();
        Services::get()
            .station
            .write_channel(AppChannel::Settings)
            .main_visible = true;
        let id = {
            let mut inner = self.0.borrow_mut();
            if inner.main_window.is_none() {
                if !inner.main_pending {
                    inner.main_pending = true;
                    let tray = self.clone();
                    spawn_global(async move {
                        let platform = Platform::get();
                        let id = platform.launch_window(crate::app::main_window()).await;
                        platform.focus_window(id);
                        let mut inner = tray.0.borrow_mut();
                        inner.main_pending = false;
                        inner.main_window = Some(id);
                    });
                }
                return;
            }
            inner.main_window
        };
        if let Some(id) = id {
            Platform::get().with_window(id, |window| {
                window.set_visible(true);
                window.set_minimized(false);
                window.focus_window();
            });
        }
    }

    /// Open the main window on `page`.
    pub fn open_page(&self, page: Page) {
        Services::get()
            .station
            .write_channel(AppChannel::Navigation)
            .page = page;
        self.show_main_window();
    }

    /// Open the popup, or close it when it is open.
    pub fn toggle_popup(&self, anchor: Option<Anchor>) {
        let (open, recently_closed, scale) = {
            let inner = self.0.borrow();
            (
                inner.popup.is_some() || inner.popup_pending,
                inner
                    .popup_closed
                    .is_some_and(|t| t.elapsed() < REOPEN_GUARD),
                inner.scale,
            )
        };
        if open {
            self.close_popup();
            return;
        }
        if recently_closed {
            return;
        }
        self.0.borrow_mut().popup_pending = true;
        let tray = self.clone();
        spawn_global(async move {
            let platform = Platform::get();
            let id = platform.launch_window(popup::window(anchor, scale)).await;
            platform.focus_window(id);
            let mut inner = tray.0.borrow_mut();
            inner.popup_pending = false;
            inner.popup = Some(id);
        });
    }

    /// Close the popup if it is open.
    pub fn close_popup(&self) {
        let popup = {
            let mut inner = self.0.borrow_mut();
            let popup = inner.popup.take();
            if popup.is_some() {
                inner.popup_closed = Some(Instant::now());
            }
            popup
        };
        if let Some(id) = popup {
            Platform::get().close_window(id);
        }
    }

    /// Cast to a device as it is set to: audio only at once, or the
    /// screen once a source is picked.
    pub fn cast(&self, device_id: Uuid) {
        let content = Services::get().station.peek().default_content(device_id);
        self.cast_content(device_id, content);
    }

    /// Cast `content` to a device.
    pub fn cast_content(&self, device_id: Uuid, content: CastContent) {
        self.close_popup();
        let services = Services::get();
        let mut station = services.station;
        crate::picker::start_cast(
            Platform::get(),
            services.manager.clone(),
            device_id,
            content,
            move |message| {
                station.write_channel(AppChannel::Notices).notify(
                    NoticeLevel::Error,
                    message,
                    Some(device_id),
                );
            },
        );
    }

    /// Pick another source for a running stream, then restart it on
    /// that source. Cancelling the picker leaves the stream as it is.
    pub fn change_source(&self, device_id: Uuid) {
        self.close_popup();
        let (tx, rx) = tokio::sync::oneshot::channel();
        crate::picker::pick_source(
            Platform::get(),
            crate::picker::Requester::Device(device_id),
            tx,
        );
        let manager = Services::get().manager.clone();
        spawn_global(async move {
            let Ok(Some(picked)) = rx.await else {
                return;
            };
            // Capture and encoder start-up block; keep them off the UI thread.
            tokio::spawn(async move {
                if let Err(e) = manager.read().await.stop_stream(device_id).await {
                    tracing::warn!(%e, ?device_id, "change source: stop");
                }
                if let Err(e) =
                    crate::picker::start_stream(manager, device_id, Cast::Screen(picked)).await
                {
                    tracing::warn!(%e, ?device_id, "change source: start");
                }
            });
        });
    }

    /// The cast shortcut: the default device when it is around and idle,
    /// otherwise the popup to choose one.
    pub fn cast_default(&self) {
        let station = Services::get().station;
        let target = {
            let state = station.peek();
            state.library.default_device.as_ref().and_then(|key| {
                state
                    .devices
                    .values()
                    .find(|d| &AppState::key_of(d) == key)
                    .filter(|d| {
                        !state
                            .streams
                            .get(&d.id)
                            .is_some_and(|s| s.status.is_active())
                    })
                    .map(|d| d.id)
            })
        };
        match target {
            Some(id) => self.cast(id),
            None => self.toggle_popup(None),
        }
    }
}

/// The icon as it first appears: idle, with an empty menu until the
/// state arrives.
fn builder() -> TrayIconBuilder {
    let builder = TrayIconBuilder::new()
        .with_id("ferricast")
        .with_tooltip("ferricast")
        .with_title("ferricast")
        .with_menu(Box::new(TrayModel::default().menu()))
        // Left click opens the popup; the menu stays on the right button.
        .with_menu_on_left_click(false);
    match IconState::Idle.icon() {
        // The idle mark is a template on macOS, tinted to the menu bar.
        #[cfg(target_os = "macos")]
        Some(icon) => builder.with_icon_templated(icon),
        #[cfg(not(target_os = "macos"))]
        Some(icon) => builder.with_icon(icon),
        None => builder,
    }
}

fn set_icon(icon: &TrayIcon, state: IconState) {
    let Some(image) = state.icon() else {
        return;
    };
    #[cfg(target_os = "macos")]
    let result = if state == IconState::Idle {
        icon.set_icon_templated(Some(image))
    } else {
        icon.set_icon(Some(image))
    };
    #[cfg(not(target_os = "macos"))]
    let result = icon.set_icon(Some(image));
    if let Err(e) = result {
        tracing::warn!(%e, "tray icon update");
    }
}

/// Stop or restart discovery from the tray.
pub(crate) fn toggle_discovery() {
    let mut services = Services::get();
    let paused = {
        let mut state = services.station.write_channel(AppChannel::Network);
        let paused = !state.network.discovery_paused;
        state.network.discovery_paused = paused;
        if !paused {
            state.network.discovery_since = Some(Instant::now());
        }
        paused
    };
    let manager = services.manager.clone();
    tokio::spawn(async move {
        let manager = manager.read().await;
        let result = if paused {
            manager.stop_discovery().await
        } else {
            manager.start_discovery().await
        };
        if let Err(e) = result {
            tracing::warn!(%e, paused, "toggle discovery");
        }
    });
}

/// Run the tray for the life of the app: its inputs, the shortcuts,
/// the network watch and the icon and menu in step with the state.
pub async fn run(tray: Tray) {
    let inbox = {
        let mut inner = tray.0.borrow_mut();
        inner.hotkeys = Hotkeys::start(inner.events.clone());
        inner.inbox.take()
    };
    let inputs = async {
        if let Some(mut inbox) = inbox {
            while let Some(input) = inbox.recv().await {
                tray.handle(input);
            }
        }
    };
    tokio::join!(inputs, watch_network(), follow_state(&tray));
}

/// Rebuild the icon and menu whenever the state they show changes.
async fn follow_state(tray: &Tray) {
    // Owns the reactive context below; kept for the whole loop.
    let owner = <generational_box::UnsyncStorage as generational_box::AnyStorage>::owner();
    let (changed, context) = ReactiveContext::new_for_async(&owner);
    let station = Services::get().station;
    loop {
        let model =
            ReactiveContext::run(context.clone(), || TrayModel::from_state(&station.read()));
        tray.sync(model);
        changed.notified().await;
    }
}

/// Register the main window with the tray. Called by the main window's
/// root on every render: the scale places the popup.
pub fn use_main_window() {
    let tray = use_hook(Tray::get);
    {
        let tray = tray.clone();
        use_hook(move || tray.0.borrow_mut().main_window = Some(Platform::window_id()));
    }
    let scale = *Platform::get().current_window().scale_factor.read();
    tray.0.borrow_mut().scale = scale;
}

/// The renderer talks Wayland, where a client can neither minimize nor
/// hide its own window.
fn is_wayland(ctx: &RendererContext) -> bool {
    #[cfg(target_os = "linux")]
    {
        use freya::winit::platform::wayland::ActiveEventLoopExtWayland;
        ctx.active_event_loop.is_wayland()
    }
    #[cfg(not(target_os = "linux"))]
    {
        let _ = ctx;
        false
    }
}

/// Re-read the listening interfaces so the offline state and the icon
/// follow cables and Wi-Fi.
async fn watch_network() {
    let mut station = Services::get().station;
    loop {
        tokio::time::sleep(NETWORK_POLL).await;
        let interfaces = crate::system_sources::listening_interfaces();
        if station.peek().network.interfaces != interfaces {
            station
                .write_channel(AppChannel::Network)
                .network
                .interfaces = interfaces;
        }
    }
}
