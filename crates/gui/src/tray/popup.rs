//! The rich tray popup: a frameless, always-on-top window near the icon.
//!
//! Windows and macOS get the anchored card; Linux, where the shell draws
//! the tray menu and SNI gives no icon position, gets the window-popup
//! with its own title bar. Both are 360 wide and as tall as their content,
//! up to the height in [`Chrome::size`], past which the list scrolls.

use std::time::Duration;

use freya::prelude::*;
use freya::radio::use_radio;
use freya::tray::Rect as IconRect;
use freya::tray::dpi::PhysicalPosition;
use freya::winit::window::WindowLevel;
use uuid::Uuid;

use super::Tray;
use crate::library::{DeviceKey, now_secs};
use crate::services::app_window;
use crate::state::{AppChannel, AppState, Page};
use crate::theme::{Palette, radius, size};
use crate::ui::{Icon, divider, icon, text, use_interaction, use_palette};

mod cards;
mod model;
mod row;

use model::{EntryKind, PopupModel};

/// Device rows shown before the `+ N more…` line (Hick's law).
const MAX_ROWS: usize = 7;
/// Where the anchor sits along the card's width: the arrow of the
/// anchored card points at x 327.
const ANCHOR_X: f64 = 327.;
/// Gap between the icon and the card.
const ANCHOR_GAP: f64 = 8.;
/// Tallest the list grows before it scrolls, per chrome.
const WINDOW_LIST_MAX: f32 = 380.;
const ANCHORED_LIST_MAX: f32 = 340.;
/// An icon above this (logical px) sits in a top bar: open downwards.
const TOP_BAR: f64 = 200.;

/// Which shell the popup wears.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Chrome {
    /// Windows and macOS: the card anchored to the icon.
    Anchored,
    /// Linux: a small window with a title bar and a close button.
    Window,
}

impl Chrome {
    const fn current() -> Self {
        if cfg!(target_os = "linux") {
            Self::Window
        } else {
            Self::Anchored
        }
    }

    /// The window's width and its tallest height.
    const fn size(self) -> (f64, f64) {
        match self {
            Self::Anchored => (360., 480.),
            Self::Window => (360., 540.),
        }
    }
}

/// Where the user clicked the icon, in physical screen pixels.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Anchor {
    pub x: f64,
    pub y: f64,
    /// The icon's rectangle, when the platform reports it.
    pub icon: Option<(f64, f64, f64, f64)>,
}

impl Anchor {
    #[must_use]
    pub fn from_click(position: PhysicalPosition<f64>, rect: IconRect) -> Self {
        let icon = (rect.size.width > 0 && rect.size.height > 0).then(|| {
            (
                rect.position.x,
                rect.position.y,
                f64::from(rect.size.width),
                f64::from(rect.size.height),
            )
        });
        Self {
            x: position.x,
            y: position.y,
            icon,
        }
    }

    /// Whether the popup opens above the icon (a bottom panel).
    #[must_use]
    pub fn opens_upwards(self, scale: f64) -> bool {
        let top = match self.icon {
            Some((_, y, _, _)) => y,
            None => self.y,
        };
        top >= TOP_BAR * scale
    }

    /// Top-left corner of a `chrome` popup, in physical pixels. `None`
    /// when the platform reported no position (the window manager
    /// places it).
    #[must_use]
    pub fn place(self, chrome: Chrome, scale: f64) -> Option<(i32, i32)> {
        let (_, height) = chrome.size();
        let (center_x, top, bottom) = match self.icon {
            Some((x, y, w, h)) => (x + w / 2., y, y + h),
            None if self.x > 0. || self.y > 0. => (self.x, self.y, self.y),
            None => return None,
        };
        let left = center_x - ANCHOR_X * scale;
        let y = if top < TOP_BAR * scale {
            bottom + ANCHOR_GAP * scale
        } else {
            top - (height + ANCHOR_GAP) * scale
        };
        #[expect(
            clippy::cast_possible_truncation,
            reason = "screen coordinates fit in i32"
        )]
        Some((left.max(0.).round() as i32, y.max(0.).round() as i32))
    }
}

/// The popup window's configuration.
#[must_use]
pub fn window(anchor: Option<Anchor>, scale: f64) -> WindowConfig {
    let chrome = Chrome::current();
    let (width, height) = chrome.size();
    let position = anchor.and_then(|a| a.place(chrome, scale));
    // Opened above the icon, the card keeps its bottom edge there when it
    // shrinks to its content.
    let grows_up = anchor.is_some_and(|a| a.opens_upwards(scale));
    app_window(WindowConfig::new_app(PopupApp { chrome, grows_up }))
        .with_title("ferricast")
        .with_size(width, height)
        .with_background(Color::TRANSPARENT)
        .with_transparency(true)
        .with_decorations(false)
        .with_app_id("rs.sergioribera.ferricast.Tray")
        .with_window_attributes(move |attrs, _| {
            let attrs = attrs
                .with_window_level(WindowLevel::AlwaysOnTop)
                .with_resizable(false);
            match position {
                Some((x, y)) => attrs.with_position(PhysicalPosition::new(x, y)),
                None => attrs,
            }
        })
}

struct PopupApp {
    chrome: Chrome,
    grows_up: bool,
}

impl App for PopupApp {
    fn render(&self) -> impl IntoElement {
        let grows_up = self.grows_up;
        rect().expanded().child(Popup {
            chrome: self.chrome,
            on_height: Some(EventHandler::new(move |height| {
                fit_window(height, grows_up);
            })),
        })
    }
}

/// Size the popup window to `height` logical px of content; a popup
/// opened above its icon moves down by what it loses.
fn fit_window(height: f32, grows_up: bool) {
    use freya::winit::dpi::{LogicalSize, PhysicalPosition, Position, Size};
    Platform::get().with_window(Platform::window_id(), move |window| {
        let scale = window.scale_factor();
        let current = window.surface_size();
        let target = (f64::from(height) * scale).round();
        let change = target - f64::from(current.height);
        if change.abs() < 1. {
            return;
        }
        let width = f64::from(current.width) / scale;
        let _ = window.request_surface_size(Size::Logical(LogicalSize::new(
            width,
            f64::from(height),
        )));
        if grows_up && let Ok(at) = window.outer_position() {
            #[expect(
                clippy::cast_possible_truncation,
                reason = "a window height difference fits in i32"
            )]
            let y = at.y - change as i32;
            window.set_outer_position(Position::Physical(PhysicalPosition::new(at.x, y)));
        }
    });
}

#[derive(Clone, PartialEq)]
pub(crate) struct Popup {
    pub chrome: Chrome,
    /// Called with the content's height whenever it changes.
    pub on_height: Option<EventHandler<f32>>,
}

impl Component for Popup {
    fn render(&self) -> impl IntoElement {
        let p = use_palette();
        let devices = use_radio::<AppState, AppChannel>(AppChannel::Devices);
        let _streams = use_radio::<AppState, AppChannel>(AppChannel::Streaming);
        let _library = use_radio::<AppState, AppChannel>(AppChannel::Library);
        let _network = use_radio::<AppState, AppChannel>(AppChannel::Network);
        let expanded = use_state(|| None::<Uuid>);
        let mut show_all = use_state(|| false);
        let dismissed = use_state(Vec::<Uuid>::new);
        let menu_owner = use_state(|| None::<DeviceKey>);
        use_close_on_blur();

        let model = PopupModel::from_state(&devices.read(), now_secs());
        let fallback = model.live.iter().find_map(|e| match &e.kind {
            EntryKind::Live(info) => info
                .warning
                .clone()
                .filter(|_| e.id.is_some_and(|id| !dismissed.read().contains(&id)))
                .map(|w| (e.id, w)),
            _ => None,
        });
        let menu_open = menu_owner.read().is_some();
        let on_key = move |e: Event<KeyboardEventData>| match &e.key {
            Key::Named(NamedKey::Escape) if !menu_open => Tray::get().close_popup(),
            Key::Named(NamedKey::ArrowDown) => move_focus(true),
            Key::Named(NamedKey::ArrowUp) => move_focus(false),
            _ => {}
        };

        let body = body(
            &p,
            &model,
            Body {
                expanded,
                menu_owner,
                show_all: *show_all.read(),
                on_show_all: EventHandler::new(move |()| show_all.set(true)),
                fallback: fallback.map(|(id, warning)| fallback_toast(id, warning, dismissed)),
                chrome: self.chrome,
            },
        );

        let (title, chrome) = match self.chrome {
            Chrome::Anchored => (
                model.subtitle(*expanded.read(), fallback_is_shown(&model, &dismissed)),
                self.chrome,
            ),
            Chrome::Window => (model.window_header(), self.chrome),
        };

        let on_height = self.on_height.clone();
        let (_, max_height) = self.chrome.size();
        #[expect(
            clippy::cast_possible_truncation,
            reason = "the popup's height is a few hundred px"
        )]
        let max_height = max_height as f32;
        rect()
            .width(Size::fill())
            .max_height(Size::px(max_height))
            .on_sized(move |e: Event<SizedEventData>| {
                if let Some(handler) = &on_height {
                    handler.call(e.area.height());
                }
            })
            .background(Color::from(p.bg_surface))
            .border(crate::ui::stroke(p.border, p.card_stroke))
            .corner_radius(radius::LG)
            .overflow(Overflow::Clip)
            .font_family(crate::theme::SANS)
            .color(Color::from(p.fg_default))
            .on_global_key_down(on_key)
            .child(match chrome {
                Chrome::Anchored => anchored(&p, title, body).into_element(),
                Chrome::Window => windowed(&p, title, body).into_element(),
            })
    }
}

/// Whether the fallback toast is on screen (it drives the subtitle).
fn fallback_is_shown(model: &PopupModel, dismissed: &State<Vec<Uuid>>) -> bool {
    model.live.iter().any(|e| {
        matches!(&e.kind, EntryKind::Live(info) if info.warning.is_some())
            && e.id.is_some_and(|id| !dismissed.read().contains(&id))
    })
}

/// Close the popup when it loses focus, once it had it: on some
/// platforms a new window starts unfocused.
fn use_close_on_blur() {
    let mut had_focus = use_state(|| false);
    let window = Platform::get().current_window();
    use_side_effect(move || {
        let focused = *window.is_app_focused.read();
        if focused {
            had_focus.set_if_modified(true);
        } else if *had_focus.peek() {
            Tray::get().close_popup();
        }
    });
}

fn move_focus(forward: bool) {
    let movement = AccessibilityFocusMovement::OutsideGroup;
    Platform::get()
        .current_window()
        .send(WindowCommand::FocusAccessibilityNode(if forward {
            AccessibilityFocusStrategy::Forward(movement)
        } else {
            AccessibilityFocusStrategy::Backward(movement)
        }));
}

/// Windows and macOS: brand, state line, body, footer links.
fn anchored(p: &Palette, subtitle: String, body: ScrollView) -> Rect {
    rect()
        .width(Size::fill())
        .padding(Gaps::new(14., 16., 14., 16.))
        .child(text("ferricast", size::BODY_LG, p.fg_default))
        .child(text(subtitle, size::CAPTION, p.fg_muted).margin(Gaps::new(2., 0., 0., 0.)))
        .child(divider(p).margin(Gaps::new(13., 0., 0., 0.)))
        .child(
            rect()
                .width(Size::fill())
                .margin(Gaps::new(11., 0., 0., 0.))
                .child(body),
        )
        .child(divider(p).margin(Gaps::new(12., 0., 0., 0.)))
        .child(footer("Open window").margin(Gaps::new(11., 0., 0., 0.)))
}

/// Linux: title bar with ×, device count, body, footer under the list.
fn windowed(p: &Palette, header: String, body: ScrollView) -> Rect {
    rect()
        .width(Size::fill())
        .child(TitleBar)
        .child(
            rect()
                .width(Size::fill())
                .padding(Gaps::new(16., 16., 14., 16.))
                .child(text(header, size::LABEL, p.fg_muted))
                .child(divider(p).margin(Gaps::new(9., 0., 0., 0.)))
                .child(
                    rect()
                        .width(Size::fill())
                        .margin(Gaps::new(15., 0., 0., 0.))
                        .child(body),
                )
                .child(divider(p).margin(Gaps::new(16., 0., 0., 0.)))
                .child(footer("Open main window").margin(Gaps::new(11., 0., 0., 0.))),
        )
}

/// The 36 px bar of the Linux window: name, drag area, close button.
#[derive(Clone, Copy, PartialEq)]
struct TitleBar;

impl Component for TitleBar {
    fn render(&self) -> impl IntoElement {
        let p = use_palette();
        let interaction = use_interaction();
        let close = interaction.attach(
            rect()
                .width(Size::px(24.))
                .height(Size::px(24.))
                .corner_radius(radius::XS)
                .maybe(interaction.hovered(), |el| {
                    el.background(Color::from(p.bg_surface_alt))
                })
                .center()
                .maybe(interaction.keyboard_focused(), |el| {
                    el.border(crate::ui::stroke(p.focus_ring, 2.))
                })
                .child(icon(
                    Icon::Close,
                    14.,
                    if interaction.hovered() {
                        p.fg_default
                    } else {
                        p.fg_muted
                    },
                )),
            true,
            AccessibilityRole::Button,
            Some(EventHandler::new(|()| Tray::get().close_popup())),
        );
        rect()
            .width(Size::fill())
            .height(Size::px(36.))
            .background(Color::from(p.bg_canvas))
            .padding(Gaps::new(0., 8., 0., 16.))
            .horizontal()
            .content(Content::Flex)
            .cross_align(Alignment::Center)
            .window_drag()
            .child(
                rect()
                    .width(Size::flex(1.))
                    .child(text("ferricast", size::LABEL, p.fg_default)),
            )
            .child(close)
    }
}

/// Settings on the left, the window link on the right.
fn footer(open: &'static str) -> Rect {
    rect()
        .width(Size::fill())
        .horizontal()
        .content(Content::Flex)
        .child(FooterLink {
            label: "Settings",
            icon: Icon::Settings,
            target: Some(Page::Settings),
        })
        .child(rect().width(Size::flex(1.)))
        .child(FooterLink {
            label: open,
            icon: Icon::ExternalLink,
            target: None,
        })
}

/// A footer text link: Settings opens the window on Settings, the other
/// one just brings the window up.
#[derive(Clone, Copy, PartialEq)]
struct FooterLink {
    label: &'static str,
    icon: Icon,
    target: Option<Page>,
}

impl Component for FooterLink {
    fn render(&self) -> impl IntoElement {
        let p = use_palette();
        let interaction = use_interaction();
        let target = self.target;
        let color = if interaction.hovered() || interaction.keyboard_focused() {
            p.fg_default
        } else {
            p.fg_muted
        };
        interaction.attach(
            rect()
                .horizontal()
                .cross_align(Alignment::Center)
                .spacing(6.)
                .maybe(interaction.keyboard_focused(), |el| {
                    el.border(crate::ui::stroke(p.focus_ring, 2.))
                })
                .child(icon(self.icon, 14., color))
                .child(text(self.label, size::CAPTION, color)),
            true,
            AccessibilityRole::Link,
            Some(EventHandler::new(move |()| match target {
                Some(page) => Tray::get().open_page(page),
                None => Tray::get().show_main_window(),
            })),
        )
    }
}

/// Popup state the body needs.
struct Body {
    expanded: State<Option<Uuid>>,
    menu_owner: State<Option<DeviceKey>>,
    show_all: bool,
    on_show_all: EventHandler<()>,
    fallback: Option<Element>,
    pub chrome: Chrome,
}

/// The list: offline or searching card, live sessions, nearby devices,
/// paired ones not around.
fn body(p: &Palette, model: &PopupModel, state: Body) -> ScrollView {
    let Body {
        expanded,
        menu_owner,
        show_all,
        on_show_all,
        fallback,
        chrome,
    } = state;
    let mut children: Vec<Element> = Vec::new();
    if model.interfaces.is_empty() {
        children.push(cards::Offline.into_element());
    } else if model.is_empty() {
        children.push(
            cards::Searching {
                paused: model.discovery_paused,
                interfaces: model.interfaces.join(", "),
                since: model.searching_since,
            }
            .into_element(),
        );
    }

    let mut budget = if show_all { usize::MAX } else { MAX_ROWS };
    for entry in &model.live {
        children.push(match &entry.kind {
            EntryKind::Starting { started_at } => cards::Negotiating {
                entry: entry.clone(),
                started_at: *started_at,
            }
            .into_element(),
            EntryKind::Live(info) if entry.id.is_some() && *expanded.read() == entry.id => {
                cards::LiveCard {
                    entry: entry.clone(),
                    info: (**info).clone(),
                    expanded,
                }
                .into_element()
            }
            _ => {
                budget = budget.saturating_sub(1);
                row::DeviceRow::new(entry.clone(), menu_owner, expanded).into_element()
            }
        });
    }

    let rows: Vec<_> = model.nearby.iter().chain(&model.paired).collect();
    let hidden = rows.len().saturating_sub(budget);
    let visible = rows.len() - hidden;
    let nearby_shown = model.nearby.len().min(visible);
    if nearby_shown > 0 && !model.live.is_empty() {
        children.push(section("NEARBY", p, 8.));
    }
    children.extend(
        model
            .nearby
            .iter()
            .take(nearby_shown)
            .map(|entry| row::DeviceRow::new(entry.clone(), menu_owner, expanded).into_element()),
    );
    let paired_shown = visible - nearby_shown;
    if paired_shown > 0 {
        children.push(section(
            "PAIRED RECENTLY",
            p,
            if children.is_empty() { 0. } else { 8. },
        ));
        children.extend(
            model.paired.iter().take(paired_shown).map(|entry| {
                row::DeviceRow::new(entry.clone(), menu_owner, expanded).into_element()
            }),
        );
    }
    if hidden > 0 {
        children.push(
            cards::MoreLink {
                hidden,
                on_press: on_show_all,
            }
            .into_element(),
        );
    }
    if model.live.is_empty() && model.nearby.len() == 1 && model.paired.is_empty() {
        children.push(
            text("Press enter or click to cast.", size::CAPTION, p.fg_muted)
                .margin(Gaps::new(8., 0., 0., 0.))
                .into_element(),
        );
    }

    children.extend(fallback);
    ScrollView::new()
        .width(Size::fill())
        .height(Size::auto())
        .max_height(Size::px(match chrome {
            Chrome::Anchored => ANCHORED_LIST_MAX,
            Chrome::Window => WINDOW_LIST_MAX,
        }))
        .scroll_with_arrows(false)
        .spacing(8.)
        .children(children)
}

/// `NEARBY`, `PAIRED RECENTLY`: subtle capitals, `top` px under what
/// comes before them (on top of the list's spacing).
fn section(label: &'static str, p: &Palette, top: f32) -> Element {
    // Inset like the rows' content, under their avatars.
    text(label, size::MICRO, p.fg_subtle)
        .margin(Gaps::new(top, 0., 0., 8.))
        .into_element()
}

/// The codec-fallback toast, from the stream's latest warning.
fn fallback_toast(id: Option<Uuid>, warning: String, dismissed: State<Vec<Uuid>>) -> Element {
    let (message, detail) = match warning.split_once(" — ") {
        Some((message, detail)) => (message.to_owned(), Some(detail.to_owned())),
        None => (warning, None),
    };
    cards::FallbackToast {
        id,
        message,
        detail,
        dismissed,
    }
    .into_element()
}

/// A counter bumped every second, so a card's clock re-renders.
fn use_ticker() -> u64 {
    let mut tick = use_state(|| 0_u64);
    use_hook(move || {
        spawn(async move {
            loop {
                tokio::time::sleep(Duration::from_secs(1)).await;
                *tick.write() += 1;
            }
        });
    });
    *tick.read()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn bottom_tray_opens_the_card_above_the_icon() {
        let anchor = Anchor {
            x: 0.,
            y: 0.,
            icon: Some((1800., 1040., 24., 40.)),
        };
        let (x, y) = anchor.place(Chrome::Anchored, 1.).expect("icon rect");
        assert_eq!(x, 1812 - 327);
        assert_eq!(y, 1040 - 480 - 8);
    }

    #[test]
    fn top_bar_opens_the_card_below_the_icon() {
        let anchor = Anchor {
            x: 0.,
            y: 0.,
            icon: Some((1500., 0., 22., 24.)),
        };
        let (_, y) = anchor.place(Chrome::Anchored, 2.).expect("icon rect");
        assert_eq!(y, 24 + 16);
    }

    #[test]
    fn no_position_leaves_placement_to_the_window_manager() {
        let anchor = Anchor {
            x: 0.,
            y: 0.,
            icon: None,
        };
        assert_eq!(anchor.place(Chrome::Window, 1.), None);
    }
}
