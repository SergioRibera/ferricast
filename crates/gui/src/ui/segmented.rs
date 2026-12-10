use std::borrow::Cow;

use freya::prelude::*;

use super::{stroke, text, use_interaction, use_palette};
use crate::theme::{radius, size};

/// Track with pill options; the selected one is a surface-white pill.
/// Devices tabs: 320×40 track, 100×32 pills. Picker tabs stretch.
#[derive(Clone, PartialEq)]
pub struct Segmented<T: Copy + PartialEq + 'static> {
    options: Vec<(T, Cow<'static, str>)>,
    selected: T,
    width: Size,
    pill_width: Size,
    height: f32,
    font_size: f32,
    on_change: EventHandler<T>,
}

impl<T: Copy + PartialEq + 'static> Segmented<T> {
    pub fn new(
        options: Vec<(T, Cow<'static, str>)>,
        selected: T,
        on_change: impl FnMut(T) + 'static,
    ) -> Self {
        Self {
            options,
            selected,
            width: Size::Inner,
            pill_width: Size::px(100.),
            height: 40.,
            font_size: size::LABEL,
            on_change: EventHandler::new(on_change),
        }
    }

    /// Each pill takes an equal share of the track instead of 100 px.
    #[must_use]
    pub fn stretch(mut self) -> Self {
        self.pill_width = Size::flex(1.);
        self
    }

    /// Width of the track; by default it wraps its pills.
    #[must_use]
    pub fn width(mut self, width: impl Into<Size>) -> Self {
        self.width = width.into();
        self
    }

    #[must_use]
    pub fn height(mut self, height: f32) -> Self {
        self.height = height;
        self
    }

    #[must_use]
    pub fn font_size(mut self, font_size: f32) -> Self {
        self.font_size = font_size;
        self
    }
}

impl<T: Copy + PartialEq + 'static> Component for Segmented<T> {
    fn render(&self) -> impl IntoElement {
        let p = use_palette();
        rect()
            .width(self.width.clone())
            .height(Size::px(self.height))
            .corner_radius(radius::ROW)
            .background(Color::from(p.bg_surface_alt))
            .padding(Gaps::new(4., 4., 4., 4.))
            .horizontal()
            .content(Content::Flex)
            .spacing(4.)
            .children(self.options.iter().map(|(value, label)| {
                SegmentPill {
                    label: label.clone(),
                    active: *value == self.selected,
                    width: self.pill_width.clone(),
                    font_size: self.font_size,
                    on_press: {
                        let value = *value;
                        let on_change = self.on_change.clone();
                        EventHandler::new(move |()| on_change.call(value))
                    },
                }
                .into_element()
            }))
    }
}

#[derive(Clone, PartialEq)]
struct SegmentPill {
    label: Cow<'static, str>,
    active: bool,
    width: Size,
    font_size: f32,
    on_press: EventHandler<()>,
}

impl Component for SegmentPill {
    fn render(&self) -> impl IntoElement {
        let p = use_palette();
        let interaction = use_interaction();
        let (bg, fg) = if self.active {
            (p.bg_surface, p.fg_default)
        } else if interaction.hovered() {
            (p.bg_canvas, p.fg_default)
        } else {
            (p.bg_surface_alt, p.fg_muted)
        };
        let el = rect()
            .width(self.width.clone())
            .height(Size::fill())
            .corner_radius(radius::SM)
            .background(Color::from(bg))
            .maybe(interaction.keyboard_focused(), |el| {
                el.border(stroke(p.focus_ring, 2.))
            })
            .center()
            .child(text(self.label.clone(), self.font_size, fg));
        interaction
            .attach(
                el,
                true,
                AccessibilityRole::Tab,
                Some(self.on_press.clone()),
            )
    }
}
