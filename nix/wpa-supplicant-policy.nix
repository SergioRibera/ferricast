# The D-Bus policy that lets the members of one group drive wpa_supplicant,
# which Miracast over Wi-Fi Direct needs to send and to receive.
# Distributions let in root only (Fedora, Arch) or a group of their own
# (`netdev` on Debian, `wpa_supplicant` on NixOS); NetworkManager only
# starts Wi-Fi Direct connections, it cannot accept them.
#
# Members can reconfigure Wi-Fi as far as wpa_supplicant allows, so the
# group starts empty and the administrator adds users to it. The name is
# `SUPPLICANT_GROUP` in crates/miracast/src/transport/linux_p2p.rs.
{ pkgs }:
let
  group = "ferricast";
in
(pkgs.writeTextDir "share/dbus-1/system.d/${group}-wpa_supplicant.conf" ''
  <!DOCTYPE busconfig PUBLIC "-//freedesktop//DTD D-BUS Bus Configuration 1.0//EN"
   "http://www.freedesktop.org/standards/dbus/1.0/busconfig.dtd">
  <busconfig>
    <policy group="${group}">
      <allow send_destination="fi.w1.wpa_supplicant1"/>
      <allow receive_sender="fi.w1.wpa_supplicant1" receive_type="signal"/>
    </policy>
  </busconfig>
'').overrideAttrs
  { passthru = { inherit group; }; }
