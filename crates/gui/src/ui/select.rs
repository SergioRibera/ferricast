use std::borrow::Cow;

use freya::prelude::*;

use super::{Menu, MenuEntry, stroke, text, use_interaction, use_palette};
use crate::theme::{radius, size};

/// Dropdown: a 32 px surface trigger with a `⌄` chevron 24 px from the
/// right edge; pressing it opens a [`Menu`] of the options under it with
/// the current one checked.
#[derive(Clone, PartialEq)]
pub struct Select<T: Clone + PartialEq + 'static> {
    options: Vec<(T, Cow<'static, str>)>,
    selected: T,
    width: f32,
    on_change: EventHandler<T>,
}

impl<T: Clone + PartialEq + 'static> Select<T> {
    pub fn new(
        options: Vec<(T, Cow<'static, str>)>,
        selected: T,
        on_change: impl FnMut(T) + 'static,
    ) -> Self {
        Self {
            options,
            selected,
            width: 200.,
            on_change: EventHandler::new(on_change),
        }
    }

    #[must_use]
    pub fn width(mut self, width: f32) -> Self {
        self.width = width;
        self
    }
}

impl<T: Clone + PartialEq + 'static> Component for Select<T> {
    fn render(&self) -> impl IntoElement {
        let p = use_palette();
        let interaction = use_interaction();
        let mut open = use_state(|| false);
        let current = self
            .options
            .iter()
            .find(|(v, _)| *v == self.selected)
            .map_or(Cow::Borrowed(""), |(_, l)| l.clone());
        let border = if interaction.keyboard_focused() || *open.read() {
            stroke(p.focus_ring, if *open.read() { 1. } else { 2. })
        } else {
            stroke(p.border, p.card_stroke)
        };
        let trigger = rect()
            .width(Size::px(self.width))
            .height(Size::px(32.))
            .corner_radius(radius::SM)
            .background(Color::from(p.bg_surface))
            .border(border)
            .padding(Gaps::new(0., 18., 0., 12.))
            .horizontal()
            .content(Content::Flex)
            .cross_align(Alignment::Center)
            .child(
                rect()
                    .width(Size::flex(1.))
                    .child(text(current, size::BODY, p.fg_default)),
            )
            .child(text("⌄", size::BODY, p.fg_muted));
        let trigger = interaction.attach(
            trigger,
            true,
            AccessibilityRole::ComboBox,
            Some(EventHandler::new(move |()| open.toggle())),
        );
        let entries = self
            .options
            .iter()
            .map(|(value, label)| {
                let value = value.clone();
                let on_change = self.on_change.clone();
                MenuEntry::new(label.clone(), move |()| on_change.call(value.clone())).checked(
                    self.options
                        .iter()
                        .any(|(v, l)| v == &self.selected && l == label),
                )
            })
            .collect::<Vec<_>>();
        rect()
            .width(Size::px(self.width))
            .child(trigger)
            .maybe_child(open.read().then(|| {
                rect()
                    .position(Position::new_absolute().top(36.).left(0.))
                    .child(Menu::new(entries, move |()| open.set(false)).width(self.width))
            }))
    }
}
