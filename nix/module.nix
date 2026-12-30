# NixOS module for both ferricast packages:
#
# - `programs.ferricast`: the desktop app, with its tray and main window.
# - `services.ferricast`: `ferricast-service`, which sends and receives with
#   no tray and no main window, started with every graphical session and
#   configured over D-Bus.
#
# Each can let what it listens on through the firewall, pin the per-stream
# servers to a port range, run with the capabilities the Miracast receiver
# needs and let the `ferricast` group drive wpa_supplicant.
self:
{
  config,
  lib,
  pkgs,
  ...
}:
let
  app = config.programs.ferricast;
  service = config.services.ferricast;
  ports = import ./ports.nix;
  supplicantPolicy = import ./wpa-supplicant-policy.nix { inherit pkgs; };
  flakePackages = self.packages.${pkgs.stdenv.hostPlatform.system};
  appId = "rs.sergioribera.ferricast";
  capabilities = "cap_net_admin,cap_net_raw,cap_net_bind_service+ep";

  appName = app.package.meta.mainProgram;
  appWrapper = "${config.security.wrapperDir}/${appName}";
  serviceName = service.package.meta.mainProgram;
  serviceWrapper = "${config.security.wrapperDir}/${serviceName}";

  # FERRICAST_PORT_MIN and FERRICAST_PORT_MAX for a `streamPorts` value.
  portVars =
    streamPorts:
    lib.optionalAttrs (streamPorts != null) {
      FERRICAST_PORT_MIN = toString streamPorts.from;
      FERRICAST_PORT_MAX = toString streamPorts.to;
    };

  # The options both packages share; `what` names the program in their
  # descriptions.
  sharedOptions = what: {
    openFirewall = lib.mkOption {
      type = lib.types.bool;
      default = false;
      description = ''
        Open the firewall for what ${what} listens on: the AirPlay
        receiver (TCP 7000 and 7100, UDP 6000, 6001 and 7011), Miracast
        (TCP 7236 and 7250), the Chromecast receiver (TCP 8009), mDNS
        (UDP 5353) and `streamPorts` over TCP and UDP.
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
      default = ports.streams;
      defaultText = lib.literalExpression "{ from = ${toString ports.streams.from}; to = ${toString ports.streams.to}; }";
      description = ''
        The ports the servers ${what} starts per stream bind to
        (`--port-min` and `--port-max`), which `openFirewall` lets in.
        `null` leaves them to the system, which picks a free port each
        time: no firewall rule can name those, so devices only reach them
        with the firewall off or opened by other means.
      '';
    };

    miracast.capabilities = lib.mkOption {
      type = lib.types.bool;
      default = false;
      description = ''
        Run ${what} with the capabilities the Miracast receiver needs to
        build its Wi-Fi Direct group: `CAP_NET_ADMIN` (bring the group
        interface up and give it an address), `CAP_NET_RAW` (the DHCP
        client's raw socket) and `CAP_NET_BIND_SERVICE` (the DHCP server on
        port 67 as group owner). Without them Miracast fails with
        "Operation not permitted"; AirPlay and Chromecast do not need them.
        It runs from a security wrapper in {file}`/run/wrappers/bin`.

        Off by default: `CAP_NET_ADMIN` lets the process reconfigure any
        network interface, and the program parses what devices on the
        network send it, so it is granted only when asked for.
      '';
    };

    miracast.wifiDirect = lib.mkOption {
      type = lib.types.bool;
      default = false;
      description = ''
        Let the members of the `ferricast` group drive wpa_supplicant over
        D-Bus, which Miracast needs for Wi-Fi Direct, to send and to
        receive. The group is created empty; add users to it with
        `users.users.<name>.extraGroups`. Members of the `wpa_supplicant`
        group already have that access.

        Off by default: members can reconfigure Wi-Fi as far as
        wpa_supplicant allows.
      '';
    };
  };

  packageOption =
    attr: what:
    lib.mkOption {
      type = lib.types.package;
      default = flakePackages.${attr};
      defaultText = lib.literalExpression "ferricast.packages.\${system}.${attr}";
      description = ''
        The ${what} package. `miracast.capabilities` needs the flake's
        package: it runs the binary its `capable` attribute holds.
      '';
    };

  # What both packages ask of the system, for one of their configurations.
  sharedConfig = cfg: option: [
    {
      assertions = [
        {
          assertion = cfg.streamPorts == null || cfg.streamPorts.from <= cfg.streamPorts.to;
          message = "${option}.streamPorts.from must not be above streamPorts.to.";
        }
        {
          assertion = !cfg.miracast.capabilities || cfg.package ? capable;
          message = "${option}.miracast.capabilities needs a package with a `capable` attribute, like the flake's.";
        }
      ];

      networking.firewall = lib.mkIf cfg.openFirewall {
        allowedTCPPorts = ports.tcp;
        allowedUDPPorts = ports.udp;
        allowedTCPPortRanges = lib.optional (cfg.streamPorts != null) cfg.streamPorts;
        allowedUDPPortRanges = lib.optional (cfg.streamPorts != null) cfg.streamPorts;
      };
    }

    (lib.mkIf cfg.miracast.wifiDirect {
      services.dbus.packages = [ supplicantPolicy ];
      users.groups.${supplicantPolicy.group} = { };
    })

    # The wrapper raises the capabilities into the ambient set and runs the
    # binary itself, not a script; it clears LD_LIBRARY_PATH on the way, so
    # that binary carries the library paths in its RPATH.
    (lib.mkIf cfg.miracast.capabilities {
      security.wrappers.${cfg.package.meta.mainProgram} = {
        owner = "root";
        group = "root";
        setuid = false;
        inherit capabilities;
        source = "${cfg.package.capable}/bin/${cfg.package.meta.mainProgram}";
      };
    })
  ];

  appVars = portVars app.streamPorts;

  # Without capabilities the stream ports reach the app through its
  # launcher; flags or variables given by the user still win.
  appLauncher =
    if appVars == { } then
      app.package
    else
      pkgs.symlinkJoin {
        inherit (app.package) name meta;
        paths = [ app.package ];
        nativeBuildInputs = [ pkgs.makeWrapper ];
        postBuild = ''
          wrapProgram $out/bin/${appName} ${
            lib.concatStringsSep " " (lib.mapAttrsToList (k: v: "--set-default ${k} ${v}") appVars)
          }
        '';
      };

  # With capabilities the app runs from the security wrapper. The package
  # keeps its desktop entries and icons, the entries launching that
  # wrapper, and leaves out its own binary, which would run without them.
  appEntries = pkgs.runCommand app.package.name { inherit (app.package) meta; } ''
    mkdir -p $out/share/applications
    for dir in ${app.package}/share/*; do
      [ "$(basename "$dir")" = applications ] || ln -s "$dir" $out/share/
    done
    for entry in ${app.package}/share/applications/*.desktop; do
      sed -E 's|^Exec=[^ ]*|Exec=${appWrapper}|' "$entry" > $out/share/applications/$(basename "$entry")
    done
  '';
in
{
  options.programs.ferricast = {
    enable = lib.mkEnableOption "ferricast, a cast transmitter and receiver for AirPlay, Miracast and Chromecast";
    package = packageOption "default" "ferricast desktop app";
  }
  // sharedOptions "the app";

  options.services.ferricast = {
    enable = lib.mkEnableOption ''
      ferricast-service in every graphical session: it makes this computer a
      cast target and casts from it, with no tray icon and no window until
      a cast arrives. It asks for confirmation through a notification and
      is configured and driven over the session bus
      (`rs.sergioribera.ferricast.Service`), for instance from a settings
      panel. While it runs the desktop app leaves reception to it
    '';
    package = packageOption "ferricast-service" "ferricast service";
  }
  // sharedOptions "the service";

  config = lib.mkMerge [
    (lib.mkIf app.enable (
      lib.mkMerge (
        sharedConfig app "programs.ferricast"
        ++ [
          {
            environment.systemPackages = [ (if app.miracast.capabilities then appEntries else appLauncher) ];
          }

          (lib.mkIf app.miracast.capabilities {
            # The wrapper is a binary: the stream ports reach it from the
            # session.
            environment.sessionVariables = lib.mapAttrs (_: lib.mkDefault) appVars;

            # Starting with the session, turned on in the app, writes an
            # entry that names the binary in the store, which would run
            # without the capabilities. Only a drop-in: with the entry gone,
            # no unit exists.
            systemd.user.services."app-${appId}@autostart" = {
              overrideStrategy = "asDropin";
              enableDefaultPath = false;
              serviceConfig.ExecStart = [
                ""
                "${appWrapper} --autostart"
              ];
            };
          })
        ]
      )
    ))

    # The package's unit and D-Bus activation file, with the program the
    # module chose and the session it starts with.
    (lib.mkIf service.enable (
      lib.mkMerge (
        sharedConfig service "services.ferricast"
        ++ [
          {
            systemd.packages = [ service.package ];
            services.dbus.packages = [ service.package ];
            systemd.user.services.${serviceName} = {
              overrideStrategy = "asDropin";
              wantedBy = [ "graphical-session.target" ];
              environment = portVars service.streamPorts;
              serviceConfig.ExecStart = [
                ""
                (if service.miracast.capabilities then serviceWrapper else "${service.package}/bin/${serviceName}")
              ];
            };
          }
        ]
      )
    ))
  ];
}
