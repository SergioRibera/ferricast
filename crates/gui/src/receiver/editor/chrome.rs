//! The editor's controls: always dark like the screen under them, sized
//! in design pixels on the 1200 × 720 frame and scaled with it.

use std::borrow::Cow;

use freya::components::InputColorsThemePartial;
use freya::prelude::*;

use crate::theme::{Rgb, Rgba};
use crate::ui::{mono, stroke, text};

/// Toolbar and inspector panels (at 94 % and 96 %).
pub const PANEL: Rgb = Rgb(0x16, 0x1B, 0x22);
/// Fields, menus and the inactive toolbar pills.
pub const SURFACE: Rgb = Rgb(0x1F, 0x26, 0x30);
pub const BORDER: Rgb = Rgb(0x2E, 0x36, 0x42);
/// The active pill and the highlighted row.
pub const ACTIVE: Rgb = Rgb(0x2E, 0x36, 0x42);
pub const CHIP: Rgb = Rgb(0x2A, 0x32, 0x3D);
pub const TEXT: Rgb = Rgb(0xF6, 0xF1, 0xEC);
pub const MUTED: Rgb = Rgb(0x9A, 0xA4, 0xB1);
pub const ACCENT: Rgb = Rgb(0xC8, 0x5A, 0x2D);
/// Selection outline, handles and tag.
pub const SELECT: Rgb = Rgb(0xE8, 0x80, 0x57);
pub const DANGER: Rgb = Rgb(0xF2, 0x8B, 0x82);
/// Text on the selection tag.
pub const INK: Rgb = Rgb(0x1C, 0x18, 0x14);

/// The shadow under floating panels.
pub fn float_shadow(s: f32) -> Shadow {
    Shadow::new()
        .y(12. * s)
        .blur(28. * s)
        .color(Color::BLACK.with_a(115))
}

/// A floating list or picker: surface fill, border, radius 12.
pub fn panel(s: f32, width: f32, radius: f32) -> Rect {
    rect()
        .width(Size::px(width * s))
        .background(Color::from(SURFACE))
        .border(stroke(BORDER, 1.))
        .corner_radius(radius * s)
        .shadow(float_shadow(s))
        .on_pointer_down(|e: Event<PointerEventData>| e.stop_propagation())
}

/// An 11 px caption over a control.
pub fn caption(content: impl Into<Cow<'static, str>>, s: f32) -> Label {
    text(content, 11. * s, MUTED)
}

/// A labelled control: caption, 3 px, control.
pub fn group(label: impl Into<Cow<'static, str>>, s: f32, control: impl IntoElement) -> Rect {
    rect()
        .spacing(3. * s)
        .child(caption(label, s))
        .child(control)
}

/// A 30 px field box.
pub fn field_box(s: f32, width: f32) -> Rect {
    rect()
        .width(Size::px(width * s))
        .height(Size::px(30. * s))
        .background(Color::from(SURFACE))
        .border(stroke(BORDER, 1.))
        .corner_radius(8. * s)
        .padding(Gaps::new(0., 10. * s, 0., 10. * s))
        .horizontal()
        .content(Content::Flex)
        .cross_align(Alignment::Center)
}

/// A dropdown trigger: the value and a `⌄`.
pub fn dropdown(
    value: Label,
    s: f32,
    width: f32,
    on_press: impl FnMut(Event<PressEventData>) + 'static,
) -> Rect {
    field_box(s, width)
        .cursor(CursorIcon::Pointer)
        .on_press(on_press)
        .child(rect().width(Size::flex(1.)).child(value))
        .child(text("⌄", 13. * s, MUTED))
}

/// A text input in a field box; `on_change` sees every edit.
pub fn input(
    value: State<String>,
    s: f32,
    width: f32,
    monospace: bool,
    id: AccessibilityId,
    placeholder: &'static str,
    on_change: impl Fn(String) + 'static,
) -> Rect {
    let mut value = value;
    let clear = Preference::Specific(Color::TRANSPARENT);
    let colors = InputColorsThemePartial {
        background: Some(clear.clone()),
        focus_background: Some(clear.clone()),
        border_fill: Some(clear.clone()),
        focus_border_fill: Some(clear),
        color: Some(Preference::Specific(Color::from(TEXT))),
        placeholder_color: Some(Preference::Specific(Color::from(MUTED))),
    };
    field_box(s, width)
        .padding(Gaps::new(0., 2. * s, 0., 2. * s))
        .font_family(if monospace {
            crate::theme::MONO
        } else {
            crate::theme::SANS
        })
        .font_size(12. * s)
        .on_pointer_down(|e: Event<PointerEventData>| e.stop_propagation())
        .child(
            Input::new(WritableSetter::new(value, move |next: String| {
                value.set(next.clone());
                on_change(next);
            }))
            .a11y_id(id)
            .placeholder(placeholder)
            .width(Size::fill())
            .theme_colors(colors)
            .flat(),
        )
}

/// A `{token}` chip.
pub fn chip(
    token: &'static str,
    s: f32,
    on_press: impl FnMut(Event<PressEventData>) + 'static,
) -> Rect {
    rect()
        .height(Size::px(20. * s))
        .padding(Gaps::new(0., 7. * s, 0., 7. * s))
        .corner_radius(10. * s)
        .background(Color::from(CHIP))
        .main_align(Alignment::Center)
        .cursor(CursorIcon::Pointer)
        .on_press(on_press)
        .child(mono(token, 11. * s, MUTED))
}

/// A track of options with the chosen one raised.
pub fn segmented<T: Copy + PartialEq + 'static>(
    options: &[(T, &'static str)],
    selected: T,
    s: f32,
    (width, height, radius): (f32, f32, f32),
    font: f32,
    on_change: impl Fn(T) + Clone + 'static,
) -> Rect {
    rect()
        .width(Size::px(width * s))
        .height(Size::px(height * s))
        .corner_radius(radius * s)
        .background(Color::from(SURFACE))
        .padding(2. * s)
        .horizontal()
        .content(Content::Flex)
        .children(options.iter().map(|&(value, label)| {
            let on_change = on_change.clone();
            let active = value == selected;
            rect()
                .width(Size::flex(1.))
                .height(Size::fill())
                .corner_radius((radius - 2.) * s)
                .maybe(active, |r| r.background(Color::from(ACTIVE)))
                .center()
                .cursor(CursorIcon::Pointer)
                .on_press(move |_| on_change(value))
                .child(text(label, font * s, if active { TEXT } else { MUTED }))
                .into_element()
        }))
}

/// A 44 × 24 switch.
pub fn switch(on: bool, s: f32, on_change: impl Fn(bool) + 'static) -> Rect {
    rect()
        .width(Size::px(44. * s))
        .height(Size::px(24. * s))
        .corner_radius(12. * s)
        .background(Color::from(if on { ACCENT } else { BORDER }))
        .padding(2. * s)
        .horizontal()
        .main_align(if on { Alignment::End } else { Alignment::Start })
        .cursor(CursorIcon::Pointer)
        .on_press(move |_| on_change(!on))
        .child(
            rect()
                .width(Size::px(20. * s))
                .height(Size::px(20. * s))
                .corner_radius(10. * s)
                .background(Color::WHITE),
        )
}

/// A round colour swatch, ringed when it is the current colour.
pub fn swatch(colour: Rgba, current: bool, size: f32, s: f32) -> Rect {
    rect()
        .width(Size::px(size * s))
        .height(Size::px(size * s))
        .corner_radius(size / 2. * s)
        .background(Color::from(colour))
        .border(if current {
            stroke(SELECT, 2. * s)
        } else {
            stroke(BORDER, 1.)
        })
        .cursor(CursorIcon::Pointer)
}

/// A row of a dropdown list: a label, optionally a hint on the right.
#[derive(Clone, PartialEq)]
pub struct Row {
    pub label: Element,
    pub hint: Option<Element>,
    pub height: f32,
    pub radius: f32,
    pub active: bool,
    pub on_press: EventHandler<()>,
}

impl Component for Row {
    fn render(&self) -> impl IntoElement {
        let mut hovered = use_state(|| false);
        let lit = self.active || *hovered.read();
        let on_press = self.on_press.clone();
        rect()
            .width(Size::fill())
            .height(Size::px(self.height))
            .corner_radius(self.radius)
            .maybe(lit, |r| r.background(Color::from(ACTIVE)))
            .padding(Gaps::new(0., self.radius + 2., 0., self.radius + 2.))
            .horizontal()
            .content(Content::Flex)
            .cross_align(Alignment::Center)
            .cursor(CursorIcon::Pointer)
            .on_pointer_over(move |_| hovered.set_if_modified(true))
            .on_pointer_out(move |_| hovered.set_if_modified(false))
            .on_press(move |_| on_press.call(()))
            .child(rect().width(Size::flex(1.)).child(self.label.clone()))
            .maybe_child(self.hint.clone())
    }
}

/// A list of `rows` under a dropdown trigger, on top of everything.
pub fn dropdown_list(s: f32, width: f32, top: f32, rows: impl IntoIterator<Item = Row>) -> Rect {
    panel(s, width, 10.)
        .position(Position::new_absolute().top(top * s).left(0.))
        .layer(Layer::Overlay)
        .padding(6. * s)
        .spacing(2. * s)
        .children(rows.into_iter().map(IntoElement::into_element))
}

/// A slider from 0 to 1 with its value on the right.
#[derive(Clone, PartialEq)]
pub struct Slider {
    pub value: f32,
    pub scale: f32,
    pub on_change: EventHandler<f32>,
    /// Called once when a drag starts.
    pub on_start: EventHandler<()>,
}

impl Component for Slider {
    fn render(&self) -> impl IntoElement {
        let s = self.scale;
        let mut area = use_state(Area::default);
        let mut dragging = use_state(|| false);
        let pick = move |at: CursorPoint| {
            let area = *area.peek();
            #[expect(
                clippy::cast_possible_truncation,
                reason = "a pointer position fits an f32"
            )]
            let x = at.x as f32;
            (area.width() > 0.).then(|| ((x - area.min_x()) / area.width()).clamp(0., 1.))
        };
        let (on_move, on_down) = (self.on_change.clone(), self.on_change.clone());
        let begin = self.on_start.clone();
        let width = 214. * s;
        let knob = 16. * s;
        let value = self.value.clamp(0., 1.);
        rect()
            .horizontal()
            .cross_align(Alignment::Center)
            .spacing(6. * s)
            .child(
                rect()
                    .width(Size::px(width))
                    .height(Size::px(knob))
                    .cursor(CursorIcon::Pointer)
                    .on_sized(move |e: Event<SizedEventData>| area.set_if_modified(e.area))
                    .on_pointer_down(move |e: Event<PointerEventData>| {
                        e.stop_propagation();
                        dragging.set(true);
                        begin.call(());
                        if let Some(v) = pick(e.global_location()) {
                            on_down.call(v);
                        }
                    })
                    .on_global_pointer_move(move |e: Event<PointerEventData>| {
                        if *dragging.peek()
                            && let Some(v) = pick(e.global_location())
                        {
                            on_move.call(v);
                        }
                    })
                    .on_global_pointer_up(move |_| dragging.set_if_modified(false))
                    .child(
                        rect()
                            .position(Position::new_absolute().top((knob - 4. * s) / 2.).left(0.))
                            .width(Size::px(width))
                            .height(Size::px(4. * s))
                            .corner_radius(2. * s)
                            .background(Color::from(BORDER)),
                    )
                    .child(
                        rect()
                            .position(Position::new_absolute().top((knob - 4. * s) / 2.).left(0.))
                            .layer(1)
                            .width(Size::px(width * value))
                            .height(Size::px(4. * s))
                            .corner_radius(2. * s)
                            .background(Color::from(ACCENT)),
                    )
                    .child(
                        rect()
                            .position(
                                Position::new_absolute()
                                    .top(0.)
                                    .left((width * value - knob / 2.).clamp(0., width - knob)),
                            )
                            .layer(2)
                            .width(Size::px(knob))
                            .height(Size::px(knob))
                            .corner_radius(knob / 2.)
                            .background(Color::WHITE),
                    ),
            )
            .child(text(
                format!("{} %", (value * 100.).round()),
                11. * s,
                MUTED,
            ))
    }
}
