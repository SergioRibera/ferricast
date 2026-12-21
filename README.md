# ferricast
[WIP] centralize cast protocols into one app

## GPU selection

Hardware encoders and decoders run on the GPU `FERRICAST_GPU` (or
`ferricast-gui --gpu`) names: `auto` (the GPU that renders the screen,
else a discrete one), `same-as-capture`, `integrated`, `discrete`, a render
node (`/dev/dri/renderD129`) or a PCI address (`0000:01:00.0`).
`ferricast-gui --list-gpus` lists the GPUs and the hardware codecs on each.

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
