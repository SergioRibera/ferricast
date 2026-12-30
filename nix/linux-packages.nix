# The .deb and .rpm for Linux distributions, made with nfpm from the files
# of the tar.gz bundle (nix-bundle-app): the binary under /opt/ferricast
# with the libraries the host does not provide, the desktop entry, the
# icons and the AppStream metadata. On top of that bundle they:
#
# - grant the binary the capabilities the Miracast receiver needs to build
#   its Wi-Fi Direct group (CAP_NET_ADMIN for the interface and its
#   address, CAP_NET_RAW for the DHCP client, CAP_NET_BIND_SERVICE for the
#   DHCP server on port 67), with setcap after installing;
# - point the binary's RPATH at /opt/ferricast/lib: file capabilities run
#   it in secure mode, where the loader ignores an `$ORIGIN` outside the
#   system's library directories (and LD_LIBRARY_PATH);
# - ship the D-Bus policy that lets the `ferricast` group drive
#   wpa_supplicant (Wi-Fi Direct), and create that group, empty;
# - ship a firewalld service and a ufw application profile for the ports
#   in nix/ports.nix, which the administrator enables, and pin the
#   per-stream servers to the range those name;
# - with `session` (the receiver service, nix/receiver-service.nix), ship
#   its systemd user unit, D-Bus activation file and preset, and apply the
#   preset so the service starts with every graphical session.
#
# Every file outside /opt is named after the package, so `ferricast` and
# `ferricast-receiver` install side by side.
{
  pkgs,
  lib,
  bundler,
  info,
  drv,
  session ? null,
}:
let
  inherit (info) name version;
  ports = import ./ports.nix;
  inherit (ports.streams) from to;
  range = sep: "${toString from}${sep}${toString to}";

  tarball = bundler.bundle {
    inherit drv info;
    format = "tar.gz";
  };

  prefix = "/opt/${name}";
  bin = "${prefix}/bin/${name}";
  caps = "cap_net_admin,cap_net_raw,cap_net_bind_service+ep";

  firewalld = pkgs.writeText "${name}-firewalld.xml" ''
    <?xml version="1.0" encoding="utf-8"?>
    <service>
      <short>${info.displayName}</short>
      <description>${info.summary}: the AirPlay receiver, Miracast, mDNS discovery and the streams (${range "-"}).</description>
    ${lib.concatMapStrings (p: "  <port protocol=\"tcp\" port=\"${toString p}\"/>\n") ports.tcp}${
      lib.concatMapStrings (p: "  <port protocol=\"udp\" port=\"${toString p}\"/>\n") ports.udp
    }  <port protocol="tcp" port="${range "-"}"/>
      <port protocol="udp" port="${range "-"}"/>
    </service>
  '';

  ufw = pkgs.writeText "${name}-ufw" ''
    [${name}]
    title=${info.displayName}
    description=${info.summary}
    ports=${lib.concatMapStringsSep "," toString ports.tcp}/tcp|${
      lib.concatMapStringsSep "," toString ports.udp
    }/udp|${range ":"}/tcp|${range ":"}/udp
  '';

  # The session environment of systemd user managers (desktop sessions
  # included), read at login: the range the firewall definitions open.
  environment = pkgs.writeText "${name}-environment.conf" ''
    FERRICAST_PORT_MIN=${toString from}
    FERRICAST_PORT_MAX=${toString to}
  '';

  supplicantPolicy = import ./wpa-supplicant-policy.nix { inherit pkgs; };
  supplicantPolicyFile = "share/dbus-1/system.d/${group}-wpa_supplicant.conf";
  supplicantPolicyDst = "/usr/share/dbus-1/system.d/${name}-wpa_supplicant.conf";
  inherit (supplicantPolicy) group;

  # The system bus reads its policies again: dbus-broker (Fedora, Arch)
  # does not watch the folder.
  reloadBus = ''
    busctl call org.freedesktop.DBus /org/freedesktop/DBus org.freedesktop.DBus ReloadConfig \
      >/dev/null 2>&1 || true
  '';

  # Turned on for every user's session through its preset, and off again
  # only when the package goes (rpm: 0 left; deb: remove or purge), not
  # on an upgrade.
  sessionPostinstall = lib.optionalString (session != null) ''
    systemctl --global preset ${session.unit} >/dev/null 2>&1 || true
  '';
  sessionPostremove = lib.optionalString (session != null) ''
    case "$1" in
      0 | remove | purge) systemctl --global disable ${session.unit} >/dev/null 2>&1 || true ;;
    esac
  '';

  postremove = pkgs.writeText "${name}-postremove.sh" ''
    #!/bin/sh
    ${reloadBus}
    ${sessionPostremove}
    exit 0
  '';

  postinstall = pkgs.writeText "${name}-postinstall.sh" ''
    #!/bin/sh
    # The D-Bus policy for Wi-Fi Direct lets in this group's members.
    if ! getent group ${group} >/dev/null 2>&1; then
      groupadd --system ${group} || echo "${name}: could not create the ${group} group." >&2
    fi
    ${reloadBus}
    echo "${name}: Miracast over Wi-Fi Direct needs your user in the ${group} group:" >&2
    echo "${name}:   sudo usermod -aG ${group} \$USER   (then log out and back in)" >&2

    # Miracast as a receiver builds its own Wi-Fi Direct group: it needs
    # these capabilities on the binary. Everything else works without them.
    caps=${caps}
    bin=${bin}
    setcap=$(command -v setcap 2>/dev/null || true)
    for candidate in /usr/sbin/setcap /sbin/setcap; do
      [ -n "$setcap" ] && break
      [ -x "$candidate" ] && setcap=$candidate
    done
    if [ -z "$setcap" ]; then
      echo "${name}: setcap not found (libcap2-bin on Debian and Ubuntu, libcap on Fedora)." >&2
      echo "${name}: receiving Miracast needs: sudo setcap $caps $bin" >&2
    elif ! "$setcap" "$caps" "$bin"; then
      echo "${name}: could not grant the capabilities Miracast needs to receive." >&2
      echo "${name}: try: sudo setcap $caps $bin" >&2
    fi
    ${sessionPostinstall}
    exit 0
  '';

  license = "${pkgs.spdx-license-list-data.text}/text/GPL-3.0-or-later.txt";

  copyright = pkgs.writeText "${name}-copyright" ''
    Format: https://www.debian.org/doc/packaging-manuals/copyright-format/1.0/
    Upstream-Name: ${name}
    Source: ${info.homepage}

    Files: *
    Copyright: ${info.maintainer}
    License: GPL-3.0-or-later
     On Debian systems, the complete text of the GNU General Public License
     version 3 can be found in /usr/share/common-licenses/GPL-3.
  '';

  # What the binary loads (NEEDED, and dlopen for the window system); the
  # libraries the bundle ships are not listed.
  debDepends = [
    "libc6 (>= 2.44)"
    "libgcc-s1"
    "libasound2t64 | libasound2"
    "libegl1"
    "libgl1"
    "libgbm1"
    "libfontconfig1"
    "libfreetype6"
    "libpipewire-0.3-0t64 | libpipewire-0.3-0"
    "libva2"
    "libva-drm2"
    "libxkbcommon0"
    "libx11-6"
    "libxext6"
  ];
  debRecommends = [
    "libcap2-bin"
    "pipewire"
    "wpasupplicant"
    "libwayland-client0"
    "libvulkan1"
  ];

  # By soname, which Fedora and openSUSE packages both provide.
  rpmDepends = [
    "libc.so.6(GLIBC_2.44)(64bit)"
    "libgcc_s.so.1()(64bit)"
    "libasound.so.2()(64bit)"
    "libEGL.so.1()(64bit)"
    "libGL.so.1()(64bit)"
    "libgbm.so.1()(64bit)"
    "libfontconfig.so.1()(64bit)"
    "libfreetype.so.6()(64bit)"
    "libpipewire-0.3.so.0()(64bit)"
    "libva.so.2()(64bit)"
    "libva-drm.so.2()(64bit)"
    "libxkbcommon.so.0()(64bit)"
    "libX11.so.6()(64bit)"
    "libXext.so.6()(64bit)"
  ];
  rpmRecommends = [
    "/usr/sbin/setcap"
    "pipewire"
    "wpa_supplicant"
    "libwayland-client.so.0()(64bit)"
    "libvulkan.so.1()(64bit)"
  ];

  # Debian points at its own copy of the GPL; RPM ships the text, marked
  # as the license (%license).
  formats = {
    deb = {
      depends = debDepends;
      recommends = debRecommends;
      contents = [
        {
          src = "${copyright}";
          dst = "/usr/share/doc/${name}/copyright";
          file_info.mode = 420;
        }
      ];
    };
    rpm = {
      depends = rpmDepends;
      recommends = rpmRecommends;
      contents = [
        {
          src = "${license}";
          dst = "/usr/share/licenses/${name}/LICENSE";
          type = "license";
          file_info.mode = 420;
        }
      ];
    };
  };

  configFor =
    packager:
    builtins.toJSON {
      inherit name version;
      release = 1;
      arch = pkgs.stdenv.hostPlatform.go.GOARCH;
      platform = "linux";
      inherit (info) maintainer homepage license;
      # The first line is the short description.
      description = "${info.summary}\n${info.description}.";
      # Every date in the package is the bundles' one.
      mtime = "1980-01-01T00:00:00Z";
      section = "video";
      priority = "optional";
      rpm = {
        inherit (info) summary;
        group = "Applications/Multimedia";
      };
      inherit (formats.${packager}) depends recommends;
      scripts = {
        postinstall = "${postinstall}";
        postremove = "${postremove}";
      };
      contents = [
        {
          src = "stage/opt";
          dst = "/opt";
          type = "tree";
        }
        {
          src = "stage/usr";
          dst = "/usr";
          type = "tree";
        }
        {
          src = "${firewalld}";
          dst = "/usr/lib/firewalld/services/${name}.xml";
          file_info.mode = 420;
        }
        {
          src = "${supplicantPolicy}/${supplicantPolicyFile}";
          dst = supplicantPolicyDst;
          file_info.mode = 420;
        }
        {
          src = "${environment}";
          dst = "/usr/lib/environment.d/60-${name}.conf";
          file_info.mode = 420;
        }
        {
          src = "${ufw}";
          dst = "/etc/ufw/applications.d/${name}";
          type = "config|noreplace";
          file_info.mode = 420;
        }
      ]
      ++ formats.${packager}.contents
      ++ sessionContents;
    };

  sessionContents = lib.optionals (session != null) (
    map
      (path: {
        src = "${session}/${path}";
        dst = "/usr/${path}";
        file_info.mode = 420;
      })
      [
        "lib/systemd/user/${session.unit}"
        "lib/systemd/user-preset/80-${name}.preset"
        "share/dbus-1/services/${session.busName}.service"
      ]
  );

  mkPackage =
    packager:
    pkgs.runCommand "${name}-${version}-${packager}"
      {
        nativeBuildInputs = [
          pkgs.nfpm
          pkgs.patchelf
          pkgs.gnutar
          pkgs.gzip
        ];
        passAsFile = [ "config" ];
        config = configFor packager;
        passthru = { inherit tarball; };
      }
      ''
        tar -xzf ${tarball}/${tarball.passthru.outFile}
        mv ${name}-${version} stage
        mkdir -p stage/usr
        ${lib.optionalString (session != null) ''
          # The icons belong to the app's package; both install together.
          rm -rf stage/usr/share/icons
        ''}
        chmod -R u+w,go-w stage
        patchelf --set-rpath ${prefix}/lib stage${bin}
        find stage -exec touch -h -d @315532800 {} +
        mkdir -p $out
        nfpm package --config "$configPath" --packager ${packager} --target $out/
      '';
in
{
  deb = mkPackage "deb";
  rpm = mkPackage "rpm";
}
