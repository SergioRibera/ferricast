# The ports with a fixed number that ferricast listens on, for whatever
# opens a firewall: the installers' rules and the NixOS module.
{
  tcp = [
    # AirPlay receiver: control and mirroring.
    7000
    7100
    # Miracast: RTSP as a source, MS-MICE signalling as a sink.
    7236
    7250
  ];
  udp = [
    # mDNS discovery and advertising.
    5353
    # AirPlay receiver: audio data and control, timing.
    6000
    6001
    7011
  ];
}
