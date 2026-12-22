use std::borrow::Cow;
use std::time::Duration;

use freya::prelude::*;

use super::{Icon, icon, stroke, use_interaction, use_palette};
use crate::theme::{radius, size};

/// How long the pointer rests on the button before its label shows.
const TOOLTIP_DELAY: Duration = Duration::from_millis(400);
/// Side of the square button.
const SIDE: f32 = 28.;

/// A square button that shows only `icon`; its label is the accessible
/// name and shows as a tooltip under it on hover or keyboard focus.
#[derive(Clone, PartialEq)]
pub struct IconButton {
    icon: Icon,
    label: Cow<'static, str>,
    on_press: Option<EventHandler<()>>,
}

impl IconButton {
    pub fn new(icon: Icon, label: impl Into<Cow<'static, str>>) -> Self {
        Self {
            icon,
            label: label.into(),
            on_press: None,
        }
    }

    #[must_use]
    pub fn on_press(mut self, handler: impl FnMut(()) + 'static) -> Self {
        self.on_press = Some(EventHandler::new(handler));
        self
    }
}

impl Component for IconButton {
    fn render(&self) -> impl IntoElement {
        let p = use_palette();
        let interaction = use_interaction();
        let mut rested = use_state(|| false);
        let hovered = interaction.hovered();
        // The label shows once the pointer has rested, at once on focus.
        use_side_effect(move || {
            if *interaction.hovering.read() {
                spawn(async move {
                    tokio::time::sleep(TOOLTIP_DELAY).await;
                    if *interaction.hovering.peek() {
                        rested.set(true);
                    }
                });
            } else {
                rested.set_if_modified(false);
            }
        });
        let tooltip = *rested.read() || interaction.keyboard_focused();
        let fg = if hovered || interaction.keyboard_focused() {
            p.fg_default
        } else {
            p.fg_muted
        };
        let el = rect()
            .width(Size::px(SIDE))
            .height(Size::px(SIDE))
            .corner_radius(radius::SM)
            .maybe(hovered, |el| el.background(Color::from(p.bg_surface_alt)))
            .maybe(interaction.keyboard_focused(), |el| {
                el.border(stroke(p.focus_ring, 2.))
            })
            .center()
            .a11y_alt(self.label.clone().into_owned())
            .child(icon(self.icon, 16., fg))
            .maybe_child(tooltip.then(|| {
                rect()
                    .position(Position::new_absolute().top(SIDE + 6.).right(0.))
                    .layer(Layer::Overlay)
                    .interactive(false)
                    .padding(Gaps::new(4., 8., 4., 8.))
                    .corner_radius(radius::XS)
                    .background(Color::from(p.fg_default))
                    .child(
                        label()
                            .text(self.label.clone())
                            .font_family(crate::theme::SANS)
                            .font_size(size::CAPTION)
                            .color(Color::from(p.bg_surface))
                            .max_lines(1),
                    )
            }));
        interaction.attach(
            el,
            self.on_press.is_some(),
            AccessibilityRole::Button,
            self.on_press.clone(),
        )
    }
}
