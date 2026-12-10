//! Snapping a dragged element to the safe area, the centre lines and the
//! other elements.

use crate::gallery::luma::Bounds;

/// Lines a box can snap to, in screen pixels.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct Lines {
    pub xs: Vec<f32>,
    pub ys: Vec<f32>,
}

impl Lines {
    /// The safe area's edges and the centre lines of a `screen` with a
    /// `margin` safe area, plus the edges and centres of `others`.
    #[must_use]
    pub fn new(
        screen: (f32, f32),
        margin: (f32, f32),
        others: impl IntoIterator<Item = Bounds>,
    ) -> Self {
        let (w, h) = screen;
        let mut lines = Self {
            xs: vec![margin.0, w / 2., w - margin.0],
            ys: vec![margin.1, h / 2., h - margin.1],
        };
        for b in others {
            lines.xs.extend([b.x, b.x + b.width / 2., b.x + b.width]);
            lines.ys.extend([b.y, b.y + b.height / 2., b.y + b.height]);
        }
        lines
    }
}

/// Where a box snapped: the moved box and the lines it met.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Snapped {
    pub bounds: Bounds,
    pub x: Option<f32>,
    pub y: Option<f32>,
}

/// The shift that puts one of `edges` on the nearest of `lines`, if one
/// is within `reach`, and that line.
fn nearest(edges: [f32; 3], lines: &[f32], reach: f32) -> Option<(f32, f32)> {
    edges
        .iter()
        .flat_map(|edge| lines.iter().map(move |line| (line - edge, *line)))
        .filter(|(shift, _)| shift.abs() <= reach)
        .min_by(|a, b| a.0.abs().total_cmp(&b.0.abs()))
}

/// `bounds` moved onto the nearest line within `reach` on each axis.
#[must_use]
pub fn snap(bounds: Bounds, lines: &Lines, reach: f32) -> Snapped {
    let x = nearest(
        [
            bounds.x,
            bounds.x + bounds.width / 2.,
            bounds.x + bounds.width,
        ],
        &lines.xs,
        reach,
    );
    let y = nearest(
        [
            bounds.y,
            bounds.y + bounds.height / 2.,
            bounds.y + bounds.height,
        ],
        &lines.ys,
        reach,
    );
    Snapped {
        bounds: Bounds {
            x: bounds.x + x.map_or(0., |(shift, _)| shift),
            y: bounds.y + y.map_or(0., |(shift, _)| shift),
            ..bounds
        },
        x: x.map(|(_, line)| line),
        y: y.map(|(_, line)| line),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn at(x: f32, y: f32) -> Bounds {
        Bounds {
            x,
            y,
            width: 200.,
            height: 40.,
        }
    }

    #[test]
    fn a_box_near_the_safe_edge_lands_on_it() {
        let lines = Lines::new((1200., 720.), (60., 36.), []);
        let snapped = snap(at(65., 300.), &lines, 8.);
        assert_eq!(snapped.bounds, at(60., 300.));
        assert_eq!(snapped.x, Some(60.));
        assert_eq!(snapped.y, None);
    }

    #[test]
    fn the_centre_and_the_right_edge_snap_too() {
        let lines = Lines::new((1200., 720.), (60., 36.), []);
        let centred = snap(at(497., 337.), &lines, 8.);
        assert_eq!(centred.bounds, at(500., 340.));
        let right = snap(at(934., 100.), &lines, 8.);
        assert_eq!(right.bounds, at(940., 100.));
    }

    #[test]
    fn other_elements_are_lines_and_far_boxes_stay() {
        let other = Bounds {
            x: 300.,
            y: 500.,
            width: 120.,
            height: 30.,
        };
        let lines = Lines::new((1200., 720.), (60., 36.), [other]);
        let aligned = snap(at(304., 200.), &lines, 8.);
        assert_eq!(aligned.bounds, at(300., 200.));
        let free = snap(at(700., 200.), &lines, 8.);
        assert_eq!(free.bounds, at(700., 200.));
        assert_eq!((free.x, free.y), (None, None));
    }

    #[test]
    fn the_closest_line_wins() {
        let lines = Lines {
            xs: vec![100., 104.],
            ys: Vec::new(),
        };
        assert_eq!(snap(at(103., 0.), &lines, 8.).bounds, at(104., 0.));
        assert_eq!(snap(at(101., 0.), &lines, 8.).bounds, at(100., 0.));
    }
}
