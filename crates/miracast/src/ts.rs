//! MPEG2-TS single-program muxer and demuxer for Miracast.
//!
//! The layout Wi-Fi Display sources use, and the one sinks are tested
//! against:
//!
//! | PID | Carries |
//! |---|---|
//! | `0x0000` | PAT |
//! | `0x0100` | PMT |
//! | `0x1000` | PCR, in packets of its own |
//! | `0x1011` | H.264 Annex-B video (stream type `0x1B`) |
//! | `0x1100` | audio: ADTS AAC-LC (`0x0F`) or LPCM (`0x83`) |
//!
//! PAT, PMT and PCR must each recur at least every 100 ms. Every video
//! access unit starts with an access unit delimiter; key frames carry
//! SPS and PPS in-band.

mod demux;
mod mux;

pub use demux::{MpegTsDemuxer, PesUnit, StreamKind};
pub use mux::{AudioStreamKind, MpegTsMuxer};

/// MPEG2-TS packet length.
pub const TS_PACKET_SIZE: usize = 188;
/// Sync byte every TS packet starts with.
pub const TS_SYNC: u8 = 0x47;

pub const PAT_PID: u16 = 0x0000;
pub const PMT_PID: u16 = 0x0100;
pub const PCR_PID: u16 = 0x1000;
pub const VIDEO_PID: u16 = 0x1011;
pub const AUDIO_PID: u16 = 0x1100;

/// Stream type of H.264 in a PMT.
pub const STREAM_TYPE_H264: u8 = 0x1B;
/// Stream type of ADTS-framed AAC in a PMT.
pub const STREAM_TYPE_AAC_ADTS: u8 = 0x0F;
/// Stream type of the HDMV LPCM framing Wi-Fi Display borrows.
pub const STREAM_TYPE_LPCM: u8 = 0x83;

/// `program_number` of the single program.
pub const PROGRAM_NUMBER: u16 = 1;

/// Ticks of the 90 kHz PES clock per second.
pub const CLOCK_HZ: u64 = 90_000;

/// LPCM is carried as 48 kHz, 16-bit, stereo.
pub const LPCM_SAMPLE_RATE: u32 = 48_000;
pub const LPCM_CHANNELS: u8 = 2;
/// Bytes of one LPCM sample frame (two 16-bit channels).
const LPCM_FRAME_BYTES: usize = 4;
/// Sample frames in one LPCM PES packet: six 80-sample units, 10 ms.
const LPCM_FRAMES_PER_PES: usize = 480;
/// Private header in front of the samples of an LPCM PES packet.
const LPCM_HEADER_BYTES: usize = 4;

const STREAM_ID_VIDEO: u8 = 0xE0;
const STREAM_ID_AUDIO: u8 = 0xC0;
const STREAM_ID_PRIVATE_1: u8 = 0xBD;

/// MPEG-2 CRC32: polynomial 0x04C11DB7, initial value all ones, not
/// reflected.
fn crc32_mpeg2(data: &[u8]) -> u32 {
    data.iter().fold(0xFFFF_FFFF_u32, |crc, &byte| {
        (0..8).fold(crc ^ (u32::from(byte) << 24), |crc, _| {
            if crc & 0x8000_0000 == 0 {
                crc << 1
            } else {
                (crc << 1) ^ 0x04C1_1DB7
            }
        })
    })
}

/// The five-byte PES encoding of a 33-bit timestamp, marker bits
/// included. `prefix` is `0b0010` for a lone PTS.
fn encode_timestamp(prefix: u8, ticks: u64) -> [u8; 5] {
    let ticks = ticks & 0x1_FFFF_FFFF;
    // Each `as u8` keeps the low byte of a value already masked to fit.
    let byte = |value: u64| value.to_be_bytes()[7];
    [
        (prefix << 4) | (byte(ticks >> 29) & 0x0E) | 0x01,
        byte(ticks >> 22),
        (byte(ticks >> 14) & 0xFE) | 0x01,
        byte(ticks >> 7),
        (byte(ticks << 1) & 0xFE) | 0x01,
    ]
}

fn decode_timestamp(bytes: [u8; 5]) -> u64 {
    let [b0, b1, b2, b3, b4] = bytes.map(u64::from);
    (((b0 >> 1) & 0x07) << 30) | (b1 << 22) | ((b2 >> 1) << 15) | (b3 << 7) | (b4 >> 1)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn timestamps_round_trip_across_the_33_bit_range() {
        for ticks in [0, 1, 90_000, 0x1234_5678, 0x1_FFFF_FFFF] {
            assert_eq!(decode_timestamp(encode_timestamp(0b0010, ticks)), ticks);
        }
    }

    #[test]
    fn crc_matches_the_reference_check_value() {
        // CRC-32/MPEG-2 of "123456789".
        assert_eq!(crc32_mpeg2(b"123456789"), 0x0376_E6E7);
    }

    fn video_frame(len: usize, key: bool) -> Vec<u8> {
        let mut frame = vec![0, 0, 0, 1, if key { 0x65 } else { 0x41 }];
        frame.extend((0..len).map(|i| u8::try_from(i % 251).unwrap()));
        frame
    }

    fn packets(ts: &[u8]) -> impl Iterator<Item = &[u8]> {
        assert_eq!(ts.len() % TS_PACKET_SIZE, 0);
        ts.chunks_exact(TS_PACKET_SIZE)
    }

    fn pid_of(packet: &[u8]) -> u16 {
        u16::from_be_bytes([packet[1] & 0x1F, packet[2]])
    }

    fn demux(ts: &[u8]) -> (Vec<PesUnit>, MpegTsDemuxer) {
        let mut demuxer = MpegTsDemuxer::default();
        let mut units: Vec<PesUnit> = packets(ts)
            .flat_map(|packet| demuxer.push_packet(packet))
            .collect();
        units.extend(demuxer.finish());
        (units, demuxer)
    }

    #[test]
    fn first_unit_opens_with_pat_pmt_and_pcr() {
        let mut muxer = MpegTsMuxer::new(None);
        let ts = muxer.pack_video(&video_frame(40, true), CLOCK_HZ, true);
        let pids: Vec<u16> = packets(&ts).map(pid_of).collect();
        assert_eq!(pids, [PAT_PID, PMT_PID, PCR_PID, VIDEO_PID]);
        for packet in packets(&ts) {
            assert_eq!(packet[0], TS_SYNC);
        }
        // The PCR packet is adaptation-only and flags a PCR.
        let pcr = packets(&ts).nth(2).unwrap();
        assert_eq!(pcr[3] & 0x30, 0x20);
        assert_eq!(pcr[4], 183);
        assert_eq!(pcr[5], 0x10);
    }

    #[test]
    fn continuity_counters_advance_per_pid() {
        let mut muxer = MpegTsMuxer::new(Some(AudioStreamKind::AacAdts));
        let mut ts = Vec::new();
        for frame in 0..40u64 {
            let pts = CLOCK_HZ + frame * 3000;
            ts.extend_from_slice(&muxer.pack_video(&video_frame(700, frame == 0), pts, frame == 0));
            ts.extend_from_slice(&muxer.pack_aac(&[0xFF, 0xF1, 0, 0, 0, 0, 0, 1, 2, 3], pts));
        }
        let mut next = std::collections::HashMap::<u16, u8>::new();
        let mut psi = 0;
        for packet in packets(&ts) {
            let pid = pid_of(packet);
            if pid == PCR_PID {
                continue;
            }
            if pid == PAT_PID {
                psi += 1;
            }
            let counter = packet[3] & 0x0F;
            if let Some(expected) = next.insert(pid, (counter + 1) & 0x0F) {
                assert_eq!(counter, expected, "pid {pid:#x}");
            }
        }
        // 1.3 s of stream: the tables recur well within 100 ms.
        assert!(psi >= 13, "only {psi} PATs");
    }

    #[test]
    fn pcr_and_tables_recur_within_100_ms_at_low_frame_rates() {
        let mut muxer = MpegTsMuxer::new(Some(AudioStreamKind::Lpcm));
        let mut ts = Vec::new();
        // Audio every 10 ms, no video at all for two seconds.
        for chunk in 0..200u64 {
            ts.extend_from_slice(&muxer.pack_lpcm(&[0; 1920], CLOCK_HZ + chunk * 900));
        }
        let count = |wanted| {
            packets(&ts)
                .filter(|packet| pid_of(packet) == wanted)
                .count()
        };
        assert!(count(PCR_PID) >= 20);
        assert!(count(PMT_PID) >= 20);
    }

    #[test]
    fn video_round_trips_with_a_delimiter_in_front() {
        let mut muxer = MpegTsMuxer::new(None);
        let frame = video_frame(5000, true);
        let ts = muxer.pack_video(&frame, 123_456, true);
        let (units, demuxer) = demux(&ts);
        assert_eq!(units.len(), 1);
        assert_eq!(units[0].kind, StreamKind::H264);
        assert_eq!(units[0].pts_90khz, Some(123_456));
        assert_eq!(&units[0].payload[..6], [0, 0, 0, 1, 0x09, 0xF0]);
        assert_eq!(&units[0].payload[6..], frame);
        assert_eq!(demuxer.discontinuities(), 0);
    }

    #[test]
    fn an_existing_delimiter_is_not_doubled() {
        let mut muxer = MpegTsMuxer::new(None);
        let mut frame = vec![0, 0, 1, 0x09, 0x10];
        frame.extend_from_slice(&video_frame(10, false));
        let ts = muxer.pack_video(&frame, CLOCK_HZ, false);
        let (units, _) = demux(&ts);
        assert_eq!(units[0].payload, frame);
    }

    #[test]
    fn aac_round_trips_and_is_delivered_without_waiting_for_the_next_unit() {
        let mut muxer = MpegTsMuxer::new(Some(AudioStreamKind::AacAdts));
        let adts: Vec<u8> = (0..300u16)
            .map(|i| u8::try_from(i % 256).unwrap())
            .collect();
        let ts = muxer.pack_aac(&adts, 200_000);
        let mut demuxer = MpegTsDemuxer::default();
        let units: Vec<PesUnit> = packets(&ts)
            .flat_map(|packet| demuxer.push_packet(packet))
            .collect();
        assert_eq!(units.len(), 1);
        assert_eq!(units[0].kind, StreamKind::AacAdts);
        assert_eq!(units[0].pts_90khz, Some(200_000));
        assert_eq!(units[0].payload, adts);
    }

    #[test]
    fn lpcm_is_reframed_to_10_ms_and_returned_little_endian() {
        let mut muxer = MpegTsMuxer::new(Some(AudioStreamKind::Lpcm));
        // 25 ms of a ramp, in two uneven chunks.
        let samples: Vec<u8> = (0..2400u16).flat_map(u16::to_le_bytes).collect();
        let mut ts = Vec::new();
        ts.extend_from_slice(&muxer.pack_lpcm(&samples[..1000], CLOCK_HZ));
        // 250 sample frames in: 250 / 48000 s = 468.75 ticks.
        ts.extend_from_slice(&muxer.pack_lpcm(&samples[1000..], CLOCK_HZ + 469));
        let (units, _) = demux(&ts);
        assert_eq!(units.len(), 2);
        assert_eq!(
            units[0].kind,
            StreamKind::Lpcm {
                sample_rate: 48_000
            }
        );
        assert_eq!(units[0].pts_90khz, Some(CLOCK_HZ));
        assert_eq!(units[1].pts_90khz, Some(CLOCK_HZ + 900));
        assert_eq!(units[0].payload, samples[..1920]);
        assert_eq!(units[1].payload, samples[1920..3840]);
    }

    #[test]
    fn a_lost_packet_drops_the_unit_and_is_counted() {
        let mut muxer = MpegTsMuxer::new(None);
        let mut ts = muxer
            .pack_video(&video_frame(2000, true), CLOCK_HZ, true)
            .to_vec();
        ts.extend_from_slice(&muxer.pack_video(&video_frame(100, false), CLOCK_HZ + 3000, false));
        // Remove the second video packet of the first frame.
        let victim = packets(&ts)
            .enumerate()
            .filter(|(_, packet)| pid_of(packet) == VIDEO_PID)
            .nth(1)
            .map(|(index, _)| index)
            .unwrap();
        ts.drain(victim * TS_PACKET_SIZE..(victim + 1) * TS_PACKET_SIZE);
        let (units, demuxer) = demux(&ts);
        assert_eq!(units.len(), 1);
        assert_eq!(units[0].pts_90khz, Some(CLOCK_HZ + 3000));
        assert_eq!(demuxer.discontinuities(), 1);
    }

    #[test]
    fn streams_are_classified_without_a_pmt() {
        let mut muxer = MpegTsMuxer::new(Some(AudioStreamKind::Lpcm));
        let mut ts = muxer
            .pack_video(&video_frame(10, true), CLOCK_HZ, true)
            .to_vec();
        ts.extend_from_slice(&muxer.pack_lpcm(&[0; 1920], CLOCK_HZ));
        let without_tables: Vec<u8> = packets(&ts)
            .filter(|packet| !matches!(pid_of(packet), PAT_PID | PMT_PID))
            .flatten()
            .copied()
            .collect();
        let (units, _) = demux(&without_tables);
        let kinds: Vec<StreamKind> = units.iter().map(|unit| unit.kind).collect();
        assert!(kinds.contains(&StreamKind::H264));
        assert!(kinds.contains(&StreamKind::Lpcm {
            sample_rate: 48_000
        }));
    }
}
