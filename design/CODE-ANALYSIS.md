# ferricast — code vs UI mapping

Verified against `main` at `2c3b59d` (2026-12-08) via codebase-memory + direct reads. This file replaces the older snapshot (which still referenced `pipewire`/`wlroots`/`wayland-direct` as root features, shiguredo_nvcodec, Miracast as "planned", and no platform codecs).

## Nix + icon integration — status

| Target | Status | Where |
| --- | --- | --- |
| Linux hicolor tree | ✅ wired | `nix/package.nix:157` `cp -r ${../assets/brand/icon/linux/hicolor} $out/share/icons/hicolor` + desktop item `icon = pname` (line 130) |
| Windows `.ico` embed | ✅ wired | `istmo_build::emit()` in `crates/gui/build.rs` embeds `[app.icon] desktop` (`assets/brand/png/ferricast-symbol-1024.png`, `crates/gui/istmo.toml`) |
| macOS `.app` icon | ✅ wired | `flake.nix:103` `icon = ./assets/brand/png/ferricast-symbol-1024.png` (nix-bundle-app wraps the binary) |
| Chromecast mDNS `ic=` icon | ❌ **not advertised** | `crates/chromecast/src/receiver/mod.rs:250` `icon: bytes::Bytes::new()` + `crates/airplay/src/receiver.rs:387` same. The `AdvertiseInfo.icon: Bytes` field exists but is never populated. |
| istmo plugin icon | n/a | `#[plugin(name = "ferricast.codec")]` (`crates/codec/src/plugin.rs:121`) takes no icon — istmo plugins are services, not launchers. There is nothing to "configure" there. |

**Proposed fix for the Chromecast icon**: embed `assets/brand/png/ferricast-symbol-256.png` as `include_bytes!` in each receiver's `advertise_info()` so Chromecast senders show the ferricast mark in their picker. One-liner per receiver, one-time asset rebuild.

## Protocols

| Protocol | Crate | Compile flag | Runtime surface | Sub-options | UI status |
| --- | --- | --- | --- | --- | --- |
| **AirPlay 2** | `ferricast-airplay` | `airplay` (root) + `fairplay` (crate) | sender + receiver, listen 7000/7100 TCP + 6000/6001/7011 UDP | FairPlay DRM (GPL-3-or-later gate) · ALAC decode (pulled by fairplay) · pairing in OS keyring via `oo7` · `--airplay-pin` (4-digit PIN) · `--no-airplay-receiver` · `--no-airplay-video` · env `FERRICAST_AIRPLAY_INTERFACE` | Full |
| **Chromecast** | `ferricast-chromecast` | `chromecast` (root) + `opus` (crate) | sender (HLS + Cast Streaming RTP mirror) + receiver | Cast Streaming needs `opus`; without it Chromecast sessions always use HLS · castv2 TLS pinned to Google CA | Full |
| **Miracast / MS-MICE** | `ferricast-miracast` | now unconditional (`.workspace = true` not optional) | **live**, sender + receiver | WiFi-Direct on Linux via `wpa_supplicant` D-Bus · Windows via `WinRT WiFiDirect` · macOS MS-MICE-only (Apple blocks P2P API) · `--miracast-release-wifi` (Linux P2P hack for mt7925e) · ports TCP 7236/7250 | Full (sink gate landed 2026-12-06, untested on device) |
| **ferricast native** | — (lives inside chromecast as openscreen wire) | always on with chromecast | first-class LAN | low-latency RTP mirror · 4-digit code pairing | Full |
| **Progressive HLS / MP4 / WebM / MKV** | `ferricast-hls`, `ferricast-demuxer` | `demuxer/matroska`, `demuxer/audio-files`, `demuxer/http` | always on | prefetch window · range vs temp-file | Advanced |

Notes:
- `ferricast_core::AdvertiseInfo` (`crates/core/src/advertiser.rs:28`) is the shared struct every receiver impl returns from `advertise_info(&self)`. Caller-populated fields: `friendly_name`, `port`, `capabilities`, `device_id`, `icon`, `txt`.
- `src/receiver.rs:300` `start_receivers` iterates registered protocols, binds control port, starts the mDNS advertiser with the info the impl returned.

## Codecs

### Video encoders (sender)

| Codec | Backend | Compile flag | Runtime priority | Notes |
| --- | --- | --- | --- | --- |
| H.264 | NVENC | `nvenc` | 1 (if GPU) | **own `ferricast-nvcodec` crate** (replaces `shiguredo_nvcodec`); driver 595 has crash caveats |
| H.264 | VA-API | `vaapi` | 2 (if iGPU/AMD) | `cros-libva` fork |
| H.264 | x264 (software) | `openh264` (name kept for compat) | 3 (always) | guaranteed fallback |
| HEVC Main/Main10 (HDR10) | NVENC | `nvenc-hevc` | 1 (if GPU) | gated behind its own feature |
| HEVC | Media Foundation | `media-foundation` (target_os="windows") | Windows path | per-platform |
| HEVC | VideoToolbox | `videotoolbox` (target_os="macos") | macOS path | per-platform |
| HEVC | MediaCodec | `mediacodec` (target_os="android") | Android path | per-platform |
| AAC | libfdk-aac | `fdk-aac` | 1 | AAC-LC for HLS audio path |
| AAC | AudioToolbox | `audiotoolbox` (macOS) | macOS path | per-platform |
| Opus | **libopus** (bundled, cmake, static) | `libopus` | 1 | reference encoder; built from source |
| Opus | opus-rs (pure-Rust) | `opus-rs` | 2 | distorts above 96 kbps — **capped at 96 kbps** at runtime |

### Video decoders (receiver)

| Codec | Backend | Compile flag | Runtime priority | Notes |
| --- | --- | --- | --- | --- |
| H.264 | NVDEC | `nvdec` | 1 (if GPU) | `ferricast-nvcodec` |
| H.264 | VA-API | `vaapi` (same flag) | 2 (if iGPU/AMD) | shares cros-libva |
| H.264 | openh264 (software) | `openh264` | 3 (always) | default |
| H.264 | Media Foundation | `media-foundation` (Windows) | Windows | |
| H.264 | VideoToolbox | `videotoolbox` (macOS) | macOS | |
| HEVC | NVDEC | `nvdec` + `nvdec-hevc-decode` | 1 | own-crate dispatch |
| HEVC | Media Foundation | `media-foundation` | Windows | |
| HEVC | VideoToolbox | `videotoolbox` | macOS | |
| HEVC | rust_h265 (software) | `hevc-decode` | 3 | pure Rust |
| VP8 | `vp8-decoder` | `vp8-decode` | sole | progressive only |
| VP9 | `rusty_vp9` | `vp9-decode` | sole | progressive only |
| AV1 | `rav1d` | `av1-decode` | sole | progressive only; **AV1 residual-crash decision open** |
| AAC-LC | symphonia | `aac` | 2 | fallback |
| AAC / HE-AAC v1/v2 | libfdk-aac | `fdk-aac` | 1 | SBR + PS |
| AAC | AudioToolbox | `audiotoolbox` | macOS | |
| ALAC | symphonia | `alac-decode` (pulled by airplay) | sole | AirPlay audio |
| Opus | libopus | `libopus` (via encoder facade) + `opus-decode` | — | commit `6b0dbe3` moved decode to libopus too |

### istmo codec plugin

`crates/codec/src/plugin.rs:121` registers a `#[plugin(name = "ferricast.codec")]` trait that exposes the codec control plane over istmo:
- `capabilities()` → every job this build can do + the backends that compete for it
- `gpus()` → machine's GPUs + per-GPU hw backends (for a picker)
- `resolve(request)` → which backend a selection would open
- `open(request)` → session handle (data plane stays on the Rust side — no frames cross istmo)
- `request_keyframe`, `set_bitrate`, `close`

Feature-gated behind root `istmo` feature → turns on `dep:istmo-core` + `dep:istmo-macros` + `dep:flume` + `ferricast-core/wire`.

### Codec cache

`crates/codec/src/cache.rs` — persistent per-GPU backend selection cache so cold-start probes are cheap on second launch.

## Capture (sender input)

| Backend | Source | Status |
| --- | --- | --- |
| **istmo-screen-capture** | `crates.io` 0.1.1-alpha.8 (`crates/capture/Cargo.toml:20`) | **only backend** — all PipeWire / wlroots / wayland-direct feature flags were removed from the ferricast root at the `istmo capture plugin` migration |
| `--source monitor` / `--source window` | `crates/gui/src/cli.rs:124-129` | Linux only (portal picks the window on Wayland) |
| `--miracast-release-wifi` | `crates/gui/src/cli.rs:74-76` | Linux only; disconnects WiFi to free the radio for P2P on mt7925e |

Runtime env overrides the capture surface respects:
- `FERRICAST_PORT_MIN` / `FERRICAST_PORT_MAX` — bind range for the per-stream HTTP / Cast Streaming / AirPlay / Miracast servers (`crates/gui/src/cli.rs:46,52`). The NixOS module pins to 7300–7331.
- `FERRICAST_GPU` — GPU preference (see below).

## GPU selection

`crates/gui/src/cli.rs:91` `--gpu PREFERENCE`:

| Value | Meaning |
| --- | --- |
| `auto` | the GPU that renders the screen; else a discrete one |
| `same-as-capture` | match the capture surface's GPU |
| `integrated` | prefer iGPU |
| `discrete` | prefer dGPU |
| `/dev/dri/renderD129` | Linux render node |
| `0000:01:00.0` | PCI address |
| `luid:000000000000d2f1` | Windows adapter LUID |

`--list-gpus` prints a table with columns `NODE | PCI | GPU | KIND | ENCODE | DECODE` — one row per DRM render node on Linux / DXGI adapter on Windows.

## Device name (receiver advertisement)

Current (`crates/gui/src/cli.rs:55-57`):
```rust
#[arg(long, default_value = "Ferricast")]
pub receiver_name: String,
```

Flow:
1. CLI flag `--receiver-name` (default `"Ferricast"`, plain) feeds the receiver settings.
2. Each receiver impl copies it into `AdvertiseInfo.friendly_name` in its `advertise_info()` method (`crates/airplay/src/receiver.rs:369`, `crates/chromecast/src/receiver/mod.rs:230`, `crates/miracast/src/receiver.rs:231`).
3. The common advertiser in `src/receiver.rs:336` passes that `AdvertiseInfo` to the per-protocol mDNS publisher.

Proposal (for the UI):

1. **Template default:** `"Ferricast - {device}"` where `{device}` comes from the **istmo** workspace's `device_info` plugin (`istmo/crates/plugins/src/device_info/mod.rs` — reads `model_name` + `manufacturer` from `/sys`, falls back to hostname). Takes a path dep to istmo.
2. **Resolved value as placeholder** in the input so the user sees what peers will see.
3. **User override** = any text; persists in `XDG_CONFIG_HOME/ferricast/config.toml` (or `AppData` / `~/Library/Application Support`).
4. **On save**: fresh `AdvertiseInfo` per live advertiser + re-publish.
5. **Validation**: 1–63 bytes (mDNS label), trim whitespace, reject control chars.

`crates/miracast/src/lib.rs:49` `host_name()` reads `$HOSTNAME` / `$COMPUTERNAME` / `/etc/hostname`, falls back to `"ferricast"`. If we go the istmo route, `host_name()` is the fallback inside the chain.

## D-Bus daemon

- Session bus name `rs.sergioribera.ferricast` (`crates/gui/src/cli.rs` comment on line 26)
- `--background` runs headless (no window)
- `--introspect` prints the `Manager1` XML
- Linux-only subcommands: `list` (with `--watch`), `stream`, `stop`, `monitors`, `windows`, `thumb`

Cross-platform in-process subcommands: `discover`, `cast` (both every platform, no daemon).

## Firewall + ports

`nix/ports.nix` + `nix/module.nix:44-82`:
- TCP: 7000, 7100 (AirPlay), 7236, 7250 (Miracast)
- UDP: 6000, 6001, 7011 (AirPlay), 5353 (mDNS)
- Stream range: TCP + UDP 7300–7331 (NixOS module default; CLI overrides via `--port-min` / `--port-max` or `FERRICAST_PORT_*` env)

`crates/gui/src/main.rs` flags on Windows (commit `2c3b59d`) let the installer open these at install time.

## What the UI must reflect vs what it showed before

| Area | Old (my 2026-11-23 snapshot) | Current reality |
| --- | --- | --- |
| Capture backends as root features | pipewire / wlroots / wayland-direct toggles | Single `istmo-screen-capture` dep; no root feature flags |
| Miracast | "planned" | implemented, sink gate landed, Linux + Windows on device |
| NVENC/NVDEC source | `shiguredo_nvcodec` crate | own `ferricast-nvcodec` |
| HEVC encode | implicit under `nvenc` | separate `nvenc-hevc` feature |
| Opus encode | opus-rs only | libopus bundled first, opus-rs capped 96 kbps fallback |
| Platform codecs | — | Media Foundation (W), VideoToolbox + AudioToolbox (mac), MediaCodec (Android) |
| istmo plugin | — | `ferricast.codec` with capabilities / gpus / resolve / open |
| GPU selection | — | `--gpu` preference, `--list-gpus` table |
| Device name default | my proposal: `"Ferricast - {istmo}"` | CLI default today is plain `"Ferricast"` — my proposal is still the UX plan |
| Chromecast icon advert | — | gap: field exists but set to `Bytes::new()` |

## Env vars the UI should still absorb

- `FERRICAST_GPU` → Settings · GPU
- `FERRICAST_PORT_MIN` / `FERRICAST_PORT_MAX` → Settings · Protocols · Ports
- `FERRICAST_AIRPLAY_INTERFACE` → Settings · Protocols · AirPlay
- `FERRICAST_AAC_DECODER=symphonia` → Settings · Codecs (AAC backend override)
- `FERRICAST_H264_DECODE_BACKEND=vaapi` → Settings · Codecs (H.264 decode override)

Env vars remain supported; the UI becomes the canonical source of truth and overrides them when the user has clicked a value.
