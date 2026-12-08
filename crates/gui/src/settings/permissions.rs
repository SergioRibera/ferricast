//! Permissions tab — what the OS must let ferricast do, and which ports
//! it listens on. The lists mirror `nix/ports.nix` and the CLI
//! `cli::Cli` field descriptions.

use freya::prelude::*;

use super::{Loaded, WindowState, palette_rgb};
use crate::theme::Palette;

#[derive(Clone, PartialEq)]
pub(crate) struct Tab {
    pub state: State<WindowState>,
    pub palette: Palette,
    pub loaded: Loaded,
}

impl Component for Tab {
    fn render(&self) -> impl IntoElement {
        render(&self.palette, self.state, &self.loaded)
    }
}

/// TCP ports with a fixed number ferricast binds for receivers.
const TCP_PORTS: &[(u16, &str)] = &[
    (7000, "AirPlay control"),
    (7100, "AirPlay mirroring"),
    (7236, "Miracast RTSP (source)"),
    (7250, "Miracast MS-MICE (sink)"),
];

/// UDP ports with a fixed number.
const UDP_PORTS: &[(u16, &str)] = &[
    (5353, "mDNS discovery"),
    (6000, "AirPlay audio"),
    (6001, "AirPlay audio control"),
    (7011, "AirPlay timing"),
];

pub(crate) fn render(p: &Palette, _state: State<WindowState>, loaded: &Loaded) -> Rect {
    rect()
        .vertical()
        .spacing(24.)
        .child(ports_group(p, loaded))
        .child(os_group(p))
}

fn ports_group(p: &Palette, loaded: &Loaded) -> Rect {
    let proto = loaded.settings.protocols.clone();
    let range_line = match (proto.port_min, proto.port_max) {
        (Some(min), Some(max)) => format!("Protocol stream ports (per-session): {min}-{max}"),
        _ => "Protocol stream ports: let the OS pick (set a range in Settings · Protocols to open a firewall rule)."
            .to_owned(),
    };
    super::general::card(
        p,
        "Ports",
        "Ports the firewall must let in for peers to reach this host.",
        rect()
            .vertical()
            .spacing(12.)
            .child(port_list(p, "TCP", TCP_PORTS))
            .child(port_list(p, "UDP", UDP_PORTS))
            .child(
                label()
                    .text(range_line)
                    .font_size(12.)
                    .color(palette_rgb(p.fg_muted)),
            ),
    )
}

fn port_list(p: &Palette, proto: &str, ports: &[(u16, &str)]) -> Rect {
    let proto = proto.to_owned();
    let rows: Vec<Rect> = ports
        .iter()
        .map(|(port, purpose)| {
            rect()
                .horizontal()
                .spacing(12.)
                .child(
                    rect()
                        .width(Size::px(80.))
                        .child(
                            label()
                                .text(port.to_string())
                                .font_size(13.)
                                .color(palette_rgb(p.fg_default)),
                        ),
                )
                .child(
                    label()
                        .text((*purpose).to_owned())
                        .font_size(12.)
                        .color(palette_rgb(p.fg_muted)),
                )
        })
        .collect();
    rect()
        .vertical()
        .spacing(6.)
        .child(
            label()
                .text(proto)
                .font_size(12.)
                .color(palette_rgb(p.fg_subtle)),
        )
        .children(rows)
}

// ── Per-OS permissions ─────────────────────────────────────────────

fn os_group(p: &Palette) -> Rect {
    super::general::card(
        p,
        "OS access",
        "What ferricast needs from the operating system to capture, decode and reach the LAN.",
        rect()
            .vertical()
            .spacing(16.)
            .child(perm_row(p, "Screen capture", screen_capture_hint()))
            .child(perm_row(p, "Audio loopback", audio_loopback_hint()))
            .child(perm_row(p, "Network discovery (mDNS)", "No permission to request on any desktop; the ports above must be reachable from the LAN."))
            .child(perm_row(p, "Firewall", firewall_hint())),
    )
}

fn perm_row(p: &Palette, title: &str, blurb: &str) -> Rect {
    let title = title.to_owned();
    let blurb = blurb.to_owned();
    rect()
        .vertical()
        .spacing(4.)
        .child(
            label()
                .text(title)
                .font_size(13.)
                .color(palette_rgb(p.fg_default)),
        )
        .child(
            label()
                .text(blurb)
                .font_size(11.)
                .color(palette_rgb(p.fg_muted)),
        )
}

const fn screen_capture_hint() -> &'static str {
    #[cfg(target_os = "macos")]
    {
        "System Settings → Privacy & Security → Screen Recording must list Ferricast and the toggle must be on."
    }
    #[cfg(target_os = "windows")]
    {
        "No per-app permission on Windows. The sender uses Desktop Duplication (for Media Foundation) via the current session."
    }
    #[cfg(target_os = "linux")]
    {
        "Wayland uses xdg-desktop-portal (ScreenCast interface) via istmo-screen-capture. X11 needs no permission."
    }
    #[cfg(not(any(target_os = "macos", target_os = "windows", target_os = "linux")))]
    {
        "Platform-specific: ferricast's capture surface on this OS is not documented in this build."
    }
}

const fn audio_loopback_hint() -> &'static str {
    #[cfg(target_os = "macos")]
    {
        "macOS 13+ uses ScreenCaptureKit for system sound; no extra permission beyond Screen Recording."
    }
    #[cfg(target_os = "windows")]
    {
        "WASAPI loopback needs no permission; the app just records the default output device."
    }
    #[cfg(target_os = "linux")]
    {
        "PipeWire monitor sink — no permission prompt. Make sure the user is in the `audio` group if PipeWire runs system-wide."
    }
    #[cfg(not(any(target_os = "macos", target_os = "windows", target_os = "linux")))]
    {
        "Platform-specific loopback path not documented in this build."
    }
}

const fn firewall_hint() -> &'static str {
    #[cfg(target_os = "linux")]
    {
        "NixOS: `programs.ferricast.openFirewall = true;` in configuration.nix. ufw / firewalld: allow the ports above."
    }
    #[cfg(target_os = "windows")]
    {
        "The installer adds rules for the ports above on first launch. Re-run the installer if it was blocked."
    }
    #[cfg(target_os = "macos")]
    {
        "macOS prompts the first time ferricast listens on a port. Allow it on both Private and Public networks."
    }
    #[cfg(not(any(target_os = "linux", target_os = "windows", target_os = "macos")))]
    {
        "Firewall guidance for this platform is not documented in this build."
    }
}
