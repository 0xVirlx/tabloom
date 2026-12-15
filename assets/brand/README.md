# Brand guide — Tabloom

## The idea

A square window, its tab strip, and **the agent** inside: a solid block with a notch — the
opening it comes through — plus an amber cursor. The window is the user's browser; the block is
whatever drives it.

Square corners, 1 px hairlines, monospace micro typography with wide tracking, one accent.
Nothing rounded, nothing with gradients or bevels: this is a tool, and it has to hold up at 16 px
without tricks.

## Palette

Dark (the default mode):

| Token | Value | Use |
|---|---|---|
| `ink` | `#0D0D0F` | page background |
| `panel` | `#141416` | panels and the banner frame |
| `card` | `#19191B` | cards |
| `line` | `#303032` | 1 px hairlines |
| `text` | `#E8E8EC` | text and the frame stroke |
| `muted` | `rgba(232,232,236,.62)` | labels |
| `faint` | `rgba(232,232,236,.38)` | micro labels |
| `accent` | `#6D95FF` | the single accent: the agent block, active states |
| `amber` | `#E0A53F` | secondary: the cursor and notices |
| `ok` | `#5FC98A` | connected |
| `down` | `#E05F57` | down |

Light (warm paper): `#E9E6DA` background, `#FBF9F2` cards, `#D8D2BF` hairlines, `#1F1C15` text
and `#2F5FD8` accent.

## Typography

- Monospace for everything that is interface: **IBM Plex Mono** (400/500/600), falling back to
  `JetBrains Mono`, `DejaVu Sans Mono`.
- Uppercase labels, 10–13 px, tracking `.12em`–`.18em`.
- The wordmark is mono with wide tracking (from `10` at 84 px up to `7` at 60 px). No serifs
  anywhere in the mark.

## Three drawings, not three scales

| File | Use |
|---|---|
| `tabloom-mark-micro.svg` | **16 px**: thick frame, strip and two blocks. The only thing that survives |
| `tabloom-mark-compact.svg` | **32 px**: adds the notch in the blue block |
| `tabloom-mark.svg` | **48 px and up**: strip with tabs, notch and hairline cursor |
| `tabloom-mark-transparent.svg` | extension icons (48/128) |
| `tabloom-mark-on-light.svg` | on paper |
| `tabloom-mark-mono.svg` | single ink (`currentColor`), print or terminal |
| `tabloom-lockup.svg` / `-on-light` | mark plus wordmark |
| `tabloom-banner.svg` | README header (1280×340) |
| `tabloom.ico` | Windows / desktop (16–256) |
| `png/` | rasterized output plus the contact sheet |

## Clear space

At least 25 % of the mark's width around it. No text, borders or badges inside that margin.

## Rules

1. Do not distort, rotate or add shadows or bevels.
2. Blue is the block's accent; amber is only the cursor. Never swap them.
3. At 16 px use `tabloom-mark-micro.svg` (or its PNG), never the main SVG scaled down.
4. The name is always lowercase: **tabloom**. Not "Tabloom" mid-sentence and not "TABLOOM"
   outside heading-style labels.
5. On a blue or amber background, use the monochrome variant in `ink`.

## Generating the assets

```bash
python3 assets/brand/generate.py
```

It writes the SVGs, rasterizes the PNGs with `rsvg-convert -w` (never `-h`: the banner would
come out square), builds `tabloom.ico` and, when `extension/` exists, drops the extension icons
into `extension/icons/`. No rasterized file is the source of truth.
