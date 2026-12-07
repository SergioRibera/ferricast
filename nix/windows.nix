# Cross build of `ferricast-gui` for `x86_64-pc-windows-msvc` from Linux.
#
# rust-skia only publishes prebuilt Skia for the MSVC ABI, so a mingw
# build is off the table. The MSVC target is built here with LLVM:
# clang-cl + lld-link against the Windows SDK and CRT that `xwin`
# downloads from Microsoft (fixed-output, versions pinned below).
{
  pkgs,
  lib,
  crane,
  toolchain,
  src,
  pname,
  version,
  meta,
}:
let
  target = "x86_64-pc-windows-msvc";
  targetEnv = "X86_64_PC_WINDOWS_MSVC";
  crate = "ferricast-gui";

  craneLib = (crane.mkLib pkgs).overrideToolchain (_: toolchain.override { targets = [ target ]; });
  llvm = pkgs.llvmPackages;

  # Windows SDK + Visual C++ CRT headers and import libraries. Pinned so the
  # output hash stays put; bump both together after re-running
  # `xwin --accept-license list` and refreshing `outputHash`.
  xwinSdk = pkgs.stdenvNoCC.mkDerivation {
    pname = "xwin-sdk";
    version = "10.0.26100-14.44.17.14";
    dontUnpack = true;
    nativeBuildInputs = [
      pkgs.xwin
      pkgs.cacert
    ];
    SSL_CERT_FILE = "${pkgs.cacert}/etc/ssl/certs/ca-bundle.crt";
    buildCommand = ''
      export HOME=$TMPDIR
      xwin --accept-license --arch x86_64 --cache-dir $TMPDIR/xwin \
        --manifest-version 17 --sdk-version 10.0.26100 --crt-version 14.44.17.14 \
        splat --output $TMPDIR/splat
      # xwin links from its cache into the output; keep both on one filesystem.
      cp -r $TMPDIR/splat $out
    '';
    outputHashMode = "recursive";
    outputHashAlgo = "sha256";
    outputHash = "sha256-UFQjsFVBwcF/9e9tVFoG0Z1JySxyTnFqoaRwr/tUWzA=";
  };

  # `freya-skia-bindings` downloads its prebuilt archive; the sandbox has
  # none, so it is pinned here. Same tag, hash and key scheme as
  # nix/prebuilt.nix (bump them together); freya-winit enables gl and
  # vulkan on Windows. `-static`: built against the static CRT, matching
  # `+crt-static` below, so the exe needs no VC++ redistributable.
  skiaTag = "0.105.0-beta.5";
  skiaKey = "6a7e5d76555788b351d5-${target}-ganesh-gl-jpegd-jpege-svg-textlayout-vulkan-webpd-webpe-static";
  skia = pkgs.runCommand "skia-binaries-${skiaTag}-${target}" { } ''
    mkdir -p $out
    ln -s ${
      pkgs.fetchurl {
        url = "https://github.com/marc2332/rust-skia/releases/download/${skiaTag}/skia-binaries-${skiaKey}.tar.gz";
        hash = "sha256-Zo4D+b8QoIxvHia0GJiWKBNK6SY6K1m8rtmTDudQWgU=";
      }
    } $out/skia-binaries-${skiaKey}.tar.gz
  '';

  includeDirs = [
    "${xwinSdk}/crt/include"
    "${xwinSdk}/sdk/include/ucrt"
    "${xwinSdk}/sdk/include/um"
    "${xwinSdk}/sdk/include/shared"
  ];
  # fdk-aac-sys decides the C++ runtime from the build host, so from Linux
  # it asks for `stdc++`; the MSVC CRT already carries the C++ runtime.
  stdcxxStub = pkgs.runCommand "stdcxx-stub" { } ''
    mkdir -p $out
    ${llvm.llvm}/bin/llvm-ar rc $out/stdc++.lib
  '';
  libDirs = [
    "${stdcxxStub}"
    "${xwinSdk}/crt/lib/x86_64"
    "${xwinSdk}/sdk/lib/um/x86_64"
    "${xwinSdk}/sdk/lib/ucrt/x86_64"
  ];

  # clang-cl with the MSVC include tree, for the build scripts that
  # compile C for the target (ring, aws-lc, fdk-aac, openh264, libopus).
  clangCl = pkgs.writeShellScriptBin "clang-cl" ''
    exec ${llvm.clang-unwrapped}/bin/clang-cl --target=${target} \
      ${lib.concatMapStringsSep " " (d: "/imsvc ${d}") includeDirs} \
      "$@"
  '';

  # opusic-sys builds the bundled libopus with cmake, which has to be
  # told the whole toolchain when the host is not Windows.
  cmakeToolchain = pkgs.writeText "windows-msvc-toolchain.cmake" ''
    set(CMAKE_SYSTEM_NAME Windows)
    set(CMAKE_SYSTEM_PROCESSOR AMD64)
    set(CMAKE_C_COMPILER ${clangCl}/bin/clang-cl)
    set(CMAKE_CXX_COMPILER ${clangCl}/bin/clang-cl)
    set(CMAKE_AR ${llvm.llvm}/bin/llvm-lib)
    set(CMAKE_LINKER ${llvm.lld}/bin/lld-link)
    set(CMAKE_RC_COMPILER ${llvm.llvm}/bin/llvm-rc)
    set(CMAKE_MT ${llvm.llvm}/bin/llvm-mt)
    # Only static libraries are built: the compiler checks need not link.
    set(CMAKE_TRY_COMPILE_TARGET_TYPE STATIC_LIBRARY)
    set(CMAKE_FIND_ROOT_PATH_MODE_PROGRAM NEVER)
  '';

  commonArgs = {
    inherit src pname version;
    strictDeps = true;
    cargoLock = ../Cargo.lock;
    cargoToml = ../crates/gui/Cargo.toml;
    cargoExtraArgs = "--locked -p ${crate} --bin ${crate}";
    doCheck = false;

    nativeBuildInputs = with pkgs; [
      cmake
      # The cmake crate knows no default generator for MSVC off Windows.
      ninja
      perl
      # Assembly of aws-lc, openh264 and rav1d.
      nasm
    ];
    # cmake is a tool of the build scripts here, not this derivation's
    # build system.
    dontUseCmakeConfigure = true;
    dontUseNinjaBuild = true;
    dontUseNinjaInstall = true;
    dontUseNinjaCheck = true;
    CMAKE_GENERATOR = "Ninja";

    CARGO_BUILD_TARGET = target;
    "CARGO_TARGET_${targetEnv}_LINKER" = "${llvm.lld}/bin/lld-link";
    "CARGO_TARGET_${targetEnv}_RUSTFLAGS" = lib.concatStringsSep " " (
      [ "-Ctarget-feature=+crt-static" ] ++ map (d: "-Lnative=${d}") libDirs
    );
    "CC_${target}" = "${clangCl}/bin/clang-cl";
    "CXX_${target}" = "${clangCl}/bin/clang-cl";
    "AR_${target}" = "${llvm.llvm}/bin/llvm-lib";
    # istmo-build compiles a resource with embed-resource, which runs this.
    "RC_${target}" = "${llvm.llvm}/bin/llvm-rc";
    "CMAKE_TOOLCHAIN_FILE_${target}" = cmakeToolchain;

    SKIA_BINARIES_URL = "file://${skia}/skia-binaries-{key}.tar.gz";
  };

  cargoArtifacts = craneLib.buildDepsOnly commonArgs;
in
{
  inherit xwinSdk cargoArtifacts;
  # The exe alone (static CRT, Skia linked in): nix-bundle-app packages
  # it, and it is the portable download as is.
  package = craneLib.buildPackage (
    commonArgs
    // {
      inherit cargoArtifacts;
      postInstall = ''
        mv $out/bin/${crate}.exe $out/bin/${pname}.exe
      '';
      inherit meta;
    }
  );
}
