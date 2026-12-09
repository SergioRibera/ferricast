//! Small reusable UI primitives (inputs, segmented control, select
//! trigger). All take a `&Palette` and paint their own chrome — none of
//! them rely on freya's default theme so they match `design/tokens.json`.

use freya::components::InputColorsThemePartial;
use freya::prelude::*;

use crate::theme::Palette;

#[inline]
fn rgb(c: crate::theme::Rgb) -> (u8, u8, u8) {
    c.into()
}

/// Styled text input matching the design's 40-px rows (surface bg,
/// 1-px border, radius 8, 12-px left/right padding, text vertically
/// centered). Fills its parent's width.
pub fn text_input(p: &Palette, state: State<String>, placeholder: impl Into<String>) -> Rect {
    let as_color = |c: crate::theme::Rgb| -> Color {
        let (r, g, b) = c.into();
        Color::from_rgb(r, g, b)
    };
    let transparent = Preference::Specific(Color::TRANSPARENT);
    let theme = InputColorsThemePartial {
        background: Some(transparent.clone()),
        focus_background: Some(transparent.clone()),
        border_fill: Some(transparent.clone()),
        focus_border_fill: Some(transparent),
        color: Some(Preference::Specific(as_color(p.fg_default))),
        placeholder_color: Some(Preference::Specific(as_color(p.fg_subtle))),
    };
    rect()
        .width(Size::fill())
        .height(Size::px(40.))
        .background(rgb(p.bg_surface))
        .border(Border::new().fill(rgb(p.border)).width(1.))
        .corner_radius(8.)
        .padding(Gaps::new(0., 12., 0., 12.))
        .cross_align(Alignment::center())
        .child(
            Input::new(state)
                .placeholder(placeholder.into())
                .width(Size::fill())
                .theme_colors(theme),
        )
}

/// Segmented control (win.A `seg` / picker tabs): an outer bar on
/// `bg.surfaceAlt` + inner pills that are white when selected. Use
/// when the option set fits on one line (≤ 4 options).
#[expect(
    dead_code,
    reason = "callers are being migrated to it tab by tab — this primitive ships ahead of its first call site"
)]
#[must_use]
pub fn segmented<T: Clone + Copy + PartialEq + 'static>(
    p: &Palette,
    options: &[(T, &'static str)],
    selected: T,
    on_change: impl Fn(T) + Clone + 'static,
) -> Rect {
    let mut bar = rect()
        .height(Size::px(32.))
        .corner_radius(10.)
        .background(rgb(p.bg_surface_alt))
        .padding(Gaps::new(4., 4., 4., 4.))
        .horizontal()
        .content(Content::Flex)
        .spacing(4.);
    for (value, text) in options {
        let is_active = *value == selected;
        let (bg, fg) = if is_active {
            (p.bg_surface, p.fg_default)
        } else {
            (p.bg_surface_alt, p.fg_muted)
        };
        let v = *value;
        let on_change = on_change.clone();
        bar = bar.child(
            rect()
                .width(Size::flex(1.))
                .height(Size::fill())
                .corner_radius(8.)
                .background(rgb(bg))
                .center()
                .on_press(move |_| on_change(v))
                .child(
                    label()
                        .text((*text).to_owned())
                        .font_size(12.)
                        .color(rgb(fg)),
                ),
        );
    }
    bar
}

/// Select trigger (win.I `sel.*`): 200×32 white rect with a border, a
/// label on the left and a chevron on the right. Used as the target
/// surface for a (future) dropdown popover; today it cycles through
/// the given options on click, which is the right affordance when the
/// list is short and finite.
#[expect(
    dead_code,
    reason = "callers are being migrated to it tab by tab — this primitive ships ahead of its first call site"
)]
pub fn select_trigger<T: Clone + Copy + PartialEq + 'static>(
    p: &Palette,
    options: &'static [(T, &'static str)],
    selected: T,
    on_change: impl Fn(T) + 'static,
) -> Rect {
    let current_label = options
        .iter()
        .find(|(v, _)| *v == selected)
        .map_or("", |(_, l)| l);
    rect()
        .width(Size::px(200.))
        .height(Size::px(32.))
        .corner_radius(8.)
        .background(rgb(p.bg_surface))
        .border(Border::new().fill(rgb(p.border)).width(1.))
        .padding(Gaps::new(0., 12., 0., 12.))
        .horizontal()
        .content(Content::Flex)
        .cross_align(Alignment::center())
        .on_press(move |_| {
            if options.is_empty() {
                return;
            }
            let idx = options
                .iter()
                .position(|(v, _)| *v == selected)
                .unwrap_or(0);
            let next = options[(idx + 1) % options.len()].0;
            on_change(next);
        })
        .child(
            label()
                .text(current_label.to_owned())
                .font_size(13.)
                .color(rgb(p.fg_default)),
        )
        .child(rect().width(Size::flex(1.)))
        .child(
            label()
                .text("⌄")
                .font_size(13.)
                .color(rgb(p.fg_muted)),
        )
}

/// Chevron-select variant for runtime-detected option lists (e.g. the
/// list of monitors the system reports). Same visuals as
/// [`select_trigger`] but carries owned strings instead of a static
/// slice.
pub fn select_trigger_dynamic(
    p: &Palette,
    options: Vec<(String, String)>,
    selected_key: String,
    on_change: impl Fn(String) + 'static,
) -> Rect {
    let current_label = options
        .iter()
        .find(|(k, _)| *k == selected_key)
        .map_or_else(|| selected_key.clone(), |(_, l)| l.clone());
    rect()
        .width(Size::px(240.))
        .height(Size::px(32.))
        .corner_radius(8.)
        .background(rgb(p.bg_surface))
        .border(Border::new().fill(rgb(p.border)).width(1.))
        .padding(Gaps::new(0., 12., 0., 12.))
        .horizontal()
        .content(Content::Flex)
        .cross_align(Alignment::center())
        .on_press(move |_| {
            if options.is_empty() {
                return;
            }
            let idx = options
                .iter()
                .position(|(k, _)| *k == selected_key)
                .unwrap_or(0);
            let next = options[(idx + 1) % options.len()].0.clone();
            on_change(next);
        })
        .child(
            label()
                .text(current_label)
                .font_size(13.)
                .color(rgb(p.fg_default)),
        )
        .child(rect().width(Size::flex(1.)))
        .child(
            label()
                .text("⌄")
                .font_size(13.)
                .color(rgb(p.fg_muted)),
        )
}
