# 06a · Sender window — Devices + Activity (pixel spec)

Source: Penpot file "Ferricast", page `06 · Sender · Window`, top board `Window · sender`.
Boards: win.A–H (Devices) and win.N, win.O (Activity). All values read from the file.
**Coordinates are absolute within the 1280×800 window board** (origin = window top-left), not relative to the parent `body`/`side` board.

## Conventions

- Fonts: every text is `Inter` weight **400** unless marked `Mono` (= `JetBrains Mono` 400). No 500/700 anywhere in these boards.
- Line height: every text is `lineHeight 1.2` (relative), `letterSpacing 0`, `textTransform none`, `align left`, `growType auto-width`. The text box height is therefore `round(size × 1.2)`: 11→14, 12→15, 13→16, 15→18, 18→22, 24→29. Text `y` below is the top of that box.
- Upper-case strings (`WHEN`, `DEVICE`, …) are literal characters, not a text transform.
- Strokes: `inner` = drawn inside the bounds (Freya `border` inner alignment); `outer` = outside.
- Text widths are the Penpot auto-width measurements (Inter at that size); listed so centring can be checked.

### Colour → token map

| Hex | Token | Semantic (light) |
|---|---|---|
| `#F6F1EC` | iron.50 | bg.canvas |
| `#E8DED2` | iron.100 | bg.surface.alt / border |
| `#B0A090` | iron.300 | fg.subtle |
| `#6C5D4E` | iron.500 | fg.muted |
| `#1C1814` | iron.900 | fg.default |
| `#FFFFFF` (also written `#fff`) | white | bg.surface / accent.fg |
| `#C85A2D` | ember.500 = signal.cast | accent |
| `#B7311F` | signal.error | — |
| `#4F8F6B` | signal.ready | — |
| `#C89A2D` | signal.warn | — |
| `#FF5F57` / `#FEBC2E` / `#28C840` | (none — macOS traffic-light literals) | — |

---

## 1. Window shell (identical in A–H, N, O)

**Window board**: 1280×800, fill `#F6F1EC` iron.50, stroke `#E8DED2` iron.100 1px **outer**, radius 12 (clips content).

**Titlebar `bar`**: x0 y0 1280×40, fill `#FFFFFF`, no own stroke/radius (rounded top corners come from window clip).
- Traffic lights: 12×12, radius 6, y14 — `dot1` x16 `#FF5F57`, `dot2` x36 `#FEBC2E`, `dot3` x56 `#28C840` (20 px pitch, 8 px gap).
- Title `"ferricast"`: x600 y12, Inter 13 `#1C1814` (w52 h16). (Centred: (1280−52)/2 = 614 would be true centre; the file places it at x600 — use 600 for pixel parity, or centre if preferred.)

**Separator `sep`**: rect x0 y40 1280×1, fill `#E8DED2` iron.100. (This is the titlebar bottom border; content starts at y41.)

**Sidebar `side`**: x0 y41 220×759, fill `#F6F1EC` iron.50 (same as window → visually flush).
- Right border `sideSep`: rect x219 y41 1×759, fill `#E8DED2` (inside the 220 width).
- Brand `"ferricast"`: x20 y61, Inter **15** `#1C1814` (w60 h18).
- Brand sub `"cast hub"`: x20 y81, Inter 11 `#6C5D4E` (w45 h14).
- Nav rows: x12, w196, h36, radius 8, 8 px gap (pitch 44). y: Devices 129, Protocols 173, Activity 217, Settings 261.
  - Active row fill `#E8DED2` iron.100; inactive row fill `#F6F1EC` (= transparent on canvas).
  - Label: x24, y = row.y + 8, Inter 13. Active `#1C1814`, inactive `#6C5D4E`.
  - Count badge (plain text, no pill): x180, y = row.y + 8, Inter 11 `#6C5D4E` (both active and inactive). Values: Devices `"3"`, Protocols `"4"`; Activity and Settings have no badge.
  - Active row: Devices in A–H; Activity in N, O.
- Footer: `"Listening on wlan0"` x20 y769 Inter 11 `#6C5D4E` (w98); `"no sessions"` x20 y785 Inter 11 `#B0A090` iron.300 (w62). (Bottom of second line = 799 → effectively 1 px from window bottom.)

**Content `body`**: x220 y41 1060×759, fill `#F6F1EC`, no layout. Content left edge x252 (32 px from body edge), right edge x1248 (32 px right padding; 996 px content width). Page title top y65 (24 px below body top).

---

## 2. Devices page header (A–H)

- `h1` `"Devices"`: x252 y65, Inter **24** `#1C1814` (w91 h29).
- `sub`: x252 y97, Inter 13 `#6C5D4E`. Copy per board: A `"6 nearby"`, B `"searching your network"`, C/D `"Last 30 days"`, E/F `"Added by hand"`, G/H `"2 nearby"`.
- **Search field** `search`: x252 y129 440×40, fill `#FFFFFF`, stroke `#E8DED2` 1px inner, radius 8.
  - Placeholder: single text `"⌘F · Search by name…"` at x268 y141 (16 px left pad, vertically centred: 40−16=24/2 → +12), Inter 13 `#B0A090` iron.300 (w143). The `⌘F ·` prefix is part of the same text run, same style.
- **Segmented control** `seg`: x716 y129 320×40, fill `#E8DED2` iron.100, radius 10, no stroke.
  - Three pills 100×32, radius 8, y133 (4 px inset), x 720 / 824 / 928 (4 px gap). Note 928+100 = 1028 → 8 px right inset (left 4); keep exact.
  - Active pill fill `#FFFFFF`, label `#1C1814`; inactive pill fill `#E8DED2` (same as track), label `#6C5D4E`.
  - Labels Inter **12**, y141, x = pill.x + 24: `"Nearby"` 744, `"Paired"` 848, `"Manual"` 952 (left-aligned at +24, not centred).
  - Active: Nearby in A, B, G, H; Paired in C, D; Manual in E, F.
- **"+ Add device" primary button** (E, F only): rect `add` x1088 y129 160×40, fill `#C85A2D` accent, radius 8, no stroke. Label `"+ Add device"` x1112 y141 (24 px left pad, +12 top), Inter 13 `#FFFFFF` (w82). Search and seg keep the same geometry as other tabs (seg ends at 1036, 52 px gap to button).

---

## 3. Device row (`d.N`)

Geometry common to all variants:
- Row board: x252, w996, h72, radius 10, fill `#FFFFFF`. First row y185; pitch 80 (8 px gap): 185, 265, 345, 425, 505, 585. List starts 16 px below the search/seg bottom (169).
- Avatar `g`: x268 (16 px pad), y = row.y + 16, 40×40, radius 8.
- Avatar label `g.l`: x278 (avatar + 10), y = row.y + 26 (avatar + 10), Inter 11, 2-letter code. Left-aligned at +10 (not centred; widths 14–18).
- Title `n`: x324 (avatar right 308 + 16), y = row.y + 14, Inter **15** `#1C1814` (h18).
- Subtitle `m`: x324, y = row.y + 36, Inter 12 (h15) — colour per variant.
- Action button: x1136, y = row.y + 20, 96×32, radius 8 (right edge 1232 = row right − 16).
  - Label x1156 (button + 20), y = row.y + 28 (button + 8), Inter 13 (h16).
- `⋯` glyph `dots`: separate text `"⋯"` at x1216, y = row.y + 28, Inter **15** `#6C5D4E` (w15 h18). It sits **on top of the button's right 16 px** (button spans 1136–1232; glyph 1216–1231), drawn after the button in z-order — no separate hit-box or background. Present in every row variant, including the live and negotiating rows.

### 3a. Idle (A d.1–d.4, C, E, G d.1, H)
- Row stroke `#E8DED2` iron.100 **1px inner**.
- Avatar fill `#E8DED2`, label `#1C1814`.
- Subtitle `#6C5D4E`.
- `Cast` button: fill `#FFFFFF`, stroke `#E8DED2` 1px inner; label `"Cast"` `#1C1814` (w28).

### 3b. Live / casting (A d.0)
- Row stroke `#C85A2D` accent **2px inner**.
- Avatar fill `#C85A2D`, label `"LV"` `#FFFFFF`.
- Subtitle `"Casting · 02:14"` in **Mono 12** `#C85A2D` (w108).
- `Stop` button: fill `#C85A2D`, no stroke; label `"Stop"` `#FFFFFF` Inter 13 (w29).
- `⋯` stays `#6C5D4E` over the accent button.

### 3c. Error / no encoder (A d.5)
- Row stroke `#B7311F` signal.error **2px inner**.
- Avatar normal (`#E8DED2`, `"CC"` `#1C1814`).
- Subtitle `"No encoder installed"` `#B7311F`.
- Disabled-style button: fill `#E8DED2` iron.100, **no stroke**; label `"No encoder"` at **x1148** (button + 12), y = row.y + 28, Inter **12** `#B7311F` (w67, h15). The `⋯` overlaps the end of this label (label ends 1215, glyph starts 1216).

### 3d. Paired (C) — idle row style; subtitles are last-seen text
`"Last seen now"`, `"Last seen 2 h ago"`, `"Last seen 2 d ago · offline"`, `"Last seen 1 w ago"` — all Inter 12 `#6C5D4E` (offline has no special colour).

### 3e. Manual (E) — idle row style; title is host/IP
`"work-projector.lan"` / `"Chromecast · auto-detect"`; `"10.0.0.44"` / `"AirPlay 2 · pinned port 7000"`.

---

## 4. Inline negotiating control (G d.0)

Replaces the Cast button in the row at y185 (`neg` board):
- Box: x1008 y201 (row.y + 16) 200×40, fill `#E8DED2` iron.100, radius 8, no stroke. Right edge 1208.
- `"Negotiating…"`: x1020 y207 (box + 12, + 6), Inter 12 `#C85A2D` accent (w76).
- `"Cancel"`: x1168 y207, Inter 11 `#6C5D4E` (w37, right edge 1205).
- Progress track `bar`: x1020 y225 (box + 18) 176×4, fill `#FFFFFF`, radius 2.
- Progress fill: x1020 y225 90×4, fill `#C85A2D`, radius 2 → fraction 90/176 ≈ 0.511 (shown half-way; animate).
- `⋯` unchanged at x1216 y213 — sits to the right of the box (8 px gap), not overlapping.
- Row stroke stays idle (`#E8DED2` 1px); avatar idle.

---

## 5. Context menu (H)

Menu `ctx` is a sibling in `body` (overlay), anchored to row d.0 (row at y185–257, ⋯ at x1216 y213):
- Box: x1000 y191 240×200, fill `#FFFFFF`, stroke `#E8DED2` 1px **outer**, radius 10. **No shadow** in the file (tokens offer `shadow.overlay` 0 10 28 rgba(0,0,0,.18) if wanted — not in design).
  - Relative to row: top = row.y + 6; right edge 1240 = row right − 8; covers the Cast button and ⋯ of the anchor row and overlaps the next row.
- Items: full menu width (x1000, w240), h32, radius 6, first at y199 (8 px top pad), pitch 36 (4 px gap): 199, 235, 271, 307, 343. Last ends 375 → 16 px bottom space to 391.
  - Item fill default `#FFFFFF`; hovered item (`it.1`) fill `#E8DED2` iron.100, radius 6. (Visually it reads inset because the menu's 1 px stroke/radius clip it.)
  - Label: x1012 (item + 12), y = item.y + 8, Inter 13 `#1C1814`.
  - Check glyph `"✓"`: x1180, y = item.y + 8, Inter 13 `#C85A2D` accent (w10).
  - Shortcut: x1210, y = item.y + 8, **Mono 11** `#6C5D4E` (left-aligned at 1210).
- Items verbatim (label | check | shortcut):
  1. `Rename…` | — | `⌘R`
  2. `Pin on top` | `✓` | — (hovered)
  3. `Audio-only by default` | — | —
  4. `Set as default` | — | `⌘D`
  5. `Forget` | — | `⌫`
- No separators, no destructive red on Forget.

---

## 6. Empty-state cards

All: board `empty`, x252, w996, fill `#E8DED2` iron.100, radius 12, no stroke, no layout.

### B · Nearby searching
- Card y193 h200 (24 px below search bottom; note 8 px more than list start 185).
- `h` `"Searching your network…"` x276 y217 (24 pad), Inter 15 `#1C1814`.
- `p` `"mDNS, Bonjour and SSDP are active. Some devices take 5–30 s."` x276 y241, Inter 13 `#6C5D4E`.
- CTA (white ghost): rect x276 y293 200×40, fill `#FFFFFF`, **no stroke**, radius 8; label `"Enter one by IP"` x300 y305 (+24, +12) Inter 13 `#1C1814`.

### D · Paired empty
- Card y193 h200.
- `h` `"Nothing paired yet."` x276 y217 Inter 15 `#1C1814`.
- `p` `"Devices you cast to show up here so you can find them later even when they're asleep."` x276 y241 Inter 13 `#6C5D4E`.
- No button.

### F · Manual empty
- Card y193 h200 (header also shows the primary "+ Add device" button, §2).
- `h` `"No manual entries."` x276 y217 Inter 15 `#1C1814`.
- `p` `"Add a device by hostname or IP if mDNS can't reach across your VLANs."` x276 y241 Inter 13 `#6C5D4E`.
- CTA white ghost: x276 y293 200×40 `#FFFFFF` r8 no stroke; label `"+ Add device"` x300 y305 Inter 13 `#1C1814`.

### O · Activity empty / first-run
- No `sub` line under h1 `"Activity"` (x252 y65 Inter 24).
- Card y113 h240 (h1 box ends at y94 → 19 px gap; card top = where `sub` would end 113).
- Padding 32: `h` `"No sessions yet."` x284 y145, Inter **18** `#1C1814` (h22).
- `p` `"Cast something once — it shows up here automatically."` x284 y173, Inter 13 `#6C5D4E`.
- `p2` `"Activity stays local. Nothing leaves the app."` x284 y193, Inter 11 `#B0A090` iron.300.
- CTA **primary**: rect x284 y249 200×**48**, fill `#C85A2D`, radius **10**; label `"Cast now"` x320 y263 (+36, +14), Inter **15** `#FFFFFF`. Card bottom 353 → 56 px below button.

---

## 7. Activity table (N)

- h1 `"Activity"` x252 y65 Inter 24 `#1C1814` (w86).
- sub `"This week · 12 sessions · 4 h 22 m"` x252 y97 Inter 13 `#6C5D4E`.
- Columns (x, 170 px pitch): WHEN 252 · DEVICE 422 · PROTOCOL 592 · CODEC 762 · DURATION 932 · QUALITY 1102.
- Header texts: y149, Inter 11 `#6C5D4E`, literal upper-case, letterSpacing 0.
- Header separator `hdrLine`: x252 y169 996×1, fill `#E8DED2`.
- Rows: background rects `rb.i` x252, w996, h36, radius 6, first y181 (12 px below line), pitch 44 (8 px gap): 181, 225, 269, 313, 357.
  - Zebra: even rows (0, 2, 4) fill `#F6F1EC` iron.50 (same as canvas → invisible); odd rows (1, 3) fill `#FFFFFF`.
  - Cell text y = row.y + 8, Inter 12 (h15), x = column x (no horizontal inset — cells start flush with the row rect's left edge at 252).
- Per-column styles:
  - WHEN: Inter 12 `#6C5D4E`
  - DEVICE: Inter 12 `#1C1814`
  - PROTOCOL: Inter 12 `#6C5D4E`
  - CODEC: **Mono 12** `#6C5D4E`
  - DURATION: **Mono 12** `#6C5D4E`
  - QUALITY: Inter 12; `ok` = `#4F8F6B` signal.ready, `fallback` = `#C89A2D` signal.warn.
- Rows verbatim:

| WHEN | DEVICE | PROTOCOL | CODEC | DURATION | QUALITY |
|---|---|---|---|---|---|
| 2 min ago | Living-room Chromecast | Chromecast | H.264 · AAC | 02:14 | ok |
| 1 h ago | Sala Samsung TV | Miracast | H.264 · AAC | 48:03 | ok |
| yesterday | Apple TV · Bedroom | AirPlay 2 | HEVC · AAC | 12:40 | ok |
| Mon 09:12 | Office projector | Chromecast | H.264 · AAC | 08:22 | fallback |
| Mon 08:40 | home-office receiver | ferricast | H.264 · Opus | 01:09 | ok |

---

## 8. Verbatim copy (all boards)

Shell: `ferricast` (titlebar) · `ferricast` / `cast hub` (brand) · `Devices` `3` · `Protocols` `4` · `Activity` · `Settings` · `Listening on wlan0` · `no sessions`.

Devices header: `Devices` · `⌘F · Search by name…` · `Nearby` · `Paired` · `Manual` · `+ Add device` (E, F).

| Board | sub | Rows (avatar · title · subtitle · button) / empty |
|---|---|---|
| A Nearby full | `6 nearby` | `LV` · `Living-room Chromecast` · `Casting · 02:14` · `Stop`; `MC` · `Sala Samsung TV` · `Miracast · WiFi Direct` · `Cast`; `AP` · `Apple TV · Bedroom` · `AirPlay 2` · `Cast`; `FR` · `home-office receiver` · `ferricast receiver` · `Cast`; `AP` · `Kitchen HomePod mini` · `AirPlay 2 · audio-only` · `Cast`; `CC` · `Office projector` · `No encoder installed` · `No encoder` |
| B Nearby empty | `searching your network` | `Searching your network…` / `mDNS, Bonjour and SSDP are active. Some devices take 5–30 s.` / [`Enter one by IP`] |
| C Paired full | `Last 30 days` | `CC` · `Living-room Chromecast` · `Last seen now`; `AP` · `Apple TV · Bedroom` · `Last seen 2 h ago`; `CC` · `Office projector` · `Last seen 2 d ago · offline`; `MC` · `Sala Samsung TV` · `Last seen 1 w ago` — all `Cast` |
| D Paired empty | `Last 30 days` | `Nothing paired yet.` / `Devices you cast to show up here so you can find them later even when they're asleep.` |
| E Manual full | `Added by hand` | `CC` · `work-projector.lan` · `Chromecast · auto-detect`; `AP` · `10.0.0.44` · `AirPlay 2 · pinned port 7000` — both `Cast` |
| F Manual empty | `Added by hand` | `No manual entries.` / `Add a device by hostname or IP if mDNS can't reach across your VLANs.` / [`+ Add device`] |
| G Negotiating | `2 nearby` | `AP` · `Apple TV · Bedroom` · `AirPlay 2` · [`Negotiating…` `Cancel` + progress]; `FR` · `home-office receiver` · `ferricast receiver` · `Cast` |
| H Context menu | `2 nearby` | same two rows as G but both with `Cast`; menu `Rename…` `⌘R` / `Pin on top` `✓` / `Audio-only by default` / `Set as default` `⌘D` / `Forget` `⌫` |
| N Activity full | `This week · 12 sessions · 4 h 22 m` | headers `WHEN` `DEVICE` `PROTOCOL` `CODEC` `DURATION` `QUALITY`; rows per §7 |
| O Activity empty | — | `No sessions yet.` / `Cast something once — it shows up here automatically.` / `Activity stays local. Nothing leaves the app.` / [`Cast now`] |

Avatar codes map to protocol: `CC` Chromecast, `MC` Miracast, `AP` AirPlay, `FR` ferricast; `LV` = live (overrides code).

Every row in every board carries the `⋯` glyph at x1216.

## Notes / quirks in the file

- Avatar labels, button labels and segmented labels are left-aligned at fixed insets, not centred; widths vary 14–18 px (avatars) so true centring would move them ≤3 px.
- Sidebar footer second line ends at y799 (no bottom padding).
- Segmented control inner pills leave 4 px left / 8 px right inset.
- Context-menu hover row spans the full menu width (no horizontal inset); only the parent's radius-10 clip rounds it.
- Bar title at x600 is ~14 px left of true centre.
