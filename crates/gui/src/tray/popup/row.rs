//! The compact 44 px device row and its `⋯` menu.

use freya::prelude::*;
use uuid::Uuid;

use super::cards::WhyCard;
use super::model::{Entry, EntryKind, clock};
use super::use_ticker;
use crate::library::{DeviceKey, KnownDevice};
use crate::services::Services;
use crate::state::{AppChannel, CastContent, Page};
use crate::theme::{radius, size};
use crate::tray::Tray;
use crate::ui::{Avatar, Menu, MenuEntry, TextField, stroke, text, use_interaction, use_palette};

/// One device: avatar tile, name, meta line; the live variant carries
/// the ember stroke and dot, a failed one the red stroke and message.
#[derive(Clone, PartialEq)]
pub struct DeviceRow {
    entry: Entry,
    menu_owner: State<Option<DeviceKey>>,
    expanded: State<Option<Uuid>>,
}

impl DeviceRow {
    pub fn new(
        entry: Entry,
        menu_owner: State<Option<DeviceKey>>,
        expanded: State<Option<Uuid>>,
    ) -> Self {
        Self {
            entry,
            menu_owner,
            expanded,
        }
    }
}

/// Meta line, its colour, the name colour and the row stroke.
struct Look {
    meta: String,
    meta_color: crate::theme::Rgb,
    name_color: crate::theme::Rgb,
    stroke: Option<Border>,
}

fn look(entry: &Entry, p: &crate::theme::Palette) -> Look {
    match &entry.kind {
        EntryKind::Live(info) => {
            let elapsed = info.since.map_or(0, |s| s.elapsed().as_secs());
            let meta = match (info.reconnecting, &info.resolution) {
                (Some(attempt), _) => format!("Reconnecting · attempt {attempt}"),
                (None, Some(res)) => format!("Casting {} · {res}", clock(elapsed)),
                (None, None) => format!("Casting · {}", clock(elapsed)),
            };
            Look {
                meta,
                meta_color: p.fg_muted,
                name_color: p.fg_default,
                stroke: Some(stroke(p.accent, 2.)),
            }
        }
        EntryKind::Failed { message } => Look {
            meta: message.clone(),
            meta_color: p.signal_error,
            name_color: p.fg_default,
            stroke: Some(stroke(p.signal_error, 2.)),
        },
        EntryKind::Nearby { meta, dimmed } => Look {
            meta: meta.clone(),
            meta_color: p.fg_muted,
            name_color: if *dimmed { p.fg_muted } else { p.fg_default },
            stroke: None,
        },
        EntryKind::Paired { meta } => Look {
            meta: meta.clone(),
            meta_color: p.fg_muted,
            name_color: p.fg_muted,
            stroke: None,
        },
        EntryKind::Starting { .. } => Look {
            meta: String::new(),
            meta_color: p.fg_muted,
            name_color: p.fg_default,
            stroke: None,
        },
    }
}

impl Component for DeviceRow {
    fn render(&self) -> impl IntoElement {
        let p = use_palette();
        let interaction = use_interaction();
        let editing = use_state(|| false);
        let draft = use_state(String::new);
        // Re-renders the live clock every second.
        let _tick = use_ticker();
        let menu_owner = self.menu_owner;
        let mut expanded = self.expanded;
        let entry = self.entry.clone();
        let menu_open = menu_owner.read().as_ref() == Some(&entry.key);
        let live = matches!(entry.kind, EntryKind::Live(_));
        let look = look(&entry, &p);
        let border = if interaction.keyboard_focused() {
            Some(stroke(p.focus_ring, 2.))
        } else {
            look.stroke.clone()
        };
        let bg = if interaction.hovered() && !live {
            p.bg_canvas
        } else {
            p.bg_surface
        };

        let press = {
            let entry = entry.clone();
            move |()| match (&entry.kind, entry.id) {
                (EntryKind::Live(_), Some(id)) => expanded.set(Some(id)),
                (EntryKind::Nearby { .. } | EntryKind::Failed { .. }, Some(id)) => {
                    Tray::get().cast(id);
                }
                _ => Tray::get().open_page(Page::Devices),
            }
        };
        let open_menu = {
            let key = entry.key.clone();
            move || {
                let mut owner = menu_owner;
                owner.set(Some(key.clone()));
            }
        };
        let on_key = {
            let open_menu = open_menu.clone();
            move |e: Event<KeyboardEventData>| {
                let context = e.key == Key::Named(NamedKey::ContextMenu)
                    || (e.key == Key::Named(NamedKey::F10) && e.modifiers.shift());
                if context {
                    open_menu();
                }
            }
        };

        let name_slot = name_slot(&entry, &look, editing, draft);

        let more = MoreButton {
            visible: interaction.hovered() || interaction.keyboard_focused() || menu_open,
            on_press: EventHandler::new({
                let open_menu = open_menu.clone();
                move |()| open_menu()
            }),
        };

        let menu = menu_open.then(|| context_menu(&entry, editing, draft, menu_owner));

        let row = rect()
            .width(Size::fill())
            .height(Size::px(44.))
            .corner_radius(radius::SM)
            .background(Color::from(bg))
            .map(border, Rect::border)
            .padding(Gaps::new(0., 8., 0., 8.))
            .horizontal()
            .content(Content::Flex)
            .cross_align(Alignment::Center)
            .spacing(8.)
            .on_key_down(on_key)
            .on_secondary_down(move |_| open_menu())
            .child(Avatar::compact(&p, entry.code(), live))
            .child(rect().width(Size::flex(1.)).child(name_slot))
            .maybe_child(live.then(|| crate::ui::dot(p.accent, 8.)))
            .maybe_child((!live).then(|| more.into_element()));
        let row = interaction.attach(
            row,
            !*editing.read(),
            AccessibilityRole::ListItem,
            Some(EventHandler::new(press)),
        );

        let why = why_card(&entry);

        rect()
            .width(Size::fill())
            .spacing(8.)
            .child(row)
            .maybe_child(why)
            .maybe_child(menu.map(|menu| {
                rect()
                    .position(Position::new_absolute().top(44.).right(0.))
                    .layer(Layer::Overlay)
                    .child(menu)
            }))
    }
}

/// A start that failed for want of an encoder explains itself; other
/// failures stay a single red line.
fn why_card(entry: &Entry) -> Option<WhyCard> {
    match &entry.kind {
        EntryKind::Failed { message } if message.to_lowercase().contains("encoder") => {
            Some(WhyCard {
                message: message.clone(),
            })
        }
        _ => None,
    }
}

/// The row's menu; `Rename…` swaps the name for an inline field.
fn context_menu(
    entry: &Entry,
    mut editing: State<bool>,
    mut draft: State<String>,
    mut menu_owner: State<Option<DeviceKey>>,
) -> Element {
    let name = entry.name.clone();
    let start_rename = move |()| {
        draft.set(name.clone());
        editing.set(true);
    };
    Menu::new(menu_entries(entry, start_rename), move |()| {
        menu_owner.set(None);
    })
    .into_element()
}

/// Name and meta line, or the rename field while renaming.
fn name_slot(
    entry: &Entry,
    look: &Look,
    mut editing: State<bool>,
    draft: State<String>,
) -> Element {
    if *editing.read() {
        let entry = entry.clone();
        return TextField::new(draft, entry.advertised.clone())
            .size(Size::fill(), 28.)
            .auto_focus()
            .on_submit(move |value: String| {
                let value = value.trim().to_owned();
                update_known(&entry, |known| {
                    known.alias = (!value.is_empty() && value != known.name).then_some(value);
                });
                editing.set(false);
            })
            .into_element();
    }
    rect()
        .width(Size::fill())
        .spacing(2.)
        .child(text(entry.name.clone(), size::BODY, look.name_color))
        .maybe_child(
            (!look.meta.is_empty())
                .then(|| text(look.meta.clone(), size::CAPTION, look.meta_color)),
        )
        .into_element()
}

/// The `⋯` glyph that opens the row's menu. Shown while the row is
/// hovered or focused; right-click and Shift+F10 open the same menu.
#[derive(Clone, PartialEq)]
struct MoreButton {
    visible: bool,
    on_press: EventHandler<()>,
}

impl Component for MoreButton {
    fn render(&self) -> impl IntoElement {
        let p = use_palette();
        let interaction = use_interaction();
        let color = if interaction.hovered() {
            p.fg_default
        } else {
            p.fg_muted
        };
        let el = rect()
            .width(Size::px(24.))
            .height(Size::px(24.))
            .corner_radius(radius::XS)
            .center()
            .maybe(self.visible, |el| {
                el.child(crate::ui::icon(crate::ui::Icon::More, 16., color))
            });
        interaction.attach(
            el,
            self.visible,
            AccessibilityRole::Button,
            Some(self.on_press.clone()),
        )
    }
}

/// The same actions as the window's device menu.
fn menu_entries(entry: &Entry, rename: impl FnMut(()) + 'static) -> Vec<MenuEntry> {
    let pin = entry.clone();
    let audio = entry.clone();
    let default = entry.key.clone();
    let forget = entry.key.clone();
    let mut entries = vec![
        MenuEntry::new("Rename…", rename),
        MenuEntry::new("Pin on top", move |()| {
            update_known(&pin, |known| known.pinned = !known.pinned);
        })
        .checked(entry.pinned),
        MenuEntry::new("Audio-only by default", move |()| {
            update_known(&audio, |known| known.audio_only = !known.audio_only);
        })
        .checked(entry.audio_only_default),
        MenuEntry::new("Set as default", move |()| {
            let mut services = Services::get();
            {
                let mut state = services.station.write_channel(AppChannel::Library);
                let library = &mut state.library;
                library.default_device = if library.default_device.as_ref() == Some(&default) {
                    None
                } else {
                    Some(default.clone())
                };
            }
            services.persist_library();
        })
        .checked(entry.is_default),
        MenuEntry::new("Forget", move |()| {
            let mut services = Services::get();
            services
                .station
                .write_channel(AppChannel::Library)
                .library
                .forget(&forget);
            services.persist_library();
        }),
    ];
    if let (EntryKind::Nearby { .. } | EntryKind::Failed { .. }, Some(id)) = (&entry.kind, entry.id)
        && !entry.audio_only_default
    {
        entries.insert(
            0,
            MenuEntry::new("Cast audio only", move |()| {
                Tray::get().cast_content(id, CastContent::AudioOnly);
            }),
        );
    }
    entries
}

/// Change the library entry of `entry` (creating it) and save.
fn update_known(entry: &Entry, change: impl FnOnce(&mut KnownDevice)) {
    let mut services = Services::get();
    {
        let mut state = services.station.write_channel(AppChannel::Library);
        change(
            state
                .library
                .known_mut(&entry.key, &entry.advertised, &entry.protocol),
        );
    }
    services.persist_library();
}
