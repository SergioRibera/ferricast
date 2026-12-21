# ferricast
[WIP] centralize cast protocols into one app

## GPU selection

Hardware encoders and decoders run on the GPU `FERRICAST_GPU` (or
`ferricast-gui --gpu`) names: `auto` (the GPU that renders the screen,
else a discrete one), `same-as-capture`, `integrated`, `discrete`, a render
node (`/dev/dri/renderD129`) or a PCI address (`0000:01:00.0`).
`ferricast-gui --list-gpus` lists the GPUs and the hardware codecs on each.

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

The flake carries a module that installs ferricast and opens the firewall
for it:

```nix
{
  inputs.ferricast.url = "github:SergioRibera/ferricast";

  outputs = { nixpkgs, ferricast, ... }: {
    nixosConfigurations.host = nixpkgs.lib.nixosSystem {
      modules = [
        ferricast.nixosModules.default
        {
          programs.ferricast = {
            enable = true;
            openFirewall = true;
          };
        }
      ];
    };
  };
}
```

`openFirewall` lets in the ports with a fixed number (AirPlay receiver:
TCP 7000 and 7100, UDP 6000, 6001 and 7011; Miracast: TCP 7236 and 7250;
Chromecast receiver: TCP 8009; mDNS: UDP 5353) and
`programs.ferricast.streamPorts` (7300 to 7331 by default, TCP and UDP). The servers started per stream (HLS for Chromecast,
Cast Streaming, AirPlay timing, the Miracast stream received) would take
any free port; the module pins them to that range through
`FERRICAST_PORT_MIN` and `FERRICAST_PORT_MAX`, the same as `--port-min`
and `--port-max`.

Without the module, `ferricast.overlays.default` adds `pkgs.ferricast` and
`ferricast.packages.${system}.default` is the package itself.
