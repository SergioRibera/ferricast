//! Miracast source session.
//!
//! The source listens for RTSP and the sink connects to it: over
//! Wi-Fi Direct the sink dials the control port the source advertised
//! in its WFD IE, over the LAN ([MS-MICE]) the source first tells the
//! sink which port to dial. From there the source drives the exchange:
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
//! After `PLAY` the media flows as MPEG2-TS over RTP while a task keeps
//! the control connection: keep-alives (M16), `wfd_idr_request` from
//! the sink, and teardown from either side.
//!
//! [MS-MICE]: https://learn.microsoft.com/en-us/openspecs/windows_protocols/ms-mice/

use std::net::{IpAddr, Ipv4Addr, SocketAddr};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, OnceLock};
use std::time::{Duration, Instant, SystemTime};

use tokio::net::{TcpListener, TcpStream, UdpSocket};
use tokio::sync::oneshot;
use tokio::task::JoinHandle;

use ferricast_core::{
    AudioCodec, AudioFrame, CastSession, ConnectOutcome, Device, DeviceAddresses, EncodedFrame,
    FerricastError, Result, StreamConfig,
};

use crate::error::WfdError;
use crate::parameters::{
    AudioChoice, AudioFormats, ClientRtpPorts, ParamBody, PresentationUrl, TriggerMethod,
    VideoChoice, VideoFormats,
};
use crate::rtcp::{REPORT_INTERVAL, Report};
use crate::rtp::MpegTsRtpPacker;
use crate::rtsp::{
    Incoming, Message, Method, PortPair, Request, Response, RtspError, RtspFramed, RtspReader,
    RtspWriter, Transport, WFD_REQUIRE_TAG, options_response,
};
use crate::transport::mice::{MiceSignalling, WFD_RTSP_PORT};
use crate::transport::p2p::PEER_ID_KEY;
use crate::ts::{AudioStreamKind, LPCM_CHANNELS, LPCM_SAMPLE_RATE, MpegTsMuxer, TS_PACKET_SIZE};

const USER_AGENT: &str = concat!("FerriCast/", env!("CARGO_PKG_VERSION"));
/// How this source names itself in its RTCP reports.
const RTCP_CNAME: &str = "ferricast-source";
/// Request URI of every parameter exchange.
const WFD_URI: &str = "rtsp://localhost/wfd1.0";
/// Methods announced in the answer to M2.
const SOURCE_METHODS: &[&str] = &[
    WFD_REQUIRE_TAG,
    "SETUP",
    "TEARDOWN",
    "PLAY",
    "PAUSE",
    "GET_PARAMETER",
    "SET_PARAMETER",
];

/// How long the sink gets to connect back. Sinks that ask their user
/// to allow the connection do so before dialling.
const SINK_CONNECT_TIMEOUT: Duration = Duration::from_secs(30);
const SIGNALLING_TIMEOUT: Duration = Duration::from_secs(10);
/// Time limit of one request/response exchange.
const STEP_TIMEOUT: Duration = Duration::from_secs(10);
/// Session timeout announced in the answer to SETUP.
const SESSION_TIMEOUT: Duration = Duration::from_secs(30);
/// Keep-alives go out well inside the session timeout.
const KEEPALIVE_INTERVAL: Duration = Duration::from_secs(10);
/// Keep-alives left unanswered before the sink counts as gone.
const KEEPALIVE_MISSES: u8 = 2;
/// How long the sink gets to send TEARDOWN once asked to.
const TEARDOWN_TIMEOUT: Duration = Duration::from_secs(2);
/// Stream time of the first frame. Above zero so the program clock,
/// which trails the timestamps, and audio captured slightly before the
/// first video frame both stay positive.
const STREAM_ORIGIN_US: u64 = 1_000_000;

/// Why a session ended without the caller stopping it.
#[derive(Debug)]
enum End {
    /// The sink or its user ended it on purpose.
    SinkStopped(&'static str),
    /// The control connection failed.
    Lost(String),
}

/// State the control task shares with the session.
#[derive(Debug, Default)]
struct Shared {
    keyframe_requested: AtomicBool,
    end: OnceLock<End>,
}

impl Shared {
    fn end(&self, end: End) {
        // The first reason is the cause; later ones are fallout.
        let _ = self.end.set(end);
    }

    /// Answers a request that needs no more than acknowledging, and
    /// notes a request for a key frame.
    fn answer(&self, request: &Request) -> Response {
        match request.method {
            Method::SetParameter => {
                let body = String::from_utf8_lossy(&request.body);
                if ParamBody::decode(&body).contains("wfd_idr_request") {
                    self.keyframe_requested.store(true, Ordering::Release);
                }
                Response::ok()
            }
            Method::GetParameter | Method::Play | Method::Pause | Method::Teardown => {
                Response::ok()
            }
            Method::Options => options_response(SOURCE_METHODS),
            Method::Setup => Response::new(455, "Method Not Valid in This State"),
            Method::Other => Response::not_implemented(),
        }
    }
}

/// What M3 and M4 settled.
#[derive(Debug, Clone, Copy)]
struct Negotiated {
    video: VideoChoice,
    audio: Option<AudioChoice>,
}

/// The media path of a playing session.
struct Media {
    socket: UdpSocket,
    /// Reports to a sink that asked for RTCP.
    reports: Option<Reports>,
    muxer: MpegTsMuxer,
    packer: MpegTsRtpPacker,
    audio: Option<AudioChoice>,
    /// Capture time of the first unit sent.
    origin_us: Option<u64>,
    warned_audio_format: bool,
}

impl Media {
    /// Capture time to 90 kHz stream time.
    fn stream_time(&mut self, timestamp_us: u64) -> u64 {
        let origin = *self.origin_us.get_or_insert(timestamp_us);
        (timestamp_us + STREAM_ORIGIN_US).saturating_sub(origin) * 9 / 100
    }

    async fn send(&mut self, ts: &[u8], stream_time: u64) {
        let rtp_time = u32::try_from(stream_time & 0xFFFF_FFFF).unwrap_or(0);
        let mut datagrams = Vec::new();
        for packet in ts.chunks_exact(TS_PACKET_SIZE) {
            datagrams.extend(self.packer.push_ts(packet, rtp_time));
        }
        // A unit never waits in the packer for the next one.
        datagrams.extend(self.packer.flush(rtp_time));
        for datagram in datagrams {
            // A datagram that cannot leave is a lost packet like any
            // other. Whether the sink is still there is for the
            // control connection to say.
            if let Err(error) = self.socket.send(&datagram).await {
                tracing::debug!(%error, "miracast: RTP datagram not sent");
            }
        }
        if let Some(reports) = &mut self.reports {
            reports.exchange(&self.packer, rtp_time).await;
        }
    }
}

/// The RTCP side of the media path.
struct Reports {
    /// Connected to the sink's RTCP port.
    socket: UdpSocket,
    /// When the next sender report leaves.
    due: Instant,
}

impl Reports {
    /// Reads what the sink reported and sends a report of ours when
    /// one is due. Called as media leaves, so a stream that stalls
    /// reports nothing, which is what its sink should hear.
    async fn exchange(&mut self, packer: &MpegTsRtpPacker, rtp_time: u32) {
        let mut datagram = [0u8; 1500];
        while let Ok(len) = self.socket.try_recv(&mut datagram) {
            for report in Report::parse_compound(&datagram[..len]) {
                let (Report::Sender { reception, .. } | Report::Receiver { reception, .. }) =
                    report;
                for block in reception
                    .iter()
                    .filter(|block| block.source == packer.ssrc())
                {
                    tracing::debug!(
                        fraction_lost = block.fraction_lost,
                        lost = block.lost,
                        jitter = block.jitter,
                        "miracast: sink reception report"
                    );
                }
            }
        }
        let now = Instant::now();
        if now < self.due {
            return;
        }
        self.due = now + REPORT_INTERVAL;
        let report = Report::Sender {
            report: packer.sender_report(SystemTime::now(), rtp_time),
            reception: Vec::new(),
        };
        if let Err(error) = self.socket.send(&report.encode(RTCP_CNAME)).await {
            tracing::debug!(%error, "miracast: sender report not sent");
        }
    }
}

/// The task holding the control connection of a playing session.
struct Control {
    stop: oneshot::Sender<()>,
    task: JoinHandle<()>,
}

/// Miracast source session.
#[derive(Default)]
pub struct MiracastSession {
    signalling: Option<MiceSignalling>,
    /// The control connection between `connect` and `setup_stream`.
    rtsp: Option<RtspFramed>,
    media: Option<Media>,
    control: Option<Control>,
    negotiated: Option<Negotiated>,
    shared: Arc<Shared>,
    connected: bool,
    #[cfg(any(target_os = "linux", target_os = "windows"))]
    p2p: Option<WifiDirect>,
}

impl MiracastSession {
    #[must_use]
    pub fn new() -> Self {
        Self::default()
    }

    /// The video mode and formats the sink was told to expect, once
    /// `setup_stream` has run.
    #[must_use]
    pub fn negotiated_video(&self) -> Option<VideoChoice> {
        self.negotiated.map(|negotiated| negotiated.video)
    }

    /// What tells the sink's connection apart when the session runs
    /// over Wi-Fi Direct.
    fn group_gate(&self) -> Option<SinkGate> {
        #[cfg(target_os = "linux")]
        let gate = self
            .p2p
            .as_ref()
            .map(|p2p| SinkGate::WithinGroup(p2p.link.subnet()));
        #[cfg(target_os = "windows")]
        let gate = self
            .p2p
            .as_ref()
            .map(|p2p| SinkGate::Between(p2p.link.addresses()));
        #[cfg(not(any(target_os = "linux", target_os = "windows")))]
        let gate = None;
        gate
    }

    /// Whether the Wi-Fi Direct connection under the session went away.
    /// Only Windows reports it; on Linux the control connection dying
    /// is what ends the session.
    fn link_lost(&self) -> bool {
        #[cfg(target_os = "windows")]
        let lost = self.p2p.as_ref().is_some_and(|p2p| !p2p.link.is_up());
        #[cfg(not(target_os = "windows"))]
        let lost = false;
        lost
    }

    /// Runs M1 to M7 on `rtsp` and returns the media path, ready to
    /// send.
    async fn negotiate(
        rtsp: &mut RtspFramed,
        shared: &Shared,
        config: &StreamConfig,
    ) -> std::result::Result<(Negotiated, Media, String), WfdError> {
        let answer = |request: &Request| shared.answer(request);

        let m1 = Request::new(Method::Options, "*")
            .with_header("require", WFD_REQUIRE_TAG)
            .with_header("user-agent", USER_AGENT);
        let response =
            WfdError::within("M1 OPTIONS", STEP_TIMEOUT, rtsp.request_with(m1, answer)).await?;
        WfdError::accepted("M1 OPTIONS", response)?;

        let m2 = WfdError::within(
            "M2 OPTIONS",
            STEP_TIMEOUT,
            rtsp.read_request_of(Method::Options, answer),
        )
        .await?;
        WfdError::within(
            "M2 OPTIONS",
            STEP_TIMEOUT,
            rtsp.reply(&m2, options_response(SOURCE_METHODS)),
        )
        .await?;

        let asked = ParamBody::default()
            .asking("wfd_video_formats")
            .asking("wfd_audio_codecs")
            .asking("wfd_client_rtp_ports");
        let m3 = Request::new(Method::GetParameter, WFD_URI).with_body_params(asked.encode());
        let response = WfdError::within(
            "M3 GET_PARAMETER",
            STEP_TIMEOUT,
            rtsp.request_with(m3, answer),
        )
        .await?;
        let response = WfdError::accepted("M3 GET_PARAMETER", response)?;
        let capabilities = ParamBody::decode(&String::from_utf8_lossy(&response.body));
        tracing::debug!(sink = ?capabilities, "miracast: sink capabilities");

        let video = capabilities
            .parsed::<VideoFormats>("wfd_video_formats")?
            .ok_or(WfdError::MissingParam("wfd_video_formats"))?
            .choose(config.width, config.height, config.fps)
            .ok_or(WfdError::NoVideoMode {
                width: config.width,
                height: config.height,
                fps: config.fps,
            })?;
        let audio = match config.audio {
            Some(_) => capabilities
                .parsed::<AudioFormats>("wfd_audio_codecs")?
                .and_then(|formats| formats.choose()),
            None => None,
        };
        let rtp_ports = capabilities
            .parsed::<ClientRtpPorts>("wfd_client_rtp_ports")?
            .ok_or(WfdError::MissingParam("wfd_client_rtp_ports"))?;
        tracing::info!(
            mode = %video.mode,
            profile = ?video.profile,
            level = ?video.level,
            ?audio,
            "miracast: formats picked"
        );

        let local_ip = rtsp.local_addr().ip();
        let url = format!("rtsp://{local_ip}/wfd1.0/streamid=0");
        let mut chosen =
            ParamBody::default().with("wfd_video_formats", VideoFormats::chosen(video));
        if let Some(audio) = audio {
            chosen = chosen.with("wfd_audio_codecs", audio.format());
        }
        let chosen = chosen
            .with("wfd_presentation_URL", PresentationUrl::primary(url))
            .with("wfd_client_rtp_ports", rtp_ports);
        let m4 = Request::new(Method::SetParameter, WFD_URI).with_body_params(chosen.encode());
        let response = WfdError::within(
            "M4 SET_PARAMETER",
            STEP_TIMEOUT,
            rtsp.request_with(m4, answer),
        )
        .await?;
        WfdError::accepted("M4 SET_PARAMETER", response)?;

        let trigger = ParamBody::default().with("wfd_trigger_method", TriggerMethod::Setup);
        let m5 = Request::new(Method::SetParameter, WFD_URI).with_body_params(trigger.encode());
        let response =
            WfdError::within("M5 trigger", STEP_TIMEOUT, rtsp.request_with(m5, answer)).await?;
        WfdError::accepted("M5 trigger", response)?;

        let m6 = WfdError::within(
            "M6 SETUP",
            STEP_TIMEOUT,
            rtsp.read_request_of(Method::Setup, answer),
        )
        .await?;
        let wanted: Transport = m6
            .headers
            .get("transport")
            .unwrap_or_default()
            .parse()
            .map_err(|source| WfdError::Rtsp {
                step: "M6 SETUP",
                source,
            })?;
        let (socket, rtcp) = bind_media_sockets(
            local_ip,
            wanted.client_port.rtcp.is_some(),
            config.port_range,
        )
        .await
        .map_err(|source| WfdError::Io {
            step: "binding the RTP socket",
            source,
        })?;
        let io = |source| WfdError::Io {
            step: "M6 SETUP",
            source,
        };
        let server_rtp = socket.local_addr().map_err(io)?.port();
        let server_rtcp = match &rtcp {
            Some(rtcp) => Some(rtcp.local_addr().map_err(io)?.port()),
            None => None,
        };
        socket
            .connect(SocketAddr::new(
                rtsp.peer_addr().ip(),
                wanted.client_port.rtp,
            ))
            .await
            .map_err(io)?;
        let reports = match (rtcp, wanted.client_port.rtcp) {
            (Some(rtcp), Some(port)) => {
                rtcp.connect(SocketAddr::new(rtsp.peer_addr().ip(), port))
                    .await
                    .map_err(io)?;
                Some(Reports {
                    socket: rtcp,
                    due: Instant::now(),
                })
            }
            _ => None,
        };
        let session_id = format!("{:08X}", rand::random::<u32>());
        let transport = Transport {
            client_port: wanted.client_port,
            server_port: Some(PortPair {
                rtp: server_rtp,
                rtcp: server_rtcp,
            }),
        };
        let setup_answer = Response::ok()
            .with_header(
                "session",
                format!("{session_id};timeout={}", SESSION_TIMEOUT.as_secs()),
            )
            .with_header("transport", transport.to_string());
        WfdError::within("M6 SETUP", STEP_TIMEOUT, rtsp.reply(&m6, setup_answer)).await?;

        let m7 = WfdError::within(
            "M7 PLAY",
            STEP_TIMEOUT,
            rtsp.read_request_of(Method::Play, answer),
        )
        .await?;
        let play_answer = Response::ok()
            .with_header("session", session_id.clone())
            .with_header("range", "npt=now-");
        WfdError::within("M7 PLAY", STEP_TIMEOUT, rtsp.reply(&m7, play_answer)).await?;

        let media = Media {
            socket,
            reports,
            muxer: MpegTsMuxer::new(audio.map(|audio| match audio {
                AudioChoice::Aac => AudioStreamKind::AacAdts,
                AudioChoice::Lpcm => AudioStreamKind::Lpcm,
            })),
            packer: MpegTsRtpPacker::new(),
            audio,
            origin_us: None,
            warned_audio_format: false,
        };
        Ok((Negotiated { video, audio }, media, session_id))
    }
}

/// Binds the RTP socket and, when the sink wants RTCP, the port above
/// it: both inside `ports` when a range is given, on free ports
/// otherwise.
async fn bind_media_sockets(
    local_ip: IpAddr,
    with_rtcp: bool,
    ports: Option<(u16, u16)>,
) -> std::io::Result<(UdpSocket, Option<UdpSocket>)> {
    const ATTEMPTS: usize = 16;
    // With RTCP the last port of a range is left for it.
    let candidates: Box<dyn Iterator<Item = u16> + Send> = match ports {
        Some((first, last)) => Box::new(first..=last.saturating_sub(u16::from(with_rtcp))),
        None => Box::new(std::iter::repeat_n(0, ATTEMPTS)),
    };
    let mut last_error = None;
    for port in candidates {
        let rtp = match UdpSocket::bind(SocketAddr::new(local_ip, port)).await {
            Ok(rtp) => rtp,
            Err(error) if ports.is_some() => {
                last_error = Some(error);
                continue;
            }
            Err(error) => return Err(error),
        };
        if !with_rtcp {
            return Ok((rtp, None));
        }
        // RTCP sits on the port right above RTP, which may be taken.
        let Some(rtcp_port) = rtp.local_addr()?.port().checked_add(1) else {
            continue;
        };
        match UdpSocket::bind(SocketAddr::new(local_ip, rtcp_port)).await {
            Ok(rtcp) => return Ok((rtp, Some(rtcp))),
            Err(error) => last_error = Some(error),
        }
    }
    Err(last_error.unwrap_or_else(|| std::io::ErrorKind::AddrInUse.into()))
}

/// Listens where sinks expect a source's RTSP server. Over the LAN the
/// port is announced, so any free one will do when 7236 is taken.
async fn bind_rtsp_listener(fixed_port: bool) -> std::io::Result<TcpListener> {
    let any = IpAddr::V4(Ipv4Addr::UNSPECIFIED);
    match TcpListener::bind(SocketAddr::new(any, WFD_RTSP_PORT)).await {
        Ok(listener) => Ok(listener),
        Err(error) if fixed_port => Err(error),
        Err(error) => {
            tracing::debug!(%error, "miracast: port {WFD_RTSP_PORT} taken, using a free one");
            TcpListener::bind(SocketAddr::new(any, 0)).await
        }
    }
}

/// Tells the sink's connection to the RTSP listener from anyone else's.
/// The listener is open to every network the host is on, and whoever
/// gets the control connection gets the screen.
#[derive(Debug, Clone)]
enum SinkGate {
    /// The sink is the other member of the Wi-Fi Direct group: its
    /// connection arrives on this end's group address and comes from
    /// the group's network. The first alone is not enough, a host on
    /// another network can address a packet to it.
    #[cfg(any(target_os = "linux", test))]
    WithinGroup(ferricast_core::Ipv4Subnet),
    /// The sink is the other end of the Wi-Fi Direct connection, and
    /// Windows names both ends' addresses the moment it forms. The
    /// connection has to be between exactly those two: nothing else on
    /// the sink's network gets in.
    #[cfg(any(target_os = "windows", test))]
    Between(crate::transport::p2p::LinkAddresses),
    /// The sink was found on the network: its connection comes from one
    /// of the addresses it was found at.
    ComesFrom(DeviceAddresses),
}

impl SinkGate {
    #[cfg_attr(
        not(any(target_os = "linux", target_os = "windows", test)),
        expect(
            unused_variables,
            reason = "only a Wi-Fi Direct gate looks at this end's address"
        )
    )]
    fn admits(&self, local: IpAddr, peer: IpAddr) -> bool {
        match self {
            #[cfg(any(target_os = "linux", test))]
            Self::WithinGroup(group) => match (local.to_canonical(), peer.to_canonical()) {
                (IpAddr::V4(local), IpAddr::V4(peer)) => {
                    local == group.addr && peer != local && group.contains(peer)
                }
                (IpAddr::V4(_) | IpAddr::V6(_), IpAddr::V4(_) | IpAddr::V6(_)) => false,
            },
            #[cfg(any(target_os = "windows", test))]
            Self::Between(link) => {
                local.to_canonical() == IpAddr::V4(link.local)
                    && peer.to_canonical() == IpAddr::V4(link.peer)
            }
            Self::ComesFrom(sink) => sink.contains_ip(peer),
        }
    }

    /// The sink's connection; anyone else's is closed and the wait goes
    /// on.
    async fn accept(&self, listener: &TcpListener) -> std::io::Result<(TcpStream, SocketAddr)> {
        loop {
            let (stream, peer) = listener.accept().await?;
            if self.admits(stream.local_addr()?.ip(), peer.ip()) {
                return Ok((stream, peer));
            }
            tracing::warn!(%peer, gate = ?self, "miracast: connection is not the sink's, refused");
        }
    }
}

/// Holds the control connection of a playing session until either side
/// ends it.
async fn run_control(
    reader: RtspReader,
    mut writer: RtspWriter,
    session_id: String,
    shared: Arc<Shared>,
    mut stop: oneshot::Receiver<()>,
) {
    let mut incoming = Incoming::from(reader);
    let mut keepalive = tokio::time::interval_at(
        tokio::time::Instant::now() + KEEPALIVE_INTERVAL,
        KEEPALIVE_INTERVAL,
    );
    let mut unanswered = 0u8;
    loop {
        tokio::select! {
            message = incoming.recv() => match message {
                Some(Ok(Message::Request(request))) => {
                    let teardown = request.method == Method::Teardown;
                    if let Err(error) = writer.reply(&request, shared.answer(&request)).await {
                        shared.end(End::Lost(error.to_string()));
                        break;
                    }
                    if teardown {
                        shared.end(End::SinkStopped("the sink ended the session"));
                        break;
                    }
                }
                // Only keep-alives are outstanding here.
                Some(Ok(Message::Response(_))) => unanswered = 0,
                Some(Err(RtspError::Closed)) | None => {
                    shared.end(End::SinkStopped("the sink closed the control connection"));
                    break;
                }
                Some(Err(error)) => {
                    shared.end(End::Lost(error.to_string()));
                    break;
                }
            },
            _ = keepalive.tick() => {
                if unanswered >= KEEPALIVE_MISSES {
                    shared.end(End::Lost("the sink stopped answering keep-alives".to_owned()));
                    break;
                }
                unanswered += 1;
                let m16 = Request::new(Method::GetParameter, WFD_URI)
                    .with_header("session", session_id.clone());
                if let Err(error) = writer.send_request(m16).await {
                    shared.end(End::Lost(error.to_string()));
                    break;
                }
            }
            _ = &mut stop => {
                teardown(&mut writer, &mut incoming, &session_id, &shared).await;
                break;
            }
        }
    }
}

/// Ends the session from the source's side: the source asks, the sink
/// sends the TEARDOWN.
async fn teardown(
    writer: &mut RtspWriter,
    incoming: &mut Incoming,
    session_id: &str,
    shared: &Shared,
) {
    let trigger = ParamBody::default().with("wfd_trigger_method", TriggerMethod::Teardown);
    let request = Request::new(Method::SetParameter, WFD_URI)
        .with_header("session", session_id)
        .with_body_params(trigger.encode());
    if writer.send_request(request).await.is_err() {
        return;
    }
    let sink_teardown = async {
        while let Some(Ok(message)) = incoming.recv().await {
            let Message::Request(request) = message else {
                continue;
            };
            let done = request.method == Method::Teardown;
            if writer
                .reply(&request, shared.answer(&request))
                .await
                .is_err()
                || done
            {
                break;
            }
        }
    };
    if tokio::time::timeout(TEARDOWN_TIMEOUT, sink_teardown)
        .await
        .is_err()
    {
        tracing::debug!("miracast: sink sent no TEARDOWN, closing anyway");
    }
}

impl CastSession for MiracastSession {
    async fn connect(&mut self, device: &Device) -> Result<ConnectOutcome> {
        let sink = device.addresses.primary();
        let over_p2p = device.metadata.contains_key(PEER_ID_KEY);

        // Listening comes first: a sink dials as soon as it can.
        let listener = bind_rtsp_listener(over_p2p)
            .await
            .map_err(|source| WfdError::Io {
                step: "listening for the sink",
                source,
            })?;
        let rtsp_port = listener.local_addr()?.port();

        #[cfg(any(target_os = "linux", target_os = "windows"))]
        if let Some(peer) = device.metadata.get(PEER_ID_KEY) {
            self.join_p2p_group(peer).await?;
        }
        if !over_p2p {
            let signalling =
                MiceSignalling::announce(sink, &crate::host_name(), rtsp_port, SIGNALLING_TIMEOUT)
                    .await
                    .map_err(WfdError::from)?;
            self.signalling = Some(signalling);
        }

        tracing::info!(%sink, rtsp_port, "miracast: waiting for the sink to connect");
        let gate = self
            .group_gate()
            .unwrap_or_else(|| SinkGate::ComesFrom(device.addresses.clone()));
        let (stream, peer) = tokio::time::timeout(SINK_CONNECT_TIMEOUT, gate.accept(&listener))
            .await
            .map_err(|_| WfdError::Timeout {
                step: "waiting for the sink to connect",
                after: SINK_CONNECT_TIMEOUT,
            })??;
        tracing::info!(%peer, "miracast: sink connected");
        self.rtsp = Some(RtspFramed::new(stream).map_err(|source| WfdError::Rtsp {
            step: "accepting the sink",
            source,
        })?);
        self.shared = Arc::default();
        self.connected = true;
        Ok(ConnectOutcome::Ready)
    }

    async fn setup_stream(&mut self, config: &StreamConfig) -> Result<()> {
        let mut rtsp = self
            .rtsp
            .take()
            .ok_or(WfdError::WrongState("setup_stream"))?;
        let (negotiated, media, session_id) =
            match Self::negotiate(&mut rtsp, &self.shared, config).await {
                Ok(done) => done,
                Err(error) => {
                    self.connected = false;
                    return Err(error.into());
                }
            };
        let (reader, writer) = rtsp.into_split();
        let (stop, stopped) = oneshot::channel();
        self.control = Some(Control {
            stop,
            task: tokio::spawn(run_control(
                reader,
                writer,
                session_id,
                Arc::clone(&self.shared),
                stopped,
            )),
        });
        self.negotiated = Some(negotiated);
        self.media = Some(media);
        Ok(())
    }

    async fn send_frame(&mut self, frame: &EncodedFrame) -> Result<()> {
        let media = self
            .media
            .as_mut()
            .ok_or(WfdError::WrongState("send_frame"))?;
        let stream_time = media.stream_time(frame.timestamp_us);
        let ts = media
            .muxer
            .pack_video(&frame.data, stream_time, frame.is_keyframe);
        media.send(&ts, stream_time).await;
        Ok(())
    }

    async fn send_audio_frame(&mut self, frame: &AudioFrame) -> Result<()> {
        let Some(media) = self.media.as_mut() else {
            return Ok(());
        };
        let stream_time = media.stream_time(frame.timestamp_us);
        let ts = match (media.audio, frame.codec) {
            (Some(AudioChoice::Aac), AudioCodec::Aac) => {
                media.muxer.pack_aac(&frame.data, stream_time)
            }
            (Some(AudioChoice::Lpcm), AudioCodec::Pcm)
                if frame.sample_rate == LPCM_SAMPLE_RATE
                    && frame.channels == u16::from(LPCM_CHANNELS) =>
            {
                media.muxer.pack_lpcm(&frame.data, stream_time)
            }
            (None, _) => return Ok(()),
            (Some(negotiated), _) => {
                if !media.warned_audio_format {
                    media.warned_audio_format = true;
                    tracing::warn!(
                        ?negotiated,
                        codec = ?frame.codec,
                        sample_rate = frame.sample_rate,
                        channels = frame.channels,
                        "miracast: audio is not in the negotiated format, dropping it"
                    );
                }
                return Ok(());
            }
        };
        media.send(&ts, stream_time).await;
        Ok(())
    }

    async fn stop(&mut self) -> Result<()> {
        self.connected = false;
        self.media = None;
        self.rtsp = None;
        if let Some(Control { stop, mut task }) = self.control.take() {
            // The task is gone already when the sink ended the session.
            let _ = stop.send(());
            if tokio::time::timeout(TEARDOWN_TIMEOUT * 2, &mut task)
                .await
                .is_err()
            {
                task.abort();
            }
        }
        if let Some(signalling) = self.signalling.take()
            && let Err(error) = signalling.stop().await
        {
            tracing::debug!(%error, "miracast: STOP_PROJECTION not delivered");
        }
        #[cfg(target_os = "linux")]
        if let Some(WifiDirect { client, joined, .. }) = self.p2p.take()
            && let Err(error) = client.leave(&joined.group).await
        {
            tracing::debug!(%error, "miracast: Wi-Fi Direct group not left");
        }
        #[cfg(target_os = "windows")]
        if let Some(WifiDirect { client, link }) = self.p2p.take() {
            // Dropping the link disconnects from the sink; only then
            // does the host stop advertising as a source.
            drop(link);
            drop(client);
        }
        Ok(())
    }

    fn is_alive(&self) -> bool {
        self.connected && self.shared.end.get().is_none() && !self.link_lost()
    }

    fn end_reason(&self) -> Option<FerricastError> {
        self.shared
            .end
            .get()
            .map(|end| match end {
                End::SinkStopped(reason) => FerricastError::RemoteStopped((*reason).to_owned()),
                End::Lost(reason) => FerricastError::Connection(reason.clone()),
            })
            .or_else(|| {
                self.link_lost().then(|| {
                    FerricastError::Connection("the Wi-Fi Direct connection went down".to_owned())
                })
            })
    }

    fn poll_keyframe_request(&mut self) -> bool {
        self.shared.keyframe_requested.swap(false, Ordering::AcqRel)
    }

    fn preferred_audio_codec(&self) -> AudioCodec {
        match self.negotiated.and_then(|negotiated| negotiated.audio) {
            Some(AudioChoice::Lpcm) => AudioCodec::Pcm,
            Some(AudioChoice::Aac) | None => AudioCodec::Aac,
        }
    }

    fn feeds_adaptive_bitrate(&self) -> bool {
        false
    }

    fn forced_keyframe_interval(&self) -> Option<Duration> {
        // The sink asks for a key frame when it needs one.
        None
    }
}

impl Drop for MiracastSession {
    fn drop(&mut self) {
        if let Some(control) = self.control.take() {
            control.task.abort();
        }
    }
}

/// The Wi-Fi Direct group a session runs over and the IP link on it.
#[cfg(target_os = "linux")]
struct WifiDirect {
    client: crate::transport::linux_p2p::LinuxP2pClient,
    joined: crate::transport::linux_p2p::JoinedGroup,
    link: crate::transport::dhcp::GroupLink,
}

#[cfg(target_os = "linux")]
impl MiracastSession {
    /// Forms the Wi-Fi Direct group with the sink and gets both ends
    /// an address on it, so the sink can reach the RTSP listener.
    async fn join_p2p_group(&mut self, peer_path: &str) -> Result<()> {
        use crate::transport::dhcp::GroupLink;
        use crate::transport::linux_p2p::{LinuxP2pClient, LocalRole};

        let client = LinuxP2pClient::connect(LocalRole::Source)
            .await
            .map_err(|e| FerricastError::Connection(format!("wpa_supplicant: {e}")))?;
        let joined = client
            .connect_peer(peer_path)
            .await
            .map_err(|e| FerricastError::Connection(format!("Wi-Fi Direct group: {e}")))?;
        let link = async {
            let ifname = client
                .resolve_group_ifname(&joined.group.interface_path)
                .await
                .map_err(|e| FerricastError::Connection(format!("Wi-Fi Direct group: {e}")))?;
            client.warn_if_network_manager_owns(&ifname).await;
            GroupLink::bring_up(&ifname, joined.group.role)
                .await
                .map_err(|e| FerricastError::Connection(format!("Wi-Fi Direct link: {e}")))
        };
        match link.await {
            Ok(link) => {
                tracing::info!(local = %link.local(), role = ?joined.group.role, "miracast: Wi-Fi Direct link up");
                self.p2p = Some(WifiDirect {
                    client,
                    joined,
                    link,
                });
                Ok(())
            }
            Err(error) => {
                // A group without a link is of no use to either end.
                if let Err(error) = client.leave(&joined.group).await {
                    tracing::debug!(%error, "miracast: Wi-Fi Direct group not left");
                }
                Err(error)
            }
        }
    }
}

/// The Wi-Fi Direct connection a session runs over.
#[cfg(target_os = "windows")]
struct WifiDirect {
    client: crate::transport::windows_p2p::WindowsP2pClient,
    link: crate::transport::windows_p2p::P2pLink,
}

#[cfg(target_os = "windows")]
impl MiracastSession {
    /// Connects to the sink over Wi-Fi Direct, pairing with it first
    /// when the two never met. Windows hands both ends an address, so
    /// the sink can reach the RTSP listener once this returns.
    async fn join_p2p_group(&mut self, peer: &str) -> Result<()> {
        use crate::transport::p2p::{LocalRole, PairingMode};
        use crate::transport::windows_p2p::WindowsP2pClient;

        let client = WindowsP2pClient::connect(LocalRole::Source)
            .map_err(|e| FerricastError::Connection(e.to_string()))?;
        let link = client
            .connect_peer(peer, &PairingMode::PushButton)
            .await
            .map_err(|e| FerricastError::Connection(e.to_string()))?;
        let addresses = link.addresses();
        tracing::info!(local = %addresses.local, sink = %addresses.peer, "miracast: Wi-Fi Direct link up");
        self.p2p = Some(WifiDirect { client, link });
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[tokio::test]
    async fn media_sockets_stay_inside_the_port_range() {
        let local = IpAddr::V4(Ipv4Addr::LOCALHOST);
        // A pair the system just handed out is free again once dropped.
        let (free, _) = bind_media_sockets(local, true, None).await.unwrap();
        let first = free.local_addr().unwrap().port();
        drop(free);

        let range = Some((first, first + 1));
        let (rtp, rtcp) = bind_media_sockets(local, true, range).await.unwrap();
        assert_eq!(rtp.local_addr().unwrap().port(), first);
        assert_eq!(rtcp.unwrap().local_addr().unwrap().port(), first + 1);
        assert!(bind_media_sockets(local, true, range).await.is_err());
    }
    use ferricast_core::Ipv4Subnet;

    const SINK: IpAddr = IpAddr::V4(Ipv4Addr::new(192, 168, 0, 142));
    const STRANGER: IpAddr = IpAddr::V4(Ipv4Addr::new(192, 168, 0, 77));
    const GROUP: IpAddr = IpAddr::V4(Ipv4Addr::new(192, 168, 49, 1));
    const LAN: IpAddr = IpAddr::V4(Ipv4Addr::new(192, 168, 0, 134));

    fn found_at(ip: IpAddr) -> SinkGate {
        let addresses = DeviceAddresses::ranked([SocketAddr::new(ip, 7250)], &[])
            .expect("a unicast address is usable");
        SinkGate::ComesFrom(addresses)
    }

    #[test]
    fn a_sink_found_on_the_network_is_known_by_its_address() {
        let gate = found_at(SINK);
        assert!(gate.admits(LAN, SINK));
        assert!(!gate.admits(LAN, STRANGER));
    }

    #[test]
    fn a_group_admits_only_its_other_member() {
        let gate = SinkGate::WithinGroup(Ipv4Subnet {
            addr: Ipv4Addr::new(192, 168, 49, 1),
            netmask: Ipv4Addr::new(255, 255, 255, 0),
        });
        assert!(gate.admits(GROUP, IpAddr::V4(Ipv4Addr::new(192, 168, 49, 157))));
        // The same listener is reachable from the LAN too.
        assert!(!gate.admits(LAN, STRANGER));
        // A LAN host that addresses the group's address directly.
        assert!(!gate.admits(GROUP, STRANGER));
        assert!(!gate.admits(GROUP, GROUP));
    }

    #[test]
    fn a_connection_admits_only_its_other_end() {
        let sink = Ipv4Addr::new(192, 168, 137, 23);
        let gate = SinkGate::Between(crate::transport::p2p::LinkAddresses {
            local: Ipv4Addr::new(192, 168, 137, 1),
            peer: sink,
        });
        let local = IpAddr::V4(Ipv4Addr::new(192, 168, 137, 1));
        assert!(gate.admits(local, IpAddr::V4(sink)));
        // A dual-stack listener reports IPv4 peers as mapped addresses.
        assert!(gate.admits(local, IpAddr::V6(sink.to_ipv6_mapped())));
        // Another device on the sink's network.
        assert!(!gate.admits(local, IpAddr::V4(Ipv4Addr::new(192, 168, 137, 24))));
        // The sink's address, arriving over another network.
        assert!(!gate.admits(LAN, IpAddr::V4(sink)));
        assert!(!gate.admits(LAN, STRANGER));
        assert!(!gate.admits(local, local));
    }

    #[tokio::test]
    async fn a_stranger_is_closed_and_the_sink_still_gets_through() {
        let loopback = IpAddr::V4(Ipv4Addr::LOCALHOST);
        let listener = TcpListener::bind(SocketAddr::new(loopback, 0))
            .await
            .unwrap();
        let at = listener.local_addr().unwrap();

        // Nobody is the sink: the connection is dropped, the wait goes on.
        let gate = found_at(SINK);
        let stranger = TcpStream::connect(at).await.unwrap();
        let waited = tokio::time::timeout(Duration::from_millis(200), gate.accept(&listener)).await;
        assert!(waited.is_err(), "a stranger was accepted");
        let mut byte = [0u8; 1];
        let read = tokio::io::AsyncReadExt::read(&mut { stranger }, &mut byte).await;
        assert!(
            matches!(read, Ok(0) | Err(_)),
            "the stranger was kept: {read:?}"
        );

        let gate = found_at(loopback);
        let sink = TcpStream::connect(at).await.unwrap();
        let (_stream, peer) = gate.accept(&listener).await.unwrap();
        assert_eq!(peer, sink.local_addr().unwrap());
    }
}
