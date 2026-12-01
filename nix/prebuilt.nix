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
  skiaTag = "0.105.0-beta.3";
  skiaHash = "e174c2e0df7b34e6e225";

  # freya-engine: textlayout, svg, webp; freya-winit on Linux: gl, vulkan,
  # x11, wayland (egl and ganesh follow); Skia's defaults: jpeg.
  linuxFeatures = "egl-ganesh-gl-jpegd-jpege-svg-textlayout-vulkan-wayland-webpd-webpe-x11";

  perSystem = {
    x86_64-linux = {
      triple = "x86_64-unknown-linux-gnu";
      features = linuxFeatures;
      hash = "sha256-TG7HTlNBSPBZFGIfHaL+UHjcFBT8k55KRgZkh9XHq/A=";
    };
    aarch64-linux = {
      triple = "aarch64-unknown-linux-gnu";
      features = linuxFeatures;
      hash = "sha256-9NkK1mtNpZ4cS5a0G/ZQrqQ1VD+D02ZGzhdSONjrYkE=";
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
