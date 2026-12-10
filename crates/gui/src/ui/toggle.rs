use freya::animation::{AnimNum, use_animation_transition};
use freya::prelude::*;

use super::{stroke, use_interaction, use_palette};
use crate::theme::{motion, radius};

/// The 44×24 switch: ember track when on, `surfaceAlt` when off, a 20 px
/// white knob 2 px from the edge.
#[derive(Clone, PartialEq)]
pub struct Toggle {
    on: bool,
    enabled: bool,
    compact: bool,
    on_change: Option<EventHandler<bool>>,
}

impl Toggle {
    pub fn new(on: bool) -> Self {
        Self {
            on,
            enabled: true,
            compact: false,
            on_change: None,
        }
    }

    #[must_use]
    pub fn enabled(mut self, enabled: bool) -> Self {
        self.enabled = enabled;
        self
    }

    /// The 32×20 switch with a 16 px knob (picker footer).
    #[must_use]
    pub fn compact(mut self) -> Self {
        self.compact = true;
        self
    }

    #[must_use]
    pub fn on_change(mut self, handler: impl FnMut(bool) + 'static) -> Self {
        self.on_change = Some(EventHandler::new(handler));
        self
    }
}

impl Component for Toggle {
    fn render(&self) -> impl IntoElement {
        let p = use_palette();
        let interaction = use_interaction();
        let (track_w, track_h, knob) = if self.compact {
            (32., 20., 16.)
        } else {
            (44., 24., 20.)
        };
        let knob_on = track_w - knob - 2.;
        let knob_x = use_animation_transition(self.on, move |from, to| {
            AnimNum::new(if from { knob_on } else { 2. }, if to { knob_on } else { 2. })
                .time(motion::STATE_MS)
        });
        let enabled = self.enabled && self.on_change.is_some();
        let on = self.on;
        let on_change = self.on_change.clone();
        let track = if on { p.accent } else { p.bg_surface_alt };
        let el = rect()
            .width(Size::px(track_w))
            .height(Size::px(track_h))
            .corner_radius(radius::PILL)
            .background(Color::from(track))
            .opacity(if self.enabled { 1. } else { 0.5 })
            .maybe(interaction.keyboard_focused(), |el| {
                el.border(stroke(p.focus_ring, 2.))
            })
            .child(
                rect()
                    .position(Position::new_absolute().left(knob_x.read().value()).top(2.))
                    .width(Size::px(knob))
                    .height(Size::px(knob))
                    .corner_radius(radius::PILL)
                    .background(Color::WHITE),
            );
        interaction
            .attach(
                el,
                enabled,
                AccessibilityRole::Switch,
                Some(EventHandler::new(move |()| {
                    if let Some(handler) = &on_change {
                        handler.call(!on);
                    }
                })),
            )
    }
}
