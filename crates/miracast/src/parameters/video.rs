//! `wfd_video_formats`: the resolution tables, the H.264 codec
//! descriptors a sink lists, and the choice of one mode out of them.

use std::fmt;
use std::str::FromStr;

use super::{ParamError, parse_hex_u8, parse_hex_u16, parse_hex_u32};

const PARAM: &str = "wfd_video_formats";

/// Which of the three resolution bitmaps a mode belongs to.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ResolutionTable {
    Cea,
    Vesa,
    Hh,
}

impl ResolutionTable {
    const ALL: [Self; 3] = [Self::Cea, Self::Vesa, Self::Hh];

    /// `(width, height, frames per second, interlaced)` per bit index.
    const fn modes(self) -> &'static [(u16, u16, u8, bool)] {
        match self {
            Self::Cea => &[
                (640, 480, 60, false),
                (720, 480, 60, false),
                (720, 480, 60, true),
                (720, 576, 50, false),
                (720, 576, 50, true),
                (1280, 720, 30, false),
                (1280, 720, 60, false),
                (1920, 1080, 30, false),
                (1920, 1080, 60, false),
                (1920, 1080, 60, true),
                (1280, 720, 25, false),
                (1280, 720, 50, false),
                (1920, 1080, 25, false),
                (1920, 1080, 50, false),
                (1920, 1080, 50, true),
                (1280, 720, 24, false),
                (1920, 1080, 24, false),
            ],
            Self::Vesa => &[
                (800, 600, 30, false),
                (800, 600, 60, false),
                (1024, 768, 30, false),
                (1024, 768, 60, false),
                (1152, 864, 30, false),
                (1152, 864, 60, false),
                (1280, 768, 30, false),
                (1280, 768, 60, false),
                (1280, 800, 30, false),
                (1280, 800, 60, false),
                (1360, 768, 30, false),
                (1360, 768, 60, false),
                (1366, 768, 30, false),
                (1366, 768, 60, false),
                (1280, 1024, 30, false),
                (1280, 1024, 60, false),
                (1400, 1050, 30, false),
                (1400, 1050, 60, false),
                (1440, 900, 30, false),
                (1440, 900, 60, false),
                (1600, 900, 30, false),
                (1600, 900, 60, false),
                (1600, 1200, 30, false),
                (1600, 1200, 60, false),
                (1680, 1024, 30, false),
                (1680, 1024, 60, false),
                (1680, 1050, 30, false),
                (1680, 1050, 60, false),
                (1920, 1200, 30, false),
            ],
            Self::Hh => &[
                (800, 480, 30, false),
                (800, 480, 60, false),
                (854, 480, 30, false),
                (854, 480, 60, false),
                (864, 480, 30, false),
                (864, 480, 60, false),
                (640, 360, 30, false),
                (640, 360, 60, false),
                (960, 540, 30, false),
                (960, 540, 60, false),
                (848, 480, 30, false),
                (848, 480, 60, false),
            ],
        }
    }

    const fn native_code(self) -> u8 {
        match self {
            Self::Cea => 0,
            Self::Vesa => 1,
            Self::Hh => 2,
        }
    }
}

/// One display mode of the Wi-Fi Display resolution tables.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct VideoMode {
    pub table: ResolutionTable,
    /// Bit index inside the table's bitmap.
    pub index: u8,
    pub width: u16,
    pub height: u16,
    pub fps: u8,
    pub interlaced: bool,
}

impl VideoMode {
    /// 640x480p60, the one mode every sink must accept.
    pub const MANDATORY: Self = Self {
        table: ResolutionTable::Cea,
        index: 0,
        width: 640,
        height: 480,
        fps: 60,
        interlaced: false,
    };

    /// The mode a table lists at `index`, if it has that many.
    #[must_use]
    pub fn lookup(table: ResolutionTable, index: u8) -> Option<Self> {
        let &(width, height, fps, interlaced) = table.modes().get(usize::from(index))?;
        Some(Self {
            table,
            index,
            width,
            height,
            fps,
            interlaced,
        })
    }

    /// Every mode whose bit is set in `bitmap`.
    fn in_bitmap(table: ResolutionTable, bitmap: u32) -> impl Iterator<Item = Self> {
        (0u8..32)
            .filter(move |index| bitmap & (1 << index) != 0)
            .filter_map(move |index| Self::lookup(table, index))
    }

    /// The mode with exactly this picture size and rate.
    #[must_use]
    pub fn exact(width: u32, height: u32, fps: u32) -> Option<Self> {
        ResolutionTable::ALL
            .into_iter()
            .flat_map(|table| Self::in_bitmap(table, u32::MAX))
            .find(|mode| {
                !mode.interlaced
                    && u32::from(mode.width) == width
                    && u32::from(mode.height) == height
                    && u32::from(mode.fps) == fps
            })
    }

    const fn bit(self) -> u32 {
        1 << self.index
    }

    fn macroblocks(self) -> u32 {
        u32::from(self.width).div_ceil(16) * u32::from(self.height).div_ceil(16)
    }

    fn pixels(self) -> u32 {
        u32::from(self.width) * u32::from(self.height)
    }

    /// The lowest level whose frame size and decoding rate limits this
    /// mode stays within.
    fn required_level(self) -> Option<H264Level> {
        let frame = self.macroblocks();
        let rate = frame * u32::from(self.fps);
        H264Level::ASCENDING.into_iter().find(|level| {
            frame <= level.max_frame_macroblocks() && rate <= level.max_macroblock_rate()
        })
    }
}

impl fmt::Display for VideoMode {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        let scan = if self.interlaced { 'i' } else { 'p' };
        write!(f, "{}x{}{scan}{}", self.width, self.height, self.fps)
    }
}

/// The two H.264 profiles Wi-Fi Display R1 allows.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum H264Profile {
    ConstrainedBaseline,
    ConstrainedHigh,
}

impl H264Profile {
    const fn bit(self) -> u8 {
        match self {
            Self::ConstrainedBaseline => 0x01,
            Self::ConstrainedHigh => 0x02,
        }
    }
}

/// The H.264 levels of the `wfd_video_formats` level bitmap.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord)]
pub enum H264Level {
    L3_1,
    L3_2,
    L4,
    L4_1,
    L4_2,
}

impl H264Level {
    const ASCENDING: [Self; 5] = [Self::L3_1, Self::L3_2, Self::L4, Self::L4_1, Self::L4_2];

    const fn bit(self) -> u8 {
        match self {
            Self::L3_1 => 0x01,
            Self::L3_2 => 0x02,
            Self::L4 => 0x04,
            Self::L4_1 => 0x08,
            Self::L4_2 => 0x10,
        }
    }

    /// The highest level set in a bitmap. A sink names its maximum and
    /// thereby every level below it; an empty bitmap is read as the
    /// mandatory 3.1.
    fn highest_in(bitmap: u8) -> Self {
        Self::ASCENDING
            .into_iter()
            .rev()
            .find(|level| bitmap & level.bit() != 0)
            .unwrap_or(Self::L3_1)
    }

    /// `MaxFS` of H.264 table A-1.
    const fn max_frame_macroblocks(self) -> u32 {
        match self {
            Self::L3_1 => 3_600,
            Self::L3_2 => 5_120,
            Self::L4 | Self::L4_1 => 8_192,
            Self::L4_2 => 8_704,
        }
    }

    /// `MaxMBPS` of H.264 table A-1.
    const fn max_macroblock_rate(self) -> u32 {
        match self {
            Self::L3_1 => 108_000,
            Self::L3_2 => 216_000,
            Self::L4 | Self::L4_1 => 245_760,
            Self::L4_2 => 522_240,
        }
    }
}

/// One H.264 codec descriptor of `wfd_video_formats`:
/// `profile level CEA VESA HH latency min-slice slice-enc frame-rate-ctl
/// max-hres max-vres`.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct H264Codec {
    /// Profile bitmap, see [`H264Profile`].
    pub profiles: u8,
    /// Level bitmap, see [`H264Level`].
    pub levels: u8,
    pub cea: u32,
    pub vesa: u32,
    pub hh: u32,
    /// Decoder latency in units of 5 ms; 0 when unspecified.
    pub latency: u8,
    pub min_slice_size: u16,
    pub slice_encoding: u16,
    pub frame_rate_control: u8,
    pub max_hres: Option<u16>,
    pub max_vres: Option<u16>,
}

impl H264Codec {
    const fn bitmap(&self, table: ResolutionTable) -> u32 {
        match table {
            ResolutionTable::Cea => self.cea,
            ResolutionTable::Vesa => self.vesa,
            ResolutionTable::Hh => self.hh,
        }
    }

    /// Progressive modes this descriptor lists and its level can carry.
    fn usable_modes(&self) -> impl Iterator<Item = VideoMode> + '_ {
        let ceiling = H264Level::highest_in(self.levels);
        ResolutionTable::ALL
            .into_iter()
            .flat_map(|table| VideoMode::in_bitmap(table, self.bitmap(table)))
            .filter(move |mode| {
                !mode.interlaced && mode.required_level().is_some_and(|level| level <= ceiling)
            })
    }

    /// The profile to announce for a Constrained Baseline stream. A
    /// descriptor that only names Constrained High still decodes it,
    /// Constrained Baseline being a subset.
    const fn profile_for_baseline_stream(&self) -> H264Profile {
        if self.profiles & H264Profile::ConstrainedBaseline.bit() != 0 || self.profiles == 0 {
            H264Profile::ConstrainedBaseline
        } else {
            H264Profile::ConstrainedHigh
        }
    }

    fn parse(entry: &str) -> Result<Self, ParamError> {
        let mut tokens = entry.split_whitespace();
        let mut next = || {
            tokens.next().ok_or(ParamError::Malformed {
                param: PARAM,
                reason: "truncated codec descriptor",
            })
        };
        Ok(Self {
            profiles: parse_hex_u8(PARAM, next()?)?,
            levels: parse_hex_u8(PARAM, next()?)?,
            cea: parse_hex_u32(PARAM, next()?)?,
            vesa: parse_hex_u32(PARAM, next()?)?,
            hh: parse_hex_u32(PARAM, next()?)?,
            latency: parse_hex_u8(PARAM, next()?)?,
            min_slice_size: parse_hex_u16(PARAM, next()?)?,
            slice_encoding: parse_hex_u16(PARAM, next()?)?,
            frame_rate_control: parse_hex_u8(PARAM, next()?)?,
            max_hres: parse_optional_u16(next()?)?,
            max_vres: parse_optional_u16(next()?)?,
        })
    }
}

fn parse_optional_u16(token: &str) -> Result<Option<u16>, ParamError> {
    if token.eq_ignore_ascii_case("none") {
        Ok(None)
    } else {
        parse_hex_u16(PARAM, token).map(Some)
    }
}

impl fmt::Display for H264Codec {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(
            f,
            "{:02x} {:02x} {:08x} {:08x} {:08x} {:02x} {:04x} {:04x} {:02x} ",
            self.profiles,
            self.levels,
            self.cea,
            self.vesa,
            self.hh,
            self.latency,
            self.min_slice_size,
            self.slice_encoding,
            self.frame_rate_control,
        )?;
        match self.max_hres {
            Some(value) => write!(f, "{value:04x} ")?,
            None => f.write_str("none ")?,
        }
        match self.max_vres {
            Some(value) => write!(f, "{value:04x}"),
            None => f.write_str("none"),
        }
    }
}

/// What a source settled on out of a sink's [`VideoFormats`].
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct VideoChoice {
    pub mode: VideoMode,
    pub profile: H264Profile,
    pub level: H264Level,
}

/// `wfd_video_formats`: `native preferred-display-mode` followed by one
/// or more comma-separated [`H264Codec`] descriptors.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct VideoFormats {
    /// Native resolution: table in bits 2:0, index in bits 7:3.
    pub native: u8,
    pub preferred_display_mode: bool,
    pub codecs: Vec<H264Codec>,
}

impl VideoFormats {
    /// What this implementation decodes as a sink: every progressive
    /// mode up to level 4.2, announced as Constrained High (which
    /// includes Constrained Baseline streams).
    #[must_use]
    pub fn sink_capabilities() -> Self {
        let bitmap = |table: ResolutionTable| {
            VideoMode::in_bitmap(table, u32::MAX)
                .filter(|mode| !mode.interlaced && mode.required_level().is_some())
                .fold(0u32, |bits, mode| bits | mode.bit())
        };
        Self {
            // 1920x1080p30.
            native: ResolutionTable::Cea.native_code() | (7 << 3),
            preferred_display_mode: false,
            codecs: vec![H264Codec {
                profiles: H264Profile::ConstrainedHigh.bit(),
                levels: H264Level::L4_2.bit(),
                cea: bitmap(ResolutionTable::Cea),
                vesa: bitmap(ResolutionTable::Vesa),
                hh: bitmap(ResolutionTable::Hh),
                latency: 0,
                min_slice_size: 0,
                slice_encoding: 0,
                frame_rate_control: 0,
                max_hres: None,
                max_vres: None,
            }],
        }
    }

    /// The single-mode form a source sends in M4.
    #[must_use]
    pub fn chosen(choice: VideoChoice) -> Self {
        let bitmap = |table: ResolutionTable| {
            if table == choice.mode.table {
                choice.mode.bit()
            } else {
                0
            }
        };
        Self {
            native: 0,
            preferred_display_mode: false,
            codecs: vec![H264Codec {
                profiles: choice.profile.bit(),
                levels: choice.level.bit(),
                cea: bitmap(ResolutionTable::Cea),
                vesa: bitmap(ResolutionTable::Vesa),
                hh: bitmap(ResolutionTable::Hh),
                latency: 0,
                min_slice_size: 0,
                slice_encoding: 0,
                frame_rate_control: 0,
                max_hres: None,
                max_vres: None,
            }],
        }
    }

    /// The sink's native mode, when it names a valid one.
    #[must_use]
    pub fn native_mode(&self) -> Option<VideoMode> {
        let table = match self.native & 0x07 {
            0 => ResolutionTable::Cea,
            1 => ResolutionTable::Vesa,
            2 => ResolutionTable::Hh,
            _ => return None,
        };
        VideoMode::lookup(table, self.native >> 3)
    }

    /// The mode an M4 names: the first bit set in the first descriptor.
    #[must_use]
    pub fn first_mode(&self) -> Option<VideoMode> {
        let codec = self.codecs.first()?;
        ResolutionTable::ALL
            .into_iter()
            .flat_map(|table| VideoMode::in_bitmap(table, codec.bitmap(table)))
            .next()
    }

    /// Picks the mode to stream a `width`x`height` picture at up to
    /// `fps` frames per second, encoded as Constrained Baseline.
    ///
    /// Prefers the smallest mode that holds the whole picture, so
    /// nothing is scaled down; when none is large enough, the largest
    /// one. Among equal sizes it takes the highest rate not above
    /// `fps`. `None` when the sink lists no usable mode at all.
    #[must_use]
    pub fn choose(&self, width: u32, height: u32, fps: u32) -> Option<VideoChoice> {
        self.codecs
            .iter()
            .flat_map(|codec| codec.usable_modes().map(move |mode| (codec, mode)))
            .min_by_key(|(_, mode)| {
                let holds = u32::from(mode.width) >= width && u32::from(mode.height) >= height;
                let size_rank = if holds {
                    mode.pixels()
                } else {
                    u32::MAX - mode.pixels()
                };
                let rate = u32::from(mode.fps);
                let rate_rank = if rate <= fps {
                    fps - rate
                } else {
                    u32::MAX - 1000 + rate
                };
                (!holds, size_rank, rate_rank)
            })
            .and_then(|(codec, mode)| {
                Some(VideoChoice {
                    mode,
                    profile: codec.profile_for_baseline_stream(),
                    level: mode.required_level()?,
                })
            })
    }
}

impl fmt::Display for VideoFormats {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(
            f,
            "{:02x} {:02x}",
            self.native,
            u8::from(self.preferred_display_mode)
        )?;
        for (position, codec) in self.codecs.iter().enumerate() {
            f.write_str(if position == 0 { " " } else { ", " })?;
            fmt::Display::fmt(codec, f)?;
        }
        Ok(())
    }
}

impl FromStr for VideoFormats {
    type Err = ParamError;

    fn from_str(s: &str) -> Result<Self, Self::Err> {
        let truncated = ParamError::Malformed {
            param: PARAM,
            reason: "truncated",
        };
        let s = s.trim();
        let (native, rest) = s.split_once(char::is_whitespace).ok_or(truncated)?;
        let (preferred, rest) =
            rest.trim_start()
                .split_once(char::is_whitespace)
                .ok_or(ParamError::Malformed {
                    param: PARAM,
                    reason: "missing codec descriptor",
                })?;
        let codecs = rest
            .split(',')
            .map(str::trim)
            .filter(|entry| !entry.is_empty())
            .map(H264Codec::parse)
            .collect::<Result<Vec<_>, _>>()?;
        if codecs.is_empty() {
            return Err(ParamError::Malformed {
                param: PARAM,
                reason: "missing codec descriptor",
            });
        }
        Ok(Self {
            native: parse_hex_u8(PARAM, native)?,
            preferred_display_mode: parse_hex_u8(PARAM, preferred)? != 0,
            codecs,
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn round_trips_a_single_descriptor() {
        let text = "00 00 02 10 0001feff 3fffffff 00000fff 00 0000 0000 00 none none";
        let formats: VideoFormats = text.parse().unwrap();
        assert_eq!(formats.codecs.len(), 1);
        assert_eq!(formats.to_string(), text);
    }

    #[test]
    fn parses_several_descriptors_and_uppercase_hex() {
        let text = "38 00 01 01 0001DEFF 157C7FFF 00000FFF 00 0000 0000 11 none none, \
                    02 02 0001DEFF 157C7FFF 00000FFF 00 0000 0000 11 0780 0438";
        let formats: VideoFormats = text.parse().unwrap();
        assert_eq!(formats.codecs.len(), 2);
        assert_eq!(formats.codecs[1].max_hres, Some(1920));
        assert_eq!(
            formats.native_mode().map(|mode| mode.to_string()),
            Some("1920x1080p30".into())
        );
    }

    #[test]
    fn rejects_truncated_values() {
        assert!("00".parse::<VideoFormats>().is_err());
        assert!("00 00".parse::<VideoFormats>().is_err());
        assert!("00 00 01 01 00000001".parse::<VideoFormats>().is_err());
    }

    fn sink(levels: u8, cea: u32, vesa: u32) -> VideoFormats {
        VideoFormats {
            native: 0,
            preferred_display_mode: false,
            codecs: vec![H264Codec {
                profiles: 0x02,
                levels,
                cea,
                vesa,
                hh: 0,
                latency: 0,
                min_slice_size: 0,
                slice_encoding: 0,
                frame_rate_control: 0,
                max_hres: None,
                max_vres: None,
            }],
        }
    }

    #[test]
    fn chooses_the_matching_mode_and_rate() {
        let formats = sink(0x10, 0x0001_FFFF, 0);
        let choice = formats.choose(1920, 1080, 60).unwrap();
        assert_eq!(choice.mode.to_string(), "1920x1080p60");
        assert_eq!(choice.level, H264Level::L4_2);
        assert_eq!(choice.profile, H264Profile::ConstrainedHigh);

        let choice = formats.choose(1920, 1080, 30).unwrap();
        assert_eq!(choice.mode.to_string(), "1920x1080p30");
        assert_eq!(choice.level, H264Level::L4);
    }

    #[test]
    fn level_ceiling_excludes_heavier_modes() {
        // Level 3.1 carries 720p30 but neither 720p60 nor 1080p.
        let formats = sink(0x01, 0x0001_FFFF, 0);
        let choice = formats.choose(1920, 1080, 60).unwrap();
        assert_eq!(choice.mode.to_string(), "1280x720p30");
    }

    #[test]
    fn prefers_the_smallest_mode_holding_the_picture() {
        let formats = sink(0x10, 0x0001_FFFF, 0x1FFF_FFFF);
        assert_eq!(
            formats.choose(1280, 800, 30).unwrap().mode.to_string(),
            "1280x800p30"
        );
        // Nothing lists 1700x1000; 1680x1050 is too narrow.
        assert_eq!(
            formats.choose(1700, 1000, 30).unwrap().mode.to_string(),
            "1920x1080p30"
        );
    }

    #[test]
    fn falls_back_to_the_mandatory_mode() {
        let formats = sink(0x01, 0x0000_0001, 0);
        assert_eq!(
            formats.choose(1920, 1080, 30).unwrap().mode,
            VideoMode::MANDATORY
        );
        assert!(sink(0x01, 0, 0).choose(1920, 1080, 30).is_none());
    }

    #[test]
    fn m4_form_names_exactly_the_chosen_mode() {
        let choice = sink(0x10, 0x0001_FFFF, 0).choose(1920, 1080, 30).unwrap();
        let m4 = VideoFormats::chosen(choice);
        assert_eq!(
            m4.to_string(),
            "00 00 02 04 00000080 00000000 00000000 00 0000 0000 00 none none"
        );
        assert_eq!(m4.first_mode(), Some(choice.mode));
    }

    #[test]
    fn own_sink_capabilities_skip_interlaced_modes() {
        let caps = VideoFormats::sink_capabilities();
        let codec = caps.codecs[0];
        // 480i60, 576i50, 1080i60 and 1080i50 are bits 2, 4, 9 and 14.
        assert_eq!(codec.cea & ((1 << 2) | (1 << 4) | (1 << 9) | (1 << 14)), 0);
        assert_ne!(codec.cea & (1 << 8), 0);
        let reparsed: VideoFormats = caps.to_string().parse().unwrap();
        assert_eq!(reparsed, caps);
    }
}
