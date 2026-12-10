//! `clap`-derived CLI surface for `ferricast-gui`.
//!
//! The binary has four modes of operation; which one runs is
//! determined entirely by what was passed on the command line:
//!
//! 1. **GUI + daemon** (no flags, no subcommand) — open the Freya
//!    window and, on Linux, publish the D-Bus service in the same
//!    process.
//! 2. **Daemon-only** (`--background`) — same daemon, no window.
//! 3. **Client** (any other subcommand, Linux only) — talk to an
//!    already-running daemon over D-Bus. Fails with a clear message if
//!    nothing owns the bus name. These subcommands do not exist on
//!    Windows and macOS, where there is no D-Bus service.
//! 4. **In-process** (`discover`, `cast`) — discovery and a screen cast
//!    run in this process, no daemon: the command-line path on every
//!    platform.

use clap::{Parser, Subcommand};

/// Value `--receiver-name` defaults to when the user does not pass one.
/// `main` uses it as the sentinel that lets the persisted Settings
/// override take over.
pub const DEFAULT_RECEIVER_NAME: &str = "Ferricast";

#[derive(Debug, Parser)]
#[command(
    name = "ferricast-gui",
    version,
    about = "Ferricast — desktop window + D-Bus daemon",
    long_about = "Without arguments, opens the desktop window and, on Linux, publishes the \
                  ferricast D-Bus service (rs.sergioribera.ferricast on the session bus). \
                  Use --background for a headless daemon, `discover` and `cast` to cast \
                  from this process (every platform), or the other subcommands to act as \
                  a client of a running daemon (Linux)."
)]
#[expect(clippy::struct_excessive_bools, reason = "independent clap flags")]
pub struct Cli {
    /// Run as a headless daemon without opening the desktop window.
    #[arg(long)]
    pub background: bool,

    /// Marker appended by the istmo autostart manifest when the OS
    /// launches the app at login. Starts the window hidden to the tray
    /// instead of taking focus. Hidden from `--help` because it is not
    /// meant to be typed by hand.
    #[arg(long, hide = true)]
    pub autostart: bool,

    /// First port in the range that protocol servers (HLS, Cast
    /// Streaming, `AirPlay` streams, the Miracast stream received) may
    /// bind to. Must be paired with --port-max. When omitted the OS
    /// assigns an ephemeral port. Use with --port-max to open a fixed
    /// range, TCP and UDP, in your firewall (NixOS: the flake's module
    /// does it, or `networking.firewall.allowedTCPPortRanges`; ufw,
    /// iptables, the Windows firewall, …). The `FERRICAST_PORT_MIN`
    /// environment variable sets the same when this is omitted. Also
    /// accepted after `cast`.
    #[arg(long, global = true, requires = "port_max", env = "FERRICAST_PORT_MIN")]
    pub port_min: Option<u16>,

    /// Last port (inclusive) in the range. Must be paired with
    /// --port-min and must be ≥ --port-min. `FERRICAST_PORT_MAX` in the
    /// environment sets the same when this is omitted.
    #[arg(long, global = true, requires = "port_min", env = "FERRICAST_PORT_MAX")]
    pub port_max: Option<u16>,

    /// Open the fullscreen receiver screen (name, pairing code, incoming
    /// casts) at start, as Settings · General "Start as receiver" does.
    #[arg(long)]
    pub receive: bool,

    /// Name this machine shows in `AirPlay` menus.
    #[arg(long, default_value = DEFAULT_RECEIVER_NAME)]
    pub receiver_name: String,

    /// `AirPlay` senders must type a 4-digit PIN shown on this machine the
    /// first time they connect.
    #[arg(long)]
    pub airplay_pin: bool,

    /// Do not act as an `AirPlay` receiver. Otherwise it listens on TCP 7000
    /// (control) and 7100 (mirroring), UDP 6000-6001 (audio) and 7011
    /// (timing), which the firewall must let in from the LAN.
    #[arg(long)]
    pub no_airplay_receiver: bool,

    /// Disconnect from the Wi-Fi network while waiting for Miracast
    /// sources over Wi-Fi Direct, and run their group on the freed
    /// interface. For Wi-Fi drivers that cannot hold a second interface
    /// next to the network (mt7925e). Linux only.
    #[cfg(target_os = "linux")]
    #[arg(long)]
    pub miracast_release_wifi: bool,

    /// Do not play the videos `AirPlay` senders hand over by URL (`AirPlay`
    /// video, what apps that cast videos rather than the screen use);
    /// only screen mirroring and audio are offered.
    #[arg(long)]
    pub no_airplay_video: bool,

    /// Device certificate the Chromecast receiver answers Cast device
    /// authentication with, so Chrome and Android accept it: a PEM file
    /// with the device certificate and its intermediates, or the device
    /// certificate alone as DER. Use the certificate of a Cast device you
    /// own; ferricast ships none. Needs --cast-device-key. Wins over the
    /// one chosen in Settings.
    #[arg(
        long,
        value_name = "FILE",
        requires = "cast_device_key",
        env = "FERRICAST_CAST_DEVICE_CERT"
    )]
    pub cast_device_cert: Option<std::path::PathBuf>,

    /// RSA private key of --cast-device-cert (PEM or DER, PKCS#8 or
    /// PKCS#1).
    #[arg(
        long,
        value_name = "FILE",
        requires = "cast_device_cert",
        env = "FERRICAST_CAST_DEVICE_KEY"
    )]
    pub cast_device_key: Option<std::path::PathBuf>,

    /// Cast revocation list (a serialized `CrlBundle`) sent along with
    /// --cast-device-cert. Senders accept the certificate without one.
    #[arg(
        long,
        value_name = "FILE",
        requires = "cast_device_cert",
        env = "FERRICAST_CAST_CRL"
    )]
    pub cast_crl: Option<std::path::PathBuf>,

    /// Which GPU the hardware encoders and decoders run on: `auto` (the
    /// GPU that renders the screen, else a discrete one), `same-as-capture`,
    /// `integrated`, `discrete`, or one GPU by render node
    /// (`/dev/dri/renderD129`) or PCI address (`0000:01:00.0`). The
    /// `FERRICAST_GPU` environment variable sets the same when this is
    /// omitted. On Windows, one adapter by the LUID `--list-gpus` prints
    /// (`luid:000000000000d2f1`). Also accepted after `cast`.
    #[arg(long, global = true, value_name = "PREFERENCE")]
    pub gpu: Option<ferricast::GpuPreference>,

    /// List this machine's GPUs (render node or Windows adapter LUID, PCI
    /// address, vendor, integrated or discrete, the hardware codecs that
    /// run on each) and exit.
    #[arg(long)]
    pub list_gpus: bool,

    #[command(subcommand)]
    pub command: Option<Command>,
}

impl Cli {
    /// The `(first, last)` range of `--port-min` / `--port-max`, as
    /// `StreamManagerBuilder::with_port_range` takes it.
    ///
    /// # Errors
    /// When `--port-max` is below `--port-min`.
    pub fn port_range(&self) -> anyhow::Result<Option<(u16, u16)>> {
        match (self.port_min, self.port_max) {
            (Some(min), Some(max)) if max < min => Err(anyhow::anyhow!(
                "--port-max ({max}) must be ≥ --port-min ({min})"
            )),
            (Some(min), Some(max)) => Ok(Some((min, max))),
            // clap's `requires` lets the two flags come only as a pair.
            _ => Ok(None),
        }
    }
}

#[cfg(target_os = "linux")]
#[derive(Debug, Clone, Copy, clap::ValueEnum, PartialEq, Eq)]
pub enum SourceKind {
    /// Full-screen capture.
    Screen,
    /// Window capture (portal picks the window on Wayland).
    Window,
}

#[derive(Debug, Subcommand)]
pub enum Command {
    /// List devices currently known to the daemon.
    #[cfg(target_os = "linux")]
    List {
        /// Stream new/removed device events instead of exiting after
        /// the initial snapshot.
        #[arg(long)]
        watch: bool,
    },

    /// Start streaming to a device via the running daemon.
    #[cfg(target_os = "linux")]
    Stream {
        /// UUID or case-insensitive device name.
        #[arg(value_name = "DEVICE")]
        device: String,

        /// Capture source. Omit for daemon-chosen default.
        #[arg(long, value_enum)]
        source: Option<SourceKind>,
    },

    /// Stop the active stream on a device.
    #[cfg(target_os = "linux")]
    Stop {
        /// UUID or case-insensitive device name.
        #[arg(value_name = "DEVICE")]
        device: String,
    },

    /// List monitors visible to the daemon.
    #[cfg(target_os = "linux")]
    Monitors {
        /// Stream `MonitorsChanged` events instead of exiting.
        #[arg(long)]
        watch: bool,
    },

    /// List top-level windows visible to the daemon. Same caveats
    /// as `monitors`.
    #[cfg(target_os = "linux")]
    Windows {
        /// Stream `WindowsChanged` events instead of exiting.
        #[arg(long)]
        watch: bool,
    },

    /// Capture a one-shot PNG preview of a monitor or window from
    /// the daemon. Writes to `--output` (or stdout if omitted) so it
    /// composes with `feh -`, `wl-copy`, etc.
    #[cfg(target_os = "linux")]
    Thumb {
        /// What to capture.
        #[arg(value_enum)]
        kind: ThumbKind,
        /// Id from `ferricast-gui monitors` / `windows`.
        #[arg(value_name = "ID")]
        id: String,
        /// Maximum PNG width — aspect ratio is preserved.
        #[arg(long, default_value_t = 640)]
        max_width: u32,
        #[arg(long, default_value_t = 360)]
        max_height: u32,
        /// Write the PNG to this path. Defaults to stdout (binary).
        #[arg(short, long)]
        output: Option<std::path::PathBuf>,
    },

    /// Look for receivers (Chromecast, `AirPlay`) on the LAN for a few
    /// seconds and list them. Runs in this process: no daemon needed, on
    /// every platform.
    Discover {
        /// How long to look.
        #[arg(long, default_value_t = 5)]
        seconds: u64,
    },

    /// Cast a monitor to a receiver from this process (no daemon, every
    /// platform) until Ctrl-C, the receiver stops it, or `--seconds`.
    Cast {
        /// UUID or part of the receiver's name (any case), as
        /// `discover` lists it.
        #[arg(value_name = "DEVICE")]
        device: String,
        /// Monitor id from `monitors` (Linux) or the self-test; the
        /// primary monitor when omitted.
        #[arg(long)]
        monitor: Option<String>,
        /// Send the system sound too.
        #[arg(long)]
        audio: bool,
        /// Stop after this many seconds.
        #[arg(long)]
        seconds: Option<u64>,
        /// How long to look for the receiver.
        #[arg(long, default_value_t = 15)]
        discover_seconds: u64,
    },

    /// Print the D-Bus introspection XML for the daemon's
    /// `Manager1` interface — feed it into `gdbus-codegen`, `pydbus`,
    /// etc.
    #[cfg(target_os = "linux")]
    Introspect,
}

#[cfg(target_os = "linux")]
#[derive(Debug, Clone, Copy, clap::ValueEnum, PartialEq, Eq)]
pub enum ThumbKind {
    Monitor,
    Window,
}

/// Prints [`ferricast::StreamManager::gpus`] for `--list-gpus`.
pub fn print_gpus() {
    let reports = ferricast::StreamManager::gpus();
    if reports.is_empty() {
        println!("no GPU found (DRM render nodes on Linux, DXGI adapters on Windows)");
        return;
    }
    let names = |backends: &[ferricast::BackendId]| {
        if backends.is_empty() {
            "-".to_owned()
        } else {
            backends
                .iter()
                .map(|backend| backend.name())
                .collect::<Vec<_>>()
                .join(",")
        }
    };
    println!("NODE\tPCI\tGPU\tKIND\tENCODE\tDECODE");
    for report in reports {
        let gpu = &report.gpu;
        println!(
            "{}\t{}\t{}\t{}\t{}\t{}",
            gpu.render_node,
            gpu.pci
                .map_or_else(|| "-".to_owned(), |pci| pci.to_string()),
            gpu.label(),
            gpu.kind,
            names(&report.encoders),
            names(&report.decoders),
        );
    }
}

#[cfg(test)]
mod tests {
    use clap::Parser as _;

    use super::{Cli, Command};

    #[test]
    fn cast_takes_the_port_range_after_the_subcommand() {
        let cli = Cli::try_parse_from([
            "ferricast-gui",
            "cast",
            "Living room",
            "--port-min",
            "50000",
            "--port-max",
            "50010",
        ])
        .unwrap();
        assert!(matches!(cli.command, Some(Command::Cast { .. })));
        assert_eq!(cli.port_range().unwrap(), Some((50000, 50010)));
    }

    #[test]
    fn a_reversed_port_range_is_refused() {
        let cli =
            Cli::try_parse_from(["ferricast-gui", "--port-min", "9", "--port-max", "8"]).unwrap();
        assert!(cli.port_range().is_err());
        assert!(Cli::try_parse_from(["ferricast-gui", "cast", "tv", "--port-min", "9"]).is_err());
    }

    #[test]
    fn a_cast_device_certificate_comes_with_its_key() {
        assert!(Cli::try_parse_from(["ferricast-gui", "--cast-device-cert", "d.pem"]).is_err());
        let cli = Cli::try_parse_from([
            "ferricast-gui",
            "--cast-device-cert",
            "d.pem",
            "--cast-device-key",
            "d.key",
        ])
        .unwrap();
        assert_eq!(cli.cast_device_key.as_deref(), Some("d.key".as_ref()));
    }
}
