//! HSVA colour picker: a draggable saturation × value square, hue and
//! alpha bars, hex and alpha fields, and a strip of recent colours.

use freya::components::InputColorsThemePartial;
use freya::prelude::*;

use crate::theme::{MONO, Rgb, Rgba, SANS};

/// Hue in degrees (0 to 360), saturation, value and alpha (0 to 1).
///
/// Kept apart from RGB while editing: a grey has no hue, and converting
/// through RGB would lose the one the user picked.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Hsva {
    pub h: f32,
    pub s: f32,
    pub v: f32,
    pub a: f32,
}

impl Hsva {
    #[must_use]
    #[expect(
        clippy::many_single_char_names,
        reason = "the textbook names of the conversion"
    )]
    pub fn from_rgba(c: Rgba) -> Self {
        let channel = |v: u8| f32::from(v) / 255.;
        let (r, g, b) = (channel(c.r), channel(c.g), channel(c.b));
        let max = r.max(g).max(b);
        let min = r.min(g).min(b);
        let delta = max - min;
        let h = if delta <= f32::EPSILON {
            0.
        } else if (max - r).abs() <= f32::EPSILON {
            60. * ((g - b) / delta).rem_euclid(6.)
        } else if (max - g).abs() <= f32::EPSILON {
            60. * ((b - r) / delta + 2.)
        } else {
            60. * ((r - g) / delta + 4.)
        };
        Self {
            h,
            s: if max <= f32::EPSILON { 0. } else { delta / max },
            v: max,
            a: channel(c.a),
        }
    }

    #[must_use]
    #[expect(
        clippy::many_single_char_names,
        reason = "the textbook names of the conversion"
    )]
    pub fn to_rgba(self) -> Rgba {
        let (h, s, v) = (
            self.h.rem_euclid(360.),
            self.s.clamp(0., 1.),
            self.v.clamp(0., 1.),
        );
        let c = v * s;
        let x = c * (1. - ((h / 60.) % 2. - 1.).abs());
        let m = v - c;
        let (r, g, b) = match h {
            h if h < 60. => (c, x, 0.),
            h if h < 120. => (x, c, 0.),
            h if h < 180. => (0., c, x),
            h if h < 240. => (0., x, c),
            h if h < 300. => (x, 0., c),
            _ => (c, 0., x),
        };
        Rgba::new(byte(r + m), byte(g + m), byte(b + m), byte(self.a))
    }

    /// The pure hue at full saturation and value.
    #[must_use]
    fn hue_only(self) -> Rgba {
        Self {
            s: 1.,
            v: 1.,
            a: 1.,
            ..self
        }
        .to_rgba()
    }
}

/// A 0 to 1 channel as a byte.
fn byte(value: f32) -> u8 {
    #[expect(
        clippy::cast_possible_truncation,
        clippy::cast_sign_loss,
        reason = "clamped to 0..=255 first"
    )]
    let byte = (value * 255.).round().clamp(0., 255.) as u8;
    byte
}

/// The picker's colours, so it sits on any surface.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct PickerColors {
    pub panel: Rgb,
    pub field: Rgb,
    pub border: Rgb,
    pub text: Rgb,
    pub muted: Rgb,
    /// Ring of the recent colour that is the current one.
    pub ring: Rgb,
}

impl PickerColors {
    /// On the always-dark reception screen.
    #[must_use]
    pub const fn dark() -> Self {
        Self {
            panel: Rgb(0x1F, 0x26, 0x30),
            field: Rgb(0x16, 0x1B, 0x22),
            border: Rgb(0x2E, 0x36, 0x42),
            text: Rgb(0xF6, 0xF1, 0xEC),
            muted: Rgb(0x9A, 0xA4, 0xB1),
            ring: Rgb(0xE8, 0x80, 0x57),
        }
    }
}

/// Which track a drag moves.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
enum Track {
    #[default]
    None,
    Square,
    Hue,
    Alpha,
}

impl Track {
    /// The colour a pointer at `at` picks on this track laid out at
    /// `area`; `None` before the track is measured.
    fn pick(self, current: Hsva, area: Area, at: CursorPoint) -> Option<Hsva> {
        if area.width() <= 0. || area.height() <= 0. {
            return None;
        }
        #[expect(
            clippy::cast_possible_truncation,
            reason = "a pointer position fits an f32"
        )]
        let (x, y) = (at.x as f32, at.y as f32);
        let across = ((x - area.min_x()) / area.width()).clamp(0., 1.);
        let down = ((y - area.min_y()) / area.height()).clamp(0., 1.);
        Some(match self {
            Self::Square => Hsva {
                s: across,
                v: 1. - down,
                ..current
            },
            Self::Hue => Hsva {
                h: across * 360.,
                ..current
            },
            Self::Alpha => Hsva {
                a: across,
                ..current
            },
            Self::None => return None,
        })
    }
}

/// An HSVA picker panel for `value`, `scale` times its 264 px design
/// width. Key it by what it edits: it keeps its own hue while open.
#[derive(Clone, PartialEq)]
pub struct ColorPicker {
    pub value: Rgba,
    pub recent: Vec<Rgba>,
    pub scale: f32,
    pub colors: PickerColors,
    pub on_change: EventHandler<Rgba>,
    /// Accessibility ids of the hex and alpha fields, so a host can tell
    /// when they have the keyboard.
    pub fields: (AccessibilityId, AccessibilityId),
}

impl Component for ColorPicker {
    #[expect(
        clippy::too_many_lines,
        reason = "one panel: square, two bars, two fields and the recent strip"
    )]
    fn render(&self) -> impl IntoElement {
        let initial = self.value;
        let hsva = use_state(move || Hsva::from_rgba(initial));
        let mut dragging = use_state(Track::default);
        let mut areas = use_state(|| [Area::default(); 3]);
        let hex = use_state(move || initial.hex());
        let alpha = use_state(move || percent(initial.a));
        use_side_effect(move || {
            let now = hsva.read().to_rgba();
            let (mut hex, mut alpha) = (hex, alpha);
            if Rgba::parse(&hex.peek()).map(Rgba::rgb) != Some(now.rgb()) {
                hex.set(now.hex());
            }
            if typed_percent(&alpha.peek()) != Some(alpha_percent(now.a)) {
                alpha.set(percent(now.a));
            }
        });

        let on_change = self.on_change.clone();
        let commit = move |next: Hsva| {
            let mut hsva = hsva;
            hsva.set_if_modified(next);
            on_change.call(next.to_rgba());
        };
        let area_of = move |track: Track| {
            let areas = *areas.peek();
            match track {
                Track::Square => areas[0],
                Track::Hue => areas[1],
                Track::Alpha => areas[2],
                Track::None => Area::default(),
            }
        };
        let press = {
            let commit = commit.clone();
            move |track: Track| {
                let commit = commit.clone();
                move |e: Event<PointerEventData>| {
                    if !e.data().is_primary() {
                        return;
                    }
                    e.stop_propagation();
                    dragging.set(track);
                    let current = *hsva.peek();
                    if let Some(next) = track.pick(current, area_of(track), e.global_location()) {
                        commit(next);
                    }
                }
            }
        };
        let measure = move |slot: usize| {
            move |e: Event<SizedEventData>| {
                let area = e.area;
                let current = areas.peek()[slot];
                if current != area {
                    areas.write()[slot] = area;
                }
            }
        };

        let s = self.scale;
        let c = self.colors;
        let current = *hsva.read();
        let colour = current.to_rgba();
        let width = 240. * s;
        let field = |value: State<String>,
                     on: Box<dyn Fn(String)>,
                     id: AccessibilityId,
                     family: &'static str,
                     w: f32| {
            let mut value = value;
            let colors = InputColorsThemePartial {
                background: Some(Preference::Specific(Color::TRANSPARENT)),
                focus_background: Some(Preference::Specific(Color::TRANSPARENT)),
                border_fill: Some(Preference::Specific(Color::TRANSPARENT)),
                focus_border_fill: Some(Preference::Specific(Color::TRANSPARENT)),
                color: Some(Preference::Specific(Color::from(c.text))),
                placeholder_color: Some(Preference::Specific(Color::from(c.muted))),
            };
            rect()
                .width(Size::px(w))
                .height(Size::px(30. * s))
                .background(Color::from(c.field))
                .border(crate::ui::stroke(c.border, 1.))
                .corner_radius(8. * s)
                .padding(Gaps::new(0., 4. * s, 0., 4. * s))
                .cross_align(Alignment::Center)
                .main_align(Alignment::Center)
                .font_family(family)
                .font_size(12. * s)
                .child(
                    Input::new(WritableSetter::new(value, move |text: String| {
                        value.set(text.clone());
                        on(text);
                    }))
                    .a11y_id(id)
                    .width(Size::fill())
                    .theme_colors(colors)
                    .flat(),
                )
        };
        let on_hex: Box<dyn Fn(String)> = Box::new({
            let commit = commit.clone();
            move |text: String| {
                let digits = text.trim().trim_start_matches('#');
                if digits.len() == 6
                    && let Some(rgb) = Rgba::parse(digits)
                {
                    let current = *hsva.peek();
                    commit(Hsva {
                        a: current.a,
                        ..Hsva::from_rgba(rgb)
                    });
                }
            }
        });
        let on_alpha: Box<dyn Fn(String)> = Box::new({
            let commit = commit.clone();
            move |text: String| {
                if let Some(value) = typed_percent(&text) {
                    let current = *hsva.peek();
                    commit(Hsva {
                        a: f32::from(value) / 100.,
                        ..current
                    });
                }
            }
        });
        let marker = |left: f32, top: f32| {
            rect()
                .position(Position::new_absolute().left(left).top(top))
                .layer(1)
                .width(Size::px(14. * s))
                .height(Size::px(18. * s))
                .corner_radius(4. * s)
                .background(Color::WHITE)
                .border(crate::ui::stroke(Rgb(0x1C, 0x18, 0x14), 1.))
        };
        let bar = |slot: usize, track: Track, fill: LinearGradient, at: f32| {
            rect()
                .width(Size::px(width))
                .height(Size::px(14. * s))
                .on_sized(measure(slot))
                .on_pointer_down(press(track))
                .child(rect().expanded().corner_radius(7. * s).background(fill))
                .child(marker(
                    (at * width - 7. * s).clamp(-3. * s, width - 11. * s),
                    -2. * s,
                ))
        };
        let hue = Color::from(current.hue_only());
        let opaque = Rgba { a: 255, ..colour };
        let square = rect()
            .width(Size::px(width))
            .height(Size::px(160. * s))
            .corner_radius(8. * s)
            .on_sized(measure(0))
            .on_pointer_down(press(Track::Square))
            .child(
                rect()
                    .expanded()
                    .corner_radius(8. * s)
                    .background(
                        LinearGradient::new()
                            .angle(-90.)
                            .stop((Color::WHITE, 0.))
                            .stop((hue, 100.)),
                    )
                    .child(
                        rect()
                            .position(Position::new_absolute().top(0.).left(0.))
                            .width(Size::fill())
                            .height(Size::fill())
                            .corner_radius(8. * s)
                            .background(
                                LinearGradient::new()
                                    .angle(0.)
                                    .stop((Color::from_argb(0, 0, 0, 0), 0.))
                                    .stop((Color::BLACK, 100.)),
                            ),
                    ),
            )
            .child(
                rect()
                    .position(
                        Position::new_absolute()
                            .left(current.s * width - 7. * s)
                            .top((1. - current.v) * 160. * s - 7. * s),
                    )
                    // Above the value shade, two levels down from here.
                    .layer(3)
                    .width(Size::px(14. * s))
                    .height(Size::px(14. * s))
                    .corner_radius(7. * s)
                    .border(crate::ui::stroke(Rgb(0xFF, 0xFF, 0xFF), 2. * s)),
            );
        let recent = rect()
            .horizontal()
            .spacing(8. * s)
            .children(self.recent.iter().take(7).map(|&swatch| {
                let commit = commit.clone();
                let ring = if swatch == colour {
                    crate::ui::stroke(c.ring, 2. * s)
                } else {
                    crate::ui::stroke(c.border, 1.)
                };
                rect()
                    .width(Size::px(26. * s))
                    .height(Size::px(26. * s))
                    .corner_radius(13. * s)
                    .background(Color::from(swatch))
                    .border(ring)
                    .cursor(CursorIcon::Pointer)
                    .on_pointer_down(move |e: Event<PointerEventData>| {
                        e.stop_propagation();
                        commit(Hsva::from_rgba(swatch));
                    })
                    .into_element()
            }));

        rect()
            .width(Size::px(264. * s))
            .padding(12. * s)
            .spacing(12. * s)
            .background(Color::from(c.panel))
            .border(crate::ui::stroke(c.border, 1.))
            .corner_radius(12. * s)
            .shadow(
                Shadow::new()
                    .y(12. * s)
                    .blur(28. * s)
                    .color(Color::BLACK.with_a(115)),
            )
            .on_pointer_down(|e: Event<PointerEventData>| e.stop_propagation())
            .on_global_pointer_move(move |e: Event<PointerEventData>| {
                let track = *dragging.peek();
                if track == Track::None {
                    return;
                }
                let current = *hsva.peek();
                if let Some(next) = track.pick(current, area_of(track), e.global_location()) {
                    commit(next);
                }
            })
            .on_global_pointer_up(move |_| dragging.set_if_modified(Track::None))
            .child(square)
            .child(bar(
                1,
                Track::Hue,
                [
                    (255, 0, 0),
                    (255, 255, 0),
                    (0, 255, 0),
                    (0, 255, 255),
                    (0, 0, 255),
                    (255, 0, 255),
                    (255, 0, 0),
                ]
                .into_iter()
                .zip([0., 16.67, 33.33, 50., 66.67, 83.33, 100.])
                .fold(LinearGradient::new().angle(-90.), |g, ((r, gr, b), at)| {
                    g.stop((Color::from_rgb(r, gr, b), at))
                }),
                current.h / 360.,
            ))
            .child(bar(
                2,
                Track::Alpha,
                LinearGradient::new()
                    .angle(-90.)
                    .stop((Rgba { a: 0, ..opaque }, 0.))
                    .stop((opaque, 100.)),
                current.a,
            ))
            .child(
                rect()
                    .horizontal()
                    .spacing(8. * s)
                    .margin(Gaps::new(2. * s, 0., 0., 0.))
                    .child(field(hex, on_hex, self.fields.0, MONO, 150. * s))
                    .child(field(alpha, on_alpha, self.fields.1, SANS, 82. * s)),
            )
            .child(
                rect()
                    .spacing(6. * s)
                    .child(crate::ui::text("Recent", 11. * s, c.muted))
                    .child(recent),
            )
    }
}

/// An alpha byte as a whole percentage.
fn alpha_percent(alpha: u8) -> u8 {
    #[expect(
        clippy::cast_possible_truncation,
        clippy::cast_sign_loss,
        reason = "0..=100 after rounding"
    )]
    let percent = (f32::from(alpha) * 100. / 255.).round() as u8;
    percent
}

/// `100 %`.
fn percent(alpha: u8) -> String {
    format!("{} %", alpha_percent(alpha))
}

/// The percentage typed in the alpha field.
fn typed_percent(text: &str) -> Option<u8> {
    text.trim()
        .trim_end_matches('%')
        .trim()
        .parse::<u8>()
        .ok()
        .filter(|p| *p <= 100)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn hsv_and_rgb_round_trip() {
        for colour in [
            Rgba::new(0xF6, 0xF1, 0xEC, 255),
            Rgba::new(0xE8, 0x80, 0x57, 128),
            Rgba::new(0, 0, 0, 0),
            Rgba::new(255, 255, 255, 255),
            Rgba::new(0x7F, 0xB4, 0xD8, 200),
            Rgba::new(12, 250, 3, 255),
            Rgba::new(200, 10, 220, 17),
        ] {
            assert_eq!(Hsva::from_rgba(colour).to_rgba(), colour);
        }
    }

    #[test]
    fn primaries_have_their_hues() {
        let hue = |r, g, b| Hsva::from_rgba(Rgba::new(r, g, b, 255)).h;
        assert!((hue(255, 0, 0) - 0.).abs() < 0.01);
        assert!((hue(0, 255, 0) - 120.).abs() < 0.01);
        assert!((hue(0, 0, 255) - 240.).abs() < 0.01);
        assert!((hue(255, 0, 255) - 300.).abs() < 0.01);
        let grey = Hsva::from_rgba(Rgba::new(128, 128, 128, 255));
        assert!(grey.s.abs() < f32::EPSILON);
        let orange = Hsva {
            h: 30.,
            s: 1.,
            v: 1.,
            a: 1.,
        };
        assert_eq!(orange.to_rgba(), Rgba::new(255, 128, 0, 255));
        assert_eq!(orange.hue_only(), Rgba::new(255, 128, 0, 255));
    }

    #[test]
    fn a_drag_picks_from_where_the_pointer_is() {
        let area = Area::new((10., 20.).into(), (200., 100.).into());
        let start = Hsva {
            h: 0.,
            s: 0.,
            v: 0.,
            a: 1.,
        };
        let picked = Track::Square
            .pick(start, area, CursorPoint::new(110., 45.))
            .expect("measured");
        assert!((picked.s - 0.5).abs() < 1e-4 && (picked.v - 0.75).abs() < 1e-4);
        let hue = Track::Hue
            .pick(start, area, CursorPoint::new(500., 0.))
            .expect("measured");
        assert!((hue.h - 360.).abs() < 1e-4);
        assert_eq!(
            Track::Alpha.pick(start, Area::default(), CursorPoint::new(0., 0.)),
            None
        );
    }
}
