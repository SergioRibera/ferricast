# NixOS module: installs ferricast and, when asked, lets what it listens on
# through the firewall.
self:
{
  config,
  lib,
  pkgs,
  ...
}:
let
  cfg = config.programs.ferricast;
  ports = import ./ports.nix;

  # The servers started per stream (HLS for Chromecast, Cast Streaming,
  # AirPlay timing and control, the Miracast stream received) take a free
  # port each time. Pinning them to a range gives the firewall something to
  # name; flags or variables given by the user still win.
  package =
    if cfg.streamPorts == null then
      cfg.package
    else
      pkgs.symlinkJoin {
        inherit (cfg.package) name meta;
        paths = [ cfg.package ];
        nativeBuildInputs = [ pkgs.makeWrapper ];
        postBuild = ''
          wrapProgram $out/bin/${cfg.package.meta.mainProgram} \
            --set-default FERRICAST_PORT_MIN ${toString cfg.streamPorts.from} \
            --set-default FERRICAST_PORT_MAX ${toString cfg.streamPorts.to}
        '';
      };
in
{
  options.programs.ferricast = {
    enable = lib.mkEnableOption "ferricast, a cast transmitter and receiver for AirPlay, Miracast and Chromecast";

    package = lib.mkOption {
      type = lib.types.package;
      default = self.packages.${pkgs.stdenv.hostPlatform.system}.default;
      defaultText = lib.literalExpression "ferricast.packages.\${system}.default";
      description = "The ferricast package to install.";
    };

    openFirewall = lib.mkOption {
      type = lib.types.bool;
      default = false;
      description = ''
        Open the firewall for what ferricast listens on: the AirPlay
        receiver (TCP 7000 and 7100, UDP 6000, 6001 and 7011), Miracast
        (TCP 7236 and 7250), mDNS (UDP 5353) and `streamPorts` over TCP
        and UDP.
      '';
    };

    streamPorts = lib.mkOption {
      type = lib.types.nullOr (
        lib.types.submodule {
          options = {
            from = lib.mkOption {
              type = lib.types.port;
              description = "First port of the range.";
            };
            to = lib.mkOption {
              type = lib.types.port;
              description = "Last port of the range, inclusive.";
            };
          };
        }
      );
      default = {
        from = 7300;
        to = 7331;
      };
      description = ''
        The ports the servers started per stream bind to (ferricast's
        `--port-min` and `--port-max`), which `openFirewall` lets in.
        `null` leaves them to the system, which picks a free port each
        time: no firewall rule can name those, so devices only reach them
        with the firewall off or opened by other means.
      '';
    };
  };

  config = lib.mkIf cfg.enable {
    assertions = [
      {
        assertion = cfg.streamPorts == null || cfg.streamPorts.from <= cfg.streamPorts.to;
        message = "programs.ferricast.streamPorts.from must not be above streamPorts.to.";
      }
    ];

    environment.systemPackages = [ package ];

    networking.firewall = lib.mkIf cfg.openFirewall {
      allowedTCPPorts = ports.tcp;
      allowedUDPPorts = ports.udp;
      allowedTCPPortRanges = lib.optional (cfg.streamPorts != null) cfg.streamPorts;
      allowedUDPPortRanges = lib.optional (cfg.streamPorts != null) cfg.streamPorts;
    };
  };
}
