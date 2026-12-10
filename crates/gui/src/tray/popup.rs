//! The rich tray popup: a frameless, always-on-top window near the icon.
//!
//! Windows and macOS get the anchored card (360 × 480); Linux, where the
//! shell draws the tray menu and SNI gives no icon position, gets the
//! window-popup with its own title bar (360 × 540).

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
use crate::ui::{divider, text, use_interaction, use_palette};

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
/// Tallest the Linux window's list grows before it scrolls.
const WINDOW_LIST_MAX: f32 = 380.;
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
    app_window(WindowConfig::new_app(PopupApp { chrome }))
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
    pub chrome: Chrome,
}

impl App for PopupApp {
    fn render(&self) -> impl IntoElement {
        Popup {
            chrome: self.chrome,
        }
    }
}

#[derive(Clone, Copy, PartialEq)]
pub(crate) struct Popup {
    pub chrome: Chrome,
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

        rect()
            .expanded()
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
        .expanded()
        .padding(Gaps::new(14., 16., 14., 16.))
        .content(Content::Flex)
        .child(text("ferricast", size::BODY_LG, p.fg_default))
        .child(text(subtitle, size::CAPTION, p.fg_muted).margin(Gaps::new(2., 0., 0., 0.)))
        .child(divider(p).margin(Gaps::new(13., 0., 0., 0.)))
        .child(
            rect()
                .width(Size::fill())
                .height(Size::flex(1.))
                .margin(Gaps::new(11., 0., 0., 0.))
                .child(body),
        )
        .child(divider(p).margin(Gaps::new(8., 0., 0., 0.)))
        .child(footer("⚙  Settings", "↗  Open window", 188.).margin(Gaps::new(11., 0., 0., 0.)))
}

/// Linux: title bar with ×, device count, body, footer under the list.
fn windowed(p: &Palette, header: String, body: ScrollView) -> Rect {
    rect()
        .expanded()
        .child(TitleBar)
        .child(
            rect()
                .width(Size::fill())
                .height(Size::flex(1.))
                .padding(Gaps::new(16., 16., 14., 16.))
                .content(Content::Flex)
                .child(text(header, size::LABEL, p.fg_muted))
                .child(divider(p).margin(Gaps::new(9., 0., 0., 0.)))
                .child(
                    rect()
                        .width(Size::fill())
                        .margin(Gaps::new(15., 0., 0., 0.))
                        .child(body),
                )
                .child(divider(p).margin(Gaps::new(20., 0., 0., 0.)))
                .child(
                    footer("⚙ Settings", "↗ Open main window", 180.)
                        .margin(Gaps::new(11., 0., 0., 0.)),
                ),
        )
        .content(Content::Flex)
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
                .width(Size::px(20.))
                .height(Size::px(16.))
                .corner_radius(radius::XS)
                .background(Color::from(p.bg_surface_alt))
                .center()
                .maybe(interaction.keyboard_focused(), |el| {
                    el.border(crate::ui::stroke(p.focus_ring, 2.))
                })
                .child(text(
                    "×",
                    size::BODY,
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
            .padding(Gaps::new(10., 20., 0., 16.))
            .horizontal()
            .content(Content::Flex)
            .window_drag()
            .child(
                rect()
                    .width(Size::flex(1.))
                    .child(text("ferricast", size::LABEL, p.fg_default)),
            )
            .child(close)
    }
}

fn footer(settings: &'static str, open: &'static str, first_width: f32) -> Rect {
    rect()
        .width(Size::fill())
        .horizontal()
        .child(rect().width(Size::px(first_width)).child(FooterLink {
            label: settings,
            target: Some(Page::Settings),
        }))
        .child(FooterLink {
            label: open,
            target: None,
        })
}

/// A footer text link: Settings opens the window on Settings, the other
/// one just brings the window up.
#[derive(Clone, Copy, PartialEq)]
struct FooterLink {
    label: &'static str,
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
                .maybe(interaction.keyboard_focused(), |el| {
                    el.border(crate::ui::stroke(p.focus_ring, 2.))
                })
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
        children.push(section("NEARBY", p, 20.));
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
            if children.is_empty() { 0. } else { 20. },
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
    let scroll = ScrollView::new()
        .width(Size::fill())
        .scroll_with_arrows(false)
        .spacing(8.)
        .children(children);
    match chrome {
        Chrome::Anchored => scroll.height(Size::fill()),
        // The Linux window keeps its footer right under the list.
        Chrome::Window => scroll
            .height(Size::auto())
            .max_height(Size::px(WINDOW_LIST_MAX)),
    }
}

/// `NEARBY`, `PAIRED RECENTLY`: 10 px subtle capitals, 4 px above the
/// next row.
fn section(label: &'static str, p: &Palette, top: f32) -> Element {
    // An 8 px slot plus the list's 8 px spacing puts the next row 16 px
    // below the label's top; the label overflows the slot.
    rect()
        .height(Size::px(8.))
        .margin(Gaps::new(top - 8., 0., 0., 0.))
        .child(text(label, size::MICRO, p.fg_subtle))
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
