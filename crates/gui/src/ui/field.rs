use std::borrow::Cow;

use freya::components::InputColorsThemePartial;
use freya::prelude::*;

use super::{stroke, text, use_palette};
use crate::theme::{MONO, SANS, radius, size};

/// A single-line text field: surface fill, `border` stroke, radius 8,
/// 16 px inset. The search box, IP entry and settings fields.
#[derive(Clone, PartialEq)]
pub struct TextField {
    value: State<String>,
    placeholder: Cow<'static, str>,
    width: Size,
    height: f32,
    monospace: bool,
    leading: Option<Cow<'static, str>>,
    on_submit: Option<EventHandler<String>>,
    on_validate: Option<EventHandler<InputValidator>>,
    auto_focus: bool,
    password: bool,
    a11y_id: Option<AccessibilityId>,
}

impl TextField {
    pub fn new(value: State<String>, placeholder: impl Into<Cow<'static, str>>) -> Self {
        Self {
            value,
            placeholder: placeholder.into(),
            width: Size::fill(),
            height: 40.,
            monospace: false,
            leading: None,
            on_submit: None,
            on_validate: None,
            auto_focus: false,
            password: false,
            a11y_id: None,
        }
    }

    #[must_use]
    pub fn size(mut self, width: impl Into<Size>, height: f32) -> Self {
        self.width = width.into();
        self.height = height;
        self
    }

    #[must_use]
    pub fn monospace(mut self) -> Self {
        self.monospace = true;
        self
    }

    /// Muted prefix drawn before the text (`⌘F ·`).
    #[must_use]
    pub fn leading(mut self, leading: impl Into<Cow<'static, str>>) -> Self {
        self.leading = Some(leading.into());
        self
    }

    #[must_use]
    pub fn on_submit(mut self, handler: impl FnMut(String) + 'static) -> Self {
        self.on_submit = Some(EventHandler::new(handler));
        self
    }

    /// Accept or refuse each edit (`v.set_valid(..)`), e.g. digits only.
    #[must_use]
    pub fn on_validate(mut self, handler: impl FnMut(InputValidator) + 'static) -> Self {
        self.on_validate = Some(EventHandler::new(handler));
        self
    }

    /// Hide what is typed.
    #[must_use]
    pub fn password(mut self) -> Self {
        self.password = true;
        self
    }

    /// Accessibility id of the input, so a shortcut can focus it.
    #[must_use]
    pub fn a11y_id(mut self, id: AccessibilityId) -> Self {
        self.a11y_id = Some(id);
        self
    }

    #[must_use]
    pub fn auto_focus(mut self) -> Self {
        self.auto_focus = true;
        self
    }
}

impl Component for TextField {
    fn render(&self) -> impl IntoElement {
        let p = use_palette();
        let transparent = Preference::Specific(Color::TRANSPARENT);
        let colors = InputColorsThemePartial {
            background: Some(transparent.clone()),
            focus_background: Some(transparent.clone()),
            border_fill: Some(transparent.clone()),
            focus_border_fill: Some(transparent),
            color: Some(Preference::Specific(Color::from(p.fg_default))),
            placeholder_color: Some(Preference::Specific(Color::from(p.fg_subtle))),
        };
        let input = Input::new(self.value)
            .placeholder(self.placeholder.clone())
            .width(Size::fill())
            .auto_focus(self.auto_focus)
            .theme_colors(colors)
            .maybe(self.password, |input| input.mode(InputMode::new_password()))
            .map(self.on_validate.clone(), Input::on_validate)
            .map(self.on_submit.clone(), Input::on_submit)
            .map(self.a11y_id, Input::a11y_id);
        rect()
            .width(self.width.clone())
            .height(Size::px(self.height))
            .background(Color::from(p.bg_surface))
            .border(stroke(p.border, p.card_stroke))
            .corner_radius(radius::SM)
            .padding(Gaps::new(0., 8., 0., 8.))
            .horizontal()
            .cross_align(Alignment::Center)
            .font_family(if self.monospace { MONO } else { SANS })
            .font_size(size::BODY)
            .maybe_child(
                self.leading
                    .clone()
                    .map(|lead| text(lead, size::BODY, p.fg_subtle).margin(Gaps::new(0., 0., 0., 8.))),
            )
            .child(input)
    }
}
