# Spec · 08 Receiver · 09 Onboarding + permissions · 10 States + edge cases

Source: the Penpot file "Ferricast", read-only extraction on 2026-12-09.
- Page 08 board `39e8bd03-b702-80f0-8008-fde35cfe97f3` ("Receiver", 2800x2400)
- Page 09 board `39e8bd03-b702-80f0-8008-fde4eb49ec34` ("Onboarding", 2400x2600)
- Page 10 board `39e8bd03-b702-80f0-8008-fddd6cb3de50` ("States", 2800x2200)

## Conventions

- `@x,y WxH` means position relative to the containing screen or card (top-left), then size, in px.
- Text style is written `family size/weight lh color`. **All text in these pages has the same settings:** weight 400, lineHeight 1.2 (relative, so the box height is size × 1.2), letterSpacing 0, textTransform none, align left, growType auto-width. These values are not repeated below.
  - Note: Penpot uses lh 1.2, not the `font.line` token values (for example 13→20). The box heights match 1.2: 11→14, 12→15, 13→16, 15→18, 18→22, 24→29, 28→34, 40→48, 56→68.
  - "UPPERCASE" copy (GRANTED, NEEDS ACTION…) is typed in capitals. It does not come from a text transform.
- No shape on these pages has shadows, blur, opacity (other than the one dim layer noted) or flex/grid layout. Everything is positioned absolutely. The `shadow.overlay` token is **not** applied to any overlay card.
- Strokes: `inner` = inside alignment, `outer` = outside alignment.
- Colour → token. The file uses lowercase hex. `#fff` is used on some labels and means white.

| hex | token(s) |
|---|---|
| #F6F1EC | iron.50 · light bg.canvas · dark fg.default |
| #E8DED2 | iron.100 · light bg.surface.alt · light border |
| #B0A090 | iron.300 · light fg.subtle |
| #6C5D4E | iron.500 · light fg.muted |
| #1C1814 | iron.900 · light fg.default · dark accent.fg |
| #C85A2D | ember.500 · accent · signal.cast |
| #E88057 | ember.300 · dark focus.ring |
| #0E1218 | steel.900 · dark bg.canvas |
| #9AA4B1 | steel.fg.muted.dark · dark fg.muted |
| #4F8F6B | signal.ready |
| #C89A2D | signal.warn |
| #B7311F | signal.error |
| #FFFFFF | white · light bg.surface |
| #000000 | black |
| #111111 | **no token** (Live screen outer fill, hidden under a black rect) |

---

# A) Page 08 · Receiver · Idle + active

Every screen is a board with a 24 px corner radius. The radius is only for the mock: the real receiver is fullscreen and has no radius.
Screens A–D are **1200x720**. Screens E–F are **1200x580**.
Fractions are `x/W, y/H` of the screen. Use the fractions for arbitrary resolutions.

## Shared idle hero layout (A, B, C, and behind D)

| element | name | abs @x,y | WxH | frac x, y | style |
|---|---|---|---|---|---|
| hostname, top-left | `name` | @32,32 | ~88–94 x 18 | 0.0267, 0.0444 | Inter 15 · fg.muted |
| wordmark | `brand` "ferricast" | @500,250 | 158x48 | 0.4167, 0.3472 | Inter 40 · fg.default |
| breathing dot | `dot` (rect, r=999 → circle) | @588,336 | 24x24 | 0.49, 0.4667 (centre 0.5, 0.4833) | fill accent |
| "code" label | `code.lbl` "code" | @520,388 | 29x15 | 0.4333, 0.5389 | Inter 12 · fg.muted |
| 4-digit code | `code` | @560,408 | 135x68 | 0.4667, 0.5667 | JetBrains Mono 56 · accent |
| hint | `say` | @400,496 | 352x16 | 0.3333, 0.6889 | Inter 13 · fg.muted |

Hint copy: `Say the code to your sender, or pick this device by name.`

Vertical rhythm, absolute px:
- wordmark bottom 298 → dot top 336: gap 38
- dot bottom 360 → label 388: gap 28
- label bottom 403 → code 408: gap 5
- code bottom 476 → hint 496: gap 20

The whole stack spans y 250–512. Its centre is at 381, which is 21 px below the screen centre (360).

**Centring caveat.** Only the dot is exactly centred (centre x = 600). The text boxes are not centred by the numbers:
- wordmark centre x = 579
- code centre x = 627.5
- label x = 520 (left of the code)
- hint centre x = 576

The export shows the same visible offsets. The intent reads as "one centred column". Rebuild it centred on screen width, and treat the offsets as designer drift unless you are told to copy them exactly.

The breathing dot is described as "breathing accent is the only motion". Motion token: `motion.duration.breathing` = 1600 ms.

### Per-theme values

| screen | bg (board fill) | hostname text | hostname colour | wordmark colour | dot colour | label/hint colour | code text | code colour |
|---|---|---|---|---|---|---|---|---|
| A Idle Light | #F6F1EC iron.50 (bg.canvas light) | `home-office` | #6C5D4E iron.500 | #1C1814 iron.900 | #C85A2D ember.500 | #6C5D4E | `7482` | #C85A2D ember.500 |
| B Idle Dark | #0E1218 steel.900 (bg.canvas dark) | `livingroom-pi` | #9AA4B1 fg.muted.dark | #F6F1EC iron.50 | #C85A2D ember.500 | #9AA4B1 | `0391` | #C85A2D ember.500 |
| C Idle AMOLED | #000000 black | `nvidia-shield` | #9AA4B1 | #FFFFFF white | #E88057 ember.300 | #9AA4B1 | `9034` | #E88057 ember.300 |

AMOLED uses a pure black bg, a white wordmark and ember.300 for both the dot and the code.

Caption tags under the screens (Inter 13, iron.500), verbatim:
- `A · Idle (Light)`
- `B · Idle (Dark)`
- `C · Idle (AMOLED override, OLED TVs)`
- `D · Incoming · countdown is the Accept border (no 15 s label, no fingerprint)`
- `E · Live · pull-down handle reveals stop/mute/logs`
- `F · Reconnecting (5–10 s grace)`

Page header: `Receiver` (Inter 40, iron.900) and `Fullscreen · AMOLED-safe idle · breathing accent is the only motion` (Inter 15, iron.500).

## D · Incoming confirm (1200x720, Dark theme behind)

Layers from bottom to top:
1. The full Dark idle hero (B values; hostname `livingroom-pi`, code `0391`).
2. `dim`: rect @0,0 1200x720, fill #000000, **layer opacity 0.65**, r=24 (r is mock only). This dims the whole idle hero.
3. `confirm` card: board @400,240 **400x240**, frac 0.3333, 0.3333, size 0.3333 x 0.3333. It is **exactly centred** (centre 600,360). Fill #FFFFFF, r=16, no stroke, no shadow. The card uses light-theme colours even over the dark screen.

Card children, positions relative to the card:

| el | @x,y | WxH | style / copy |
|---|---|---|---|
| `hd` title | @24,20 | 230x22 | Inter 18 · #1C1814 — `Sergio's Mac wants to cast` (straight apostrophe) |
| `sh` sub | @24,48 | 170x16 | Inter 13 · #6C5D4E — `AirPlay 2 · H.264 + AAC-LC` |
| `code` | @24,86 | 152x34 | JetBrains Mono 28 · #C85A2D accent — `code 7482` |
| `acc.wrap` Accept button | @24,160 | 160x56 | board, fill #FFFFFF, stroke #C85A2D **3 px inner**, r=10 |
| ↳ `acc.fill` | @2,2 (in wrap) | 118x52 | fill #C85A2D, r=8. **This is the countdown.** Full width would be 156 (wrap 160 − 2·2); as drawn it is 75.6 % remaining. It shrinks from right to left. |
| ↳ `acc.lbl` | @48,20 (in wrap) | 51x18 | Inter 15 · #FFF white — `Accept` |
| ↳ `acc.timer` | @0,52 (in wrap) | 90x4 | fill #E88057 ember.300, r=0. A thin bar along the bottom edge, over the stroke (90/160 = 56 %). It is a second countdown indicator inside the button and is clipped by the wrap. |
| `rej` Reject (ghost) | @200,160 | 160x56 | rect, fill #FFFFFF, stroke #E8DED2 1 inner, r=10 |
| `rej.lbl` | @236,180 | 45x18 | Inter 15 · #1C1814 — `Reject` |
| `acc.cap` hint | @24,220 | 259x14 | Inter 11 · #6C5D4E — `auto-rejects while you decide — press Esc to skip` |

Gaps:
- Accept and Reject are 160 wide with a 16 gap. Button row: 24 + 160 + 16 + 160 = 360, leaving 40 on the right. The buttons are not full width.
- Hint 4 px below the buttons. Bottom padding 6.

The Accept label is not centred in its button (label centre x 73.5 vs button centre 80). The Reject label is at +36 (centre 58.5 vs 80). Centre both labels.

The per-caption tag says "countdown is the Accept border": the shrinking `acc.fill` together with the `acc.timer` bar shows time left, with no numeric "15 s" label.

## E · Live (1200x580)

| el | @x,y | WxH | frac | style |
|---|---|---|---|---|
| board bg | — | 1200x580 | — | #111111 (no token), r=24 |
| `grid` video area | @0,0 | 1200x580 | full | rect fill #000000, r=24. Covers the whole screen; the video goes here. |
| `frame` placeholder | @540,280 | 71x16 | 0.45, 0.4828 | JetBrains Mono 13 · #4F8F6B signal.ready — `[ video ]` (mock only) |
| `handle` pill | @480,0 | 240x36 | 0.4, 0 · w 0.2, h 0.0621 | board, fill #FFFFFF, r=999. **Flush with the top edge (y=0)**, horizontally centred (centre 600). No children. |
| `hdr` pill text | @560,10 | 141x15 | 0.4667, 0.0172 | Inter 12 · #1C1814 — `Living-room Chromecast` (a sibling drawn over the pill, not centred: centre 630.5 vs 600; centre it) |
| `handleHint` | @492,44 | 116x14 | 0.41, 0.0759 | Inter 11 · #9AA4B1 — `⬇ pull down to control` (8 below the pill, left-aligned near the pill's left edge +12) |

## F · Reconnecting (1200x580, Dark theme)

The idle hero is shifted up by 70 px. There is no dim layer.

| el | abs @x,y | frac (H=580) |
|---|---|---|
| name `livingroom-pi` | @32,32 | 0.0267, 0.0552 |
| brand | @500,180 | 0.4167, 0.3103 |
| dot | @588,266 | 0.49, 0.4586 |
| code.lbl | @520,318 | 0.4333, 0.5483 |
| code `0391` | @560,338 | 0.4667, 0.5828 |
| say | @400,426 | 0.3333, 0.7345 |

Colours are the same as B.

`rec` card: board @400,220 **400x140**, frac 0.3333, 0.3793. It is **exactly centred** (600,290). Fill #FFFFFF, r=16, no stroke or shadow. It covers the dot, the label and the top of the code: the export shows the brand peeking above the card and the code below it. Treat the hero as visible behind the card with no dimming.

| el | @x,y in card | WxH | style / copy |
|---|---|---|---|
| `r1` | @24,20 | 145x22 | Inter 18 · #1C1814 — `Peer silent · 0:04` (counter ticks up) |
| `r2` | @24,48 | 236x15 | Inter 12 · #6C5D4E — `Holding the session 10 s before dropping.` |
| `cancel` | @24,86 | 140x40 | rect, fill #FFFFFF, stroke #E8DED2 1 inner, r=8 (ghost) |
| `c.l` | @60,98 (= +36,+12 in button) | 58x16 | Inter 13 · #1C1814 — `Stop now` |

Bottom padding 14.

---

# B) Page 09 · Onboarding + permissions

Canvas #F6F1EC.
- Header: `Onboarding + permissions` (Inter 40, iron.900) @32,32
- Sub: `First-run hero · OS permission matrix · granted/needs/denied per OS` (Inter 15, iron.500) @32,88

## A · First-run hero

Card `hero` @32,176 (page), **1120x700**:
- fill #F6F1EC iron.50
- stroke #E8DED2 iron.100, 1 outer
- r=16
- Padding: left 48, top 48; the buttons end 24 above the bottom.
- Tag below the card: `A · First-run hero (one time only)` (Inter 13, iron.500) @32,900

| el | @x,y | WxH | style / copy |
|---|---|---|---|
| `tag` | @48,48 | 60x18 | Inter 15 · #6C5D4E — `ferricast` |
| `h1` | @48,96 | 859x48 | Inter 40 · #1C1814 — `Cast your screen to anything on this network.` |
| `sub` | @48,196 | 497x18 | Inter 15 · #6C5D4E — `AirPlay · Miracast · Chromecast — in one place. No cloud, no account.` |
| `hint` | @48,232 | 371x16 | Inter 13 · #6C5D4E — `Press the tray icon when you want it. The app lives up there.` |
| `capH.0` | @48,300 | 51x18 | Inter 15 · #1C1814 — `Sender` |
| `capP.0` | @168,300 | 501x16 | Inter 13 · #6C5D4E — `Pick anything on your LAN. Native portal first, fallback picker if the portal refuses.` |
| `capH.1` | @48,400 | 62x18 | Inter 15 · #1C1814 — `Receiver` |
| `capP.1` | @168,400 | 312x16 | Inter 13 · #6C5D4E — `Fullscreen target. Shows a 4-digit code for pairing.` |
| `capH.2` | @48,500 | 66x18 | Inter 15 · #1C1814 — `Headless` |
| `capP.2` | @168,500 | 263x16 | Inter 13 · #6C5D4E — `D-Bus (Linux) and CLI. The GUI is optional.` |
| `cta` primary | @48,620 | 240x56 | rect fill #C85A2D, r=12 (radius.md) |
| `cta.l` | @108,638 (+60,+18) | 145x18 | Inter 15 · #FFF — `Cast something now` |
| `cta2` secondary | @304,620 | 180x56 | rect fill #F6F1EC, stroke #E8DED2 1 inner, r=12 |
| `cta2.l` | @334,638 (+30,+18) | 117x18 | Inter 15 · #1C1814 — `Start as receiver` |

Definition rows:
- Term column at x 48, description column at x 168 (a 120 px term column).
- Rows have a **100 px pitch** (y 300/400/500). The term (h 18) and the description (h 16) are top-aligned.
- There are no dividers.

Buttons are 56 tall with a 16 gap. The labels are visually centred: the primary label is centred (60+145+35 ≈ 240), the secondary 30+117+33.

## B · Permission matrix

Header @32,980:
- `Permission matrix · per OS × per state` (Inter 24, #1C1814)
- Sub @32,1014: `Every card knows its own state. One CTA, one truth.` (Inter 13, #6C5D4E)

Column headers at y 1060 (Inter 11, #6C5D4E):
- `GRANTED` x 32
- `NEEDS ACTION` x 412
- `DENIED` x 792

Grid layout:
- Cards are **360x300**.
- Columns x = 32 / 412 / 792 (gap 20).
- Rows y = 1080 (macOS) / 1400 (Windows) / 1720 (Linux) (gap 20).
- Tag below: `B · Permission matrix · 3 OS × 3 states` @32,2040 (Inter 13, iron.500).

Right-side row captions at x **1180** (28 right of the last column), y = row top + 60:

| row | caption (Inter 15 · #1C1814) @y | sub (Inter 12 · #6C5D4E) @y+24 |
|---|---|---|
| macOS | `macOS · Screen Recording` @1140 | `Privacy toggle in System Settings` @1164 |
| Windows | `Windows · Firewall Private + Public` @1460 | `Admin needed on managed machines` @1484 |
| Linux | `Linux · Portal + wlroots direct` @1780 | `Install-time concern only, no runtime admin` @1804 |

### Card anatomy (identical in all 9)

Card: fill #FFFFFF, stroke #E8DED2 1 outer, r=16. Positions are relative to the card:

| el | @x,y | WxH | style |
|---|---|---|---|
| `state` badge pill | @24,24 | **140x28 fixed** | board, r=999, fill per state |
| ↳ `l` badge label | @14,6 in pill | auto | Inter 11, colour per state. **Left-aligned, not centred** |
| `os` caption | @24,64 | auto x14 | Inter 11 · #6C5D4E |
| `h` title | @24,86 | auto x22 | Inter 18 · #1C1814 |
| `p` sub | @24,118 | auto x15 | Inter 12 · #6C5D4E |
| `det` status box | @24,168 | 312x72 | board fill #E8DED2 iron.100 (bg.surface.alt), r=10 |
| ↳ `d` line 1 | @16,12 in box | auto x15 | Inter 12 · #1C1814 |
| ↳ `e` line 2 (optional) | @16,40 in box | auto x14 | Inter 11 · #6C5D4E |
| `cta` | @24,252 | 312x40 | rect r=8 |
| `cta.l` | @40,264 (+16,+12) | auto x16 | Inter 13. **Left-aligned in the button** |

Card padding is 24 at the sides. Note: the CTA ends at y 292, which leaves only **8 px** of bottom padding (as drawn).

Badge states:

| state | pill fill | label | label colour |
|---|---|---|---|
| granted | #4F8F6B signal.ready | `GRANTED` | #FFF |
| needs | #C89A2D signal.warn | `NEEDS` | #1C1814 iron.900 |
| denied | #B7311F signal.error | `DENIED` | #FFF |

CTA styles:
- **primary** (needs and denied): fill #C85A2D accent, no stroke, label #FFF
- **"Nothing to do" disabled** (granted): fill #F6F1EC iron.50, stroke #E8DED2 1 inner, label #6C5D4E iron.500

Copy per card (os / h / p / d / e / cta):

| card | os | h | p | d | e | cta |
|---|---|---|---|---|---|---|
| macOS granted | `macOS` | `Screen Recording` | `Capture what you see on screen.` | `Granted on 2026-11-22 10:04.` | — | `Nothing to do` |
| macOS needs | `macOS` | `Screen Recording` | same | `Not set yet. Open System Settings → Privacy.` | `Tap once, pick ferricast, confirm.` | `Open System Settings…` |
| macOS denied | `macOS` | `Screen Recording` | same | `Denied. The sender path cannot start.` | `Toggle the switch in Privacy → Screen Recording.` | `Open System Settings…` |
| Windows granted | `Windows` | `Firewall rules` | `Accept inbound on Private + Public.` | `Both profiles accept ferricast.` | — | `Nothing to do` |
| Windows needs | `Windows` | `Firewall rules` | same | `Private is open. Public still blocks AirPlay / Miracast.` | `Admin not needed if the rule exists.` | `Open firewall rules…` |
| Windows denied | `Windows` | `Firewall rules` | same | `Blocked by both profiles.` | `Receivers can't reach you. Needs admin on a managed box.` | `Open firewall rules…` |
| Linux granted | `Linux` | `Portal / direct` | `xdg-desktop-portal or wlr-screencopy.` | `Portal reachable. wlroots direct also ready.` | — | `Nothing to do` |
| Linux needs | `Linux` | `Portal / direct` | same | `Portal missing. Fallback picker will do the job.` | `Install xdg-desktop-portal-* for full fidelity.` | `Install portal…` |
| Linux denied | `Linux` | `Portal / direct` | same | `Portal + wlroots both refuse.` | `Run under Sway, Niri, Plasma 6 or GNOME 46+.` | `Read compat list…` |

The "…" in CTAs is a literal U+2026 in the copy, not truncation. The widest status-box line (`Receivers can't reach you…`, 312 wide at x 16) runs past the 312-wide box: 16 + 312 = 328 > 312. It is clipped by the box's clip, so expect a hard cut, not an ellipsis.

---

# C) Page 10 · States + edge cases (tray-sized cards)

Canvas #F6F1EC.
- Header: `States + edge cases` (Inter 40)
- Sub: `Zero · one · many · long names · non-Latin · codec fail · offline · reconnect` (Inter 15, iron.500)

Card positions (page):
- Row 1 at y 176: x = 32, 424, 816, 1208, 1600, 1992 (gap 32)
- Row 2 at y 644: x = 32, 424
- The reduced-motion board is at 816,644.

## Shared tray card shell (360x400)

- Outer board: fill #F6F1EC, r=16 (holder).
- `card`: @0,0 360x400, fill #FFFFFF, stroke #E8DED2 1 outer, r=16.
- `brand` @16,14: Inter 15 · #1C1814 — `ferricast`
- `sep` @16,50: 328x1 rect, fill #E8DED2
- `body` @16,60: 328x320 board, no fill, **clipContent = true**. Content clips at the body edges, with no ellipsis anywhere.
- Tag under each card @0,410: Inter 13 · #6C5D4E

Device row (`r.N`, used in B, C, E and H). Positions are relative to the row; rows are stacked at body y 0/56/112… (**56 pitch = 48 row + 8 gap**):
- Row: 328x48, fill #FFFFFF, r=8
- `g` glyph tile @8,10: 28x28, fill #E8DED2, r=6
- `g.l` @14,16: Inter 10 · #1C1814 — 2-letter protocol code (`CC`, `AP`, `MC`, `LV`). Left-positioned, not centred.
- `n` name @44,6: Inter 13 · #1C1814
- `m` meta @44,24: Inter 11 · #6C5D4E

Below, `@x,y` is relative to `body` (add 16,60 for card coordinates).

### A · zero devices (searching) — tag `A · zero devices (searching)`
- `e` box @0,0 328x200: fill #E8DED2, r=10
  - `l1` @16,20: Inter 15 · #1C1814 — `No devices nearby yet.`
  - `l2` @16,46: Inter 11 · #6C5D4E — `ferricast is listening on this network.`
  - `l3` @16,62: Inter 11 · #6C5D4E — `mDNS · Bonjour · SSDP`
  - `bar` track @16,108: 296x4, fill #E8DED2, r=2. **It is the same colour as the box, so the track is invisible as drawn.**
  - `barFill` @16,108: **80x4** (27 %), fill #C85A2D, r=2
  - `l4` @16,124: **JetBrains Mono 11 · #B0A090 iron.300 (fg.subtle)** — `5 s · still searching`

### B · 1 device — tag `B · 1 device`
- Row `r.0` @0,0:
  - g.l `CC`
  - n `Living-room Chromecast`
  - m `AirPlay 2 · 2 min ago`
- `hint` @0,60: Inter 11 · #6C5D4E — `Press enter or click to cast.` (12 below the row)

### C · worst-case names (truncation) — tag `C · worst-case names`

Five rows at y 0/56/112/168/224:

| g.l | n (name) | name width | m |
|---|---|---|---|
| `AP` | `Tía Rosa’s 🎬 Living Room — 4K OLED` (curly ’, emoji) | 236 | `AirPlay 2 · 3 s` |
| `MC` | `リビング・サムスン TV` (CJK) | 138 | `Miracast · WiFi Direct` |
| `CC` | `home-office-chromecast-v2-lab` | 200 | `Chromecast · now` |
| `AP` | `a` (1-char) | 8 | `AirPlay 2 · now` |
| `CC` | `Projector-ABCDE-FGHIJ-KLMNO-PQRST` — **name colour #6C5D4E (muted), not #1C1814** | 252 | `Chromecast · now` |

**Truncation evidence: none.** Every name is shown in full with no ellipsis. The longest name ends at x 44 + 252 = 296, inside the 328 row, so the designs never reach the truncation point.

Implement single-line names with an end ellipsis at the available width (row 328 − 44 − right pad). This is an implementation choice, not shown in the design. The name needs font fallback for emoji and CJK.

The design does not explain why the last row's name is muted (possibly a stale or unreachable device).

### D · negotiating codecs… — tag `D · negotiating codecs…`
- `neg` box @0,0 **328x180**: fill #FFFFFF, stroke #C85A2D **2 inner** (live border), r=12
  - `d` @16,12: Inter 15 · #1C1814 — `Living-room Chromecast`
  - `s` @16,32: Inter 12 · #C85A2D accent — `Negotiating codecs…`
  - `bar` @16,60: 296x4, fill #E8DED2, r=2. Visible here, on white.
  - `fill` @16,60: **140x4** (47 %), fill #C85A2D, r=2
  - `step` @16,78: **JetBrains Mono 11 · #6C5D4E** — `Video: H.264  ✓   Audio: trying AAC-LC…`. Copy it exactly: there are **2 spaces** before ✓ and **3 spaces** after it. The trailing "…" is part of the copy.
  - `c` Cancel @16,118: 100x36, fill #FFFFFF, stroke #E8DED2 1 inner, r=8
  - `c.l` @40,128 (+24,+10): Inter 13 · #1C1814 — `Cancel`

### E · codec failed (no encoder) — tag `E · codec failed`
- Row `r.0` @0,0:
  - **stroke #B7311F 2 inner**, r=8
  - g.l `CC`
  - n `Living-room Chromecast`
  - m **#B7311F** — `No encoder for H.264 · no backend installed`
- `err` box @0,64 328x120: fill #FFFFFF, stroke #B7311F **1 inner**, r=10, clip on
  - `h` @16,12: Inter 13 · #1C1814 — `Why?`
  - `p` @16,32: Inter 11 · #6C5D4E — `ferricast is built without x264/openh264 and VA-API refused.` (width 318 → overflows box by 6)
  - `p2` @16,50: Inter 11 · #6C5D4E — `Install libva + nvenc + openh264, or pick a device that takes HEVC.` (width 349 → overflows by 37)
  - **Visible truncation:** both lines are **hard-clipped** at the box's right edge with no ellipsis. The export shows "refused" cut off and "takes" with "HEVC." missing. In the build, wrap these lines (preferred) or clip them.
  - `fix` @16,76: 160x32, fill #F6F1EC, stroke #E8DED2 1 inner, r=8
  - `fix.l` @32,84 (+16,+8): Inter 12 · #1C1814 — `Open install guide`

### F · offline (no network interface) — tag `F · offline (no network)`
- `warn` box @0,0 328x100: fill #E8DED2, r=10, no stroke
  - `dot` @12,12: a **text glyph** `●`, Inter 13 · #C89A2D signal.warn (amber dot), 12x16
  - `l` @32,10: Inter 15 · #1C1814 — `No network interface`
  - `p` @32,34: Inter 11 · #6C5D4E — `wlan0 and eth0 are both down.`
  - `p2` @32,50: Inter 11 · #6C5D4E — `Discovery paused.`
- `note` @0,120: Inter 11 · #6C5D4E — `The tray icon turns neutral (not ember) while offline.`

### G · receiver offline — tag `G · receiver offline`
- `warn` box @0,0 328x120: fill #FFFFFF, **stroke #C89A2D 2 inner** (amber), r=10
  - `h` @16,12: Inter 15 · #1C1814 — `home-office receiver · offline`
  - `p` @16,36: Inter 11 · #6C5D4E — `Advertisement paused because wlan0 lost DHCP.`
  - `p2` @16,52: Inter 11 · #6C5D4E — `Will come back automatically.`

### H · DRM refused (FairPlay) — tag `H · DRM refused`
- Row `r.0` @0,0:
  - stroke #B7311F 2 inner, r=8
  - g.l `LV`
  - n `Living-room Chromecast`
  - m **#B7311F** — `FairPlay content refused · session ended`
- `p` @0,60: Inter 11 · #6C5D4E — `Peek-end rule: show this as a line, not a popup.` (design note; the red meta line *is* the UI)

### I · Reduced motion (idle hero) — tag `I · Reduced motion (idle hero)` @816,1340

Board `reducedMotion`: **1200x680**, fill #F6F1EC, stroke #E8DED2 1 outer, r=16 (Light theme). **There is no dot**: the breathing badge is removed entirely, and the stack is tighter.

| el | abs @x,y | WxH | frac (W1200,H680) | style |
|---|---|---|---|---|
| `name` | @32,32 | 88x18 | 0.0267, 0.0471 | Inter 15 · #6C5D4E — `home-office` |
| `brand` | @480,260 | 158x48 | 0.4, 0.3824 | Inter 40 · #1C1814 — `ferricast` |
| `code.l` | @532,316 | 29x15 | 0.4433, 0.4647 | Inter 12 · #6C5D4E — `code` |
| `code` | @540,336 | 135x68 | 0.45, 0.4941 | JetBrains Mono 56 · #C85A2D — `7482` |
| `say` | @400,460 | 352x16 | 0.3333, 0.6765 | Inter 13 · #6C5D4E — the same hint copy |
| `rm` note | @32,620 | 402x14 | 0.0267, 0.9118 | Inter 11 · #6C5D4E — `prefers-reduced-motion = reduce → breathing badge removed, static accent.` (design annotation, not UI) |

Gaps:
- brand bottom 308 → label 316: 8
- label bottom 331 → code 336: 5
- code bottom 404 → hint 460: 56

The same centring caveat applies: the brand centre is 559 and the code centre 607.5 on a 1200 width. Centre the column.
