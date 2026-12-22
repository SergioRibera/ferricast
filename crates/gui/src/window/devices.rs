//! Devices page: Nearby (discovery now), Paired (cast to before) and
//! Manual (added by address), with search, the per-device `⋯` menu and
//! the Add-device dialog.

use std::borrow::Cow;

use freya::prelude::*;
use freya::radio::use_radio;

use super::{Room, page_header};
use crate::library::now_secs;
use crate::state::{AppChannel, AppState, DevicesTab};
use crate::theme::{Palette, radius, size};
use crate::ui::{
    Button, ButtonKind, Icon, Segmented, TextField, paragraph_text, text, use_palette,
};

mod actions;
mod dialogs;
mod encoder;
pub mod manual;
mod model;
mod row;

use dialogs::{AddDeviceDialog, RenameDialog};
use encoder::EncoderSupport;
use model::{Inputs, RowModel};
use row::{DeviceRow, ROW_GAP};

const SEARCH_WIDTH: f32 = 440.;
/// Narrowest the search field gets beside the tabs.
const SEARCH_MIN: f32 = 240.;
const SEGMENTED_WIDTH: f32 = 320.;
/// Gap between the toolbar's pieces.
const TOOLBAR_GAP: f32 = 24.;
/// Width of `Add device`.
const ADD_WIDTH: f32 = 160.;
const SEARCH_PREFIX: &str = if cfg!(target_os = "macos") {
    "⌘F ·"
} else {
    "Ctrl+F ·"
};

#[derive(Clone, Copy, PartialEq)]
pub struct DevicesPage;

impl Component for DevicesPage {
    #[expect(
        clippy::too_many_lines,
        reason = "header, toolbar, list and the shortcut table of one page"
    )]
    fn render(&self) -> impl IntoElement {
        let p = use_palette();
        let mut nav = use_radio::<AppState, AppChannel>(AppChannel::Navigation);
        let devices = use_radio::<AppState, AppChannel>(AppChannel::Devices);
        let _streams = use_radio::<AppState, AppChannel>(AppChannel::Streaming);
        let _library = use_radio::<AppState, AppChannel>(AppChannel::Library);
        let search = use_state(String::new);
        let search_id = use_a11y();
        let menu = use_state(|| None::<String>);
        let hovered = use_state(|| None::<String>);
        let focused = use_state(|| None::<String>);
        let mut rename = use_state(|| None::<RowModel>);
        let mut adding = use_state(|| false);
        let mut toolbar_width = use_state(|| f32::INFINITY);
        let mut support = use_state(|| None::<EncoderSupport>);
        use_hook(move || {
            spawn(async move {
                if let Ok(found) = tokio::task::spawn_blocking(EncoderSupport::probe).await {
                    support.set(Some(found));
                }
            });
        });

        let tab = nav.read().devices_tab;
        let query = search.read().clone();
        let (rows, nearby_count, unfiltered) = {
            let state = devices.read();
            let inputs = Inputs {
                state: &state,
                now: now_secs(),
                encoder: support.read().as_ref().map(|s| s.available),
            };
            (
                inputs.rows(tab, &query),
                inputs.nearby().len(),
                inputs.rows(tab, "").len(),
            )
        };
        let reasons = support
            .read()
            .as_ref()
            .map(|s| s.reasons.clone())
            .unwrap_or_default();

        let subtitle = match tab {
            DevicesTab::Nearby if nearby_count == 0 => "searching your network".to_owned(),
            DevicesTab::Nearby => format!("{nearby_count} nearby"),
            DevicesTab::Paired => "Last 30 days".to_owned(),
            DevicesTab::Manual => "Added by hand".to_owned(),
        };

        let key_rows = rows.clone();
        let on_key = move |e: Event<KeyboardEventData>| {
            if adding() || rename.read().is_some() {
                return;
            }
            let mods = e.modifiers;
            let command = if cfg!(target_os = "macos") {
                mods.meta()
            } else {
                mods.ctrl()
            };
            let target_id = menu
                .read()
                .clone()
                .or_else(|| focused.read().clone())
                .or_else(|| {
                    if command {
                        hovered.read().clone()
                    } else {
                        None
                    }
                });
            let target = target_id.and_then(|id| key_rows.iter().find(|r| r.id == id));
            match &e.key {
                Key::Character(c) if command && c.eq_ignore_ascii_case("f") => {
                    search_id.request_focus();
                }
                Key::Character(c) if command && c.eq_ignore_ascii_case("r") => {
                    if let Some(row) = target {
                        rename.set(Some(row.clone()));
                    }
                }
                Key::Character(c) if command && c.eq_ignore_ascii_case("d") => {
                    if let Some(row) = target {
                        actions::toggle_default(row);
                    }
                }
                Key::Named(NamedKey::Backspace | NamedKey::Delete) if !search_id.is_focused() => {
                    if let Some(row) = target {
                        actions::forget(row);
                    }
                }
                _ => {}
            }
        };

        let list: Element = if rows.is_empty() {
            if unfiltered == 0 {
                empty_state(&p, tab, adding).into_element()
            } else {
                rect()
                    .margin(Gaps::new(24., 0., 0., 0.))
                    .child(text(
                        format!("No device matches “{}”.", query.trim()),
                        size::BODY,
                        p.fg_muted,
                    ))
                    .into_element()
            }
        } else {
            rect()
                .width(Size::fill())
                .height(Size::flex(1.))
                .padding(Gaps::new(16., 0., 0., 0.))
                .child(ScrollView::new().expanded().spacing(ROW_GAP).children(
                    rows.into_iter().map(|model| {
                        rect()
                            .key(model.id.clone())
                            .width(Size::fill())
                            .child(DeviceRow {
                                model,
                                menu,
                                hovered,
                                focused,
                                rename,
                                reasons: reasons.clone(),
                            })
                            .into_element()
                    }),
                ))
                .into_element()
        };

        let segments: Vec<(DevicesTab, Cow<'static, str>)> = vec![
            (DevicesTab::Nearby, "Nearby".into()),
            (DevicesTab::Paired, "Paired".into()),
            (DevicesTab::Manual, "Manual".into()),
        ];

        let field = |width: Size| {
            rect().width(width).child(
                TextField::new(search, "Search by name…")
                    .size(Size::fill(), 40.)
                    .leading(SEARCH_PREFIX)
                    .a11y_id(search_id),
            )
        };
        let tabs = rect()
            .width(Size::px(SEGMENTED_WIDTH))
            .corner_radius(radius::ROW)
            .background(Color::from(p.bg_surface_alt))
            .child(Segmented::new(segments, tab, move |value| {
                nav.write().devices_tab = value;
            }));
        let add = (tab == DevicesTab::Manual).then(|| {
            Button::new("Add device")
                .icon(Icon::Plus)
                .size(Size::px(ADD_WIDTH), 40.)
                .primary()
                .on_press(move |()| adding.set(true))
        });
        // One line when the search keeps a usable width beside the tabs,
        // otherwise the tabs go on their own line above it.
        let beside = TOOLBAR_GAP
            + SEGMENTED_WIDTH
            + if add.is_some() {
                TOOLBAR_GAP + ADD_WIDTH
            } else {
                0.
            };
        let room = *toolbar_width.read() - beside;
        let stacked = room < SEARCH_MIN;
        let line = || {
            rect()
                .width(Size::fill())
                .horizontal()
                .content(Content::Flex)
                .cross_align(Alignment::Center)
                .spacing(TOOLBAR_GAP)
        };
        let toolbar = if stacked {
            rect()
                .width(Size::fill())
                .spacing(12.)
                .child(tabs)
                .child(line().child(field(Size::flex(1.))).maybe_child(add))
        } else {
            rect().width(Size::fill()).child(
                line()
                    .child(field(Size::px(room.min(SEARCH_WIDTH))))
                    .child(tabs)
                    .child(rect().width(Size::flex(1.)))
                    .maybe_child(add),
            )
        };

        rect()
            .expanded()
            .padding(Room::current().page_padding())
            .content(Content::Flex)
            .on_global_key_down(on_key)
            .child(page_header(&p, "Devices", Some(subtitle)))
            .child(toolbar.margin(Gaps::new(16., 0., 0., 0.)).on_sized(
                move |e: Event<SizedEventData>| {
                    toolbar_width.set_if_modified(e.area.width());
                },
            ))
            .child(list)
            .maybe_child(
                rename
                    .read()
                    .clone()
                    .map(|row| RenameDialog { row, open: rename }),
            )
            .maybe_child(adding().then_some(AddDeviceDialog { open: adding }))
    }
}

/// Searching / nothing paired / no manual entries.
fn empty_state(p: &Palette, tab: DevicesTab, mut adding: State<bool>) -> Rect {
    let (heading, body, cta) = match tab {
        DevicesTab::Nearby => (
            "Searching your network…",
            "mDNS, Bonjour and SSDP are active. Some devices take 5–30 s.",
            Some(("Enter one by IP", None)),
        ),
        DevicesTab::Paired => (
            "Nothing paired yet.",
            "Devices you cast to show up here so you can find them later even when they're asleep.",
            None,
        ),
        DevicesTab::Manual => (
            "No manual entries.",
            "Add a device by hostname or IP if mDNS can't reach across your VLANs.",
            Some(("Add device", Some(Icon::Plus))),
        ),
    };
    rect()
        .width(Size::fill())
        .height(Size::px(200.))
        .margin(Gaps::new(24., 0., 0., 0.))
        .corner_radius(radius::MD)
        .background(Color::from(p.bg_surface_alt))
        .padding(Gaps::new(24., 24., 24., 24.))
        .child(text(heading, size::BODY_LG, p.fg_default))
        .child(
            rect()
                .width(Size::fill())
                .margin(Gaps::new(6., 0., 0., 0.))
                .child(paragraph_text(body, size::BODY, p.fg_muted)),
        )
        .maybe_child(cta.map(|(label, glyph)| {
            let button = match glyph {
                Some(glyph) => Button::new(label).icon(glyph),
                None => Button::new(label),
            };
            rect()
                .position(Position::new_absolute().top(100.).left(24.))
                .child(
                    button
                        .kind(ButtonKind::Plain)
                        .size(Size::px(200.), 40.)
                        .on_press(move |()| adding.set(true)),
                )
        }))
}
