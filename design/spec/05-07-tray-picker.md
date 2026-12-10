# Spec · 05 Sender Tray + 07 Picker overlays

Source: Penpot file "Ferricast".
- Page "05 · Sender · Tray", board `Tray popup variants · sender` (39e8bd03-b702-80f0-8008-fddc4d46b141)
- Page "07 · Sender · Picker overlays", board `Picker overlays` (39e8bd03-b702-80f0-8008-fddcbd97cfd4)

All numbers come from the file (px, 1x). Positions are `x,y` relative to the **containing popup/modal board** unless
stated otherwise. In Penpot, nested boards such as `body` or `row.*` do not reset the origin, so every coordinate in a
section uses the same origin.
Size is `w×h`. Text boxes are auto-width. Their height is `round(fontSize × 1.2)`.

## 0. Conventions and token map

### Colors (hex → tokens.json)

| hex | primitive | semantic (light unless noted) | used for |
|---|---|---|---|
| `#F6F1EC` | `iron.50` | `bg.canvas` | canvas, popup frame behind card, "Include system audio" pill, Linux window title bar; also `fg.default` in dark (DBusmenu item text) |
| `#FFFFFF` | `white` | `bg.surface`, `accent.fg` | cards, rows, modal, Cancel button, toggle knob, label on accent |
| `#E8DED2` | `iron.100` | `border`, `bg.surface.alt` | 1 px separators/strokes, avatar tiles, chips, segmented track, info card, kbd pill, close button |
| `#1C1814` | `iron.900` | `fg.default` | primary text, toast background |
| `#6C5D4E` | `iron.500` | `fg.muted` | secondary text, footer, inactive tabs |
| `#B0A090` | `iron.300` | `fg.subtle` | section labels (NEARBY / PAIRED RECENTLY), trigger-map "why" column |
| `#C85A2D` | `ember.500` | `accent` / `signal.cast` | live stroke, LV avatar, Stop/Share, toggle on, live dot, selected stroke |
| `#E88057` | `ember.300` | `dark.focus.ring` | toast action "Why?", DBusmenu "Stop casting" item |
| `#C89A2D` | `signal.warn` | — | toast left stripe |
| `#B7311F` | `signal.error` | — | "no decoder available" |
| `#0E1218` | `steel.900` | `dark.bg.canvas` | thumbnail placeholders, picker demo backdrop |
| `#1D232C` | `steel.surface.alt.dark` | `dark.bg.surface.alt` | DBusmenu background and items |
| `#262C35` | `steel.border.dark` | `dark.border` | DBusmenu stroke and separators |
| `#9AA4B1` | `steel.fg.muted.dark` | `dark.fg.muted` | DBusmenu header, shortcuts, submenu arrow; toast sub-line (on dark toast) |
| `#5F6B78` | `steel.500` | `dark.fg.subtle` | DBusmenu section headers |
| `#000000` | `black` | — | scrim (opacity 0.65) |

### Type

All text is weight **400**, letterSpacing **0**, textTransform **none**, align **left**, lineHeight **1.2** (a
multiplier, not the token line-heights). Uppercase labels are typed in capitals; they are not transformed.

| size | family | token | box h |
|---|---|---|---|
| 40 | Inter | `font.size.display` | 48 |
| 24 | Inter | `font.size.h1` | 29 |
| 18 | Inter | `font.size.h2` | 22 |
| 15 | Inter | `font.size.body.lg` | 18 |
| 13 | Inter | `font.size.body` | 16 |
| 12 | Inter / JetBrains Mono | `font.size.mono` (value 12) | 15 |
| 11 | Inter / JetBrains Mono | `font.size.caption` | 14 |
| 10 | Inter | *no token (off-scale)* | 12 |

Mono = `JetBrains Mono` (`font.family.mono`). Everything else is `Inter` (`font.family.sans`).

### Gaps between the file and tokens.json

- Tray popup radius is **16** (`radius.lg`) in the file; the token `component.tray.popup.radius` says `radius.md` (12).
- Device rows are **44** px high in the file; the token `component.device.card.minHeight` is 56. The tray uses compact density.
- Popups and modals have **no shadow** in the file. The subtitle says "OS-styled shadow", and `shadow.overlay`
  (`0 10 28 rgba(0,0,0,.18)`) is the only shadow token.
- Font size 10 has no token.

---

## A. Tray popup (page 05)

Canvas board 2400×2400, fill `#F6F1EC`. Header texts on the canvas (canvas coordinates):
- `title` 32,32 "Sender · Tray popup" Inter 40 `#1C1814`
- `sub` 32,88 "360 × variable · anchored to tray · OS-styled shadow · compact density" Inter 15 `#6C5D4E`

Variant boards on the canvas: A 32,176 · B 432,176 · C 832,176 · D 1232,176 · E 32,720 · F 432,720. Each is 360×480.

### A.0 Shared anatomy (all six variants)

```
popup board 360×480  fill #F6F1EC  r=16  clipContent=true
├─ arrow   rect 14×14 rot 45°, centre (327,-3), fill #F6F1EC   ← clipped by popup, not rendered
├─ card    board 0,0 360×480  fill #FFFFFF  stroke #E8DED2 1px OUTER  r=16  clip
│   ├─ brand  16,14   "ferricast"          Inter 15 #1C1814
│   ├─ sub    16,34   <status line>         Inter 11 #6C5D4E
│   ├─ sep    16,60   rect 328×1 fill #E8DED2
│   ├─ body   board 16,72 328×360 (no fill; content area, x 16…344, y 72…432)
│   ├─ sep2   16,440  rect 328×1 fill #E8DED2
│   ├─ f1     16,452  "⚙  Settings"         Inter 11 #6C5D4E  (glyph U+2699 + TWO spaces)
│   └─ f2     204,452 "↗  Open window"      Inter 11 #6C5D4E  (glyph U+2197 + TWO spaces)
└─ tag     0,500 variant caption Inter 13 #6C5D4E               ← outside 480, clipped
```

Derived paddings:
- Horizontal padding 16 (`space.16`). Content width 328.
- Header: brand top 14, sub top 34, divider at 60, body starts at 72 (12 below the divider).
- Footer: divider at 440, labels at 452 (12 below), bottom padding 14 (452+14 = 466 → 480).
- Footer label `f2` starts at x 204. The two footer items are plain text links with no button chrome.

### A.1 Device row, compact density (`row.<name>`)

Row origin is (16, y). Offsets below are relative to the row.

| element | offset | size | style |
|---|---|---|---|
| row | 0,0 | 328×44 | fill `#FFFFFF`, r 8 (`radius.sm`), no stroke |
| avatar `g` | 8,8 | 28×28 | fill `#E8DED2`, r 6 |
| avatar label `g.lbl` | 14,14 | auto | Inter 10 `#1C1814`, 2-letter code (CC, MC, AP, FR), left-placed 6 px inside the tile (not centred) |
| name `n` | 44,6 | auto | Inter 13 `#1C1814` |
| meta `m` | 44,24 | auto | Inter 11 `#6C5D4E` |

- Row stride is 52 (44 + 8 gap).
- Dimmed devices (audio-only "Kitchen HomePod mini" and the gone "Office projector (gone)") use name colour `#6C5D4E`
  instead of `#1C1814`. Nothing else changes.

**Live row (compact)** is the same row with these overrides:
- row stroke `#C85A2D` 2px **INNER**
- avatar fill `#C85A2D`, label "LV" `#FFFFFF`
- live dot `●` at 304,16, Inter 13 `#C85A2D`

### A.2 Section label

Text is all caps (typed that way), Inter 10 `#B0A090` (`fg.subtle`), at x 16.
- It sits 20 px below the previous row's bottom edge.
- The next row starts 16 px below the label's top (4 px below its 12 px box).

### A.3 Variant A · empty (searching): sub "No devices nearby"

| element | pos | size | style / copy |
|---|---|---|---|
| `empty` board | 16,132 | 328×160 | fill `#E8DED2`, r 10, no stroke |
| `line` | 32,156 | | "Searching your network…" Inter 15 `#1C1814` |
| `sub1` | 32,180 | | "mDNS · Bonjour · SSDP listening on wlan0" Inter 11 `#6C5D4E` |
| `sub2` | 32,198 | | "This is normal — some devices take 5–30 s." Inter 11 `#6C5D4E` |
| `pill.0/1/2` | 32,236 / 100,236 / 168,236 | 60×24 each | fill `#FFFFFF`, stroke `#E8DED2` 1 INNER, r 12; gap 8 |
| pill labels | pill.x+8, 242 | | "AirPlay", "Cast", "Mira": Inter 11 `#1C1814` |

The empty card is 16 px inside the body (padding 16 left, 24 top to the first line).

### A.4 Variant B · 1 device: sub "1 device nearby"

- row at 16,72: CC · "Living-room Chromecast" · "AirPlay 2 · 2 min ago"
- `hint` 16,132: "Click the device to cast your screen." Inter 11 `#6C5D4E` (16 below the row)

### A.5 Variant C · many (grouped): sub "Nearby · 5"

The first group has no section label. Rows at y 72, 124, 176, 228, 280:

| avatar | name | meta | name colour |
|---|---|---|---|
| CC | Living-room Chromecast | AirPlay 2 · 2 min ago | `#1C1814` |
| MC | Sala Samsung TV (Miracast) | WiFi Direct · 8 s | `#1C1814` |
| AP | Apple TV · Bedroom | AirPlay 2 · now | `#1C1814` |
| FR | ferricast · home-office | Receiver · now | `#1C1814` |
| AP | Kitchen HomePod mini | AirPlay 2 · audio-only | `#6C5D4E` |

Then:
- `paired` 16,344 "PAIRED RECENTLY" (section label)
- row 16,360: CC · "Office projector (gone)" (`#6C5D4E`) · "Not responding · 2 d ago"

### A.6 Variant D · 1 live + others: sub "1 live · 4 others"

- Live compact row at 16,72: LV · "Living-room Chromecast" · "Casting 02:14 · 1080p60" (meta `#6C5D4E`) · dot at 320,88.
- `others` 16,136 "NEARBY".
- Rows at y 152 and 204:
  - MC · "Sala Samsung TV (Miracast)" · "WiFi Direct"
  - AP · "Apple TV · Bedroom" · "AirPlay 2"
- `more` 16,260 "+ 2 more…" Inter **12** `#6C5D4E`. It is 12 below the last row and looks like a link, but has no underline.

### A.7 Variant E · live expanded: sub "Casting · Living-room Chromecast"

`live` board at 16,72, 328×180, fill `#FFFFFF`, stroke `#C85A2D` **2 INNER**, r **12** (`radius.md`). Its internal padding is 16.

| element | pos (popup) | size | style / copy |
|---|---|---|---|
| `dev` | 32,84 | | "Living-room Chromecast" Inter 15 `#1C1814` |
| `t` | 32,104 | | "Casting · 02:14" **JetBrains Mono 12** `#C85A2D` |
| chip H.264 | 32,130 | 45×22 | fill `#E8DED2`, r 11 (pill), label at +8,+3 "H.264" Inter 11 `#1C1814` |
| chip AAC-LC | 106,130 | 52×22 | same; label "AAC-LC" |
| chip 1080p60 | 188,130 | 59×22 | same; label "1080p60" |
| `br` | 32,162 | box 225×14 | JetBrains Mono 11 `#6C5D4E`, characters = "6.2 Mb/s · 48 kHz" ⚠ |
| `stop` | 32,190 | 120×40 | fill `#C85A2D`, r 8; label "Stop" at 68,202 Inter 13 `#FFFFFF` |
| `src` | 164,190 | 160×40 | fill `#FFFFFF`, stroke `#E8DED2` 1 INNER, r 8; label "Change source…" at 204,202 Inter 13 `#1C1814` |

Notes on this table:
- Chip x positions as stored: 32 → 106 → 188. The gaps are 29 and 30 and do not follow a regular rhythm.
  Chip padding is 8 horizontal and 3 vertical. That matches `component.chip.padding` (4/8) only roughly.
- ⚠ `br`: the stored characters are "6.2 Mb/s · 48 kHz". The box width and the cached render show
  "6.2 Mb/s · 48 kHz · 10.0.0.44:7236". The text was trimmed after layout, so the address segment is optional or dropped.
- Button labels are left-placed in the file. For Stop, 36 px inset, label 29 wide; for Change source, 40 px inset,
  label 105 wide. Centre them in code, because the intent is centred labels.
- The buttons are 12 apart. The left button is 120 wide; the right one fills to x 324.
- Card padding: 12 from the top edge to `dev`, 16 from `src` to the bottom.

After the card:
- `others` 16,272 "NEARBY", 20 below the card.
- row 16,288: MC · "Sala Samsung TV (Miracast)" · "WiFi Direct"

### A.8 Variant F · codec fallback toast: sub "Codec fallback"

Live compact row at 16,72: LV · "Living-room Chromecast" · "Casting · 00:08" (`#6C5D4E`) · dot.

`toast` board at 16,132, 328×70, fill `#1C1814`, r 10, no shadow:

| element | pos | size | style / copy |
|---|---|---|---|
| `stripe` | 16,132 | 4×70 | fill `#C89A2D` (`signal.warn`). It is an unrounded rect that the toast's r 10 clips into a left accent bar |
| `msg` | 32,144 | | "Device doesn't advertise AC3." Inter 13 `#FFFFFF` |
| `sub` | 32,164 | | "Falling back to AAC-LC — audio continues." Inter 11 `#9AA4B1` |
| `act` | 32,182 | | "Why?" Inter 11 `#E88057` (link, no underline) |

Toast padding: 16 left (12 after the stripe), 12 top, 12 bottom.

### A.9 G · Linux DBusmenu (documentation of the native render)

Canvas position 32,1376. The board is 300×440, fill `#1D232C`, stroke `#262C35` 1 OUTER, r 10. Positions below are relative to the menu.

| element | pos | size | style / copy |
|---|---|---|---|
| `sysHdr` | 12,8 | | "ferricast" Inter 12 `#9AA4B1` |
| `sep0` | 8,32 | 284×1 | `#262C35` |
| `h.40` | 20,44 | | "CURRENT" Inter 10 `#5F6B78` |
| `mi.60` | 0,60 | 300×32 | item fill `#1D232C`. `dot` "●" 8,70 Inter 12 `#E88057`; `l` 20,68 "Stop casting to Living-room Chromecast" Inter 13 `#E88057` |
| `sep1` | 8,96 | 284×1 | `#262C35` |
| `h.104` | 20,108 | | "NEARBY" Inter 10 `#5F6B78` |
| `mi.124` | 0,124 | 300×32 | "Sala Samsung TV" Inter 13 `#F6F1EC` at 20,+8 |
| `mi.156` | 0,156 | 300×32 | "Apple TV · Bedroom" |
| `mi.188` | 0,188 | 300×32 | "home-office receiver" |
| `mi.220` | 0,220 | 300×32 | "More…". Submenu arrow `r` "▸" at 200,228 Inter 11 `#9AA4B1` |
| `sep2` | 8,256 | 284×1 | |
| `mi.264` | 0,264 | 300×32 | "Open ferricast…". Shortcut `k` "⌘," at 220,272 JetBrains Mono 11 `#9AA4B1` |
| `mi.296` | 0,296 | 300×32 | "Pause discovery" |
| `mi.328` | 0,328 | 300×32 | "Settings…" |
| `sep3` | 8,364 | 284×1 | |
| `mi.372` | 0,372 | 300×32 | "Quit". Shortcut "⌘Q" at 220,380 JetBrains Mono 11 `#9AA4B1` |

Layout rules:
- Items are 32 high. The label sits at x 20, y +8.
- Separators are inset 8 and spaced 4 above and 8 below.
- A section header comes 12 below its separator, and its items start 16 below the header.

Captions (canvas coordinates; documentation only):
- `linuxHdr` 32,1280 "Linux · hybrid tray (DBusmenu + rich window)" Inter 24 `#1C1814`
- `linuxSub` 32,1314 "SNI/Dbusmenu only lets the shell render a plain menu. 'Open ferricast…' launches a rich window-popup when the user needs more than text." Inter 13 `#6C5D4E`
- `capG` 352,1392 "What the shell draws" Inter 15 `#1C1814`
- Inter 12 `#6C5D4E`, rows 20 apart:
  - "· DBusmenu over the SNI spec"
  - "· text + separators + icons + checkmarks + submenus"
  - "· zero custom chrome — follows OS theme perfectly"
  - "· Hick-max: keep ≤ 10 items. 'More…' submenu for long lists."
- `capG5` "Why this is enough for 80 % of taps:" Inter 13 `#1C1814`, followed by:
  - "· Stop · Open · Settings · Quit covers the vital path"
  - "· one click to cast a device by name"
- `tagG` 32,1830 "G · Linux · DBusmenu plain (KDE/GNOME native render)"

### A.10 H · Linux frameless window-popup (360×540)

Canvas position 904,1376. Outer board 360×540, fill `#F6F1EC`, r 16. `card` 0,0 360×540, fill `#FFFFFF`, stroke `#E8DED2` 1 OUTER, r 16.

| element | pos | size | style / copy |
|---|---|---|---|
| `tbar` | 0,0 | 360×36 | fill `#F6F1EC` (title bar; square corners, clipped by the card radius) |
| `ttl` | 16,10 | | "ferricast" Inter 12 `#1C1814` |
| `close` | 320,10 | 20×16 | fill `#E8DED2`, r 4 (`radius.xs`) |
| `x` | 327,10 | | "×" Inter 13 `#6C5D4E` |
| `hdr` | 16,52 | | "Devices nearby · 4" Inter 12 `#6C5D4E` |
| `sep` | 16,76 | 328×1 | `#E8DED2` |
| row 92 | 16,92 | 328×44 | live row (stroke `#C85A2D` 2 inner, LV avatar). Name "Living-room Chromecast"; meta "Casting · 02:14" Inter 11 **`#C85A2D`**; **no live dot** |
| row 144 | 16,144 | | MC · "Sala Samsung TV" · "Miracast · WiFi Direct" |
| row 196 | 16,196 | | AP · "Apple TV · Bedroom" · "AirPlay 2" |
| row 248 | 16,248 | | FR · "home-office receiver" · "ferricast receiver" |
| `sep2` | 16,312 | 328×1 | `#E8DED2` (20 below the last row) |
| `f1` | 16,324 | | "⚙ Settings" (ONE space) Inter 11 `#6C5D4E` |
| `f2` | 196,324 | | "↗ Open main window" (ONE space) Inter 11 `#6C5D4E` |

The rows use the same compact anatomy as A.1. The rest of the window below the footer is empty white (y 338…540).

Captions:
- `capH` 1288,1392 "Launched explicitly, not auto-anchored to tray icon" Inter 15 `#1C1814`
- Inter 12 `#6C5D4E`:
  - "· Frameless, floating, stay-on-top, closes on focus-loss"
  - "· Positioned at cursor (approximation of 'near the icon')"
  - "· Wayland: uses xdg_popup with the main window as parent"
  - "· wlroots: can ask wlr-layer-shell for near-tray anchoring"
- "Why not the only tray?" Inter 13 `#1C1814`, followed by:
  - "· Right-click on icon still shows DBusmenu — zero clicks for repeat users"
  - "· First-timers get the window via left-click default"
- `tagH` 904,1830 "H · Linux · 'Open ferricast…' opens a frameless 360×540 window near the cursor"

### A.11 I · Linux trigger map (behaviour; verbatim)

Board at 32,1900, 1232×320, fill `#FFFFFF`, stroke `#E8DED2` 1 outer, r 12.
- Title "I · Linux trigger map" Inter 18 `#1C1814` at 24,20.
- Sub "What each click does — same binary, same state, two surfaces." Inter 13 `#6C5D4E` at 24,44.
- Columns:
  - trigger at x 24, Inter 13 `#1C1814`
  - action at x 220, Inter 13 `#6C5D4E`
  - why at x 720, Inter 12 `#B0A090`
- Rows start at y 80 and are 44 apart.

| Trigger | Action | Why |
|---|---|---|
| Left-click tray icon | Opens the rich window-popup (H) | fast path — devices in reach |
| Right-click tray icon | Shows DBusmenu (G) | native, fast, keyboard-driven |
| Shell shortcut | Super+C · toggles the rich window-popup | user-chosen hotkey, no icon hunt |
| Scroll on tray icon | Cycles through casting sessions (stop current, start next) | muscle memory for repeat casting |
| D-Bus method | org.ferricast.Cast.Start(dev) · open any session | scripts, Rofi, custom panels |

---

## B. Picker overlays (page 07)

Canvas board 2678×1600, fill `#F6F1EC`.
- `title` 32,32 "Source picker overlays" Inter 40 `#1C1814`
- `sub` 32,88 "Native portal first, our fallback second — same layout so muscle memory survives" Inter 15 `#6C5D4E`

### B.A Native portal: documentation only, we do not own this chrome

`nativeHolder` 32,176 720×560 holds `portal` 720×520 (white, stroke `#E8DED2` 1 outer, r 16).
- Content: "Share your screen" (Inter 15), "Select content for ferricast to share" (Inter 12 muted).
- Segmented control: Monitor / Window / Virtual. Track 672×36, r 10; segments 217.33×28, r 8.
- Two monitor cards 328×220: "Monitor 1" / "Monitor 2", "3840×2160 · 60 Hz".
- Buttons: Cancel 100×36 and Share 136×36.
- Hidden header text (clipped): "A · Linux portal (xdg-desktop-portal)".
- Tag: "A · native portal (we don't own this chrome)".

Do not implement this; it only shows that our fallback mirrors the portal layout.

### B.0 Scrim (demo frame around each fallback dialog)

The `dim.*` board is 896×640 (canvas: B at 768,176; C at 1696,176), fill `#0E1218`, r 24. It contains:
- `op` rect 896×640, fill `#000000`, **opacity 0.65**, r 24. This is the scrim. In the app it is a full-window
  black 65 % overlay; the 24 radius and `#0E1218` underlay only frame the mock.
- `modal` at 108,60 (centred: (896−680)/2 = 108, (640−520)/2 = 60).

### B.1 Dialog shell (B and C identical)

`modal` 680×520, fill `#FFFFFF`, stroke `#E8DED2` 1 **OUTER**, r 16 (`radius.lg`), **no shadow**, padding 24. Positions are relative to the modal.

| element | pos | size | style / copy |
|---|---|---|---|
| `hdr` | 24,20 | | "Pick a source" Inter 18 `#1C1814` |
| `sub` | 24,44 | | "for Living-room Chromecast" Inter 13 `#6C5D4E` |
| `kbd` | 536,20 | 112×24 | fill `#E8DED2`, r 999 (pill) |
| `kbd.l` | 548,24 | | "Esc to cancel" Inter 11 `#6C5D4E` (12 left padding) |
| `tabs` track | 24,80 | 632×36 | fill `#E8DED2`, r 10, inner padding 4 |
| tab Monitors | 28,84 | 204×28 | r 8 |
| tab Windows | 236,84 | 204×28 | r 8 |
| tab Areas | 444,84 | 204×28 | r 8 |
| tab labels | tab.x+24, 90 | | "Monitors" / "Windows" / "Areas" Inter 12 |

- The `kbd` pill's right edge is 648, which is 32 from the modal edge, not 24.
- Tabs are 4 apart. The tab row ends at 648 while the track ends at 656, so the right inset is 8, not 4 (file as-is).
- Tab states:
  - active: segment fill `#FFFFFF`, label `#1C1814`
  - inactive: segment fill `#E8DED2` (same as the track, so it looks transparent), label `#6C5D4E`

Footer (identical in B and C):

| element | pos | size | style / copy |
|---|---|---|---|
| `incAudio` pill | 24,456 | 220×36 | fill `#F6F1EC`, r 8 |
| `incAudio.l` | 44,464 | | "Include system audio" Inter 13 `#1C1814` (20 left padding) |
| `toggle` | 204,462 | 32×20 | fill `#C85A2D` (on), r 999 |
| `knob` | 220,464 | 16×16 | fill `#FFFFFF`, r 999. "On" = flush right inside the track (x 220…236), 2 from top and bottom |
| `cancel` | 436,456 | 100×36 | fill `#FFFFFF`, stroke `#E8DED2` 1 INNER, r 8 (ghost/secondary) |
| `cancel.l` | 456,464 | | "Cancel" Inter 13 `#1C1814` |
| `share` | 544,456 | 112×36 | fill `#C85A2D`, r 8 (primary) |
| `share.l` | 568,464 | | "Share" Inter 13 `#FFFFFF` |

- The toggle ends 8 from the pill's right edge (236 vs 244).
- Buttons are 8 apart. Share's right edge is 656, so the right padding is 24.
- The footer bottom is 492; 28 from the modal bottom.
- Button labels are left-inset 20 (Cancel) and 24 (Share) in the file. Centre them in code.

### B.2 Variant B · fallback · Monitors (tab Monitors active)

Monitor cards:

| element | pos | size | style / copy |
|---|---|---|---|
| card 1 (selected) | 24,136 | 296×204 | fill `#FFFFFF`, stroke **`#C85A2D` 3 INNER**, r 10 |
| └ `img` | 36,148 | 272×148 | fill `#0E1218`, r 6 (12 inset) |
| └ `l` | 36,304 | | "Monitor 1 · HDMI-A-1 · 3840×2160" Inter 12 `#1C1814` |
| └ `m` | 36,320 | | "3840×2160 · 60 Hz" Inter 10 `#6C5D4E` |
| card 2 | 336,136 | 296×204 | fill `#FFFFFF`, stroke `#E8DED2` 1 INNER, r 10 |
| └ `img` | 348,148 | 272×148 | `#0E1218`, r 6 |
| └ `l` | 348,304 | | "Monitor 2 · DP-2 · 2560×1440" Inter 12 `#1C1814` |
| └ `m` | 348,320 | | "3840×2160 · 60 Hz" Inter 10 `#6C5D4E` (copy says 3840×2160 even though the label says 2560×1440; verbatim from the file) |

- Cards are 16 apart, 20 below the tabs.
- The cards end at x 632, not 656, so the grid is 24 short of the right padding.
- The sub-line in this dialog is **Inter 10, not mono**.

Info card:
- `hint` rect 24,360, 608×72, fill `#E8DED2`, r 10.
- `h1` 40,376 "Wayland direct capture available" Inter 13 `#1C1814`.
- `h2` 40,398 "Falls back to PipeWire portal if wlr-screencopy refuses." Inter 11 `#6C5D4E`.
- Padding is 16. The card is 20 below the thumbnails.

### B.3 Variant C · fallback · Windows (tab Windows active)

Window rows: x 24, 608×60, fill `#FFFFFF`, r 8, stride 68 (gap 8), starting at y 136.

| row | y | stroke | title `n` (Inter 15 `#1C1814`) | sub `m` (JetBrains Mono 11) |
|---|---|---|---|---|
| w.0 | 136 | `#E8DED2` 1 INNER | "Firefox — Example.com" | "no decoder available" **`#B7311F`** (`signal.error`) |
| w.1 (selected) | 204 | **`#C85A2D` 2 INNER** | "VS Code — ferricast/" | "AF6 1920×1080" `#6C5D4E` |
| w.2 | 272 | `#E8DED2` 1 INNER | "Spotify" | "offscreen · will send black" `#6C5D4E` |
| w.3 | 340 | `#E8DED2` 1 INNER | "Terminal — htop" | "AF6 1280×720" `#6C5D4E` |

Row internals, offset from the row:
- thumb `th` at +12,+12, 64×36, fill `#0E1218`, r 4
- title at +88,+10
- sub at +88,+30

Notes:
- The selected stroke is 2 here; on monitor cards it is 3.
- The rows end at x 632, the same as the Monitors grid. The footer is the same as in B.1.
- No info card. The footer stays at y 456.

Tags on the canvas (Inter 13 `#6C5D4E`): "B · fallback · Monitors" at 768,836 and "C · fallback · Windows" at 1696,836.
