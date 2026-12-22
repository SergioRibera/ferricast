//! The main window: sidebar, the page it selects, and the toast stack.
//!
//! The title bar is the OS's own.

use std::time::Duration;

use freya::prelude::*;
use freya::radio::use_radio;

use crate::state::{AppChannel, AppState, NoticeAction, NoticeLevel, Page, StreamStatus};
use crate::theme::{Palette, size};
use crate::ui::{Icon, Toast, ToastTone, icon, text, use_interaction, use_palette};

mod activity;
mod devices;
mod onboarding;
mod protocols;
pub(crate) mod settings;

pub use devices::DevicesPage;
pub use devices::manual::restore as restore_manual_devices;
#[cfg(test)]
pub(crate) use settings::codecs::inventory as codecs_inventory;

/// Width of the sidebar, its right rule included.
pub const SIDEBAR_WIDTH: f32 = 220.;
/// Width of the sidebar folded to its icons.
const RAIL_WIDTH: f32 = 64.;
/// Inset of every page from the content edges, at the sides per room.
const PAGE_TOP: f32 = 24.;
/// The brand mark the folded sidebar wears instead of the name, inked
/// `#1C1814`.
const BRAND_MARK: &str = include_str!(concat!(
    env!("CARGO_MANIFEST_DIR"),
    "/../../assets/brand/symbol/ferricast-symbol.svg"
));
/// The window width under which the sidebar folds to its icons.
const COMPACT_BELOW: f32 = 860.;
/// How long a toast stays.
const TOAST_FOR: Duration = Duration::from_secs(4);
/// How long a toast with an action stays.
const ACTION_TOAST_FOR: Duration = Duration::from_secs(12);

/// How much width the main window has.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Room {
    /// The sidebar shows its labels.
    Regular,
    /// The sidebar folds to an icon rail.
    Compact,
}

impl Room {
    /// The room of the window this component renders in.
    #[must_use]
    pub fn current() -> Self {
        let width = Platform::get().current_window().root_size.read().width;
        if width < COMPACT_BELOW {
            Self::Compact
        } else {
            Self::Regular
        }
    }

    /// Inset of a page's content from the window's sides.
    #[must_use]
    pub const fn side(self) -> f32 {
        match self {
            Self::Regular => 32.,
            Self::Compact => 24.,
        }
    }

    /// Inset of every page from the content edges.
    #[must_use]
    pub const fn page_padding(self) -> Gaps {
        Gaps::new(PAGE_TOP, self.side(), PAGE_TOP, self.side())
    }
}

#[derive(Clone, Copy, PartialEq)]
pub struct MainWindow;

impl Component for MainWindow {
    fn render(&self) -> impl IntoElement {
        let p = use_palette();
        let mut nav = use_radio::<AppState, AppChannel>(AppChannel::Navigation);
        let library = use_radio::<AppState, AppChannel>(AppChannel::Library);
        let page = nav.read().page;
        let onboarded = library.read().library.onboarded;

        let on_key = move |e: Event<KeyboardEventData>| {
            let mods = e.modifiers;
            if !(mods.ctrl() || mods.meta()) {
                return;
            }
            let target = match &e.key {
                Key::Character(c) if c == "1" => Some(Page::Devices),
                Key::Character(c) if c == "2" => Some(Page::Protocols),
                Key::Character(c) if c == "3" => Some(Page::Activity),
                Key::Character(c) if c == "4" || c == "," => Some(Page::Settings),
                _ => None,
            };
            if let Some(target) = target {
                nav.write().page = target;
            }
        };

        rect()
            .expanded()
            .background(Color::from(p.bg_canvas))
            .font_family(crate::theme::SANS)
            .color(Color::from(p.fg_default))
            .on_global_key_down(on_key)
            .child(if onboarded {
                rect()
                    .expanded()
                    .horizontal()
                    .content(Content::Flex)
                    .child(Sidebar)
                    .child(
                        rect()
                            .width(Size::flex(1.))
                            .height(Size::fill())
                            .child(match page {
                                Page::Devices => DevicesPage.into_element(),
                                Page::Protocols => protocols::ProtocolsPage.into_element(),
                                Page::Activity => activity::ActivityPage.into_element(),
                                Page::Settings => settings::SettingsPage.into_element(),
                            }),
                    )
            } else {
                rect().expanded().child(onboarding::Onboarding)
            })
            .child(ToastStack)
    }
}

/// Left navigation: brand, the four pages, the listening status.
#[derive(Clone, Copy, PartialEq)]
struct Sidebar;

impl Component for Sidebar {
    fn render(&self) -> impl IntoElement {
        let p = use_palette();
        let nav = use_radio::<AppState, AppChannel>(AppChannel::Navigation);
        let devices = use_radio::<AppState, AppChannel>(AppChannel::Devices);
        let streams = use_radio::<AppState, AppChannel>(AppChannel::Streaming);
        let receiver = use_radio::<AppState, AppChannel>(AppChannel::Receiver);
        let network = use_radio::<AppState, AppChannel>(AppChannel::Network);
        let settings = use_radio::<AppState, AppChannel>(AppChannel::Settings);
        let protocols = settings
            .read()
            .settings
            .as_ref()
            .map_or(0, crate::live::enabled_senders);

        let page = nav.read().page;
        let device_count = devices.read().devices.len();
        let casting = streams
            .read()
            .streams
            .values()
            .filter(|s| s.status == StreamStatus::Streaming)
            .count();
        let sessions = casting + receiver.read().receiver.live.len();
        let interfaces = network.read().network.interfaces.join(", ");
        let count_of = |target: Page| match target {
            Page::Devices => Some(device_count),
            Page::Protocols => Some(protocols),
            Page::Activity | Page::Settings => None,
        };

        if Room::current() == Room::Compact {
            return rail(&p, page, count_of);
        }

        rect()
            .width(Size::px(SIDEBAR_WIDTH))
            .height(Size::fill())
            .background(Color::from(p.bg_canvas))
            .horizontal()
            .content(Content::Flex)
            .child(
                rect()
                    .width(Size::flex(1.))
                    .height(Size::fill())
                    .padding(Gaps::new(20., 12., 20., 12.))
                    .content(Content::Flex)
                    .child(
                        rect()
                            .padding(Gaps::new(0., 0., 0., 8.))
                            .spacing(2.)
                            .child(text("ferricast", size::BODY_LG, p.fg_default))
                            .child(text("cast hub", size::CAPTION, p.fg_muted)),
                    )
                    .child(
                        rect()
                            .margin(Gaps::new(34., 0., 0., 0.))
                            .spacing(8.)
                            .children(Page::ALL.into_iter().map(|target| {
                                NavRow {
                                    page: target,
                                    active: target == page,
                                    count: count_of(target),
                                }
                                .into_element()
                            })),
                    )
                    .child(rect().height(Size::flex(1.)))
                    .child(
                        rect()
                            .padding(Gaps::new(0., 0., 0., 8.))
                            .spacing(2.)
                            .child(text(
                                if interfaces.is_empty() {
                                    "No network interface".to_owned()
                                } else {
                                    format!("Listening on {interfaces}")
                                },
                                size::CAPTION,
                                p.fg_muted,
                            ))
                            .child(text(
                                match sessions {
                                    0 => "no sessions".to_owned(),
                                    1 => "1 session".to_owned(),
                                    n => format!("{n} sessions"),
                                },
                                size::CAPTION,
                                p.fg_subtle,
                            )),
                    ),
            )
            .child(
                rect()
                    .width(Size::px(1.))
                    .height(Size::fill())
                    .background(Color::from(p.border)),
            )
    }
}

#[derive(Clone, Copy, PartialEq)]
struct NavRow {
    page: Page,
    active: bool,
    count: Option<usize>,
}

impl Component for NavRow {
    fn render(&self) -> impl IntoElement {
        let p = use_palette();
        let interaction = use_interaction();
        let mut nav = use_radio::<AppState, AppChannel>(AppChannel::Navigation);
        let target = self.page;
        let bg = if self.active || interaction.hovered() {
            p.bg_surface_alt
        } else {
            p.bg_canvas
        };
        let fg = if self.active {
            p.fg_default
        } else {
            p.fg_muted
        };
        let el = rect()
            .width(Size::fill())
            .height(Size::px(36.))
            .corner_radius(crate::theme::radius::SM)
            .background(Color::from(bg))
            .padding(Gaps::new(0., 16., 0., 12.))
            .horizontal()
            .content(Content::Flex)
            .cross_align(Alignment::Center)
            .maybe(interaction.keyboard_focused(), |el| {
                el.border(crate::ui::stroke(p.focus_ring, 2.))
            })
            .child(
                rect()
                    .width(Size::flex(1.))
                    .child(text(target.label(), size::BODY, fg)),
            )
            .maybe_child(
                self.count
                    .map(|n| text(n.to_string(), size::CAPTION, p.fg_muted)),
            );
        interaction.attach(
            el,
            true,
            AccessibilityRole::Tab,
            Some(EventHandler::new(move |()| nav.write().page = target)),
        )
    }
}

/// The sidebar folded to its icons: the brand mark, then one button per
/// page, dotted when the page has something to count.
fn rail(p: &Palette, page: Page, count_of: impl Fn(Page) -> Option<usize>) -> Rect {
    rect()
        .width(Size::px(RAIL_WIDTH))
        .height(Size::fill())
        .background(Color::from(p.bg_canvas))
        .horizontal()
        .content(Content::Flex)
        .child(
            rect()
                .width(Size::flex(1.))
                .height(Size::fill())
                .padding(Gaps::new(20., 10., 20., 10.))
                .spacing(8.)
                .cross_align(Alignment::Center)
                .child(
                    SvgViewer::new(brand_mark(p.fg_default))
                        .show_loader(false)
                        .width(Size::px(28.))
                        .height(Size::px(28.)),
                )
                .child(rect().height(Size::px(14.)))
                .children(Page::ALL.into_iter().map(|target| {
                    RailButton {
                        page: target,
                        active: target == page,
                        badge: count_of(target).filter(|n| *n > 0),
                    }
                    .into_element()
                })),
        )
        .child(
            rect()
                .width(Size::px(1.))
                .height(Size::fill())
                .background(Color::from(p.border)),
        )
}

/// The brand mark inked in `ink`.
fn brand_mark(ink: crate::theme::Rgb) -> (String, bytes::Bytes) {
    let crate::theme::Rgb(r, g, b) = ink;
    let ink = format!("#{r:02X}{g:02X}{b:02X}");
    let svg = BRAND_MARK.replace("#1C1814", &ink);
    (format!("ferricast-symbol-{ink}"), bytes::Bytes::from(svg))
}

/// A page's glyph on the folded sidebar.
const fn page_icon(page: Page) -> Icon {
    match page {
        Page::Devices => Icon::Cast,
        Page::Protocols => Icon::Protocols,
        Page::Activity => Icon::Activity,
        Page::Settings => Icon::Settings,
    }
}

/// One page on the folded sidebar: its icon, a dot when it has something
/// to count, its name for assistive tech.
#[derive(Clone, Copy, PartialEq)]
struct RailButton {
    page: Page,
    active: bool,
    badge: Option<usize>,
}

impl Component for RailButton {
    fn render(&self) -> impl IntoElement {
        let p = use_palette();
        let interaction = use_interaction();
        let mut nav = use_radio::<AppState, AppChannel>(AppChannel::Navigation);
        let target = self.page;
        let bg = if self.active || interaction.hovered() {
            p.bg_surface_alt
        } else {
            p.bg_canvas
        };
        let fg = if self.active {
            p.fg_default
        } else {
            p.fg_muted
        };
        let el = rect()
            .width(Size::px(40.))
            .height(Size::px(40.))
            .corner_radius(crate::theme::radius::SM)
            .background(Color::from(bg))
            .center()
            .a11y_alt(target.label())
            .maybe(interaction.keyboard_focused(), |el| {
                el.border(crate::ui::stroke(p.focus_ring, 2.))
            })
            .child(icon(page_icon(target), 18., fg))
            .maybe_child(self.badge.map(|_| {
                crate::ui::dot(p.accent, 6.).position(Position::new_absolute().top(7.).right(7.))
            }));
        interaction.attach(
            el,
            true,
            AccessibilityRole::Tab,
            Some(EventHandler::new(move |()| nav.write().page = target)),
        )
    }
}

/// Page title (`Devices`, `Activity`, `Settings`) and the line under it.
pub fn page_header(p: &Palette, title: &'static str, subtitle: Option<String>) -> Rect {
    rect()
        .width(Size::fill())
        .spacing(3.)
        .child(text(title, size::H1, p.fg_default))
        .maybe_child(subtitle.map(|s| crate::ui::paragraph_text(s, size::BODY, p.fg_muted)))
}

/// Toasts stacked in the bottom-right corner; each leaves after 4 s.
#[derive(Clone, Copy, PartialEq)]
struct ToastStack;

impl Component for ToastStack {
    fn render(&self) -> impl IntoElement {
        let notices = use_radio::<AppState, AppChannel>(AppChannel::Notices);
        let list = notices.read().notices.clone();
        rect()
            .position(Position::new_absolute().right(24.).bottom(24.))
            .layer(Layer::Overlay)
            .spacing(8.)
            .children(list.into_iter().map(|n| {
                rect()
                    .key(n.id)
                    .child(ToastItem {
                        id: n.id,
                        tone: match n.level {
                            NoticeLevel::Info => ToastTone::Info,
                            NoticeLevel::Warning => ToastTone::Warn,
                            NoticeLevel::Error => ToastTone::Error,
                        },
                        text: if n.repeats > 1 {
                            format!("{} (×{})", n.text, n.repeats)
                        } else {
                            n.text
                        },
                        action: n.action,
                    })
                    .into_element()
            }))
    }
}

#[derive(Clone, PartialEq)]
struct ToastItem {
    id: u64,
    tone: ToastTone,
    text: String,
    action: Option<NoticeAction>,
}

impl Component for ToastItem {
    fn render(&self) -> impl IntoElement {
        let mut notices = use_radio::<AppState, AppChannel>(AppChannel::Notices);
        let id = self.id;
        // A toast with something to do stays long enough to do it.
        let shown_for = if self.action.is_some() {
            ACTION_TOAST_FOR
        } else {
            TOAST_FOR
        };
        use_hook(move || {
            spawn(async move {
                tokio::time::sleep(shown_for).await;
                notices.write().dismiss(id);
            });
        });
        let toast = Toast::new(self.tone, self.text.clone());
        match self.action.clone() {
            Some(action) => toast.action(action.label, move |()| {
                for target in &action.open {
                    if let Err(e) = open::that_detached(target) {
                        tracing::warn!(%target, "open: {e}");
                    }
                }
                notices.write().dismiss(id);
            }),
            None => toast.action("Dismiss", move |()| {
                notices.write().dismiss(id);
            }),
        }
    }
}
