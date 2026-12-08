//! General tab — theme, open-at-login, start-minimised, keep-running,
//! reduced-motion, debug-mode.

use std::rc::Rc;

use freya::prelude::*;

use super::{Loaded, NoticeLevel, WindowState, notify, palette_rgb, save_in_background};
use crate::autostart;
use crate::config::General;
use crate::theme::{Palette, ThemeMode};

/// Freya component so this tab owns its own hook scope — sibling tabs
/// can declare different numbers of `use_state`/`use_hook` calls without
/// corrupting each other when the sidebar switches sections.
#[derive(Clone, PartialEq)]
pub(crate) struct Tab {
    pub state: State<WindowState>,
    pub palette: Palette,
    pub loaded: Loaded,
}

impl Component for Tab {
    fn render(&self) -> impl IntoElement {
        render(&self.palette, self.state, &self.loaded)
    }
}

pub(crate) fn render(p: &Palette, state: State<WindowState>, loaded: &Loaded) -> Rect {
    let general = loaded.settings.general.clone();
    rect()
        .vertical()
        .spacing(24.)
        .child(theme_group(p, state, loaded, general.theme))
        .child(login_group(p, state, loaded, general.launch_at_login, general.start_minimized))
        .child(behaviour_group(p, state, loaded, &general))
}

// ── Theme group ───────────────────────────────────────────────────

fn theme_group(p: &Palette, state: State<WindowState>, loaded: &Loaded, current: ThemeMode) -> Rect {
    section_card(p, "Appearance", "Palette the window renders with. System follows the OS light / dark preference.", {
        rect()
            .vertical()
            .spacing(8.)
            .children(ThemeMode::all().iter().copied().map(|mode| {
                theme_row(p, state, loaded.clone(), mode, mode == current)
            }))
    })
}

fn theme_row(p: &Palette, state: State<WindowState>, loaded: Loaded, mode: ThemeMode, selected: bool) -> Rect {
    let border_color = palette_rgb(if selected { p.accent } else { p.border });
    let label_text = theme_label(mode);
    let hint = theme_hint(mode);
    let state_for_click = state;
    rect()
        .width(Size::fill())
        .height(Size::px(48.))
        .background(palette_rgb(p.bg_surface))
        .corner_radius(8.)
        .border(Border::new().fill(border_color).width(2.))
        .padding(Gaps::new(0., 16., 0., 16.))
        .horizontal()
        .cross_align(Alignment::center())
        .content(Content::Flex)
        .spacing(16.)
        .on_press(move |_| {
            let mut settings = loaded.settings.clone();
            settings.general.theme = mode;
            crate::theme::set_current(crate::theme::resolve(mode, true));
            save_in_background(&loaded, settings, state_for_click);
        })
        .child(
            rect()
                .width(Size::flex(1.))
                .cross_align(Alignment::center())
                .child(
                    label()
                        .text(label_text)
                        .font_size(14.)
                        .color(palette_rgb(p.fg_default)),
                ),
        )
        .child(
            label()
                .text(hint)
                .font_size(11.)
                .color(palette_rgb(p.fg_muted))
                .max_lines(1)
                .text_overflow(TextOverflow::Ellipsis),
        )
}

fn theme_label(mode: ThemeMode) -> &'static str {
    match mode {
        ThemeMode::System => "System",
        ThemeMode::Light => "Light",
        ThemeMode::Dark => "Dark",
        ThemeMode::HcLight => "High contrast · Light",
        ThemeMode::HcDark => "High contrast · Dark",
    }
}

fn theme_hint(mode: ThemeMode) -> &'static str {
    match mode {
        ThemeMode::System => "Follow OS preference",
        ThemeMode::Light => "Warm neutral",
        ThemeMode::Dark => "Steel neutral",
        ThemeMode::HcLight => "WCAG AAA · black on white",
        ThemeMode::HcDark => "WCAG AAA · white on black",
    }
}

// ── Open-at-login group ───────────────────────────────────────────

fn login_group(
    p: &Palette,
    state: State<WindowState>,
    loaded: &Loaded,
    launch_at_login: bool,
    start_minimized: bool,
) -> Rect {
    let loaded_launch = loaded.clone();
    let loaded_mini = loaded.clone();
    section_card(
        p,
        "Startup",
        "Keep ferricast reachable without opening it by hand.",
        rect()
            .vertical()
            .spacing(16.)
            .child(toggle_row(
                p,
                "Open at login",
                "Starts hidden in the tray, ready for the next cast.",
                launch_at_login,
                Rc::new(move |value| {
                    apply_launch_at_login(state, loaded_launch.clone(), value);
                }),
            ))
            .child(toggle_row(
                p,
                "Start minimised",
                "Even when started by hand, open straight to the tray.",
                start_minimized,
                Rc::new(move |value| {
                    let mut settings = loaded_mini.settings.clone();
                    settings.general.start_minimized = value;
                    save_in_background(&loaded_mini, settings, state);
                }),
            )),
    )
}

#[expect(
    clippy::needless_pass_by_value,
    reason = "`loaded` is moved into the save and autostart tasks below"
)]
fn apply_launch_at_login(state: State<WindowState>, loaded: Loaded, enabled: bool) {
    let mut settings = loaded.settings.clone();
    settings.general.launch_at_login = enabled;
    save_in_background(&loaded, settings.clone(), state);
    let runtime = loaded.runtime.clone();
    spawn(async move {
        let result = if enabled {
            autostart::enable(&runtime).await
        } else {
            autostart::disable(&runtime).await
        };
        match result {
            Ok(status) => {
                if status.supported && status.enabled == enabled {
                    notify(
                        state,
                        NoticeLevel::Info,
                        if enabled { "ferricast will open at login." } else { "ferricast will no longer open at login." },
                    );
                } else if !status.supported {
                    notify(
                        state,
                        NoticeLevel::Warn,
                        "Open-at-login is not available on this platform.",
                    );
                } else {
                    notify(
                        state,
                        NoticeLevel::Warn,
                        "The OS Login Items setting is locked. Open System Settings to change it.",
                    );
                }
            }
            Err(err) => {
                tracing::warn!("autostart toggle: {err}");
                notify(state, NoticeLevel::Error, format!("Could not update open-at-login: {err}"));
            }
        }
    });
}

// ── Behaviour group ───────────────────────────────────────────────

fn behaviour_group(p: &Palette, state: State<WindowState>, loaded: &Loaded, g: &General) -> Rect {
    let loaded_keep = loaded.clone();
    let loaded_motion = loaded.clone();
    section_card(
        p,
        "Behaviour",
        "How the window and the daemon run.",
        rect()
            .vertical()
            .spacing(16.)
            .child(toggle_row(
                p,
                "Keep running when the window closes",
                "The tray + D-Bus daemon stay up so a cast started from the CLI keeps going.",
                g.keep_running,
                Rc::new(move |value| {
                    update_general(state, &loaded_keep, |fields| fields.keep_running = value);
                }),
            ))
            .child(toggle_row(
                p,
                "Reduced motion",
                "Removes decorative animations in Settings, matching the OS accessibility preference.",
                g.reduced_motion,
                Rc::new(move |value| {
                    update_general(state, &loaded_motion, |fields| fields.reduced_motion = value);
                }),
            )),
    )
}

fn update_general(state: State<WindowState>, loaded: &Loaded, mutate: impl FnOnce(&mut General)) {
    let mut settings = loaded.settings.clone();
    mutate(&mut settings.general);
    save_in_background(loaded, settings, state);
}

// ── Reusable widgets ──────────────────────────────────────────────

pub(super) fn card(p: &Palette, title: &str, blurb: &str, body: impl IntoElement) -> Rect {
    section_card(p, title, blurb, body)
}

fn section_card(p: &Palette, title: &str, blurb: &str, body: impl IntoElement) -> Rect {
    rect()
        .width(Size::fill())
        .background(palette_rgb(p.bg_surface))
        .corner_radius(12.)
        .padding(Gaps::new(20., 24., 20., 24.))
        .vertical()
        .spacing(16.)
        .child(
            label()
                .text(title.to_owned())
                .font_size(16.)
                .color(palette_rgb(p.fg_default)),
        )
        .child(
            label()
                .text(blurb.to_owned())
                .font_size(12.)
                .color(palette_rgb(p.fg_muted)),
        )
        .child(body)
}

pub(super) fn toggle_row(
    p: &Palette,
    title: &str,
    blurb: &str,
    value: bool,
    on_change: Rc<dyn Fn(bool)>,
) -> Rect {
    let title = title.to_owned();
    let blurb = blurb.to_owned();
    let handler = on_change;
    rect()
        .width(Size::fill())
        .horizontal()
        .cross_align(Alignment::center())
        .content(Content::Flex)
        .child(
            rect()
                .vertical()
                .spacing(4.)
                .child(
                    label()
                        .text(title)
                        .font_size(13.)
                        .color(palette_rgb(p.fg_default)),
                )
                .child(
                    label()
                        .text(blurb)
                        .font_size(11.)
                        .color(palette_rgb(p.fg_muted)),
                ),
        )
        .child(rect().width(Size::flex(1.)))
        .child(switch(p, value, handler))
}

fn switch(p: &Palette, on: bool, on_change: Rc<dyn Fn(bool)>) -> Rect {
    let bg = if on { p.accent } else { p.bg_surface_alt };
    let knob_x = if on { 22. } else { 2. };
    rect()
        .width(Size::px(44.))
        .height(Size::px(24.))
        .corner_radius(12.)
        .background(palette_rgb(bg))
        .on_press(move |_| (on_change)(!on))
        .child(
            rect()
                .width(Size::px(20.))
                .height(Size::px(20.))
                .corner_radius(10.)
                .background(palette_rgb(p.fg_on_accent))
                .margin(Gaps::new(2., 0., 2., knob_x)),
        )
}

// ── Helpers on ThemeMode for the local iterator ───────────────────

impl super::super::theme::ThemeMode {
    #[must_use]
    pub fn all() -> &'static [Self] {
        &[
            Self::System,
            Self::Light,
            Self::Dark,
            Self::HcLight,
            Self::HcDark,
        ]
    }
}
