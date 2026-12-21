# The ports with a fixed number that ferricast listens on, for whatever
# opens a firewall: the installers' rules, the NixOS module and the
# firewalld / ufw definitions the .deb and .rpm ship.
{
  tcp = [
    # AirPlay receiver: control and mirroring.
    7000
    7100
    # Miracast: RTSP as a source, MS-MICE signalling as a sink.
    7236
    7250
    # Chromecast receiver: Cast V2 over TLS.
    8009
  ];
  udp = [
    # mDNS discovery and advertising.
    5353
    # AirPlay receiver: audio data and control, timing.
    6000
    6001
    7011
  ];
  # The range the servers started per stream (HLS, Cast Streaming, the
  # AirPlay and Miracast streams) are pinned to (FERRICAST_PORT_MIN and
  # FERRICAST_PORT_MAX), so a firewall rule can name them.
  streams = {
    from = 7300;
    to = 7331;
  };
}
