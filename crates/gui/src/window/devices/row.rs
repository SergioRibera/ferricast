//! One device row: 72 px card, protocol tile, name and status line, the
//! action on the right and the `⋯` glyph that opens its menu.

use std::time::{Duration, Instant};

use freya::animation::{AnimNum, OnCreation, OnFinish, use_animation};
use freya::prelude::*;
use freya::radio::use_radio;

use super::actions;
use super::model::{RowModel, RowState};
use crate::library::clock;
use crate::state::{AppChannel, AppState};
use crate::theme::{Palette, Rgb, radius, size};
use crate::ui::{
    Avatar, Button, ButtonKind, Icon, Menu, MenuEntry, icon, mono, paragraph_text, progress_bar,
    stroke, text, use_interaction, use_palette,
};

/// Height of a row; rows sit 8 px apart.
pub const ROW_HEIGHT: f32 = 72.;
pub const ROW_GAP: f32 = 8.;

const MAC: bool = cfg!(target_os = "macos");
pub const RENAME_SHORTCUT: &str = if MAC { "⌘R" } else { "Ctrl+R" };
pub const DEFAULT_SHORTCUT: &str = if MAC { "⌘D" } else { "Ctrl+D" };
pub const FORGET_SHORTCUT: &str = "⌫";
/// `Ctrl+R` is wider than `⌘R`; the column grows to fit it.
const SHORTCUT_COLUMN: f32 = if MAC { 18. } else { 44. };

/// The `⋯` menu of `row`: Cast audio only (an idle device that casts its
/// screen by default), Rename…, Pin on top, Audio-only by default, Set as
/// default, Forget.
pub fn menu_entries(row: &RowModel, mut rename: State<Option<RowModel>>) -> Vec<MenuEntry> {
    let (r1, r2, r3, r4, r5) = (
        row.clone(),
        row.clone(),
        row.clone(),
        row.clone(),
        row.clone(),
    );
    let mut entries = vec![
        MenuEntry::new("Rename…", move |()| rename.set(Some(r1.clone()))).shortcut(RENAME_SHORTCUT),
        MenuEntry::new("Pin on top", move |()| actions::toggle_pinned(&r2)).checked(row.pinned),
        MenuEntry::new("Audio-only by default", move |()| {
            actions::toggle_audio_only(&r3);
        })
        .checked(row.audio_only),
        MenuEntry::new("Set as default", move |()| actions::toggle_default(&r4))
            .checked(row.is_default)
            .shortcut(DEFAULT_SHORTCUT),
        MenuEntry::new("Forget", move |()| actions::forget(&r5)).shortcut(FORGET_SHORTCUT),
    ];
    if let (RowState::Idle | RowState::Failed(_), Some(id)) = (&row.state, row.device)
        && !row.audio_only
    {
        entries.insert(
            0,
            MenuEntry::new("Cast audio only", move |()| actions::cast_audio_only(id)),
        );
    }
    entries
}

/// Run the primary action of `row`: cast, stop, retry or reach.
pub fn primary_action(row: &RowModel) {
    match (&row.state, row.device) {
        (
            RowState::Live { .. } | RowState::Reconnecting { .. } | RowState::Negotiating,
            Some(id),
        ) => {
            actions::stop(id);
        }
        (RowState::Idle | RowState::Failed(_), Some(id)) => actions::cast(id),
        (RowState::Offline, _) => match &row.manual {
            Some(entry) => actions::reach_manual(entry.clone(), true),
            None => actions::unreachable(&row.key, &row.title),
        },
        _ => {}
    }
}

#[derive(Clone, PartialEq)]
pub struct DeviceRow {
    pub model: RowModel,
    pub menu: State<Option<String>>,
    pub hovered: State<Option<String>>,
    pub focused: State<Option<String>>,
    pub rename: State<Option<RowModel>>,
    /// Why no encoder can run, for the `Why?` box.
    pub reasons: Vec<String>,
}

impl Component for DeviceRow {
    #[expect(
        clippy::too_many_lines,
        reason = "one row layout with its state variants; splitting scatters the geometry"
    )]
    fn render(&self) -> impl IntoElement {
        let p = use_palette();
        let interaction = use_interaction();
        let why = use_state(|| false);
        let mut tried = use_state(|| false);
        let model = self.model.clone();
        let id = model.id.clone();
        let mut menu = self.menu;
        let mut hovered = self.hovered;
        let mut focused = self.focused;
        let menu_open = menu.read().as_deref() == Some(id.as_str());

        let focus = interaction.focus;
        let focus_id = id.clone();
        use_side_effect(move || {
            if focus().is_focused() {
                focused.set_if_modified(Some(focus_id.clone()));
            } else if focused.peek().as_deref() == Some(focus_id.as_str()) {
                focused.set(None);
            }
        });

        let live = matches!(model.state, RowState::Live { .. });
        let tried_offline = model.state == RowState::Offline && *tried.read();
        let (row_stroke, stroke_width) = match &model.state {
            RowState::Live { .. } => (p.accent, 2.),
            RowState::Failed(_) | RowState::NoEncoder => (p.signal_error, 2.),
            RowState::Reconnecting { .. } => (p.signal_warn, 2.),
            _ if tried_offline => (p.signal_error, 2.),
            _ => (p.border, p.card_stroke),
        };
        let border = if interaction.keyboard_focused() {
            stroke(p.focus_ring, 2.)
        } else {
            stroke(row_stroke, stroke_width)
        };
        let bg = if interaction.hovered() && !live {
            p.bg_surface_alt
        } else {
            p.bg_surface
        };

        let subtitle: Element = match &model.state {
            RowState::Live { since, lost } => LiveClock {
                since: *since,
                lost: *lost,
            }
            .into_element(),
            RowState::Failed(_) => text(model.subtitle.clone(), size::LABEL, p.signal_error).into(),
            RowState::Reconnecting { .. } => {
                text(model.subtitle.clone(), size::LABEL, p.signal_warn).into()
            }
            RowState::Negotiating | RowState::Connecting => {
                text(model.subtitle.clone(), size::LABEL, p.accent).into()
            }
            RowState::NoEncoder => rect()
                .horizontal()
                .spacing(8.)
                .child(text(model.subtitle.clone(), size::LABEL, p.signal_error))
                .child(WhyLink { open: why })
                .into(),
            RowState::Offline if tried_offline => text(
                format!("Can't be reached · {}", model.subtitle),
                size::LABEL,
                p.signal_error,
            )
            .into(),
            RowState::Idle | RowState::Offline => {
                text(model.subtitle.clone(), size::LABEL, p.fg_muted).into()
            }
        };

        let action_model = model.clone();
        let mut on_primary = move |()| {
            if action_model.state == RowState::Offline && action_model.manual.is_none() {
                tried.set(true);
            }
            primary_action(&action_model);
        };
        let action: Element = match &model.state {
            RowState::Negotiating => Negotiating {
                label: "Negotiating…",
                on_cancel: model
                    .device
                    .map(|d| EventHandler::new(move |()| actions::stop(d))),
            }
            .into_element(),
            RowState::Connecting => Negotiating {
                label: "Connecting…",
                on_cancel: None,
            }
            .into_element(),
            RowState::NoEncoder => Button::new("No encoder")
                .kind(ButtonKind::Disabled)
                .size(Size::px(96.), 32.)
                .font_size(size::LABEL)
                .label_color(p.signal_error)
                .align_start()
                .margin_top(20.)
                .into_element(),
            state => {
                let (label, kind) = match state {
                    RowState::Live { .. } | RowState::Reconnecting { .. } => {
                        ("Stop", ButtonKind::Primary)
                    }
                    RowState::Failed(_) => ("Retry", ButtonKind::Ghost),
                    _ => ("Cast", ButtonKind::Ghost),
                };
                Button::new(label)
                    .kind(kind)
                    .size(Size::px(96.), 32.)
                    .on_press(move |()| on_primary(()))
                    .margin_top(20.)
                    .into_element()
            }
        };

        let hover_id = id.clone();
        let menu_id = id.clone();
        let secondary_id = id.clone();
        let row = rect()
            .width(Size::fill())
            .height(Size::px(ROW_HEIGHT))
            .corner_radius(radius::ROW)
            .background(Color::from(bg))
            .border(border)
            .padding(Gaps::new(0., 16., 0., 16.))
            .horizontal()
            .content(Content::Flex)
            .on_pointer_over(move |_| hovered.set_if_modified(Some(hover_id.clone())))
            .on_pointer_out(move |_| {
                if hovered.peek().as_deref() == Some(id.as_str()) {
                    hovered.set(None);
                }
            })
            .on_secondary_down(move |_| menu.set(Some(secondary_id.clone())))
            .child(
                Avatar::window(&p, if live { "LV" } else { model.code }, live)
                    .margin(Gaps::new(16., 0., 0., 0.)),
            )
            .child(
                rect()
                    .width(Size::flex(1.))
                    .padding(Gaps::new(14., 16., 0., 16.))
                    .spacing(4.)
                    .child(text(model.title.clone(), size::BODY_LG, p.fg_default))
                    .child(subtitle),
            )
            .child(
                rect()
                    .maybe(
                        matches!(model.state, RowState::Negotiating | RowState::Connecting),
                        |el| el.margin(Gaps::new(16., 24., 0., 0.)),
                    )
                    .child(action),
            )
            .child(
                rect()
                    .position(Position::new_absolute().top(27.).right(16.))
                    .layer(Layer::Relative(1))
                    .child(MoreGlyph {
                        on_press: EventHandler::new(move |()| {
                            let open = menu.peek().as_deref() == Some(menu_id.as_str());
                            menu.set(if open { None } else { Some(menu_id.clone()) });
                        }),
                    }),
            );
        let row = interaction.attach(row, true, AccessibilityRole::ListItem, None);

        let mut menu_close = self.menu;
        rect()
            .width(Size::fill())
            .spacing(ROW_GAP)
            .child(row)
            .maybe_child(
                (model.state == RowState::NoEncoder && *why.read()).then(|| WhyBox {
                    reasons: self.reasons.clone(),
                }),
            )
            .maybe_child(menu_open.then(|| {
                rect()
                    .position(Position::new_absolute().top(6.).right(8.))
                    .child(
                        Menu::new(menu_entries(&model, self.rename), move |()| {
                            menu_close.set(None);
                        })
                        .shortcut_width(SHORTCUT_COLUMN),
                    )
            }))
    }
}

/// Space above an action so it sits 20 px below the row top.
trait MarginTop {
    fn margin_top(self, top: f32) -> Rect;
}

impl MarginTop for Button {
    fn margin_top(self, top: f32) -> Rect {
        rect().margin(Gaps::new(top, 0., 0., 0.)).child(self)
    }
}

/// The ellipsis glyph over the button's right edge. Focusable so the menu
/// opens from the keyboard too.
#[derive(Clone, PartialEq)]
struct MoreGlyph {
    on_press: EventHandler<()>,
}

impl Component for MoreGlyph {
    fn render(&self) -> impl IntoElement {
        let p = use_palette();
        let interaction = use_interaction();
        let el = rect()
            .width(Size::px(16.))
            .height(Size::px(18.))
            .corner_radius(radius::XS)
            .maybe(interaction.keyboard_focused(), |el| {
                el.border(stroke(p.focus_ring, 2.))
            })
            .center()
            .child(icon(Icon::More, 16., p.fg_muted));
        interaction
            .attach(
                el,
                true,
                AccessibilityRole::Button,
                Some(self.on_press.clone()),
            )
            .a11y_alt("More actions")
    }
}

/// `Casting · 02:14`, ticking every second from when frames started.
#[derive(Clone, PartialEq)]
struct LiveClock {
    since: Option<Instant>,
    lost: bool,
}

impl Component for LiveClock {
    fn render(&self) -> impl IntoElement {
        let p = use_palette();
        let mut tick = use_state(|| 0_u64);
        use_hook(move || {
            spawn(async move {
                loop {
                    tokio::time::sleep(Duration::from_secs(1)).await;
                    *tick.write() += 1;
                }
            });
        });
        let _ = *tick.read();
        let elapsed = self.since.map_or(0, |s| s.elapsed().as_secs());
        let line = if self.lost {
            format!("Casting · {} · not seen on the network", clock(elapsed))
        } else {
            format!("Casting · {}", clock(elapsed))
        };
        mono(line, size::LABEL, p.accent)
    }
}

/// The inline 200×40 box that replaces the button while a stream
/// starts: label, Cancel and an indeterminate progress bar.
#[derive(Clone, PartialEq)]
struct Negotiating {
    label: &'static str,
    on_cancel: Option<EventHandler<()>>,
}

impl Component for Negotiating {
    fn render(&self) -> impl IntoElement {
        let p = use_palette();
        let reduced = use_radio::<AppState, AppChannel>(AppChannel::Theme)
            .read()
            .reduced_motion;
        let progress = use_animation(move |conf| {
            conf.on_creation(OnCreation::Run)
                .on_finish(OnFinish::reverse());
            AnimNum::new(0.15, 0.85).time(900)
        });
        let fraction = if reduced {
            90. / 176.
        } else {
            progress.get().value()
        };
        rect()
            .width(Size::px(200.))
            .height(Size::px(40.))
            .corner_radius(radius::SM)
            .background(Color::from(p.bg_surface_alt))
            .padding(Gaps::new(6., 4., 0., 12.))
            .child(
                rect()
                    .width(Size::fill())
                    .horizontal()
                    .content(Content::Flex)
                    .child(rect().width(Size::flex(1.)).child(text(
                        self.label,
                        size::LABEL,
                        p.accent,
                    )))
                    .maybe_child(
                        self.on_cancel
                            .clone()
                            .map(|on_cancel| CancelLink { on_cancel }),
                    ),
            )
            .child(rect().margin(Gaps::new(3., 0., 0., 0.)).child(progress_bar(
                p.bg_surface,
                p.accent,
                fraction,
                Size::px(176.),
            )))
    }
}

#[derive(Clone, PartialEq)]
struct CancelLink {
    on_cancel: EventHandler<()>,
}

impl Component for CancelLink {
    fn render(&self) -> impl IntoElement {
        let p = use_palette();
        let interaction = use_interaction();
        let fg = if interaction.hovered() {
            p.fg_default
        } else {
            p.fg_muted
        };
        let el = rect()
            .maybe(interaction.keyboard_focused(), |el| {
                el.border(stroke(p.focus_ring, 2.))
            })
            .child(text("Cancel", size::CAPTION, fg));
        interaction.attach(
            el,
            true,
            AccessibilityRole::Button,
            Some(self.on_cancel.clone()),
        )
    }
}

/// `Why?` after the no-encoder line; toggles the explanation box.
#[derive(Clone, Copy, PartialEq)]
struct WhyLink {
    open: State<bool>,
}

impl Component for WhyLink {
    fn render(&self) -> impl IntoElement {
        let p = use_palette();
        let interaction = use_interaction();
        let mut open = self.open;
        let el = rect()
            .maybe(interaction.keyboard_focused(), |el| {
                el.border(stroke(p.focus_ring, 2.))
            })
            .child(text(
                "Why?",
                size::LABEL,
                link_color(&p, interaction.hovered()),
            ));
        interaction.attach(
            el,
            true,
            AccessibilityRole::Button,
            Some(EventHandler::new(move |()| open.toggle())),
        )
    }
}

fn link_color(p: &Palette, hovered: bool) -> Rgb {
    if hovered { p.accent_hover } else { p.accent }
}

/// Which encoder backends exist and why none can run.
#[derive(Clone, PartialEq)]
struct WhyBox {
    reasons: Vec<String>,
}

impl Component for WhyBox {
    fn render(&self) -> impl IntoElement {
        let p = use_palette();
        rect()
            .width(Size::fill())
            .corner_radius(radius::ROW)
            .background(Color::from(p.bg_surface))
            .border(stroke(p.signal_error, 1.))
            .padding(Gaps::new(12., 16., 16., 16.))
            .spacing(4.)
            .child(text("Why?", size::BODY, p.fg_default))
            .child(paragraph_text(
                "Every H.264 encoder of this build was tried and none can run here:",
                size::CAPTION,
                p.fg_muted,
            ))
            .children(self.reasons.iter().map(|r| {
                paragraph_text(format!("· {r}"), size::CAPTION, p.fg_muted).into_element()
            }))
            .child(paragraph_text(
                "Install the driver or library a backend needs (VA-API, NVENC, openh264/x264), \
                 then restart ferricast.",
                size::CAPTION,
                p.fg_muted,
            ))
    }
}
