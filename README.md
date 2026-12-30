# ferricast

Cast your screen to, and receive casts from, AirPlay, Chromecast and
Miracast devices, in one native desktop app written in Rust.

<picture>
  <source media="(prefers-color-scheme: dark)" srcset="docs/screenshots/devices-nearby-dark.png">
  <img alt="The devices ferricast found on the network, one of them casting" src="docs/screenshots/devices-nearby.png">
</picture>

## What it does

**Sends** your screen, or one window, with its sound:

- **Chromecast** and Google TV: Cast Streaming (low-latency RTP mirroring)
  where the device has it, an HLS stream everywhere else.
- **AirPlay** to Apple TV and AirPlay speakers.
- **Miracast** to smart TVs and adapters, over Wi-Fi Direct or the LAN.

**Receives** casts on this computer, like a TV would:

- **AirPlay** from iPhone, iPad and Mac: screen mirroring, sound, and videos
  sent as links.
- **Chromecast** from Android phones and Chrome.
- **Miracast** from Windows and Android.

Around that:

- **Hardware encoding and decoding**: NVENC/NVDEC, VA-API, with software
  fallbacks; pick the GPU when there are several.
- **A reception screen** that waits for casts like a TV at rest: a photo
  gallery (folders, Unsplash, Immich, …) or a clock, with a layout you edit
  on the screen itself.
- **Accept or reject** every sender, from the screen or a notification.
- **A tray icon** with the devices nearby, to cast in two clicks.
- **A service** for Linux, `ferricast-service`, with no window and no
  tray, configured and driven over D-Bus: it makes the computer a cast
  target the way "Project to this PC" does on Windows, and it casts too.
- **A command line** to list devices and start or stop a cast.

## Screenshots

| | |
|---|---|
| ![A sender asking to cast, with Accept and Reject](docs/screenshots/reception-incoming.png) | ![The reception screen editor: moving and restyling what the screen shows](docs/screenshots/reception-editor.png) |
| A sender asks to cast; it is rejected on its own if nobody answers. | The reception screen, edited in place. |
| ![The Protocols page: AirPlay, Chromecast and Miracast, each with its options](docs/screenshots/protocols.png) | ![The Activity page: the casts of the week, with codec, duration and quality](docs/screenshots/activity.png) |
| Each protocol, on or off, with its options. | What was cast, how and for how long. |

<p align="center">
  <img alt="The tray menu: the live cast and the devices nearby" src="docs/screenshots/tray.png" width="300">
</p>

## Install

Download the package for your system from the
[releases](https://github.com/SergioRibera/ferricast/releases):

| System | Packages |
|---|---|
| Linux (x86_64, aarch64) | AppImage, `.deb`, `.rpm`, `.tar.gz` |
| Windows (x86_64) | `.msi`, NSIS installer, `.zip` |
| NixOS | the flake's module, see [NixOS](#nixos) |

The Linux packages need glibc 2.44 or newer. macOS builds, but it has not
been tried on a device yet.

The firewall has to let in what ferricast listens on for others to find it
and cast to it:

| Protocol | TCP | UDP |
|---|---|---|
| AirPlay receiver | 7000, 7100 | 6000, 6001, 7011 |
| Miracast | 7236, 7250 | |
| Chromecast receiver | 8009 | |
| mDNS | | 5353 |
| Streams | 7300–7331 | 7300–7331 |

The `.deb` and `.rpm` ship a firewalld service and a ufw profile, both
named after the package (`ferricast` or `ferricast-service`), for the
administrator to turn on:

```sh
sudo firewall-cmd --permanent --add-service=ferricast && sudo firewall-cmd --reload
# or
sudo ufw allow ferricast
```

The Windows installers add a rule for the program.

## The service (Linux)

`ferricast-service` makes the computer a cast target with nothing on
screen until a cast arrives: no main window and no tray icon. A sender
waiting for an answer shows up as a notification with Accept and Reject.
It is a package of its own (`.deb`, `.rpm`, Nix), which installs a systemd
user unit that starts with the graphical session:

```sh
systemctl --user status ferricast-service
```

While it runs, the desktop app leaves reception to it, and its Settings ·
Receiver tab edits the service's settings.

Everything is configured over the session bus, as
`rs.sergioribera.ferricast.Service`: a settings panel, a script or
`busctl` can change any setting, and the change applies at once and is
saved.

```sh
busctl --user set-property rs.sergioribera.ferricast.Service \
  /rs/sergioribera/ferricast/Receiver rs.sergioribera.ferricast.Receiver1 \
  DisplayName s "Living room"
```

It casts too, through the same interface the desktop app publishes (`rs.sergioribera.ferricast.Manager1`, at
`/rs/sergioribera/ferricast`): `ListDevices`, `StartStream`, `StopStream`,
`ListMonitors`, … The interfaces are described in
[`crates/dbus/xml`](crates/dbus/xml).

## Settings

Settings live in TOML files, merged in layers, each over the one before:

1. the defaults;
2. `/etc/ferricast/settings.toml`, for every user of the computer, and for
   the service `/etc/ferricast/service.toml` on top of it;
3. the user's own file in `~/.config/rs.sergioribera.ferricast/`:
   `settings.toml` for the desktop app, `service.toml` for the service.

The app writes to the user's file only what differs from the layers below
it, so a default the system changes later still reaches everyone who did
not pick a value of their own. A distribution or an administrator can ship
defaults like these:

```toml
# /etc/ferricast/service.toml
[receiver]
display_name = "Meeting room"
confirm_incoming = false
advertise_miracast = false

[protocols]
port_min = 7300
port_max = 7331
```

Command-line flags and their environment variables (`--port-min` and
`FERRICAST_PORT_MIN`, `--gpu` and `FERRICAST_GPU`, …) override the files
for one run.

## Command line

With the app or the service running (Linux):

```sh
ferricast list              # devices on the network
ferricast monitors          # what can be cast
ferricast stream <device>   # start a cast
ferricast stop <device>
```

Without either, on every platform:

```sh
ferricast discover          # look for receivers for a few seconds
ferricast cast <device>     # cast a monitor from this process
```

`ferricast --help` lists the rest.

## GPU selection

Hardware encoders and decoders run on the GPU `FERRICAST_GPU` (or
`ferricast --gpu`) names: `auto` (the GPU that renders the screen,
else a discrete one), `same-as-capture`, `integrated`, `discrete`, a render
node (`/dev/dri/renderD129`) or a PCI address (`0000:01:00.0`).
`ferricast --list-gpus` lists the GPUs and the hardware codecs on each.

## Miracast over Wi-Fi Direct on Linux

Phones send Miracast over Wi-Fi Direct only, which ferricast drives
through `wpa_supplicant` on the system bus. NetworkManager cannot do it
for us: its Wi-Fi P2P API only starts connections (`StartFind` and a
`wifi-p2p` connection) and never accepts one. Most distributions let only
root talk to `wpa_supplicant` (Debian lets the `netdev` group in, NixOS
the `wpa_supplicant` group), so without access ferricast logs
`AccessDenied` and Miracast only works with Windows sources on the LAN.

The `.deb` and `.rpm` install a D-Bus policy for an empty `ferricast`
group. Add your user to it and log in again:

```sh
sudo usermod -aG ferricast $USER
```

Members can reconfigure Wi-Fi as far as `wpa_supplicant` allows. With the
AppImage or the tarball, install the policy by hand (as root):

```sh
groupadd --system ferricast
cat > /usr/share/dbus-1/system.d/ferricast-wpa_supplicant.conf <<'XML'
<!DOCTYPE busconfig PUBLIC "-//freedesktop//DTD D-BUS Bus Configuration 1.0//EN"
 "http://www.freedesktop.org/standards/dbus/1.0/busconfig.dtd">
<busconfig>
  <policy group="ferricast">
    <allow send_destination="fi.w1.wpa_supplicant1"/>
    <allow receive_sender="fi.w1.wpa_supplicant1" receive_type="signal"/>
  </policy>
</busconfig>
XML
busctl call org.freedesktop.DBus /org/freedesktop/DBus org.freedesktop.DBus ReloadConfig
```

On NixOS, `programs.ferricast.miracast.wifiDirect = true` does the same.

## NixOS

The flake carries a module with an option for each package:
`programs.ferricast` for the desktop app and `services.ferricast` for the
service. Each can open the firewall and receive Miracast over Wi-Fi
Direct:

```nix
{
  inputs.ferricast.url = "github:SergioRibera/ferricast";

  outputs = { nixpkgs, ferricast, ... }: {
    nixosConfigurations.host = nixpkgs.lib.nixosSystem {
      modules = [
        ferricast.nixosModules.default
        {
          # The desktop app.
          programs.ferricast = {
            enable = true;
            openFirewall = true;
            miracast.capabilities = true;  # receive Miracast over Wi-Fi Direct
            miracast.wifiDirect = true;    # let the ferricast group drive wpa_supplicant
          };

          # Or the service, in every graphical session.
          services.ferricast = {
            enable = true;
            openFirewall = true;
          };
        }
      ];
    };
  };
}
```

`openFirewall` lets in the ports in the table above, and `streamPorts`
(7300 to 7331 by default, TCP and UDP).
The servers started per stream (HLS for Chromecast, Cast Streaming,
AirPlay timing, the Miracast stream received) would take any free port;
the module pins them to that range through `FERRICAST_PORT_MIN` and
`FERRICAST_PORT_MAX`, the same as `--port-min` and `--port-max`.

Without the module, `ferricast.overlays.default` adds `pkgs.ferricast`
and `pkgs.ferricast-service`, and `ferricast.packages.${system}` holds
both as `default` and `ferricast-service`.

## Building

With Nix, which brings every dependency:

```sh
nix build                     # the desktop app
nix build .#ferricast-service # the service (Linux)
nix develop                   # a shell to work on it with cargo
```

Then, in that shell:

```sh
cargo run -p ferricast-gui                           # the desktop app
cargo run -p ferricast-gui --bin ferricast-service   # the service
```

## License

GPL-3.0-or-later.
