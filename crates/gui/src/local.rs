//! The `discover` and `cast` subcommands: discovery and a screen cast run
//! in this process, with no daemon and no D-Bus, so they work on every
//! platform (on Windows and macOS there is no session bus to reach a
//! daemon on).

use std::io::BufRead as _;
use std::time::{Duration, Instant};

use ferricast::prelude::*;
use ferricast::{GpuPreference, PairingChallenge, PairingResponse};
use tokio::sync::mpsc;
use uuid::Uuid;

/// The global options `discover` and `cast` take: the ports protocol
/// servers bind (for a firewall rule) and the encoders' GPU.
#[derive(Debug, Default)]
pub struct SenderOptions {
    pub port_range: Option<(u16, u16)>,
    pub gpu: Option<GpuPreference>,
}

/// A manager with the cast senders this build has, and its events.
fn sender_manager(options: &SenderOptions) -> (StreamManager, mpsc::Receiver<ManagerEvent>) {
    // Chromecast's TLS; another provider already installed is fine.
    let _ = rustls::crypto::ring::default_provider().install_default();
    let mut builder = StreamManager::builder();
    if let Some((first, last)) = options.port_range {
        println!("# protocol servers bind ports {first}-{last}");
        builder = builder.with_port_range(first, last);
    }
    if let Some(gpu) = options.gpu.clone() {
        builder = builder.with_gpu(gpu);
    }
    #[cfg(feature = "chromecast")]
    let builder = builder.with_chromecast();
    #[cfg(feature = "airplay")]
    let builder = builder.with_airplay();
    builder.build_with_events()
}

fn print_device(device: &Device) {
    let address = device
        .addresses
        .iter()
        .next()
        .map_or_else(|| "-".to_owned(), |address| address.to_string());
    println!(
        "{}\t{}\t{}\t{}",
        device.id, device.protocol, device.name, address
    );
}

/// Whether `wanted` (a UUID, or part of a name, any case) names `device`.
fn names(device: &Device, wanted: &str) -> bool {
    if let Ok(id) = wanted.parse::<Uuid>() {
        return device.id == id;
    }
    device.name.to_lowercase().contains(&wanted.to_lowercase())
}

/// Lists the receivers found on the LAN within `seconds`.
pub async fn discover(options: &SenderOptions, seconds: u64) -> anyhow::Result<()> {
    let (manager, _events) = sender_manager(options);
    manager.start_discovery().await?;
    println!("# looking for receivers for {seconds} s ...");
    tokio::time::sleep(Duration::from_secs(seconds)).await;
    println!("ID\tPROTOCOL\tNAME\tADDRESS");
    for device in manager.devices().await {
        print_device(&device);
    }
    manager.stop_discovery().await?;
    Ok(())
}

/// What `cast` streams.
pub struct CastRequest {
    pub device: String,
    pub monitor: Option<String>,
    pub audio: bool,
    pub seconds: Option<u64>,
    pub discover_seconds: u64,
}

/// Waits up to `deadline` for a receiver `wanted` names.
async fn find(manager: &StreamManager, wanted: &str, deadline: Duration) -> Option<Device> {
    let start = Instant::now();
    loop {
        if let Some(device) = manager
            .devices()
            .await
            .into_iter()
            .find(|device| names(device, wanted))
        {
            return Some(device);
        }
        if start.elapsed() >= deadline {
            return None;
        }
        tokio::time::sleep(Duration::from_millis(250)).await;
    }
}

/// Answers a pairing prompt from the terminal.
async fn answer(challenge: &PairingChallenge) -> PairingResponse {
    let question = match challenge {
        PairingChallenge::Pin { digits } => {
            format!("type the {digits}-digit PIN the receiver shows")
        }
        PairingChallenge::Credential { rejected: true } => {
            "wrong password; type the receiver's password again".into()
        }
        PairingChallenge::Credential { rejected: false } => "type the receiver's password".into(),
        PairingChallenge::None => return PairingResponse::Confirmed,
    };
    println!("{question} (empty line cancels):");
    let line = tokio::task::spawn_blocking(|| {
        let mut line = String::new();
        std::io::stdin().lock().read_line(&mut line).map(|_| line)
    })
    .await;
    let typed = match line {
        Ok(Ok(line)) => line.trim().to_owned(),
        _ => String::new(),
    };
    match (typed.is_empty(), challenge) {
        (true, _) => PairingResponse::Cancelled,
        (false, PairingChallenge::Pin { .. }) => PairingResponse::Pin(typed),
        (false, _) => PairingResponse::Password(typed),
    }
}

/// Prints the stream's events and answers pairing prompts; returns when
/// the stream to `device_id` ends.
async fn follow(mut events: mpsc::Receiver<ManagerEvent>, device_id: Uuid) {
    while let Some(event) = events.recv().await {
        match event {
            ManagerEvent::StreamStarted { device_name, .. } => {
                println!("# casting to {device_name} (Ctrl-C stops)");
            }
            ManagerEvent::StreamWarning { message, .. } => println!("# warning: {message}"),
            ManagerEvent::StreamReconnecting {
                attempt, reason, ..
            } => println!("# reconnecting (attempt {attempt}): {reason}"),
            ManagerEvent::StreamError {
                device_id: id,
                message,
            } if id == device_id => {
                println!("# stream failed: {message}");
                return;
            }
            ManagerEvent::StreamStopped {
                device_id: id,
                reason,
            } if id == device_id => {
                println!(
                    "# stream stopped{}",
                    reason.map(|r| format!(": {r}")).unwrap_or_default()
                );
                return;
            }
            ManagerEvent::PairingRequired {
                challenge, respond, ..
            } => {
                let response = answer(&challenge).await;
                if let Some(sender) = respond.lock().await.take() {
                    let _ = sender.send(response);
                }
            }
            _ => {}
        }
    }
}

/// Casts a monitor (and, with `audio`, the system sound) to a receiver
/// until Ctrl-C, the receiver stops it, or `seconds` pass.
pub async fn cast(options: &SenderOptions, request: CastRequest) -> anyhow::Result<()> {
    let (manager, events) = sender_manager(options);
    manager.start_discovery().await?;
    println!(
        "# looking for {:?} for up to {} s ...",
        request.device, request.discover_seconds
    );
    let Some(device) = find(
        &manager,
        &request.device,
        Duration::from_secs(request.discover_seconds),
    )
    .await
    else {
        println!("no receiver matches {:?}; found:", request.device);
        for device in manager.devices().await {
            print_device(&device);
        }
        anyhow::bail!("receiver {:?} not found", request.device);
    };
    print_device(&device);
    let config = if request.audio {
        StreamConfig {
            audio: Some(AudioStreamConfig::for_device(
                &device.capabilities,
                AudioMuteHandle::default(),
            )),
            ..StreamConfig::default()
        }
    } else {
        StreamConfig::default()
    };
    let follower = tokio::spawn(follow(events, device.id));
    manager
        .start_stream(
            device.id,
            CaptureSource::FullScreen {
                monitor: request.monitor,
            },
            NativeCapture::new(),
            H264Encoder::default(),
            config,
        )
        .await?;
    let limit = async {
        match request.seconds {
            Some(seconds) => tokio::time::sleep(Duration::from_secs(seconds)).await,
            None => std::future::pending().await,
        }
    };
    tokio::select! {
        _ = tokio::signal::ctrl_c() => println!("# Ctrl-C, stopping"),
        () = limit => println!("# time is up, stopping"),
        _ = follower => {}
    }
    manager.stop_all_streams().await;
    manager.stop_discovery().await?;
    Ok(())
}

/// The source enumerator the window's picker lists from where there is
/// no daemon to ask over D-Bus (see [`install_sources`]).
static SOURCES: std::sync::OnceLock<std::sync::Arc<dyn ferricast::SourceEnumerator>> =
    std::sync::OnceLock::new();

/// Makes the picker list monitors and windows from `enumerator` instead
/// of the daemon.
pub fn install_sources(enumerator: std::sync::Arc<dyn ferricast::SourceEnumerator>) {
    if SOURCES.set(enumerator).is_err() {
        tracing::warn!("in-process source enumerator already installed");
    }
}

/// The enumerator [`install_sources`] installed, if any.
pub fn sources() -> Option<std::sync::Arc<dyn ferricast::SourceEnumerator>> {
    SOURCES.get().cloned()
}

/// Hands the manager's events to the window, which the D-Bus service does
/// where it runs.
pub fn forward_events(
    mut events: mpsc::Receiver<ManagerEvent>,
    window: mpsc::Sender<ManagerEvent>,
) {
    tokio::spawn(async move {
        while let Some(event) = events.recv().await {
            if window.send(event).await.is_err() {
                break;
            }
        }
    });
}
