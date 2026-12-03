//! RTCP reports for the MPEG2-TS/RTP stream (RFC 3550).
//!
//! RTCP is optional in Wi-Fi Display: a stream has it only when the
//! sink names a second port in its `SETUP`. The source then sends
//! sender reports, which tie RTP time to wall-clock time, and the sink
//! answers with receiver reports on what arrived. Every report leaves
//! as a compound packet with the `CNAME` RFC 3550 asks for.

use std::time::{Duration, Instant, SystemTime, UNIX_EPOCH};

use bytes::{BufMut, Bytes, BytesMut};

use crate::rtp::RTP_TIMESTAMP_HZ;

/// Time between two reports of one end. RFC 3550 scales it with the
/// session bandwidth and never goes below five seconds.
pub const REPORT_INTERVAL: Duration = Duration::from_secs(5);

/// V=2, no padding, in the first byte of every packet.
const VERSION: u8 = 0b1000_0000;
const SENDER_REPORT: u8 = 200;
const RECEIVER_REPORT: u8 = 201;
const SOURCE_DESCRIPTION: u8 = 202;
/// The `CNAME` item of a source description.
const CNAME: u8 = 1;
const HEADER_SIZE: usize = 4;
/// NTP time, RTP time, packet and octet counts of a sender report.
const SENDER_INFO_SIZE: usize = 20;
const RECEPTION_REPORT_SIZE: usize = 24;
/// The count field of a packet header is five bits wide.
const MAX_RECEPTION_REPORTS: usize = 31;
/// Seconds from the NTP epoch (1900) to the Unix one.
const NTP_UNIX_OFFSET: u64 = 2_208_988_800;
/// The cumulative loss of a reception report is a 24-bit signed field.
const MAX_LOST: u32 = 0x7F_FFFF;

/// A 64-bit NTP timestamp: seconds since 1900 and a binary fraction.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct NtpTime(u64);

impl NtpTime {
    /// The middle 32 bits, which is how a receiver names the sender
    /// report it last saw.
    #[must_use]
    pub const fn middle(self) -> u32 {
        let bytes = self.0.to_be_bytes();
        u32::from_be_bytes([bytes[2], bytes[3], bytes[4], bytes[5]])
    }
}

impl From<SystemTime> for NtpTime {
    fn from(time: SystemTime) -> Self {
        let since_unix = time.duration_since(UNIX_EPOCH).unwrap_or_default();
        let seconds = (since_unix.as_secs() + NTP_UNIX_OFFSET) & 0xFFFF_FFFF;
        let fraction = (u64::from(since_unix.subsec_nanos()) << 32) / 1_000_000_000;
        Self(seconds << 32 | fraction)
    }
}

/// What a sender says about its own stream.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct SenderReport {
    pub ssrc: u32,
    /// Wall-clock time of the report.
    pub ntp: NtpTime,
    /// The same instant on the stream's RTP clock.
    pub rtp_time: u32,
    pub packets: u32,
    pub octets: u32,
}

/// What a receiver says about one stream it receives.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct ReceptionReport {
    /// SSRC of the stream reported on.
    pub source: u32,
    /// Share of the packets lost since the previous report, in 256ths.
    pub fraction_lost: u8,
    pub lost: u32,
    /// Highest sequence number received, extended with the number of
    /// times the 16-bit counter wrapped.
    pub highest_sequence: u32,
    /// Interarrival jitter in RTP clock units.
    pub jitter: u32,
    /// [`NtpTime::middle`] of the last sender report received, 0 for
    /// none.
    pub last_sender_report: u32,
    /// Time since that sender report arrived, in 65536ths of a second.
    pub delay_since_sender_report: u32,
}

impl ReceptionReport {
    fn encode(&self, out: &mut BytesMut) {
        out.put_u32(self.source);
        out.put_u8(self.fraction_lost);
        out.put_slice(&self.lost.min(MAX_LOST).to_be_bytes()[1..]);
        out.put_u32(self.highest_sequence);
        out.put_u32(self.jitter);
        out.put_u32(self.last_sender_report);
        out.put_u32(self.delay_since_sender_report);
    }

    fn parse(block: &[u8]) -> Option<Self> {
        let word = |at: usize| {
            block
                .get(at..at + 4)
                .and_then(|bytes| <[u8; 4]>::try_from(bytes).ok())
                .map(u32::from_be_bytes)
        };
        let loss = word(4)?;
        Some(Self {
            source: word(0)?,
            fraction_lost: loss.to_be_bytes()[0],
            // A negative count (duplicates outnumbering losses) reads
            // as no loss.
            lost: if loss & 0x80_0000 == 0 {
                loss & MAX_LOST
            } else {
                0
            },
            highest_sequence: word(8)?,
            jitter: word(12)?,
            last_sender_report: word(16)?,
            delay_since_sender_report: word(20)?,
        })
    }
}

/// One report, with the reception reports it carries.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Report {
    Sender {
        report: SenderReport,
        reception: Vec<ReceptionReport>,
    },
    Receiver {
        ssrc: u32,
        reception: Vec<ReceptionReport>,
    },
}

impl Report {
    const fn ssrc(&self) -> u32 {
        match self {
            Self::Sender { report, .. } => report.ssrc,
            Self::Receiver { ssrc, .. } => *ssrc,
        }
    }

    /// The compound packet that carries this report: the report, then
    /// a source description naming its sender `cname`.
    #[must_use]
    pub fn encode(&self, cname: &str) -> Bytes {
        let (kind, reception) = match self {
            Self::Sender { reception, .. } => (SENDER_REPORT, reception),
            Self::Receiver { reception, .. } => (RECEIVER_REPORT, reception),
        };
        let reception = &reception[..reception.len().min(MAX_RECEPTION_REPORTS)];
        let mut body = BytesMut::new();
        body.put_u32(self.ssrc());
        if let Self::Sender { report, .. } = self {
            body.put_u64(report.ntp.0);
            body.put_u32(report.rtp_time);
            body.put_u32(report.packets);
            body.put_u32(report.octets);
        }
        for block in reception {
            block.encode(&mut body);
        }

        // An item holds at most 255 bytes of text.
        let cname = &cname.as_bytes()[..cname.len().min(usize::from(u8::MAX))];
        let mut description = BytesMut::new();
        description.put_u32(self.ssrc());
        description.put_u8(CNAME);
        description.put_u8(u8::try_from(cname.len()).unwrap_or(u8::MAX));
        description.put_slice(cname);
        // The item list ends with a zero byte, and the chunk on a
        // 32-bit boundary.
        description.put_u8(0);
        while !description.len().is_multiple_of(4) {
            description.put_u8(0);
        }

        let mut out = BytesMut::with_capacity(2 * HEADER_SIZE + body.len() + description.len());
        put_packet(&mut out, kind, reception.len(), &body);
        put_packet(&mut out, SOURCE_DESCRIPTION, 1, &description);
        out.freeze()
    }

    /// The reports in a compound packet. Packets of other kinds are
    /// skipped, and reading stops at the first malformed one.
    #[must_use]
    pub fn parse_compound(mut bytes: &[u8]) -> Vec<Self> {
        let mut reports = Vec::new();
        while let Some(header) = bytes.get(..HEADER_SIZE) {
            if header[0] & 0b1100_0000 != VERSION {
                break;
            }
            let count = usize::from(header[0] & 0b0001_1111);
            let size = HEADER_SIZE + usize::from(u16::from_be_bytes([header[2], header[3]])) * 4;
            let Some(packet) = bytes.get(HEADER_SIZE..size) else {
                break;
            };
            let parsed = match header[1] {
                SENDER_REPORT => Self::parse_sender(packet, count),
                RECEIVER_REPORT => Self::parse_receiver(packet, count),
                _ => None,
            };
            reports.extend(parsed);
            bytes = &bytes[size..];
        }
        reports
    }

    fn parse_sender(packet: &[u8], count: usize) -> Option<Self> {
        let info: [u8; 4 + SENDER_INFO_SIZE] =
            packet.get(..4 + SENDER_INFO_SIZE)?.try_into().ok()?;
        let word =
            |at: usize| u32::from_be_bytes([info[at], info[at + 1], info[at + 2], info[at + 3]]);
        Some(Self::Sender {
            report: SenderReport {
                ssrc: word(0),
                ntp: NtpTime(u64::from(word(4)) << 32 | u64::from(word(8))),
                rtp_time: word(12),
                packets: word(16),
                octets: word(20),
            },
            reception: parse_reception(&packet[4 + SENDER_INFO_SIZE..], count)?,
        })
    }

    fn parse_receiver(packet: &[u8], count: usize) -> Option<Self> {
        let ssrc: [u8; 4] = packet.get(..4)?.try_into().ok()?;
        Some(Self::Receiver {
            ssrc: u32::from_be_bytes(ssrc),
            reception: parse_reception(&packet[4..], count)?,
        })
    }
}

fn put_packet(out: &mut BytesMut, kind: u8, count: usize, body: &[u8]) {
    out.put_u8(VERSION | u8::try_from(count).unwrap_or(0));
    out.put_u8(kind);
    // The length counts 32-bit words past the first.
    out.put_u16(u16::try_from(body.len() / 4).unwrap_or(u16::MAX));
    out.put_slice(body);
}

fn parse_reception(blocks: &[u8], count: usize) -> Option<Vec<ReceptionReport>> {
    if blocks.len() < count * RECEPTION_REPORT_SIZE {
        return None;
    }
    blocks
        .chunks_exact(RECEPTION_REPORT_SIZE)
        .take(count)
        .map(ReceptionReport::parse)
        .collect()
}

/// What a receiver has seen of one stream, kept as RFC 3550 appendix A
/// describes, to fill its reception reports.
#[derive(Debug)]
pub struct Reception {
    /// Arrival times are measured from here.
    started: Instant,
    stream: Option<Stream>,
    /// [`NtpTime::middle`] of the last sender report, and its arrival.
    last_sender_report: Option<(u32, Instant)>,
}

#[derive(Debug)]
struct Stream {
    ssrc: u32,
    first_sequence: u32,
    /// Highest sequence number seen, extended past 16 bits.
    highest_sequence: u32,
    received: u32,
    /// Counters at the previous report.
    expected_before: u32,
    received_before: u32,
    /// Arrival time minus RTP time of the last packet.
    transit: u32,
    /// Jitter estimate, scaled by 16 as the RFC keeps it.
    jitter: u32,
}

impl Stream {
    const fn expected(&self) -> u32 {
        self.highest_sequence - self.first_sequence + 1
    }
}

impl Default for Reception {
    fn default() -> Self {
        Self {
            started: Instant::now(),
            stream: None,
            last_sender_report: None,
        }
    }
}

impl Reception {
    /// `arrival` on the stream's 90 kHz clock.
    fn clock(&self, arrival: Instant) -> u32 {
        let ticks = arrival.saturating_duration_since(self.started).as_micros()
            * u128::from(RTP_TIMESTAMP_HZ)
            / 1_000_000;
        u32::try_from(ticks & 0xFFFF_FFFF).unwrap_or(0)
    }

    /// Notes one RTP packet.
    pub fn record(&mut self, ssrc: u32, sequence: u16, rtp_time: u32, arrival: Instant) {
        let transit = self.clock(arrival).wrapping_sub(rtp_time);
        match &mut self.stream {
            Some(stream) if stream.ssrc == ssrc => {
                // Sequence numbers wrap: one up to half the range
                // ahead is newer, anything else arrived late.
                let highest = u16::try_from(stream.highest_sequence & 0xFFFF).unwrap_or(0);
                let ahead = sequence.wrapping_sub(highest);
                if ahead < 0x8000 {
                    stream.highest_sequence =
                        stream.highest_sequence.wrapping_add(u32::from(ahead));
                }
                stream.received = stream.received.wrapping_add(1);
                let difference = transit.wrapping_sub(stream.transit);
                let difference = difference.min(difference.wrapping_neg());
                stream.transit = transit;
                stream.jitter = stream
                    .jitter
                    .saturating_add(difference)
                    .saturating_sub((stream.jitter + 8) >> 4);
            }
            // The first packet, or a source that restarted its stream.
            _ => {
                self.stream = Some(Stream {
                    ssrc,
                    first_sequence: u32::from(sequence),
                    highest_sequence: u32::from(sequence),
                    received: 1,
                    expected_before: 0,
                    received_before: 0,
                    transit,
                    jitter: 0,
                });
            }
        }
    }

    /// Notes a sender report, which the next reception report echoes.
    pub fn sender_reported(&mut self, report: &SenderReport, arrival: Instant) {
        self.last_sender_report = Some((report.ntp.middle(), arrival));
    }

    /// The report on the stream so far, `None` before its first
    /// packet. The loss fraction covers the time since the previous
    /// call.
    pub fn report(&mut self, now: Instant) -> Option<ReceptionReport> {
        let stream = self.stream.as_mut()?;
        let expected = stream.expected();
        let expected_since = expected.saturating_sub(stream.expected_before);
        let received_since = stream.received.saturating_sub(stream.received_before);
        let lost_since = expected_since.saturating_sub(received_since);
        stream.expected_before = expected;
        stream.received_before = stream.received;
        let fraction_lost = if expected_since == 0 {
            0
        } else {
            u8::try_from((u64::from(lost_since) << 8) / u64::from(expected_since))
                .unwrap_or(u8::MAX)
        };
        let (last_sender_report, delay_since_sender_report) = match self.last_sender_report {
            Some((middle, arrival)) => {
                let delay = now.saturating_duration_since(arrival).as_micros() * 65_536 / 1_000_000;
                (middle, u32::try_from(delay).unwrap_or(u32::MAX))
            }
            None => (0, 0),
        };
        Some(ReceptionReport {
            source: stream.ssrc,
            fraction_lost,
            lost: expected.saturating_sub(stream.received).min(MAX_LOST),
            highest_sequence: stream.highest_sequence,
            jitter: stream.jitter >> 4,
            last_sender_report,
            delay_since_sender_report,
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn sender_report() -> SenderReport {
        SenderReport {
            ssrc: 0x1122_3344,
            ntp: NtpTime(0xE5F0_0000_8000_0000),
            rtp_time: 900_000,
            packets: 1234,
            octets: 1_623_944,
        }
    }

    #[test]
    fn sender_report_has_the_rfc_layout() {
        let bytes = Report::Sender {
            report: sender_report(),
            reception: Vec::new(),
        }
        .encode("ferricast");
        // V=2, no report blocks, SR, six words after the first.
        assert_eq!(&bytes[..4], [0x80, 200, 0, 6]);
        assert_eq!(&bytes[4..8], [0x11, 0x22, 0x33, 0x44]);
        assert_eq!(&bytes[8..16], [0xE5, 0xF0, 0, 0, 0x80, 0, 0, 0]);
        assert_eq!(&bytes[16..20], 900_000u32.to_be_bytes());
        assert_eq!(&bytes[20..24], 1234u32.to_be_bytes());
        assert_eq!(&bytes[24..28], 1_623_944u32.to_be_bytes());
        // SDES with one chunk: SSRC, CNAME item, terminator, padding.
        assert_eq!(&bytes[28..32], [0x81, 202, 0, 4]);
        assert_eq!(&bytes[32..36], [0x11, 0x22, 0x33, 0x44]);
        assert_eq!(&bytes[36..38], [1, 9]);
        assert_eq!(&bytes[38..47], b"ferricast");
        assert_eq!(&bytes[47..], [0]);
        assert!(bytes.len().is_multiple_of(4));
    }

    #[test]
    fn reports_survive_the_wire() {
        let block = ReceptionReport {
            source: 0x1122_3344,
            fraction_lost: 64,
            lost: 77,
            highest_sequence: 0x0001_0005,
            jitter: 12,
            last_sender_report: 0x0000_8000,
            delay_since_sender_report: 65_536,
        };
        let sent = [
            Report::Sender {
                report: sender_report(),
                reception: vec![block],
            },
            Report::Receiver {
                ssrc: 0xAABB_CCDD,
                reception: vec![block],
            },
            Report::Receiver {
                ssrc: 0xAABB_CCDD,
                reception: Vec::new(),
            },
        ];
        let mut wire = Vec::new();
        for report in &sent {
            wire.extend_from_slice(&report.encode("sink"));
        }
        assert_eq!(Report::parse_compound(&wire), sent);
    }

    #[test]
    fn malformed_packets_end_the_reading() {
        let good = Report::Receiver {
            ssrc: 1,
            reception: Vec::new(),
        }
        .encode("a");
        let mut wire = good.to_vec();
        // A report that claims a block it does not carry.
        wire.extend_from_slice(&[0x81, 201, 0, 1, 0, 0, 0, 2]);
        // A header whose length runs past the datagram.
        wire.extend_from_slice(&[0x80, 201, 0, 9]);
        assert_eq!(Report::parse_compound(&wire).len(), 1);
        assert!(Report::parse_compound(&[0x40, 201, 0, 1, 0, 0, 0, 1]).is_empty());
        assert!(Report::parse_compound(&[0x80]).is_empty());
    }

    #[test]
    fn ntp_time_counts_from_1900() {
        let time = UNIX_EPOCH + Duration::from_millis(1500);
        let ntp = NtpTime::from(time);
        assert_eq!(ntp.0 >> 32, NTP_UNIX_OFFSET + 1);
        assert_eq!(ntp.0 & 0xFFFF_FFFF, 1 << 31);
        assert_eq!(ntp.middle() & 0xFFFF, 0x8000);
    }

    #[test]
    fn reception_counts_losses_across_a_sequence_wrap() {
        let mut reception = Reception::default();
        let start = reception.started;
        assert!(reception.report(start).is_none());

        for sequence in [65_533u16, 65_534, 65_535, 0, 1, 3, 2] {
            reception.record(7, sequence, 0, start);
        }
        // 65533 to 3 is seven packets, all of them here.
        let report = reception.report(start).expect("a stream");
        assert_eq!(report.source, 7);
        assert_eq!(report.highest_sequence, 0x0001_0003);
        assert_eq!((report.lost, report.fraction_lost), (0, 0));

        // Four more sent, one of them received.
        reception.record(7, 7, 0, start);
        let report = reception.report(start).expect("a stream");
        assert_eq!(report.highest_sequence, 0x0001_0007);
        assert_eq!(report.lost, 3);
        assert_eq!(report.fraction_lost, 192);
    }

    #[test]
    fn reception_follows_a_restarted_stream() {
        let mut reception = Reception::default();
        let start = reception.started;
        reception.record(1, 100, 0, start);
        reception.record(2, 5, 0, start);
        let report = reception.report(start).expect("a stream");
        assert_eq!(
            (report.source, report.highest_sequence, report.lost),
            (2, 5, 0)
        );
    }

    #[test]
    fn reception_measures_jitter_and_echoes_the_sender_report() {
        let mut reception = Reception::default();
        let start = reception.started;
        // Packets 10 ms of stream time apart that arrive on time have
        // no jitter.
        for step in 0..4u32 {
            let arrival = start + Duration::from_millis(u64::from(step) * 10);
            reception.record(1, u16::try_from(step).expect("small"), step * 900, arrival);
        }
        assert_eq!(reception.report(start).expect("a stream").jitter, 0);

        // One that arrives 16 ms late moves the estimate by a
        // sixteenth of the 1440 ticks.
        reception.record(1, 4, 4 * 900, start + Duration::from_millis(56));
        reception.sender_reported(&sender_report(), start + Duration::from_secs(1));
        let report = reception
            .report(start + Duration::from_millis(1500))
            .expect("a stream");
        assert_eq!(report.jitter, 90);
        assert_eq!(report.last_sender_report, 0x0000_8000);
        assert_eq!(report.delay_since_sender_report, 32_768);
    }
}
