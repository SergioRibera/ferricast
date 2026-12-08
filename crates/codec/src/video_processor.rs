//! What the Direct3D 11 video processor is asked for, worked out apart
//! from Direct3D so that it is tested on every host: where a turned
//! picture lands in a frame ([`Turn`], [`Placement`]), which named colour
//! spaces convert a decoder picture to RGB without touching anything but
//! its matrix and range ([`Conversion`]), and when a GPU path that failed
//! is tried again ([`Degradation`]).
//!
//! The Windows code (`mf::d3d11`) pins every discriminant here to the
//! constant of the `windows` crate it stands for.

use ferricast_core::{
    ChromaLocation, ColourDescription, ColourRange, Orientation, PixelFormat, Rotation,
    TransferCharacteristics, YuvColour, YuvMatrix,
};

/// A clockwise turn the video processor applies to its input stream
/// (`D3D11_VIDEO_PROCESSOR_ROTATION`, whose values these are).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
#[repr(i32)]
pub enum Turn {
    /// `D3D11_VIDEO_PROCESSOR_ROTATION_IDENTITY`.
    Identity = 0,
    /// `D3D11_VIDEO_PROCESSOR_ROTATION_90`.
    Quarter = 1,
    /// `D3D11_VIDEO_PROCESSOR_ROTATION_180`.
    Half = 2,
    /// `D3D11_VIDEO_PROCESSOR_ROTATION_270`.
    ThreeQuarters = 3,
}

impl Turn {
    /// The turn that applies `orientation`; `None` for a mirrored picture,
    /// which a stream rotation cannot produce.
    #[must_use]
    pub const fn of(orientation: Orientation) -> Option<Self> {
        if orientation.mirrored {
            return None;
        }
        Some(match orientation.rotation {
            Rotation::None => Self::Identity,
            Rotation::Clockwise90 => Self::Quarter,
            Rotation::Half => Self::Half,
            Rotation::Clockwise270 => Self::ThreeQuarters,
        })
    }

    /// Whether the picture is left as it is.
    #[must_use]
    pub const fn is_identity(self) -> bool {
        matches!(self, Self::Identity)
    }

    /// The `D3D11_VIDEO_PROCESSOR_ROTATION` value.
    #[must_use]
    pub const fn code(self) -> i32 {
        self as i32
    }

    /// The `(width, height)` of a `width` × `height` picture once turned.
    #[must_use]
    pub const fn turned(self, (width, height): (u32, u32)) -> (u32, u32) {
        match self {
            Self::Identity | Self::Half => (width, height),
            Self::Quarter | Self::ThreeQuarters => (height, width),
        }
    }
}

/// A rectangle of a frame, edges in pixels (a Win32 `RECT`).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Placement {
    /// Left edge.
    pub left: i32,
    /// Top edge.
    pub top: i32,
    /// One past the right edge.
    pub right: i32,
    /// One past the bottom edge.
    pub bottom: i32,
}

impl Placement {
    /// Where a `source` picture goes in a `target` frame: as large as
    /// fits, aspect kept, centred, on even pixels (4:2:0 chroma).
    #[must_use]
    pub fn letterbox(source: (u32, u32), target: (u32, u32)) -> Self {
        let (sw, sh) = (u64::from(source.0.max(1)), u64::from(source.1.max(1)));
        let (tw, th) = (u64::from(target.0), u64::from(target.1));
        let (w, h) = if sw * th > sh * tw {
            (tw, (sh * tw / sw).min(th))
        } else {
            ((sw * th / sh).min(tw), th)
        };
        let even = |v: u64| i32::try_from(v & !1).unwrap_or(i32::MAX);
        let (w, h) = (even(w.max(2)), even(h.max(2)));
        let left = even(tw.saturating_sub(u64::try_from(w).unwrap_or(0)) / 2);
        let top = even(th.saturating_sub(u64::try_from(h).unwrap_or(0)) / 2);
        Self {
            left,
            top,
            right: left + w,
            bottom: top + h,
        }
    }

    /// Where a `source` picture goes once the processor has turned it by
    /// `turn`: the video processor takes the source rectangle before the
    /// rotation and the destination rectangle after it.
    #[must_use]
    pub fn of_turned(source: (u32, u32), turn: Turn, target: (u32, u32)) -> Self {
        Self::letterbox(turn.turned(source), target)
    }
}

/// A colour space the video processor knows by name
/// (`DXGI_COLOR_SPACE_TYPE`, whose values these are).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
#[repr(i32)]
pub enum ColourSpace {
    /// `DXGI_COLOR_SPACE_RGB_FULL_G22_NONE_P709`.
    RgbFullG22P709 = 0,
    /// `DXGI_COLOR_SPACE_YCBCR_STUDIO_G22_LEFT_P709`.
    YcbcrStudioG22LeftP709 = 8,
    /// `DXGI_COLOR_SPACE_YCBCR_FULL_G22_LEFT_P709`.
    YcbcrFullG22LeftP709 = 9,
    /// `DXGI_COLOR_SPACE_YCBCR_STUDIO_G22_LEFT_P2020`.
    YcbcrStudioG22LeftP2020 = 10,
    /// `DXGI_COLOR_SPACE_YCBCR_FULL_G22_LEFT_P2020`.
    YcbcrFullG22LeftP2020 = 11,
    /// `DXGI_COLOR_SPACE_RGB_FULL_G2084_NONE_P2020`.
    RgbFullG2084P2020 = 12,
    /// `DXGI_COLOR_SPACE_YCBCR_STUDIO_G2084_LEFT_P2020`.
    YcbcrStudioG2084LeftP2020 = 13,
    /// `DXGI_COLOR_SPACE_YCBCR_STUDIO_G22_TOPLEFT_P2020`.
    YcbcrStudioG22TopLeftP2020 = 15,
    /// `DXGI_COLOR_SPACE_YCBCR_STUDIO_G2084_TOPLEFT_P2020`.
    YcbcrStudioG2084TopLeftP2020 = 16,
    /// `DXGI_COLOR_SPACE_RGB_FULL_G22_NONE_P2020`.
    RgbFullG22P2020 = 17,
}

impl ColourSpace {
    /// The `DXGI_COLOR_SPACE_TYPE` value.
    #[must_use]
    pub const fn code(self) -> i32 {
        self as i32
    }
}

/// The colour spaces of one blit: the stream's YCbCr and the RGB it
/// becomes.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub struct SpacePair {
    /// The decoder picture's.
    pub stream: ColourSpace,
    /// The RGB target's.
    pub output: ColourSpace,
}

/// The texel layout of the RGB texture a picture is converted into.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum RgbTarget {
    /// `DXGI_FORMAT_B8G8R8A8_UNORM`: 8-bit pictures.
    Bgra8,
    /// `DXGI_FORMAT_R10G10B10A2_UNORM`: 10-bit pictures, nothing lost.
    Rgb10A2,
}

/// How the processor is told what its colours are.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Spaces {
    /// The original interface (`VideoProcessorSetStreamColorSpace`),
    /// which names BT.601 and BT.709 at either range: every driver has
    /// it.
    Legacy(YuvColour),
    /// Named colour spaces (`VideoProcessorSetStreamColorSpace1`), the
    /// only way to say BT.2020 or ten bits. Tried in order; the first
    /// pair the driver says it converts is used.
    Named([Option<SpacePair>; 3]),
}

/// How one kind of decoder picture becomes an RGB texture.
///
/// Every named pair keeps the stream's primaries and transfer function
/// on both sides, so the driver only undoes the YCbCr matrix and the
/// range: the RGB that comes out is still PQ, HLG or gamma coded in the
/// stream's own primaries, exactly like the planes a renderer would have
/// converted itself, and whoever draws it tags it with the stream's
/// colour description. No tone mapping is left to the driver.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Conversion {
    /// The texture the picture is written to.
    pub target: RgbTarget,
    /// The colour spaces of the blit.
    pub spaces: Spaces,
}

impl Conversion {
    /// The conversion of a `format` picture `height` rows tall signalling
    /// `colour`; `None` for pictures the processor is not asked to
    /// convert: packed RGB, planar 4:2:0, and ten-bit BT.601 (no RGB
    /// space is named for its primaries).
    #[must_use]
    pub fn of(format: PixelFormat, colour: Option<ColourDescription>, height: u32) -> Option<Self> {
        let rows = height as usize;
        let yuv = colour.map_or_else(|| YuvColour::guess(rows), |colour| colour.yuv(rows));
        let target = match format {
            PixelFormat::Nv12 => RgbTarget::Bgra8,
            PixelFormat::P010 => RgbTarget::Rgb10A2,
            PixelFormat::I420 | PixelFormat::Bgra | PixelFormat::Rgba => return None,
        };
        let legacy = matches!(yuv.matrix, YuvMatrix::Bt601 | YuvMatrix::Bt709);
        if format == PixelFormat::Nv12 && legacy {
            return Some(Self {
                target,
                spaces: Spaces::Legacy(yuv),
            });
        }
        let full = yuv.range == ColourRange::Full;
        let pair = |stream, output| Some(SpacePair { stream, output });
        let pairs = match yuv.matrix {
            YuvMatrix::Bt601 => return None,
            YuvMatrix::Bt709 => {
                let stream = if full {
                    ColourSpace::YcbcrFullG22LeftP709
                } else {
                    ColourSpace::YcbcrStudioG22LeftP709
                };
                [pair(stream, ColourSpace::RgbFullG22P709), None, None]
            }
            YuvMatrix::Bt2020 => {
                let top_left = colour
                    .and_then(|colour| colour.chroma_location)
                    .is_some_and(|location| location == ChromaLocation::TopLeft);
                let pq =
                    colour.is_some_and(|colour| colour.transfer == TransferCharacteristics::Pq);
                // The gamma-named pair converts any transfer untouched
                // (both sides name the same one); the PQ-named pair says
                // the same of PQ pictures in the words HDR drivers expect.
                let gamma = if full {
                    [
                        pair(
                            ColourSpace::YcbcrFullG22LeftP2020,
                            ColourSpace::RgbFullG22P2020,
                        ),
                        None,
                    ]
                } else {
                    let sited = |top_left: bool| {
                        pair(
                            if top_left {
                                ColourSpace::YcbcrStudioG22TopLeftP2020
                            } else {
                                ColourSpace::YcbcrStudioG22LeftP2020
                            },
                            ColourSpace::RgbFullG22P2020,
                        )
                    };
                    [sited(top_left), sited(!top_left)]
                };
                if pq && !full {
                    let stream = if top_left {
                        ColourSpace::YcbcrStudioG2084TopLeftP2020
                    } else {
                        ColourSpace::YcbcrStudioG2084LeftP2020
                    };
                    [
                        pair(stream, ColourSpace::RgbFullG2084P2020),
                        gamma[0],
                        gamma[1],
                    ]
                } else {
                    [gamma[0], gamma[1], None]
                }
            }
        };
        Some(Self {
            target,
            spaces: Spaces::Named(pairs),
        })
    }

    /// The named pairs to try, in order; empty for [`Spaces::Legacy`].
    pub fn pairs(&self) -> impl Iterator<Item = SpacePair> + use<> {
        let pairs = match self.spaces {
            Spaces::Legacy(_) => [None; 3],
            Spaces::Named(pairs) => pairs,
        };
        pairs.into_iter().flatten()
    }
}

/// Why a GPU path did not take a picture.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Failure {
    /// Something that may pass: a device being reset, memory that ran
    /// out, a call that failed for no stated reason.
    Transient,
    /// The path cannot take pictures like this one at all.
    Unsupported,
}

/// Frames skipped after the first transient failure; doubled by each
/// further one.
const FIRST_WAIT: u32 = 30;
/// Transient failures in a row after which a kind of picture is given up
/// on (about half a minute of waiting at 60 frames per second).
const MAX_TRANSIENT: u32 = 6;

/// When a GPU path that failed is tried again, per kind of picture (`K`:
/// whatever makes two pictures alike to the path: their device, size,
/// format, turn).
///
/// - A new kind of picture always gets its try: what one shape could not
///   do says nothing about the next.
/// - An unsupported kind is never retried.
/// - A transient failure is retried after a wait that doubles each time,
///   and given up on after [`MAX_TRANSIENT`] in a row, so a path that
///   keeps failing costs a handful of attempts, not one per frame.
#[derive(Debug, Clone)]
pub struct Degradation<K> {
    kind: Option<K>,
    /// Transient failures in a row.
    failures: u32,
    /// Frames still to skip before the next try.
    wait: u32,
    refused: bool,
}

impl<K> Default for Degradation<K> {
    fn default() -> Self {
        Self {
            kind: None,
            failures: 0,
            wait: 0,
            refused: false,
        }
    }
}

impl<K: PartialEq> Degradation<K> {
    /// Whether the path is tried for this picture of `kind`. Called once
    /// per picture: each refusal while waiting counts the wait down.
    pub fn allows(&mut self, kind: K) -> bool {
        if self.kind.as_ref() != Some(&kind) {
            *self = Self {
                kind: Some(kind),
                ..Self::default()
            };
            return true;
        }
        if self.refused {
            return false;
        }
        if self.wait > 0 {
            self.wait -= 1;
            return false;
        }
        true
    }

    /// The try [`Self::allows`] granted failed. Returns whether the kind
    /// is now given up on (worth saying once).
    pub fn failed(&mut self, failure: Failure) -> bool {
        match failure {
            Failure::Unsupported => self.refused = true,
            Failure::Transient => {
                self.failures += 1;
                if self.failures >= MAX_TRANSIENT {
                    self.refused = true;
                } else {
                    self.wait = FIRST_WAIT << (self.failures - 1);
                }
            }
        }
        self.refused
    }

    /// The try [`Self::allows`] granted worked.
    pub const fn succeeded(&mut self) {
        self.failures = 0;
        self.wait = 0;
    }

    /// Whether the current kind is given up on.
    #[must_use]
    pub const fn refused(&self) -> bool {
        self.refused
    }
}

#[cfg(test)]
mod tests {
    use ferricast_core::{ColourPrimaries, MatrixCoefficients};

    use super::*;

    #[test]
    fn a_wider_picture_is_letterboxed_top_and_bottom() {
        let rect = Placement::letterbox((3840, 1600), (1920, 1080));
        assert_eq!((rect.left, rect.right), (0, 1920));
        assert_eq!(rect.bottom - rect.top, 800);
        assert_eq!(rect.top, 140);
    }

    #[test]
    fn a_taller_picture_is_pillarboxed_on_even_pixels() {
        let rect = Placement::letterbox((1080, 1920), (1920, 1080));
        assert_eq!((rect.top, rect.bottom), (0, 1080));
        assert_eq!(rect.left % 2, 0);
        assert_eq!((rect.right - rect.left) % 2, 0);
        assert_eq!(rect.right - rect.left, 606);
    }

    #[test]
    fn the_same_size_fills_the_frame() {
        let rect = Placement::letterbox((1280, 720), (1280, 720));
        assert_eq!(
            (rect.left, rect.top, rect.right, rect.bottom),
            (0, 0, 1280, 720)
        );
    }

    #[test]
    fn a_quarter_turned_landscape_buffer_fills_a_portrait_frame() {
        // A monitor rotated to portrait: DXGI's buffer is 1920x1080, the
        // picture the user sees 1080x1920.
        for turn in [Turn::Quarter, Turn::ThreeQuarters] {
            let rect = Placement::of_turned((1920, 1080), turn, (1080, 1920));
            assert_eq!(
                (rect.left, rect.top, rect.right, rect.bottom),
                (0, 0, 1080, 1920)
            );
        }
        // Upside down keeps the shape.
        let rect = Placement::of_turned((1920, 1080), Turn::Half, (1920, 1080));
        assert_eq!((rect.right, rect.bottom), (1920, 1080));
        // The turned picture is letterboxed like any other.
        let rect = Placement::of_turned((1920, 1080), Turn::Quarter, (1920, 1080));
        assert_eq!((rect.top, rect.bottom), (0, 1080));
        assert_eq!(rect.right - rect.left, 606);
    }

    #[test]
    fn turns_follow_the_orientation_and_refuse_mirrors() {
        let turn = |rotation| {
            Turn::of(Orientation {
                mirrored: false,
                rotation,
            })
        };
        assert_eq!(turn(Rotation::None), Some(Turn::Identity));
        assert_eq!(turn(Rotation::Clockwise90), Some(Turn::Quarter));
        assert_eq!(turn(Rotation::Half), Some(Turn::Half));
        assert_eq!(turn(Rotation::Clockwise270), Some(Turn::ThreeQuarters));
        assert_eq!(Turn::of(Orientation::FLIP_VERTICAL), None);
        for orientation in Orientation::ALL {
            if let Some(turn) = Turn::of(orientation) {
                assert_eq!(turn.turned((4, 3)), orientation.oriented_size(4, 3));
            }
        }
    }

    fn described(
        primaries: ColourPrimaries,
        transfer: TransferCharacteristics,
        matrix: MatrixCoefficients,
        range: ColourRange,
    ) -> ColourDescription {
        ColourDescription {
            primaries,
            transfer,
            matrix,
            range,
            chroma_location: None,
        }
    }

    #[test]
    fn eight_bit_sdr_keeps_the_interface_every_driver_has() {
        let hd = Conversion::of(
            PixelFormat::Nv12,
            Some(ColourDescription::BT709_LIMITED),
            1080,
        )
        .unwrap();
        assert_eq!(hd.target, RgbTarget::Bgra8);
        assert_eq!(
            hd.spaces,
            Spaces::Legacy(YuvColour {
                matrix: YuvMatrix::Bt709,
                range: ColourRange::Limited,
            })
        );
        assert_eq!(hd.pairs().count(), 0);
        // Nothing signalled: guessed from the height, as players do.
        let sd = Conversion::of(PixelFormat::Nv12, None, 480).unwrap();
        assert_eq!(sd.spaces, Spaces::Legacy(YuvColour::guess(480)));
    }

    #[test]
    fn hdr10_names_pq_first_and_keeps_it_on_both_sides() {
        let hdr10 = described(
            ColourPrimaries::Bt2020,
            TransferCharacteristics::Pq,
            MatrixCoefficients::Bt2020Ncl,
            ColourRange::Limited,
        );
        let conversion = Conversion::of(PixelFormat::P010, Some(hdr10), 2160).unwrap();
        assert_eq!(conversion.target, RgbTarget::Rgb10A2);
        let pairs: Vec<_> = conversion.pairs().collect();
        assert_eq!(
            pairs[0],
            SpacePair {
                stream: ColourSpace::YcbcrStudioG2084LeftP2020,
                output: ColourSpace::RgbFullG2084P2020,
            }
        );
        assert_eq!(pairs.len(), 3);
        assert!(
            pairs[1..]
                .iter()
                .all(|pair| pair.output == ColourSpace::RgbFullG22P2020)
        );

        let sited = hdr10.with_chroma_location(ChromaLocation::TopLeft);
        let conversion = Conversion::of(PixelFormat::P010, Some(sited), 2160).unwrap();
        assert_eq!(
            conversion.pairs().next().map(|pair| pair.stream),
            Some(ColourSpace::YcbcrStudioG2084TopLeftP2020)
        );
    }

    #[test]
    fn hlg_and_wide_sdr_convert_only_the_matrix() {
        for transfer in [
            TransferCharacteristics::Hlg,
            TransferCharacteristics::Bt2020Ten,
        ] {
            let colour = described(
                ColourPrimaries::Bt2020,
                transfer,
                MatrixCoefficients::Bt2020Ncl,
                ColourRange::Limited,
            );
            let conversion = Conversion::of(PixelFormat::P010, Some(colour), 2160).unwrap();
            let pairs: Vec<_> = conversion.pairs().collect();
            assert_eq!(
                pairs,
                [
                    SpacePair {
                        stream: ColourSpace::YcbcrStudioG22LeftP2020,
                        output: ColourSpace::RgbFullG22P2020,
                    },
                    SpacePair {
                        stream: ColourSpace::YcbcrStudioG22TopLeftP2020,
                        output: ColourSpace::RgbFullG22P2020,
                    },
                ]
            );
        }
        let full = described(
            ColourPrimaries::Bt2020,
            TransferCharacteristics::Pq,
            MatrixCoefficients::Bt2020Ncl,
            ColourRange::Full,
        );
        let pairs: Vec<_> = Conversion::of(PixelFormat::P010, Some(full), 2160)
            .unwrap()
            .pairs()
            .collect();
        assert_eq!(
            pairs,
            [SpacePair {
                stream: ColourSpace::YcbcrFullG22LeftP2020,
                output: ColourSpace::RgbFullG22P2020,
            }]
        );
    }

    #[test]
    fn ten_bit_bt709_and_eight_bit_bt2020_are_named() {
        let main10 = Conversion::of(
            PixelFormat::P010,
            Some(ColourDescription::BT709_LIMITED),
            1080,
        )
        .unwrap();
        assert_eq!(main10.target, RgbTarget::Rgb10A2);
        assert_eq!(
            main10.pairs().collect::<Vec<_>>(),
            [SpacePair {
                stream: ColourSpace::YcbcrStudioG22LeftP709,
                output: ColourSpace::RgbFullG22P709,
            }]
        );
        let wide = described(
            ColourPrimaries::Bt2020,
            TransferCharacteristics::Bt709,
            MatrixCoefficients::Bt2020Ncl,
            ColourRange::Limited,
        );
        let eight = Conversion::of(PixelFormat::Nv12, Some(wide), 1080).unwrap();
        assert_eq!(eight.target, RgbTarget::Bgra8);
        assert_eq!(eight.pairs().count(), 2);
    }

    #[test]
    fn pictures_without_a_named_rgb_space_are_left_alone() {
        assert!(
            Conversion::of(
                PixelFormat::P010,
                Some(ColourDescription::BT601_LIMITED),
                480
            )
            .is_none()
        );
        assert!(Conversion::of(PixelFormat::Bgra, None, 1080).is_none());
        assert!(Conversion::of(PixelFormat::I420, None, 1080).is_none());
    }

    #[test]
    fn an_unsupported_kind_is_refused_until_the_kind_changes() {
        let mut degradation = Degradation::default();
        assert!(degradation.allows("portrait"));
        assert!(degradation.failed(Failure::Unsupported));
        for _ in 0..1000 {
            assert!(!degradation.allows("portrait"));
        }
        assert!(degradation.allows("landscape"));
        assert!(!degradation.refused());
    }

    #[test]
    fn transient_failures_back_off_then_give_up() {
        let mut degradation = Degradation::default();
        let mut tries = 0;
        let mut frames = 0_u32;
        while !degradation.refused() {
            frames += 1;
            if degradation.allows(()) {
                tries += 1;
                degradation.failed(Failure::Transient);
            }
        }
        assert_eq!(tries, MAX_TRANSIENT);
        // 30 + 60 + 120 + 240 + 480 skipped frames between the six tries.
        assert_eq!(frames, MAX_TRANSIENT + 930);
        assert!(!degradation.allows(()));
    }

    #[test]
    fn a_success_forgets_the_failures_before_it() {
        let mut degradation = Degradation::default();
        assert!(degradation.allows(1));
        assert!(!degradation.failed(Failure::Transient));
        let waited = (0..1000).take_while(|_| !degradation.allows(1)).count();
        assert_eq!(waited, FIRST_WAIT as usize);
        degradation.succeeded();
        assert!(degradation.allows(1));
        assert!(!degradation.failed(Failure::Transient));
        // Back to the first wait, not the doubled one.
        let waited = (0..1000).take_while(|_| !degradation.allows(1)).count();
        assert_eq!(waited, FIRST_WAIT as usize);
    }
}
