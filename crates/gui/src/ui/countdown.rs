use std::time::Duration;

use freya::prelude::*;

use super::{text, use_interaction, use_palette};
use crate::theme::{radius, size};

/// Accept button with its own auto-reject timer: a 3 px ember border, an
/// ember fill that drains right-to-left over `seconds`, and a 4 px
/// `accent_soft` strip along the bottom. `on_expire` fires once when it
/// empties. With `reduced_motion` the fill drops in three steps.
#[derive(Clone, PartialEq)]
pub struct CountdownButton {
    label: &'static str,
    seconds: u32,
    width: f32,
    height: f32,
    reduced_motion: bool,
    on_press: EventHandler<()>,
    on_expire: EventHandler<()>,
}

impl CountdownButton {
    pub fn new(
        label: &'static str,
        seconds: u32,
        on_press: impl FnMut(()) + 'static,
        on_expire: impl FnMut(()) + 'static,
    ) -> Self {
        Self {
            label,
            seconds,
            width: 192.,
            height: 56.,
            reduced_motion: false,
            on_press: EventHandler::new(on_press),
            on_expire: EventHandler::new(on_expire),
        }
    }

    #[must_use]
    pub fn size(mut self, width: f32, height: f32) -> Self {
        self.width = width;
        self.height = height;
        self
    }

    #[must_use]
    pub fn reduced_motion(mut self, reduced: bool) -> Self {
        self.reduced_motion = reduced;
        self
    }
}

impl Component for CountdownButton {
    fn render(&self) -> impl IntoElement {
        let p = use_palette();
        let interaction = use_interaction();
        let mut elapsed_ms = use_state(|| 0_u64);
        let total_ms = u64::from(self.seconds) * 1000;
        let on_expire = self.on_expire.clone();
        use_hook(move || {
            spawn(async move {
                const TICK: u64 = 50;
                loop {
                    tokio::time::sleep(Duration::from_millis(TICK)).await;
                    let next = *elapsed_ms.read() + TICK;
                    elapsed_ms.set(next.min(total_ms));
                    if next >= total_ms {
                        on_expire.call(());
                        break;
                    }
                }
            });
        });
        #[expect(
            clippy::cast_precision_loss,
            reason = "milliseconds of a 15 s timer fit an f32 exactly"
        )]
        let mut remaining = 1. - (*elapsed_ms.read() as f32 / total_ms.max(1) as f32);
        if self.reduced_motion {
            remaining = if remaining > 0.5 {
                1.
            } else if remaining > 0. {
                0.5
            } else {
                0.
            };
        }
        let inner_w = self.width - 4.;
        let el = rect()
            .width(Size::px(self.width))
            .height(Size::px(self.height))
            .corner_radius(radius::ROW)
            .background(Color::from(p.bg_surface))
            .overflow(Overflow::Clip)
            .border(
                Border::new()
                    .fill(Color::from(p.accent))
                    .width(if interaction.keyboard_focused() { 4. } else { 3. })
                    .alignment(BorderAlignment::Inner),
            )
            .child(
                rect()
                    .position(Position::new_absolute().left(2.).top(2.))
                    .width(Size::px(inner_w * remaining))
                    .height(Size::px(self.height - 4.))
                    .corner_radius(radius::SM)
                    .background(Color::from(if interaction.hovered() {
                        p.accent_hover
                    } else {
                        p.accent
                    })),
            )
            .child(
                rect()
                    .position(Position::new_absolute().left(0.).bottom(0.))
                    .width(Size::px(self.width * remaining))
                    .height(Size::px(4.))
                    .background(Color::from(p.accent_soft)),
            )
            .child(
                rect()
                    .expanded()
                    .center()
                    .child(text(
                        self.label,
                        size::BODY_LG,
                        if remaining > 0.5 { p.fg_on_accent } else { p.accent },
                    )),
            );
        interaction.attach(
            el,
            true,
            AccessibilityRole::Button,
            Some(self.on_press.clone()),
        )
    }
}
