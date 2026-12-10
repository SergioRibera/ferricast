use std::borrow::Cow;

use freya::prelude::*;

use super::{mono, stroke, text, use_interaction, use_palette};
use crate::theme::{radius, size};

/// One row of a [`Menu`]: label, optional check and shortcut glyph.
#[derive(Clone, PartialEq)]
pub struct MenuEntry {
    pub label: Cow<'static, str>,
    pub checked: bool,
    pub shortcut: Option<&'static str>,
    pub on_select: EventHandler<()>,
}

impl MenuEntry {
    pub fn new(label: impl Into<Cow<'static, str>>, on_select: impl FnMut(()) + 'static) -> Self {
        Self {
            label: label.into(),
            checked: false,
            shortcut: None,
            on_select: EventHandler::new(on_select),
        }
    }

    #[must_use]
    pub fn checked(mut self, checked: bool) -> Self {
        self.checked = checked;
        self
    }

    #[must_use]
    pub fn shortcut(mut self, shortcut: &'static str) -> Self {
        self.shortcut = Some(shortcut);
        self
    }
}

/// The context menu box: 240 wide, surface fill, 1 px `border`, radius
/// 10, 32 px rows every 36 px, 8 px top and 16 px bottom padding.
/// Escape or a press outside calls `on_dismiss`.
#[derive(Clone, PartialEq)]
pub struct Menu {
    entries: Vec<MenuEntry>,
    width: f32,
    shortcut_width: f32,
    on_dismiss: EventHandler<()>,
}

impl Menu {
    pub fn new(entries: Vec<MenuEntry>, on_dismiss: impl FnMut(()) + 'static) -> Self {
        Self {
            entries,
            width: 240.,
            shortcut_width: 18.,
            on_dismiss: EventHandler::new(on_dismiss),
        }
    }

    #[must_use]
    pub fn width(mut self, width: f32) -> Self {
        self.width = width;
        self
    }

    /// Width of the shortcut column, for shortcuts longer than `⌘R`.
    #[must_use]
    pub fn shortcut_width(mut self, width: f32) -> Self {
        self.shortcut_width = width;
        self
    }
}

impl Component for Menu {
    fn render(&self) -> impl IntoElement {
        let p = use_palette();
        let mut inside = use_state(|| false);
        let dismiss_key = self.on_dismiss.clone();
        let dismiss_click = self.on_dismiss.clone();
        let on_dismiss = self.on_dismiss.clone();
        rect()
            .width(Size::px(self.width))
            .background(Color::from(p.bg_surface))
            .border(
                Border::new()
                    .fill(Color::from(p.border))
                    .width(p.card_stroke)
                    .alignment(BorderAlignment::Outer),
            )
            .corner_radius(radius::ROW)
            .overflow(Overflow::Clip)
            .padding(Gaps::new(8., 0., 16., 0.))
            .spacing(4.)
            .layer(Layer::Overlay)
            .a11y_role(AccessibilityRole::Menu)
            .on_pointer_over(move |_| inside.set_if_modified(true))
            .on_pointer_out(move |_| inside.set_if_modified(false))
            .on_global_pointer_down(move |_| {
                if !*inside.read() {
                    dismiss_click.call(());
                }
            })
            .on_global_key_down(move |e: Event<KeyboardEventData>| {
                if e.key == Key::Named(NamedKey::Escape) {
                    dismiss_key.call(());
                }
            })
            .children(self.entries.iter().map(|entry| {
                MenuRow {
                    entry: entry.clone(),
                    shortcut_width: self.shortcut_width,
                    on_dismiss: on_dismiss.clone(),
                }
                .into_element()
            }))
    }
}

#[derive(Clone, PartialEq)]
struct MenuRow {
    entry: MenuEntry,
    shortcut_width: f32,
    on_dismiss: EventHandler<()>,
}

impl Component for MenuRow {
    fn render(&self) -> impl IntoElement {
        let p = use_palette();
        let interaction = use_interaction();
        let highlighted = interaction.hovered() || interaction.keyboard_focused();
        let on_select = self.entry.on_select.clone();
        let on_dismiss = self.on_dismiss.clone();
        let el = rect()
            .width(Size::fill())
            .height(Size::px(32.))
            .corner_radius(6.)
            .background(Color::from(if highlighted {
                p.bg_surface_alt
            } else {
                p.bg_surface
            }))
            .padding(Gaps::new(0., 12., 0., 12.))
            .horizontal()
            .content(Content::Flex)
            .cross_align(Alignment::Center)
            .child(
                rect()
                    .width(Size::flex(1.))
                    .child(text(self.entry.label.clone(), size::BODY, p.fg_default)),
            )
            .child(
                rect()
                    .width(Size::px(30.))
                    .maybe_child(
                        self.entry
                            .checked
                            .then(|| text("✓", size::BODY, p.accent)),
                    ),
            )
            .child(
                rect()
                    .width(Size::px(self.shortcut_width))
                    .maybe_child(
                        self.entry
                            .shortcut
                            .map(|s| mono(s, size::CAPTION, p.fg_muted)),
                    ),
            );
        interaction
            .attach(
                el,
                true,
                AccessibilityRole::MenuItem,
                Some(EventHandler::new(move |()| {
                    on_select.call(());
                    on_dismiss.call(());
                })),
            )
            .maybe(interaction.keyboard_focused(), |el| {
                el.border(stroke(p.focus_ring, 2.))
            })
    }
}
