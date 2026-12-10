# Ferricast design spec: 01 Foundations + 02 Components

Taken from the Penpot file "Ferricast", pages "01 · Foundations" (`e7ca6b81-c0d3-8029-8008-fdd443cb68ba`) and
"02 · Components" (`39e8bd03-b702-80f0-8008-fdd906d38c0b`). Every number below was read from the file with the plugin API.
Coordinates are `[x,y w×h]`, measured from the top-left of the parent component box. Colors are hex plus the matching
primitive token, e.g. `#C85A2D (ember.500)`.

## 0. Global facts and caveats (read first)

- **Text style in the file.** Every text node is `fontWeight 400` (variant `regular`), `lineHeight 1.2` (a multiplier, not px),
  `letterSpacing 0`, `textTransform none`, `align left`, `growType auto-width`. No node has mixed styles.
  The Typography board says "Inter 400 / 600 / 700 · JetBrains Mono 400 / 600", and the tokens define weights 400, 500 and 700,
  but no shape actually uses 500, 600 or 700. Treat the file as **all regular weight**. Where hierarchy needs a heavier weight
  (titles, button labels), that is a design decision the file does not settle.
- **Line heights.** The line-height tokens (`font.line.*`) are not bound to any text node. Rendered box heights match
  `size × 1.2`, rounded: 11→14, 12→15, 13→16, 15→18, 18→22, 24→29, 28→34, 40→48, 56→68.
  When building a component, use 1.2 so it matches the file pixel for pixel. Use the token line heights only for flowing text.
- **Layout.** No board on either page uses flex or grid layout. Everything is absolutely positioned, so the offsets below are the layout.
- **Tokens are not bound.** No shape has tokens applied (`shape.tokens` is empty everywhere). Token names in this spec are matches by hex value.
- **Libraries.** The local library has **0 colors, 0 typographies and 0 components**. All the design data lives in token sets.
- **Themes.** The token themes `mode/Light`, `mode/Dark`, `mode/HC Light` and `mode/HC Dark` exist, but each has **no sets attached**
  (`activeSets = []`). The active sets are `primitive` and `semantic.light`. There is no AMOLED theme, only the set `receiver.amoled`.
  The mapping of themes to sets below is inferred from the set names.
- **Penpot `resolvedValue` bug.** For inactive sets, Penpot resolves the shadowed names against `semantic.light`
  (for example, it reports dark `bg.canvas` as `#F6F1EC`). The resolved values below were computed by hand from the references.
- **Literal `#FFF`.** Some text fills are stored as the 3-digit `#FFF`, not `#FFFFFF`: live glyph label, Stop label,
  overlay Accept label and countdown labels. They are the same color (white = `fg.onAccent` in Light).

## 1. Tokens

### 1.1 Primitive set (`primitive`, 72 tokens)

| token | value | | token | value |
|---|---|---|---|---|
| color.iron.50 | #F6F1EC | | color.steel.50 | #F2F5F8 |
| color.iron.100 | #E8DED2 | | color.steel.400 | #9AA4B1 |
| color.iron.300 | #B0A090 | | color.steel.500 | #5F6B78 |
| color.iron.500 | #6C5D4E | | color.steel.600 | #262C35 |
| color.iron.700 | #3A3128 | | color.steel.700 | #1D232C |
| color.iron.900 | #1C1814 | | color.steel.800 | #161B22 |
| color.ember.300 | #E88057 | | color.steel.900 | #0E1218 |
| color.ember.500 | #C85A2D | | color.signal.cast | #C85A2D |
| color.ember.700 | #8A3B1A | | color.signal.ready | #4F8F6B |
| color.base.white | #FFFFFF | | color.signal.warn | #C89A2D |
| color.base.black | #000000 | | color.signal.error | #B7311F |
| color.hc.pureWhite | #FFFFFF | | color.hc.paperOff | #F9F6F1 |
| color.hc.pureBlack | #000000 | | color.hc.inkOff | #050505 |

- **Spacing** (`space.N` = N px): 4, 8, 12, 16, 20, 24, 32, 48, 64, 96
- **Sizing** (`sizing.N` = N px): 32, 40, 48, 56, 64, 80, 320, 360, 480, 720
- **Radius**: `radius.xs` 4 · `radius.sm` 8 · `radius.md` 12 · `radius.lg` 16 · `radius.pill` 9999
- **Font families**: `font.family.sans` = Inter · `font.family.mono` = JetBrains Mono
- **Font weights**: `font.weight.regular` 400 · `.medium` 500 · `.bold` 700
- **Font sizes**: caption 11 · mono 12 · body 13 · bodyLg 15 · h2 18 · h1 24 · display 40
- **Line heights** (`font.line.*`, dimension): caption 16 · mono 18 · body 20 · bodyLg 22 · h2 24 · h1 32 · display 48
- **Opacity**: `alpha.focus` 0.6 · `alpha.muted` 0.7

### 1.2 Semantic sets (17 tokens each; references resolved)

| semantic | light | dark | hcLight | hcDark |
|---|---|---|---|---|
| bg.canvas | iron.50 #F6F1EC | steel.900 #0E1218 | hc.pureWhite #FFFFFF | hc.pureBlack #000000 |
| bg.surface | base.white #FFFFFF | steel.800 #161B22 | hc.pureWhite #FFFFFF | hc.inkOff #050505 |
| bg.surfaceAlt | iron.100 #E8DED2 | steel.700 #1D232C | hc.paperOff #F9F6F1 | steel.800 #161B22 |
| fg.default | iron.900 #1C1814 | iron.50 #F6F1EC | hc.pureBlack #000000 | hc.pureWhite #FFFFFF |
| fg.muted | iron.500 #6C5D4E | steel.400 #9AA4B1 | iron.900 #1C1814 | steel.50 #F2F5F8 |
| fg.subtle | iron.300 #B0A090 | steel.500 #5F6B78 | iron.700 #3A3128 | steel.400 #9AA4B1 |
| fg.onAccent | base.white #FFFFFF | iron.900 #1C1814 | hc.pureWhite #FFFFFF | hc.pureBlack #000000 |
| accent | ember.500 #C85A2D | ember.500 #C85A2D | ember.700 #8A3B1A | ember.300 #E88057 |
| accentHover | ember.300 #E88057 | ember.300 #E88057 | ember.500 #C85A2D | ember.500 #C85A2D |
| accentPressed | ember.700 #8A3B1A | ember.700 #8A3B1A | iron.900 #1C1814 | hc.pureWhite #FFFFFF |
| border | iron.100 #E8DED2 | steel.600 #262C35 | hc.pureBlack #000000 | hc.pureWhite #FFFFFF |
| borderStrong | iron.300 #B0A090 | steel.500 #5F6B78 | hc.pureBlack #000000 | hc.pureWhite #FFFFFF |
| focusRing | ember.500 #C85A2D | ember.300 #E88057 | ember.700 #8A3B1A | ember.300 #E88057 |
| signal.cast | #C85A2D | #C85A2D | ember.700 #8A3B1A | ember.300 #E88057 |
| signal.ready | #4F8F6B | #4F8F6B | iron.900 #1C1814 | hc.pureWhite #FFFFFF |
| signal.warn | #C89A2D | #C89A2D | #C89A2D | #C89A2D |
| signal.error | #B7311F | #B7311F | #B7311F | #B7311F |

`receiver.amoled` (4 tokens): `receiver.canvas` = hc.pureBlack #000000 · `receiver.surface` = hc.inkOff #050505 ·
`receiver.accent` = ember.300 #E88057 · `receiver.fgDefault` = hc.pureWhite #FFFFFF.

### 1.3 Theme parity previews (what the "Themes · parity previews" board actually paints)

Board `themePreviews` is `[32,1412 1376×540]`, fill #FFFFFF, r12. Title: "Themes · parity previews". Subtitle: "Light · Dark · HC · AMOLED receiver".
It contains **only 4 previews. There is no AMOLED preview** (use `receiver.amoled` tokens for that one).
Each preview is a board `316×420` with r12, at x = 24 / 360 / 696 / 1032 and y = 80.
All previews share the same inner geometry:

| element | geometry | radius | text |
|---|---|---|---|
| mode label | [16,16] | – | Inter 15 |
| card | [16,44 284×220] | 12 | – |
| dev (name) | [32,64] | – | Inter 15 "Living-room Chromecast" |
| meta | [32,88] | – | Inter 12 "Nearby · 1080p60 · AAC-LC" |
| chip | [32,116 84×28] | 14 | label at [56,122] Inter 11 "CAST" |
| btn.prim | [32,180 136×44] | 8 | label at [68,194] Inter 13 "Cast now" |
| btn.ghost | [180,180 120×44] | 8 | label at [210,194] Inter 13 "Pick…" |
| code | [32,244] | – | JetBrains Mono **11** "codec=h264 · br=6.2 Mb/s" |

Note: `btn.prim` (y 180..224) and `code` (y 244) extend past the bottom of the card (44+220 = 264). Code sits inside the card;
both buttons straddle it. The previews are swatches, not real layouts.

| role | Light | Dark | HC Light | HC Dark |
|---|---|---|---|---|
| canvas (preview bg) | #F6F1EC iron.50 | #0E1218 steel.900 | #FFFFFF pureWhite | #000000 pureBlack |
| surface (card fill) | #FFFFFF | #161B22 steel.800 | #FFFFFF | #050505 hc.inkOff |
| card border | none | none | #000000 **2 px inner** | #FFFFFF **2 px inner** |
| text default (mode, dev) | #1C1814 iron.900 | #F6F1EC iron.50 | #000000 | #FFFFFF |
| muted (meta) | #6C5D4E iron.500 | #9AA4B1 steel.400 | #1C1814 iron.900 | #F2F5F8 steel.50 |
| chip bg / fg | #C85A2D / #FFFFFF | #C85A2D / #1C1814 | #8A3B1A ember.700 / #FFFFFF | #E88057 ember.300 / #000000 |
| primary btn bg / fg | #C85A2D / #FFFFFF | #C85A2D / #1C1814 | #8A3B1A / #FFFFFF | #E88057 / #000000 |
| ghost btn fill | #F6F1EC (= canvas) | #0E1218 (= canvas) | #FFFFFF | #000000 |
| ghost btn border | #1C1814 1 px inner | #F6F1EC 1 px inner | #000000 1 px inner | #FFFFFF 1 px inner |
| ghost btn fg | #1C1814 | #F6F1EC | #000000 | #FFFFFF |
| mono text (code) | #6C5D4E | #9AA4B1 | #1C1814 | #F2F5F8 |

These map 1:1 onto the semantic sets: canvas = bg.canvas, card = bg.surface, text = fg.default, meta/code = fg.muted,
chip/primary = accent + fg.onAccent, ghost border = fg.default. The HC cards use `border` at 2 px; the HC ghost borders stay at 1 px.
Note that the Light/Dark preview card has no border, while the component page uses `border` (iron.100) 1 px for cards and rows.

## 2. Typography

The Typography board `[32,648 848×520]` shows the scale below. Sample text sits at x=200 and the key label at x=24
(Inter 11, #6C5D4E).

| style | family | size | file line-height | token line | weight (file) | ls | sample (verbatim) |
|---|---|---|---|---|---|---|---|
| display | Inter | 40 | 1.2 (48) | 48 | 400 | 0 | "ferricast" |
| h1 | Inter | 24 | 1.2 (29) | 32 | 400 | 0 | "Cast your screen" |
| h2 | Inter | 18 | 1.2 (22) | 24 | 400 | 0 | "Devices nearby" |
| body.lg | Inter | 15 | 1.2 (18) | 22 | 400 | 0 | "Living-room Chromecast · AirPlay 2" |
| body | Inter | 13 | 1.2 (16) | 20 | 400 | 0 | "Pick a device, or press ⌘1 for the default." |
| caption | Inter | 11 | 1.2 (14) | 16 | 400 | 0 | "3 min ago · 1080p60 · AAC-LC" |
| mono | JetBrains Mono | 12 | 1.2 (15) | 18 | 400 | 0 | "codec=h264 br=6.2Mb/s dst=10.0.0.44:7236" |

Other sizes used on the pages (all weight 400, line-height 1.2, ls 0):

- Inter 56: Foundations wordmark "ferricast" (#1C1814)
- Inter 12 ("label"/meta): palette labels, row meta, toast action, legends. Not in the token scale.
- JetBrains Mono 11: theme-preview code, countdown legends, menu shortcuts
- JetBrains Mono 28: overlay pairing code "code 7482"
- JetBrains Mono 12: live meta and overlay timer

Section boards on both pages repeat one pattern: title Inter 18 #1C1814 at [24,20], then subtitle Inter 13 #6C5D4E at [24,44].

## 3. Spacing, radii, motion

- Spacing scale ("Spacing · 4/8 grid", "space.{4,8,12,16,20,24,32,48,64,96}"): bars are ember.500 at width N × height 20, r4.
- Radii: the swatches are 72×72 iron.900 squares at xs 4 / sm 8 / md 12 / lg 16. The token `radius.pill` = 9999 is not shown.
  Radii the components actually use: 6 (menu item, thumbnail), 8, 10 (toast, menu, source-row, countdown), 12, 14 (preview chip),
  16 (overlay scene/card). **6, 10 and 14 have no token.**
- Motion board (verbatim; no motion tokens exist in the token sets):

| key | timing | used for |
|---|---|---|
| motion.state | "120 ms · linear" | "rows, buttons" |
| motion.enter | "180 ms · cubic-bezier(.2,.9,.2,1)" | "popups, overlays appear" |
| motion.exit | "140 ms · cubic-bezier(.4,0,.6,1)" | "overlays disappear" |
| motion.breathing | "1600 ms · ease-in-out loop" | "LIVE badge only" |

Motion subtitle: "Snap in, snap out · reduced-motion kills everything except critical state".

### Foundations page chrome

- Page board 1440×2000, #F6F1EC.
- wordmark "ferricast" Inter 56 #1C1814 at [32,32]
- subtitle "Design source · Foundations" Inter 15 #6C5D4E at [32,104]
- ver "v1.0 · 2026-11-23" Inter 11 #B0A090 at [32,128]
- Section cards: fill #FFFFFF, r12, no stroke. palette [32,176 1376×440] · typography [32,648 848×520] · spacingRadii [912,648 496×520] · motion [32,1200 1376×180] · themePreviews [32,1412 1376×540]
- Palette subtitle: "Primitives · iron (warm neutral) · ember (brand) · steel (cool dark) · signal (state)"
- Palette swatches: 156×112, r8, stroke #E8DED2 1 px outer, 12 px gutter, rows at y 96 / 268 / 440. Label Inter 12 #1C1814 at +118; hex Inter 11 #6C5D4E at +134.

## 4. Components (page 02)

Page board: 1440×2200, fill #F6F1EC (iron.50). Title "Components" Inter 40 #1C1814 at [32,32].
Subtitle "Primitives for sender tray, window, overlays and receiver." Inter 15 #6C5D4E at [32,88].
Every section board has fill #FFFFFF, r12 and no stroke.

### 4.1 device-row (section `[32,160 1376×300]`)

Subtitle: "List entry · 56 px tall · click = cast · ⋯ menu for actions". **Ambiguity:** the subtitle says 56 px, but every row in the file is **416×64**.

Shared geometry (relative to the row):

| element | geometry | style |
|---|---|---|
| row | 416×64, r8 | see states |
| glyph tile | [12,12 40×40] r8 | see states |
| glyph label | [22,22] | Inter 11, left-aligned (not centered) |
| name | [64,12] | Inter 15 #1C1814 "Living-room Chromecast" |
| meta | [64,34] | Inter 12 (see states) |
| dots | [384,24 15×18] | Inter 15 #6C5D4E, glyph "⋯" (U+22EF) |

| state | row fill | row stroke | glyph fill | glyph label | meta |
|---|---|---|---|---|---|
| idle | #FFFFFF | #E8DED2 iron.100 1 px inner | #E8DED2 | "AP" #1C1814 | "Nearby · AirPlay 2 · 2 min ago" Inter 12 #6C5D4E |
| hover | #E8DED2 iron.100 | #E8DED2 1 px inner | #E8DED2 (same as the row, so the tile disappears; only "AP" shows) | "AP" #1C1814 | same as idle |
| live | #FFFFFF | #C85A2D ember.500 **2 px inner** | #C85A2D | "LIVE" #FFF (24 wide) | "Casting · 02:14 · 1080p60" **JetBrains Mono 12** #C85A2D |

The live state adds a **Stop** button: rect [324,16 56×32] r8, fill #C85A2D. Label "Stop" Inter 13 #FFF at [336,22].
The button ends at x=380, 4 px before the dots.
State legends (Inter 12 #6C5D4E, at y=232 in the section): "state = idle", "state = hover", "state = live".
Rows sit in the section at x = 24 / 464 / 904, y = 88. The intended breathing animation applies to the LIVE badge (motion.breathing).

### 4.2 Buttons and chips (section `[32,492 672×360]`)

Subtitle: "40 px min · Fitts · one primary per surface".

All buttons are 160×40, r8. Labels are Inter 13, **left-aligned at +24,+12** (not centered), 16 px tall.

| variant | pos | fill | stroke | label | label color |
|---|---|---|---|---|---|
| primary | [24,88] | #C85A2D ember.500 (accent) | – | "Cast now" | #FFFFFF |
| ghost | [200,88] | #FFFFFF | #E8DED2 iron.100 1 px inner | "Pick source…" (U+2026) | #1C1814 |
| danger | [376,88] | #B7311F signal.error | – | "Stop casting" | #FFFFFF |
| disabled | [552,88] | #E8DED2 iron.100 | – | "No encoder" | #B0A090 iron.300 |

- Legends below the buttons at y=140, Inter 12 #6C5D4E: "primary", "ghost", "danger", "disabled".
- The disabled button extends past the section edge (552+160 = 712 > 672); it is clipped in the export.
- No hover or pressed button states are drawn. Use `accentHover` / `accentPressed` from the tokens.

**Chips.** Header "Chips · badge · codec · protocol" Inter 13 #1C1814 at [24,196].
Chips are height 24 and r12 (a pill). The label is Inter 11 at +10,+4.

| chip | pos | rect w | fill | label | label color | label w |
|---|---|---|---|---|---|---|
| CAST | [24,236] | 38 | #C85A2D ember.500 | "CAST" | #FFFFFF | 30 |
| codec | [120,236] | 45 | #E8DED2 iron.100 | "H.264" | #1C1814 | 32 |
| codec | [200,236] | 52 | #E8DED2 | "AAC-LC" | #1C1814 | 42 |
| protocol | [288,236] | 59 | #E8DED2 | "AirPlay" | #1C1814 | 37 |
| Fallback | [384,236] | 66 | #C89A2D signal.warn | "Fallback" | #FFFFFF | 44 |
| Offline | [488,236] | 59 | #B7311F signal.error | "Offline" | #FFFFFF | 35 |

**Ambiguity:** the chip widths are inconsistent with the labels. In the export, CAST and AAC-LC labels overflow or clip the rect.
The intent is clearly left and right padding of 10 and height 24, so width = label width + 20.
The theme-preview chip is different: 84×28, r14, label at +24,+6.

### 4.3 popup-container (section `[720,492 688×360]`)

Subtitle: "Tray anchor · 320–360 wide · OS shadow · 12 px radius".
The pop is `[24,80 360×240]`, fill #FFFFFF, stroke #E8DED2 1 px **outer**, r12. **No shadow is defined in the file** ("OS shadow" means the shadow is left to the OS).

| element | geometry | style | text |
|---|---|---|---|
| ph | [16,16] | Inter 15 #1C1814 | "ferricast" |
| pm | [16,36] | Inter 11 #6C5D4E | "Nearby devices · 3" |
| divider | [16,64 328×1] | fill #E8DED2 | – |
| ph2 | [16,80] | Inter 12 #B0A090 | "[ content ]" |
| footer | [16,208] | Inter 11 #6C5D4E | "⚙ Settings · ↗ Open window" (⚙ U+2699, ↗ U+2197) |

Outside the pop, "anchor →" Inter 12 #6C5D4E sits at [420,120] in the section.

### 4.4 toast (section `[32,884 1376×180]`)

Subtitle: "Non-blocking · auto-dismiss 4 s · reads: event + optional [Why?]".
Each toast is 440×68, fill #1C1814 iron.900, r10, no stroke. The accent stripe is a rect at [0,0 4×68] with no radius of its own.
It is clipped only visually by the board corner (the board is not set to clip; render with the toast clipping to r10).
Message: Inter 13 #FFFFFF at [20,14]. Action: Inter 12 #E88057 ember.300 at [20,36].

| variant | pos in section | stripe | msg | action |
|---|---|---|---|---|
| info | [24,84] | #C85A2D ember.500 | "Codec fallback: AAC-LC instead of AC3." | "Why?" |
| warn | [480,84] | #C89A2D signal.warn | "Portal cancelled. Using ferricast picker." | "Retry portal" |
| error | [936,84] | #B7311F signal.error | "Peer disconnected · 0:04 to reconnect" | "Cancel" |

The toast is dark in the light theme (inverted surface). No dark-theme variant is drawn.

### 4.5 source-row (section `[32,1096 1376×260]`)

Subtitle: "Picker entry · thumbnail 160×90 · click = select".
Each row is 416×120, r10, fill #FFFFFF. Rows sit at x 24 / 464 / 904, y 80.

| element | geometry | style |
|---|---|---|
| thumb | [12,12 160×90] r6 | fill #0E1218 steel.900 |
| kind | [192,16] | Inter 11 #6C5D4E, uppercase literal text ("MONITOR" / "WINDOW"; not textTransform) |
| name | [192,36] | Inter 15 #1C1814 |
| meta | [192,60] | Inter 12 #6C5D4E |

| state | stroke | kind | name | meta |
|---|---|---|---|---|
| selected (Monitor 1) | #C85A2D ember.500 **2 px inner** | "MONITOR" | "Monitor 1" | "3840×2160 · 60 Hz" |
| idle (Monitor 2) | #E8DED2 iron.100 1 px inner | "MONITOR" | "Monitor 2" | "3840×2160 · 60 Hz" |
| idle (Firefox) | #E8DED2 1 px inner | "WINDOW" | "Firefox" | "3840×2160 · 60 Hz" (copied as-is in the file) |

The "×" character is U+00D7.

### 4.6 overlay.card (section `[32,1388 1376×420]`)

Subtitle: "Centered confirm · 15 s auto-reject with visible countdown".

- scene: [24,76 1328×320], fill #0E1218 steel.900, r16
- dim: [0,0 1328×320], fill #000000, **layer opacity 0.6** (= alpha.focus), r16
- card: [420,60 488×200], centered horizontally in the scene ((1328−488)/2 = 420; (320−200)/2 = 60). Fill #FFFFFF, r16, **no stroke, no shadow**.

| element (in card) | geometry | style | text |
|---|---|---|---|
| hdr | [24,20] | Inter 18 #1C1814 | "Sergio's Mac wants to cast" (ASCII apostrophe) |
| sub | [24,48] | Inter 13 #6C5D4E | "AirPlay 2 · H.264 + AAC-LC" |
| code | [24,84 152×34] | JetBrains Mono 28 #C85A2D | "code 7482" |
| accept | [24,144 160×40] r8 | fill #C85A2D; label Inter 13 #FFF at [60,156] | "Accept" |
| reject | [196,144 160×40] r8 | fill #FFFFFF, stroke #E8DED2 1 px inner; label Inter 13 #1C1814 at [236,156] | "Reject" |
| timer | [368,156] | JetBrains Mono 12 #6C5D4E | "15 s" |

Gaps: 12 px between the two buttons, 12 px from reject to the timer. Here the button labels are roughly centered
(accept 60−24 = 36 px inset), unlike section 4.2.

### 4.7 button.countdown (section `[32,1836 672×320]`)

Subtitle: "Accept with built-in auto-reject timer · fills the Accept border while running".
Each box is 192×56, fill #FFFFFF, stroke #C85A2D ember.500 **3 px inner**, r10.

| child | geometry | style |
|---|---|---|
| fill | [2,2 W×52] r8 (all four corners) | #C85A2D |
| lbl | [72,20 51×18] | Inter 15 #FFF "Accept" |
| strip | [0,52 S×4] | #E88057 ember.300, no radius |

| state | pos | fill W | strip S | legend (JetBrains Mono 11 #6C5D4E, y 164) |
|---|---|---|---|---|
| full | [24,88] | 188 | 192 | "100% · t=0" |
| running | [232,88] | 112.8 (= 0.6×188) | 115.2 (= 0.6×192) | "60% · t=6 s" |
| ending | [440,88] | 18.8 (= 0.1×188) | 19.2 (= 0.1×192) | "10% · t=13.5 s" |

The progress drains from the right; the fill stays left-anchored.
The label stays white at a fixed x, so it is partly or fully invisible once it lies over the white area (see the export).
Treat that as a file defect. The intended behavior is probably to switch the label color to accent over the unfilled part,
or to clip it. The strip lies under the 3 px inner stroke at the bottom, so it is mostly hidden.
Notes (verbatim):

- "Border is the only chrome. No numeric countdown. User reads progress by width." (Inter 13 #6C5D4E, [24,200])
- "prefers-reduced-motion = reduce → shrink in 3 steps (0/50/100%), no interpolation." (Inter 12 #B0A090, [24,228])
- "A11y: role=button · aria-live=polite announces time remaining every 5 s." (Inter 12 #B0A090, [24,260])

Countdown math: 15 s total (from the overlay); 6 s gives 60% and 13.5 s gives 10%, i.e. remaining = 1 − t/15.

### 4.8 menu.context (section `[720,1836 672×320]`)

Title: "menu.context (device ⋯ or right-click)". Subtitle: "Appears from the ⋯ dot or right-click on a device row".
The menu is `[24,80 240×200]`, fill #FFFFFF, stroke #E8DED2 1 px **outer**, r10, no shadow.

- Items are boards, **240×32 (full menu width, no inset), r6**. They sit at y = 8, 44, 80, 116, 152: a 36 px stride (4 px gap), 8 px top padding and 16 px bottom (184→200).
- Label: Inter 13 #1C1814 at [12,8].
- Shortcut column: JetBrains Mono 11 #6C5D4E at [210,8], left-aligned and **not right-aligned** (⌫ is 9 wide, so it ends at 219 while ⌘R ends at 228).
- Checkmark: "✓" (U+2713) Inter 13 #C85A2D at [180,8], in its own column left of the shortcut column.
- Hover/highlight row: fill #E8DED2 iron.100. The other rows are filled #FFFFFF.

| # | label | trailing | row fill |
|---|---|---|---|
| 0 | "Rename…" (U+2026) | kbd "⌘R" | #FFFFFF |
| 1 | "Pin on top" | chk "✓" | **#E8DED2 (hover)** |
| 2 | "Audio-only by default" | – | #FFFFFF |
| 3 | "Set as default" | kbd "⌘D" | #FFFFFF |
| 4 | "Forget" | kbd "⌫" (U+232B) | #FFFFFF |

No separators, no danger coloring on "Forget", no disabled rows.
Side notes:

- [280,92] Inter 13 #1C1814: "Trigger surfaces:"
- [280,116/136/156] Inter 12 #6C5D4E:
  - "· ⋯ on device-row (tray popup + window)"
  - "· right-click on row (window only)"
  - "· Enter + opens inline, Esc closes"
- [280,188] Inter 12 #B0A090: "A11y: role=menu · roving tabindex · arrow keys navigate"

## 5. Verbatim copy index (page 02, in order)

"Components" · "Primitives for sender tray, window, overlays and receiver." · "device-row" · "List entry · 56 px tall · click = cast · ⋯ menu for actions" · "AP" · "LIVE" · "Living-room Chromecast" · "Nearby · AirPlay 2 · 2 min ago" · "Casting · 02:14 · 1080p60" · "⋯" · "Stop" · "state = idle" · "state = hover" · "state = live" · "Buttons" · "40 px min · Fitts · one primary per surface" · "Cast now" · "Pick source…" · "Stop casting" · "No encoder" · "primary" · "ghost" · "danger" · "disabled" · "Chips · badge · codec · protocol" · "CAST" · "H.264" · "AAC-LC" · "AirPlay" · "Fallback" · "Offline" · "popup-container" · "Tray anchor · 320–360 wide · OS shadow · 12 px radius" · "ferricast" · "Nearby devices · 3" · "[ content ]" · "⚙ Settings · ↗ Open window" · "anchor →" · "toast" · "Non-blocking · auto-dismiss 4 s · reads: event + optional [Why?]" · "Codec fallback: AAC-LC instead of AC3." · "Why?" · "Portal cancelled. Using ferricast picker." · "Retry portal" · "Peer disconnected · 0:04 to reconnect" · "Cancel" · "source-row" · "Picker entry · thumbnail 160×90 · click = select" · "MONITOR" · "WINDOW" · "Monitor 1" · "Monitor 2" · "Firefox" · "3840×2160 · 60 Hz" · "overlay.card" · "Centered confirm · 15 s auto-reject with visible countdown" · "Sergio's Mac wants to cast" · "AirPlay 2 · H.264 + AAC-LC" · "code 7482" · "Accept" · "Reject" · "15 s" · "button.countdown" · "Accept with built-in auto-reject timer · fills the Accept border while running" · "100% · t=0" · "60% · t=6 s" · "10% · t=13.5 s" · "menu.context (device ⋯ or right-click)" · "Appears from the ⋯ dot or right-click on a device row" · "Rename…" · "⌘R" · "Pin on top" · "✓" · "Audio-only by default" · "Set as default" · "⌘D" · "Forget" · "⌫" · "Trigger surfaces:" · "· ⋯ on device-row (tray popup + window)" · "· right-click on row (window only)" · "· Enter + opens inline, Esc closes" · "A11y: role=menu · roving tabindex · arrow keys navigate"

Page 01 copy is quoted inline in sections 1.3, 2 and 3.
