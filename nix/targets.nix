# Release matrix — single source of truth for what gets built where.
#
# `nix run .#matrix` serialises this into the JSON a release workflow fans
# out over, so adding a platform/format here is the only change needed to
# ship it.
#
# kind = "nix" → built and bundled natively on `runner` by Nix.
#
# Every system needs a prebuilt Skia pinned in nix/prebuilt.nix. Linux only
# for now: nix/package.nix links the Linux libraries (PipeWire, VA-API,
# D-Bus, ALSA) and has no macOS or Windows build yet.
{
  desktop = {
    x86_64-linux = {
      kind = "nix";
      runner = "ubuntu-latest";
      formats = [
        "appimage"
        "deb"
        "rpm"
        "tar.gz"
      ];
    };
    aarch64-linux = {
      kind = "nix";
      runner = "ubuntu-24.04-arm";
      formats = [
        "appimage"
        "deb"
        "rpm"
        "tar.gz"
      ];
    };
  };
}
