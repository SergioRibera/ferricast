//! Settings page: title, the subtitle slot, the pill tab bar and the
//! selected tab, scrolling when it is taller than the window.

use freya::prelude::*;
use freya::radio::use_radio;

use crate::config::Settings;
use crate::services::Services;
use crate::state::{AppChannel, AppState, SettingsTab};
use crate::theme::{Palette, radius, size};
use crate::ui::{paragraph_text, stroke, text, use_interaction, use_palette};

mod about;
mod capture;
pub(crate) mod codecs;
mod general;
mod gpu;
pub(crate) mod permissions;
pub mod protocols;
pub(crate) mod receiver;

/// Gap between the separator under the tabs and the tab content.
const CONTENT_TOP: f32 = 39.;

#[derive(Clone, Copy, PartialEq)]
pub struct SettingsPage;

impl Component for SettingsPage {
    fn render(&self) -> impl IntoElement {
        let p = use_palette();
        let nav = use_radio::<AppState, AppChannel>(AppChannel::Navigation);
        let tab = nav.read().settings_tab;
        let subtitles = use_future(|| async { Subtitles::load().await });
        let subtitle = subtitles.read().ok().and_then(|s| s.of(tab));
        let side = super::Room::current().side();

        rect()
            .expanded()
            .child(
                rect()
                    .width(Size::fill())
                    .padding(Gaps::new(24., side, 0., side))
                    .child(text("Settings", size::H1, p.fg_default))
                    .child(
                        rect()
                            .width(Size::fill())
                            .height(Size::px(19.))
                            .maybe_child(subtitle.map(|s| text(s, size::LABEL, p.fg_muted))),
                    )
                    .child(TabBar { active: tab }),
            )
            .child(
                rect()
                    .width(Size::fill())
                    .margin(Gaps::new(4., 0., 0., 0.))
                    .height(Size::px(1.))
                    .background(Color::from(p.border)),
            )
            .child(
                ScrollView::new()
                    .width(Size::fill())
                    .height(Size::flex(1.))
                    .child(
                        rect()
                            .width(Size::fill())
                            .padding(Gaps::new(CONTENT_TOP, side, 24., side))
                            .child(match tab {
                                SettingsTab::General => general::GeneralTab.into_element(),
                                SettingsTab::Protocols => protocols::ProtocolsTab.into_element(),
                                SettingsTab::Codecs => codecs::CodecsTab.into_element(),
                                SettingsTab::Capture => capture::CaptureTab.into_element(),
                                SettingsTab::Gpu => gpu::GpuTab.into_element(),
                                SettingsTab::Receiver => receiver::ReceiverTab.into_element(),
                                SettingsTab::Permissions => {
                                    permissions::PermissionsTab.into_element()
                                }
                                SettingsTab::About => about::AboutTab.into_element(),
                            }),
                    ),
            )
    }
}

/// The line under the title, per tab, from what this build and
/// this machine have.
#[derive(Clone, Debug, Default, PartialEq)]
struct Subtitles {
    protocols: String,
    codecs: String,
    capture: String,
    gpu: String,
}

impl Subtitles {
    async fn load() -> Self {
        let inventory = codecs::inventory().await;
        let gpus = tokio::task::spawn_blocking(ferricast::StreamManager::gpus)
            .await
            .map(|g| g.len())
            .unwrap_or_default();
        let gpu = match gpus {
            0 => "No GPU found; codecs run on the processor.".to_owned(),
            1 => "1 GPU found.".to_owned(),
            n => format!("{n} GPUs found. Pick the one casts encode and decode on."),
        };
        Self {
            protocols: protocols::subtitle(),
            codecs: inventory.summary(),
            capture: capture::subtitle(),
            gpu,
        }
    }

    fn of(&self, tab: SettingsTab) -> Option<String> {
        match tab {
            SettingsTab::Protocols => Some(self.protocols.clone()),
            SettingsTab::Codecs => Some(self.codecs.clone()),
            SettingsTab::Capture => Some(self.capture.clone()),
            SettingsTab::Gpu => Some(self.gpu.clone()),
            SettingsTab::General
            | SettingsTab::Receiver
            | SettingsTab::Permissions
            | SettingsTab::About => None,
        }
    }
}

/// The pill tabs. The bar takes focus as one stop; Left/Right (and
/// Home/End) move between tabs, like a native tab list.
#[derive(Clone, Copy, PartialEq)]
struct TabBar {
    active: SettingsTab,
}

impl Component for TabBar {
    fn render(&self) -> impl IntoElement {
        let interaction = use_interaction();
        let mut nav = use_radio::<AppState, AppChannel>(AppChannel::Navigation);
        let active = self.active;
        let focused = interaction.keyboard_focused();
        let index = SettingsTab::ALL
            .iter()
            .position(|t| *t == active)
            .unwrap_or_default();

        let on_key = move |e: Event<KeyboardEventData>| {
            let last = SettingsTab::ALL.len() - 1;
            let target = match e.key {
                Key::Named(NamedKey::ArrowRight) => Some(if index == last { 0 } else { index + 1 }),
                Key::Named(NamedKey::ArrowLeft) => Some(if index == 0 { last } else { index - 1 }),
                Key::Named(NamedKey::Home) => Some(0),
                Key::Named(NamedKey::End) => Some(last),
                _ => None,
            };
            if let Some(target) = target {
                e.stop_propagation();
                nav.write().settings_tab = SettingsTab::ALL[target];
            }
        };

        // Tabs that do not fit on one line wrap to the next.
        rect()
            .width(Size::fill())
            .horizontal()
            .content(Content::wrap_spacing(6.))
            .margin(Gaps::new(0., 0., 0., -10.))
            .spacing(match super::Room::current() {
                super::Room::Regular => 16.,
                super::Room::Compact => 4.,
            })
            .a11y_id(interaction.a11y)
            .a11y_role(AccessibilityRole::TabList)
            .a11y_focusable(true)
            .on_key_down(on_key)
            .children(SettingsTab::ALL.into_iter().map(|tab| {
                TabPill {
                    tab,
                    active: tab == active,
                    focus_ring: focused && tab == active,
                }
                .into_element()
            }))
    }
}

#[derive(Clone, Copy, PartialEq)]
struct TabPill {
    tab: SettingsTab,
    active: bool,
    focus_ring: bool,
}

impl Component for TabPill {
    fn render(&self) -> impl IntoElement {
        let p = use_palette();
        let mut hovering = use_state(|| false);
        let mut nav = use_radio::<AppState, AppChannel>(AppChannel::Navigation);
        let tab = self.tab;
        let fg = if self.active || *hovering.read() {
            p.fg_default
        } else {
            p.fg_muted
        };
        rect()
            .height(Size::px(28.))
            .padding(Gaps::new(0., 16., 0., 16.))
            .corner_radius(radius::PILL)
            .center()
            .maybe(self.active, |el| {
                el.background(Color::from(p.bg_surface_alt))
            })
            .maybe(self.focus_ring, |el| el.border(stroke(p.focus_ring, 2.)))
            .cursor(CursorIcon::Pointer)
            .on_pointer_over(move |_| hovering.set_if_modified(true))
            .on_pointer_out(move |_| hovering.set_if_modified(false))
            .on_press(move |_| nav.write().settings_tab = tab)
            .child(text(tab.label(), size::BODY, fg))
    }
}

// --- Shared pieces of the tabs -------------------------------------------

/// Change the persisted settings, save them and apply the change to the
/// running process.
pub(crate) fn edit_settings(change: impl FnOnce(&mut Settings)) {
    let services = Services::get();
    let mut station = services.station;
    let (old, new) = {
        let mut state = station.write_channel(AppChannel::Settings);
        let settings = state.settings.get_or_insert_with(Settings::default);
        let old = settings.clone();
        change(settings);
        (old, settings.clone())
    };
    services.persist_settings();
    #[cfg(target_os = "linux")]
    crate::handover::settings::push(&old, &new);
    crate::live::apply(&services.manager, &old, &new);
    if old.reception.sources != new.reception.sources {
        crate::gallery::apply(&new.reception.sources);
    }
    if old.reception.cache_limits() != new.reception.cache_limits() {
        crate::gallery::limit(new.reception.cache_limits());
    }
    let name = crate::live::receiver_name(&new);
    if crate::live::receiver_name(&old) != name {
        station.write_channel(AppChannel::Receiver).receiver.host = name;
    }
}

/// The settings as stored now, defaults if the store is unavailable.
pub(crate) fn current(state: &AppState) -> Settings {
    state.settings.clone().unwrap_or_default()
}

/// Section heading of a settings column (`Startup`, `Appearance`).
pub(crate) fn section(p: &Palette, title: &'static str) -> Label {
    text(title, size::BODY_LG, p.fg_default)
}

/// Where a row's control sits, which sets its inset and top offset.
#[derive(Clone, Copy, PartialEq, Eq)]
pub(crate) enum Control {
    /// A 44×24 switch, right edge 14 px in, top on the label's top.
    Toggle,
    /// A select, right edge 8 px in, top 4 px above the label.
    Select,
}

/// A label + hint row with its control on the right, at least `height`
/// tall (the row pitch of the column); a hint that does not fit wraps.
pub(crate) fn setting_row(
    p: &Palette,
    label: impl Into<std::borrow::Cow<'static, str>>,
    hint: impl Into<std::borrow::Cow<'static, str>>,
    control: (Control, Element),
    height: f32,
) -> Rect {
    let (kind, control) = control;
    let (right, top) = match kind {
        Control::Toggle => (14., 0.),
        Control::Select => (8., -4.),
    };
    rect()
        .width(Size::fill())
        .min_height(Size::px(height))
        .padding(Gaps::new(0., right, 12., 0.))
        .horizontal()
        .content(Content::Flex)
        .spacing(24.)
        .child(
            rect()
                .width(Size::flex(1.))
                .spacing(4.)
                .child(text(label, size::BODY, p.fg_default))
                .child(paragraph_text(hint, size::CAPTION, p.fg_muted)),
        )
        .child(rect().margin(Gaps::new(top, 0., 0., 0.)).child(control))
}
