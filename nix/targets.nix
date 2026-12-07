# Release matrix — single source of truth for what gets built where.
#
# `nix run .#matrix` serialises this into the JSON a release workflow fans
# out over, so adding a platform/format here is the only change needed to
# ship it.
#
# kind = "nix"   → built and bundled natively on `runner` by Nix
#                  (nix/package.nix).
# kind = "cross" → cross-built on `runner` (x86_64-linux) and bundled there
#                  (nix/windows.nix).
#
# Every system needs a prebuilt Skia pinned in nix/prebuilt.nix (Windows:
# nix/windows.nix).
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
    aarch64-darwin = {
      kind = "nix";
      runner = "macos-latest";
      formats = [
        "app"
        "dmg"
        "pkg"
        "tar.gz"
      ];
    };
    x86_64-windows = {
      kind = "cross";
      runner = "ubuntu-latest";
      formats = [
        "nsis"
        "msi"
        "zip"
      ];
    };
  };
}
