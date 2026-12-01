# Desktop build of the `ferricast-gui` binary (crane), shipped as
# `ferricast`: the name the desktop entry and the D-Bus activation use.
{
  pkgs,
  lib,
  craneLib,
  system,
}:
let
  manifest = lib.importTOML ../crates/gui/Cargo.toml;
  inherit (manifest.package) version;
  pname = "ferricast";
  crate = "ferricast-gui";

  prebuilt = pkgs.callPackage ./prebuilt.nix { inherit system; };

  # Only what the build reads: docs, design or CI edits do not rebuild it.
  src = lib.fileset.toSource {
    root = ../.;
    fileset = lib.fileset.unions [
      ../Cargo.toml
      ../Cargo.lock
      ../src
      ../crates
      # Discovery icons embedded by the AirPlay and Chromecast crates.
      ../assets/airplay.svg
      ../assets/chromecast.svg
    ];
  };

  # winit, glutin and ash load these at run time. The Nix wrapper puts them
  # on LD_LIBRARY_PATH; bundles leave them to the host, whose GPU driver
  # stack must win.
  dlopenLibs = with pkgs; [
    libGL
    vulkan-loader
    wayland
    libxkbcommon
    libx11
    libxcursor
    libxrandr
    libxi
  ];

  commonArgs = {
    inherit
      src
      pname
      version
      ;
    strictDeps = true;
    # Read from the repository, not from `src`: no build at evaluation.
    cargoLock = ../Cargo.lock;
    cargoToml = ../crates/gui/Cargo.toml;
    cargoExtraArgs = "--locked -p ${crate} --bin ${crate}";
    doCheck = false;

    nativeBuildInputs = with pkgs; [
      pkg-config
      # aws-lc-sys (rustls' default provider) builds its C with cmake.
      cmake
      perl
      # bindgen: libspa, pipewire, cros-libva, fdk-aac.
      rustPlatform.bindgenHook
    ];
    buildInputs =
      with pkgs;
      [
        fontconfig
        freetype
        libxcb
        pipewire
        libva
        x264
        fdk_aac
        alsa-lib
        dbus
        libgbm
        libdrm
      ]
      ++ dlopenLibs;

    SKIA_BINARIES_URL = "file://${prebuilt.skia}/skia-binaries-{key}.tar.gz";
  };

  cargoArtifacts = craneLib.buildDepsOnly commonArgs;

  unwrapped = craneLib.buildPackage (
    commonArgs
    // {
      inherit cargoArtifacts;
      postInstall = ''
        mv $out/bin/${crate} $out/bin/${pname}
      '';
      meta = {
        description = "Send and receive screen casts over AirPlay, Miracast and Chromecast";
        homepage = "https://github.com/SergioRibera/ferricast";
        # The default `airplay` feature links ferricast-fairplay.
        license = lib.licenses.gpl3Plus;
        mainProgram = pname;
        platforms = lib.platforms.linux;
      };
    }
  );

  # `/run/opengl-driver/lib` first: on NixOS it holds the proprietary
  # driver's libcuda / libnvidia-encode, which NVENC and NVDEC dlopen.
  wrapped =
    pkgs.runCommand "${pname}-${version}"
      {
        nativeBuildInputs = [ pkgs.makeWrapper ];
        inherit (unwrapped) meta;
        passthru = { inherit unwrapped; };
      }
      ''
        makeWrapper ${unwrapped}/bin/${pname} $out/bin/${pname} \
          --prefix LD_LIBRARY_PATH : /run/opengl-driver/lib:${lib.makeLibraryPath dlopenLibs}
      '';

  # Library name prefixes the bundles take from the target system
  # (nix-bundle-app `info.hostLibs`): its defaults, plus PipeWire, whose
  # client library loads SPA plugins from paths compiled into it and must
  # speak the host daemon's protocol.
  hostLibs = [
    "libGL"
    "libGLX"
    "libGLdispatch"
    "libOpenGL"
    "libEGL"
    "libGLESv1_CM"
    "libGLESv2"
    "libvulkan"
    "libgbm"
    "libdrm"
    "libnvidia"
    "libcuda"
    "libva"
    "libvdpau"
    "libfontconfig"
    "libfreetype"
    "libxkbcommon"
    "libX11"
    "libxcb"
    "libasound"
    "libpipewire"
  ];

  # What the bundles package. nix-bundle-app copies every library of the
  # binary's closure, and the build RPATH keeps PipeWire (with GStreamer,
  # FFmpeg and BlueZ behind it), libva and X11 in that closure although the
  # host provides them. Keeping only the RPATH entries that resolve a
  # NEEDED library the host does not provide leaves libstdc++ and x264.
  bundled =
    pkgs.runCommand "${pname}-bundled-${version}"
      {
        nativeBuildInputs = [ pkgs.patchelf ];
        inherit (unwrapped) meta;
      }
      ''
        install -Dm755 ${unwrapped}/bin/${pname} $out/bin/${pname}
        bin=$out/bin/${pname}
        keep=()
        for needed in $(patchelf --print-needed "$bin"); do
          case "$needed" in
            ${lib.concatMapStringsSep "|" (p: "${p}.so*|${p}-*.so*|${p}_*.so*") hostLibs}) continue ;;
          esac
          for dir in $(patchelf --print-rpath "$bin" | tr ':' ' '); do
            if [ -e "$dir/$needed" ]; then
              keep+=("$dir")
              break
            fi
          done
        done
        patchelf --set-rpath "$(printf '%s\n' "''${keep[@]}" | sort -u | paste -sd:)" "$bin"
      '';
in
{
  inherit
    pname
    version
    cargoArtifacts
    unwrapped
    wrapped
    bundled
    hostLibs
    prebuilt
    ;
}
