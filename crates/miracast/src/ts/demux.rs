//! Transport stream packets in, elementary stream units out.

use std::collections::HashMap;

use bytes::{BufMut, Bytes, BytesMut};

use super::{
    LPCM_HEADER_BYTES, PAT_PID, STREAM_ID_PRIVATE_1, STREAM_TYPE_AAC_ADTS, STREAM_TYPE_H264,
    STREAM_TYPE_LPCM, TS_PACKET_SIZE, TS_SYNC, decode_timestamp,
};

/// What an elementary stream carries.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum StreamKind {
    /// H.264 Annex-B access units.
    H264,
    /// ADTS-framed AAC.
    AacAdts,
    /// 16-bit stereo LPCM. Units are handed out as interleaved
    /// little-endian samples, the private header removed.
    Lpcm { sample_rate: u32 },
    /// A stream type this demuxer does not interpret.
    Other(u8),
}

impl StreamKind {
    fn from_stream_type(stream_type: u8) -> Self {
        match stream_type {
            STREAM_TYPE_H264 => Self::H264,
            STREAM_TYPE_AAC_ADTS => Self::AacAdts,
            STREAM_TYPE_LPCM => Self::Lpcm {
                sample_rate: super::LPCM_SAMPLE_RATE,
            },
            other => Self::Other(other),
        }
    }

    /// Best guess from the PES stream id, for a stream whose PMT has
    /// not been seen (yet).
    fn from_stream_id(stream_id: u8) -> Self {
        match stream_id {
            0xE0..=0xEF => Self::H264,
            0xC0..=0xDF => Self::AacAdts,
            STREAM_ID_PRIVATE_1 => Self::Lpcm {
                sample_rate: super::LPCM_SAMPLE_RATE,
            },
            other => Self::Other(other),
        }
    }
}

/// One PES packet's worth of an elementary stream.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct PesUnit {
    pub pid: u16,
    pub kind: StreamKind,
    pub pts_90khz: Option<u64>,
    pub payload: Bytes,
}

#[derive(Debug, Default)]
struct PesAssembler {
    buf: BytesMut,
    pts_90khz: Option<u64>,
    stream_id: u8,
    /// Payload bytes the PES header announced; `None` when unbounded.
    expected_len: Option<usize>,
    last_counter: Option<u8>,
    in_pes: bool,
}

/// Follows PAT and PMT to the program's streams and reassembles their
/// PES packets.
#[derive(Debug, Default)]
pub struct MpegTsDemuxer {
    pmt_pid: Option<u16>,
    streams: HashMap<u16, StreamKind>,
    assemblers: HashMap<u16, PesAssembler>,
    discontinuities: u64,
}

impl MpegTsDemuxer {
    /// How many times a continuity counter skipped, each one a lost
    /// packet (or more) and a dropped unit.
    #[must_use]
    pub const fn discontinuities(&self) -> u64 {
        self.discontinuities
    }

    /// Feeds one TS packet and returns the units it completes. A unit
    /// with a declared length completes on its last byte; an unbounded
    /// one (video) when the next unit of its stream starts.
    pub fn push_packet(&mut self, packet: &[u8]) -> Vec<PesUnit> {
        let Ok(packet) = <&[u8; TS_PACKET_SIZE]>::try_from(packet) else {
            return Vec::new();
        };
        if packet[0] != TS_SYNC {
            return Vec::new();
        }
        let pid = u16::from_be_bytes([packet[1] & 0x1F, packet[2]]);
        let start = packet[1] & 0x40 != 0;
        let has_adaptation = packet[3] & 0x20 != 0;
        let has_payload = packet[3] & 0x10 != 0;
        let counter = packet[3] & 0x0F;
        let payload_at = if has_adaptation {
            5 + usize::from(packet[4])
        } else {
            4
        };
        let Some(payload) = packet
            .get(payload_at..)
            .filter(|p| has_payload && !p.is_empty())
        else {
            return Vec::new();
        };

        if pid == PAT_PID {
            if let Some(section) = section_of(payload, start, 0x00) {
                self.read_pat(section);
            }
            return Vec::new();
        }
        if Some(pid) == self.pmt_pid {
            if let Some(section) = section_of(payload, start, 0x02) {
                self.read_pmt(section);
            }
            return Vec::new();
        }

        let known = self.streams.get(&pid).copied();
        let assembler = self.assemblers.entry(pid).or_default();
        match assembler.last_counter.replace(counter) {
            // A repeated counter is a legal duplicate packet.
            Some(last) if last == counter => return Vec::new(),
            Some(last) if (last + 1) & 0x0F != counter => {
                assembler.abandon();
                self.discontinuities += 1;
            }
            _ => {}
        }

        let mut units = Vec::new();
        if start {
            units.extend(assembler.finish(pid, known));
            assembler.begin(payload);
        } else if assembler.in_pes {
            assembler.buf.put_slice(payload);
        }
        if assembler
            .expected_len
            .is_some_and(|len| assembler.buf.len() >= len)
        {
            units.extend(assembler.finish(pid, known));
        }
        units
    }

    /// Hands out the units still being assembled at the end of the
    /// stream.
    pub fn finish(&mut self) -> Vec<PesUnit> {
        let streams = &self.streams;
        self.assemblers
            .iter_mut()
            .filter_map(|(&pid, assembler)| assembler.finish(pid, streams.get(&pid).copied()))
            .collect()
    }

    fn read_pat(&mut self, section: &[u8]) {
        // Eight header bytes, then (program_number, PID) pairs; program
        // 0 names the network PID, not a program.
        self.pmt_pid = section
            .get(8..)
            .into_iter()
            .flat_map(|programs| programs.chunks_exact(4))
            .find(|entry| entry[0] != 0 || entry[1] != 0)
            .map(|entry| u16::from_be_bytes([entry[2] & 0x1F, entry[3]]));
    }

    fn read_pmt(&mut self, section: &[u8]) {
        let Some(info_len) = section
            .get(10..12)
            .map(|len| usize::from(u16::from_be_bytes([len[0] & 0x0F, len[1]])))
        else {
            return;
        };
        let mut entries = section.get(12 + info_len..).unwrap_or_default();
        self.streams.clear();
        while let [stream_type, pid_high, pid_low, len_high, len_low, rest @ ..] = entries {
            let pid = u16::from_be_bytes([pid_high & 0x1F, *pid_low]);
            let descriptors = usize::from(u16::from_be_bytes([len_high & 0x0F, *len_low]));
            self.streams
                .insert(pid, StreamKind::from_stream_type(*stream_type));
            entries = rest.get(descriptors..).unwrap_or_default();
        }
    }
}

/// The body of the PSI section starting in this packet, CRC excluded,
/// when it has the wanted table id.
fn section_of(payload: &[u8], start: bool, table_id: u8) -> Option<&[u8]> {
    if !start {
        return None;
    }
    let pointer = usize::from(*payload.first()?);
    let section = payload.get(1 + pointer..)?;
    if *section.first()? != table_id {
        return None;
    }
    let length = usize::from(u16::from_be_bytes([
        section.get(1)? & 0x0F,
        *section.get(2)?,
    ]));
    section.get(..(3 + length).checked_sub(4)?)
}

impl PesAssembler {
    fn abandon(&mut self) {
        self.buf.clear();
        self.in_pes = false;
        self.expected_len = None;
    }

    /// Starts a unit from the first packet of a PES packet.
    fn begin(&mut self, payload: &[u8]) {
        self.abandon();
        let [
            0x00,
            0x00,
            0x01,
            stream_id,
            len_high,
            len_low,
            _,
            flags,
            header_len,
            rest @ ..,
        ] = payload
        else {
            return;
        };
        let header_len = usize::from(*header_len);
        let Some(data) = rest.get(header_len..) else {
            return;
        };
        self.pts_90khz = rest
            .first_chunk::<5>()
            .filter(|_| flags & 0x80 != 0 && header_len >= 5)
            .map(|pts| decode_timestamp(*pts));
        self.stream_id = *stream_id;
        // The length counts the three bytes before the optional header
        // data, and that data, ahead of the payload.
        self.expected_len = usize::from(u16::from_be_bytes([*len_high, *len_low]))
            .checked_sub(3 + header_len)
            .filter(|_| *len_high != 0 || *len_low != 0);
        self.buf.put_slice(data);
        self.in_pes = true;
    }

    fn finish(&mut self, pid: u16, known: Option<StreamKind>) -> Option<PesUnit> {
        if !self.in_pes || self.buf.is_empty() {
            return None;
        }
        self.in_pes = false;
        self.expected_len = None;
        let payload = self.buf.split().freeze();
        let kind = known.unwrap_or_else(|| StreamKind::from_stream_id(self.stream_id));
        let (kind, payload) = match kind {
            StreamKind::Lpcm { .. } => lpcm_samples(&payload)?,
            StreamKind::H264 | StreamKind::AacAdts | StreamKind::Other(_) => (kind, payload),
        };
        Some(PesUnit {
            pid,
            kind,
            pts_90khz: self.pts_90khz.take(),
            payload,
        })
    }
}

/// Strips the LPCM private header and swaps the big-endian samples to
/// little-endian. `None` for anything but 16-bit stereo.
fn lpcm_samples(payload: &[u8]) -> Option<(StreamKind, Bytes)> {
    let (header, samples) = payload.split_first_chunk::<LPCM_HEADER_BYTES>()?;
    let format = header[3];
    let sample_rate = match (format >> 3) & 0x07 {
        1 => 44_100,
        2 => 48_000,
        _ => return None,
    };
    if format >> 6 != 0 || format & 0x07 != 1 {
        return None;
    }
    let swapped: Vec<u8> = samples
        .chunks_exact(2)
        .flat_map(|sample| [sample[1], sample[0]])
        .collect();
    Some((StreamKind::Lpcm { sample_rate }, Bytes::from(swapped)))
}
