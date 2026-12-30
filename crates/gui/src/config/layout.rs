//! What the reception screen shows and where: one layout per waiting
//! mode, each a list of text elements the user can move and restyle.
//!
//! Positions survive any screen size or aspect: an element stores the
//! nearest of nine screen points (corners, edge centres, centre) and its
//! offset from there as a share of the screen's width and height.
//! Sizes are design pixels on the 1200 × 720 frame, scaled with the
//! screen like the rest of the reception screen.

use chrono::{DateTime, TimeZone};
use serde::de::DeserializeOwned;
use serde::{Deserialize, Deserializer, Serialize};

use super::reception::{DateFormat, TimeFormat};
use crate::gallery::luma::Bounds;
use crate::theme::{Rgb, Rgba, SANS};

/// Text of the white elements (time, name).
pub const TEXT: Rgb = Rgb(0xF6, 0xF1, 0xEC);
/// Secondary text over a photo (date, "Ready to cast", the credit).
pub const ON_PHOTO: Rgb = Rgb(0xE4, 0xE8, 0xED);
/// Secondary text on the dark clock.
pub const MUTED: Rgb = Rgb(0x9A, 0xA4, 0xB1);
/// What `{status}` reads while the screen waits.
pub const STATUS: &str = "Ready to cast";
/// How many recent colours the colour picker keeps.
pub const RECENT_COLOURS: usize = 7;

/// A point of the screen (or of an element) an element is placed from.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "kebab-case")]
pub enum Anchor {
    TopLeft,
    Top,
    TopRight,
    Left,
    #[default]
    Centre,
    Right,
    BottomLeft,
    Bottom,
    BottomRight,
}

/// Where along an axis: start, middle or end.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Edge {
    Start,
    Middle,
    End,
}

impl Edge {
    /// The share of a length this edge sits at.
    #[must_use]
    pub const fn fraction(self) -> f32 {
        match self {
            Self::Start => 0.,
            Self::Middle => 0.5,
            Self::End => 1.,
        }
    }

    /// The edge nearest to `fraction` of a length.
    #[must_use]
    pub fn nearest(fraction: f32) -> Self {
        if fraction < 0.25 {
            Self::Start
        } else if fraction > 0.75 {
            Self::End
        } else {
            Self::Middle
        }
    }
}

impl Anchor {
    /// Horizontal and vertical edge of this point.
    #[must_use]
    pub const fn edges(self) -> (Edge, Edge) {
        match self {
            Self::TopLeft => (Edge::Start, Edge::Start),
            Self::Top => (Edge::Middle, Edge::Start),
            Self::TopRight => (Edge::End, Edge::Start),
            Self::Left => (Edge::Start, Edge::Middle),
            Self::Centre => (Edge::Middle, Edge::Middle),
            Self::Right => (Edge::End, Edge::Middle),
            Self::BottomLeft => (Edge::Start, Edge::End),
            Self::Bottom => (Edge::Middle, Edge::End),
            Self::BottomRight => (Edge::End, Edge::End),
        }
    }

    #[must_use]
    pub const fn from_edges(x: Edge, y: Edge) -> Self {
        match (x, y) {
            (Edge::Start, Edge::Start) => Self::TopLeft,
            (Edge::Middle, Edge::Start) => Self::Top,
            (Edge::End, Edge::Start) => Self::TopRight,
            (Edge::Start, Edge::Middle) => Self::Left,
            (Edge::Middle, Edge::Middle) => Self::Centre,
            (Edge::End, Edge::Middle) => Self::Right,
            (Edge::Start, Edge::End) => Self::BottomLeft,
            (Edge::Middle, Edge::End) => Self::Bottom,
            (Edge::End, Edge::End) => Self::BottomRight,
        }
    }

    /// The screen point nearest to a box centred at `centre` on a
    /// `screen`-sized screen.
    #[must_use]
    pub fn nearest(centre: (f32, f32), screen: (f32, f32)) -> Self {
        let share = |at: f32, length: f32| if length > 0. { at / length } else { 0.5 };
        Self::from_edges(
            Edge::nearest(share(centre.0, screen.0)),
            Edge::nearest(share(centre.1, screen.1)),
        )
    }
}

/// How an element's text lines up; also the edge it grows from when its
/// text gets longer.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "kebab-case")]
pub enum Align {
    #[default]
    Left,
    Centre,
    Right,
}

impl Align {
    pub const ALL: [Self; 3] = [Self::Left, Self::Centre, Self::Right];

    #[must_use]
    pub const fn edge(self) -> Edge {
        match self {
            Self::Left => Edge::Start,
            Self::Centre => Edge::Middle,
            Self::Right => Edge::End,
        }
    }

    #[must_use]
    pub const fn label(self) -> &'static str {
        match self {
            Self::Left => "Left",
            Self::Centre => "Centre",
            Self::Right => "Right",
        }
    }
}

/// Where an element sits: a screen point and the offset from it to the
/// element, as shares of the screen's width and height.
///
/// The element point the offset reaches is the element's own `align`
/// edge across and the anchor's edge down: a top-right anchor with a
/// right-aligned element pins the element's top-right corner.
#[derive(Clone, Copy, Debug, Default, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct Placement {
    #[serde(deserialize_with = "lenient")]
    pub anchor: Anchor,
    pub x: f32,
    pub y: f32,
}

impl Placement {
    /// The pinned element point on a `screen`-sized screen, in pixels.
    #[must_use]
    pub fn point(self, screen: (f32, f32)) -> (f32, f32) {
        let (ex, ey) = self.anchor.edges();
        (
            (ex.fraction() + self.x) * screen.0,
            (ey.fraction() + self.y) * screen.1,
        )
    }

    /// Top-left corner of a `size` element aligned `align`: the inverse
    /// of [`Self::from_bounds`].
    #[cfg(test)]
    fn origin(self, align: Align, size: (f32, f32), screen: (f32, f32)) -> (f32, f32) {
        let (px, py) = self.point(screen);
        let (_, ey) = self.anchor.edges();
        (
            px - align.edge().fraction() * size.0,
            py - ey.fraction() * size.1,
        )
    }

    /// The placement that puts an `align` element at `bounds`, from
    /// `anchor`.
    #[must_use]
    pub fn from_bounds(anchor: Anchor, align: Align, bounds: Bounds, screen: (f32, f32)) -> Self {
        let (ax, ay) = anchor.edges();
        let px = bounds.x + align.edge().fraction() * bounds.width;
        let py = bounds.y + ay.fraction() * bounds.height;
        let share = |at: f32, length: f32| if length > 0. { at / length } else { 0. };
        Self {
            anchor,
            x: share(px, screen.0) - ax.fraction(),
            y: share(py, screen.1) - ay.fraction(),
        }
    }

    /// [`Self::from_bounds`] from the screen point nearest to `bounds`.
    #[must_use]
    pub fn nearest(align: Align, bounds: Bounds, screen: (f32, f32)) -> Self {
        let centre = (bounds.x + bounds.width / 2., bounds.y + bounds.height / 2.);
        Self::from_bounds(Anchor::nearest(centre, screen), align, bounds, screen)
    }
}

/// One line of text on the reception screen.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct Element {
    pub id: u32,
    /// The text, with `{name}`, `{time}`, `{date}`, `{status}` and
    /// `{credit}` filled in when shown.
    pub content: String,
    #[serde(deserialize_with = "lenient")]
    pub time_format: TimeFormat,
    #[serde(deserialize_with = "lenient")]
    pub date_format: DateFormat,
    pub font: String,
    /// Text size in design pixels (on the 720 px high frame).
    pub size: f32,
    pub weight: u16,
    pub colour: Rgba,
    #[serde(deserialize_with = "lenient")]
    pub align: Align,
    pub opacity: f32,
    /// Veil the photo behind the text just enough to read it.
    pub keep_readable: bool,
    pub placement: Placement,
}

impl Default for Element {
    fn default() -> Self {
        Self {
            id: 0,
            content: String::new(),
            time_format: TimeFormat::default(),
            date_format: DateFormat::default(),
            font: SANS.to_owned(),
            size: 36.,
            weight: 400,
            colour: TEXT.into(),
            align: Align::default(),
            opacity: 1.,
            keep_readable: true,
            placement: Placement::default(),
        }
    }
}

/// Values the tokens of an element's content stand for.
#[derive(Clone, Copy, Debug)]
pub struct Values<'a, Tz: TimeZone> {
    pub name: &'a str,
    pub credit: &'a str,
    pub now: &'a DateTime<Tz>,
}

/// A token of an element's content.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Token {
    Name,
    Time,
    Date,
    Status,
    Credit,
}

impl Token {
    pub const ALL: [Self; 5] = [
        Self::Name,
        Self::Time,
        Self::Date,
        Self::Status,
        Self::Credit,
    ];

    /// `{name}`, as typed in the content.
    #[must_use]
    pub const fn text(self) -> &'static str {
        match self {
            Self::Name => "{name}",
            Self::Time => "{time}",
            Self::Date => "{date}",
            Self::Status => "{status}",
            Self::Credit => "{credit}",
        }
    }

    fn parse(word: &str) -> Option<Self> {
        Self::ALL
            .into_iter()
            .find(|t| &t.text()[1..t.text().len() - 1] == word)
    }
}

impl Element {
    /// Whether the content uses `token`.
    #[must_use]
    pub fn uses(&self, token: Token) -> bool {
        self.content.contains(token.text())
    }

    /// The content with every known token filled in; unknown `{words}`
    /// stay as typed.
    #[must_use]
    pub fn render<Tz: TimeZone>(&self, values: &Values<'_, Tz>) -> String
    where
        Tz::Offset: std::fmt::Display,
    {
        let mut out = String::with_capacity(self.content.len());
        let mut rest = self.content.as_str();
        while let Some(open) = rest.find('{') {
            out.push_str(&rest[..open]);
            let after = &rest[open + 1..];
            let token = after
                .find('}')
                .and_then(|close| Token::parse(&after[..close]).map(|t| (t, close)));
            if let Some((token, close)) = token {
                out.push_str(&self.value(token, values));
                rest = &after[close + 1..];
            } else {
                out.push('{');
                rest = after;
            }
        }
        out.push_str(rest);
        out
    }

    fn value<Tz: TimeZone>(&self, token: Token, values: &Values<'_, Tz>) -> String
    where
        Tz::Offset: std::fmt::Display,
    {
        match token {
            Token::Name => values.name.to_owned(),
            Token::Time => self.time_format.format(values.now),
            Token::Date => self.date_format.format(values.now).unwrap_or_default(),
            Token::Status => STATUS.to_owned(),
            Token::Credit => values.credit.to_owned(),
        }
    }
}

/// The elements of one waiting mode, painted in order.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct Layout {
    #[serde(deserialize_with = "elements")]
    pub elements: Vec<Element>,
}

impl Layout {
    /// G: time and date top right, name and "Ready to cast" bottom left,
    /// the photo credit bottom right.
    #[must_use]
    pub fn gallery() -> Self {
        let place = |anchor, x, y| Placement { anchor, x, y };
        let element = |id, content: &str, size, colour: Rgb, align, placement| Element {
            id,
            content: content.to_owned(),
            size,
            colour: colour.into(),
            align,
            placement,
            ..Element::default()
        };
        // Line height 1.2: the 40 px time is 48 tall, the date 6 under it;
        // the 18 px status is 21.6 tall, the name 6 over it.
        Self {
            elements: vec![
                element(
                    1,
                    "{time}",
                    40.,
                    TEXT,
                    Align::Right,
                    place(Anchor::TopRight, -0.05, 0.05),
                ),
                element(
                    2,
                    "{date}",
                    15.,
                    ON_PHOTO,
                    Align::Right,
                    place(Anchor::TopRight, -0.05, 90. / 720.),
                ),
                element(
                    3,
                    "{name}",
                    36.,
                    TEXT,
                    Align::Left,
                    place(Anchor::BottomLeft, 0.05, -63.6 / 720.),
                ),
                element(
                    4,
                    "{status}",
                    18.,
                    ON_PHOTO,
                    Align::Left,
                    place(Anchor::BottomLeft, 0.05, -0.05),
                ),
                element(
                    5,
                    "{credit}",
                    13.,
                    ON_PHOTO,
                    Align::Right,
                    place(Anchor::BottomRight, -0.05, -0.05),
                ),
            ],
        }
    }

    /// H: a big clock centred, the name and "Ready to cast" under it.
    #[must_use]
    pub fn clock() -> Self {
        let centred = |id, content: &str, size, colour: Rgb, y| Element {
            id,
            content: content.to_owned(),
            size,
            colour: colour.into(),
            align: Align::Centre,
            placement: Placement {
                anchor: Anchor::Centre,
                x: 0.,
                y,
            },
            ..Element::default()
        };
        // The 237.6 px stack (144 + 26 + 36 + 10 + 21.6) centred on 360;
        // each element is placed by its own middle.
        Self {
            elements: vec![
                centred(1, "{time}", 120., TEXT, -46.8 / 720.),
                centred(2, "{name}", 30., TEXT, 69.2 / 720.),
                centred(3, "{status}", 18., MUTED, 108. / 720.),
            ],
        }
    }

    /// The element with `id`.
    #[must_use]
    pub fn get(&self, id: u32) -> Option<&Element> {
        self.elements.iter().find(|e| e.id == id)
    }

    pub fn get_mut(&mut self, id: u32) -> Option<&mut Element> {
        self.elements.iter_mut().find(|e| e.id == id)
    }

    /// An id no element has yet.
    #[must_use]
    pub fn next_id(&self) -> u32 {
        self.elements.iter().map(|e| e.id).max().unwrap_or(0) + 1
    }

    /// The layout from its stored JSON; `default` when it is unreadable.
    #[must_use]
    pub fn from_json(json: &str, default: impl FnOnce() -> Self) -> Self {
        serde_json::from_str(json).unwrap_or_else(|e| {
            tracing::warn!("reception layout unreadable, using the default: {e}");
            default()
        })
    }

    /// The layout as stored.
    #[must_use]
    pub fn to_json(&self) -> String {
        serde_json::to_string(self).unwrap_or_else(|e| {
            tracing::warn!("reception layout not saved: {e}");
            String::new()
        })
    }
}

/// `colour` first in `recent`, without repeats, at most
/// [`RECENT_COLOURS`] long.
pub fn remember_colour(recent: &mut Vec<Rgba>, colour: Rgba) {
    recent.retain(|c| *c != colour);
    recent.insert(0, colour);
    recent.truncate(RECENT_COLOURS);
}

/// The recent colours before the user picked any.
#[must_use]
pub fn default_recent_colours() -> Vec<Rgba> {
    [
        Rgba::new(0xF6, 0xF1, 0xEC, 255),
        Rgba::new(0xFF, 0xFF, 0xFF, 255),
        Rgba::new(0xE8, 0x80, 0x57, 255),
        Rgba::new(0x9A, 0xA4, 0xB1, 255),
        Rgba::new(0x1C, 0x18, 0x14, 255),
        Rgba::new(0xF2, 0xC1, 0x4E, 255),
        Rgba::new(0x7F, 0xB4, 0xD8, 255),
    ]
    .to_vec()
}

/// A value that does not parse keeps its default instead of failing the
/// whole element.
fn lenient<'de, D, T>(deserializer: D) -> Result<T, D::Error>
where
    D: Deserializer<'de>,
    T: DeserializeOwned + Default,
{
    let value = serde_json::Value::deserialize(deserializer)?;
    Ok(serde_json::from_value(value).unwrap_or_default())
}

/// The elements that parse; a broken one is dropped, not the layout.
fn elements<'de, D>(deserializer: D) -> Result<Vec<Element>, D::Error>
where
    D: Deserializer<'de>,
{
    let values = Vec::<serde_json::Value>::deserialize(deserializer)?;
    Ok(values
        .into_iter()
        .filter_map(|value| {
            serde_json::from_value(value)
                .inspect_err(|e| tracing::warn!("reception element dropped: {e}"))
                .ok()
        })
        .collect())
}

#[cfg(test)]
mod tests {
    use chrono::FixedOffset;

    use super::*;

    const SCREENS: [(f32, f32); 4] = [(1200., 720.), (1920., 1080.), (1024., 768.), (3440., 1440.)];

    fn at(x: f32, y: f32, width: f32, height: f32) -> Bounds {
        Bounds {
            x,
            y,
            width,
            height,
        }
    }

    fn close(a: f32, b: f32) -> bool {
        (a - b).abs() < 1e-3
    }

    #[test]
    fn a_placement_round_trips_through_bounds_on_every_screen() {
        for screen in SCREENS {
            for anchor in [
                Anchor::TopLeft,
                Anchor::Centre,
                Anchor::BottomRight,
                Anchor::Top,
                Anchor::Right,
            ] {
                for align in Align::ALL {
                    let bounds = at(screen.0 * 0.3, screen.1 * 0.6, 220., 48.);
                    let placement = Placement::from_bounds(anchor, align, bounds, screen);
                    let (x, y) = placement.origin(align, (bounds.width, bounds.height), screen);
                    assert!(
                        close(x, bounds.x) && close(y, bounds.y),
                        "{anchor:?} {align:?} {screen:?}"
                    );
                }
            }
        }
    }

    #[test]
    fn the_offset_is_a_share_of_the_screen_so_it_survives_a_new_aspect() {
        // 5 % in from the top-right corner on the frame…
        let placement = Placement {
            anchor: Anchor::TopRight,
            x: -0.05,
            y: 0.05,
        };
        // …is 5 % in on an ultra-wide screen too, right edge pinned.
        let (x, y) = placement.origin(Align::Right, (100., 50.), (3440., 1440.));
        assert!(close(x + 100., 3440. * 0.95));
        assert!(close(y, 1440. * 0.05));
    }

    #[test]
    fn the_nearest_anchor_follows_the_element_centre() {
        let screen = (1200., 720.);
        let pick = |x, y| Placement::nearest(Align::Left, at(x, y, 100., 40.), screen).anchor;
        assert_eq!(pick(60., 36.), Anchor::TopLeft);
        assert_eq!(pick(550., 30.), Anchor::Top);
        assert_eq!(pick(1040., 40.), Anchor::TopRight);
        assert_eq!(pick(20., 340.), Anchor::Left);
        assert_eq!(pick(550., 340.), Anchor::Centre);
        assert_eq!(pick(1090., 600.), Anchor::BottomRight);
        assert_eq!(pick(60., 650.), Anchor::BottomLeft);
        assert_eq!(pick(500., 660.), Anchor::Bottom);
        assert_eq!(pick(1080., 330.), Anchor::Right);
    }

    #[test]
    fn tokens_fill_in_and_unknown_words_stay() {
        let now = FixedOffset::east_opt(0)
            .and_then(|tz| tz.with_ymd_and_hms(2026, 12, 10, 21, 40, 0).single())
            .expect("valid date");
        let values = Values {
            name: "Living room",
            credit: "Salar de Uyuni · Wallpapers",
            now: &now,
        };
        let element = |content: &str| Element {
            content: content.to_owned(),
            time_format: TimeFormat::Hours12,
            date_format: DateFormat::Iso,
            ..Element::default()
        };
        assert_eq!(
            element("{name} · {status} at {time}, {date}").render(&values),
            "Living room · Ready to cast at 9:40 PM, 2026-12-10"
        );
        assert_eq!(
            element("{credit}").render(&values),
            "Salar de Uyuni · Wallpapers"
        );
        assert_eq!(element("{nope} {time").render(&values), "{nope} {time");
        assert_eq!(
            element("¡Hola {name}!").render(&values),
            "¡Hola Living room!"
        );
        let hidden = Element {
            date_format: DateFormat::Hidden,
            ..element("{date}")
        };
        assert_eq!(hidden.render(&values), "");
        assert!(element("x {date}").uses(Token::Date));
        assert!(!element("x {date}").uses(Token::Time));
    }

    #[test]
    fn layouts_survive_json_and_fill_missing_fields() {
        for layout in [Layout::gallery(), Layout::clock()] {
            assert_eq!(Layout::from_json(&layout.to_json(), Layout::clock), layout);
        }
        let json = r##"{"elements":[
            {"id":7,"content":"Hi","colour":"#FF000080","align":"sideways","future":1,
             "placement":{"anchor":"nowhere","x":0.1}},
            {"id":"not a number"},
            {"id":8}
        ],"version":3}"##;
        let layout = Layout::from_json(json, Layout::gallery);
        assert_eq!(layout.elements.len(), 2);
        let hi = layout.get(7).expect("kept");
        assert_eq!(hi.content, "Hi");
        assert_eq!(hi.colour, Rgba::new(255, 0, 0, 128));
        assert_eq!(hi.align, Align::Left);
        assert_eq!(hi.placement.anchor, Anchor::Centre);
        assert!(close(hi.placement.x, 0.1));
        assert_eq!(hi.font, SANS);
        assert!(hi.keep_readable);
        assert_eq!(layout.get(8).map(|e| e.weight), Some(400));
        assert_eq!(
            Layout::from_json("{oops", Layout::gallery),
            Layout::gallery()
        );
        assert_eq!(layout.next_id(), 9);
    }

    #[test]
    fn recent_colours_keep_the_last_seven_without_repeats() {
        let mut recent = default_recent_colours();
        let red = Rgba::new(255, 0, 0, 255);
        remember_colour(&mut recent, red);
        assert_eq!(recent.len(), RECENT_COLOURS);
        assert_eq!(recent[0], red);
        remember_colour(&mut recent, Rgba::new(0xFF, 0xFF, 0xFF, 255));
        assert_eq!(recent[0], Rgba::new(0xFF, 0xFF, 0xFF, 255));
        assert_eq!(recent[1], red);
        assert_eq!(recent.iter().filter(|c| **c == red).count(), 1);
        let mut empty = Vec::new();
        remember_colour(&mut empty, red);
        assert_eq!(empty, [red]);
    }
}
