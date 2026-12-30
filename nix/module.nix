# NixOS module: installs ferricast and, when asked, lets what it listens on
# through the firewall and grants the Miracast receiver the network
# capabilities it needs.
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
  name = cfg.package.meta.mainProgram;
  caps = cfg.miracast.capabilities;
  supplicantPolicy = import ./wpa-supplicant-policy.nix { inherit pkgs; };
  wrapperPath = "${config.security.wrapperDir}/${name}";
  receiver = "ferricast-receiver";
  receiverWrapperPath = "${config.security.wrapperDir}/${receiver}";
  appId = "rs.sergioribera.ferricast";

  portVars = lib.optionalAttrs (cfg.streamPorts != null) {
    FERRICAST_PORT_MIN = toString cfg.streamPorts.from;
    FERRICAST_PORT_MAX = toString cfg.streamPorts.to;
  };

  # The servers started per stream (HLS for Chromecast, Cast Streaming,
  # AirPlay timing and control, the Miracast stream received) take a free
  # port each time. Pinning them to a range gives the firewall something to
  # name; flags or variables given by the user still win.
  wrappedPackage =
    if portVars == { } then
      cfg.package
    else
      pkgs.symlinkJoin {
        inherit (cfg.package) name meta;
        paths = [ cfg.package ];
        nativeBuildInputs = [ pkgs.makeWrapper ];
        postBuild = ''
          wrapProgram $out/bin/${name} ${
            lib.concatStringsSep " " (lib.mapAttrsToList (k: v: "--set-default ${k} ${v}") portVars)
          }
        '';
      };

  # With capabilities the program runs from the security wrapper. The
  # package keeps its desktop entries and icons, the entries launching that
  # wrapper, and leaves out its own binary, which would run without them.
  capablePackage = pkgs.runCommand cfg.package.name { inherit (cfg.package) meta; } ''
    mkdir -p $out/share/applications
    for dir in ${cfg.package}/share/*; do
      [ "$(basename "$dir")" = applications ] || ln -s "$dir" $out/share/
    done
    for entry in ${cfg.package}/share/applications/*.desktop; do
      sed -E 's|^Exec=[^ ]*|Exec=${wrapperPath}|' "$entry" > $out/share/applications/$(basename "$entry")
    done
  '';
in
{
  options.programs.ferricast = {
    enable = lib.mkEnableOption "ferricast, a cast transmitter and receiver for AirPlay, Miracast and Chromecast";

    package = lib.mkOption {
      type = lib.types.package;
      default = self.packages.${pkgs.stdenv.hostPlatform.system}.default;
      defaultText = lib.literalExpression "ferricast.packages.\${system}.default";
      description = ''
        The ferricast package to install. `miracast.capabilities` needs
        the flake's package: it runs the binary its `capable` attribute
        holds.
      '';
    };

    openFirewall = lib.mkOption {
      type = lib.types.bool;
      default = false;
      description = ''
        Open the firewall for what ferricast listens on: the AirPlay
        receiver (TCP 7000 and 7100, UDP 6000, 6001 and 7011), Miracast
        (TCP 7236 and 7250), the Chromecast receiver (TCP 8009), mDNS
        (UDP 5353) and `streamPorts` over TCP
        and UDP.
      '';
    };

    miracast.capabilities = lib.mkOption {
      type = lib.types.bool;
      default = false;
      description = ''
        Run ferricast with the capabilities the Miracast receiver needs to
        build its Wi-Fi Direct group on Linux: `CAP_NET_ADMIN` (bring the
        group interface up and give it an address), `CAP_NET_RAW` (the DHCP
        client's raw socket) and `CAP_NET_BIND_SERVICE` (the DHCP server on
        port 67 as group owner). Without them Miracast fails with
        "Operation not permitted"; AirPlay and Chromecast do not need them.

        It installs `security.wrappers.ferricast`, which every user runs
        from {file}`/run/wrappers/bin/ferricast`: first on `PATH`, and what
        the desktop entry launches. `streamPorts` then reaches the program
        as session variables (`FERRICAST_PORT_MIN`, `FERRICAST_PORT_MAX`)
        instead of through the package's launcher script.

        Off by default: `CAP_NET_ADMIN` lets the process reconfigure any
        network interface, and the app parses what devices on the network
        send it, so it is granted only when asked for.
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

    receiverService.enable = lib.mkOption {
      type = lib.types.bool;
      default = false;
      description = ''
        Run the receiver service, `ferricast-receiver`, in every
        graphical session: what makes this computer a cast target, with no
        tray icon and no window until a cast arrives. It asks for
        confirmation through a notification and is configured over the
        session bus (`rs.sergioribera.ferricast.Receiver`), for instance
        from a settings panel. While it runs the desktop app leaves
        reception to it.

        With `miracast.capabilities` it runs from its own security
        wrapper, {file}`/run/wrappers/bin/ferricast-receiver`.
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
        The ports the servers started per stream bind to (ferricast's
        `--port-min` and `--port-max`), which `openFirewall` lets in.
        `null` leaves them to the system, which picks a free port each
        time: no firewall rule can name those, so devices only reach them
        with the firewall off or opened by other means.
      '';
    };
  };

  config = lib.mkIf cfg.enable (
    lib.mkMerge [
      {
        assertions = [
          {
            assertion = cfg.streamPorts == null || cfg.streamPorts.from <= cfg.streamPorts.to;
            message = "programs.ferricast.streamPorts.from must not be above streamPorts.to.";
          }
          {
            assertion = !caps || cfg.package ? capable;
            message = "programs.ferricast.miracast.capabilities needs a package with a `capable` attribute, like the flake's.";
          }
        ];

        environment.systemPackages = [ (if caps then capablePackage else wrappedPackage) ];

        networking.firewall = lib.mkIf cfg.openFirewall {
          allowedTCPPorts = ports.tcp;
          allowedUDPPorts = ports.udp;
          allowedTCPPortRanges = lib.optional (cfg.streamPorts != null) cfg.streamPorts;
          allowedUDPPortRanges = lib.optional (cfg.streamPorts != null) cfg.streamPorts;
        };
      }

      # The package's unit and D-Bus activation file, with the program the
      # module chose and the session it starts with.
      (lib.mkIf cfg.receiverService.enable {
        assertions = [
          {
            assertion = cfg.package ? receiverSession;
            message = "programs.ferricast.receiverService needs a package with the receiver service, like the flake's.";
          }
        ];
        systemd.packages = [ cfg.package ];
        services.dbus.packages = [ cfg.package ];
        systemd.user.services.${receiver} = {
          overrideStrategy = "asDropin";
          wantedBy = [ "graphical-session.target" ];
          environment = lib.mkIf (!caps) portVars;
          serviceConfig.ExecStart = [
            ""
            (if caps then receiverWrapperPath else "${cfg.package}/bin/${receiver}")
          ];
        };
      })

      (lib.mkIf (cfg.receiverService.enable && caps) {
        security.wrappers.${receiver} = {
          owner = "root";
          group = "root";
          setuid = false;
          capabilities = "cap_net_admin,cap_net_raw,cap_net_bind_service+ep";
          source = "${cfg.package.capable}/bin/${receiver}";
        };
      })

      (lib.mkIf cfg.miracast.wifiDirect {
        services.dbus.packages = [ supplicantPolicy ];
        users.groups.${supplicantPolicy.group} = { };
      })

      # The wrapper raises the capabilities into the ambient set and runs
      # the binary itself, not a script; it clears LD_LIBRARY_PATH on the
      # way, so that binary carries the library paths in its RPATH.
      (lib.mkIf caps {
        security.wrappers.${name} = {
          owner = "root";
          group = "root";
          setuid = false;
          capabilities = "cap_net_admin,cap_net_raw,cap_net_bind_service+ep";
          source = "${cfg.package.capable}/bin/${name}";
        };

        environment.sessionVariables = lib.mapAttrs (_: lib.mkDefault) portVars;

        # Starting with the session, turned on in the app, writes an entry
        # that names the binary in the store, which would run without the
        # capabilities. Only a drop-in: with the entry gone, no unit exists.
        systemd.user.services."app-${appId}@autostart" = {
          overrideStrategy = "asDropin";
          enableDefaultPath = false;
          serviceConfig.ExecStart = [
            ""
            "${wrapperPath} --autostart"
          ];
        };
      })
    ]
  );
}
