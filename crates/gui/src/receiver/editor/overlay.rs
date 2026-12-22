//! What the editor draws over the reception screen: the safe area and
//! centre lines, a dashed outline around every element, the selection
//! with its handles and tag, the toolbar and the inspector.

use std::collections::HashMap;
use std::rc::Rc;

use freya::prelude::*;
use skia_safe::RuntimeEffect;

use super::chrome::{
    ACCENT, BORDER, INK, MUTED, PANEL, Row, SELECT, SURFACE, TEXT, panel, segmented,
};
use super::inspector::{Dock, Inspector};
use super::snap::{Lines, snap};
use super::{EditorState, NewElement, Popover, save};
use crate::config::Waiting;
use crate::config::layout::Placement;
use crate::gallery::luma::Bounds;
use crate::receiver::tv::Tv;
use crate::ui::{Icon, icon, mono, text};

/// Layers between the editor's parts: more than any part nests.
const BAND: i16 = 64;

/// How close, in design pixels, a dragged edge must come to snap.
const SNAP_REACH: f32 = 8.;
/// Space between an element's text and its outline, in design pixels.
const PAD: (f32, f32) = (8., 4.);

/// Text fields of the editor, so the screen can tell when a key is
/// typing rather than a shortcut.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Inputs {
    pub content: AccessibilityId,
    pub search: AccessibilityId,
    pub hex: AccessibilityId,
    pub alpha: AccessibilityId,
}

impl Inputs {
    /// Ids for one window. Call once, from a component.
    pub fn use_ids() -> Self {
        use_hook(|| Self {
            content: AccessibilityId::new_unique(),
            search: AccessibilityId::new_unique(),
            hex: AccessibilityId::new_unique(),
            alpha: AccessibilityId::new_unique(),
        })
    }

    /// Whether one of the fields has the keyboard.
    #[must_use]
    pub fn typing(&self) -> bool {
        [self.content, self.search, self.hex, self.alpha]
            .iter()
            .any(AccessibilityIdExt::is_focused)
    }
}

/// Dashes along the inside of a box: `dash` on, `dash` off.
const DASHED: &str = "
uniform float2 origin;
uniform float2 size;
uniform float stroke;
uniform float dash;
uniform float4 color;
half4 main(float2 p) {
    float2 q = p - origin;
    bool across = q.y < stroke || q.y > size.y - stroke;
    bool down = q.x < stroke || q.x > size.x - stroke;
    if (!across && !down) { return half4(0.0); }
    float t = across ? q.x : q.y;
    if (mod(t, dash * 2.0) >= dash) { return half4(0.0); }
    return half4(color.rgb * color.a, color.a);
}
";

thread_local! {
    static DASHES: Option<Rc<RuntimeEffect>> = RuntimeEffect::make_for_shader(DASHED, None)
        .inspect_err(|e| tracing::warn!("dashed outline shader: {e}"))
        .ok()
        .map(Rc::new);
}

/// A dashed white outline at `alpha`, `s` times the design dash.
fn dashed(alpha: f32, s: f32) -> Option<ShaderFill> {
    let effect = DASHES.with(Clone::clone)?;
    Some(ShaderFill::new(
        DASHED,
        (*effect).clone(),
        move |effect: &RuntimeEffect, area: Area| {
            let uniforms = crate::receiver::shader::uniforms(
                effect,
                &[
                    ("origin", &[area.min_x(), area.min_y()]),
                    ("size", &[area.width(), area.height()]),
                    ("stroke", &[s.max(1.)]),
                    ("dash", &[5. * s]),
                    ("color", &[1., 1., 1., alpha]),
                ],
            );
            effect.make_shader(uniforms, &[], None)
        },
    ))
}

/// A box with a dashed outline.
fn dashed_box(bounds: Bounds, alpha: f32, s: f32) -> Rect {
    rect()
        .position(Position::new_absolute().left(bounds.x).top(bounds.y))
        .width(Size::px(bounds.width))
        .height(Size::px(bounds.height))
        .map(dashed(alpha, s), Rect::background)
}

/// What a drag holds on to.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Grab {
    Move,
    /// A corner handle: which one.
    Corner {
        right: bool,
        bottom: bool,
    },
}

/// A drag in progress.
#[derive(Clone, Copy, Debug, PartialEq)]
struct Drag {
    id: u32,
    grab: Grab,
    from: (f32, f32),
    start: Bounds,
    size: f32,
    moved: bool,
    /// Where the element is now.
    last: Bounds,
}

/// Change the open editor.
fn with(mut editor: State<Option<EditorState>>, change: impl FnOnce(&mut EditorState)) {
    if let Some(state) = editor.write().as_mut() {
        change(state);
    }
}

/// `bounds` grown by the outline padding.
fn padded(bounds: Bounds, s: f32) -> Bounds {
    Bounds {
        x: bounds.x - PAD.0 * s,
        y: bounds.y - PAD.1 * s,
        width: bounds.width + 2. * PAD.0 * s,
        height: bounds.height + 2. * PAD.1 * s,
    }
}

#[expect(
    clippy::cast_possible_truncation,
    reason = "a pointer position fits an f32"
)]
fn point(at: CursorPoint) -> (f32, f32) {
    (at.x as f32, at.y as f32)
}

/// The editor over the reception screen while it is open.
#[derive(Clone, PartialEq)]
pub struct Editor {
    pub state: State<Option<EditorState>>,
    pub tv: Tv,
    /// Where each element was laid out, as the screen measured it.
    pub bounds: State<HashMap<u32, Bounds>>,
    pub inputs: Inputs,
}

impl Component for Editor {
    #[expect(
        clippy::too_many_lines,
        reason = "the layers read bottom to top: guides, outlines, selection, toolbar, inspector"
    )]
    fn render(&self) -> impl IntoElement {
        let editor = self.state;
        let measured_state = self.bounds;
        let tv = self.tv;
        let mut hovered = use_state(|| None::<u32>);
        let mut drag = use_state(|| None::<Drag>);
        let mut guides = use_state(|| (None::<f32>, None::<f32>));

        let Some(state) = editor.read().clone() else {
            return rect();
        };
        let measured = measured_state.read().clone();
        let s = tv.px(1.);
        let screen = tv.size();
        let (wide, high) = screen;
        let (mx, my) = (tv.margin_x(), tv.margin_y());
        let full = || {
            rect()
                .position(Position::new_absolute().top(0.).left(0.))
                .width(Size::fill())
                .height(Size::fill())
        };

        let on_move = move |e: Event<PointerEventData>| {
            let Some(mut held) = *drag.peek() else {
                return;
            };
            let (x, y) = point(e.global_location());
            let (dx, dy) = (x - held.from.0, y - held.from.1);
            if !held.moved && dx.abs() + dy.abs() < 3. {
                return;
            }
            let Some((anchor, align, snapping, others)) =
                editor.peek().as_ref().and_then(|state| {
                    let element = state.layout().get(held.id)?;
                    let others: Vec<Bounds> = state
                        .layout()
                        .elements
                        .iter()
                        .filter(|e| e.id != held.id)
                        .filter_map(|e| measured_state.peek().get(&e.id).copied())
                        .collect();
                    Some((element.placement.anchor, element.align, state.snap, others))
                })
            else {
                return;
            };
            if !held.moved {
                with(editor, EditorState::checkpoint);
                held.moved = true;
            }
            match held.grab {
                Grab::Move => {
                    let mut moved = Bounds {
                        x: held.start.x + dx,
                        y: held.start.y + dy,
                        ..held.start
                    };
                    if snapping {
                        let snapped = snap(
                            moved,
                            &Lines::new(screen, (mx, my), others),
                            tv.px(SNAP_REACH),
                        );
                        moved = snapped.bounds;
                        guides.set_if_modified((snapped.x, snapped.y));
                    }
                    moved.x = moved.x.clamp(0., (wide - moved.width).max(0.));
                    moved.y = moved.y.clamp(0., (high - moved.height).max(0.));
                    held.last = moved;
                    with(editor, |state| {
                        state.tweak(|el| {
                            el.placement = Placement::from_bounds(anchor, align, moved, screen);
                        });
                    });
                }
                Grab::Corner { right, bottom } => {
                    let start = held.start;
                    let opposite = (
                        if right {
                            start.x
                        } else {
                            start.x + start.width
                        },
                        if bottom {
                            start.y
                        } else {
                            start.y + start.height
                        },
                    );
                    let grabbed = (
                        if right {
                            start.x + start.width
                        } else {
                            start.x
                        },
                        if bottom {
                            start.y + start.height
                        } else {
                            start.y
                        },
                    );
                    let reach = |p: (f32, f32)| (p.0 - opposite.0).hypot(p.1 - opposite.1);
                    let ratio = reach((x, y)) / reach(grabbed).max(1.);
                    let size = (held.size * ratio).round().clamp(8., 400.);
                    let grow = size / held.size.max(1.);
                    let (nw, nh) = (start.width * grow, start.height * grow);
                    let resized = Bounds {
                        x: if right { opposite.0 } else { opposite.0 - nw },
                        y: if bottom { opposite.1 } else { opposite.1 - nh },
                        width: nw,
                        height: nh,
                    };
                    held.last = resized;
                    with(editor, |state| {
                        state.tweak(|el| {
                            el.size = size;
                            el.placement = Placement::from_bounds(anchor, align, resized, screen);
                        });
                    });
                }
            }
            drag.set(Some(held));
        };
        let on_up = move |_: Event<PointerEventData>| {
            let Some(held) = *drag.peek() else {
                return;
            };
            if held.moved {
                with(editor, |state| {
                    state
                        .tweak(|el| el.placement = Placement::nearest(el.align, held.last, screen));
                });
            }
            drag.set(None);
            guides.set_if_modified((None, None));
        };

        let grab = move |id: u32, kind: Grab, bounds: Bounds, size: f32| {
            move |e: Event<PointerEventData>| {
                if !e.data().is_primary() {
                    return;
                }
                e.stop_propagation();
                with(editor, |state| state.select(Some(id)));
                drag.set(Some(Drag {
                    id,
                    grab: kind,
                    from: point(e.global_location()),
                    start: bounds,
                    size,
                    moved: false,
                    last: bounds,
                }));
            }
        };

        let layout = state.layout().clone();
        let outlines = layout.elements.iter().filter_map(|element| {
            let bounds = *measured.get(&element.id)?;
            let id = element.id;
            if state.selected == Some(id) {
                return None;
            }
            let lit = *hovered.read() == Some(id);
            Some(
                dashed_box(padded(bounds, s), if lit { 0.8 } else { 0.4 }, s)
                    .layer(BAND)
                    .cursor(CursorIcon::Move)
                    .on_pointer_over(move |_| hovered.set_if_modified(Some(id)))
                    .on_pointer_out(move |_| {
                        if *hovered.peek() == Some(id) {
                            hovered.set(None);
                        }
                    })
                    .on_pointer_down(grab(id, Grab::Move, bounds, element.size))
                    .into_element(),
            )
        });

        let selection = state.element().and_then(|element| {
            let bounds = *measured.get(&element.id)?;
            let outline = padded(bounds, s);
            let id = element.id;
            let handle = |right: bool, bottom: bool| {
                let size = 10. * s;
                rect()
                    .position(
                        Position::new_absolute()
                            .left(
                                if right {
                                    outline.x + outline.width
                                } else {
                                    outline.x
                                } - size / 2.,
                            )
                            .top(
                                if bottom {
                                    outline.y + outline.height
                                } else {
                                    outline.y
                                } - size / 2.,
                            ),
                    )
                    .layer(1)
                    .width(Size::px(size))
                    .height(Size::px(size))
                    .corner_radius(2. * s)
                    .background(Color::WHITE)
                    .border(crate::ui::stroke(SELECT, 2. * s))
                    .cursor(if right == bottom {
                        CursorIcon::NwseResize
                    } else {
                        CursorIcon::NeswResize
                    })
                    .on_pointer_down(grab(
                        id,
                        Grab::Corner { right, bottom },
                        bounds,
                        element.size,
                    ))
                    .into_element()
            };
            let tag_height = 22. * s;
            let above = outline.y - tag_height - 6. * s >= my;
            let tag = rect()
                .height(Size::px(tag_height))
                .max_width(Size::px(260. * s))
                .padding(Gaps::new(0., 8. * s, 0., 8. * s))
                .corner_radius(4. * s)
                .background(Color::from(SELECT))
                .main_align(Alignment::Center)
                .child(text(format!("Text · {}", element.content), 11. * s, INK));
            let tag = if above {
                rect()
                    .position(
                        Position::new_absolute()
                            .left(outline.x)
                            .top(outline.y - tag_height - 6. * s),
                    )
                    .child(tag)
            } else {
                // No room above: on the left, right-aligned to the outline.
                rect()
                    .position(Position::new_absolute().left(0.).top(outline.y + 4. * s))
                    .width(Size::px((outline.x - 8. * s).max(0.)))
                    .horizontal()
                    .main_align(Alignment::End)
                    .child(tag)
            };
            Some(
                rect()
                    .position(Position::new_absolute().top(0.).left(0.))
                    .layer(2 * BAND)
                    .width(Size::fill())
                    .height(Size::fill())
                    .child(
                        rect()
                            .position(Position::new_absolute().left(outline.x).top(outline.y))
                            .width(Size::px(outline.width))
                            .height(Size::px(outline.height))
                            .corner_radius(2. * s)
                            .border(crate::ui::stroke(SELECT, 2. * s))
                            .cursor(CursorIcon::Move)
                            .on_pointer_down(grab(id, Grab::Move, bounds, element.size)),
                    )
                    .child(tag)
                    .child(handle(false, false))
                    .child(handle(true, false))
                    .child(handle(false, true))
                    .child(handle(true, true)),
            )
        });

        let (guide_x, guide_y) = *guides.read();
        let snap_lines = rect()
            .interactive(false)
            .position(Position::new_absolute().top(0.).left(0.))
            .width(Size::fill())
            .height(Size::fill())
            .maybe_child(guide_x.map(|x| {
                rect()
                    .position(Position::new_absolute().left(x).top(0.))
                    .width(Size::px(1.))
                    .height(Size::fill())
                    .background(Color::from(SELECT))
            }))
            .maybe_child(guide_y.map(|y| {
                rect()
                    .position(Position::new_absolute().left(0.).top(y))
                    .width(Size::fill())
                    .height(Size::px(1.))
                    .background(Color::from(SELECT))
            }));

        let line = Color::WHITE.with_a(51);
        let guides_layer = full()
            // Drawn only: clicks go through to what is under them.
            .interactive(false)
            .child(dashed_box(
                Bounds {
                    x: mx,
                    y: my,
                    width: wide - 2. * mx,
                    height: high - 2. * my,
                },
                0.35,
                s,
            ))
            .child(
                rect()
                    .position(Position::new_absolute().left(wide / 2.).top(my))
                    .width(Size::px(1.))
                    .height(Size::px(high - 2. * my))
                    .background(line),
            )
            .child(
                rect()
                    .position(Position::new_absolute().left(mx).top(high / 2.))
                    .width(Size::px(wide - 2. * mx))
                    .height(Size::px(1.))
                    .background(line),
            );

        // The bar leaves the top to an element picked there, which on a
        // narrow (portrait) screen it would cover.
        let low = state
            .element()
            .and_then(|element| measured.get(&element.id))
            .is_some_and(|b| b.y + b.height / 2. < high / 2.);
        let inspector = state.element().map(|element| {
            let dock = match measured.get(&element.id) {
                Some(b) if b.x + b.width / 2. >= wide / 2. => Dock::Left,
                _ => Dock::Right,
            };
            rect().key(element.id).layer(5 * BAND).child(Inspector {
                editor,
                tv,
                inputs: self.inputs,
                dock,
                bounds: measured_state,
            })
        });

        // Layers follow depth, so a deep child of one part would paint over
        // a shallow part after it: each part gets a band of its own, the
        // guides lowest and the inspector highest. The editor as a whole
        // goes above every photo and text of the screen, its
        // click-to-deselect backdrop below its own parts.
        full()
            .layer(Layer::Overlay)
            .on_global_pointer_move(on_move)
            .on_global_pointer_up(on_up)
            .child(full().layer(-1).on_pointer_down(move |_| {
                with(editor, |state| {
                    state.select(None);
                    state.set_popover(Popover::None);
                });
            }))
            .child(guides_layer)
            .children(outlines)
            .maybe_child(selection)
            .child(snap_lines.layer(3 * BAND))
            .child(toolbar(editor, &state, s, low.then_some(high)).layer(4 * BAND))
            .maybe_child(inspector)
    }
}

/// A toolbar button: a 32 px pill.
fn pill(
    label: &'static str,
    glyph: Option<Icon>,
    fill: Option<crate::theme::Rgb>,
    fg: crate::theme::Rgb,
    s: f32,
) -> Rect {
    rect()
        .height(Size::px(32. * s))
        .padding(Gaps::new(0., 14. * s, 0., 14. * s))
        .corner_radius(16. * s)
        .map(fill, |r, fill| r.background(Color::from(fill)))
        .horizontal()
        .main_align(Alignment::Center)
        .cross_align(Alignment::Center)
        .spacing(6. * s)
        .cursor(CursorIcon::Pointer)
        .maybe_child(glyph.map(|g| icon(g, 14. * s, fg)))
        .child(text(label, 13. * s, fg))
}

/// The bar's Add, Gallery | Clock, Snap, Reset, Cancel and Done: at
/// the top of the screen, or at the bottom of a screen `low` pixels high.
fn toolbar(
    editor: State<Option<EditorState>>,
    state: &EditorState,
    s: f32,
    low: Option<f32>,
) -> Rect {
    let snapping = state.snap;
    let add_menu = (state.popover == Popover::Add).then(|| add_menu(editor, s, low.is_some()));
    let bar = rect()
        .height(Size::px(48. * s))
        .padding(Gaps::new(0., 8. * s, 0., 8. * s))
        .corner_radius(24. * s)
        .background(PANEL.alpha(240))
        .horizontal()
        .cross_align(Alignment::Center)
        .spacing(6. * s)
        .on_pointer_down(|e: Event<PointerEventData>| e.stop_propagation())
        .child(
            rect()
                .child(
                    pill("Add", Some(Icon::Plus), Some(SURFACE), TEXT, s)
                        .width(Size::px(76. * s))
                        .center()
                        .on_press(move |_| {
                            with(editor, |e| {
                                let next = if e.popover == Popover::Add {
                                    Popover::None
                                } else {
                                    Popover::Add
                                };
                                e.set_popover(next);
                            });
                        }),
                )
                .maybe_child(add_menu),
        )
        .child(segmented(
            &[(Waiting::Gallery, "Gallery"), (Waiting::Clock, "Clock")],
            state.mode,
            s,
            (150., 32., 16.),
            13.,
            move |mode| with(editor, |e| e.switch(mode)),
        ))
        .child(
            pill(
                "Snap",
                snapping.then_some(Icon::Check),
                None,
                if snapping { TEXT } else { MUTED },
                s,
            )
            .on_press(move |_| with(editor, |e| e.snap = !e.snap)),
        )
        .child(
            rect()
                .width(Size::px(1.))
                .height(Size::px(24. * s))
                .background(Color::from(BORDER)),
        )
        .child(
            pill("Reset", None, None, MUTED, s).on_press(move |_| with(editor, EditorState::reset)),
        )
        .child(pill("Cancel", None, None, MUTED, s).on_press(move |_| {
            let mut editor = editor;
            editor.set(None);
        }))
        .child(
            pill(
                "Done",
                None,
                Some(ACCENT),
                crate::theme::Rgb(0xFF, 0xFF, 0xFF),
                s,
            )
            .on_press(move |_| {
                let mut editor = editor;
                let finished = editor.write().take();
                if let Some(state) = finished {
                    save(state.finish());
                }
            }),
        );
    let top = low.map_or(20. * s, |high| high - (20. + 48.) * s);
    rect()
        .position(Position::new_absolute().top(top).left(0.))
        .width(Size::fill())
        .horizontal()
        .main_align(Alignment::Center)
        .child(bar)
}

/// What + Add offers, opening away from the screen edge the bar is at.
fn add_menu(editor: State<Option<EditorState>>, s: f32, low: bool) -> Rect {
    #[expect(clippy::cast_precision_loss, reason = "six rows")]
    let rows = NewElement::ALL.len() as f32;
    let place = if low {
        Position::new_absolute()
            .top(-(rows * 36. + (rows - 1.) * 3. + 12. + 6.) * s)
            .left(0.)
    } else {
        Position::new_absolute().top(46. * s).left(0.)
    };
    panel(s, 240., 12.)
        .position(place)
        .layer(Layer::Overlay)
        .padding(6. * s)
        .spacing(3. * s)
        .children(NewElement::ALL.into_iter().map(|kind| {
            let hint = kind.hint();
            Row {
                label: text(kind.label(), 13. * s, TEXT).into(),
                hint: Some(if hint.starts_with('{') {
                    mono(hint, 11. * s, MUTED).into()
                } else {
                    text(hint, 11. * s, MUTED).into()
                }),
                height: 36. * s,
                radius: 8. * s,
                active: false,
                on_press: EventHandler::new(move |()| with(editor, |e| e.add(kind))),
            }
            .into_element()
        }))
}
