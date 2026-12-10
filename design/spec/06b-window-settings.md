# 06b · Window · Settings — implementation spec

Source: Penpot file "Ferricast", page "06 · Sender · Window" (`39e8bd03-b702-80f0-8008-fdd906d4ebab`).
Every number below was read from the file. Coordinates are **window-board relative** (board origin = window top-left)
unless marked `body+` (body origin = window (220,41)) or `card+` (relative to the enclosing card).

## 0. Global facts

- **Every text in every settings board is Inter or JetBrains Mono, weight 400, lineHeight 1.2, letterSpacing 0,
  textTransform none, align left, growType auto-width.** UPPERCASE section labels are typed literally in uppercase
  (no text-transform). Text box height = round(fontSize × 1.2): 10→12, 11→14, 12→15, 13→16, 15→18, 18→22, 24→29, 40→48.
  (Tokens define larger line heights; the file uses 1.2 everywhere — follow the file.)
- No shadows, no blur, no opacity < 1, no hidden shapes in any of the boards below.
- All card/input strokes are **1px inner** unless noted. Selected-state strokes are **2px inner**.

### Color → token map (light theme)

| Hex | Token (primitive) | Semantic | Used for |
|---|---|---|---|
| `#F6F1EC` | `iron.50` | `bg.canvas` | window bg, body, sidebar, zebra row, "Open rules…" button fill |
| `#FFFFFF` | `white` | `bg.surface` / `accent.fg` | title bar, cards, rows, inputs, toggle knob, LIVE badge text |
| `#E8DED2` | `iron.100` | `bg.surface.alt` / `border` | separators, strokes, active tab pill, active nav, toggle OFF track, "peers will see" card |
| `#B0A090` | `iron.300` | `fg.subtle` | dev-note footers, crate tags, input placeholder/value text, sidebar "no sessions" |
| `#6C5D4E` | `iron.500` | `fg.muted` | hints, inactive tabs, section caps labels, rank, chevron, ↗ |
| `#1C1814` | `iron.900` | `fg.default` | titles, labels, values, GPL-3 badge text |
| `#C85A2D` | `ember.500` / `signal.cast` | `accent` | toggle ON track, selected stroke, mono flags, PROPOSED DEFAULT, GPU row mark |
| `#4F8F6B` | `signal.ready` | — | green status dot, "Granted", LIVE badge fill |
| `#C89A2D` | `signal.warn` | — | amber status dot, GPL-3 badge fill, "gap" card stroke |
| `#FF5F57` `#FEBC2E` `#28C840` | (none) | — | title-bar traffic-light dots |

Radii: 6 (dots, GPU rows), 8 = `radius.sm` (select, input, nav item, button, cust input), 10 (cards/rows — no token; between sm 8 and md 12),
12 = `radius.md` (window), 999 (pills/toggles/dots ≈ `radius.pill` 9999), 2 (GPU accent bar).
Font sizes map 1:1 to tokens: 10 (none — badge text), 11 `caption`, 12 `mono`, 13 `body`, 15 `body.lg`, 18 `h2`, 24 `h1`, 40 `display`.

---

## 1. Settings shell

### 1.1 Window chrome (all 9 boards)
- Window: 1280×800 (I, L-Permissions, M, J) or 1280×820 (K, L-Codecs, Q, R, P). fill `#F6F1EC`, stroke `#E8DED2` 1 **outer**, radius 12.
- `bar` 0,0 1280×40 fill `#FFFFFF`. Dots (only on I/L/M): 12×12 r6 at (16,14) `#FF5F57`, (36,14) `#FEBC2E`, (56,14) `#28C840`.
  Title text "ferricast" at (600,12) 52×16, Inter 13 `#1C1814`.
- `sep` 0,40 1280×1 `#E8DED2`.
- `body` 220,41 1060×759 (1060×779 on 820-tall boards), fill `#F6F1EC`. Content-only boards (J,K,L-Codecs,Q,R,P) have no sidebar but body still starts at x=220.

### 1.2 Sidebar (I, L-Permissions, M) — `side` 0,41 220×759 fill `#F6F1EC`
- `sideSep` (219,41) 1×759 `#E8DED2`.
- `brand` "ferricast" (20,61) Inter 15 `#1C1814`; `sub` "cast hub" (20,81) Inter 11 `#6C5D4E`.
- Nav items 196×36 r8 at x=12, y = 129 / 173 / 217 / 261 (pitch 44). Inactive fill `#F6F1EC`, active (Settings) fill `#E8DED2`.
  Label at item+(12,8) Inter 13: inactive `#6C5D4E`, active `#1C1814`. Badge count at x=180, item+8, Inter 11 `#6C5D4E` ("3" Devices, "4" Protocols).
  Labels: Devices, Protocols, Activity, Settings.
- Footer: `status` "Listening on wlan0" (20,769) Inter 11 `#6C5D4E`; `ip` "no sessions" (20,785) Inter 11 `#B0A090`.

### 1.3 Page title + subtitle
- `h1` "Settings" at (252,65) = body+(32,24), 93×29, Inter 24/400 `#1C1814`.
- Content-only boards: `sub` at (252,93) = body+(32,52), **JetBrains Mono 12 `#6C5D4E`** (box h 15; it touches the h1 box bottom at 94).
  This is the subtitle slot to fill with real data. Content then begins at y=133 (K, L-Codecs) or y=141 (J, Q, R, P).

### 1.4 Pill tab bar (I, L-Permissions, M)
- Tab labels, all at y=119, Inter 13, box h16:

| Tab | text x | text w | active pill (x,y,w,h) |
|---|---|---|---|
| General | 252 | 48 | 242,113, 80×28 |
| Protocols | 348 | 58 | — (no active example) |
| Codecs | 460 | 48 | — |
| Permissions | 548 | 75 | 538,113, 112×28 |
| About | 676 | 37 | 666,113, 64×28 (body+446,72) |

- Active pill: fill `#E8DED2`, radius 999, height 28, x = text.x − 10, y = text.y − 6. Width is not a fixed formula in the file
  (80 = 48+32, 112 = 75+37, 64 = 37+27) — use padding-left 10 and the widths above (or text.w + ~32).
- Active text `#1C1814`; inactive `#6C5D4E`.
- `snSep` (220,145) 1060×1 `#E8DED2` — spans the **full body width** (from sidebar edge to window right edge, not inset).
- Tab content begins at y=185 (= sep + 40).
- Tab order in file: General · Protocols · Codecs · Permissions · About. (Boards Q Capture, R GPU, P Receiver exist as content-only boards with no tab of their own in the bar.)

### 1.5 Common content column
- Left x = 252 (body+32). Full-width cards/rows: width 996 → right edge 1248 (body+32 right margin).
- Right-aligned toggles: x=1190 (right edge 1234). Selects right edge 1240.

---

## 2. Components

### 2.1 Toggle switch
- Track 44×24, radius 999. ON fill `#C85A2D` (`accent`), OFF fill `#E8DED2` (`iron.100`). No stroke.
- Knob 20×20, radius 999, fill `#FFFFFF`. Offset from track: ON (+22,+2), OFF (+2,+2).
- Settings-row toggle top = row label top (label y == toggle y).

### 2.2 Settings row (label + hint)
- Label Inter 13 `#1C1814` at x=252; hint Inter 11 `#6C5D4E` at label.y+20.
- Row pitch: General 60, Q Capture defaults 56, P Advertise 52.
- Section heading (General): Inter 15/400 `#1C1814` at x=252; first row label at heading.y+32; next heading at last label.y+68.

### 2.3 Select / dropdown
- Rect 200×32 (General, x=1040) or 240×32 (Q monitor, x=1000); right edge 1240. fill `#FFFFFF`, stroke `#E8DED2` 1 inner, radius 8.
- Top = row label y − 4.
- Value text at rect+(12,6), Inter 13 `#1C1814`.
- Chevron glyph `⌄` (U+2304) Inter 13 `#6C5D4E`, 7×16, at (rect.right − 24, rect.y + 8) → x=1216 (200-wide) / 1208 (240-wide).

### 2.4 Text input
- P name override `ti`: (540,281) 600×40, fill `#FFFFFF`, stroke `#E8DED2` 1 inner, r8. Text at +(12,12) Inter 13 `#B0A090` (placeholder style).
- R device-path `cust`: (252,247) 996×40, same style. Text at +(12,12) **JetBrains Mono 13 `#B0A090`**.

### 2.5 Card / row container
- fill `#FFFFFF`, stroke `#E8DED2` 1 inner, radius 10. Variants: 996×164 (protocol), 996×56 (codec), 996×72 (permission), 996×60 (about action), 996×128 (capture provider), 490×100 (source kind), 160×72 (GPU chip), 996×160 (istmo).
- Selected variant: stroke `#C85A2D` **2 inner** (Q "Full screen", R "auto").
- Warning variant: stroke `#C89A2D` 2 inner (P "gap" card).
- Muted info card: fill `#E8DED2`, no stroke, r10 (P "prev").

### 2.6 Status dot
8×8, radius 999. Green `#4F8F6B` (ready / granted), amber `#C89A2D` (opt-in, compile-only, capped, firewall).

---

## 3. Per tab

### 3.1 win.I · General (`39e8bd03-…-fde430a3eea4`)
| y | Shape | Text / state |
|---|---|---|
| 185 | `sec.Startup` 15 `#1C1814` | "Startup" |
| 217/237 | label/hint | "Launch at login" / "Starts hidden in tray" — toggle (1190,217) **ON** |
| 277/297 | label/hint | "Start receiver too" / "Advertise this host under the chosen name" — toggle (1190,277) OFF |
| 345 | `sec.Appearance` | "Appearance" |
| 377/397 | label/hint | "Theme" / "Light, Dark, HC — or follow system" — select (1040,373) 200×32 value "Follow system" |
| 437/457 | label/hint | "Reduced motion" / "Disable the breathing accent + overlay animations" — toggle (1190,437) OFF |
| 505 | `sec.Hotkeys` | "Hotkeys" |
| 537/557 | label/hint | "Cast default device" / "Set which device is default in the Devices tab" — select (1040,533) value "⌘⇧C" |
| 597/617 | label/hint | "Stop casting" / "Also stops D-Bus / CLI sessions" — select (1040,593) value "⌘⇧X" |

### 3.2 win.J · Protocols (`9d5cb342-…-111bd7ecac45`, content-only, 1280×800 — 4th card overflows bottom: 669+164=833)
- `sub` "Protocols · real surface @ main · 2c3b59d" (mono 12 muted).
- Cards 996×164 at x=252, y = 141 / 317 / 493 / 669 (pitch 176, gap 12).
- Card internals (card+):
  - title `n` (24,14) **Inter 18** `#1C1814`
  - desc `d` (24,42) Inter 12 `#6C5D4E`
  - tag `tag` (24,62) **JetBrains Mono 10** `#B0A090`
  - badge `bd` (816,16) 80×20 r999; label `bdl` at bd+(10,4) Inter 10. GPL-3: fill `#C89A2D` text `#1C1814`. LIVE: fill `#4F8F6B` text `#FFFFFF`. (Chromecast, native: no badge.)
  - master toggle (916,16) — all four ON.
  - Sub-toggle grid, 2 columns × up to 2 rows. Column A: label x card+24, toggle x card+384. Column B: label x card+444, toggle x card+804.
    Row 1: label `ln.*` at card+86 (Inter 11 `#6C5D4E`), value `lv.*` at card+101 (Inter 12 `#1C1814`), toggle at card+94.
    Row 2: +34 (label 120, value 135, toggle 128). Item order: ln.0 = A1, ln.1 = B1, ln.2 = A2, ln.3 = B2.

| Card | desc | tag | badge | A1 | B1 | A2 | B2 |
|---|---|---|---|---|---|---|---|
| AirPlay 2 | "Sender + receiver · TCP 7000/7100 + UDP 6000/6001/7011 · pairing in OS keyring (oo7)." | "crate: ferricast-airplay · feature: airplay + fairplay" | GPL-3 | "FairPlay DRM" / "fp-setup via precomputed key" ON | "4-digit PIN gate" / "--airplay-pin" OFF | "AirPlay video URLs" / "--no-airplay-video off" ON | "Interface override" / "FERRICAST_AIRPLAY_INTERFACE" (no toggle) |
| Chromecast | "Sender (HLS + Cast Streaming RTP mirror) + receiver · castv2 TLS with Google CA." | "crate: ferricast-chromecast · feature: chromecast + opus" | — | "Cast Streaming (RTP)" / "needs opus feature" ON | "HLS fallback" / "always on" ON | "mDNS icon advert" / "icon field never populated — gap" OFF | — |
| Miracast | "WiFi-Direct + MS-MICE · Linux wpa_supplicant D-Bus · Windows WinRT · macOS MS-MICE-only · TCP 7236/7250." | "crate: ferricast-miracast · unconditional dep" | LIVE | "Release WiFi for P2P" / "--miracast-release-wifi · Linux (mt7925e hack)" OFF | "MS-MICE transport" / "port 7250 TCP" ON | "Sink gate" / "accept only chosen sink (bc7a050)" ON | — |
| ferricast native | "Low-latency RTP mirror between two ferricast instances. First-class on LAN." | "openscreen wire inside ferricast-chromecast" | — | "Advertise on mDNS" / "_ferricast._tcp" ON | "4-digit code" / "shown on receiver idle" ON | — | — |

Note: the "Interface override" value has no toggle (B2 slot shows only label/value).

### 3.3 Codec rows — shared (K and L)
- Section label: Inter 11 `#6C5D4E`, literal uppercase, x=252. First row top = label.y + 18 (first section) / label.y + 20 (later sections). Gap from previous row bottom to next label = 14.
- Row 996×56, r10, white, 1px inner `#E8DED2`, pitch 66 (gap 10).
- Row internals (card+): rank `#N` (16,8) **JetBrains Mono 13** `#6C5D4E`; key `k` (56,8) Inter 11 `#6C5D4E` (mono-ish id but rendered Inter); title `n` (56,22) Inter 15 `#1C1814`; sub `s` (56,40) Inter 11 `#6C5D4E`; status text `sl` Inter 12 `#1C1814` at (858,20) in K / (838,20) in L; dot 8×8 at (972,24).

### 3.4 win.K · Codecs — video encode + H.264 decode (`9d5cb342-…-111c0b20fb48`, 1280×820)
- `sub` "Codecs · video encode + H.264 decode · own ferricast-nvcodec (replaced shiguredo)"
- `hdr.ve` y133 "VIDEO · ENCODE (sender)"; rows y 151, 217, 283:
  - #1 `nvenc` · "H.264 · ferricast-nvcodec (NVENC)" · "own crate · driver 595 crash caveats" · "ready · GPU" green
  - #2 `vaapi` · "H.264 · VA-API" · "cros-libva fork" · "ready · iGPU" green
  - #3 `openh264` · "H.264 · x264 (software)" · "guaranteed fallback" · "ready · CPU" green
- `hdr.plat` y353 "VIDEO · ENCODE · platform codecs (target-gated)"; rows y 373, 439, 505:
  - #1 `media-foundation` · "H.264/HEVC · Media Foundation" · "HDR10 + Main10 paths wired" · "Windows only" green
  - #1 `videotoolbox` · "H.264/HEVC · VideoToolbox" · "CoreVideo pixel buffers" · "macOS only" green
  - #1 `mediacodec` · "H.264/HEVC · MediaCodec" · "AHardwareBuffer + AImageReader" · "Android · compile-only" **amber**
- `hdr.vd` y575 "VIDEO · DECODE (receiver) · H.264"; rows y 595, 661, 727:
  - #1 `nvdec` · "H.264 · ferricast-nvcodec (NVDEC)" · "paired with h264-reader for slice headers" · "ready · GPU" green
  - #2 `vaapi-decode` · "H.264 · VA-API" · "FERRICAST_H264_DECODE_BACKEND=vaapi to force" · "opt-in" **amber**
  - #3 `openh264-decode` · "H.264 · openh264 (software)" · "default fallback" · "ready · CPU" green
- `foot` (252,801) Inter 11 `#B0A090`: "Backend-selection cache: crates/codec/src/cache.rs (per-GPU, persistent)"

### 3.5 win.L · Codecs — HEVC + audio + istmo (`9d5cb342-…-111c40d4aa70`, 1280×820; content runs to y=1027, clipped)
(Another board "win.L · Settings · Permissions" exists at a different id; on canvas the two overlap.)
- `sub` "Codecs · HEVC · audio · istmo plugin surface"
- `hdr.hevc` y133 "HEVC · ENCODE"; rows y 151, 217, 283:
  - #1 `nvenc + nvenc-hevc` · "HEVC · ferricast-nvcodec (NVENC)" · "Main10 + HDR10" · "ready · GPU" green
  - #1 `media-foundation` · "HEVC · Media Foundation" · "D3D11-backed" · "Windows" green
  - #1 `videotoolbox` · "HEVC · VideoToolbox" · "CoreVideo" · "macOS" green
- `hdr.hevc.d` y353 "HEVC · DECODE"; rows y 373, 439:
  - #1 `nvdec-hevc-decode` · "HEVC · ferricast-nvcodec (NVDEC)" · "shared cuvid dispatch" · "ready · GPU" green
  - #2 `hevc-decode` · "HEVC · rust_h265 (software)" · "pure Rust, no sys-lib" · "ready · CPU" green
- `hdr.a` y509 "AUDIO"; rows y 529, 595, 661, 727, 793 (last row 793–849 lies below the 820 board edge):
  - #1 `fdk-aac` · "AAC · libfdk-aac" · "encode + decode · HE-AAC v1/v2 (SBR+PS)" · "ready" green
  - #2 `aac` · "AAC-LC · symphonia" · "fallback · FERRICAST_AAC_DECODER=symphonia overrides" · "ready" green
  - #1 `libopus (bundled)` · "Opus · libopus" · "static C build via cmake · encode + decode" · "ready · reference" green
  - #2 `opus-rs` · "Opus · opus-rs" · "pure Rust fallback · distorts above the cap" · "capped 96 kbps" **amber**
  - #1 `alac-decode` · "ALAC · symphonia" · "AirPlay audio" · "ready" green
- `istmo` card (252,867) 996×160 (entirely below board edge). card+:
  - `h` (24,14) Inter 15 `#1C1814` "istmo codec plugin · ferricast.codec"
  - `s` (24,36) Inter 12 `#6C5D4E` "feature: istmo · crate: ferricast-codec · plugin id published to istmo runtime"
  - `p1` (24,60) Inter 12 `#6C5D4E` "Exposes capabilities / gpus / resolve / open / close to Rust, Kotlin + Swift clients."
  - `p2` (24,80) Inter 12 `#6C5D4E` "Frames stay on the Rust side — session handle opens a direct data plane (no copy over istmo wire)."
  - `p3` (24,104) Inter 12 `#1C1814` "Publish plugin on daemon start" — toggle (916,100) ON
  - `p4` (24,124) Inter 12 `#1C1814` "Backend-selection cache (per-GPU)" — toggle (916,120) ON (note: 20px pitch, toggles 24 tall overlap by 4px in file)

### 3.6 win.L · Permissions (`39e8bd03-…-fde4368d30be`)
- `l.sub` (252,185) Inter 13 `#6C5D4E` "Per-OS access ferricast needs to work."
- Rows 996×72, r10, white, 1px inner `#E8DED2`, at y 221, 305, 389, 473, 557 (pitch 84, gap 12).
- Row internals (card+): dot (20,32) 8×8; title `n` (40,14) Inter 15 `#1C1814`; sub `h` (40,36) Inter 12 `#6C5D4E`;
  right status `ok` "Granted" (916,28) Inter 12 `#4F8F6B`; OR button `cta` (826,20) 150×32 fill `#F6F1EC` stroke `#E8DED2` 1 inner r8, label (842,28) Inter 13 `#1C1814`.

| Row | dot | title | sub | right |
|---|---|---|---|---|
| 1 | green | "Screen capture" | "xdg-desktop-portal screen-cast · wlroots fallback ready" | "Granted" |
| 2 | green | "Audio loopback" | "PipeWire monitor sink on sink.alsa_output.pci" | "Granted" |
| 3 | green | "Network discovery" | "Avahi reachable · firewall allows mDNS" | "Granted" |
| 4 | amber | "Firewall · Public" | "Only private network accepts inbound today." | button "Open rules…" |
| 5 | green | "Receiver advertise" | "Advertising as home-office on wlan0" | "Granted" |

### 3.7 win.M · About (`39e8bd03-…-fde439ff3bdc`)
- `big` "ferricast" (252,201) = body+(32,160), 158×48, **Inter 40/400** `#1C1814` (`display`).
- `v` (252,257) **JetBrains Mono 12** `#6C5D4E` "version 0.1.0 · commit 761814e"
- `lic` (252,281) Inter 12 `#6C5D4E` "MIT (core) · GPL-3.0-or-later (fairplay)"
- Action rows 996×60 r10 white 1px inner `#E8DED2` at y 329, 399, 469, 539 (body+288/358/428/498; pitch 70, gap 10).
  card+: title `n` (24,10) Inter 15 `#1C1814`; desc `d` (24,32) Inter 11 `#6C5D4E`; glyph `↗` (964,22) 13×18 Inter 15 `#6C5D4E`.

| title | desc |
|---|---|
| "Open log folder" | "Local logs for this session" |
| "Copy diagnostics" | "Zips settings + last 500 log lines · no video data" |
| "Report an issue" | "Opens github.com/… in your browser" |
| "Check for update" | "Checks once, never phones home otherwise" |

### 3.8 win.Q · Capture (`9d5cb342-…-111c769e3458`, 1280×820)
- `sub` "Capture · provider = istmo-screen-capture (crates.io 0.1.1-alpha.8)"
- Provider card `prov` (252,141) 996×128. card+:
  - `h` (24,14) Inter 15 `#1C1814` "Capture provider"
  - `pk` (24,38) **JetBrains Mono 15 `#C85A2D`** "istmo-screen-capture"
  - `pv` (24,60) Inter 12 `#6C5D4E` "Portal (xdg-desktop-portal) · wlroots foreign-toplevel · wlr-screencopy direct — all are now istmo details."
  - `pn` (24,82) Inter 11 `#B0A090` "Root features pipewire / wlroots / wayland-direct are gone from ferricast's Cargo.toml."
- `src.h` (252,289) Inter 11 `#6C5D4E` "SOURCE KIND · at cast time"
- Source-kind cards 490×100 r10 white, at (252,311) and (758,311) (gap 16). Selected "Full screen": stroke `#C85A2D` 2 inner; "Window": `#E8DED2` 1 inner.
  card+: title `t` (16,12) Inter 15 `#1C1814`; flag `f` (16,34) **JetBrains Mono 11 `#C85A2D`**; desc `d` (16,60) Inter 12 `#6C5D4E`.
  - "Full screen" / "--source screen" / "The monitor set in Settings · Capture or the primary one."
  - "Window" / "--source window" / "Portal picks the window on Wayland · wlroots enumerates on X."
- `src.h2` (252,431) Inter 11 `#6C5D4E` "DEFAULTS"
- Rows (pitch 56):
  - 453/473 "Default monitor" / "Falls back to primary if the chosen one disappears." — select (1000,449) 240×32 value "Primary (auto)", chevron at (1208,457)
  - 509/529 "Send system audio by default" / "Matches `cast --audio`. Can be overridden per session." — toggle (1190,509) ON (backticks are literal characters)
  - 565/585 "Miracast: release WiFi for P2P (Linux)" / "For WiFi adapters that can't hold a second interface (mt7925e)." — toggle (1190,565) OFF

### 3.9 win.R · GPU (`9d5cb342-…-111c98002cfe`, 1280×820)
- `sub` "GPU · hardware encoders + decoders · mirrors CLI --gpu and --list-gpus"
- `pref.h` (252,141) Inter 11 `#6C5D4E` "PREFERENCE"
- Preference chip cards 160×72 r10 white at y=163, x = 252, 424, 596, 768, 940 (pitch 172, gap 12). Selected (`auto`): stroke `#C85A2D` 2 inner; others `#E8DED2` 1 inner.
  card+: label `l` (14,12) Inter 13 `#1C1814`; desc `d` (14,32) Inter 11 `#6C5D4E`.
  - "auto" / "screen GPU, else discrete" (selected)
  - "same-as-capture" / "match capture surface"
  - "integrated" / "prefer iGPU"
  - "discrete" / "prefer dGPU"
  - "custom" / "by PCI / node / LUID"
- Custom input `cust` (252,247) 996×40 (see 2.4) text "/dev/dri/renderD129  ·  0000:01:00.0  ·  luid:000000000000d2f1" (two spaces each side of ·).
- `lg.h` (252,303) Inter 11 `#6C5D4E` "DETECTED GPUs · --list-gpus"
- Table header y=325, Inter 11 `#6C5D4E`: "NODE" x252, "PCI" x460, "GPU" x620, "KIND" x850, "ENCODE" x960, "DECODE" x1120.
- `colSep` (252,343) 996×1 `#E8DED2`.
- Row backgrounds 996×36 r6 at y 349, 393, 437 (pitch 44, gap 8): row0 `#F6F1EC`, row1 `#FFFFFF`, row2 `#F6F1EC` (zebra on the canvas color).
- Highlight (row0 = selected GPU): accent bar `mark.0` (244,353) 4×28 r2 `#C85A2D` — sits 8px left of the table, inset 4 top/bottom.
- Cells at row.y+8, size 12: NODE/PCI/KIND Inter `#6C5D4E`; GPU Inter `#1C1814`; ENCODE/DECODE **JetBrains Mono** `#6C5D4E`.

| NODE | PCI | GPU | KIND | ENCODE | DECODE |
|---|---|---|---|---|---|
| /dev/dri/renderD128 | 0000:01:00.0 | NVIDIA RTX 4070 | discrete | nvenc,nvenc-hevc | nvdec,nvdec-hevc |
| /dev/dri/renderD129 | 0000:00:02.0 | Intel UHD 770 | integrated | vaapi | vaapi-decode |
| - | - | software only | - | x264 | openh264-decode |

- `foot` (252,499) Inter 11 `#B0A090` "Override once with FERRICAST_GPU or --gpu — the picker here persists it."
- `foot2` (252,517) Inter 11 `#B0A090` "Backend-selection cache keeps per-GPU choices warm across restarts (crates/codec/src/cache.rs)."

### 3.10 win.P · Receiver (`9d5cb342-…-111ccbfb32a9`, 1280×820)
- `sub` "Receiver · device name + protocol advert · mDNS"
- `sec1` (252,141) **Inter 18** `#1C1814` "Display name"; `sec1.sub` (252,169) Inter 13 `#6C5D4E` "What sender pickers show when they discover this host on the LAN."
- Two columns: left x=252, right x=780.
  - caps key y205 Inter 11: "TODAY" `#6C5D4E` | "PROPOSED DEFAULT" `#C85A2D`
  - value y223 JetBrains Mono 13: `--receiver-name "Ferricast"` `#1C1814` | `"Ferricast - {istmo.device_info}"` `#C85A2D` (quotes literal)
  - hint y245 Inter 11 `#6C5D4E`: "CLI flag default (crates/gui/src/cli.rs:55). Plain, no device suffix." | "istmo/crates/plugins/device_info reads /sys model_name + manufacturer; falls back to hostname." (right hint is 506 wide → overruns to x=1286, past the window edge)
- Override row: `tn.l` (252,281) Inter 13 `#1C1814` "Device name (override)"; `tn.h` (252,301) Inter 11 `#6C5D4E` "mDNS label · 1–63 bytes · trimmed · no control chars."; input `ti` (540,281) 600×40 → text "Ferricast - ThinkPad X1 Carbon" `#B0A090`.
- `prev.k` (252,345) Inter 11 `#6C5D4E` "PEERS WILL SEE"
- `prev` card (252,365) 996×72 fill `#E8DED2` r10 no stroke. card+:
  - `n` (16,10) Inter 15 `#1C1814` "Ferricast - ThinkPad X1 Carbon"
  - `a` (16,36) JetBrains Mono 11 `#6C5D4E` "_airplay._tcp / _raop._tcp · _googlecast._tcp · _ferricast._tcp · _wifidirect._tcp"
  - `r` (16,54) Inter 11 `#B0A090` "AdvertiseInfo.friendly_name (crates/core/src/advertiser.rs:32) → copied by every receiver impl"
- `gap` card (252,457) 996×92 white, stroke `#C89A2D` 2 inner, r10. card+:
  - `h` (16,10) Inter 15 `#1C1814` "Icon advert · gap"
  - `p1` (16,34) Inter 12 `#6C5D4E` "AdvertiseInfo.icon: Bytes exists but every receiver sets it to Bytes::new() — Chromecast ic= stays empty."
  - `p2` (16,54) Inter 12 `#6C5D4E` `Proposed one-liner: include_bytes!("../../../assets/brand/png/ferricast-symbol-256.png") in advertise_info().`
  - `p3` (16,74) JetBrains Mono 11 `#B0A090` "File: crates/chromecast/src/receiver/mod.rs:250  + crates/airplay/src/receiver.rs:387."
- `sec2` (252,569) Inter 18 `#1C1814` "Advertise"
- Advertise rows (label y / hint y+20, pitch 52), toggles at x=1190, y = label y, all **ON**:
  - 597 "AirPlay 2" / "_airplay._tcp + _raop._tcp · TCP 7000/7100 + UDP 6000/6001/7011"
  - 649 "Chromecast" / "_googlecast._tcp · castv2 with Google CA"
  - 701 "ferricast native" / "_ferricast._tcp · openscreen wire"
  - 753 "Miracast" / "TCP 7236/7250 · requires WiFi-Direct on Linux/Windows · macOS = MS-MICE only"

---

## 4. Dev-note slots to replace with real data

| Board | Slot | Style | Current placeholder |
|---|---|---|---|
| J/K/L/Q/R/P | `sub` under h1 | Mono 12 `#6C5D4E` | commit hash / crate notes |
| J | card `tag` | Mono 10 `#B0A090` | crate + feature names |
| J | Miracast "Sink gate" value | Inter 12 `#1C1814` | "(bc7a050)" |
| K/L | `foot` | Inter 11 `#B0A090` | cache.rs path |
| M | `v` | Mono 12 `#6C5D4E` | "version 0.1.0 · commit 761814e" |
| Q | `pn` | Inter 11 `#B0A090` | Cargo.toml note |
| R | `foot`, `foot2` | Inter 11 `#B0A090` | env var / cache.rs |
| P | `today.h`, `prop.h`, `prev.r`, `gap` card (p1–p3) | see 3.10 | source-file references |
