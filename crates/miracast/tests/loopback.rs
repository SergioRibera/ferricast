//! Source and sink sessions over `127.0.0.1`: against each other, and
//! each against a scripted peer that behaves like the devices in the
//! field.

use std::collections::HashMap;
use std::net::{Ipv4Addr, SocketAddr};
use std::time::{Duration, SystemTime};

use bytes::Bytes;
use tokio::net::{TcpListener, TcpStream, UdpSocket};
use tokio::sync::oneshot;
use uuid::Uuid;

use ferricast_core::{
    AudioCodec, AudioFrame, AudioStreamConfig, CastSession, Codec, ControlSession, Device,
    DeviceAddresses, DeviceCapabilities, EncodedFrame, FerricastError, MediaCommand, MediaPacket,
    MediaPuller, PushedStream, ReceiverProtocol, StreamConfig,
};
use ferricast_miracast::parameters::{ClientRtpPorts, ParamBody, VideoFormats};
use ferricast_miracast::rtcp::Report;
use ferricast_miracast::rtp::MpegTsRtpPacker;
use ferricast_miracast::rtsp::{
    Message, Method, Request, Response, RtspFramed, Transport, WFD_REQUIRE_TAG, options_response,
};
use ferricast_miracast::transport::mice::{MiceCommand, MiceMessage};
use ferricast_miracast::ts::{AudioStreamKind, MpegTsMuxer, TS_PACKET_SIZE};
use ferricast_miracast::{MiracastReceiver, MiracastReceiverControl, MiracastSession};

const LOCALHOST: Ipv4Addr = Ipv4Addr::LOCALHOST;
const WFD_URI: &str = "rtsp://localhost/wfd1.0";
/// Upper bound of any single wait; a healthy run takes milliseconds.
const PATIENCE: Duration = Duration::from_secs(10);

fn init_logging() {
    let _ = tracing_subscriber::fmt()
        .with_env_filter("ferricast_miracast=debug,warn")
        .with_test_writer()
        .try_init();
}

async fn soon<T>(what: &str, wait: impl Future<Output = T>) -> T {
    tokio::time::timeout(PATIENCE, wait)
        .await
        .unwrap_or_else(|_| panic!("timed out waiting for {what}"))
}

fn annex_b(nal_units: &[&[u8]]) -> Bytes {
    let mut out = Vec::new();
    for nal in nal_units {
        out.extend_from_slice(&[0x00, 0x00, 0x00, 0x01]);
        out.extend_from_slice(nal);
    }
    Bytes::from(out)
}

/// AUD, SPS, PPS and an IDR slice. The payloads are stubs: these tests
/// exercise the transport, not a decoder.
fn idr_access_unit() -> Bytes {
    annex_b(&[
        &[0x09, 0x10],
        &[0x67, 0x42, 0x00, 0x1E, 0x8D, 0x68],
        &[0x68, 0xCE, 0x3C, 0x80],
        &[0x65, 0x88, 0x82, 0x00, 0x1F, 0xFF],
    ])
}

fn p_access_unit(index: u8) -> Bytes {
    annex_b(&[&[0x09, 0x30], &[0x41, 0x9A, 0x00, 0x04, index]])
}

fn video_frame(index: u8, is_keyframe: bool) -> EncodedFrame {
    // Wall-clock-like capture times: the session must not put them on
    // the wire as they are.
    let timestamp_us = 1_700_000_000_000_000 + u64::from(index) * 33_333;
    EncodedFrame {
        codec: Codec::H264,
        data: if is_keyframe {
            idr_access_unit()
        } else {
            p_access_unit(index)
        },
        timestamp_us,
        is_keyframe,
        duration_us: Some(33_333),
        pts_dts: (timestamp_us, timestamp_us),
    }
}

/// One AAC-LC 48 kHz stereo ADTS frame with a stub payload.
fn adts_frame() -> Bytes {
    let payload = [0x21u8; 32];
    let len = u16::try_from(7 + payload.len()).unwrap();
    let mut out = vec![
        0xFF,
        0xF1,
        0x4C,
        0x80 | u8::try_from(len >> 11).unwrap(),
        u8::try_from((len >> 3) & 0xFF).unwrap(),
        u8::try_from((len & 0x7) << 5).unwrap() | 0x1F,
        0xFC,
    ];
    out.extend_from_slice(&payload);
    Bytes::from(out)
}

fn audio_frame(index: u8) -> AudioFrame {
    AudioFrame {
        codec: AudioCodec::Aac,
        data: adts_frame(),
        timestamp_us: 1_700_000_000_000_000 + u64::from(index) * 21_333,
        sample_rate: 48_000,
        channels: 2,
    }
}

fn device_at(signalling: SocketAddr) -> Device {
    Device {
        id: Uuid::new_v4(),
        name: "test-sink".into(),
        protocol: "miracast",
        protocol_icon: Bytes::new(),
        addresses: DeviceAddresses::ranked(
            std::iter::once(signalling),
            &ferricast_core::net::local_ipv4_subnets(),
        )
        .expect("loopback is routable"),
        model: None,
        capabilities: DeviceCapabilities::default(),
        metadata: HashMap::new(),
    }
}

fn with_audio() -> StreamConfig {
    StreamConfig {
        audio: Some(AudioStreamConfig::default()),
        ..StreamConfig::default()
    }
}

/// A sink control session bound to a free port, and the address a
/// source signals to.
async fn listening_sink() -> (MiracastReceiverControl, SocketAddr) {
    let sink = MiracastReceiver::new("LoopbackSink", "deadbeef").with_bind_port(0);
    let mut control = sink.create_control().expect("control");
    let port = control.local_addr().await.expect("bind").port();
    (control, SocketAddr::from((LOCALHOST, port)))
}

/// Brings a source and a sink session of this crate up against each
/// other.
async fn connected_pair(
    config: StreamConfig,
) -> (MiracastSession, MiracastReceiverControl, PushedStream) {
    let (mut control, signalling) = listening_sink().await;
    let sink = tokio::spawn(async move {
        let remote = control.accept().await.expect("sink accept");
        (control, remote)
    });

    let mut session = MiracastSession::new();
    soon("source connect", session.connect(&device_at(signalling)))
        .await
        .expect("source connect");
    soon("source setup", session.setup_stream(&config))
        .await
        .expect("setup_stream");

    let (mut control, remote) = soon("sink accept", sink).await.expect("sink task");
    assert_eq!(remote.addr, LOCALHOST);
    assert!(remote.name.is_some(), "the source announces its name");
    let MediaCommand::Push(mut stream) = control.next_command().await.expect("push command") else {
        panic!("expected MediaCommand::Push");
    };
    stream
        .open(ferricast_core::PullSpec {
            url: String::new(),
            headers: HashMap::new(),
        })
        .await
        .expect("push stream open");
    (session, control, stream)
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn session_carries_video_and_audio_and_ends_when_the_source_stops() {
    init_logging();
    let (mut session, mut control, mut stream) = connected_pair(with_audio()).await;

    let info = stream.info().clone();
    let video = info.video.expect("video stream");
    assert_eq!((video.width, video.height), (1920, 1080));
    assert_eq!(info.audio.expect("audio stream").codec, AudioCodec::Aac);
    assert_eq!(session.preferred_audio_codec(), AudioCodec::Aac);

    session.send_frame(&video_frame(0, true)).await.unwrap();
    session.send_audio_frame(&audio_frame(0)).await.unwrap();
    for index in 1..6 {
        session
            .send_frame(&video_frame(index, false))
            .await
            .unwrap();
        session.send_audio_frame(&audio_frame(index)).await.unwrap();
    }

    let mut first_video = None;
    let mut audio_packets = 0;
    let mut video_packets = 0;
    // The last unit of each stream stays in the demuxer until a next
    // one follows it.
    while video_packets < 5 || audio_packets < 5 {
        match soon("media", stream.next()).await.expect("stream.next") {
            MediaPacket::Video(frame) => {
                video_packets += 1;
                first_video.get_or_insert(frame);
            }
            MediaPacket::Audio(frame) => {
                assert_eq!(frame.codec, AudioCodec::Aac);
                audio_packets += 1;
            }
            MediaPacket::Eos => panic!("stream ended early"),
            _ => {}
        }
    }
    let first_video = first_video.expect("video");
    assert!(first_video.is_keyframe);
    let now_us = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .unwrap()
        .as_micros();
    assert!(
        now_us.abs_diff(u128::from(first_video.timestamp_us)) < 10_000_000,
        "live media is stamped on the wall clock, got {}",
        first_video.timestamp_us
    );

    assert!(session.is_alive());
    assert!(control.is_alive());
    soon("source stop", session.stop()).await.unwrap();
    let end = soon("sink end", control.next_command()).await;
    assert!(matches!(end, Err(FerricastError::RemoteStopped(_))));
    assert!(!control.is_alive());
    control.close().await.unwrap();
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn sink_asks_for_a_key_frame_when_the_stream_starts_without_one() {
    init_logging();
    let (mut session, mut control, _stream) = connected_pair(StreamConfig::default()).await;

    assert!(!session.poll_keyframe_request());
    soon("key frame request", async {
        let mut index = 1;
        while !session.poll_keyframe_request() {
            session
                .send_frame(&video_frame(index, false))
                .await
                .unwrap();
            index = index.wrapping_add(1);
            tokio::time::sleep(Duration::from_millis(20)).await;
        }
    })
    .await;

    session.stop().await.unwrap();
    control.close().await.unwrap();
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn closing_the_sink_ends_the_source_session() {
    init_logging();
    let (mut session, mut control, _stream) = connected_pair(StreamConfig::default()).await;

    soon("sink close", control.close()).await.unwrap();
    soon("source notices", async {
        while session.is_alive() {
            tokio::time::sleep(Duration::from_millis(20)).await;
        }
    })
    .await;
    assert!(matches!(
        session.end_reason(),
        Some(FerricastError::RemoteStopped(_))
    ));
    session.stop().await.unwrap();
}

fn params(message: &[u8]) -> ParamBody {
    ParamBody::decode(&String::from_utf8_lossy(message))
}

async fn exchange(rtsp: &mut RtspFramed, request: Request) -> Response {
    let response = soon(
        "response",
        rtsp.request_with(request, |_| Response::not_implemented()),
    )
    .await
    .expect("exchange");
    assert_eq!(response.status, 200, "{}", response.reason);
    response
}

async fn next_request(rtsp: &mut RtspFramed, method: Method) -> Request {
    soon(
        "request",
        rtsp.read_request_of(method, |_| Response::not_implemented()),
    )
    .await
    .expect("request")
}

/// What a Windows receiver answers to M3: two RTP ports asked for in
/// SETUP, and LPCM listed before AAC.
const WINDOWS_SINK_CAPABILITIES: &str = "\
wfd_video_formats: 00 00 02 04 0001FFFF 3FFFFFFF 00000FFF 00 0000 0000 00 none none\r\n\
wfd_audio_codecs: LPCM 00000003 00, AAC 00000001 00\r\n\
wfd_client_rtp_ports: RTP/AVP/UDP;unicast 50000 0 mode=play\r\n";

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn source_sets_up_a_sink_that_wants_rtcp_and_tears_it_down() {
    init_logging();
    let signalling = TcpListener::bind((LOCALHOST, 0)).await.unwrap();
    let signalling_addr = signalling.local_addr().unwrap();
    let (rtp, rtcp) = port_pair().await;
    let rtp_port = rtp.local_addr().unwrap().port();
    let (idr_sent, idr_seen) = oneshot::channel();

    let sink = tokio::spawn(async move {
        let (mut mice, source) = signalling.accept().await.unwrap();
        let ready = MiceMessage::read_from(&mut mice).await.unwrap();
        assert_eq!(ready.command, MiceCommand::SourceReady);
        let rtsp_port = ready.rtsp_port().unwrap();
        let stream = TcpStream::connect((source.ip(), rtsp_port)).await.unwrap();
        let mut rtsp = RtspFramed::new(stream).unwrap();

        let m1 = next_request(&mut rtsp, Method::Options).await;
        assert_eq!(m1.headers.get("require"), Some(WFD_REQUIRE_TAG));
        rtsp.reply(
            &m1,
            options_response(&[WFD_REQUIRE_TAG, "GET_PARAMETER", "SET_PARAMETER"]),
        )
        .await
        .unwrap();

        let m2 = Request::new(Method::Options, "*").with_header("require", WFD_REQUIRE_TAG);
        let public = exchange(&mut rtsp, m2).await;
        let public = public.headers.get("public").unwrap_or_default();
        for method in [
            WFD_REQUIRE_TAG,
            "SETUP",
            "PLAY",
            "TEARDOWN",
            "GET_PARAMETER",
        ] {
            assert!(public.contains(method), "{method} missing from `{public}`");
        }

        let m3 = next_request(&mut rtsp, Method::GetParameter).await;
        let asked = params(&m3.body);
        for name in [
            "wfd_video_formats",
            "wfd_audio_codecs",
            "wfd_client_rtp_ports",
        ] {
            assert!(asked.contains(name), "M3 does not ask for {name}");
        }
        rtsp.reply(
            &m3,
            Response::ok().with_body_params(WINDOWS_SINK_CAPABILITIES),
        )
        .await
        .unwrap();

        let m4 = next_request(&mut rtsp, Method::SetParameter).await;
        let set = params(&m4.body);
        let video: VideoFormats = set.parsed("wfd_video_formats").unwrap().unwrap();
        let mode = video.first_mode().expect("one mode set");
        // 1080p60 needs level 4.2; this sink stops at 4.
        assert_eq!((mode.width, mode.height, mode.fps), (1920, 1080, 30));
        assert_eq!(set.value("wfd_audio_codecs"), Some("AAC 00000001 00"));
        assert_eq!(
            set.value("wfd_presentation_URL"),
            Some("rtsp://127.0.0.1/wfd1.0/streamid=0 none")
        );
        let ports: ClientRtpPorts = set.parsed("wfd_client_rtp_ports").unwrap().unwrap();
        assert_eq!(ports.rtp_port0, 50000);
        assert!(!set.contains("wfd_content_protection"));
        rtsp.reply(&m4, Response::ok()).await.unwrap();

        let m5 = next_request(&mut rtsp, Method::SetParameter).await;
        assert_eq!(params(&m5.body).value("wfd_trigger_method"), Some("SETUP"));
        rtsp.reply(&m5, Response::ok()).await.unwrap();

        let url = "rtsp://127.0.0.1/wfd1.0/streamid=0";
        let m6 = Request::new(Method::Setup, url).with_header(
            "transport",
            format!(
                "RTP/AVP/UDP;unicast;client_port={rtp_port}-{}",
                rtp_port + 1
            ),
        );
        let setup = exchange(&mut rtsp, m6).await;
        let transport: Transport = setup.headers.get("transport").unwrap().parse().unwrap();
        let server = transport.server_port.expect("server_port");
        assert_eq!(server.rtcp, Some(server.rtp + 1));
        assert_eq!(
            setup.headers.session_timeout(),
            Some(Duration::from_secs(30))
        );
        let session = setup.headers.session().unwrap().to_owned();

        let m7 = Request::new(Method::Play, url).with_header("session", session.clone());
        exchange(&mut rtsp, m7).await;

        let mut datagram = [0u8; 2048];
        let (len, from) = soon("RTP", rtp.recv_from(&mut datagram)).await.unwrap();
        assert_eq!(from.port(), server.rtp);
        assert_eq!(datagram[1] & 0x7F, 33, "payload type");
        assert_eq!((len - 12) % TS_PACKET_SIZE, 0);
        assert_eq!(datagram[12], 0x47, "TS sync byte");

        // The first sender report leaves with the first media, and
        // the source takes the sink's reports where it sends its own.
        let (len, from) = soon("RTCP", rtcp.recv_from(&mut datagram)).await.unwrap();
        assert_eq!(from.port(), server.rtp + 1);
        let reports = Report::parse_compound(&datagram[..len]);
        let [Report::Sender { report, reception }] = reports.as_slice() else {
            panic!("expected one sender report, got {reports:?}");
        };
        assert!(report.packets > 0 && report.octets > 0);
        assert!(reception.is_empty());
        let answer = Report::Receiver {
            ssrc: 1,
            reception: Vec::new(),
        };
        rtcp.send_to(&answer.encode("scripted-sink"), from)
            .await
            .unwrap();

        let idr = Request::new(Method::SetParameter, WFD_URI)
            .with_header("session", session)
            .with_body_params("wfd_idr_request\r\n");
        exchange(&mut rtsp, idr).await;
        idr_sent.send(()).unwrap();

        // The source ends a session by asking the sink to.
        let trigger = next_request(&mut rtsp, Method::SetParameter).await;
        assert_eq!(
            params(&trigger.body).value("wfd_trigger_method"),
            Some("TEARDOWN")
        );
        rtsp.reply(&trigger, Response::ok()).await.unwrap();
        exchange(&mut rtsp, Request::new(Method::Teardown, url)).await;

        let stop = MiceMessage::read_from(&mut mice).await.unwrap();
        assert_eq!(stop.command, MiceCommand::StopProjection);
    });

    let mut session = MiracastSession::new();
    soon("connect", session.connect(&device_at(signalling_addr)))
        .await
        .expect("connect");
    soon("setup", session.setup_stream(&with_audio()))
        .await
        .expect("setup_stream");
    assert_eq!(session.preferred_audio_codec(), AudioCodec::Aac);
    session.send_frame(&video_frame(0, true)).await.unwrap();

    soon("IDR request", idr_seen).await.unwrap();
    assert!(session.poll_keyframe_request());
    assert!(!session.poll_keyframe_request());

    soon("stop", session.stop()).await.unwrap();
    soon("scripted sink", sink).await.expect("scripted sink");
}

/// What an Android source asks in M3, vendor extensions included.
const ANDROID_SOURCE_QUESTIONS: &[&str] = &[
    "wfd_content_protection",
    "wfd_video_formats",
    "wfd_audio_codecs",
    "wfd_client_rtp_ports",
    "wfd_uibc_capability",
    "wfd_standby_resume_capability",
    "wfd_display_edid",
    "wfd_coupled_sink",
    "wfd_connector_type",
    "wfd_idr_request_capability",
    "microsoft_latency_management_capability",
    "intel_sink_version",
];

/// An RTP socket with a second one on the port above it, where RTCP
/// goes.
async fn port_pair() -> (UdpSocket, UdpSocket) {
    loop {
        let rtp = UdpSocket::bind((LOCALHOST, 0)).await.unwrap();
        let above = rtp.local_addr().unwrap().port().checked_add(1);
        if let Some(port) = above
            && let Ok(rtcp) = UdpSocket::bind((LOCALHOST, port)).await
        {
            return (rtp, rtcp);
        }
    }
}

/// Sends one unit as the source would: packed into RTP, flushed at
/// its end.
async fn send_unit(rtp: &UdpSocket, packer: &mut MpegTsRtpPacker, ts: &[u8], time: u32) {
    let mut datagrams = Vec::new();
    for packet in ts.chunks_exact(TS_PACKET_SIZE) {
        datagrams.extend(packer.push_ts(packet, time));
    }
    datagrams.extend(packer.flush(time));
    for datagram in datagrams {
        rtp.send(&datagram).await.unwrap();
    }
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn sink_answers_a_source_that_asks_for_everything_and_plays_lpcm() {
    init_logging();
    let (mut control, signalling) = listening_sink().await;
    let rtsp_listener = TcpListener::bind((LOCALHOST, 0)).await.unwrap();
    let rtsp_port = rtsp_listener.local_addr().unwrap().port();
    let source_id = [7u8; 16];

    let source = tokio::spawn(async move {
        let mut mice = TcpStream::connect(signalling).await.unwrap();
        MiceMessage::source_ready("Pixel", rtsp_port, source_id)
            .write_to(&mut mice)
            .await
            .unwrap();
        let (stream, _) = soon("sink connects", rtsp_listener.accept()).await.unwrap();
        let mut rtsp = RtspFramed::new(stream).unwrap();

        let m1 = Request::new(Method::Options, "*").with_header("require", WFD_REQUIRE_TAG);
        let public = exchange(&mut rtsp, m1).await;
        assert!(
            public
                .headers
                .get("public")
                .unwrap_or_default()
                .contains(WFD_REQUIRE_TAG)
        );
        let m2 = next_request(&mut rtsp, Method::Options).await;
        assert_eq!(m2.headers.get("require"), Some(WFD_REQUIRE_TAG));
        rtsp.reply(
            &m2,
            options_response(&[
                WFD_REQUIRE_TAG,
                "SETUP",
                "TEARDOWN",
                "PLAY",
                "PAUSE",
                "GET_PARAMETER",
                "SET_PARAMETER",
            ]),
        )
        .await
        .unwrap();

        let questions = ANDROID_SOURCE_QUESTIONS
            .iter()
            .fold(ParamBody::default(), |body, name| body.asking(name));
        let m3 = Request::new(Method::GetParameter, WFD_URI).with_body_params(questions.encode());
        let capabilities = params(&exchange(&mut rtsp, m3).await.body);
        for name in ANDROID_SOURCE_QUESTIONS {
            assert!(capabilities.contains(name), "no answer for {name}");
        }
        assert_eq!(capabilities.value("wfd_content_protection"), Some("none"));
        assert_eq!(capabilities.value("intel_sink_version"), Some("none"));
        assert_eq!(capabilities.value("wfd_idr_request_capability"), Some("1"));
        let video: VideoFormats = capabilities.parsed("wfd_video_formats").unwrap().unwrap();
        assert!(video.choose(1920, 1080, 30).is_some());
        let ports: ClientRtpPorts = capabilities
            .parsed("wfd_client_rtp_ports")
            .unwrap()
            .unwrap();

        // CEA mode 7: 1920x1080p30, Constrained Baseline, level 4.
        let url = "rtsp://127.0.0.1/wfd1.0/streamid=0";
        let m4 = ParamBody::default()
            .with(
                "wfd_video_formats",
                "00 00 01 04 00000080 00000000 00000000 00 0000 0000 00 none none",
            )
            .with("wfd_audio_codecs", "LPCM 00000002 00")
            .with("wfd_presentation_URL", format!("{url} none"))
            .with("wfd_client_rtp_ports", ports);
        let m4 = Request::new(Method::SetParameter, WFD_URI).with_body_params(m4.encode());
        exchange(&mut rtsp, m4).await;
        let m5 = Request::new(Method::SetParameter, WFD_URI)
            .with_body_params("wfd_trigger_method: SETUP\r\n");
        exchange(&mut rtsp, m5).await;

        let m6 = next_request(&mut rtsp, Method::Setup).await;
        assert_eq!(m6.uri, url);
        let transport: Transport = m6.headers.get("transport").unwrap().parse().unwrap();
        assert_eq!(transport.client_port.rtp, ports.rtp_port0);
        let (rtp, rtcp) = port_pair().await;
        rtp.connect((LOCALHOST, transport.client_port.rtp))
            .await
            .unwrap();
        rtsp.reply(
            &m6,
            Response::ok()
                .with_header("session", "6B8B4567;timeout=30")
                .with_header(
                    "transport",
                    format!(
                        "{transport};server_port={}-{}",
                        rtp.local_addr().unwrap().port(),
                        rtcp.local_addr().unwrap().port()
                    ),
                ),
        )
        .await
        .unwrap();
        let m7 = next_request(&mut rtsp, Method::Play).await;
        assert_eq!(m7.headers.session(), Some("6B8B4567"));
        rtsp.reply(&m7, Response::ok()).await.unwrap();

        // A stream that starts mid-GOP makes the sink ask for a key
        // frame.
        let mut muxer = MpegTsMuxer::new(Some(AudioStreamKind::Lpcm));
        let mut packer = MpegTsRtpPacker::new();
        // A unit leaves the demuxer when the next one starts.
        for time in [90_000u32, 91_500] {
            let ts = muxer.pack_video(&p_access_unit(1), u64::from(time), false);
            send_unit(&rtp, &mut packer, &ts, time).await;
        }
        let idr_request = next_request(&mut rtsp, Method::SetParameter).await;
        assert!(params(&idr_request.body).contains("wfd_idr_request"));
        rtsp.reply(&idr_request, Response::ok()).await.unwrap();

        for index in 0..4u32 {
            let time = 93_000 + index * 3000;
            let access_unit = if index == 0 {
                idr_access_unit()
            } else {
                p_access_unit(2)
            };
            let ts = muxer.pack_video(&access_unit, u64::from(time), index == 0);
            send_unit(&rtp, &mut packer, &ts, time).await;
            let ts = muxer.pack_lpcm(&[0u8; 1920], u64::from(time));
            send_unit(&rtp, &mut packer, &ts, time).await;
        }

        // The sink reports on the stream to the port named in the
        // answer to its SETUP, and echoes the sender report it got.
        let sent = packer.sender_report(SystemTime::now(), 105_000);
        let sender_report = Report::Sender {
            report: sent,
            reception: Vec::new(),
        };
        rtcp.send_to(
            &sender_report.encode("scripted-source"),
            (LOCALHOST, transport.client_port.rtp + 1),
        )
        .await
        .unwrap();
        // A report that left before the sender report reached the
        // sink does not echo it yet; the next one does.
        let mut datagram = [0u8; 1500];
        loop {
            let (len, _) = soon("receiver report", rtcp.recv_from(&mut datagram))
                .await
                .unwrap();
            let reports = Report::parse_compound(&datagram[..len]);
            let [Report::Receiver { reception, .. }] = reports.as_slice() else {
                panic!("expected one receiver report, got {reports:?}");
            };
            assert_eq!(reception.len(), 1);
            assert_eq!(reception[0].source, sent.ssrc);
            assert_eq!(reception[0].lost, 0);
            if reception[0].last_sender_report == sent.ntp.middle() {
                break;
            }
        }
        (rtsp, mice, url)
    });

    let remote = soon("accept", control.accept()).await.expect("accept");
    assert_eq!(remote.name.as_deref(), Some("Pixel"));
    assert_eq!(remote.id, Uuid::from_bytes(source_id));
    let MediaCommand::Push(mut stream) = control.next_command().await.unwrap() else {
        panic!("expected MediaCommand::Push");
    };
    let info = stream.info().clone();
    let video = info.video.expect("video");
    assert_eq!((video.width, video.height, video.fps), (1920, 1080, 30));
    assert_eq!(info.audio.expect("audio").codec, AudioCodec::Pcm);

    let (mut rtsp, _mice, url) = soon("scripted source", source).await.expect("source");
    stream
        .open(ferricast_core::PullSpec {
            url: String::new(),
            headers: HashMap::new(),
        })
        .await
        .unwrap();
    let mut saw_audio = false;
    let mut first_video = None;
    while !saw_audio || first_video.is_none() {
        match soon("media", stream.next()).await.unwrap() {
            MediaPacket::Video(frame) => {
                first_video.get_or_insert(frame);
            }
            MediaPacket::Audio(frame) => {
                assert_eq!(frame.codec, AudioCodec::Pcm);
                assert_eq!(frame.data.len(), 1920);
                saw_audio = true;
            }
            MediaPacket::Eos => panic!("stream ended early"),
            _ => {}
        }
    }
    assert!(
        first_video.expect("video").is_keyframe,
        "frames before the first key frame are not played"
    );

    // The source ends the session with a trigger; the sink then sends
    // the TEARDOWN.
    let trigger = Request::new(Method::SetParameter, WFD_URI)
        .with_body_params("wfd_trigger_method: TEARDOWN\r\n");
    rtsp.send_request(trigger).await.unwrap();
    let teardown = soon("TEARDOWN", async {
        loop {
            if let Message::Request(request) = rtsp.read_message().await.unwrap()
                && request.method == Method::Teardown
            {
                break request;
            }
        }
    })
    .await;
    assert_eq!(teardown.uri, url);
    assert_eq!(teardown.headers.session(), Some("6B8B4567"));
    rtsp.reply(&teardown, Response::ok()).await.unwrap();

    let end = soon("end", control.next_command()).await;
    assert!(matches!(end, Err(FerricastError::RemoteStopped(_))));
    control.close().await.unwrap();
}
