use std::borrow::Cow;

use freya::prelude::*;

use super::{Icon, icon, stroke, text, use_interaction, use_palette};
use crate::theme::{Palette, Rgb, radius, size};

/// Button looks from the components page plus the two flat variants the
/// screens use.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum ButtonKind {
    /// Ember fill, the one primary action of a surface.
    Primary,
    /// Surface fill with a `border` stroke.
    #[default]
    Ghost,
    /// Error-red fill (`Stop casting`).
    Danger,
    /// Surface fill, no stroke: CTAs inside a tinted empty-state card.
    Plain,
    /// Canvas fill with a `border` stroke (`Open rules…`, `Nothing to do`).
    Quiet,
    /// The tinted, inert `No encoder` look.
    Disabled,
}

struct Look {
    bg: Rgb,
    bg_hover: Rgb,
    bg_pressed: Rgb,
    fg: Rgb,
    border: Option<Rgb>,
}

impl ButtonKind {
    fn look(self, p: &Palette) -> Look {
        match self {
            Self::Primary => Look {
                bg: p.accent,
                bg_hover: p.accent_hover,
                bg_pressed: p.accent_pressed,
                fg: p.fg_on_accent,
                border: None,
            },
            Self::Ghost => Look {
                bg: p.bg_surface,
                bg_hover: p.bg_surface_alt,
                bg_pressed: p.border,
                fg: p.fg_default,
                border: Some(p.border),
            },
            Self::Danger => Look {
                bg: p.signal_error,
                bg_hover: p.accent_pressed,
                bg_pressed: p.accent_pressed,
                fg: p.fg_on_accent,
                border: None,
            },
            Self::Plain => Look {
                bg: p.bg_surface,
                bg_hover: p.bg_canvas,
                bg_pressed: p.border,
                fg: p.fg_default,
                border: None,
            },
            Self::Quiet => Look {
                bg: p.bg_canvas,
                bg_hover: p.bg_surface_alt,
                bg_pressed: p.border,
                fg: p.fg_default,
                border: Some(p.border),
            },
            Self::Disabled => Look {
                bg: p.bg_surface_alt,
                bg_hover: p.bg_surface_alt,
                bg_pressed: p.bg_surface_alt,
                fg: p.fg_subtle,
                border: None,
            },
        }
    }
}

/// A labelled button. Defaults to the 160×40 radius-8 shape with a 13 px
/// label; screens resize it where their layout needs another size.
#[derive(Clone, PartialEq)]
pub struct Button {
    label: Cow<'static, str>,
    icon: Option<Icon>,
    kind: ButtonKind,
    width: Size,
    height: f32,
    font_size: f32,
    radius: f32,
    fg: Option<Rgb>,
    align_start: bool,
    on_press: Option<EventHandler<()>>,
}

impl Button {
    pub fn new(label: impl Into<Cow<'static, str>>) -> Self {
        Self {
            label: label.into(),
            icon: None,
            kind: ButtonKind::default(),
            width: Size::px(160.),
            height: 40.,
            font_size: size::BODY,
            radius: radius::SM,
            fg: None,
            align_start: false,
            on_press: None,
        }
    }

    #[must_use]
    pub fn kind(mut self, kind: ButtonKind) -> Self {
        self.kind = kind;
        self
    }

    /// A glyph before the label.
    #[must_use]
    pub fn icon(mut self, icon: Icon) -> Self {
        self.icon = Some(icon);
        self
    }

    #[must_use]
    pub fn primary(self) -> Self {
        self.kind(ButtonKind::Primary)
    }

    #[must_use]
    pub fn size(mut self, width: impl Into<Size>, height: f32) -> Self {
        self.width = width.into();
        self.height = height;
        self
    }

    #[must_use]
    pub fn font_size(mut self, font_size: f32) -> Self {
        self.font_size = font_size;
        self
    }

    #[must_use]
    pub fn radius(mut self, radius: f32) -> Self {
        self.radius = radius;
        self
    }

    /// Override the label colour (the red `No encoder` label).
    #[must_use]
    pub fn label_color(mut self, color: Rgb) -> Self {
        self.fg = Some(color);
        self
    }

    /// Left-align the label with a 12 px inset instead of centring it.
    #[must_use]
    pub fn align_start(mut self) -> Self {
        self.align_start = true;
        self
    }

    #[must_use]
    pub fn on_press(mut self, handler: impl FnMut(()) + 'static) -> Self {
        self.on_press = Some(EventHandler::new(handler));
        self
    }
}

impl Component for Button {
    fn render(&self) -> impl IntoElement {
        let p = use_palette();
        let interaction = use_interaction();
        let enabled = self.kind != ButtonKind::Disabled && self.on_press.is_some();
        let look = self.kind.look(&p);
        let bg = if enabled && interaction.pressed() {
            look.bg_pressed
        } else if enabled && interaction.hovered() {
            look.bg_hover
        } else {
            look.bg
        };
        let border = if interaction.keyboard_focused() {
            Some(stroke(p.focus_ring, 2.))
        } else {
            look.border.map(|c| stroke(c, 1.))
        };
        let fg = self.fg.unwrap_or(look.fg);
        let el = rect()
            .width(self.width.clone())
            .height(Size::px(self.height))
            .corner_radius(self.radius)
            .background(Color::from(bg))
            .map(border, Rect::border)
            .horizontal()
            .main_align(if self.align_start {
                Alignment::Start
            } else {
                Alignment::Center
            })
            .cross_align(Alignment::Center)
            .padding(Gaps::new(0., 12., 0., 12.))
            .spacing(6.)
            .maybe_child(self.icon.map(|i| icon(i, self.font_size + 2., fg)))
            .child(text(self.label.clone(), self.font_size, fg));
        interaction.attach(
            el,
            enabled,
            AccessibilityRole::Button,
            self.on_press.clone(),
        )
    }
}
