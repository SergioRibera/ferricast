//! Miracast over Infrastructure ([MS-MICE]): the signalling a source
//! uses to start a session with a sink it found on the normal LAN.
//!
//! The sink listens on TCP 7250. The source opens that connection and
//! sends `SOURCE_READY`, which names the TCP port the source itself is
//! listening on for RTSP. The sink never answers on the 7250
//! connection: it connects back to the source's RTSP port and the usual
//! Wi-Fi Display exchange runs there. `STOP_PROJECTION` on the 7250
//! connection ends the session.
//!
//! Every message is `Size (2, BE, whole message) | Version | Command`
//! followed by `Type (1) | Length (2, BE) | Value` entries.
//!
//! [MS-MICE]: https://learn.microsoft.com/en-us/openspecs/windows_protocols/ms-mice/

use std::net::SocketAddr;
use std::time::Duration;

use bytes::{BufMut, Bytes, BytesMut};
use thiserror::Error;
use tokio::io::{AsyncRead, AsyncReadExt, AsyncWrite, AsyncWriteExt};
use tokio::net::TcpStream;

/// TCP port a MICE sink listens on for signalling.
pub const MICE_CONTROL_PORT: u16 = 7250;
/// Default RTSP control port of Wi-Fi Display.
pub const WFD_RTSP_PORT: u16 = 7236;
/// DNS-SD service type MICE sinks announce.
pub const MICE_SERVICE_TYPE: &str = "_display._tcp.local.";

const MICE_VERSION: u8 = 0x01;
const HEADER_LEN: usize = 4;
const TLV_HEADER_LEN: usize = 3;
/// The friendly name is at most 520 bytes of UTF-16LE.
const MAX_FRIENDLY_NAME_BYTES: usize = 520;

const TLV_FRIENDLY_NAME: u8 = 0x00;
const TLV_RTSP_PORT: u8 = 0x02;
const TLV_SOURCE_ID: u8 = 0x03;
const TLV_SECURITY_TOKEN: u8 = 0x04;
const TLV_SECURITY_OPTIONS: u8 = 0x05;
const TLV_PIN_CHALLENGE: u8 = 0x06;
const TLV_PIN_RESPONSE_REASON: u8 = 0x07;

/// Why a MICE message could not be exchanged or understood.
#[derive(Debug, Error)]
pub enum MiceError {
    #[error("MICE message truncated: need {need} B, got {got}")]
    Truncated { need: usize, got: usize },
    #[error("MICE message declares {declared} B, which is shorter than its header")]
    BadSize { declared: usize },
    #[error("unsupported MICE version {0:#04x}")]
    BadVersion(u8),
    #[error("unknown MICE command {0:#04x}")]
    UnknownCommand(u8),
    #[error("MICE TLV {kind:#04x} has an invalid length of {len} B")]
    BadTlvLength { kind: u8, len: usize },
    #[error("MICE friendly name is not valid UTF-16")]
    BadFriendlyName,
    #[error("MICE message does not fit the 16-bit size field")]
    TooLong,
    #[error("MICE {command:?} is missing its {tlv} TLV")]
    MissingTlv {
        command: MiceCommand,
        tlv: &'static str,
    },
    #[error("MICE connection to {addr} failed")]
    Connect {
        addr: SocketAddr,
        #[source]
        source: std::io::Error,
    },
    #[error("MICE connection to {addr} timed out after {after:?}")]
    ConnectTimeout { addr: SocketAddr, after: Duration },
    #[error("MICE I/O")]
    Io(#[from] std::io::Error),
}

/// The message kinds of MS-MICE.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum MiceCommand {
    SourceReady,
    StopProjection,
    SecurityHandshake,
    SessionRequest,
    PinChallenge,
    PinResponse,
}

impl MiceCommand {
    const fn code(self) -> u8 {
        match self {
            Self::SourceReady => 0x01,
            Self::StopProjection => 0x02,
            Self::SecurityHandshake => 0x03,
            Self::SessionRequest => 0x04,
            Self::PinChallenge => 0x05,
            Self::PinResponse => 0x06,
        }
    }
}

impl TryFrom<u8> for MiceCommand {
    type Error = MiceError;

    fn try_from(code: u8) -> Result<Self, MiceError> {
        match code {
            0x01 => Ok(Self::SourceReady),
            0x02 => Ok(Self::StopProjection),
            0x03 => Ok(Self::SecurityHandshake),
            0x04 => Ok(Self::SessionRequest),
            0x05 => Ok(Self::PinChallenge),
            0x06 => Ok(Self::PinResponse),
            other => Err(MiceError::UnknownCommand(other)),
        }
    }
}

/// Identifies one source across the messages of a session.
pub type SourceId = [u8; 16];

/// One `Type | Length | Value` entry of a MICE message.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum MiceTlv {
    FriendlyName(String),
    RtspPort(u16),
    SourceId(SourceId),
    SecurityToken(Bytes),
    SecurityOptions(Bytes),
    PinChallenge(Bytes),
    PinResponseReason(u8),
    /// A type this implementation does not know; kept so a message
    /// re-encodes to the bytes it was decoded from.
    Unknown {
        kind: u8,
        value: Bytes,
    },
}

impl MiceTlv {
    fn decode(kind: u8, value: &[u8]) -> Result<Self, MiceError> {
        let bad_length = || MiceError::BadTlvLength {
            kind,
            len: value.len(),
        };
        Ok(match kind {
            TLV_FRIENDLY_NAME => {
                if !value.len().is_multiple_of(2) || value.len() > MAX_FRIENDLY_NAME_BYTES {
                    return Err(bad_length());
                }
                let units: Vec<u16> = value
                    .chunks_exact(2)
                    .map(|pair| u16::from_le_bytes([pair[0], pair[1]]))
                    .collect();
                Self::FriendlyName(
                    String::from_utf16(&units).map_err(|_| MiceError::BadFriendlyName)?,
                )
            }
            TLV_RTSP_PORT => {
                let bytes: [u8; 2] = value.try_into().map_err(|_| bad_length())?;
                Self::RtspPort(u16::from_be_bytes(bytes))
            }
            TLV_SOURCE_ID => Self::SourceId(value.try_into().map_err(|_| bad_length())?),
            TLV_SECURITY_TOKEN => Self::SecurityToken(Bytes::copy_from_slice(value)),
            TLV_SECURITY_OPTIONS => Self::SecurityOptions(Bytes::copy_from_slice(value)),
            TLV_PIN_CHALLENGE => Self::PinChallenge(Bytes::copy_from_slice(value)),
            TLV_PIN_RESPONSE_REASON => {
                let [reason] = value else {
                    return Err(bad_length());
                };
                Self::PinResponseReason(*reason)
            }
            other => Self::Unknown {
                kind: other,
                value: Bytes::copy_from_slice(value),
            },
        })
    }

    fn encode(&self, out: &mut BytesMut) -> Result<(), MiceError> {
        let (kind, value): (u8, Bytes) = match self {
            Self::FriendlyName(name) => {
                let mut utf16 = BytesMut::with_capacity(name.len() * 2);
                for unit in name.encode_utf16() {
                    // Cut on a code-unit boundary; a lone surrogate at
                    // the end is still better than a refused session.
                    if utf16.len() + 2 > MAX_FRIENDLY_NAME_BYTES {
                        break;
                    }
                    utf16.put_u16_le(unit);
                }
                (TLV_FRIENDLY_NAME, utf16.freeze())
            }
            Self::RtspPort(port) => (TLV_RTSP_PORT, Bytes::copy_from_slice(&port.to_be_bytes())),
            Self::SourceId(id) => (TLV_SOURCE_ID, Bytes::copy_from_slice(id)),
            Self::SecurityToken(value) => (TLV_SECURITY_TOKEN, value.clone()),
            Self::SecurityOptions(value) => (TLV_SECURITY_OPTIONS, value.clone()),
            Self::PinChallenge(value) => (TLV_PIN_CHALLENGE, value.clone()),
            Self::PinResponseReason(reason) => {
                (TLV_PIN_RESPONSE_REASON, Bytes::copy_from_slice(&[*reason]))
            }
            Self::Unknown { kind, value } => (*kind, value.clone()),
        };
        let len = u16::try_from(value.len()).map_err(|_| MiceError::TooLong)?;
        out.put_u8(kind);
        out.put_u16(len);
        out.put_slice(&value);
        Ok(())
    }
}

/// One MICE message.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct MiceMessage {
    pub command: MiceCommand,
    pub tlvs: Vec<MiceTlv>,
}

impl MiceMessage {
    /// The message a source opens a session with: who it is and which
    /// TCP port the sink should connect to for RTSP.
    #[must_use]
    pub fn source_ready(friendly_name: &str, rtsp_port: u16, source_id: SourceId) -> Self {
        Self {
            command: MiceCommand::SourceReady,
            tlvs: vec![
                MiceTlv::FriendlyName(friendly_name.to_owned()),
                MiceTlv::RtspPort(rtsp_port),
                MiceTlv::SourceId(source_id),
            ],
        }
    }

    /// The message a source ends its session with.
    #[must_use]
    pub fn stop_projection(friendly_name: &str, source_id: SourceId) -> Self {
        Self {
            command: MiceCommand::StopProjection,
            tlvs: vec![
                MiceTlv::FriendlyName(friendly_name.to_owned()),
                MiceTlv::SourceId(source_id),
            ],
        }
    }

    #[must_use]
    pub fn friendly_name(&self) -> Option<&str> {
        self.tlvs.iter().find_map(|tlv| match tlv {
            MiceTlv::FriendlyName(name) => Some(name.as_str()),
            _ => None,
        })
    }

    #[must_use]
    pub fn source_id(&self) -> Option<SourceId> {
        self.tlvs.iter().find_map(|tlv| match tlv {
            MiceTlv::SourceId(id) => Some(*id),
            _ => None,
        })
    }

    /// The RTSP port a `SOURCE_READY` names.
    ///
    /// # Errors
    /// [`MiceError::MissingTlv`] when the message carries none.
    pub fn rtsp_port(&self) -> Result<u16, MiceError> {
        self.tlvs
            .iter()
            .find_map(|tlv| match tlv {
                MiceTlv::RtspPort(port) => Some(*port),
                _ => None,
            })
            .ok_or(MiceError::MissingTlv {
                command: self.command,
                tlv: "RTSP port",
            })
    }

    /// Serializes the message to its wire form.
    ///
    /// # Errors
    /// [`MiceError::TooLong`] when a value or the whole message
    /// overflows its 16-bit length field.
    pub fn encode(&self) -> Result<Bytes, MiceError> {
        let mut out = BytesMut::with_capacity(64);
        out.put_u16(0);
        out.put_u8(MICE_VERSION);
        out.put_u8(self.command.code());
        for tlv in &self.tlvs {
            tlv.encode(&mut out)?;
        }
        let size = u16::try_from(out.len()).map_err(|_| MiceError::TooLong)?;
        out[..2].copy_from_slice(&size.to_be_bytes());
        Ok(out.freeze())
    }

    /// Parses one complete message.
    ///
    /// # Errors
    /// Any [`MiceError`] describing why `bytes` is not a valid message.
    pub fn decode(bytes: &[u8]) -> Result<Self, MiceError> {
        let Some((header, _)) = bytes.split_first_chunk::<HEADER_LEN>() else {
            return Err(MiceError::Truncated {
                need: HEADER_LEN,
                got: bytes.len(),
            });
        };
        let declared = usize::from(u16::from_be_bytes([header[0], header[1]]));
        if declared < HEADER_LEN {
            return Err(MiceError::BadSize { declared });
        }
        let Some(message) = bytes.get(..declared) else {
            return Err(MiceError::Truncated {
                need: declared,
                got: bytes.len(),
            });
        };
        Self::decode_parts(header[2], header[3], &message[HEADER_LEN..])
    }

    fn decode_parts(version: u8, command: u8, mut body: &[u8]) -> Result<Self, MiceError> {
        if version != MICE_VERSION {
            return Err(MiceError::BadVersion(version));
        }
        let command = MiceCommand::try_from(command)?;
        let mut tlvs = Vec::new();
        while !body.is_empty() {
            let Some((tlv_header, rest)) = body.split_first_chunk::<TLV_HEADER_LEN>() else {
                return Err(MiceError::Truncated {
                    need: TLV_HEADER_LEN,
                    got: body.len(),
                });
            };
            let len = usize::from(u16::from_be_bytes([tlv_header[1], tlv_header[2]]));
            let Some((value, rest)) = rest.split_at_checked(len) else {
                return Err(MiceError::Truncated {
                    need: len,
                    got: rest.len(),
                });
            };
            tlvs.push(MiceTlv::decode(tlv_header[0], value)?);
            body = rest;
        }
        Ok(Self { command, tlvs })
    }

    /// Reads one message off a stream.
    ///
    /// Not cancellation safe: dropping the future mid-message loses the
    /// bytes read so far.
    ///
    /// # Errors
    /// [`MiceError::Io`] when the stream fails or ends, otherwise why
    /// the bytes are not a valid message.
    pub async fn read_from<R>(reader: &mut R) -> Result<Self, MiceError>
    where
        R: AsyncRead + Unpin,
    {
        let mut header = [0u8; HEADER_LEN];
        reader.read_exact(&mut header).await?;
        let declared = usize::from(u16::from_be_bytes([header[0], header[1]]));
        let Some(body_len) = declared.checked_sub(HEADER_LEN) else {
            return Err(MiceError::BadSize { declared });
        };
        let mut body = vec![0u8; body_len];
        reader.read_exact(&mut body).await?;
        Self::decode_parts(header[2], header[3], &body)
    }

    /// Writes the message to a stream.
    ///
    /// # Errors
    /// [`MiceError::TooLong`] or the stream's I/O failure.
    pub async fn write_to<W>(&self, writer: &mut W) -> Result<(), MiceError>
    where
        W: AsyncWrite + Unpin,
    {
        writer.write_all(&self.encode()?).await?;
        writer.flush().await?;
        Ok(())
    }
}

/// The source's end of the signalling connection to one sink.
///
/// Stays open for the whole session: the sink treats the connection
/// closing as the source going away, and `STOP_PROJECTION` travels on
/// it.
#[derive(Debug)]
pub struct MiceSignalling {
    stream: TcpStream,
    friendly_name: String,
    source_id: SourceId,
}

impl MiceSignalling {
    /// Connects to the sink's signalling port and announces that the
    /// source is listening for RTSP on `rtsp_port`.
    ///
    /// # Errors
    /// [`MiceError::Connect`] / [`MiceError::ConnectTimeout`] when the
    /// sink is unreachable, or the failure to send the announcement.
    pub async fn announce(
        sink: SocketAddr,
        friendly_name: &str,
        rtsp_port: u16,
        timeout: Duration,
    ) -> Result<Self, MiceError> {
        let mut stream = tokio::time::timeout(timeout, TcpStream::connect(sink))
            .await
            .map_err(|_| MiceError::ConnectTimeout {
                addr: sink,
                after: timeout,
            })?
            .map_err(|source| MiceError::Connect { addr: sink, source })?;
        let source_id: SourceId = rand::random();
        MiceMessage::source_ready(friendly_name, rtsp_port, source_id)
            .write_to(&mut stream)
            .await?;
        Ok(Self {
            stream,
            friendly_name: friendly_name.to_owned(),
            source_id,
        })
    }

    /// Tells the sink the session is over and closes the connection.
    ///
    /// # Errors
    /// The failure to send the message; the session is over either way.
    pub async fn stop(mut self) -> Result<(), MiceError> {
        MiceMessage::stop_projection(&self.friendly_name, self.source_id)
            .write_to(&mut self.stream)
            .await?;
        self.stream.shutdown().await?;
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// The `SOURCE_READY` example of MS-MICE section 4.1.
    const SPEC_SOURCE_READY: &[u8] = &[
        0x00, 0x3D, 0x01, 0x01, 0x00, 0x00, 0x1E, 0x44, 0x00, 0x75, 0x00, 0x6D, 0x00, 0x6D, 0x00,
        0x79, 0x00, 0x31, 0x00, 0x2D, 0x00, 0x4B, 0x00, 0x61, 0x00, 0x62, 0x00, 0x79, 0x00, 0x6C,
        0x00, 0x61, 0x00, 0x6B, 0x00, 0x65, 0x00, 0x02, 0x00, 0x02, 0x1C, 0x44, 0x03, 0x00, 0x10,
        0x91, 0xF4, 0xAB, 0xE9, 0xEF, 0xF5, 0x46, 0x4A, 0xAE, 0xE2, 0x69, 0x72, 0x2A, 0xED, 0x11,
        0xB5,
    ];
    const SPEC_SOURCE_ID: SourceId = [
        0x91, 0xF4, 0xAB, 0xE9, 0xEF, 0xF5, 0x46, 0x4A, 0xAE, 0xE2, 0x69, 0x72, 0x2A, 0xED, 0x11,
        0xB5,
    ];

    #[test]
    fn decodes_the_spec_source_ready() {
        let message = MiceMessage::decode(SPEC_SOURCE_READY).unwrap();
        assert_eq!(message.command, MiceCommand::SourceReady);
        assert_eq!(message.friendly_name(), Some("Dummy1-Kabylake"));
        assert_eq!(message.rtsp_port().unwrap(), 7236);
        assert_eq!(message.source_id(), Some(SPEC_SOURCE_ID));
    }

    #[test]
    fn encodes_the_spec_source_ready() {
        let message = MiceMessage::source_ready("Dummy1-Kabylake", 7236, SPEC_SOURCE_ID);
        assert_eq!(message.encode().unwrap().as_ref(), SPEC_SOURCE_READY);
    }

    #[test]
    fn keeps_unknown_tlvs() {
        let mut bytes = SPEC_SOURCE_READY.to_vec();
        bytes.extend_from_slice(&[0x7F, 0x00, 0x02, 0xAA, 0xBB]);
        let size = u16::try_from(bytes.len()).unwrap();
        bytes[..2].copy_from_slice(&size.to_be_bytes());
        let message = MiceMessage::decode(&bytes).unwrap();
        assert!(message.tlvs.contains(&MiceTlv::Unknown {
            kind: 0x7F,
            value: Bytes::from_static(&[0xAA, 0xBB]),
        }));
        assert_eq!(message.encode().unwrap().as_ref(), bytes.as_slice());
    }

    #[test]
    fn rejects_malformed_messages() {
        assert!(matches!(
            MiceMessage::decode(&[0x00, 0x04, 0x01]),
            Err(MiceError::Truncated { .. })
        ));
        assert!(matches!(
            MiceMessage::decode(&[0x00, 0x02, 0x01, 0x01]),
            Err(MiceError::BadSize { declared: 2 })
        ));
        assert!(matches!(
            MiceMessage::decode(&[0x00, 0x04, 0x02, 0x01]),
            Err(MiceError::BadVersion(0x02))
        ));
        assert!(matches!(
            MiceMessage::decode(&[0x00, 0x04, 0x01, 0x09]),
            Err(MiceError::UnknownCommand(0x09))
        ));
        // A TLV that claims more bytes than the message holds.
        assert!(matches!(
            MiceMessage::decode(&[0x00, 0x08, 0x01, 0x01, 0x02, 0x00, 0x02, 0x1C]),
            Err(MiceError::Truncated { .. })
        ));
        // An RTSP port that is not two bytes.
        assert!(matches!(
            MiceMessage::decode(&[0x00, 0x08, 0x01, 0x01, 0x02, 0x00, 0x01, 0x1C]),
            Err(MiceError::BadTlvLength { kind: 0x02, len: 1 })
        ));
    }

    #[tokio::test]
    async fn source_announces_then_stops() {
        let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let addr = listener.local_addr().unwrap();
        let sink = tokio::spawn(async move {
            let (mut stream, _) = listener.accept().await.unwrap();
            let ready = MiceMessage::read_from(&mut stream).await.unwrap();
            let stop = MiceMessage::read_from(&mut stream).await.unwrap();
            (ready, stop)
        });

        let signalling = MiceSignalling::announce(addr, "laptop", 7236, Duration::from_secs(2))
            .await
            .unwrap();
        signalling.stop().await.unwrap();

        let (ready, stop) = sink.await.unwrap();
        assert_eq!(ready.command, MiceCommand::SourceReady);
        assert_eq!(ready.friendly_name(), Some("laptop"));
        assert_eq!(ready.rtsp_port().unwrap(), 7236);
        assert_eq!(stop.command, MiceCommand::StopProjection);
        assert_eq!(stop.source_id(), ready.source_id());
    }
}
