//! What changed in a picture since the previous one of the same source.
//!
//! Screen capture knows which parts of the screen were redrawn (Wayland
//! buffer damage, DXGI dirty rectangles, `ScreenCaptureKit`'s dirty
//! rects) and when nothing was. A frame carries that as its [`Damage`],
//! in the frame's own pixel coordinates; [`Damage::Full`] (the default)
//! says nothing is known, so every pixel counts as changed.

use std::sync::Arc;

use super::Orientation;

/// One changed area, in pixels of the picture it belongs to.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub struct DamageRect {
    /// Left edge.
    pub x: u32,
    /// Top edge.
    pub y: u32,
    /// Width, at least 1.
    pub width: u32,
    /// Height, at least 1.
    pub height: u32,
}

impl DamageRect {
    /// The part of `self` inside `bounds`, `None` when they do not meet.
    #[must_use]
    pub fn intersect(self, bounds: Self) -> Option<Self> {
        let left = self.x.max(bounds.x);
        let top = self.y.max(bounds.y);
        let right = self
            .x
            .saturating_add(self.width)
            .min(bounds.x.saturating_add(bounds.width));
        let bottom = self
            .y
            .saturating_add(self.height)
            .min(bounds.y.saturating_add(bounds.height));
        (right > left && bottom > top).then(|| Self {
            x: left,
            y: top,
            width: right - left,
            height: bottom - top,
        })
    }

    /// Pixels covered.
    #[must_use]
    pub const fn area(self) -> u64 {
        self.width as u64 * self.height as u64
    }

    /// `self` (in a `width` × `height` picture) where it lands once the
    /// picture is turned by `orientation`.
    #[must_use]
    pub fn oriented(self, orientation: Orientation, width: u32, height: u32) -> Self {
        if orientation.is_identity() || self.width == 0 || self.height == 0 {
            return self;
        }
        let corner = |x: u32, y: u32| orientation.map_point(width, height, x, y);
        let (ax, ay) = corner(self.x, self.y);
        let (bx, by) = corner(
            self.x.saturating_add(self.width - 1),
            self.y.saturating_add(self.height - 1),
        );
        Self {
            x: ax.min(bx),
            y: ay.min(by),
            width: ax.abs_diff(bx) + 1,
            height: ay.abs_diff(by) + 1,
        }
    }
}

/// What changed in a frame since the previous frame of its source.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub enum Damage {
    /// Unknown, or the whole picture: treat every pixel as changed.
    #[default]
    Full,
    /// Only these areas changed (non-empty, inside the picture).
    Rects(Arc<[DamageRect]>),
    /// Nothing changed: the picture equals the previous one.
    Unchanged,
}

impl Damage {
    /// Damage of `rects` clipped to a `width` × `height` picture; rects
    /// that fall outside are dropped. No rect at all (nothing reported)
    /// is [`Damage::Full`], as a producer that names no area knows none;
    /// rects that all fall outside the picture are [`Damage::Unchanged`].
    #[must_use]
    pub fn of_rects(rects: impl IntoIterator<Item = DamageRect>, width: u32, height: u32) -> Self {
        let bounds = DamageRect {
            x: 0,
            y: 0,
            width,
            height,
        };
        let mut any = false;
        let kept: Vec<DamageRect> = rects
            .into_iter()
            .inspect(|_| any = true)
            .filter_map(|rect| rect.intersect(bounds))
            .collect();
        match (any, kept.is_empty()) {
            (false, _) => Self::Full,
            (true, true) => Self::Unchanged,
            (true, false) => Self::Rects(kept.into()),
        }
    }

    /// Whether anything changed (unknown counts as changed).
    #[must_use]
    pub const fn changed(&self) -> bool {
        !matches!(self, Self::Unchanged)
    }

    /// The changed rects; `None` for [`Damage::Full`], empty for
    /// [`Damage::Unchanged`].
    #[must_use]
    pub fn rects(&self) -> Option<&[DamageRect]> {
        match self {
            Self::Full => None,
            Self::Rects(rects) => Some(rects),
            Self::Unchanged => Some(&[]),
        }
    }

    /// An upper bound of the pixels changed in a `width` × `height`
    /// picture (overlapping rects count twice, capped at the picture).
    #[must_use]
    pub fn changed_pixels(&self, width: u32, height: u32) -> u64 {
        let all = u64::from(width) * u64::from(height);
        match self {
            Self::Full => all,
            Self::Rects(rects) => rects.iter().map(|rect| rect.area()).sum::<u64>().min(all),
            Self::Unchanged => 0,
        }
    }

    /// The damage of the `crop` part of the picture, in `crop`'s own
    /// coordinates (its top-left corner becomes the origin).
    #[must_use]
    pub fn cropped(&self, crop: DamageRect) -> Self {
        match self {
            Self::Full => Self::Full,
            Self::Unchanged => Self::Unchanged,
            Self::Rects(rects) => {
                let inside: Vec<DamageRect> = rects
                    .iter()
                    .filter_map(|rect| rect.intersect(crop))
                    .map(|rect| DamageRect {
                        x: rect.x - crop.x,
                        y: rect.y - crop.y,
                        ..rect
                    })
                    .collect();
                if inside.is_empty() {
                    Self::Unchanged
                } else {
                    Self::Rects(inside.into())
                }
            }
        }
    }

    /// The damage of a `width` × `height` picture once it is turned by
    /// `orientation`.
    #[must_use]
    pub fn oriented(&self, orientation: Orientation, width: u32, height: u32) -> Self {
        match self {
            Self::Rects(rects) if !orientation.is_identity() => Self::Rects(
                rects
                    .iter()
                    .map(|rect| rect.oriented(orientation, width, height))
                    .collect(),
            ),
            other => other.clone(),
        }
    }

    /// What changed across `self` and then `next` (frames dropped in
    /// between leave their damage to the next one shown).
    #[must_use]
    pub fn merge(&self, next: &Self) -> Self {
        match (self, next) {
            (Self::Full, _) | (_, Self::Full) => Self::Full,
            (Self::Unchanged, other) | (other, Self::Unchanged) => other.clone(),
            (Self::Rects(a), Self::Rects(b)) => {
                Self::Rects(a.iter().chain(b.iter()).copied().collect())
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use bytes::Bytes;

    use super::*;
    use crate::{PixelFormat, RawFrame};

    const fn rect(x: u32, y: u32, width: u32, height: u32) -> DamageRect {
        DamageRect {
            x,
            y,
            width,
            height,
        }
    }

    #[test]
    fn rects_are_clipped_to_the_picture() {
        assert_eq!(Damage::of_rects([], 8, 8), Damage::Full);
        assert_eq!(
            Damage::of_rects([rect(10, 10, 2, 2)], 8, 8),
            Damage::Unchanged
        );
        assert_eq!(
            Damage::of_rects([rect(6, 6, 4, 4)], 8, 8),
            Damage::Rects(vec![rect(6, 6, 2, 2)].into())
        );
    }

    #[test]
    fn cropping_moves_rects_to_the_crop_origin() {
        let damage = Damage::Rects(vec![rect(2, 2, 4, 4), rect(20, 0, 1, 1)].into());
        assert_eq!(
            damage.cropped(rect(1, 1, 4, 4)),
            Damage::Rects(vec![rect(1, 1, 3, 3)].into())
        );
        assert_eq!(damage.cropped(rect(10, 10, 2, 2)), Damage::Unchanged);
        assert_eq!(Damage::Full.cropped(rect(0, 0, 1, 1)), Damage::Full);
    }

    #[test]
    fn merging_keeps_everything_that_changed() {
        let a = Damage::Rects(vec![rect(0, 0, 1, 1)].into());
        let b = Damage::Rects(vec![rect(1, 1, 1, 1)].into());
        assert_eq!(
            a.merge(&b),
            Damage::Rects(vec![rect(0, 0, 1, 1), rect(1, 1, 1, 1)].into())
        );
        assert_eq!(Damage::Unchanged.merge(&a), a);
        assert_eq!(a.merge(&Damage::Full), Damage::Full);
        assert_eq!(a.changed_pixels(4, 4), 1);
        assert_eq!(Damage::Full.changed_pixels(4, 4), 16);
    }

    /// Every orientation moves a one-pixel rect to where
    /// [`RawFrame::oriented`] moves that pixel.
    #[test]
    fn oriented_rects_follow_the_oriented_pixels() {
        let (width, height) = (4u32, 3u32);
        let mut data = Vec::new();
        for y in 0..height {
            for x in 0..width {
                data.extend_from_slice(&[
                    u8::try_from(x).unwrap(),
                    u8::try_from(y).unwrap(),
                    0,
                    255,
                ]);
            }
        }
        let picture = RawFrame {
            width,
            height,
            stride: width * 4,
            format: PixelFormat::Bgra,
            data: Bytes::from(data),
            timestamp_us: 0,
            colour: None,
            hdr: None,
            damage: Damage::Full,
        };
        for orientation in Orientation::ALL {
            let turned = picture.clone().oriented(orientation).unwrap();
            for y in 0..height {
                for x in 0..width {
                    let moved = rect(x, y, 1, 1).oriented(orientation, width, height);
                    let at = (moved.y * turned.stride + moved.x * 4) as usize;
                    assert_eq!(
                        &turned.data[at..at + 2],
                        &[u8::try_from(x).unwrap(), u8::try_from(y).unwrap()],
                        "{orientation:?} ({x}, {y})"
                    );
                    assert_eq!((moved.width, moved.height), (1, 1));
                }
            }
            let whole = rect(0, 0, width, height).oriented(orientation, width, height);
            let (w, h) = orientation.oriented_size(width, height);
            assert_eq!(whole, rect(0, 0, w, h), "{orientation:?}");
        }
    }
}
