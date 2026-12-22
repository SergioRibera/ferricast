//! Reads where each permission stands on this machine. Nothing here
//! prompts or changes the system: it asks the capture plugin, and runs
//! read-only commands (`systemctl is-active`, `firewall-cmd --list-*`,
//! `socketfilterfw --get*`, `Get-NetFirewall*`, `pactl`) where the OS
//! has no API for it.

use std::borrow::Cow;
use std::process::Command;

use ferricast::capture::status::{
    AccessScope, AccessStatus, Availability, BackendId, BackendStatus,
};

use super::matrix::{Action, CardCopy, Cta, Grant, Platform};
use crate::state::SettingsTab;

/// TCP ports ferricast listens on with a fixed number (`nix/ports.nix`).
pub const TCP_PORTS: [u16; 5] = [7000, 7100, 7236, 7250, 8009];
/// UDP ports ferricast listens on with a fixed number (`nix/ports.nix`).
pub const UDP_PORTS: [u16; 4] = [5353, 6000, 6001, 7011];

/// The rows, in display order.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum Kind {
    ScreenCapture,
    AudioLoopback,
    Discovery,
    Firewall,
    ReceiverAdvertise,
    WifiDirect,
}

impl Kind {
    pub const ALL: [Self; 6] = [
        Self::ScreenCapture,
        Self::AudioLoopback,
        Self::Discovery,
        Self::Firewall,
        Self::ReceiverAdvertise,
        Self::WifiDirect,
    ];

    /// Whether the row exists on `platform`: Wi-Fi Direct is asked of
    /// the supplicant on Linux only (Windows has no gate to read, macOS no
    /// Wi-Fi Direct at all).
    #[must_use]
    pub fn applies(self, platform: Platform) -> bool {
        self != Self::WifiDirect || platform == Platform::Linux
    }

    pub fn title(self) -> &'static str {
        match self {
            Self::ScreenCapture => "Screen capture",
            Self::AudioLoopback => "Audio loopback",
            Self::Discovery => "Network discovery",
            Self::Firewall if Platform::current() == Platform::Windows => {
                "Firewall · Private + Public"
            }
            Self::Firewall => "Firewall",
            Self::ReceiverAdvertise => "Receiver advertise",
            Self::WifiDirect => "Wi-Fi Direct",
        }
    }
}

/// One row: its line, its state and the card it opens.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Report {
    pub kind: Kind,
    pub sub: String,
    pub card: CardCopy,
    /// The row's button label when the permission is not granted.
    pub button: &'static str,
}

/// What the window already knows, for the rows that depend on it.
#[derive(Clone, Debug, Default)]
pub struct Known {
    pub devices_seen: usize,
    pub interfaces: Vec<String>,
    pub receivers: Vec<&'static str>,
    pub name: String,
}

/// Wi-Fi Direct through `wpa_supplicant`, as far as this user reaches it.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum WifiDirect {
    /// The supplicant answers and runs `ifname`, which can do P2P.
    Ready { ifname: String },
    /// The supplicant answers but no interface of it does P2P.
    NoRadio,
    /// The bus policy keeps this user out. `policy`: ferricast's policy
    /// is installed; `member`: the user is in its group (a login made
    /// before joining does not carry it yet).
    Denied { policy: bool, member: bool },
    /// No supplicant on the system bus (iwd, or no Wi-Fi).
    NotRunning,
    /// The system bus failed otherwise.
    Unreachable(String),
}

/// The group ferricast's D-Bus policy lets drive the supplicant.
#[cfg(target_os = "linux")]
use ferricast::miracast::SUPPLICANT_GROUP;
#[cfg(not(target_os = "linux"))]
const SUPPLICANT_GROUP: &str = "ferricast";

/// Where the packages and the NixOS module put that policy.
const SUPPLICANT_POLICY_PATHS: [&str; 3] = [
    "/usr/share/dbus-1/system.d/ferricast-wpa_supplicant.conf",
    "/etc/dbus-1/system.d/ferricast-wpa_supplicant.conf",
    "/run/current-system/sw/share/dbus-1/system.d/ferricast-wpa_supplicant.conf",
];

/// The policy itself (`nix/wpa-supplicant-policy.nix`), for installs
/// that do not carry it (the `AppImage` and the tarball).
const SUPPLICANT_POLICY: &str = r#"<!DOCTYPE busconfig PUBLIC "-//freedesktop//DTD D-BUS Bus Configuration 1.0//EN"
 "http://www.freedesktop.org/standards/dbus/1.0/busconfig.dtd">
<busconfig>
  <policy group="ferricast">
    <allow send_destination="fi.w1.wpa_supplicant1"/>
    <allow receive_sender="fi.w1.wpa_supplicant1" receive_type="signal"/>
  </policy>
</busconfig>"#;

/// Ask the supplicant whether this user may drive Wi-Fi Direct; `None`
/// where the row does not apply.
#[cfg(target_os = "linux")]
pub async fn wifi_direct() -> Option<WifiDirect> {
    use ferricast::miracast::SupplicantAccess;
    Some(match SupplicantAccess::probe().await {
        SupplicantAccess::Ready { ifname } => WifiDirect::Ready { ifname },
        SupplicantAccess::NoP2pRadio => WifiDirect::NoRadio,
        SupplicantAccess::NotRunning => WifiDirect::NotRunning,
        SupplicantAccess::Unreachable(e) => WifiDirect::Unreachable(e),
        SupplicantAccess::Denied => {
            let (policy, member) = tokio::task::spawn_blocking(|| {
                let policy = SUPPLICANT_POLICY_PATHS
                    .iter()
                    .any(|path| std::path::Path::new(path).exists());
                (policy, in_supplicant_group())
            })
            .await
            .unwrap_or_default();
            WifiDirect::Denied { policy, member }
        }
    })
}

/// No supplicant to ask off Linux.
#[cfg(not(target_os = "linux"))]
pub async fn wifi_direct() -> Option<WifiDirect> {
    None
}

/// Whether the group database lists this user in the policy's group.
/// Blocking.
#[cfg(target_os = "linux")]
fn in_supplicant_group() -> bool {
    let (Some(user), Some(entry)) = (
        output("id", &["-un"]),
        output("getent", &["group", SUPPLICANT_GROUP]),
    ) else {
        return false;
    };
    // `name:x:gid:user1,user2`
    entry
        .rsplit(':')
        .next()
        .is_some_and(|members| members.split(',').any(|m| m == user))
}

/// What the commands found; gathered on a blocking thread.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct SystemFacts {
    pub firewall: Firewall,
    pub avahi: bool,
    pub default_sink: Option<String>,
}

/// The host firewall as far as an unprivileged process can tell.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Firewall {
    /// No firewall is filtering inbound traffic.
    Off,
    /// Every ferricast port (or the program) is allowed.
    Open { by: String },
    /// Some are allowed: what is still blocked.
    Partial { by: String, blocked: String },
    /// Nothing ferricast needs is allowed.
    Closed { by: String },
    /// A firewall is active but its rules need admin rights to read.
    Unreadable { by: String },
}

impl Firewall {
    /// Whether mDNS (UDP 5353) gets in.
    fn allows_mdns(&self) -> Option<bool> {
        match self {
            Self::Off | Self::Open { .. } => Some(true),
            Self::Partial { blocked, .. } => Some(!blocked.contains("5353")),
            Self::Closed { .. } => Some(false),
            Self::Unreadable { .. } => None,
        }
    }
}

/// Run `program` and return its stdout when it exits successfully.
fn output(program: &str, args: &[&str]) -> Option<String> {
    Command::new(program)
        .args(args)
        .output()
        .ok()
        .filter(|out| out.status.success())
        .map(|out| String::from_utf8_lossy(&out.stdout).trim().to_owned())
}

impl SystemFacts {
    /// Ask the system. Blocking: run it off the UI thread.
    #[must_use]
    pub fn gather() -> Self {
        let platform = Platform::current();
        Self {
            firewall: match platform {
                Platform::Linux => linux_firewall(),
                Platform::MacOs => macos_firewall(),
                Platform::Windows => windows_firewall(),
            },
            avahi: platform == Platform::Linux
                && Command::new("avahi-daemon")
                    .arg("--check")
                    .status()
                    .is_ok_and(|status| status.success()),
            default_sink: (platform == Platform::Linux)
                .then(|| output("pactl", &["get-default-sink"]))
                .flatten()
                .filter(|sink| !sink.is_empty()),
        }
    }
}

/// The firewalls a Linux desktop runs, by systemd unit, with the name
/// shown for them. `firewall` is the NixOS one.
const LINUX_FIREWALLS: [(&str, &str); 5] = [
    ("firewalld", "firewalld"),
    ("ufw", "ufw"),
    ("firewall", "NixOS firewall"),
    ("nftables", "nftables"),
    ("iptables", "iptables"),
];

fn linux_firewall() -> Firewall {
    let active = LINUX_FIREWALLS.iter().find(|(unit, _)| {
        output("systemctl", &["is-active", unit]).is_some_and(|state| state == "active")
    });
    let Some((unit, name)) = active else {
        return Firewall::Off;
    };
    if *unit == "firewalld"
        && let Some(ports) = output("firewall-cmd", &["--list-ports"])
        && let Some(services) = output("firewall-cmd", &["--list-services"])
    {
        return firewalld_state(&ports, &services);
    }
    Firewall::Unreadable {
        by: (*name).to_owned(),
    }
}

/// The firewalld service the .deb and .rpm install, naming every port.
const FIREWALLD_SERVICE: &str = "ferricast";

/// One `firewall-cmd --list-ports` entry: `7000/tcp` or a range such as
/// `1025-65535/udp` (the default of the `FedoraWorkstation` zone).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
struct PortRule<'a> {
    from: u16,
    to: u16,
    protocol: &'a str,
}

impl<'a> PortRule<'a> {
    fn parse(entry: &'a str) -> Option<Self> {
        let (ports, protocol) = entry.split_once('/')?;
        let (from, to) = ports.split_once('-').unwrap_or((ports, ports));
        Some(Self {
            from: from.parse().ok()?,
            to: to.parse().ok()?,
            protocol,
        })
    }

    fn allows(self, port: u16, protocol: &str) -> bool {
        self.protocol == protocol && (self.from..=self.to).contains(&port)
    }
}

/// `firewall-cmd --list-ports` and `--list-services` of the default zone
/// against the ports ferricast needs.
fn firewalld_state(ports: &str, services: &str) -> Firewall {
    let by = "firewalld".to_owned();
    let (ours, mdns) = services
        .split_whitespace()
        .fold((false, false), |(ours, mdns), s| {
            (ours || s == FIREWALLD_SERVICE, mdns || s == "mdns")
        });
    if ours {
        return Firewall::Open { by };
    }
    let rules: Vec<PortRule<'_>> = ports
        .split_whitespace()
        .filter_map(PortRule::parse)
        .collect();
    let needed = TCP_PORTS
        .iter()
        .map(|&port| (port, "tcp"))
        .chain(UDP_PORTS.iter().map(|&port| (port, "udp")));
    let blocked: Vec<String> = needed
        .filter(|&(port, protocol)| {
            let by_rule = rules.iter().any(|rule| rule.allows(port, protocol));
            !(by_rule || (mdns && port == 5353 && protocol == "udp"))
        })
        .map(|(port, protocol)| format!("{port}/{protocol}"))
        .collect();
    match blocked.len() {
        0 => Firewall::Open { by },
        n if n == TCP_PORTS.len() + UDP_PORTS.len() => Firewall::Closed { by },
        _ => Firewall::Partial {
            by,
            blocked: blocked.join(", "),
        },
    }
}

fn macos_firewall() -> Firewall {
    const TOOL: &str = "/usr/libexec/ApplicationFirewall/socketfilterfw";
    let by = "Application firewall".to_owned();
    let Some(state) = output(TOOL, &["--getglobalstate"]) else {
        return Firewall::Unreadable { by };
    };
    if state.to_ascii_lowercase().contains("disabled") {
        return Firewall::Off;
    }
    let exe = std::env::current_exe().unwrap_or_default();
    let blocked = output(TOOL, &["--getappblocked", &exe.to_string_lossy()]);
    socketfilterfw_state(blocked.as_deref(), by)
}

/// `socketfilterfw --getappblocked` output for this program.
fn socketfilterfw_state(answer: Option<&str>, by: String) -> Firewall {
    match answer.map(str::to_ascii_lowercase) {
        Some(text) if text.contains("block") => Firewall::Closed { by },
        Some(text) if text.contains("permit") => Firewall::Open { by },
        _ => Firewall::Unreadable { by },
    }
}

fn windows_firewall() -> Firewall {
    let exe = std::env::current_exe().unwrap_or_default();
    let exe = exe.to_string_lossy().replace('\'', "''");
    // The installers add a program-wide inbound rule (the stream ports
    // are random), so match rules by program, then report which
    // profiles are off or allowed by such a rule.
    let script = format!(
        "$exe='{exe}'; \
         Get-NetFirewallProfile | ForEach-Object {{ 'profile:' + $_.Name + '=' + $_.Enabled }}; \
         Get-NetFirewallApplicationFilter | \
           Where-Object {{ [Environment]::ExpandEnvironmentVariables($_.Program) -ieq $exe }} | \
           Get-NetFirewallRule | \
           Where-Object {{ $_.Enabled -eq 'True' -and $_.Direction -eq 'Inbound' -and $_.Action -eq 'Allow' }} | \
           ForEach-Object {{ 'rule:' + $_.Profile }}"
    );
    let answer = output(
        "powershell",
        &["-NoProfile", "-NonInteractive", "-Command", &script],
    );
    answer.map_or_else(
        || Firewall::Unreadable {
            by: "Windows Defender Firewall".to_owned(),
        },
        |text| windows_state(&text),
    )
}

/// Profiles Private and Public: open when the profile is off or a rule
/// for this program allows it.
fn windows_state(text: &str) -> Firewall {
    let open = |profile: &str| {
        text.lines().any(|line| {
            let line = line.trim();
            line.eq_ignore_ascii_case(&format!("profile:{profile}=False"))
                || line.strip_prefix("rule:").is_some_and(|profiles| {
                    profiles
                        .split(',')
                        .map(str::trim)
                        .any(|p| p.eq_ignore_ascii_case(profile) || p.eq_ignore_ascii_case("Any"))
                })
        })
    };
    let by = "Windows Defender Firewall".to_owned();
    match (open("Private"), open("Public")) {
        (true, true) => Firewall::Open { by },
        (true, false) => Firewall::Partial {
            by,
            blocked: "Public".to_owned(),
        },
        (false, true) => Firewall::Partial {
            by,
            blocked: "Private".to_owned(),
        },
        (false, false) => Firewall::Closed { by },
    }
}

fn backend_name(id: BackendId) -> Cow<'static, str> {
    match id {
        BackendId::LinuxPortal => "xdg-desktop-portal".into(),
        BackendId::LinuxExtImageCopy => "ext-image-copy".into(),
        BackendId::LinuxWlrScreencopy => "wlroots".into(),
        BackendId::LinuxX11 => "X11".into(),
        BackendId::LinuxKms => "KMS".into(),
        BackendId::WindowsWgc => "Windows.Graphics.Capture".into(),
        BackendId::WindowsDxgi => "DXGI duplication".into(),
        BackendId::WindowsGdi => "GDI".into(),
        BackendId::MacosSck => "ScreenCaptureKit".into(),
        other => format!("{other:?}").into(),
    }
}

fn availability_text(availability: &Availability) -> String {
    match availability {
        Availability::Ready => "ready".to_owned(),
        Availability::NotOnThisSession(reason) | Availability::PolicyDenied(reason) => {
            reason.clone()
        }
        Availability::NeedsAccess(scope) => format!("needs {scope:?} access"),
        Availability::OsTooOld(v) => format!("needs OS {}.{}", v.major, v.minor),
        Availability::NotCompiled(feature) => format!("not in this build ({feature})"),
    }
}

/// A card that is not one of the first-run matrix cards.
fn card(
    grant: Grant,
    title: &'static str,
    sub: &'static str,
    status: String,
    detail: Option<String>,
    cta: Option<(&'static str, Action)>,
) -> CardCopy {
    CardCopy {
        grant,
        os: Platform::current().label().into(),
        title: title.into(),
        sub: sub.into(),
        status: status.into(),
        detail: detail.map(Into::into),
        cta: cta.map(|(label, action)| Cta {
            label: label.into(),
            action,
        }),
    }
}

/// Every row for this machine.
#[must_use]
pub fn reports(
    backends: &[BackendStatus],
    audio: Option<&Availability>,
    screen_access: Option<AccessStatus>,
    facts: &SystemFacts,
    known: &Known,
    wifi_direct: Option<&WifiDirect>,
) -> Vec<Report> {
    let mut rows = vec![
        screen_capture(backends, screen_access),
        audio_loopback(audio, facts),
        discovery(facts, known),
        firewall(facts),
        receiver(known),
    ];
    rows.extend(wifi_direct.map(wifi_direct_row));
    rows
}

fn screen_capture(backends: &[BackendStatus], access: Option<AccessStatus>) -> Report {
    let platform = Platform::current();
    let kind = Kind::ScreenCapture;
    if backends.is_empty() {
        return Report {
            kind,
            sub: "The capture plugin did not start.".to_owned(),
            card: CardCopy {
                status: "The capture plugin did not start.".into(),
                ..CardCopy::matrix(platform, Grant::Denied)
            },
            button: "Details…",
        };
    }
    match platform {
        Platform::Linux => linux_capture(backends),
        Platform::MacOs => macos_capture(access),
        Platform::Windows => windows_capture(backends),
    }
}

/// Whether backend `id` can run here.
fn ready(backends: &[BackendStatus], id: BackendId) -> bool {
    backends
        .iter()
        .any(|b| b.backend == id && b.availability.is_ready())
}

fn linux_capture(backends: &[BackendStatus]) -> Report {
    let platform = Platform::Linux;
    let kind = Kind::ScreenCapture;
    let portal = backends
        .iter()
        .find(|b| b.backend == BackendId::LinuxPortal);
    let portal_ready = ready(backends, BackendId::LinuxPortal);
    let direct: Vec<Cow<'static, str>> = [
        BackendId::LinuxWlrScreencopy,
        BackendId::LinuxExtImageCopy,
        BackendId::LinuxX11,
    ]
    .into_iter()
    .filter(|id| ready(backends, *id))
    .map(backend_name)
    .collect();
    let portal_part = match portal {
        Some(_) if portal_ready => "xdg-desktop-portal screen-cast".to_owned(),
        Some(status) => format!(
            "xdg-desktop-portal: {}",
            availability_text(&status.availability)
        ),
        None => "xdg-desktop-portal not in this build".to_owned(),
    };
    let direct_part = if direct.is_empty() {
        "no direct fallback".to_owned()
    } else {
        format!("{} fallback ready", direct.join(" + "))
    };
    let grant = match (portal_ready, direct.is_empty()) {
        (true, _) => Grant::Granted,
        (false, false) => Grant::Needs,
        (false, true) => Grant::Denied,
    };
    let mut card = CardCopy::matrix(platform, grant);
    if grant == Grant::Granted && direct.is_empty() {
        card.status = "Portal reachable. No direct fallback here.".into();
    }
    Report {
        kind,
        sub: format!("{portal_part} · {direct_part}"),
        card,
        button: match grant {
            Grant::Denied => "Read compat list…",
            Grant::Granted | Grant::Needs => "Install portal…",
        },
    }
}

fn macos_capture(access: Option<AccessStatus>) -> Report {
    let platform = Platform::MacOs;
    let kind = Kind::ScreenCapture;
    let grant = match access {
        Some(AccessStatus::Granted | AccessStatus::NotApplicable) => Grant::Granted,
        Some(AccessStatus::Denied | AccessStatus::Restricted) => Grant::Denied,
        _ => Grant::Needs,
    };
    let mut card = CardCopy::matrix(platform, grant);
    let sub = match access {
        Some(AccessStatus::RequiresRestart) => {
            card.status = "Granted. Relaunch ferricast to use it.".into();
            "Screen Recording granted · relaunch to apply".to_owned()
        }
        Some(AccessStatus::Restricted) => {
            card.status = "Restricted by a profile or parental controls.".into();
            "Screen Recording restricted by policy".to_owned()
        }
        _ => format!(
            "ScreenCaptureKit · Screen Recording {}",
            match grant {
                Grant::Granted => "allowed",
                Grant::Needs => "not asked yet",
                Grant::Denied => "denied",
            }
        ),
    };
    Report {
        kind,
        sub,
        card,
        button: "Open System Settings…",
    }
}

fn windows_capture(backends: &[BackendStatus]) -> Report {
    let kind = Kind::ScreenCapture;
    let names: Vec<Cow<'static, str>> = [BackendId::WindowsWgc, BackendId::WindowsDxgi]
        .into_iter()
        .filter(|id| ready(backends, *id))
        .map(backend_name)
        .collect();
    let grant = if names.is_empty() {
        Grant::Denied
    } else {
        Grant::Granted
    };
    let line = if names.is_empty() {
        "No capture backend can run in this session.".to_owned()
    } else {
        format!("{} ready.", names.join(" + "))
    };
    Report {
        kind,
        sub: line.clone(),
        card: card(
            grant,
            "Screen capture",
            "Windows.Graphics.Capture or DXGI duplication.",
            line,
            (grant == Grant::Denied).then(|| "Windows 10 1903 or later is needed.".to_owned()),
            (grant == Grant::Denied).then_some((
                "Open Windows Update…",
                Action::Open("ms-settings:windowsupdate".into()),
            )),
        ),
        button: "Details…",
    }
}

fn audio_loopback(audio: Option<&Availability>, facts: &SystemFacts) -> Report {
    let platform = Platform::current();
    let (grant, status) = match audio {
        Some(Availability::Ready) => (Grant::Granted, None),
        Some(Availability::NotCompiled(_)) | None => (Grant::Denied, None),
        Some(other) => (Grant::Needs, Some(availability_text(other))),
    };
    let line = match (platform, grant) {
        (_, Grant::Denied) => "No system-audio backend in this build.".to_owned(),
        (_, Grant::Needs) => status.unwrap_or_default(),
        (Platform::Linux, Grant::Granted) => facts.default_sink.as_ref().map_or_else(
            || "PipeWire monitor of the default output".to_owned(),
            |sink| format!("PipeWire monitor sink on {sink}"),
        ),
        (Platform::Windows, Grant::Granted) => "WASAPI loopback of the default output".to_owned(),
        (Platform::MacOs, Grant::Granted) => "ScreenCaptureKit system audio".to_owned(),
    };
    let (sub, cta): (&'static str, Option<(&'static str, Action)>) = match platform {
        Platform::Linux => (
            "PipeWire monitor of the output.",
            Some((
                "Read PipeWire docs…",
                Action::Open("https://pipewire.org/".into()),
            )),
        ),
        Platform::Windows => (
            "WASAPI loopback of the output.",
            Some((
                "Open sound settings…",
                Action::Open("ms-settings:sound".into()),
            )),
        ),
        Platform::MacOs => (
            "Rides on the Screen Recording grant.",
            Some((
                "Open System Settings…",
                Action::Open(super::matrix::MACOS_SCREEN_RECORDING.into()),
            )),
        ),
    };
    Report {
        kind: Kind::AudioLoopback,
        sub: line.clone(),
        card: card(
            grant,
            "System audio",
            sub,
            line,
            (grant != Grant::Granted).then(|| "Casts still run, without sound.".to_owned()),
            cta.filter(|_| grant != Grant::Granted),
        ),
        button: "Details…",
    }
}

/// The commands that open ferricast's ports on this Linux firewall.
fn linux_open_commands(by: &str) -> String {
    let tcp = TCP_PORTS.map(|p| p.to_string()).join(", ");
    let udp = UDP_PORTS.map(|p| p.to_string()).join(", ");
    match by {
        "firewalld" => {
            let ports = TCP_PORTS
                .iter()
                .map(|p| format!("--add-port={p}/tcp"))
                .chain(UDP_PORTS.iter().map(|p| format!("--add-port={p}/udp")))
                .collect::<Vec<_>>()
                .join(" ");
            format!("sudo firewall-cmd --permanent {ports} && sudo firewall-cmd --reload")
        }
        "ufw" => TCP_PORTS
            .iter()
            .map(|p| format!("sudo ufw allow {p}/tcp"))
            .chain(UDP_PORTS.iter().map(|p| format!("sudo ufw allow {p}/udp")))
            .collect::<Vec<_>>()
            .join("\n"),
        "NixOS firewall" => "programs.ferricast.openFirewall = true;".to_owned(),
        _ => format!(
            "sudo nft add rule inet filter input tcp dport {{ {tcp} }} accept\n\
             sudo nft add rule inet filter input udp dport {{ {udp} }} accept"
        ),
    }
}

fn discovery(facts: &SystemFacts, known: &Known) -> Report {
    let platform = Platform::current();
    let mdns = facts.firewall.allows_mdns();
    let resolver = match platform {
        Platform::Linux if facts.avahi => "Avahi reachable",
        Platform::Linux => "Avahi not running · ferricast answers mDNS itself",
        Platform::MacOs => "Bonjour (mDNSResponder)",
        Platform::Windows => "ferricast mDNS responder",
    };
    let (grant, gate) = match (mdns, known.devices_seen) {
        (_, n) if n > 0 => (
            Grant::Granted,
            format!("{n} device{} found", if n == 1 { "" } else { "s" }),
        ),
        (Some(true), _) => (Grant::Granted, "firewall allows mDNS".to_owned()),
        (Some(false), _) => (Grant::Needs, "firewall blocks mDNS (UDP 5353)".to_owned()),
        (None, _) => (
            Grant::Needs,
            "no device found yet · firewall rules unreadable".to_owned(),
        ),
    };
    let line = format!("{resolver} · {gate}");
    let cta = match (&facts.firewall, platform) {
        (Firewall::Off | Firewall::Open { .. }, _) | (_, Platform::MacOs) => None,
        (_, Platform::Windows) => Some((
            "Open firewall rules…",
            Action::Open(super::matrix::WINDOWS_FIREWALL_RULES.into()),
        )),
        (
            Firewall::Partial { by, .. } | Firewall::Closed { by } | Firewall::Unreadable { by },
            Platform::Linux,
        ) => Some(("Copy commands…", Action::Copy(linux_open_commands(by)))),
    };
    Report {
        kind: Kind::Discovery,
        sub: line.clone(),
        card: card(
            grant,
            "Network discovery",
            "mDNS on UDP 5353 finds devices and announces you.",
            line,
            (grant != Grant::Granted).then(|| "Manual devices by IP still work.".to_owned()),
            cta.filter(|_| grant != Grant::Granted),
        ),
        button: "Open rules…",
    }
}

fn firewall(facts: &SystemFacts) -> Report {
    let platform = Platform::current();
    let tcp = TCP_PORTS.map(|p| p.to_string()).join("/");
    let udp = UDP_PORTS.map(|p| p.to_string()).join("/");
    let (grant, line) = match &facts.firewall {
        Firewall::Off => (
            Grant::Granted,
            "No active firewall · every port reachable".to_owned(),
        ),
        Firewall::Open { by } => (Grant::Granted, format!("{by} lets ferricast in")),
        Firewall::Partial { by, blocked } => (Grant::Needs, format!("{by} still blocks {blocked}")),
        Firewall::Closed { by } => (Grant::Denied, format!("{by} blocks ferricast")),
        Firewall::Unreadable { by } => (
            Grant::Needs,
            format!("{by} is active · reading its rules needs admin"),
        ),
    };
    let card = match platform {
        Platform::Windows => {
            let mut card = CardCopy::matrix(platform, grant);
            if let Firewall::Partial { blocked, .. } = &facts.firewall
                && blocked == "Private"
            {
                card.status = "Public is open. Private still blocks AirPlay / Miracast.".into();
            }
            if matches!(facts.firewall, Firewall::Unreadable { .. }) {
                card.status = "Could not read the firewall rules.".into();
            }
            card
        }
        Platform::Linux => {
            let by = match &facts.firewall {
                Firewall::Off => None,
                Firewall::Open { by }
                | Firewall::Partial { by, .. }
                | Firewall::Closed { by }
                | Firewall::Unreadable { by } => Some(by.clone()),
            };
            let commands = by.as_deref().map(linux_open_commands);
            card(
                grant,
                "Firewall",
                "Inbound TCP and UDP from the LAN.",
                line.clone(),
                Some(format!("TCP {tcp} · UDP {udp}")),
                commands
                    .filter(|_| grant != Grant::Granted)
                    .map(|c| ("Copy commands…", Action::Copy(c))),
            )
        }
        Platform::MacOs => card(
            grant,
            "Firewall",
            "Incoming connections to ferricast.",
            line.clone(),
            (grant != Grant::Granted)
                .then(|| "Allow ferricast in Network → Firewall → Options.".to_owned()),
            (grant != Grant::Granted).then_some((
                "Open System Settings…",
                Action::Open(
                    "x-apple.systempreferences:com.apple.Network-Settings.extension".into(),
                ),
            )),
        ),
    };
    Report {
        kind: Kind::Firewall,
        sub: line,
        card,
        button: "Open rules…",
    }
}

fn receiver(known: &Known) -> Report {
    let interfaces = if known.interfaces.is_empty() {
        "no network interface".to_owned()
    } else {
        known.interfaces.join(", ")
    };
    let (grant, line) = if known.receivers.is_empty() {
        (
            Grant::Needs,
            "No receiver protocol is advertised".to_owned(),
        )
    } else {
        (
            Grant::Granted,
            format!("Advertising as {} on {interfaces}", known.name),
        )
    };
    Report {
        kind: Kind::ReceiverAdvertise,
        sub: line.clone(),
        card: card(
            grant,
            "Receiver advertise",
            "Other devices find this host and cast to it.",
            line,
            (!known.receivers.is_empty()).then(|| known.receivers.join(" · ")),
            (grant != Grant::Granted)
                .then_some(("Open Receiver…", Action::Settings(SettingsTab::Receiver))),
        ),
        button: "Open Receiver…",
    }
}

/// The commands that let this user drive the supplicant.
fn supplicant_commands(policy: bool) -> String {
    let join = format!("sudo usermod -aG {SUPPLICANT_GROUP} \"$USER\"");
    if policy {
        return join;
    }
    format!(
        "sudo groupadd --system {SUPPLICANT_GROUP}\n\
         sudo tee {path} >/dev/null <<'XML'\n{SUPPLICANT_POLICY}\nXML\n\
         sudo busctl call org.freedesktop.DBus /org/freedesktop/DBus org.freedesktop.DBus ReloadConfig\n\
         {join}",
        path = SUPPLICANT_POLICY_PATHS[1],
    )
}

fn wifi_direct_row(state: &WifiDirect) -> Report {
    let lan_only = || Some("Windows sources still reach Miracast over the LAN.".to_owned());
    let relogin = format!("Log out and back in to use the {SUPPLICANT_GROUP} group.");
    let (grant, line, detail, cta) = match state {
        WifiDirect::Ready { ifname } => (
            Grant::Granted,
            format!("wpa_supplicant on {ifname} · phones can cast"),
            None,
            None,
        ),
        WifiDirect::NoRadio => (
            Grant::Denied,
            "No Wi-Fi interface here does Wi-Fi Direct".to_owned(),
            lan_only(),
            None,
        ),
        WifiDirect::NotRunning => (
            Grant::Denied,
            "wpa_supplicant is not running".to_owned(),
            lan_only(),
            None,
        ),
        WifiDirect::Unreachable(error) => (
            Grant::Needs,
            format!("System bus: {error}"),
            lan_only(),
            None,
        ),
        WifiDirect::Denied {
            policy: true,
            member: true,
        } => (
            Grant::Needs,
            "In the group · log in again to apply".to_owned(),
            Some(relogin),
            None,
        ),
        WifiDirect::Denied { policy, .. } => (
            Grant::Needs,
            format!("wpa_supplicant keeps this user out · join {SUPPLICANT_GROUP}"),
            Some(relogin),
            Some(("Copy commands…", Action::Copy(supplicant_commands(*policy)))),
        ),
    };
    Report {
        kind: Kind::WifiDirect,
        sub: line.clone(),
        card: card(
            grant,
            "Wi-Fi Direct",
            "Phones send Miracast over Wi-Fi Direct only.",
            line,
            detail,
            cta,
        ),
        button: "Copy commands…",
    }
}

/// The macOS Screen Recording grant; other platforms have none to read.
pub async fn screen_access() -> Option<AccessStatus> {
    if Platform::current() == Platform::MacOs {
        ferricast::capture::status::access(AccessScope::ScreenRecording).await
    } else {
        None
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn firewalld_counts_the_ports_and_the_mdns_service() {
        assert_eq!(
            firewalld_state(
                "7000/tcp 7100/tcp 7236/tcp 7250/tcp 8009/tcp 6000/udp 6001/udp 7011/udp",
                "mdns ssh"
            ),
            Firewall::Open {
                by: "firewalld".to_owned()
            }
        );
        assert!(matches!(
            firewalld_state("", "ssh"),
            Firewall::Closed { .. }
        ));
        let Firewall::Partial { blocked, .. } = firewalld_state("7000/tcp", "mdns") else {
            panic!("expected partial");
        };
        assert!(blocked.contains("7236/tcp"));
        assert!(!blocked.contains("5353"));
    }

    #[test]
    fn firewalld_reads_port_ranges_and_the_ferricast_service() {
        // The FedoraWorkstation zone opens every unprivileged port.
        assert!(matches!(
            firewalld_state("1025-65535/udp 1025-65535/tcp", "dhcpv6-client ssh"),
            Firewall::Open { .. }
        ));
        assert!(matches!(
            firewalld_state("", "dhcpv6-client ferricast ssh"),
            Firewall::Open { .. }
        ));
        let Firewall::Partial { blocked, .. } = firewalld_state("7000-7300/tcp", "") else {
            panic!("expected partial");
        };
        assert_eq!(blocked, "8009/tcp, 5353/udp, 6000/udp, 6001/udp, 7011/udp");
        assert_eq!(PortRule::parse("tcp"), None);
        assert_eq!(PortRule::parse("70000/tcp"), None);
    }

    #[test]
    fn windows_profiles_open_by_rule_or_when_off() {
        let both = "profile:Domain=True\nprofile:Private=True\nprofile:Public=True\nrule:Any";
        assert!(matches!(windows_state(both), Firewall::Open { .. }));
        let private = "profile:Private=True\nprofile:Public=True\nrule:Private";
        assert!(matches!(
            windows_state(private),
            Firewall::Partial { blocked, .. } if blocked == "Public"
        ));
        let off = "profile:Private=False\nprofile:Public=False";
        assert!(matches!(windows_state(off), Firewall::Open { .. }));
        let none = "profile:Private=True\nprofile:Public=True";
        assert!(matches!(windows_state(none), Firewall::Closed { .. }));
    }

    #[test]
    fn socketfilterfw_answers_map_to_states() {
        let by = || "fw".to_owned();
        assert!(matches!(
            socketfilterfw_state(Some("The application is blocked"), by()),
            Firewall::Closed { .. }
        ));
        assert!(matches!(
            socketfilterfw_state(Some("Incoming connection is permitted"), by()),
            Firewall::Open { .. }
        ));
        assert!(matches!(
            socketfilterfw_state(None, by()),
            Firewall::Unreadable { .. }
        ));
    }

    #[test]
    fn discovery_is_granted_once_devices_show_up() {
        let facts = SystemFacts {
            firewall: Firewall::Unreadable {
                by: "ufw".to_owned(),
            },
            avahi: false,
            default_sink: None,
        };
        let known = Known {
            devices_seen: 2,
            ..Known::default()
        };
        assert_eq!(discovery(&facts, &known).card.grant, Grant::Granted);
        assert_eq!(
            discovery(&facts, &Known::default()).card.grant,
            Grant::Needs
        );
    }

    #[test]
    fn wifi_direct_row_guides_to_the_group() {
        let ready = WifiDirect::Ready {
            ifname: "wlp2s0".to_owned(),
        };
        assert_eq!(wifi_direct_row(&ready).card.grant, Grant::Granted);
        let cta = |state: &WifiDirect| wifi_direct_row(state).card.cta.map(|cta| cta.action);
        let Some(Action::Copy(install)) = cta(&WifiDirect::Denied {
            policy: false,
            member: false,
        }) else {
            panic!("expected commands to copy");
        };
        assert!(install.contains("groupadd --system ferricast"));
        assert!(install.contains(r#"<policy group="ferricast">"#));
        assert!(install.ends_with(r#"sudo usermod -aG ferricast "$USER""#));
        assert_eq!(
            cta(&WifiDirect::Denied {
                policy: true,
                member: false
            }),
            Some(Action::Copy(
                r#"sudo usermod -aG ferricast "$USER""#.to_owned()
            ))
        );
        assert_eq!(
            cta(&WifiDirect::Denied {
                policy: true,
                member: true
            }),
            None
        );
        assert!(Kind::WifiDirect.applies(Platform::Linux));
        assert!(!Kind::WifiDirect.applies(Platform::MacOs));
    }

    #[test]
    fn open_commands_cover_every_port() {
        let ufw = linux_open_commands("ufw");
        assert!(TCP_PORTS.iter().all(|p| ufw.contains(&format!("{p}/tcp"))));
        assert!(UDP_PORTS.iter().all(|p| ufw.contains(&format!("{p}/udp"))));
        assert!(linux_open_commands("NixOS firewall").contains("openFirewall"));
    }
}
