{
  description = "ferricast: send and receive screen casts over AirPlay, Miracast and Chromecast";

  # Personal attic cache: dependencies and packages already built by CI (or
  # another machine) are downloaded instead of rebuilt.
  nixConfig = {
    extra-substituters = [ "https://cache.sergioribera.rs/main" ];
    extra-trusted-public-keys = [ "main:vFI3N1JP9edRFwBwdk9ebUKTIPWK9R1ECbkdA7Q593M=" ];
  };

  inputs = {
    nixpkgs.url = "github:NixOS/nixpkgs/nixos-unstable";
    flake-utils.url = "github:numtide/flake-utils";
    crane.url = "github:ipetkov/crane";
    rust-overlay = {
      url = "github:oxalica/rust-overlay";
      inputs.nixpkgs.follows = "nixpkgs";
    };
    nix-bundle-app = {
      url = "github:SergioRibera/nix-bundle-app";
      inputs.nixpkgs.follows = "nixpkgs";
    };
  };

  outputs =
    {
      self,
      nixpkgs,
      flake-utils,
      crane,
      rust-overlay,
      nix-bundle-app,
      ...
    }:
    flake-utils.lib.eachDefaultSystem (
      system:
      let
        pkgs = import nixpkgs {
          inherit system;
          overlays = [
            (import rust-overlay)
            nix-bundle-app.overlays.default
          ];
          config.allowUnfree = true;
        };
        lib = pkgs.lib;

        # One rustc for the shell and the packages. Pinned to the rustc
        # nixpkgs shipped before the switch to rust-overlay, so it changes
        # no lint or codegen.
        rustVersion = "1.95.0";

        # The shell's toolchain adds the standard libraries of every
        # platform the codec crates target, so `cargo check --target …`
        # verifies the Windows / Apple / Android backends from Linux.
        # Checking needs no SDK: the platform bindings (`windows`,
        # `objc2-*`, `ndk`) ship their declarations in Rust; only linking
        # needs the vendor toolchains.
        devToolchain = pkgs.rust-bin.stable.${rustVersion}.default.override {
          extensions = [
            "rust-src"
            "rust-analyzer"
            "clippy"
            "rustfmt"
          ];
          targets = [
            "x86_64-pc-windows-msvc"
            "aarch64-pc-windows-msvc"
            "aarch64-apple-darwin"
            "x86_64-apple-darwin"
            "aarch64-apple-ios"
            "aarch64-apple-ios-sim"
            "aarch64-linux-android"
            "x86_64-linux-android"
          ];
        };

        # The packages build with the minimal profile: the extra targets are
        # part of the toolchain's store path and with it of every build's.
        buildToolchain = pkgs.rust-bin.stable.${rustVersion}.minimal;
        craneLib = (crane.mkLib pkgs).overrideToolchain (_: buildToolchain);

        targets = import ./nix/targets.nix;
        nativeTarget = targets.desktop.${system} or null;
        buildable = nativeTarget != null && nativeTarget.kind == "nix";

        ferricast = import ./nix/package.nix {
          inherit
            pkgs
            lib
            craneLib
            system
            ;
        };
        inherit (ferricast) pname version;

        bundler = pkgs.nixBundleApp;

        info = {
          name = pname;
          displayName = "ferricast";
          inherit version;
          icon = ./assets/brand/png/ferricast-symbol-1024.png;
          # The default `airplay` feature links ferricast-fairplay.
          license = "GPL-3.0-or-later";
          maintainer = "Sergio Ribera <contact@sergioribera.rs>";
          description = "Send and receive screen casts over AirPlay, Miracast and Chromecast";
          summary = "Cast transmitter and receiver for AirPlay, Miracast and Chromecast";
          homepage = "https://github.com/SergioRibera/ferricast";
          bundleId = "rs.sergioribera.ferricast";
          downloadUrl = "https://github.com/SergioRibera/ferricast/releases/download/v${version}";
          inherit (ferricast) hostLibs;
          macos = {
            minimumSystemVersion = ferricast.macosMinimum;
            category = "public.app-category.video";
            infoPlist = {
              NSBonjourServices = [
                "_googlecast._tcp"
                "_airplay._tcp"
                "_raop._tcp"
              ];
              NSAudioCaptureUsageDescription = "Sends the system sound together with the screen.";
            };
          };
          # The local network prompt on macOS, and on Windows the inbound
          # firewall rule the installers add. The HLS server and the stream
          # sockets take a free port each time, which no rule by port can
          # name, so the rule covers the program on every port. The fixed
          # ports (nix/ports.nix) still tell snap that the app listens.
          permissions.network.local = {
            reason = "Finds AirPlay, Chromecast and Miracast devices on your network and streams to and from them.";
            inherit (import ./nix/ports.nix) tcp udp;
            anyPort = true;
          };
          # Pinned so every future MSI upgrades the previous install.
          windows.upgradeCode = "6B0C6E0A-5F0B-4B66-9B5C-6D1F0C1E7A42";
          urlSchemes = [ { scheme = "ferricast"; } ];
          desktopEntries = [
            {
              name = "ferricast";
              fileName = "ferricast";
              genericName = "Cast transmitter and receiver";
              comment = info.summary;
              exec = "/opt/${pname}/bin/${pname} %U";
              categories = [
                "Network"
                "AudioVideo"
                "Video"
                "RemoteAccess"
              ];
            }
          ];
        };

        # `tar.gz` → `tar_gz` keeps attr names CLI-friendly (`.#bundle-tar_gz`).
        attrOf = format: lib.replaceStrings [ "." ] [ "_" ] format;

        # `bundle-<format>` per format plus `bundles`, all of them in one
        # linkFarm (<format>/<artifact>) for the release to stage.
        # `packages` replaces the bundle of the formats it names.
        mkBundles =
          {
            drv,
            formats,
            target ? null,
            packages ? { },
            # Further artifacts for the release, under their own names.
            extra ? { },
          }:
          let
            built = lib.genAttrs formats (
              format:
              packages.${format} or (bundler.bundle {
                inherit
                  drv
                  format
                  info
                  target
                  ;
              })
            );
          in
          lib.mapAttrs' (format: value: lib.nameValuePair "bundle-${attrOf format}" value) built
          // {
            bundles = pkgs.linkFarm "${pname}-${version}-${
              if target == null then system else "${target.arch}-${target.os}"
            }-bundles" (lib.mapAttrsToList (name: path: { inherit name path; }) (built // extra));
          };

        # The Linux bundles take the binary without wrapper and with an
        # RPATH of only what they ship: the host's GPU, audio and display
        # stack must win over the store's.
        nativeBundles = lib.optionalAttrs buildable (mkBundles {
          drv = ferricast.bundled;
          inherit (nativeTarget) formats;
          packages = linuxPackages;
          extra = lib.mapAttrs' (format: lib.nameValuePair "${ferricast.service}-${format}") servicePackages;
        });

        # .deb and .rpm with the Miracast capabilities and the firewall
        # definitions (nix/linux-packages.nix), in place of the bundler's.
        linuxPackages = lib.optionalAttrs (buildable && pkgs.stdenv.hostPlatform.isLinux) (
          import ./nix/linux-packages.nix {
            inherit
              pkgs
              lib
              bundler
              info
              ;
            drv = ferricast.bundled;
          }
        );

        # The service on its own (Linux): no tray, no desktop entry,
        # configured over D-Bus, started with the graphical session.
        serviceInfo = info // {
          name = ferricast.service;
          displayName = "ferricast service";
          description = "Send and receive screen casts over AirPlay, Miracast and Chromecast as a session service, configured over D-Bus";
          summary = "Cast service for AirPlay, Miracast and Chromecast";
          desktopEntries = [ ];
          urlSchemes = [ ];
        };
        servicePackages = lib.optionalAttrs (buildable && pkgs.stdenv.hostPlatform.isLinux) (
          import ./nix/linux-packages.nix {
            inherit
              pkgs
              lib
              bundler
              ;
            info = serviceInfo;
            drv = ferricast.serviceBundled;
            session = ferricast.serviceSession "/opt/${ferricast.service}/bin/${ferricast.service}";
          }
        );

        # Windows: cross-built from Linux with LLVM against the MSVC SDK
        # (nix/windows.nix), then packaged by nix-bundle-app like any other
        # target. Only x86_64-linux hosts it.
        windows = import ./nix/windows.nix {
          inherit
            pkgs
            lib
            crane
            pname
            version
            ;
          inherit (ferricast) src meta;
          toolchain = buildToolchain;
        };
        windowsBundles = lib.mapAttrs' (name: value: lib.nameValuePair "windows-${name}" value) (mkBundles {
          drv = windows.package;
          inherit (targets.desktop.x86_64-windows) formats;
          target = {
            arch = "x86_64";
            os = "windows";
          };
        });

        # What a release workflow fans out over (`nix run .#matrix`).
        matrix =
          let
            entries = lib.mapAttrsToList (system: t: t // { inherit system; }) targets.desktop;
            ofKind =
              kind: map (t: { inherit (t) system runner; }) (builtins.filter (t: t.kind == kind) entries);
          in
          builtins.toJSON {
            nix = ofKind "nix";
            cross = ofKind "cross";
          };

        libraries = with pkgs; [
          libx11
          libxi
          libxcb
          libxkbcommon
          libxcursor
          libxrandr
          x264.dev

          pipewire.dev
          pipewire
          libva

          # rodio's audio output goes through cpal, which on Linux talks to
          # libasound. PipeWire's alsa emulation still routes playback into
          # the PipeWire graph; the build-time dep is alsa-lib regardless.
          alsa-lib
          alsa-lib.dev

          # libfdk-aac: ADTS AAC-LC for Chromecast HLS (`fdk-aac-sys`).
          fdk_aac

          wayland

          # gbm + libdrm: DMA-BUF allocation for the wayland-direct capture
          # backend.
          libgbm
          libdrm

          vulkan-loader
          vulkan-validation-layers

          libGL
          fontconfig
          freetype
          stdenv.cc.cc.lib

          dbus
          pkg-config

          # CUDA runtime stub. The proprietary driver's `libcuda.so.1` in
          # /run/opengl-driver/lib shadows it at run time (LD_LIBRARY_PATH
          # below); the stub keeps the shell usable without that driver.
          cudaPackages.cuda_cudart
        ];
      in
      {
        packages =
          lib.optionalAttrs buildable (
            {
              default = ferricast.wrapped;
              ${pname} = ferricast.wrapped;
              "${pname}-unwrapped" = ferricast.unwrapped;
            }
            // lib.optionalAttrs pkgs.stdenv.hostPlatform.isLinux {
              ${ferricast.service} = ferricast.serviceWrapped;
            }
            // {
              # Built and pushed on its own so CI caches the dependencies.
              inherit (ferricast) cargoArtifacts;
            }
            // nativeBundles
            // lib.mapAttrs' (format: lib.nameValuePair "${pname}-${format}") linuxPackages
            // lib.mapAttrs' (format: lib.nameValuePair "${ferricast.service}-${format}") servicePackages
          )
          // lib.optionalAttrs (system == "x86_64-linux") (
            windowsBundles
            // {
              "${pname}-windows" = windows.package;
              windows-cargoArtifacts = windows.cargoArtifacts;
              windows-sdk = windows.xwinSdk;
            }
          );

        # A NixOS system with the module, the firewall and the Miracast
        # capabilities on: evaluating it runs the module's assertions, and
        # the check looks at the wrapper and the desktop entry it installs
        # without building the system.
        checks = lib.optionalAttrs (buildable && pkgs.stdenv.hostPlatform.isLinux) {
          nixos-module =
            let
              nixos = nixpkgs.lib.nixosSystem {
                inherit system;
                modules = [
                  self.nixosModules.default
                  {
                    programs.ferricast = {
                      enable = true;
                      openFirewall = true;
                      miracast.capabilities = true;
                    };
                    services.ferricast = {
                      enable = true;
                      openFirewall = true;
                      miracast.capabilities = true;
                    };
                    boot.loader.grub.enable = false;
                    fileSystems."/" = {
                      device = "none";
                      fsType = "tmpfs";
                    };
                    system.stateVersion = "26.05";
                  }
                ];
              };
              inherit (nixos) config;
              wrapper = config.security.wrappers.${pname};
              installed = lib.findFirst (
                p: p.name == ferricast.wrapped.name
              ) (throw "ferricast is not in environment.systemPackages") config.environment.systemPackages;
              firewall = config.networking.firewall;
            in
            assert lib.assertMsg (
              wrapper.capabilities == "cap_net_admin,cap_net_raw,cap_net_bind_service+ep" && !wrapper.setuid
            ) "the wrapper grants the wrong capabilities";
            assert lib.assertMsg (
              config.environment.sessionVariables.FERRICAST_PORT_MIN == "7300"
            ) "the stream ports do not reach the session";
            assert lib.assertMsg (lib.elem 7236 firewall.allowedTCPPorts) "the firewall misses Miracast";
            assert lib.assertMsg (
              lib.last
                config.systemd.user.services."app-rs.sergioribera.${pname}@autostart".serviceConfig.ExecStart
              == "${config.security.wrapperDir}/${pname} --autostart"
            ) "starting with the session skips the wrapper";
            assert lib.assertMsg (
              lib.last config.systemd.user.services.ferricast-service.serviceConfig.ExecStart
              == "${config.security.wrapperDir}/ferricast-service"
              && config.security.wrappers.ferricast-service.capabilities == wrapper.capabilities
            ) "the service skips its wrapper";
            assert lib.assertMsg (
              config.systemd.user.services.ferricast-service.environment.FERRICAST_PORT_MIN == "7300"
            ) "the stream ports do not reach the service";
            pkgs.runCommand "${pname}-nixos-module-check"
              {
                nativeBuildInputs = [ pkgs.patchelf ];
                # Forces the whole system's evaluation, assertions included.
                toplevel = builtins.unsafeDiscardStringContext config.system.build.toplevel.drvPath;
              }
              ''
                test ! -e ${installed}/bin
                grep -qx 'Exec=${config.security.wrapperDir}/${pname} %U' ${installed}/share/applications/${pname}.desktop
                test -L ${installed}/share/icons
                # The wrapper clears LD_LIBRARY_PATH: the binary finds the
                # driver and the window system's libraries by RPATH.
                patchelf --print-rpath ${wrapper.source} | grep -q '^/run/opengl-driver/lib:.*vulkan-loader'
                echo "$toplevel" > $out
              '';
        };

        apps.matrix = {
          type = "app";
          program = toString (pkgs.writeShellScript "${pname}-matrix" "echo '${matrix}'");
        };

        devShells.default = pkgs.mkShell {
          packages =
            (with pkgs; [
              devToolchain

              just
              # Releases: version bump and tag (release.toml), notes (cliff.toml).
              cargo-release
              git-cliff

              # opusic-sys builds the bundled libopus with cmake.
              cmake

              # Freya shows a fatal panic in a dialog through rfd, which needs
              # zenity when the desktop portal cannot show message dialogs.
              zenity
            ])
            ++ libraries;

          # `/run/opengl-driver/lib` first: on NixOS it holds the GPU
          # runtime libraries (`libnvidia-encode.so.1`, `libcuda.so.1`),
          # which must shadow the nixpkgs CUDA stub.
          LD_LIBRARY_PATH = "/run/opengl-driver/lib:${lib.makeLibraryPath libraries}";
          LIBCLANG_PATH = "${pkgs.llvmPackages.libclang.lib}/lib";
          # libclang's resource dir is named after the major version only.
          BINDGEN_EXTRA_CLANG_ARGS = "-isystem ${pkgs.glibc.dev}/include -isystem ${pkgs.llvmPackages.libclang.lib}/lib/clang/${lib.versions.major pkgs.llvmPackages.libclang.version}/include";
          # Build scripts load that libclang and link Skia's prebuilt
          # archive, so they must use this shell's compiler and glibc: name
          # the compiler and cargo's host linker instead of trusting
          # whatever `cc` the PATH offers (a profile clang shadows it).
          # In the hook: stdenv's setup sets `CC=cc` after the attributes.
          shellHook = ''
            export CC=${pkgs.stdenv.cc}/bin/cc
            export CXX=${pkgs.stdenv.cc}/bin/c++
          '';
          "CARGO_TARGET_${
            lib.toUpper (builtins.replaceStrings [ "-" ] [ "_" ] pkgs.stdenv.hostPlatform.rust.rustcTarget)
          }_LINKER" =
            "${pkgs.stdenv.cc}/bin/cc";
        };

        formatter = pkgs.nixfmt;
      }
    )
    // {
      # `programs.ferricast.enable` in a NixOS configuration; see
      # nix/module.nix for the firewall options.
      nixosModules = rec {
        ferricast = import ./nix/module.nix self;
        default = ferricast;
      };

      # `pkgs.ferricast`, for configurations that list their own packages.
      overlays.default = final: _prev: {
        ferricast = self.packages.${final.stdenv.hostPlatform.system}.default;
        ferricast-service = self.packages.${final.stdenv.hostPlatform.system}.ferricast-service;
      };
    };
}
