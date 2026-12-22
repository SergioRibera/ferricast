//! The inspector: everything about the selected element, docked on the
//! side of the screen away from it.

use std::collections::HashMap;

use freya::prelude::*;

use super::chrome::{
    self, BORDER, DANGER, MUTED, PANEL, Row, Slider, TEXT, caption, dropdown, dropdown_list, group,
    input, panel, segmented, swatch, switch,
};
use super::fonts;
use super::overlay::Inputs;
use super::{EditorState, Popover};
use crate::config::layout::{Align, Placement, Token, remember_colour};
use crate::config::{DateFormat, TimeFormat};
use crate::gallery::luma::Bounds;
use crate::receiver::tv::Tv;
use crate::theme::Rgba;
use crate::ui::{ColorPicker, Icon, PickerColors, icon, mono, styled_text, text};

/// What choosing an option of a dropdown does.
type Pick = Box<dyn Fn(&mut EditorState)>;

/// The side of the screen the inspector sits on.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Dock {
    Left,
    Right,
}

/// Change the open editor.
fn with(mut editor: State<Option<EditorState>>, change: impl FnOnce(&mut EditorState)) {
    if let Some(state) = editor.write().as_mut() {
        change(state);
    }
}

/// Open `popover`, or close it when it is the open one.
fn toggle(editor: State<Option<EditorState>>, popover: Popover) {
    with(editor, |e| {
        let next = if e.popover == popover {
            Popover::None
        } else {
            popover
        };
        e.set_popover(next);
    });
}

/// The inspector of the selected element. Key it by that element's id.
#[derive(Clone, PartialEq)]
pub struct Inspector {
    pub editor: State<Option<EditorState>>,
    pub tv: Tv,
    pub inputs: Inputs,
    pub dock: Dock,
    /// Where each element was laid out.
    pub bounds: State<HashMap<u32, Bounds>>,
}

impl Component for Inspector {
    #[expect(
        clippy::too_many_lines,
        reason = "the panel reads top to bottom like the frame: content, formats, font, size, colour, align, opacity, readability"
    )]
    fn render(&self) -> impl IntoElement {
        let editor = self.editor;
        let initial = editor
            .peek()
            .as_ref()
            .and_then(|e| e.element().map(|el| el.content.clone()))
            .unwrap_or_default();
        let mut content = use_state(move || initial);
        let search = use_state(String::new);

        let (element, popover, recent) = {
            let state = editor.read();
            let Some(state) = state.as_ref() else {
                return rect();
            };
            let Some(element) = state.element().cloned() else {
                return rect();
            };
            (element, state.popover, state.draft.recent.clone())
        };
        let s = self.tv.px(1.);
        let now = chrono::Local::now();
        let measured = self.bounds;
        let element_id = element.id;
        let screen = self.tv.size();

        let chips = |tokens: &[Token]| {
            rect()
                .horizontal()
                .spacing(6. * s)
                .children(tokens.iter().map(|&token| {
                    chrome::chip(token.text(), s, move |_| {
                        let next = format!("{}{}", content.peek(), token.text());
                        content.set(next.clone());
                        with(editor, |e| e.change_selected(|el| el.content = next));
                    })
                    .into_element()
                }))
        };
        let content_field = input(
            content,
            s,
            264.,
            true,
            self.inputs.content,
            "Your own words",
            move |next| with(editor, |e| e.tweak(|el| el.content = next)),
        );

        let option_rows = |options: Vec<(String, bool, Pick)>| {
            options.into_iter().map(move |(label, active, pick)| Row {
                label: text(label, 12. * s, TEXT).into(),
                hint: None,
                height: 30. * s,
                radius: 6. * s,
                active,
                on_press: EventHandler::new(move |()| {
                    with(editor, |e| {
                        pick(e);
                        e.set_popover(Popover::None);
                    });
                }),
            })
        };
        let time_rows = || {
            option_rows(
                TimeFormat::ALL
                    .iter()
                    .map(|&f| {
                        let pick: Pick =
                            Box::new(move |e| e.change_selected(|el| el.time_format = f));
                        (f.label().to_owned(), f == element.time_format, pick)
                    })
                    .collect(),
            )
        };
        let date_rows = || {
            option_rows(
                DateFormat::ALL
                    .iter()
                    .map(|&f| {
                        let pick: Pick =
                            Box::new(move |e| e.change_selected(|el| el.date_format = f));
                        (f.label(&now), f == element.date_format, pick)
                    })
                    .collect(),
            )
        };
        let uses_time = element.uses(Token::Time);
        let uses_date = element.uses(Token::Date);
        let format_width = if uses_time && uses_date { 128. } else { 264. };
        let time_select = uses_time.then(|| {
            rect()
                .child(group(
                    "Time",
                    s,
                    dropdown(
                        text(element.time_format.label(), 12. * s, TEXT),
                        s,
                        format_width,
                        move |_| toggle(editor, Popover::Time),
                    ),
                ))
                .maybe_child(
                    (popover == Popover::Time).then(|| dropdown_list(s, 264., 50., time_rows())),
                )
        });
        let date_select = uses_date.then(|| {
            rect()
                .child(group(
                    "Date",
                    s,
                    dropdown(
                        text(element.date_format.label(&now), 12. * s, TEXT),
                        s,
                        format_width,
                        move |_| toggle(editor, Popover::Date),
                    ),
                ))
                .maybe_child(
                    (popover == Popover::Date).then(|| dropdown_list(s, 264., 50., date_rows())),
                )
        });

        let font_list = (popover == Popover::Font).then(|| {
            let all = fonts::families();
            let names: Vec<String> = fonts::matching(&all, &search.read())
                .into_iter()
                .cloned()
                .collect();
            let count = names.len();
            panel(s, 264., 10.)
                .position(Position::new_absolute().top(50. * s).left(0.))
                .layer(Layer::Overlay)
                .height(Size::px(300. * s))
                .padding(8. * s)
                .spacing(6. * s)
                .child(
                    input(
                        search,
                        s,
                        248.,
                        false,
                        self.inputs.search,
                        "Search fonts",
                        |_| {},
                    )
                    .background(Color::from(PANEL)),
                )
                .child(
                    VirtualScrollView::new_with_data(
                        (names, element.font.clone(), editor, s),
                        |item,
                         (names, current, editor, s): &(
                            Vec<String>,
                            String,
                            State<Option<EditorState>>,
                            f32,
                        )| {
                            let s = *s;
                            let editor = *editor;
                            let name = names.get(item.index).cloned().unwrap_or_default();
                            let chosen = name.clone();
                            rect()
                                .key(&name)
                                .height(Size::px(36. * s))
                                .padding(Gaps::new(2. * s, 0., 2. * s, 0.))
                                .child(Row {
                                    label: styled_text(name.clone(), &name, 14. * s, 400, TEXT)
                                        .into(),
                                    hint: None,
                                    height: 32. * s,
                                    radius: 6. * s,
                                    active: name == *current,
                                    on_press: EventHandler::new(move |()| {
                                        let family = chosen.clone();
                                        with(editor, |e| {
                                            let weights = fonts::weights(&family);
                                            e.change_selected(|el| {
                                                if !weights.contains(&el.weight) {
                                                    el.weight = nearest(&weights, el.weight);
                                                }
                                                el.font = family;
                                            });
                                            e.set_popover(Popover::None);
                                        });
                                    }),
                                })
                                .into()
                        },
                    )
                    .length(count)
                    .item_size(36. * s),
                )
        });
        let font = rect()
            .child(group(
                "Font",
                s,
                dropdown(
                    styled_text(element.font.clone(), &element.font, 12. * s, 400, TEXT),
                    s,
                    264.,
                    move |_| toggle(editor, Popover::Font),
                ),
            ))
            .maybe_child(font_list);

        let step = move |delta: f32| {
            move |_: Event<PressEventData>| {
                with(editor, |e| {
                    e.change_selected(|el| el.size = (el.size.round() + delta).clamp(8., 400.));
                });
            }
        };
        let size = group(
            "Size",
            s,
            chrome::field_box(s, 88.)
                .child(rect().width(Size::flex(1.)).child(text(
                    format!("{}", element.size.round()),
                    12. * s,
                    TEXT,
                )))
                .child(
                    rect()
                        .horizontal()
                        .spacing(6. * s)
                        .child(
                            rect()
                                .cursor(CursorIcon::Pointer)
                                .on_press(step(-1.))
                                .child(icon(Icon::Minus, 12. * s, MUTED)),
                        )
                        .child(
                            rect()
                                .cursor(CursorIcon::Pointer)
                                .on_press(step(1.))
                                .child(icon(Icon::Plus, 12. * s, MUTED)),
                        ),
                ),
        );
        let weights = fonts::weights(&element.font);
        let weight = rect()
            .child(group(
                "Weight",
                s,
                dropdown(
                    text(fonts::weight_name(element.weight), 12. * s, TEXT),
                    s,
                    164.,
                    move |_| toggle(editor, Popover::Weight),
                ),
            ))
            .maybe_child((popover == Popover::Weight).then(|| {
                dropdown_list(
                    s,
                    164.,
                    50.,
                    option_rows(
                        weights
                            .iter()
                            .map(|&w| {
                                let pick: Pick =
                                    Box::new(move |e| e.change_selected(|el| el.weight = w));
                                (fonts::weight_name(w), w == element.weight, pick)
                            })
                            .collect(),
                    ),
                )
            }));

        let current = element.colour;
        let mut swatches = vec![current];
        swatches.extend(recent.iter().copied().filter(|c| *c != current).take(4));
        let picker = (popover == Popover::Colour).then(|| {
            let left = match self.dock {
                Dock::Left => 292. * s,
                Dock::Right => -292. * s,
            };
            rect()
                .position(Position::new_absolute().top(-140. * s).left(left))
                .layer(Layer::Overlay)
                .child(rect().key(element.id).child(ColorPicker {
                    value: current,
                    recent: recent.clone(),
                    scale: s,
                    colors: PickerColors::dark(),
                    on_change: EventHandler::new(move |colour: Rgba| {
                        with(editor, |e| e.tweak(|el| el.colour = colour));
                    }),
                    fields: (self.inputs.hex, self.inputs.alpha),
                }))
        });
        let colour = rect()
            .child(group(
                "Colour",
                s,
                rect()
                    .horizontal()
                    .cross_align(Alignment::Center)
                    .spacing(8. * s)
                    .children(swatches.into_iter().enumerate().map(|(i, colour)| {
                        swatch(colour, i == 0, 24., s)
                            .on_press(move |_| {
                                if i == 0 {
                                    with(editor, |e| {
                                        if e.popover != Popover::Colour {
                                            e.checkpoint();
                                        }
                                    });
                                    toggle(editor, Popover::Colour);
                                } else {
                                    with(editor, |e| {
                                        e.change(|draft| {
                                            remember_colour(&mut draft.recent, colour);
                                        });
                                        e.change_selected(|el| el.colour = colour);
                                    });
                                }
                            })
                            .into_element()
                    }))
                    .child(
                        rect()
                            .margin(Gaps::new(0., 0., 0., 12. * s))
                            .cursor(CursorIcon::Pointer)
                            .on_press(move |_| toggle(editor, Popover::Colour))
                            .child(mono(current.hex(), 11. * s, MUTED)),
                    ),
            ))
            .maybe_child(picker);

        let align = group(
            "Align",
            s,
            segmented(
                &Align::ALL.map(|a| (a, a.label())),
                element.align,
                s,
                (264., 28., 8.),
                12.,
                move |align| {
                    // The text keeps its place; only the edge it grows from moves.
                    let measured = measured.peek().get(&element_id).copied();
                    with(editor, |e| {
                        e.change_selected(|el| {
                            if let Some(bounds) = measured {
                                el.placement = Placement::from_bounds(
                                    el.placement.anchor,
                                    align,
                                    bounds,
                                    screen,
                                );
                            }
                            el.align = align;
                        });
                    });
                },
            ),
        );
        let opacity = group(
            "Opacity",
            s,
            Slider {
                value: element.opacity,
                scale: s,
                on_change: EventHandler::new(move |v: f32| {
                    with(editor, |e| {
                        e.tweak(|el| el.opacity = (v * 100.).round() / 100.);
                    });
                }),
                on_start: EventHandler::new(move |()| with(editor, EditorState::checkpoint)),
            },
        );
        let keep = element.keep_readable;
        let readable = rect()
            .width(Size::fill())
            .horizontal()
            .content(Content::Flex)
            .cross_align(Alignment::Center)
            .child(
                rect()
                    .width(Size::flex(1.))
                    .spacing(2. * s)
                    .child(text("Keep readable", 13. * s, TEXT))
                    .child(caption("Darkens the photo behind it just enough", s)),
            )
            .child(switch(keep, s, move |on| {
                with(editor, |e| e.change_selected(|el| el.keep_readable = on));
            }));

        let footer = rect()
            .width(Size::fill())
            .padding(Gaps::new(11. * s, 18. * s, 14. * s, 18. * s))
            .horizontal()
            .content(Content::Flex)
            .cross_align(Alignment::Center)
            .child(
                rect().width(Size::flex(1.)).child(
                    rect()
                        .cursor(CursorIcon::Pointer)
                        .on_press(move |_| with(editor, EditorState::remove_selected))
                        .child(text("Remove", 13. * s, DANGER)),
                ),
            )
            .child(caption("Arrows move · Del removes", s));

        let position = match self.dock {
            Dock::Left => Position::new_absolute()
                .top(self.tv.px(120.))
                .left(self.tv.margin_x()),
            Dock::Right => Position::new_absolute()
                .top(self.tv.px(132.))
                .right(self.tv.px(20.)),
        };
        rect()
            .position(position)
            .width(Size::px(300. * s))
            .background(PANEL.alpha(245))
            .corner_radius(16. * s)
            .on_pointer_down(|e: Event<PointerEventData>| e.stop_propagation())
            .child(
                rect()
                    .width(Size::fill())
                    .padding(Gaps::new(16. * s, 18. * s, 22. * s, 18. * s))
                    .spacing(10. * s)
                    .child(rect().margin(Gaps::new(0., 0., 4. * s, 0.)).child(text(
                        "Text",
                        16. * s,
                        TEXT,
                    )))
                    .child(
                        rect()
                            .spacing(6. * s)
                            .child(group("Content", s, content_field))
                            .child(chips(&[Token::Name, Token::Time, Token::Date]))
                            .child(chips(&[Token::Status, Token::Credit])),
                    )
                    .maybe_child((uses_time || uses_date).then(|| {
                        rect()
                            .horizontal()
                            .spacing(8. * s)
                            .maybe_child(time_select)
                            .maybe_child(date_select)
                    }))
                    .child(font)
                    .child(
                        rect()
                            .horizontal()
                            .spacing(12. * s)
                            .child(size)
                            .child(weight),
                    )
                    .child(colour)
                    .child(align)
                    .child(opacity)
                    .child(readable),
            )
            .child(
                rect()
                    .width(Size::fill())
                    .height(Size::px(1.))
                    .background(Color::from(BORDER)),
            )
            .child(footer)
    }
}

/// The weight in `weights` closest to `weight`.
fn nearest(weights: &[u16], weight: u16) -> u16 {
    weights
        .iter()
        .copied()
        .min_by_key(|w| w.abs_diff(weight))
        .unwrap_or(weight)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_missing_weight_falls_to_the_closest() {
        assert_eq!(nearest(&[300, 700], 400), 300);
        assert_eq!(nearest(&[300, 700], 600), 700);
        assert_eq!(nearest(&[], 400), 400);
    }
}
