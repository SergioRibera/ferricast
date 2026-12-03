//! `wfd_*` parameter codec.
//!
//! Each parameter the Wi-Fi Display RTSP messages carry is a typed value
//! with a `Display` / `FromStr` round-trip. Values are written the way
//! the specification spells them (lowercase fixed-width hex, single
//! spaces); parsing accepts what devices actually send: either hex
//! case, repeated spaces, several codec descriptors, bare `none`.
//!
//! Reference: Wi-Fi Alliance *Wi-Fi Display Technical Specification*
//! §6.1.

use std::fmt::{self, Write as _};
use std::str::FromStr;

use thiserror::Error;

mod video;

pub use video::{
    H264Codec, H264Level, H264Profile, ResolutionTable, VideoChoice, VideoFormats, VideoMode,
};

#[derive(Debug, Error)]
pub enum ParamError {
    #[error("malformed `{param}`: {reason}")]
    Malformed {
        param: &'static str,
        reason: &'static str,
    },
    #[error("bad hex in `{param}` at `{token}`")]
    Hex { param: &'static str, token: String },
}

fn parse_hex_u32(param: &'static str, token: &str) -> Result<u32, ParamError> {
    u32::from_str_radix(token, 16).map_err(|_| ParamError::Hex {
        param,
        token: token.to_string(),
    })
}

fn parse_hex_u16(param: &'static str, token: &str) -> Result<u16, ParamError> {
    u16::from_str_radix(token, 16).map_err(|_| ParamError::Hex {
        param,
        token: token.to_string(),
    })
}

fn parse_hex_u8(param: &'static str, token: &str) -> Result<u8, ParamError> {
    u8::from_str_radix(token, 16).map_err(|_| ParamError::Hex {
        param,
        token: token.to_string(),
    })
}

/// One `wfd_audio_codecs` entry: `name modes latency`.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum AudioFormat {
    /// 16-bit LPCM. Modes bit 0 = 44.1 kHz stereo, bit 1 = 48 kHz
    /// stereo. The 48 kHz mode is the one format every device supports.
    Lpcm { modes: u32, latency: u8 },
    /// AAC-LC at 48 kHz. Modes bit 0 = 2 channels, bit 1 = 4, bit 2 = 6,
    /// bit 3 = 8.
    Aac { modes: u32, latency: u8 },
    /// AC-3 at 48 kHz. Modes bit 0 = 2 channels, bit 1 = 4, bit 2 = 6.
    Ac3 { modes: u32, latency: u8 },
}

impl AudioFormat {
    const LPCM_48K_STEREO: u32 = 0x0000_0002;
    const AAC_STEREO: u32 = 0x0000_0001;

    /// LPCM 48 kHz stereo, mandatory for sources and sinks alike.
    #[must_use]
    pub const fn lpcm_48k_stereo() -> Self {
        Self::Lpcm {
            modes: Self::LPCM_48K_STEREO,
            latency: 0,
        }
    }

    /// AAC-LC 48 kHz stereo.
    #[must_use]
    pub const fn aac_stereo() -> Self {
        Self::Aac {
            modes: Self::AAC_STEREO,
            latency: 0,
        }
    }
}

impl fmt::Display for AudioFormat {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        let (name, modes, latency) = match self {
            Self::Lpcm { modes, latency } => ("LPCM", modes, latency),
            Self::Aac { modes, latency } => ("AAC", modes, latency),
            Self::Ac3 { modes, latency } => ("AC3", modes, latency),
        };
        write!(f, "{name} {modes:08x} {latency:02x}")
    }
}

/// What a source settled on out of a sink's [`AudioFormats`].
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum AudioChoice {
    /// LPCM 48 kHz, 16 bit, stereo.
    Lpcm,
    /// AAC-LC 48 kHz stereo.
    Aac,
}

impl AudioChoice {
    /// The single-mode entry a source sends in M4.
    #[must_use]
    pub const fn format(self) -> AudioFormat {
        match self {
            Self::Lpcm => AudioFormat::lpcm_48k_stereo(),
            Self::Aac => AudioFormat::aac_stereo(),
        }
    }
}

/// `wfd_audio_codecs`: a comma-separated list, or `none` for a sink
/// without audio.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct AudioFormats(pub Vec<AudioFormat>);

impl AudioFormats {
    /// What this implementation plays as a sink.
    #[must_use]
    pub fn sink_capabilities() -> Self {
        Self(vec![
            AudioFormat::lpcm_48k_stereo(),
            AudioFormat::aac_stereo(),
        ])
    }

    fn lists(&self, wanted: AudioChoice) -> bool {
        self.0.iter().any(|format| match (wanted, format) {
            (AudioChoice::Lpcm, AudioFormat::Lpcm { modes, .. }) => {
                modes & AudioFormat::LPCM_48K_STEREO != 0
            }
            (AudioChoice::Aac, AudioFormat::Aac { modes, .. }) => {
                modes & AudioFormat::AAC_STEREO != 0
            }
            _ => false,
        })
    }

    /// Picks AAC when the sink lists it, since it costs a fraction of
    /// LPCM's 1.5 Mbit/s of air time, and LPCM otherwise. `None` when
    /// the sink plays neither, in which case the stream goes out
    /// without audio.
    #[must_use]
    pub fn choose(&self) -> Option<AudioChoice> {
        [AudioChoice::Aac, AudioChoice::Lpcm]
            .into_iter()
            .find(|&choice| self.lists(choice))
    }
}

impl fmt::Display for AudioFormats {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        if self.0.is_empty() {
            return f.write_str("none");
        }
        for (position, format) in self.0.iter().enumerate() {
            if position > 0 {
                f.write_str(", ")?;
            }
            fmt::Display::fmt(format, f)?;
        }
        Ok(())
    }
}

impl FromStr for AudioFormats {
    type Err = ParamError;

    fn from_str(s: &str) -> Result<Self, Self::Err> {
        const PARAM: &str = "wfd_audio_codecs";
        if s.trim().eq_ignore_ascii_case("none") {
            return Ok(Self::default());
        }
        let mut formats = Vec::new();
        for entry in s.split(',').map(str::trim).filter(|e| !e.is_empty()) {
            let mut tokens = entry.split_whitespace();
            let (Some(name), Some(modes), Some(latency)) =
                (tokens.next(), tokens.next(), tokens.next())
            else {
                return Err(ParamError::Malformed {
                    param: PARAM,
                    reason: "expected `name modes latency`",
                });
            };
            let modes = parse_hex_u32(PARAM, modes)?;
            let latency = parse_hex_u8(PARAM, latency)?;
            match name.to_ascii_uppercase().as_str() {
                "LPCM" => formats.push(AudioFormat::Lpcm { modes, latency }),
                "AAC" => formats.push(AudioFormat::Aac { modes, latency }),
                "AC3" => formats.push(AudioFormat::Ac3 { modes, latency }),
                // Later revisions add codecs (E-AC3, DTS-HD, ...) that
                // are never chosen here; they must not void the list.
                _ => {}
            }
        }
        Ok(Self(formats))
    }
}

/// `wfd_content_protection`.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ContentProtection {
    None,
    /// `HDCP2.<minor> port=<port>`: the sink's HDCP 2.x TCP listener.
    Hdcp2 {
        minor: u8,
        port: u16,
    },
}

impl fmt::Display for ContentProtection {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::None => f.write_str("none"),
            Self::Hdcp2 { minor, port } => write!(f, "HDCP2.{minor} port={port}"),
        }
    }
}

impl FromStr for ContentProtection {
    type Err = ParamError;

    fn from_str(s: &str) -> Result<Self, Self::Err> {
        const PARAM: &str = "wfd_content_protection";
        let s = s.trim();
        if s.eq_ignore_ascii_case("none") {
            return Ok(Self::None);
        }
        let mut tokens = s.split_whitespace();
        let minor = tokens
            .next()
            .and_then(|version| version.strip_prefix("HDCP2."))
            .and_then(|minor| minor.parse().ok())
            .ok_or(ParamError::Malformed {
                param: PARAM,
                reason: "expected `HDCP2.<minor>`",
            })?;
        let port = tokens
            .next()
            .and_then(|spec| spec.strip_prefix("port="))
            .and_then(|port| port.parse().ok())
            .ok_or(ParamError::Malformed {
                param: PARAM,
                reason: "expected `port=<decimal>`",
            })?;
        Ok(Self::Hdcp2 { minor, port })
    }
}

/// `wfd_client_rtp_ports`: the UDP ports the sink receives RTP on.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct ClientRtpPorts {
    pub rtp_port0: u16,
    /// Second port, only non-zero for a coupled secondary sink.
    pub rtp_port1: u16,
}

impl ClientRtpPorts {
    #[must_use]
    pub const fn primary(port: u16) -> Self {
        Self {
            rtp_port0: port,
            rtp_port1: 0,
        }
    }
}

impl fmt::Display for ClientRtpPorts {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(
            f,
            "RTP/AVP/UDP;unicast {} {} mode=play",
            self.rtp_port0, self.rtp_port1,
        )
    }
}

impl FromStr for ClientRtpPorts {
    type Err = ParamError;

    fn from_str(s: &str) -> Result<Self, Self::Err> {
        const PARAM: &str = "wfd_client_rtp_ports";
        let mut tokens = s.split_whitespace();
        let profile = tokens.next().ok_or(ParamError::Malformed {
            param: PARAM,
            reason: "empty",
        })?;
        if !profile.to_ascii_uppercase().starts_with("RTP/AVP/UDP") {
            return Err(ParamError::Malformed {
                param: PARAM,
                reason: "only RTP over UDP is supported",
            });
        }
        let mut port = |reason| {
            tokens
                .next()
                .and_then(|token| token.parse().ok())
                .ok_or(ParamError::Malformed {
                    param: PARAM,
                    reason,
                })
        };
        Ok(Self {
            rtp_port0: port("rtp_port0 is not a port number")?,
            rtp_port1: port("rtp_port1 is not a port number")?,
        })
    }
}

/// `wfd_trigger_method` values.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum TriggerMethod {
    Setup,
    Pause,
    Teardown,
    Play,
}

impl fmt::Display for TriggerMethod {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(match self {
            Self::Setup => "SETUP",
            Self::Pause => "PAUSE",
            Self::Teardown => "TEARDOWN",
            Self::Play => "PLAY",
        })
    }
}

impl FromStr for TriggerMethod {
    type Err = ParamError;

    fn from_str(s: &str) -> Result<Self, Self::Err> {
        match s.trim().to_ascii_uppercase().as_str() {
            "SETUP" => Ok(Self::Setup),
            "PAUSE" => Ok(Self::Pause),
            "TEARDOWN" => Ok(Self::Teardown),
            "PLAY" => Ok(Self::Play),
            _ => Err(ParamError::Malformed {
                param: "wfd_trigger_method",
                reason: "unknown trigger",
            }),
        }
    }
}

/// `wfd_connector_type`: the physical display connector of the sink.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
#[repr(u8)]
pub enum ConnectorType {
    Vga = 0x00,
    SVideo = 0x01,
    Composite = 0x02,
    Component = 0x03,
    Dvi = 0x04,
    Hdmi = 0x05,
    Lvds = 0x06,
    Jaeger = 0x08,
    MipiDsi = 0x09,
    DisplayPort = 0x0A,
    Internal = 0xFF,
}

impl fmt::Display for ConnectorType {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "{:02x}", *self as u8)
    }
}

/// `wfd_presentation_URL`: an absolute `rtsp://` URL per stream, the
/// second one `none` unless a secondary sink is coupled.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct PresentationUrl {
    pub url0: String,
    pub url1: Option<String>,
}

impl PresentationUrl {
    #[must_use]
    pub fn primary(url: impl Into<String>) -> Self {
        Self {
            url0: url.into(),
            url1: None,
        }
    }
}

impl fmt::Display for PresentationUrl {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(
            f,
            "{} {}",
            self.url0,
            self.url1.as_deref().unwrap_or("none")
        )
    }
}

impl FromStr for PresentationUrl {
    type Err = ParamError;

    fn from_str(s: &str) -> Result<Self, Self::Err> {
        let mut parts = s.split_whitespace();
        let url0 = parts
            .next()
            .ok_or(ParamError::Malformed {
                param: "wfd_presentation_URL",
                reason: "missing url0",
            })?
            .to_string();
        let url1 = parts
            .next()
            .filter(|url| !url.eq_ignore_ascii_case("none"))
            .map(str::to_string);
        Ok(Self { url0, url1 })
    }
}

/// One line of a `text/parameters` body: `name: value`, or the bare
/// name when a GET_PARAMETER request asks for it.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ParamLine {
    pub name: String,
    pub value: Option<String>,
}

/// A `text/parameters` RTSP body.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct ParamBody(pub Vec<ParamLine>);

impl ParamBody {
    /// Adds `name: value`.
    #[must_use]
    pub fn with(mut self, name: &str, value: impl fmt::Display) -> Self {
        self.0.push(ParamLine {
            name: name.to_string(),
            value: Some(value.to_string()),
        });
        self
    }

    /// Adds a bare name, asking the peer for its value.
    #[must_use]
    pub fn asking(mut self, name: &str) -> Self {
        self.0.push(ParamLine {
            name: name.to_string(),
            value: None,
        });
        self
    }

    /// Parses a body. Lines may end in CRLF or a bare LF: some sinks
    /// send only the latter.
    #[must_use]
    pub fn decode(body: &str) -> Self {
        Self(
            body.lines()
                .map(str::trim)
                .filter(|line| !line.is_empty())
                .map(|line| {
                    let (name, value) = line.split_once(':').map_or((line, None), |(n, v)| {
                        (n.trim_end(), Some(v.trim().to_string()))
                    });
                    ParamLine {
                        name: name.to_string(),
                        value,
                    }
                })
                .collect(),
        )
    }

    /// Serializes with the CRLF line endings the specification demands.
    #[must_use]
    pub fn encode(&self) -> String {
        let mut out = String::new();
        for line in &self.0 {
            out.push_str(&line.name);
            if let Some(value) = &line.value {
                // Writing into a `String` cannot fail.
                let _ = write!(out, ": {value}");
            }
            out.push_str("\r\n");
        }
        out
    }

    /// Parameter names in the order they appear.
    pub fn names(&self) -> impl Iterator<Item = &str> {
        self.0.iter().map(|line| line.name.as_str())
    }

    #[must_use]
    pub fn contains(&self, name: &str) -> bool {
        self.names().any(|n| n.eq_ignore_ascii_case(name))
    }

    /// The value of `name`, when the body carries one.
    #[must_use]
    pub fn value(&self, name: &str) -> Option<&str> {
        self.0
            .iter()
            .find(|line| line.name.eq_ignore_ascii_case(name))
            .and_then(|line| line.value.as_deref())
    }

    /// The value of `name` parsed as `T`. `Ok(None)` when the line is
    /// missing or says `none`.
    ///
    /// # Errors
    ///
    /// Returns the parse error of a value that is present but malformed.
    pub fn parsed<T: FromStr<Err = ParamError>>(
        &self,
        name: &str,
    ) -> Result<Option<T>, ParamError> {
        match self.value(name) {
            None => Ok(None),
            Some(value) if value.eq_ignore_ascii_case("none") => Ok(None),
            Some(value) => value.parse().map(Some),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn audio_list_round_trips_and_skips_unknown_codecs() {
        let formats: AudioFormats = "LPCM 00000003 00, AAC 0000000F 00, E-AC3 00000001 00"
            .parse()
            .unwrap();
        assert_eq!(formats.0.len(), 2);
        assert_eq!(formats.to_string(), "LPCM 00000003 00, AAC 0000000f 00");
        assert_eq!(formats.choose(), Some(AudioChoice::Aac));
    }

    #[test]
    fn audio_choice_falls_back_to_lpcm_then_to_nothing() {
        let lpcm_only: AudioFormats = "LPCM 00000002 00".parse().unwrap();
        assert_eq!(lpcm_only.choose(), Some(AudioChoice::Lpcm));
        // 44.1 kHz alone is not a mode this source produces.
        let odd: AudioFormats = "LPCM 00000001 00, AC3 00000001 00".parse().unwrap();
        assert_eq!(odd.choose(), None);
        let none: AudioFormats = "none".parse().unwrap();
        assert_eq!(none.choose(), None);
        assert_eq!(none.to_string(), "none");
        assert!("LPCM 00000002".parse::<AudioFormats>().is_err());
    }

    #[test]
    fn chosen_audio_is_written_as_a_single_mode() {
        assert_eq!(AudioChoice::Lpcm.format().to_string(), "LPCM 00000002 00");
        assert_eq!(AudioChoice::Aac.format().to_string(), "AAC 00000001 00");
    }

    #[test]
    fn content_protection_accepts_any_hdcp_2_revision() {
        for text in [
            "none",
            "HDCP2.0 port=1189",
            "HDCP2.1 port=53002",
            "HDCP2.2 port=1",
        ] {
            let parsed: ContentProtection = text.parse().unwrap();
            assert_eq!(parsed.to_string(), text);
        }
        assert!("HDCP2.1".parse::<ContentProtection>().is_err());
        assert!("HDCP1.4 port=1".parse::<ContentProtection>().is_err());
    }

    #[test]
    fn client_rtp_ports_tolerate_spacing_and_case() {
        let ports: ClientRtpPorts = "RTP/AVP/UDP;unicast 1028 0 mode=play".parse().unwrap();
        assert_eq!(ports, ClientRtpPorts::primary(1028));
        assert_eq!(ports.to_string(), "RTP/AVP/UDP;unicast 1028 0 mode=play");
        let ports: ClientRtpPorts = "rtp/avp/udp;unicast  19000  19002".parse().unwrap();
        assert_eq!(ports.rtp_port1, 19002);
        assert!(
            "RTP/AVP/TCP;interleaved 0 0 mode=play"
                .parse::<ClientRtpPorts>()
                .is_err()
        );
        assert!(
            "RTP/AVP/UDP;unicast x 0 mode=play"
                .parse::<ClientRtpPorts>()
                .is_err()
        );
    }

    #[test]
    fn trigger_and_url_round_trip() {
        assert_eq!(
            "teardown".parse::<TriggerMethod>().unwrap(),
            TriggerMethod::Teardown
        );
        assert!("RECORD".parse::<TriggerMethod>().is_err());
        let url: PresentationUrl = "rtsp://192.168.49.1/wfd1.0/streamid=0 none"
            .parse()
            .unwrap();
        assert_eq!(url.url1, None);
        assert_eq!(
            url.to_string(),
            "rtsp://192.168.49.1/wfd1.0/streamid=0 none"
        );
    }

    #[test]
    fn body_decodes_requests_and_answers() {
        let request =
            ParamBody::decode("wfd_video_formats\r\nwfd_audio_codecs\nmicrosoft_cursor\r\n");
        assert_eq!(
            request.names().collect::<Vec<_>>(),
            ["wfd_video_formats", "wfd_audio_codecs", "microsoft_cursor"]
        );
        assert_eq!(request.value("wfd_audio_codecs"), None);

        let answer = ParamBody::decode(
            "wfd_audio_codecs: LPCM 00000002 00\r\n\
             wfd_content_protection: none\r\n\
             wfd_presentation_URL: rtsp://10.0.0.1/wfd1.0/streamid=0 none\r\n",
        );
        assert!(answer.contains("WFD_AUDIO_CODECS"));
        assert_eq!(
            answer.parsed::<AudioFormats>("wfd_audio_codecs").unwrap(),
            Some(AudioFormats(vec![AudioFormat::lpcm_48k_stereo()]))
        );
        assert_eq!(
            answer
                .parsed::<ClientRtpPorts>("wfd_client_rtp_ports")
                .unwrap(),
            None
        );
        // The URL contains colons of its own.
        assert_eq!(
            answer.value("wfd_presentation_URL"),
            Some("rtsp://10.0.0.1/wfd1.0/streamid=0 none")
        );
    }

    #[test]
    fn body_encodes_with_crlf() {
        let body = ParamBody::default()
            .with("wfd_trigger_method", TriggerMethod::Setup)
            .asking("wfd_idr_request_capability");
        assert_eq!(
            body.encode(),
            "wfd_trigger_method: SETUP\r\nwfd_idr_request_capability\r\n"
        );
        assert_eq!(ParamBody::decode(&body.encode()), body);
    }
}
