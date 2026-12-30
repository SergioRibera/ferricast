# Native desktop build of the `ferricast-gui` binary (crane) for Linux and
# macOS, shipped as `ferricast`: the name the desktop entry and the D-Bus
# activation use. On Linux the same build makes `ferricast-service`, the
# service with no tray and no main window, configured over D-Bus, which
# ships as a package of its own. Windows is cross-built in nix/windows.nix.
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
  service = "ferricast-service";
  inherit (pkgs.stdenv.hostPlatform) isLinux isDarwin;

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
      # The mark on the main window's folded sidebar.
      ../assets/brand/symbol/ferricast-symbol.svg
      # The launcher icon istmo-build reads (crates/gui/istmo.toml); on
      # Windows it becomes the executable's icon.
      ../assets/brand/png/ferricast-symbol-1024.png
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

  # ScreenCaptureKit captures the system sound from macOS 13 on.
  macosMinimum = "13.0";

  meta = {
    description = "Send and receive screen casts over AirPlay, Miracast and Chromecast";
    homepage = "https://github.com/SergioRibera/ferricast";
    # The default `airplay` feature links ferricast-fairplay.
    license = lib.licenses.gpl3Plus;
    mainProgram = pname;
  };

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
    cargoExtraArgs =
      "--locked -p ${crate} --bin ${crate}" + lib.optionalString isLinux " --bin ${service}";
    doCheck = false;

    nativeBuildInputs = with pkgs; [
      pkg-config
      # aws-lc-sys (rustls' default provider) builds its C with cmake.
      cmake
      perl
      # bindgen: libspa, pipewire, cros-libva, fdk-aac; coreaudio on macOS.
      rustPlatform.bindgenHook
    ];
    buildInputs =
      lib.optionals isLinux (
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
        ++ dlopenLibs
      )
      ++ lib.optionals isDarwin [
        pkgs.libiconv
        # ScreenCaptureKit with audio capture needs the macOS 13 SDK.
        pkgs.apple-sdk_15
        (pkgs.darwinMinVersionHook macosMinimum)
      ];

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
      meta = meta // {
        platforms = lib.platforms.linux ++ lib.platforms.darwin;
      };
    }
  );

  desktopItem = pkgs.makeDesktopItem {
    name = pname;
    desktopName = pname;
    genericName = "Cast transmitter and receiver";
    comment = meta.description;
    exec = "${pname} %U";
    icon = pname;
    categories = [
      "Network"
      "AudioVideo"
      "Video"
      "RemoteAccess"
    ];
    mimeTypes = [ "x-scheme-handler/${pname}" ];
    startupWMClass = pname;
  };

  # The service's systemd unit, D-Bus activation and preset, starting
  # `exec`.
  serviceSession = exec: import ./service-session.nix { inherit pkgs exec; };

  serviceMeta = meta // {
    description = "Send and receive screen casts over AirPlay, Miracast and Chromecast as a session service, configured over D-Bus";
    mainProgram = service;
    platforms = lib.platforms.linux;
  };

  # The binary the NixOS module grants network capabilities to (Miracast
  # builds its Wi-Fi Direct group: addresses, DHCP). The capability wrapper
  # drops LD_LIBRARY_PATH before it runs the program, so what the shell
  # wrapper below puts there goes into the RPATH instead, in the same order
  # and ahead of the build's.
  capableBinary =
    name:
    pkgs.runCommand "${name}-capable-${version}"
      {
        nativeBuildInputs = [ pkgs.patchelf ];
        inherit (unwrapped) meta;
      }
      ''
        install -Dm755 ${unwrapped}/bin/${name} $out/bin/${name}
        bin=$out/bin/${name}
        patchelf --set-rpath "/run/opengl-driver/lib:${lib.makeLibraryPath dlopenLibs}:$(patchelf --print-rpath "$bin")" "$bin"
      '';
  capable = capableBinary pname;
  serviceCapable = capableBinary service;

  wrapBinary = name: ''
    makeWrapper ${unwrapped}/bin/${name} $out/bin/${name} \
      --prefix LD_LIBRARY_PATH : /run/opengl-driver/lib:${lib.makeLibraryPath dlopenLibs}
  '';

  # `/run/opengl-driver/lib` first: on NixOS it holds the proprietary
  # driver's libcuda / libnvidia-encode, which NVENC and NVDEC dlopen.
  wrapped =
    if isLinux then
      pkgs.runCommand "${pname}-${version}"
        {
          nativeBuildInputs = [ pkgs.makeWrapper ];
          inherit (unwrapped) meta;
          passthru = { inherit unwrapped capable; };
        }
        ''
          ${wrapBinary pname}
          # What a desktop needs to list the app once it is installed.
          install -Dm644 -t $out/share/applications ${desktopItem}/share/applications/*
          mkdir -p $out/share/icons
          cp -r ${../assets/brand/icon/linux/hicolor} $out/share/icons/hicolor
        ''
    else
      unwrapped;

  # The service on its own, with its unit, activation file and preset.
  serviceWrapped =
    pkgs.runCommand "${service}-${version}"
      {
        nativeBuildInputs = [ pkgs.makeWrapper ];
        meta = serviceMeta;
        passthru = {
          inherit unwrapped;
          capable = serviceCapable;
        };
      }
      ''
        ${wrapBinary service}
        cp -r --no-preserve=mode ${serviceSession "@out@/bin/${service}"}/. $out/
        find $out/lib/systemd $out/share/dbus-1 -type f -exec sed -i "s|@out@|$out|g" {} +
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

  # What the bundles package; on macOS the binary as built. On Linux,
  # nix-bundle-app copies every library of the
  # binary's closure, and the build RPATH keeps PipeWire (with GStreamer,
  # FFmpeg and BlueZ behind it), libva and X11 in that closure although the
  # host provides them. Keeping only the RPATH entries that resolve a
  # NEEDED library the host does not provide leaves libstdc++ and x264.
  bundledBinary =
    name:
    if isLinux then
      pkgs.runCommand "${name}-bundled-${version}"
        {
          nativeBuildInputs = [ pkgs.patchelf ];
          inherit (unwrapped) meta;
        }
        ''
          install -Dm755 ${unwrapped}/bin/${name} $out/bin/${name}
          bin=$out/bin/${name}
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
        ''
    else
      unwrapped;
  bundled = bundledBinary pname;
  # The service alone, for its own packages (Linux).
  serviceBundled = bundledBinary service;

in
{
  inherit
    pname
    version
    cargoArtifacts
    unwrapped
    capable
    wrapped
    bundled
    service
    serviceWrapped
    serviceBundled
    serviceSession
    hostLibs
    prebuilt
    src
    meta
    macosMinimum
    ;
}
