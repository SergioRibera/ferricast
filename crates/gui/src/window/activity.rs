//! Activity: the local log of past casts, newest first, or the first-run
//! card when nothing was cast yet.

use std::time::Duration;

use freya::prelude::*;
use freya::radio::use_radio;

use super::{PAGE_PADDING, page_header};
use crate::library::{self, Quality, SessionRecord, now_secs};
use crate::picker::start_cast;
use crate::services::Services;
use crate::state::{AppChannel, AppState, DevicesTab, NoticeLevel, Page};
use crate::theme::{Palette, Rgb, radius, size};
use crate::ui::{
    Button, ButtonKind, Menu, MenuEntry, mono, paragraph_text, text, use_interaction, use_palette,
};

/// Column pitch of the table.
const COLUMN: f32 = 170.;
const COLUMNS: [&str; 6] = ["WHEN", "DEVICE", "PROTOCOL", "CODEC", "DURATION", "QUALITY"];
const ROW_HEIGHT: f32 = 36.;
const ROW_GAP: f32 = 8.;
const MENU_WIDTH: f32 = 200.;
/// Height of the one-entry menu: 8 top, 32 row, 16 bottom padding.
const MENU_HEIGHT: f32 = 56.;
/// How long `Clear history` waits for the confirming second press.
const CONFIRM_WINDOW: Duration = Duration::from_secs(4);
/// Relative times (`2 min ago`) refresh this often.
const TICK: Duration = Duration::from_secs(30);

/// A row's context menu, at window coordinates.
#[derive(Clone, PartialEq)]
struct RowMenu {
    record: SessionRecord,
    x: f32,
    y: f32,
}

#[derive(Clone, Copy, PartialEq)]
pub struct ActivityPage;

impl Component for ActivityPage {
    fn render(&self) -> impl IntoElement {
        let p = use_palette();
        let library = use_radio::<AppState, AppChannel>(AppChannel::Library);
        let mut now = use_state(now_secs);
        let mut menu = use_state(|| None::<RowMenu>);
        let mut page_area = use_state(Area::default);
        use_hook(move || {
            spawn(async move {
                loop {
                    tokio::time::sleep(TICK).await;
                    now.set(now_secs());
                }
            });
        });

        let now = *now.read();
        let lib = library.read();
        let sessions = lib.library.sessions.clone();
        let (count, total) = lib.library.this_week(now);
        drop(lib);

        let open_menu = EventHandler::new(move |m: RowMenu| menu.set(Some(m)));
        let area = *page_area.read();
        let menu_el = menu.read().clone().map(|m| {
            let left = m.x.min(area.max_x() - MENU_WIDTH - 8.).max(area.min_x());
            let top = m.y.min(area.max_y() - MENU_HEIGHT - 8.).max(area.min_y());
            rect()
                .position(Position::new_global().top(top).left(left))
                .layer(Layer::Overlay)
                .child(SessionMenu {
                    record: m.record,
                    on_dismiss: EventHandler::new(move |()| menu.set(None)),
                })
        });

        rect()
            .expanded()
            .padding(PAGE_PADDING)
            .content(Content::Flex)
            .on_sized(move |e: Event<SizedEventData>| page_area.set_if_modified(e.area))
            .child(if sessions.is_empty() {
                rect()
                    .width(Size::fill())
                    .child(page_header(&p, "Activity", None))
                    .child(EmptyCard)
            } else {
                rect()
                    .expanded()
                    .content(Content::Flex)
                    .child(
                        rect()
                            .width(Size::fill())
                            .horizontal()
                            .content(Content::Flex)
                            .child(rect().width(Size::flex(1.)).child(page_header(
                                &p,
                                "Activity",
                                Some(week_line(count, total)),
                            )))
                            .child(ClearHistory {
                                sessions: sessions.len(),
                            }),
                    )
                    .child(table(&p, sessions, now, &open_menu))
            })
            .maybe_child(menu_el)
    }
}

/// `This week · 12 sessions · 4 h 22 m`.
fn week_line(count: usize, total_secs: u64) -> String {
    let sessions = if count == 1 {
        "1 session".to_owned()
    } else {
        format!("{count} sessions")
    };
    format!("This week · {sessions} · {}", library::span(total_secs))
}

/// Column headings, the rule under them and the scrolling rows.
fn table(
    p: &Palette,
    sessions: Vec<SessionRecord>,
    now: u64,
    open_menu: &EventHandler<RowMenu>,
) -> Rect {
    rect()
        .width(Size::fill())
        .height(Size::flex(1.))
        .margin(Gaps::new(36., 0., 0., 0.))
        .content(Content::Flex)
        .child(
            rect()
                .width(Size::fill())
                .horizontal()
                .children(COLUMNS.into_iter().map(|heading| {
                    rect()
                        .width(Size::px(COLUMN))
                        .child(text(heading, size::CAPTION, p.fg_muted))
                        .into_element()
                })),
        )
        .child(
            rect()
                .width(Size::fill())
                .height(Size::px(1.))
                .margin(Gaps::new(6., 0., 0., 0.))
                .background(Color::from(p.border)),
        )
        .child(
            ScrollView::new()
                .width(Size::fill())
                .height(Size::flex(1.))
                .margin(Gaps::new(11., 0., 0., 0.))
                .spacing(ROW_GAP)
                .children(sessions.into_iter().enumerate().map(|(index, record)| {
                    rect()
                        .key(index)
                        .width(Size::fill())
                        .child(SessionRow {
                            when: library::when(record.started, now),
                            record,
                            odd: index % 2 == 1,
                            on_menu: open_menu.clone(),
                        })
                        .into_element()
                })),
        )
}

#[derive(Clone, PartialEq)]
struct SessionRow {
    record: SessionRecord,
    when: String,
    odd: bool,
    on_menu: EventHandler<RowMenu>,
}

impl Component for SessionRow {
    fn render(&self) -> impl IntoElement {
        let p = use_palette();
        let interaction = use_interaction();
        let mut library = use_radio::<AppState, AppChannel>(AppChannel::Library);
        let mut area = use_state(Area::default);
        let r = &self.record;

        let bg = if interaction.hovered() {
            p.bg_surface_alt
        } else if self.odd {
            p.bg_surface
        } else {
            p.bg_canvas
        };
        let (quality, quality_color) = quality_look(&p, r.quality);

        let on_secondary = {
            let on_menu = self.on_menu.clone();
            let record = r.clone();
            move |e: Event<PressEventData>| {
                if let PressEventData::Mouse(m) = e.data() {
                    #[expect(
                        clippy::cast_possible_truncation,
                        reason = "window coordinates fit f32"
                    )]
                    on_menu.call(RowMenu {
                        record: record.clone(),
                        x: m.global_location.x as f32,
                        y: m.global_location.y as f32,
                    });
                }
            }
        };
        let on_key = {
            let on_menu = self.on_menu.clone();
            let record = r.clone();
            move |e: Event<KeyboardEventData>| {
                let menu_key = e.key == Key::Named(NamedKey::ContextMenu)
                    || (e.key == Key::Named(NamedKey::F10) && e.modifiers.shift());
                if menu_key {
                    let row = *area.read();
                    on_menu.call(RowMenu {
                        record: record.clone(),
                        x: row.max_x() - MENU_WIDTH - 8.,
                        y: row.min_y() + 6.,
                    });
                } else if matches!(e.key, Key::Named(NamedKey::Delete | NamedKey::Backspace)) {
                    remove_session(&mut library, &record);
                }
            }
        };

        let el = rect()
            .width(Size::fill())
            .height(Size::px(ROW_HEIGHT))
            .corner_radius(6.)
            .background(Color::from(bg))
            .padding(Gaps::new(8., 0., 0., 0.))
            .horizontal()
            .maybe(interaction.keyboard_focused(), |el| {
                el.border(crate::ui::stroke(p.focus_ring, 2.))
            })
            .on_sized(move |e: Event<SizedEventData>| area.set_if_modified(e.area))
            .on_secondary_down(on_secondary)
            .on_key_down(on_key)
            .child(cell(text(self.when.clone(), size::LABEL, p.fg_muted)))
            .child(cell(text(r.device.clone(), size::LABEL, p.fg_default)))
            .child(cell(text(r.protocol.clone(), size::LABEL, p.fg_muted)))
            .child(cell(mono(r.codec.clone(), size::LABEL, p.fg_muted)))
            .child(cell(mono(
                library::clock(r.duration_secs),
                size::LABEL,
                p.fg_muted,
            )))
            .child(cell(text(quality, size::LABEL, quality_color)));
        interaction.attach(el, true, AccessibilityRole::Row, None)
    }
}

fn cell(content: Label) -> Rect {
    rect()
        .width(Size::px(COLUMN))
        .padding(Gaps::new(0., 12., 0., 0.))
        .child(content)
}

fn quality_look(p: &Palette, quality: Quality) -> (&'static str, Rgb) {
    match quality {
        Quality::Ok => ("ok", p.signal_ready),
        Quality::Fallback => ("fallback", p.signal_warn),
        Quality::Failed => ("failed", p.signal_error),
    }
}

fn remove_session(library: &mut freya::radio::Radio<AppState, AppChannel>, record: &SessionRecord) {
    if library.write().library.remove_session(record) {
        Services::get().persist_library();
    }
}

#[derive(Clone, PartialEq)]
struct SessionMenu {
    record: SessionRecord,
    on_dismiss: EventHandler<()>,
}

impl Component for SessionMenu {
    fn render(&self) -> impl IntoElement {
        let mut library = use_radio::<AppState, AppChannel>(AppChannel::Library);
        let record = self.record.clone();
        let on_dismiss = self.on_dismiss.clone();
        Menu::new(
            vec![
                MenuEntry::new("Clear this entry", move |()| {
                    remove_session(&mut library, &record);
                })
                .shortcut("⌫"),
            ],
            move |()| on_dismiss.call(()),
        )
        .width(MENU_WIDTH)
    }
}

/// Quiet `Clear history` that asks for a second press before wiping.
#[derive(Clone, Copy, PartialEq)]
struct ClearHistory {
    sessions: usize,
}

impl Component for ClearHistory {
    fn render(&self) -> impl IntoElement {
        let p = use_palette();
        let mut library = use_radio::<AppState, AppChannel>(AppChannel::Library);
        let mut armed = use_state(|| None::<TaskHandle>);
        let confirming = armed.read().is_some();
        let label = if confirming {
            match self.sessions {
                1 => "Clear 1 session?".to_owned(),
                n => format!("Clear {n} sessions?"),
            }
        } else {
            "Clear history".to_owned()
        };
        let on_press = move |()| {
            if let Some(timer) = armed.write().take() {
                timer.cancel();
                library.write().library.sessions.clear();
                Services::get().persist_library();
            } else {
                let timer = spawn(async move {
                    tokio::time::sleep(CONFIRM_WINDOW).await;
                    armed.set(None);
                });
                armed.set(Some(timer));
            }
        };
        let button = Button::new(label)
            .kind(ButtonKind::Quiet)
            .size(Size::px(152.), 32.)
            .on_press(on_press);
        rect()
            .padding(Gaps::new(8., 0., 0., 0.))
            .child(if confirming {
                button.label_color(p.signal_error)
            } else {
                button
            })
    }
}

/// First-run card with the one way forward: go cast something.
#[derive(Clone, Copy, PartialEq)]
struct EmptyCard;

impl Component for EmptyCard {
    fn render(&self) -> impl IntoElement {
        let p = use_palette();
        let mut nav = use_radio::<AppState, AppChannel>(AppChannel::Navigation);
        let library = use_radio::<AppState, AppChannel>(AppChannel::Library);
        let devices = use_radio::<AppState, AppChannel>(AppChannel::Devices);

        let cast_now = move |()| {
            {
                let mut nav = nav.write();
                nav.page = Page::Devices;
                nav.devices_tab = DevicesTab::Nearby;
            }
            let Some(default) = library.read().library.default_device.clone() else {
                return;
            };
            let nearby = devices
                .read()
                .devices
                .values()
                .find(|d| AppState::key_of(d) == default)
                .map(|d| d.id);
            if let Some(device_id) = nearby {
                let services = Services::get();
                let mut station = services.station;
                let content = station.peek().default_content(device_id);
                start_cast(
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
        };

        rect()
            .width(Size::fill())
            .height(Size::px(240.))
            .margin(Gaps::new(19., 0., 0., 0.))
            .background(Color::from(p.bg_surface_alt))
            .corner_radius(radius::MD)
            .padding(Gaps::new(32., 32., 32., 32.))
            .child(text("No sessions yet.", size::H2, p.fg_default))
            .child(
                paragraph_text(
                    "Cast something once — it shows up here automatically.",
                    size::BODY,
                    p.fg_muted,
                )
                .margin(Gaps::new(6., 0., 0., 0.)),
            )
            .child(
                paragraph_text(
                    "Activity stays local. Nothing leaves the app.",
                    size::CAPTION,
                    p.fg_subtle,
                )
                .margin(Gaps::new(4., 0., 0., 0.)),
            )
            .child(
                rect().margin(Gaps::new(42., 0., 0., 0.)).child(
                    Button::new("Cast now")
                        .primary()
                        .size(Size::px(200.), 48.)
                        .radius(radius::ROW)
                        .font_size(size::BODY_LG)
                        .on_press(cast_now),
                ),
            )
    }
}
