# Skia: the Nix sandbox has no network, so `freya-skia-bindings`'s
# build.rs gets its prebuilt archive through `SKIA_BINARIES_URL=file://…`.
# The key must match what the build script computes (repo hash + target +
# enabled features); a mismatch makes it fall back to a from-source build,
# which fails offline. `cargo build -vv` prints the key it wants
# ("TRYING TO DOWNLOAD AND INSTALL SKIA BINARIES: <tag>/<key>").
#
# Bump the tag and hash together with `freya-skia-bindings` in Cargo.lock:
# the hash is the first 20 characters of `git.sha1` in the crate's
# `.cargo_vcs_info.json`.
{
  fetchurl,
  runCommand,
  system,
}:
let
  skiaTag = "0.105.0-beta.5";
  skiaHash = "6a7e5d76555788b351d5";

  # freya-engine: textlayout, svg, webp; freya-winit on Linux: gl, vulkan,
  # x11, wayland (egl and ganesh follow); Skia's defaults: jpeg.
  linuxFeatures = "egl-ganesh-gl-jpegd-jpege-svg-textlayout-vulkan-wayland-webpd-webpe-x11";
  # freya-winit on macOS: metal.
  darwinFeatures = "ganesh-jpegd-jpege-metal-svg-textlayout-webpd-webpe";

  perSystem = {
    x86_64-linux = {
      triple = "x86_64-unknown-linux-gnu";
      features = linuxFeatures;
      hash = "sha256-xjHgsLCRicol7ywiXUHg1A5hjvfoQ75xg8e6+HJgwFw=";
    };
    aarch64-linux = {
      triple = "aarch64-unknown-linux-gnu";
      features = linuxFeatures;
      hash = "sha256-WmvkJb5ianDLRTzbmNtbp1ugetBq8cqfp7G/cLne2VM=";
    };
    aarch64-darwin = {
      triple = "aarch64-apple-darwin";
      features = darwinFeatures;
      hash = "sha256-2e5GVKr4xSzdcYIuXXYlclkKtYgHDJlzVzEqx+GiVMY=";
    };
  };

  cfg = perSystem.${system} or (throw "ferricast: no prebuilt Skia pinned for ${system}");
  skiaKey = "${skiaHash}-${cfg.triple}-${cfg.features}";
in
{
  # Directory holding `skia-binaries-<key>.tar.gz`, for the
  # `file://<dir>/skia-binaries-{key}.tar.gz` URL template.
  skia = runCommand "skia-binaries-${skiaTag}-${cfg.triple}" { } ''
    mkdir -p $out
    ln -s ${
      fetchurl {
        url = "https://github.com/marc2332/rust-skia/releases/download/${skiaTag}/skia-binaries-${skiaKey}.tar.gz";
        inherit (cfg) hash;
      }
    } $out/skia-binaries-${skiaKey}.tar.gz
  '';
}
