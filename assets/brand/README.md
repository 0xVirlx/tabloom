# Brand — Tabloom

## The mark

Four rectangles, no curves, no knockouts:

| Primitive | What it is |
|---|---|
| tab rail | the bar tabs hang from |
| warp | the stem the rail carries |
| weft | one cobalt band crossing the warp, in front of it |
| signal | an amber block at the warp's end: the live tab |

`tab` + `loom`, read literally. The content box is square (384×384 on a 512 grid) and every
coordinate is a multiple of 8 units, so the mark lands on whole pixels at 16, 32, 64, 128 and 512.
Nothing is cut out of the background: the mark sits on ink, on paper and on a browser toolbar
without a plate behind it.

## Palette

Ink ground:

| Token | Value | Use |
|---|---|---|
| `ink` | `#0F0F12` | page and banner ground |
| `panel` | `#17171A` | panels, cards |
| `line` | `#2E2E34` | 1 px hairlines |
| `text` | `#EDEDEF` | text, the rail and warp |
| `muted` | `#9A9AA4` | labels, secondary copy (6.8:1 on ink) |
| `dim` | `#7F7F8A` | tertiary marks (4.8:1 on ink) |
| `cobalt` | `#5B86FF` | the weft, active state, links |
| `amber` | `#D99B38` | the signal, and nothing else |

Warm paper ground: `#F2EFE7` background, `#12120E` ink, `#D6D0BE` hairlines, `#5C574B` muted,
`#2C55C8` cobalt.

Cobalt is structural: the weft, the active tab, a link. Amber is a signal: the end of the warp, one
notice dot in the banner footer. They never swap roles and never appear as a gradient.

## Type

Monospace throughout: **JetBrains Mono**, falling back to `DejaVu Sans Mono`, then `monospace`.
Uppercase labels at 10–13 px with `.12em`–`.18em` tracking; the wordmark is lowercase at 64–70 px
with tracking `8`. No serif in the mark, no italic, no faux-bold.

## Three drawings, not three scales

| File | Use |
|---|---|
| `tabloom-mark-micro.svg` | **16 px**: 3 px rail, 4 px weft, 2 px signal. Everything lands on a pixel |
| `tabloom-mark-compact.svg` | **32 px**: same silhouette, heavier weights, no hairline to smear |
| `tabloom-mark.svg` | **48 px and up** |
| `tabloom-mark-transparent.svg` | extension icons (48, 128) and anywhere the ground is not ours |
| `tabloom-mark-on-light.svg` | on paper |
| `tabloom-mark-mono.svg` | single `currentColor`, for print and terminals |
| `tabloom-lockup.svg`, `-on-light` | mark plus wordmark |
| `tabloom-banner.svg` | README header, 1280×340 |
| `tabloom.ico` | Windows and desktop, 16–256 |
| `png/` | rasterized output plus the contact sheet |

## Clear space

A quarter of the mark's width on every side. No text, border, badge or hairline inside it. In the
banner the mark sits 30 px above the footer rule and 50 px below the kicker.

## Rules

1. Never distort, rotate, outline, shadow or bevel. The geometry is the mark.
2. Cobalt is structure, amber is signal. Do not swap them, do not tint them.
3. At 16 px use `tabloom-mark-micro.svg` or its PNG, never the main SVG scaled down.
4. The name is lowercase: **tabloom**. Not "Tabloom" mid-sentence, not "TABLOOM" outside
   heading-style labels.
5. On a cobalt or amber ground use `tabloom-mark-mono.svg` in `ink`.

## Regenerating

```bash
python3 assets/brand/generate.py
```

Needs `rsvg-convert` (librsvg) and ImageMagick. It writes the SVGs, rasterizes the PNGs with
`rsvg-convert -w` (never `-h`, or the banner comes out square), builds `tabloom.ico`, the contact
sheet, and drops the 16/32/48/128 icons into `extension/icons/` when `extension/` exists. No
rasterized file is the source of truth.
