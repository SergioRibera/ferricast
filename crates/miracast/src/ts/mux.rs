//! Access units in, transport stream packets out.

use bytes::{BufMut, Bytes, BytesMut};

use super::{
    AUDIO_PID, CLOCK_HZ, LPCM_FRAME_BYTES, LPCM_FRAMES_PER_PES, LPCM_HEADER_BYTES, PAT_PID,
    PCR_PID, PMT_PID, PROGRAM_NUMBER, STREAM_ID_AUDIO, STREAM_ID_PRIVATE_1, STREAM_ID_VIDEO,
    STREAM_TYPE_AAC_ADTS, STREAM_TYPE_H264, STREAM_TYPE_LPCM, TS_PACKET_SIZE, TS_SYNC, VIDEO_PID,
    crc32_mpeg2, encode_timestamp,
};

/// PAT and PMT go out this often; the limit is 100 ms.
const PSI_INTERVAL: u64 = CLOCK_HZ * 80 / 1000;
/// The PCR goes out this often; the limit is 100 ms.
const PCR_INTERVAL: u64 = CLOCK_HZ * 40 / 1000;
/// How far the program clock runs behind the newest timestamp. Audio
/// and video units reach the muxer out of order by up to an encoder's
/// delay; the margin keeps every PTS ahead of the clock regardless.
const PCR_LAG: u64 = CLOCK_HZ * 100 / 1000;

const LPCM_PES_BYTES: usize = LPCM_FRAMES_PER_PES * LPCM_FRAME_BYTES;
/// Ticks one LPCM PES packet spans: 480 frames at 48 kHz.
const LPCM_PES_TICKS: u64 = 900;
/// A capture timestamp further than this from where the sample count
/// says the stream is means samples were lost; the framing restarts.
const LPCM_RESYNC_TICKS: u64 = CLOCK_HZ * 50 / 1000;

const ACCESS_UNIT_DELIMITER: [u8; 6] = [0, 0, 0, 1, 0x09, 0xF0];

/// How the audio elementary stream is carried.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum AudioStreamKind {
    /// ADTS-framed AAC-LC.
    AacAdts,
    /// 48 kHz 16-bit stereo LPCM.
    Lpcm,
}

/// A four-bit counter that every payload-carrying packet of a PID
/// advances.
#[derive(Debug, Default)]
struct Continuity(u8);

impl Continuity {
    fn next(&mut self) -> u8 {
        let current = self.0;
        self.0 = (current + 1) & 0x0F;
        current
    }
}

/// Collects captured PCM into the fixed 10 ms units LPCM is sent in.
#[derive(Debug, Default)]
struct LpcmFramer {
    /// Little-endian sample bytes not yet sent.
    pending: Vec<u8>,
    /// Timestamp of the first pending sample.
    pts: u64,
}

impl LpcmFramer {
    fn push(&mut self, s16le: &[u8], pts: u64) {
        let frames = u64::try_from(self.pending.len() / LPCM_FRAME_BYTES).unwrap_or(u64::MAX);
        let expected = self.pts + frames * CLOCK_HZ / u64::from(super::LPCM_SAMPLE_RATE);
        if self.pending.is_empty() || expected.abs_diff(pts) > LPCM_RESYNC_TICKS {
            self.pending.clear();
            self.pts = pts;
        }
        self.pending.extend_from_slice(s16le);
    }

    /// The next full unit as big-endian samples, with its timestamp.
    fn pop(&mut self) -> Option<(u64, Vec<u8>)> {
        if self.pending.len() < LPCM_PES_BYTES {
            return None;
        }
        let unit = self
            .pending
            .drain(..LPCM_PES_BYTES)
            .collect::<Vec<u8>>()
            .chunks_exact(2)
            .flat_map(|sample| [sample[1], sample[0]])
            .collect();
        let pts = self.pts;
        self.pts += LPCM_PES_TICKS;
        Some((pts, unit))
    }
}

/// Single-program muxer: one H.264 stream and at most one audio stream.
///
/// Timestamps are 90 kHz ticks counted from an origin the caller picks.
/// The origin should leave the first timestamp at a second or more, so
/// the program clock, which trails the timestamps, starts above zero.
#[derive(Debug)]
pub struct MpegTsMuxer {
    pat: Vec<u8>,
    pmt: Vec<u8>,
    pat_counter: Continuity,
    pmt_counter: Continuity,
    video_counter: Continuity,
    audio_counter: Continuity,
    /// Program clock: only ever moves forward.
    clock: u64,
    last_psi: Option<u64>,
    last_pcr: Option<u64>,
    lpcm: LpcmFramer,
    out: BytesMut,
}

impl MpegTsMuxer {
    #[must_use]
    pub fn new(audio: Option<AudioStreamKind>) -> Self {
        Self {
            pat: pat_section(),
            pmt: pmt_section(audio),
            pat_counter: Continuity::default(),
            pmt_counter: Continuity::default(),
            video_counter: Continuity::default(),
            audio_counter: Continuity::default(),
            clock: 0,
            last_psi: None,
            last_pcr: None,
            lpcm: LpcmFramer::default(),
            out: BytesMut::new(),
        }
    }

    /// Packs one H.264 access unit given as an Annex-B byte stream. A
    /// key frame must carry its SPS and PPS. Returns whole TS packets.
    pub fn pack_video(&mut self, annex_b: &[u8], pts_90khz: u64, is_keyframe: bool) -> Bytes {
        // A decoder joining at this key frame needs the tables first.
        self.write_clock_and_tables(pts_90khz, is_keyframe);
        let delimiter: &[u8] = if starts_with_delimiter(annex_b) {
            &[]
        } else {
            &ACCESS_UNIT_DELIMITER
        };
        // Length 0: a video PES packet may exceed the 16-bit field.
        let header = pes_header(STREAM_ID_VIDEO, 0, pts_90khz);
        write_pes(
            &mut self.out,
            VIDEO_PID,
            &mut self.video_counter,
            &[&header, delimiter, annex_b],
        );
        self.out.split().freeze()
    }

    /// Packs one ADTS-framed AAC frame.
    pub fn pack_aac(&mut self, adts: &[u8], pts_90khz: u64) -> Bytes {
        self.write_clock_and_tables(pts_90khz, false);
        let header = pes_header(STREAM_ID_AUDIO, adts.len(), pts_90khz);
        write_pes(
            &mut self.out,
            AUDIO_PID,
            &mut self.audio_counter,
            &[&header, adts],
        );
        self.out.split().freeze()
    }

    /// Takes interleaved little-endian 16-bit stereo samples at 48 kHz,
    /// in chunks of any size, and packs every 10 ms unit they complete.
    /// `pts_90khz` is the time of the first sample of the chunk.
    pub fn pack_lpcm(&mut self, s16le: &[u8], pts_90khz: u64) -> Bytes {
        self.lpcm.push(s16le, pts_90khz);
        while let Some((pts, samples)) = self.lpcm.pop() {
            self.write_clock_and_tables(pts, false);
            let header = pes_header(STREAM_ID_PRIVATE_1, LPCM_HEADER_BYTES + samples.len(), pts);
            write_pes(
                &mut self.out,
                AUDIO_PID,
                &mut self.audio_counter,
                &[&header, &LPCM_PRIVATE_HEADER, &samples],
            );
        }
        self.out.split().freeze()
    }

    /// Advances the program clock to just behind `pts` and writes the
    /// PAT, PMT and PCR packets that are due.
    fn write_clock_and_tables(&mut self, pts: u64, force_tables: bool) {
        self.clock = self.clock.max(pts.saturating_sub(PCR_LAG));
        let due = |last: Option<u64>, interval| last.is_none_or(|at| self.clock - at >= interval);
        if force_tables || due(self.last_psi, PSI_INTERVAL) {
            write_section(&mut self.out, PAT_PID, self.pat_counter.next(), &self.pat);
            write_section(&mut self.out, PMT_PID, self.pmt_counter.next(), &self.pmt);
            self.last_psi = Some(self.clock);
        }
        if due(self.last_pcr, PCR_INTERVAL) {
            write_pcr(&mut self.out, self.clock);
            self.last_pcr = Some(self.clock);
        }
    }
}

/// `sub_stream_id` 0xA0, six 80-sample units, no emphasis, then 16-bit
/// quantization (bits 7:6 = 0), 48 kHz (bits 5:3 = 2), stereo (bits
/// 2:0 = 1).
const LPCM_PRIVATE_HEADER: [u8; LPCM_HEADER_BYTES] = [0xA0, 6, 0x00, (2 << 3) | 1];

fn starts_with_delimiter(annex_b: &[u8]) -> bool {
    let zeros = annex_b.iter().take_while(|&&byte| byte == 0).count();
    zeros >= 2
        && annex_b.get(zeros) == Some(&1)
        && annex_b.get(zeros + 1).is_some_and(|nal| nal & 0x1F == 9)
}

/// PES header with a PTS. `payload_len` of 0 leaves the length open.
fn pes_header(stream_id: u8, payload_len: usize, pts: u64) -> [u8; 14] {
    // Flags, header length and PTS follow the length field.
    let length = u16::try_from(payload_len + 8)
        .ok()
        .filter(|_| payload_len > 0)
        .unwrap_or(0)
        .to_be_bytes();
    let pts = encode_timestamp(0b0010, pts);
    [
        0x00, 0x00, 0x01, stream_id, length[0], length[1],
        // Marker bits `10`, data_alignment_indicator.
        0x84, // PTS only.
        0x80, 5, pts[0], pts[1], pts[2], pts[3], pts[4],
    ]
}

fn write_ts_header(out: &mut BytesMut, pid: u16, start: bool, flags_and_counter: u8) {
    let [high, low] = pid.to_be_bytes();
    out.put_u8(TS_SYNC);
    out.put_u8((if start { 0x40 } else { 0x00 }) | (high & 0x1F));
    out.put_u8(low);
    out.put_u8(flags_and_counter);
}

/// Splits one PES packet, given in parts, over TS packets. The last
/// packet is padded with adaptation field stuffing.
fn write_pes(out: &mut BytesMut, pid: u16, counter: &mut Continuity, parts: &[&[u8]]) {
    const PAYLOAD: usize = TS_PACKET_SIZE - 4;
    let mut remaining: usize = parts.iter().map(|part| part.len()).sum();
    let mut bytes = parts.iter().flat_map(|part| part.iter().copied());
    let mut start = true;
    while remaining > 0 {
        let take = remaining.min(PAYLOAD);
        if take == PAYLOAD {
            write_ts_header(out, pid, start, 0x10 | counter.next());
        } else {
            write_ts_header(out, pid, start, 0x30 | counter.next());
            // The length byte itself is one of the bytes to fill.
            let field_len = PAYLOAD - take - 1;
            out.put_u8(u8::try_from(field_len).unwrap_or(u8::MAX));
            if field_len > 0 {
                out.put_u8(0x00);
                out.put_bytes(0xFF, field_len - 1);
            }
        }
        out.extend(bytes.by_ref().take(take));
        remaining -= take;
        start = false;
    }
}

/// One PSI section in a packet of its own.
fn write_section(out: &mut BytesMut, pid: u16, counter: u8, section: &[u8]) {
    write_ts_header(out, pid, true, 0x10 | counter);
    // pointer_field: the section starts right away.
    out.put_u8(0);
    out.put_slice(section);
    out.put_bytes(0xFF, TS_PACKET_SIZE - 5 - section.len());
}

/// An adaptation-only packet carrying the program clock. Without a
/// payload its continuity counter stays put.
fn write_pcr(out: &mut BytesMut, clock: u64) {
    write_ts_header(out, PCR_PID, false, 0x20);
    out.put_u8(183);
    out.put_u8(0x10);
    // 33-bit base, six reserved bits, nine-bit extension (zero).
    let field = ((clock & 0x1_FFFF_FFFF) << 15) | (0x3F << 9);
    out.put_slice(&field.to_be_bytes()[2..]);
    out.put_bytes(0xFF, TS_PACKET_SIZE - 12);
}

/// Fills in `section_length` and appends the CRC of a section whose
/// first three bytes are the table id and a length placeholder.
fn seal_section(mut section: Vec<u8>) -> Vec<u8> {
    // Counts everything after the length field, CRC included.
    let length = u16::try_from(section.len() - 3 + 4)
        .unwrap_or(0)
        .to_be_bytes();
    section[1] = 0xB0 | (length[0] & 0x0F);
    section[2] = length[1];
    let crc = crc32_mpeg2(&section);
    section.extend_from_slice(&crc.to_be_bytes());
    section
}

fn pat_section() -> Vec<u8> {
    let mut section = vec![0x00, 0, 0];
    section.extend_from_slice(&1u16.to_be_bytes()); // transport_stream_id
    section.extend_from_slice(&[0xC1, 0x00, 0x00]); // version 0, current, section 0 of 0
    section.extend_from_slice(&PROGRAM_NUMBER.to_be_bytes());
    section.extend_from_slice(&(0xE000 | PMT_PID).to_be_bytes());
    seal_section(section)
}

fn pmt_section(audio: Option<AudioStreamKind>) -> Vec<u8> {
    let mut section = vec![0x02, 0, 0];
    section.extend_from_slice(&PROGRAM_NUMBER.to_be_bytes());
    section.extend_from_slice(&[0xC1, 0x00, 0x00]);
    section.extend_from_slice(&(0xE000 | PCR_PID).to_be_bytes());
    section.extend_from_slice(&0xF000u16.to_be_bytes()); // no program descriptors

    let mut stream = |stream_type: u8, pid: u16, descriptors: &[u8]| {
        section.push(stream_type);
        section.extend_from_slice(&(0xE000 | pid).to_be_bytes());
        let length = u16::try_from(descriptors.len()).unwrap_or(0);
        section.extend_from_slice(&(0xF000 | length).to_be_bytes());
        section.extend_from_slice(descriptors);
    };
    // AVC timing and HRD descriptor: no HRD management, no timing
    // info, variable frame rate.
    stream(STREAM_TYPE_H264, VIDEO_PID, &[42, 2, 0x7E, 0x1F]);
    match audio {
        Some(AudioStreamKind::AacAdts) => stream(STREAM_TYPE_AAC_ADTS, AUDIO_PID, &[]),
        // LPCM audio stream descriptor: 48 kHz (2 << 5), 16 bit, no
        // emphasis; stereo (1 << 5).
        Some(AudioStreamKind::Lpcm) => stream(
            STREAM_TYPE_LPCM,
            AUDIO_PID,
            &[0x83, 2, (2 << 5) | (3 << 1), (1 << 5) | 0x0F],
        ),
        None => {}
    }
    seal_section(section)
}
