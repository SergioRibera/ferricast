# The session pieces of the ferricast service (`ferricast-service`): a
# systemd user unit tied to the graphical session, the D-Bus activation file
# that lets a settings panel start it by talking to it, and a preset that
# turns it on in every session where the distribution allows presets.
#
# `exec` is the binary the unit and the activation start. The files land
# where systemd and the session bus look in a package: lib/systemd/user,
# lib/systemd/user-preset and share/dbus-1/services.
{
  pkgs,
  exec,
}:
let
  unit = "ferricast-service.service";
  busName = "rs.sergioribera.ferricast.Service";
in
pkgs.runCommand "ferricast-service-session"
  {
    passthru = { inherit unit busName; };
  }
  ''
    install -Dm644 /dev/stdin $out/lib/systemd/user/${unit} <<'EOF'
    [Unit]
    Description=ferricast service: cast to and from this computer over AirPlay, Chromecast and Miracast
    Documentation=https://github.com/SergioRibera/ferricast
    # Its windows and its sound live in the graphical session.
    PartOf=graphical-session.target
    After=graphical-session.target

    [Service]
    Type=dbus
    BusName=${busName}
    ExecStart=${exec}
    Restart=on-failure
    RestartSec=5

    [Install]
    WantedBy=graphical-session.target
    EOF

    install -Dm644 /dev/stdin $out/share/dbus-1/services/${busName}.service <<'EOF'
    [D-BUS Service]
    Name=${busName}
    Exec=${exec}
    SystemdService=${unit}
    EOF

    install -Dm644 /dev/stdin $out/lib/systemd/user-preset/80-ferricast-service.preset <<'EOF'
    enable ${unit}
    EOF
  ''
