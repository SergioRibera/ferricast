use std::borrow::Cow;

use freya::prelude::*;

use super::{text, use_interaction, use_palette};
use crate::theme::{radius, size};

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum ToastTone {
    Info,
    Warn,
    Error,
}

/// Inverted 68 px notice with a 4 px tone stripe on the left: the message
/// on top, an optional ember action under it.
#[derive(Clone, PartialEq)]
pub struct Toast {
    tone: ToastTone,
    message: Cow<'static, str>,
    detail: Option<Cow<'static, str>>,
    action: Option<(Cow<'static, str>, EventHandler<()>)>,
    width: Size,
}

impl Toast {
    pub fn new(tone: ToastTone, message: impl Into<Cow<'static, str>>) -> Self {
        Self {
            tone,
            message: message.into(),
            detail: None,
            action: None,
            width: Size::px(440.),
        }
    }

    /// A muted second line above the action (`Falling back to AAC-LC…`).
    #[must_use]
    pub fn detail(mut self, detail: impl Into<Cow<'static, str>>) -> Self {
        self.detail = Some(detail.into());
        self
    }

    #[must_use]
    pub fn action(
        mut self,
        label: impl Into<Cow<'static, str>>,
        handler: impl FnMut(()) + 'static,
    ) -> Self {
        self.action = Some((label.into(), EventHandler::new(handler)));
        self
    }

    #[must_use]
    pub fn width(mut self, width: impl Into<Size>) -> Self {
        self.width = width.into();
        self
    }
}

impl Component for Toast {
    fn render(&self) -> impl IntoElement {
        let p = use_palette();
        let interaction = use_interaction();
        let stripe = match self.tone {
            ToastTone::Info => p.accent,
            ToastTone::Warn => p.signal_warn,
            ToastTone::Error => p.signal_error,
        };
        let action = self.action.clone().map(|(label, handler)| {
            let color = if interaction.hovered() {
                p.inverse_fg
            } else {
                p.accent_soft
            };
            interaction.attach(
                rect().child(text(label, size::LABEL, color)),
                true,
                AccessibilityRole::Link,
                Some(handler),
            )
        });
        rect()
            .width(self.width.clone())
            .min_height(Size::px(68.))
            .corner_radius(radius::ROW)
            .overflow(Overflow::Clip)
            .background(Color::from(p.inverse_bg))
            .horizontal()
            .a11y_role(AccessibilityRole::Status)
            .child(
                rect()
                    .width(Size::px(4.))
                    .height(Size::fill())
                    .background(Color::from(stripe)),
            )
            .child(
                rect()
                    .width(Size::flex(1.))
                    .padding(Gaps::new(14., 16., 14., 16.))
                    .spacing(6.)
                    .child(text(self.message.clone(), size::BODY, p.inverse_fg))
                    .maybe_child(
                        self.detail
                            .clone()
                            .map(|d| text(d, size::CAPTION, p.fg_subtle)),
                    )
                    .maybe_child(action),
            )
            .content(Content::Flex)
    }
}
