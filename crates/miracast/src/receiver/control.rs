//! The sink's side of one session.
//!
//! Once a source has said where it listens, the sink connects and
//! answers the source's setup:
//!
//! | | Direction | Message |
//! |---|---|---|
//! | M1 | source → sink | `OPTIONS` |
//! | M2 | sink → source | `OPTIONS` |
//! | M3 | source → sink | `GET_PARAMETER`: what the sink can do |
//! | M4 | source → sink | `SET_PARAMETER`: the formats picked |
//! | M5 | source → sink | `SET_PARAMETER wfd_trigger_method: SETUP` |
//! | M6 | sink → source | `SETUP` |
//! | M7 | sink → source | `PLAY` |
//!
//! From `PLAY` on, one task receives the MPEG2-TS/RTP stream and feeds
//! it to the player, and another keeps the control connection:
//! keep-alives, triggers, requests for a key frame, teardown.

use std::net::{Ipv4Addr, SocketAddr};
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};
use std::time::{Duration, SystemTime, UNIX_EPOCH};

use socket2::{Domain, Protocol, Socket, Type};
use tokio::net::{TcpListener, TcpStream, UdpSocket};
use tokio::sync::{mpsc, oneshot, watch};
use tokio::task::JoinHandle;
use tokio::time::Instant;
use uuid::Uuid;

use ferricast_core::{
    AudioCodec, AudioFrame, AudioStreamInfo, Codec, ControlSession, EncodedFrame, FerricastError,
    MediaCommand, MediaInfo, MediaPacket, PlaybackState, PushError, PushSender, PushedStream,
    RemoteSender, Result, VideoStreamInfo,
};

use super::Rendezvous;
use crate::error::WfdError;
use crate::parameters::{
    AudioFormat, AudioFormats, ClientRtpPorts, ParamBody, PresentationUrl, TriggerMethod,
    VideoFormats,
};
use crate::rtcp::{REPORT_INTERVAL, Reception, Report};
use crate::rtp::{RTP_PACKET_SIZE, RtpMp2tPacket};
use crate::rtsp::{
    Incoming, Message, Method, PortPair, Request, Response, RtspError, RtspFramed, RtspWriter,
    Transport, WFD_REQUIRE_TAG, options_response,
};
use crate::transport::mice::{MiceCommand, MiceError, MiceMessage, SourceId};
use crate::ts::{LPCM_CHANNELS, MpegTsDemuxer, PesUnit, StreamKind};

const USER_AGENT: &str = concat!("FerriCast/", env!("CARGO_PKG_VERSION"));
/// Request URI of the parameter exchanges the sink starts.
const WFD_URI: &str = "rtsp://localhost/wfd1.0";
/// Methods announced in the answer to M1.
const SINK_METHODS: &[&str] = &[WFD_REQUIRE_TAG, "GET_PARAMETER", "SET_PARAMETER"];
/// How this sink names itself in its RTCP reports.
const RTCP_CNAME: &str = "ferricast-sink";

/// How long a source gets to say where it listens once it connected.
const SOURCE_READY_TIMEOUT: Duration = Duration::from_secs(5);
/// How long the sink keeps trying to reach the source. Over a group
/// that has just formed the first attempts can fail while the link
/// comes up.
const CONNECT_TIMEOUT: Duration = Duration::from_secs(10);
const CONNECT_RETRY: Duration = Duration::from_millis(500);
/// Time limit of one step of the setup. Generous: some sources ask
/// their user for confirmation in the middle of it.
const STEP_TIMEOUT: Duration = Duration::from_secs(30);
/// Session timeout of a source that announces none.
const DEFAULT_SESSION_TIMEOUT: Duration = Duration::from_secs(60);
/// How far past its session timeout a silent source is tolerated.
const KEEPALIVE_SLACK: Duration = Duration::from_secs(5);
/// Minimum time between two requests for a key frame.
const IDR_REQUEST_INTERVAL: Duration = Duration::from_secs(1);
/// How long a source gets to answer the TEARDOWN of a local close.
const CLOSE_TIMEOUT: Duration = Duration::from_secs(1);
/// Packets queued for the player: about a second of 1080p video.
const PUSH_CAPACITY: usize = 1024;
/// A key frame arrives as a burst of several hundred datagrams.
const RTP_RECEIVE_BUFFER: usize = 2 * 1024 * 1024;
/// Mode assumed when a source sets none; the decoder reads the real
/// one from the stream.
const FALLBACK_MODE: (u32, u32, u32) = (1920, 1080, 30);

/// A source that said where it listens for RTSP.
struct Arrival {
    rtsp: SocketAddr,
    name: Option<String>,
    id: Option<SourceId>,
    /// The LAN signalling connection, which later carries the
    /// source's `STOP_PROJECTION`.
    signalling: Option<TcpStream>,
}

impl Arrival {
    /// Reads the `SOURCE_READY` of a source that connected to the
    /// signalling port.
    async fn over_lan(
        mut stream: TcpStream,
        peer: SocketAddr,
    ) -> std::result::Result<Self, WfdError> {
        let message =
            tokio::time::timeout(SOURCE_READY_TIMEOUT, MiceMessage::read_from(&mut stream))
                .await
                .map_err(|_| WfdError::Timeout {
                    step: "SOURCE_READY",
                    after: SOURCE_READY_TIMEOUT,
                })??;
        if message.command != MiceCommand::SourceReady {
            return Err(MiceError::MissingTlv {
                command: message.command,
                tlv: "SOURCE_READY",
            }
            .into());
        }
        Ok(Self {
            rtsp: SocketAddr::new(peer.ip(), message.rtsp_port()?),
            name: message.friendly_name().map(str::to_owned),
            id: message.source_id(),
            signalling: Some(stream),
        })
    }

    async fn connect(&self) -> std::result::Result<TcpStream, WfdError> {
        let deadline = Instant::now() + CONNECT_TIMEOUT;
        loop {
            match tokio::time::timeout_at(deadline, TcpStream::connect(self.rtsp)).await {
                Ok(Ok(stream)) => return Ok(stream),
                Ok(Err(error)) if Instant::now() + CONNECT_RETRY < deadline => {
                    tracing::debug!(%error, source = %self.rtsp, "miracast sink: retrying");
                    tokio::time::sleep(CONNECT_RETRY).await;
                }
                Ok(Err(source)) => {
                    return Err(WfdError::Io {
                        step: "connecting to the source",
                        source,
                    });
                }
                Err(_) => {
                    return Err(WfdError::Timeout {
                        step: "connecting to the source",
                        after: CONNECT_TIMEOUT,
                    });
                }
            }
        }
    }
}

/// What the source asked and set during the setup, and the answers it
/// gets.
#[derive(Debug)]
struct Negotiation {
    rtp_port: u16,
    video: Option<VideoFormats>,
    audio: Option<AudioFormats>,
    url: Option<String>,
    /// The last trigger received, until whoever acts on it takes it.
    trigger: Option<TriggerMethod>,
}

/// What M6 and M7 settled.
struct Agreed {
    url: String,
    session_id: String,
    timeout: Duration,
    /// Where the source takes RTCP, when it said.
    source_rtcp: Option<u16>,
}

impl Negotiation {
    const fn new(rtp_port: u16) -> Self {
        Self {
            rtp_port,
            video: None,
            audio: None,
            url: None,
            trigger: None,
        }
    }

    /// The value of one parameter a source asks for. Sources ask for
    /// far more than the specification names, vendor extensions
    /// included, and expect a line for each: `none` is the answer to
    /// everything this sink does not do.
    fn capability(&self, name: &str) -> String {
        match name {
            "wfd_video_formats" => VideoFormats::sink_capabilities().to_string(),
            "wfd_audio_codecs" => AudioFormats::sink_capabilities().to_string(),
            "wfd_client_rtp_ports" => ClientRtpPorts::primary(self.rtp_port).to_string(),
            // HDMI.
            "wfd_connector_type" => "05".to_owned(),
            "wfd_idr_request_capability" => "1".to_owned(),
            _ => "none".to_owned(),
        }
    }

    fn parsed<T>(body: &ParamBody, name: &str) -> Option<T>
    where
        T: std::str::FromStr<Err = crate::parameters::ParamError>,
    {
        body.parsed(name).unwrap_or_else(|error| {
            tracing::warn!(%error, "miracast sink: unusable {name} from the source");
            None
        })
    }

    /// Answers a request of the source and records what it sets.
    fn answer(&mut self, request: &Request) -> Response {
        let body = ParamBody::decode(&String::from_utf8_lossy(&request.body));
        match request.method {
            Method::GetParameter => {
                let answers = body.names().fold(ParamBody::default(), |answers, name| {
                    answers.with(name, self.capability(name))
                });
                // Nothing asked is a keep-alive and gets no body back.
                if body.names().next().is_none() {
                    Response::ok()
                } else {
                    Response::ok().with_body_params(answers.encode())
                }
            }
            Method::SetParameter => {
                if let Some(video) = Self::parsed(&body, "wfd_video_formats") {
                    self.video = Some(video);
                }
                if let Some(audio) = Self::parsed(&body, "wfd_audio_codecs") {
                    self.audio = Some(audio);
                }
                if let Some(url) = Self::parsed::<PresentationUrl>(&body, "wfd_presentation_URL") {
                    self.url = Some(url.url0);
                }
                if let Some(trigger) = Self::parsed(&body, "wfd_trigger_method") {
                    self.trigger = Some(trigger);
                }
                Response::ok()
            }
            Method::Options => options_response(SINK_METHODS),
            Method::Teardown => Response::ok(),
            Method::Setup | Method::Play | Method::Pause | Method::Other => {
                Response::not_implemented()
            }
        }
    }

    /// Runs M1 to M7 on `rtsp`.
    async fn run(&mut self, rtsp: &mut RtspFramed) -> std::result::Result<Agreed, WfdError> {
        let m1 = WfdError::within(
            "M1 OPTIONS",
            STEP_TIMEOUT,
            rtsp.read_request_of(Method::Options, |request| self.answer(request)),
        )
        .await?;
        WfdError::within(
            "M1 OPTIONS",
            STEP_TIMEOUT,
            rtsp.reply(&m1, options_response(SINK_METHODS)),
        )
        .await?;

        let m2 = Request::new(Method::Options, "*")
            .with_header("require", WFD_REQUIRE_TAG)
            .with_header("user-agent", USER_AGENT);
        let response = WfdError::within(
            "M2 OPTIONS",
            STEP_TIMEOUT,
            rtsp.request_with(m2, |request| self.answer(request)),
        )
        .await?;
        WfdError::accepted("M2 OPTIONS", response)?;

        // M3, M4 and M5, in whatever order and number the source
        // sends them.
        while !matches!(self.trigger.take(), Some(TriggerMethod::Setup)) {
            let message = WfdError::within("M3 to M5", STEP_TIMEOUT, rtsp.read_message()).await?;
            if let Message::Request(request) = message {
                let response = self.answer(&request);
                WfdError::within("M3 to M5", STEP_TIMEOUT, rtsp.reply(&request, response)).await?;
            }
        }
        let url = self
            .url
            .clone()
            .ok_or(WfdError::MissingParam("wfd_presentation_URL"))?;

        let transport = Transport {
            client_port: PortPair {
                rtp: self.rtp_port,
                rtcp: None,
            },
            server_port: None,
        };
        let m6 = Request::new(Method::Setup, url.clone())
            .with_header("transport", transport.to_string());
        let response = WfdError::within(
            "M6 SETUP",
            STEP_TIMEOUT,
            rtsp.request_with(m6, |request| self.answer(request)),
        )
        .await?;
        let response = WfdError::accepted("M6 SETUP", response)?;
        let source_rtcp = response
            .headers
            .get("transport")
            .and_then(|transport| transport.parse::<Transport>().ok())
            .and_then(|transport| transport.server_port)
            .and_then(|ports| ports.rtcp);
        let session_id = response
            .headers
            .session()
            .ok_or(WfdError::MissingParam("the Session header"))?
            .to_owned();
        let timeout = response
            .headers
            .session_timeout()
            .unwrap_or(DEFAULT_SESSION_TIMEOUT);

        let m7 = Request::new(Method::Play, url.clone()).with_header("session", session_id.clone());
        let response = WfdError::within(
            "M7 PLAY",
            STEP_TIMEOUT,
            rtsp.request_with(m7, |request| self.answer(request)),
        )
        .await?;
        WfdError::accepted("M7 PLAY", response)?;

        Ok(Agreed {
            url,
            session_id,
            timeout,
            source_rtcp,
        })
    }

    /// The stream the source said it sends.
    fn media_info(&self) -> MediaInfo {
        let (width, height, fps) = self
            .video
            .as_ref()
            .and_then(VideoFormats::first_mode)
            .map_or(FALLBACK_MODE, |mode| {
                (
                    u32::from(mode.width),
                    u32::from(mode.height),
                    u32::from(mode.fps),
                )
            });
        let audio = self
            .audio
            .as_ref()
            .and_then(|formats| formats.0.first())
            .and_then(|format| match format {
                AudioFormat::Lpcm { .. } => Some(AudioCodec::Pcm),
                AudioFormat::Aac { .. } => Some(AudioCodec::Aac),
                AudioFormat::Ac3 { .. } => None,
            });
        MediaInfo {
            video: Some(VideoStreamInfo {
                codec: Codec::H264,
                width,
                height,
                fps,
                colour: None,
                hdr: None,
            }),
            audio: audio.map(|codec| AudioStreamInfo {
                codec,
                sample_rate: crate::ts::LPCM_SAMPLE_RATE,
                channels: u16::from(LPCM_CHANNELS),
                source: None,
            }),
            duration_us: None,
            is_live: true,
        }
    }
}

/// Receives the RTP stream and feeds the player.
struct Pump {
    socket: UdpSocket,
    source: std::net::IpAddr,
    player: PushSender,
    /// Asks the control task to request a key frame.
    idr: mpsc::Sender<()>,
    /// Raised on every datagram: a source that streams is alive even
    /// when it sends no keep-alives.
    activity: Arc<AtomicBool>,
    demuxer: MpegTsDemuxer,
    discontinuities: u64,
    /// Video is dropped up to the next key frame: at the start, and
    /// after frames were lost to a full queue.
    awaiting_keyframe: bool,
    clock: StreamClock,
    feedback: Option<Feedback>,
}

/// Maps the stream's own timeline onto local wall-clock time, the
/// clock live media is stamped on. The first stamped unit counts as
/// captured when it arrived: lags measured downstream then start at
/// arrival and leave out what the source and the air took, which a
/// sink cannot know without a clock shared with the source.
#[derive(Debug, Default)]
struct StreamClock {
    /// Wall-clock µs minus stream µs.
    offset_us: Option<i64>,
}

impl StreamClock {
    /// A stamp this far from now is a jump in the stream's timeline.
    const MAX_DRIFT_US: u64 = 5_000_000;

    /// Wall-clock µs since the UNIX epoch of a unit stamped
    /// `pts_90khz`; now for one without a stamp.
    fn wall_us(&mut self, pts_90khz: Option<u64>) -> u64 {
        let now = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .map(|since| i64::try_from(since.as_micros()).unwrap_or(i64::MAX))
            .unwrap_or_default();
        let Some(stream_us) = pts_90khz.and_then(|pts| i64::try_from(pts * 100 / 9).ok()) else {
            return now.unsigned_abs();
        };
        let offset = *self.offset_us.get_or_insert(now - stream_us);
        let mapped = stream_us.saturating_add(offset);
        if mapped.abs_diff(now) > Self::MAX_DRIFT_US {
            self.offset_us = Some(now - stream_us);
            return now.unsigned_abs();
        }
        mapped.unsigned_abs()
    }
}

/// The RTCP side of the stream. The socket sits on the port above the
/// RTP one, where a source sends its reports by convention; reception
/// reports go back once the source said, or showed, where it takes
/// them.
struct Feedback {
    socket: UdpSocket,
    source: Option<SocketAddr>,
    ssrc: u32,
    reception: Reception,
}

impl Feedback {
    /// Binds the port above `rtp_port`. `None` when it is taken: the
    /// stream plays the same without reports.
    async fn above(rtp_port: u16) -> Option<Self> {
        let port = rtp_port.checked_add(1)?;
        let socket = UdpSocket::bind((Ipv4Addr::UNSPECIFIED, port)).await.ok()?;
        Some(Self {
            socket,
            source: None,
            ssrc: rand::random(),
            reception: Reception::default(),
        })
    }

    /// The next RTCP datagram. Never resolves for a stream without
    /// RTCP.
    async fn recv(feedback: Option<&Self>, datagram: &mut [u8]) -> (usize, SocketAddr) {
        let Some(feedback) = feedback else {
            return std::future::pending().await;
        };
        loop {
            // A failure here is a source that takes no reports
            // (an ICMP error to one of ours), not the end of the
            // stream.
            if let Ok(received) = feedback.socket.recv_from(datagram).await {
                return received;
            }
        }
    }

    fn heard(&mut self, datagram: &[u8], from: SocketAddr) {
        for report in Report::parse_compound(datagram) {
            if let Report::Sender { report, .. } = report {
                self.reception
                    .sender_reported(&report, std::time::Instant::now());
                // A source that sends reports takes them where it
                // sends from.
                self.source.get_or_insert(from);
            }
        }
    }

    async fn report(&mut self) {
        let Some(source) = self.source else {
            return;
        };
        let Some(block) = self.reception.report(std::time::Instant::now()) else {
            return;
        };
        let report = Report::Receiver {
            ssrc: self.ssrc,
            reception: vec![block],
        };
        if let Err(error) = self
            .socket
            .send_to(&report.encode(RTCP_CNAME), source)
            .await
        {
            tracing::debug!(%error, "miracast sink: receiver report not sent");
        }
    }
}

impl Pump {
    async fn run(mut self) {
        let mut datagram = vec![0u8; RTP_PACKET_SIZE.max(2048)];
        let mut control = [0u8; 1500];
        let mut report_due = tokio::time::interval(REPORT_INTERVAL);
        loop {
            let (len, from) = tokio::select! {
                received = self.socket.recv_from(&mut datagram) => match received {
                    Ok(received) => received,
                    Err(error) => {
                        tracing::warn!(%error, "miracast sink: RTP socket failed");
                        return;
                    }
                },
                (len, from) = Feedback::recv(self.feedback.as_ref(), &mut control) => {
                    if from.ip() == self.source && let Some(feedback) = &mut self.feedback {
                        feedback.heard(&control[..len], from);
                    }
                    continue;
                }
                _ = report_due.tick() => {
                    if let Some(feedback) = &mut self.feedback {
                        feedback.report().await;
                    }
                    continue;
                }
            };
            if from.ip() != self.source {
                continue;
            }
            self.activity.store(true, Ordering::Release);
            let Ok(rtp) = RtpMp2tPacket::parse(&datagram[..len]) else {
                continue;
            };
            if let Some(feedback) = &mut self.feedback {
                feedback.reception.record(
                    rtp.ssrc,
                    rtp.sequence,
                    rtp.timestamp_90khz,
                    std::time::Instant::now(),
                );
            }
            for ts_packet in rtp.ts_packets() {
                for unit in self.demuxer.push_packet(ts_packet) {
                    if self.deliver(&unit).is_err() {
                        return;
                    }
                }
            }
            let discontinuities = self.demuxer.discontinuities();
            if discontinuities != self.discontinuities {
                self.discontinuities = discontinuities;
                self.request_keyframe();
            }
        }
    }

    fn request_keyframe(&self) {
        // A request already queued covers this one.
        let _ = self.idr.try_send(());
    }

    /// Hands one unit to the player. `Err` once the player is gone.
    fn deliver(&mut self, unit: &PesUnit) -> std::result::Result<(), PushError> {
        let timestamp_us = self.clock.wall_us(unit.pts_90khz);
        let packet = match unit.kind {
            StreamKind::H264 => {
                let is_keyframe = starts_decoding(&unit.payload);
                if self.awaiting_keyframe && !is_keyframe {
                    self.request_keyframe();
                    return Ok(());
                }
                self.awaiting_keyframe = false;
                MediaPacket::Video(EncodedFrame {
                    codec: Codec::H264,
                    data: unit.payload.clone(),
                    timestamp_us,
                    is_keyframe,
                    duration_us: None,
                    pts_dts: (timestamp_us, timestamp_us),
                })
            }
            StreamKind::AacAdts => MediaPacket::Audio(AudioFrame {
                codec: AudioCodec::Aac,
                data: unit.payload.clone(),
                timestamp_us,
                sample_rate: crate::ts::LPCM_SAMPLE_RATE,
                channels: u16::from(LPCM_CHANNELS),
            }),
            StreamKind::Lpcm { sample_rate } => MediaPacket::Audio(AudioFrame {
                codec: AudioCodec::Pcm,
                data: unit.payload.clone(),
                timestamp_us,
                sample_rate,
                channels: u16::from(LPCM_CHANNELS),
            }),
            StreamKind::Other(_) => return Ok(()),
        };
        let is_video = matches!(packet, MediaPacket::Video(_));
        match self.player.try_push(packet) {
            Ok(()) => Ok(()),
            Err(PushError::Full) => {
                // The frames after a dropped one are undecodable.
                if is_video {
                    self.awaiting_keyframe = true;
                    self.request_keyframe();
                }
                Ok(())
            }
            Err(PushError::Closed) => Err(PushError::Closed),
        }
    }
}

/// Whether a decoder can start at this Annex-B access unit: it holds
/// an IDR slice or the parameter sets that precede one.
fn starts_decoding(access_unit: &[u8]) -> bool {
    access_unit
        .windows(4)
        .any(|window| window[..3] == [0, 0, 1] && matches!(window[3] & 0x1F, 5 | 7))
}

/// Binds the socket the stream arrives on: the first free port of
/// `ports`, or any free one without a range.
fn bind_rtp_socket(ports: Option<(u16, u16)>) -> std::io::Result<UdpSocket> {
    let bind = |port: u16| {
        let socket = Socket::new(Domain::IPV4, Type::DGRAM, Some(Protocol::UDP))?;
        if let Err(error) = socket.set_recv_buffer_size(RTP_RECEIVE_BUFFER) {
            tracing::debug!(%error, "miracast sink: RTP receive buffer left at its default");
        }
        socket.set_nonblocking(true)?;
        socket.bind(&SocketAddr::from((Ipv4Addr::UNSPECIFIED, port)).into())?;
        UdpSocket::from_std(socket.into())
    };
    let Some((first, last)) = ports else {
        return bind(0);
    };
    let mut refusal = None;
    for port in first..=last {
        match bind(port) {
            Ok(socket) => return Ok(socket),
            Err(error) => refusal = Some(error),
        }
    }
    Err(refusal.unwrap_or_else(|| std::io::ErrorKind::AddrInUse.into()))
}

/// Forwards the source's `STOP_PROJECTION` from the signalling
/// connection. The connection closing means nothing by itself: some
/// sources close it right after announcing themselves.
fn watch_signalling(signalling: Option<TcpStream>) -> (mpsc::Receiver<()>, Option<JoinHandle<()>>) {
    let (stopped, stop_projection) = mpsc::channel(1);
    let watcher = signalling.map(|mut stream| {
        tokio::spawn(async move {
            while let Ok(message) = MiceMessage::read_from(&mut stream).await {
                if message.command == MiceCommand::StopProjection {
                    let _ = stopped.send(()).await;
                    break;
                }
            }
        })
    });
    (stop_projection, watcher)
}

/// The control connection of a playing session and everything that
/// ends with it.
struct Link {
    writer: RtspWriter,
    incoming: Incoming,
    params: Negotiation,
    agreed: Agreed,
    pump: JoinHandle<()>,
    idr: mpsc::Receiver<()>,
    activity: Arc<AtomicBool>,
    stop_projection: mpsc::Receiver<()>,
    watcher: Option<JoinHandle<()>>,
    player: PushSender,
    ended: watch::Sender<bool>,
    /// Whom to tell that the session with this source is over.
    departure: (Rendezvous, SocketAddr),
}

impl Drop for Link {
    fn drop(&mut self) {
        self.pump.abort();
        if let Some(watcher) = &self.watcher {
            watcher.abort();
        }
    }
}

impl Link {
    async fn run(mut self, mut stop: oneshot::Receiver<()>) {
        let reason = self.hold(&mut stop).await;
        tracing::info!(reason, "miracast sink: session over");
        self.pump.abort();
        // A full queue loses this, and the player then learns of the
        // end from the queue closing.
        let _ = self.player.try_push(MediaPacket::Eos);
        let _ = self.ended.send(true);
        let (rendezvous, source) = &self.departure;
        rendezvous.depart(*source);
    }

    fn request(&self, method: Method, uri: &str) -> Request {
        Request::new(method, uri).with_header("session", self.agreed.session_id.clone())
    }

    /// Keeps the connection until the session ends, and says why it
    /// did.
    async fn hold(&mut self, stop: &mut oneshot::Receiver<()>) -> &'static str {
        let patience = self.agreed.timeout + KEEPALIVE_SLACK;
        let mut deadline = Instant::now() + patience;
        let mut last_idr_request: Option<Instant> = None;
        loop {
            tokio::select! {
                message = self.incoming.recv() => match message {
                    Some(Ok(Message::Request(request))) => {
                        deadline = Instant::now() + patience;
                        if let Some(reason) = self.serve(&request).await {
                            return reason;
                        }
                    }
                    Some(Ok(Message::Response(_))) => {}
                    Some(Err(RtspError::Closed)) | None => {
                        return "the source closed the control connection";
                    }
                    Some(Err(error)) => {
                        tracing::debug!(%error, "miracast sink: control connection failed");
                        return "the control connection failed";
                    }
                },
                () = tokio::time::sleep_until(deadline) => {
                    if !self.activity.swap(false, Ordering::AcqRel) {
                        return "the source went silent";
                    }
                    deadline = Instant::now() + patience;
                }
                Some(()) = self.idr.recv() => {
                    if last_idr_request.is_some_and(|at| at.elapsed() < IDR_REQUEST_INTERVAL) {
                        continue;
                    }
                    last_idr_request = Some(Instant::now());
                    let body = ParamBody::default().asking("wfd_idr_request");
                    let request = self
                        .request(Method::SetParameter, WFD_URI)
                        .with_body_params(body.encode());
                    if self.writer.send_request(request).await.is_err() {
                        return "the control connection failed";
                    }
                }
                Some(()) = self.stop_projection.recv() => return "the source stopped projecting",
                _ = &mut *stop => {
                    self.teardown().await;
                    return "closed on this end";
                }
                _ = &mut self.pump => return "the player went away",
            }
        }
    }

    /// Answers a request of the source and acts on the trigger it may
    /// carry. Returns why the session is over, when it is.
    async fn serve(&mut self, request: &Request) -> Option<&'static str> {
        let response = self.params.answer(request);
        if self.writer.reply(request, response).await.is_err() {
            return Some("the control connection failed");
        }
        if request.method == Method::Teardown {
            return Some("the source ended the session");
        }
        let method = match self.params.trigger.take()? {
            TriggerMethod::Teardown => Method::Teardown,
            TriggerMethod::Pause => Method::Pause,
            TriggerMethod::Play => Method::Play,
            TriggerMethod::Setup => return None,
        };
        let request = self.request(method, &self.agreed.url);
        if self.writer.send_request(request).await.is_err() {
            return Some("the control connection failed");
        }
        (method == Method::Teardown).then_some("the source ended the session")
    }

    /// Ends the session from this end and gives the source a moment to
    /// acknowledge.
    async fn teardown(&mut self) {
        let request = self.request(Method::Teardown, &self.agreed.url);
        if self.writer.send_request(request).await.is_err() {
            return;
        }
        let acknowledged = async {
            while let Some(Ok(message)) = self.incoming.recv().await {
                if matches!(message, Message::Response(_)) {
                    break;
                }
            }
        };
        let _ = tokio::time::timeout(CLOSE_TIMEOUT, acknowledged).await;
    }
}

/// A playing session, as the control session holds it.
struct Session {
    /// The stream, until the player takes it.
    stream: Option<PushedStream>,
    ended: watch::Receiver<bool>,
    stop: Option<oneshot::Sender<()>>,
    link: JoinHandle<()>,
}

impl Session {
    /// Connects to the source, sets the session up and starts
    /// receiving.
    async fn start(
        arrival: Arrival,
        rendezvous: &Rendezvous,
        media_ports: Option<(u16, u16)>,
    ) -> std::result::Result<Self, WfdError> {
        let stream = arrival.connect().await?;
        let mut rtsp = RtspFramed::new(stream).map_err(|source| WfdError::Rtsp {
            step: "connecting to the source",
            source,
        })?;
        let io = |source| WfdError::Io {
            step: "binding the RTP socket",
            source,
        };
        // Bound before the setup: the source learns the port in M3.
        let socket = bind_rtp_socket(media_ports).map_err(io)?;
        let rtp_port = socket.local_addr().map_err(io)?.port();
        let mut feedback = Feedback::above(rtp_port).await;
        let mut params = Negotiation::new(rtp_port);
        let agreed = params.run(&mut rtsp).await?;
        if let (Some(feedback), Some(port)) = (&mut feedback, agreed.source_rtcp) {
            feedback.source = Some(SocketAddr::new(rtsp.peer_addr().ip(), port));
        }
        let info = params.media_info();
        tracing::info!(
            source = %arrival.rtsp,
            video = ?info.video,
            audio = ?info.audio,
            "miracast sink: playing"
        );

        let (player, stream) = PushedStream::channel(info, PUSH_CAPACITY);
        let (idr_requests, idr) = mpsc::channel(1);
        let activity = Arc::new(AtomicBool::new(false));
        let pump = tokio::spawn(
            Pump {
                socket,
                source: rtsp.peer_addr().ip(),
                player: player.clone(),
                idr: idr_requests,
                activity: Arc::clone(&activity),
                demuxer: MpegTsDemuxer::default(),
                discontinuities: 0,
                awaiting_keyframe: true,
                clock: StreamClock::default(),
                feedback,
            }
            .run(),
        );
        let (stop_projection, watcher) = watch_signalling(arrival.signalling);
        let (reader, writer) = rtsp.into_split();
        let (ended_sender, ended) = watch::channel(false);
        let (stop, stopped) = oneshot::channel();
        let link = Link {
            writer,
            incoming: Incoming::from(reader),
            params,
            agreed,
            pump,
            idr,
            activity,
            stop_projection,
            watcher,
            player,
            ended: ended_sender,
            departure: (rendezvous.clone(), arrival.rtsp),
        };
        Ok(Self {
            stream: Some(stream),
            ended,
            stop: Some(stop),
            link: tokio::spawn(link.run(stopped)),
        })
    }
}

/// Waits for a source, sets a session up with it and holds that
/// session.
pub struct MiracastReceiverControl {
    signalling_port: u16,
    media_ports: Option<(u16, u16)>,
    rendezvous: Rendezvous,
    /// Where LAN sources signal. Held only while waiting for one, so
    /// the control session waiting for the next source can bind it.
    listener: Option<TcpListener>,
    session: Option<Session>,
}

impl MiracastReceiverControl {
    pub(crate) const fn new(
        signalling_port: u16,
        media_ports: Option<(u16, u16)>,
        rendezvous: Rendezvous,
    ) -> Self {
        Self {
            signalling_port,
            media_ports,
            rendezvous,
            listener: None,
            session: None,
        }
    }

    async fn listener(&mut self) -> Result<&TcpListener> {
        if let Some(listener) = self.listener.take() {
            return Ok(self.listener.insert(listener));
        }
        let addr = SocketAddr::from((Ipv4Addr::UNSPECIFIED, self.signalling_port));
        let listener = TcpListener::bind(addr)
            .await
            .map_err(|e| FerricastError::Receiver(format!("bind {addr}: {e}")))?;
        tracing::info!(addr = %listener.local_addr()?, "miracast sink: waiting for sources");
        Ok(self.listener.insert(listener))
    }

    /// The address LAN sources signal to.
    ///
    /// # Errors
    /// When the signalling port cannot be bound.
    pub async fn local_addr(&mut self) -> Result<SocketAddr> {
        Ok(self.listener().await?.local_addr()?)
    }

    /// Waits for a source to announce itself, over the LAN or over
    /// Wi-Fi Direct.
    async fn next_arrival(&mut self) -> Result<Arrival> {
        let rendezvous = self.rendezvous.clone();
        let listener = self.listener().await?;
        loop {
            tokio::select! {
                accepted = listener.accept() => {
                    let (stream, peer) = accepted?;
                    match Arrival::over_lan(stream, peer).await {
                        Ok(arrival) => return Ok(arrival),
                        // Port scanners and the like.
                        Err(error) => tracing::debug!(%error, %peer, "miracast sink: not a source"),
                    }
                }
                rtsp = rendezvous.next() => {
                    return Ok(Arrival { rtsp, name: None, id: None, signalling: None });
                }
            }
        }
    }
}

impl ControlSession for MiracastReceiverControl {
    async fn accept(&mut self) -> Result<RemoteSender> {
        let arrival = self.next_arrival().await?;
        tracing::info!(source = %arrival.rtsp, name = ?arrival.name, "miracast sink: source arrived");
        let remote = RemoteSender {
            id: arrival.id.map_or_else(Uuid::new_v4, Uuid::from_bytes),
            addr: arrival.rtsp.ip(),
            name: arrival.name.clone(),
        };
        let rtsp = arrival.rtsp;
        let session = Session::start(arrival, &self.rendezvous, self.media_ports).await;
        if session.is_err() {
            self.rendezvous.depart(rtsp);
        }
        self.session = Some(session?);
        self.listener = None;
        Ok(remote)
    }

    async fn next_command(&mut self) -> Result<MediaCommand> {
        let session = self
            .session
            .as_mut()
            .ok_or_else(|| FerricastError::RemoteStopped("no miracast session".into()))?;
        if let Some(stream) = session.stream.take() {
            return Ok(MediaCommand::Push(stream));
        }
        // The stream is all a source ever commands; what is left to
        // report is the end. A link that is gone has ended too.
        let _ = session.ended.wait_for(|ended| *ended).await;
        Err(FerricastError::RemoteStopped(
            "miracast session ended".into(),
        ))
    }

    async fn report_state(&mut self, _state: PlaybackState) -> Result<()> {
        Ok(())
    }

    fn pairing_pins(&self) -> Option<watch::Receiver<Option<String>>> {
        Some(self.rendezvous.pins())
    }

    async fn close(&mut self) -> Result<()> {
        self.listener = None;
        let Some(mut session) = self.session.take() else {
            return Ok(());
        };
        if let Some(stop) = session.stop.take() {
            // The link is gone already when the source ended it.
            let _ = stop.send(());
        }
        if tokio::time::timeout(CLOSE_TIMEOUT * 2, &mut session.link)
            .await
            .is_err()
        {
            session.link.abort();
        }
        Ok(())
    }

    fn is_alive(&self) -> bool {
        self.session
            .as_ref()
            .is_some_and(|session| !*session.ended.borrow())
    }
}

impl Drop for MiracastReceiverControl {
    fn drop(&mut self) {
        if let Some(session) = &self.session {
            session.link.abort();
        }
    }
}

#[cfg(test)]
mod tests {
    use super::bind_rtp_socket;

    #[tokio::test]
    async fn the_stream_socket_stays_inside_its_port_range() {
        let free = bind_rtp_socket(None).unwrap();
        let port = free.local_addr().unwrap().port();
        assert!(bind_rtp_socket(Some((port, port))).is_err());

        drop(free);
        let ranged = bind_rtp_socket(Some((port, port))).unwrap();
        assert_eq!(ranged.local_addr().unwrap().port(), port);
    }
}
