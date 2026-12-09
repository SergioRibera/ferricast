//! Standalone Settings window.
//!
//! Opens as its own top-level winit window so it stays reachable while
//! the main device list is minimised (same reasoning as `crate::picker`).
//! Tabs are typed as a `Section` enum; each section is a component in a
//! sibling module.
//!
//! Lifecycle:
//! 1. [`open_settings`] calls `Platform::launch_window` with a
//!    [`SettingsWindowApp`] holding a notify channel.
//! 2. The window's root loads a [`crate::config::Settings`] snapshot
//!    from the istmo data-store once on mount; every toggle / input
//!    mutates the local snapshot and spawns a save task.
//! 3. Closing the window drops the sender half of the notify channel;
//!    the main app's owner uses that as the signal that the window is
//!    gone.

use std::sync::Arc;

use freya::prelude::*;
use istmo_core::Runtime;

use crate::config::{Settings, SettingsStore};
use crate::runtime;
use crate::theme::Palette;

mod about;
mod capture;
mod codecs;
pub(crate) mod general;
mod gpu;
mod permissions;
mod protocols;
mod receiver;

/// Convert a theme `Rgb` into the tuple Freya accepts.
pub(crate) fn palette_rgb(c: crate::theme::Rgb) -> (u8, u8, u8) {
    c.into()
}

// ── Sections ──────────────────────────────────────────────────────

/// Which tab the sidebar has active.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Hash)]
pub enum Section {
    #[default]
    General,
    Receiver,
    Protocols,
    Codecs,
    Capture,
    Gpu,
    Permissions,
    About,
}

impl Section {
    pub const fn label(self) -> &'static str {
        match self {
            Self::General => "General",
            Self::Receiver => "Receiver",
            Self::Protocols => "Protocols",
            Self::Codecs => "Codecs",
            Self::Capture => "Capture",
            Self::Gpu => "GPU",
            Self::Permissions => "Permissions",
            Self::About => "About",
        }
    }

    /// All sections in sidebar order.
    pub const fn all() -> &'static [Self] {
        &[
            Self::General,
            Self::Receiver,
            Self::Protocols,
            Self::Codecs,
            Self::Capture,
            Self::Gpu,
            Self::Permissions,
            Self::About,
        ]
    }
}

// ── SettingsRoot component ─────────────────────────────────────────

/// Loaded state for the window.
#[derive(Clone, Debug)]
pub(crate) struct Loaded {
    pub settings: Settings,
    pub store: Arc<SettingsStore>,
    pub runtime: Arc<Runtime>,
}

impl PartialEq for Loaded {
    fn eq(&self, other: &Self) -> bool {
        self.settings == other.settings
            && Arc::ptr_eq(&self.store, &other.store)
            && Arc::ptr_eq(&self.runtime, &other.runtime)
    }
}

/// Window-wide state. `None` until the data-store has answered.
#[derive(Clone, Debug, Default)]
pub(crate) struct WindowState {
    pub loaded: Option<Loaded>,
    pub section: Section,
    /// Toast line shown at the bottom of the window.
    pub notice: Option<Notice>,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) struct Notice {
    pub level: NoticeLevel,
    pub text: String,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum NoticeLevel {
    Info,
    Warn,
    Error,
}

/// Render the settings content inline — the home window shows it as a
/// tab, not a standalone window.
#[must_use]
pub fn settings_body(p: &Palette) -> Rect {
    let palette = *p;
    rect()
        .width(Size::fill())
        .height(Size::fill())
        .background(palette_rgb(palette.bg_canvas))
        .child(SettingsInline { palette })
}

#[derive(Clone, Copy, PartialEq)]
struct SettingsInline {
    palette: Palette,
}

impl Component for SettingsInline {
    fn render(&self) -> impl IntoElement {
        let state = use_state::<WindowState>(WindowState::default);
        use_side_effect_with_deps(&(), move |(): &()| {
            spawn(load_settings(state));
        });
        let snapshot = state.read().clone();
        let p = self.palette;
        rect()
            .width(Size::fill())
            .height(Size::fill())
            .vertical()
            .content(Content::Flex)
            .child(inline_header(&p))
            .child(tab_bar(&p, state, snapshot.section))
            .child(separator(&p))
            .child(body(&p, state, &snapshot))
            .maybe_child(snapshot.notice.as_ref().map(|n| notice_bar(&p, n)))
    }
}

fn inline_header(p: &Palette) -> Rect {
    rect()
        .width(Size::fill())
        .height(Size::px(72.))
        .background(palette_rgb(p.bg_canvas))
        .padding(Gaps::new(0., 32., 0., 32.))
        .cross_align(Alignment::center())
        .child(
            rect()
                .vertical()
                .spacing(2.)
                .cross_align(Alignment::start())
                .child(
                    label()
                        .text("Settings")
                        .font_size(24.)
                        .color(palette_rgb(p.fg_default)),
                )
                .child(
                    label()
                        .text("preferences live here")
                        .font_size(12.)
                        .color(palette_rgb(p.fg_muted)),
                ),
        )
}

async fn load_settings(mut state: State<WindowState>) {
    let Some(runtime) = runtime::current() else {
        state.write().notice = Some(Notice {
            level: NoticeLevel::Error,
            text: "Internal error: istmo runtime not initialised.".to_owned(),
        });
        return;
    };
    let store = match SettingsStore::open(&runtime).await {
        Ok(s) => Arc::new(s),
        Err(err) => {
            state.write().notice = Some(Notice {
                level: NoticeLevel::Error,
                text: format!("Could not open the settings store: {err}"),
            });
            return;
        }
    };
    let settings = store.load().await;
    state.write().loaded = Some(Loaded {
        settings,
        store,
        runtime,
    });
}

// ── Chrome ────────────────────────────────────────────────────────

/// Pill tab bar (win.I `sn.*`) rendered horizontally under the header.
/// Active section = radius-999 pill filled with `bg.surfaceAlt`, 14 px
/// horizontal padding, 28 px tall; inactive = text-only on canvas.
fn tab_bar(p: &Palette, state: State<WindowState>, active: Section) -> Rect {
    rect()
        .width(Size::fill())
        .height(Size::px(44.))
        .background(palette_rgb(p.bg_canvas))
        .horizontal()
        .cross_align(Alignment::center())
        .padding(Gaps::new(0., 32., 0., 32.))
        .spacing(8.)
        .children(
            Section::all()
                .iter()
                .copied()
                .map(|s| tab_pill(p, state, s, s == active)),
        )
}

fn tab_pill(p: &Palette, state: State<WindowState>, section: Section, active: bool) -> Rect {
    let (bg, fg) = if active {
        (p.bg_surface_alt, p.fg_default)
    } else {
        (p.bg_canvas, p.fg_muted)
    };
    let mut state = state;
    rect()
        .height(Size::px(28.))
        .corner_radius(999.)
        .background(palette_rgb(bg))
        .padding(Gaps::new(0., 14., 0., 14.))
        .cross_align(Alignment::center())
        .on_press(move |_| {
            state.write().section = section;
        })
        .child(
            label()
                .text(section.label())
                .font_size(13.)
                .color(palette_rgb(fg)),
        )
}

fn separator(p: &Palette) -> Rect {
    rect()
        .width(Size::fill())
        .height(Size::px(1.))
        .margin(Gaps::new(0., 32., 12., 32.))
        .background(palette_rgb(p.border))
}

fn body(p: &Palette, state: State<WindowState>, snapshot: &WindowState) -> Rect {
    rect()
        .width(Size::fill())
        .height(Size::flex(1.))
        .background(palette_rgb(p.bg_canvas))
        .child(
            ScrollView::new()
                .expanded()
                .direction(Direction::Vertical)
                .child(
                    rect()
                        .width(Size::fill())
                        .padding(Gaps::new(0., 32., 24., 32.))
                        .child(match snapshot.loaded.as_ref() {
                            Some(loaded) => {
                                section_content(p, state, snapshot.section, loaded)
                            }
                            None => rect().child(
                                label()
                                    .text("Loading settings…")
                                    .font_size(13.)
                                    .color(palette_rgb(p.fg_muted)),
                            ),
                        }),
                ),
        )
}

fn section_content(
    p: &Palette,
    state: State<WindowState>,
    section: Section,
    loaded: &Loaded,
) -> Rect {
    let palette = *p;
    let loaded = loaded.clone();
    match section {
        Section::General => rect().child(general::Tab {
            state,
            palette,
            loaded,
        }),
        Section::Receiver => rect().child(receiver::Tab {
            state,
            palette,
            loaded,
        }),
        Section::Protocols => rect().child(protocols::Tab {
            state,
            palette,
            loaded,
        }),
        Section::Codecs => rect().child(codecs::Tab {
            state,
            palette,
            loaded,
        }),
        Section::Capture => rect().child(capture::Tab {
            state,
            palette,
            loaded,
        }),
        Section::Gpu => rect().child(gpu::Tab {
            state,
            palette,
            loaded,
        }),
        Section::Permissions => rect().child(permissions::Tab {
            state,
            palette,
            loaded,
        }),
        Section::About => rect().child(about::Tab {
            state,
            palette,
            loaded,
        }),
    }
}

fn notice_bar(p: &Palette, n: &Notice) -> Rect {
    let bg = match n.level {
        NoticeLevel::Info => p.bg_surface_alt,
        NoticeLevel::Warn => p.signal_warn,
        NoticeLevel::Error => p.signal_error,
    };
    rect()
        .width(Size::fill())
        .height(Size::px(44.))
        .background(palette_rgb(bg))
        .cross_align(Alignment::center())
        .padding(Gaps::new(0., 24., 0., 24.))
        .child(
            label()
                .text(n.text.clone())
                .font_size(12.)
                .color(palette_rgb(p.fg_on_accent)),
        )
}

/// Helper the child tabs use to spawn a save task.
pub(crate) fn save_in_background(loaded: &Loaded, mutated: Settings, state: State<WindowState>) {
    let store = loaded.store.clone();
    let mut state = state;
    if let Some(l) = state.write().loaded.as_mut() {
        l.settings = mutated.clone();
    }
    spawn(async move {
        store.save(&mutated).await;
    });
}

/// Helper to post a notice from any tab.
pub(crate) fn notify(mut state: State<WindowState>, level: NoticeLevel, text: impl Into<String>) {
    state.write().notice = Some(Notice {
        level,
        text: text.into(),
    });
}
