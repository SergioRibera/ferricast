//! Styled primitives every ferricast surface is built from.
//!
//! Geometry and colours follow `design/spec/01-foundations-components.md`.
//! Components read the palette through [`use_palette`]; plain builder
//! functions take it as an argument.

use std::borrow::Cow;

use freya::prelude::*;
use freya::radio::use_radio;

use crate::app::{AppChannel, AppState};
use crate::theme::{MONO, Palette, ResolvedTheme, Rgb, SANS, resolve};

mod avatar;
mod button;
mod chip;
mod countdown;
mod field;
mod menu;
mod progress;
mod segmented;
mod select;
mod toast;
mod toggle;

pub use avatar::Avatar;
pub use button::{Button, ButtonKind};
pub use chip::{Chip, ChipTone};
pub use countdown::CountdownButton;
pub use field::TextField;
pub use menu::{Menu, MenuEntry};
pub use progress::progress_bar;
pub use segmented::Segmented;
pub use select::Select;
pub use toast::{Toast, ToastTone};
pub use toggle::Toggle;

/// The resolved theme of the current window: the user's choice from the
/// shared state, `System` resolved against the OS preference.
pub fn use_theme() -> ResolvedTheme {
    let radio = use_radio::<AppState, AppChannel>(AppChannel::Theme);
    let os_dark =
        *Platform::get().current_window().preferred_theme.read() == PreferredTheme::Dark;
    resolve(radio.read().theme, os_dark)
}

/// Palette of the current window. See [`use_theme`].
pub fn use_palette() -> Palette {
    use_theme().palette()
}

/// Single-line Inter text at the file's 1.2 line height, ellipsised when
/// it does not fit.
pub fn text(content: impl Into<Cow<'static, str>>, size: f32, color: Rgb) -> Label {
    label()
        .text(content)
        .font_family(SANS)
        .font_size(size)
        .line_height(1.2)
        .color(Color::from(color))
        .max_lines(1)
        .text_overflow(TextOverflow::Ellipsis)
}

/// Single-line JetBrains Mono text.
pub fn mono(content: impl Into<Cow<'static, str>>, size: f32, color: Rgb) -> Label {
    text(content, size, color).font_family(MONO)
}

/// Wrapping Inter text for hints and body copy.
pub fn paragraph_text(content: impl Into<Cow<'static, str>>, size: f32, color: Rgb) -> Label {
    label()
        .text(content)
        .font_family(SANS)
        .font_size(size)
        .line_height(1.2)
        .color(Color::from(color))
        .width(Size::fill())
}

/// A 1 px inner stroke in `color`.
#[must_use]
pub fn stroke(color: Rgb, width: f32) -> Border {
    Border::new()
        .fill(Color::from(color))
        .width(width)
        .alignment(BorderAlignment::Inner)
}

/// The white card every list row and settings block sits in: surface
/// fill, `border` stroke, radius 10.
pub fn card(p: &Palette) -> Rect {
    rect()
        .width(Size::fill())
        .background(Color::from(p.bg_surface))
        .border(stroke(p.border, p.card_stroke))
        .corner_radius(crate::theme::radius::ROW)
}

/// A filled rect used as a 1 px divider.
pub fn divider(p: &Palette) -> Rect {
    rect()
        .width(Size::fill())
        .height(Size::px(1.))
        .background(Color::from(p.border))
}

/// A round status dot (permissions, codec rows).
pub fn dot(color: Rgb, size: f32) -> Rect {
    rect()
        .width(Size::px(size))
        .height(Size::px(size))
        .corner_radius(size / 2.)
        .background(Color::from(color))
}

/// Upper-case section caption (`NEARBY`, `VIDEO · ENCODE`, …).
pub fn caption(content: impl Into<Cow<'static, str>>, p: &Palette) -> Label {
    text(content, crate::theme::size::CAPTION, p.fg_muted)
}

/// Keyboard focus ring drawn over a control while it has keyboard focus.
#[must_use]
pub fn focus_ring(p: &Palette, focus: Focus) -> Option<Border> {
    (focus == Focus::Keyboard).then(|| stroke(p.focus_ring, 2.))
}

/// Hover, press and keyboard-focus state of one control.
#[derive(Clone, Copy, PartialEq)]
pub struct Interaction {
    pub hovering: State<bool>,
    pub pressing: State<bool>,
    pub a11y: AccessibilityId,
    pub focus: Memo<Focus>,
}

/// State for a pressable control. Call once at the top of `render`.
pub fn use_interaction() -> Interaction {
    let a11y = use_a11y();
    Interaction {
        hovering: use_state(|| false),
        pressing: use_state(|| false),
        a11y,
        focus: use_focus(a11y),
    }
}

impl Interaction {
    #[must_use]
    pub fn hovered(&self) -> bool {
        *self.hovering.read()
    }

    #[must_use]
    pub fn pressed(&self) -> bool {
        *self.pressing.read()
    }

    #[must_use]
    pub fn keyboard_focused(&self) -> bool {
        (self.focus)() == Focus::Keyboard
    }

    /// Wire pointer, keyboard and accessibility handlers onto `el`.
    /// Primary click, Enter and Space call `on_press`.
    pub fn attach(
        self,
        el: Rect,
        enabled: bool,
        role: AccessibilityRole,
        on_press: Option<EventHandler<()>>,
    ) -> Rect {
        let Self {
            mut hovering,
            mut pressing,
            a11y,
            ..
        } = self;
        el.a11y_id(a11y)
            .a11y_role(role)
            .a11y_focusable(enabled)
            .a11y_enabled(enabled)
            .on_pointer_over(move |_| hovering.set_if_modified(true))
            .on_pointer_out(move |_| {
                hovering.set_if_modified(false);
                pressing.set_if_modified(false);
            })
            .on_global_pointer_up(move |_| pressing.set_if_modified(false))
            .cursor(if enabled {
                CursorIcon::Pointer
            } else {
                CursorIcon::NotAllowed
            })
            .maybe(enabled, move |el| {
                el.on_pointer_down(move |e: Event<PointerEventData>| {
                    if e.data().is_primary() {
                        pressing.set_if_modified(true);
                    }
                })
                .on_all_press(move |e: Event<PressEventData>| {
                    let primary = match e.data() {
                        PressEventData::Mouse(data) => data.button == Some(MouseButton::Left),
                        PressEventData::Touch(_)
                        | PressEventData::Keyboard(_)
                        | PressEventData::Accessibility(_) => true,
                    };
                    if primary && let Some(handler) = &on_press {
                        a11y.request_focus();
                        handler.call(());
                    }
                })
            })
    }
}
