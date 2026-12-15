#!/usr/bin/env python3
"""Tabloom brand kit.

The mark is four orthogonal primitives: a tab rail, the warp stem hanging from it, one cobalt
weft crossing the stem, and an amber signal block at the warp's end. No curves, no knockouts,
no background dependency — it reads on ink, on paper, on a browser toolbar.

House rules: zero corner radius, 1 px hairlines, monospace micro typography with wide tracking,
warm paper or deep ink ground, cobalt as the only structural accent, amber only as a signal.

The SVGs are written by hand, with no dependencies. PNGs are rasterized with rsvg-convert
always passing the width (-w): with -h the banner comes out square.
"""

import pathlib
import subprocess

ROOT = pathlib.Path(__file__).resolve().parents[2]
BRAND = ROOT / "assets" / "brand"
PNG = BRAND / "png"

# deep ink ground
INK = "#0F0F12"
PANEL = "#17171A"
LINE = "#2E2E34"
TEXT = "#EDEDEF"
MUTED = "#9A9AA4"
DIM = "#7F7F8A"
COBALT = "#5B86FF"
AMBER = "#D99B38"

# warm paper ground
PAPER = "#F2EFE7"
PAPER_INK = "#12120E"
PAPER_LINE = "#D6D0BE"
PAPER_MUTED = "#5C574B"
PAPER_COBALT = "#2C55C8"

MONO = "'JetBrains Mono', 'DejaVu Sans Mono', monospace"

# mark geometry: a square content box, x 64..448, y 56..440 on a 512 grid
MARK_BOX = (64, 56, 384, 384)


def _rects(boxes):
    return "\n  ".join(
        f'<rect x="{x}" y="{y}" width="{w}" height="{h}" fill="{fill}"/>'
        for x, y, w, h, fill in boxes
    )


def mark(fg=TEXT, accent=COBALT, signal=AMBER):
    """tab + loom: the rail, the warp it carries, the weft crossing it, the live end."""
    return _rects([
        (64, 56, 384, 72, fg),      # tab rail
        (216, 128, 80, 256, fg),    # warp stem
        (64, 216, 384, 56, accent),  # weft, in front of the stem
        (216, 384, 80, 56, signal),  # signal at the warp's end, the weft's weight
    ])


def mark_compact(fg=TEXT, accent=COBALT, signal=AMBER):
    """32 px: same silhouette, heavier weights, so nothing thins into a hairline."""
    return _rects([
        (64, 56, 384, 88, fg),
        (208, 144, 96, 240, fg),
        (64, 216, 384, 72, accent),
        (208, 384, 96, 56, signal),
    ])


def mark_micro(fg=TEXT, accent=COBALT, signal=AMBER):
    """16 px: every stroke lands on a whole pixel at 32 units per pixel."""
    return _rects([
        (64, 64, 384, 96, fg),
        (192, 160, 128, 224, fg),
        (64, 192, 384, 128, accent),
        (192, 384, 128, 64, signal),
    ])


def doc(body, bg, w=512, h=512, label="tabloom"):
    box = f'<rect width="{w}" height="{h}" fill="{bg}"/>' if bg else ""
    head = (f'<svg xmlns="http://www.w3.org/2000/svg" viewBox="0 0 {w} {h}" width="{w}" height="{h}" '
            f'role="img" aria-label="{label}">')
    return f'{head}\n  {box}\n  {body}\n</svg>\n'


def text(x, y, body, size, fill, tracking=0, anchor=None, weight=None):
    attrs = [
        f'x="{x}"', f'y="{y}"', f'font-family="{MONO}"', f'font-size="{size}"',
        f'letter-spacing="{tracking}"', f'fill="{fill}"',
    ]
    if anchor:
        attrs.append(f'text-anchor="{anchor}"')
    if weight:
        attrs.append(f'font-weight="{weight}"')
    return f'<text {" ".join(attrs)}>{body}</text>'


def placed_mark(x, y, size, fg, accent, signal):
    """Place the mark so its content box — not its 512 square — starts at (x, y)."""
    _, _, w, h = MARK_BOX
    s = size / h
    left, top = MARK_BOX[0] * s, MARK_BOX[1] * s
    return f'<g transform="translate({round(x - left, 2)} {round(y - top, 2)}) scale({round(s, 4)})">\n  ' \
           f'{mark(fg, accent, signal)}\n  </g>'


def lockup(dark=True, width=960):
    bg = INK if dark else PAPER
    fg, accent, signal, muted = (
        (TEXT, COBALT, AMBER, MUTED) if dark else (PAPER_INK, PAPER_COBALT, AMBER, PAPER_MUTED)
    )
    return f'''<svg xmlns="http://www.w3.org/2000/svg" viewBox="0 0 960 260" width="{width}" height="{round(width * 260 / 960)}" role="img" aria-label="tabloom">
  <rect width="960" height="260" fill="{bg}"/>
  {placed_mark(56, 70, 116, fg, accent, signal)}
  {text(216, 152, "tabloom", 70, fg, 8)}
  {text(220, 194, "REAL BROWSER · MCP", 13, muted, 3.4)}
</svg>
'''


def banner(width=1280):
    return f'''<svg xmlns="http://www.w3.org/2000/svg" viewBox="0 0 1280 340" width="{width}" height="{round(width * 340 / 1280)}" role="img" aria-label="tabloom">
  <rect width="1280" height="340" fill="{INK}"/>
  <rect x="24.5" y="24.5" width="1231" height="291" fill="none" stroke="{LINE}" stroke-width="1"/>
  {text(88, 78, "RUST RELAY · MV3 EXTENSION · MCP STDIO", 12, MUTED, 4)}
  {text(1192, 78, "0.1.0", 12, DIM, 4, "end")}
  {placed_mark(88, 128, 96, TEXT, COBALT, AMBER)}
  {text(271, 200, "tabloom", 64, TEXT, 8)}
  {text(276, 232, "your real browser, your sessions · for any agent", 13.5, MUTED, 3)}
  <line x1="88" y1="272" x2="1192" y2="272" stroke="{LINE}" stroke-width="1"/>
  <rect x="88" y="288" width="8" height="8" fill="{AMBER}"/>
  {text(110, 297, "ROUTE · STATE · REQUEST · READ · PDF · CODE MODE", 12, MUTED, 2.6)}
  {text(1192, 297, "AGPL-3.0", 12, DIM, 2.6, "end")}
</svg>
'''


def render(src, out, width):
    out.parent.mkdir(parents=True, exist_ok=True)
    subprocess.run(["rsvg-convert", "-w", str(width), str(src), "-o", str(out)], check=True)
    return out


def main():
    PNG.mkdir(parents=True, exist_ok=True)
    files = {
        "tabloom-mark.svg": doc(mark(), INK),
        "tabloom-mark-compact.svg": doc(mark_compact(), INK),
        "tabloom-mark-micro.svg": doc(mark_micro(), INK),
        "tabloom-mark-transparent.svg": doc(mark(), None, label="tabloom"),
        "tabloom-mark-on-light.svg": doc(
            mark(PAPER_INK, PAPER_COBALT, AMBER), PAPER, label="tabloom on paper"),
        "tabloom-mark-mono.svg": doc(
            mark("currentColor", "currentColor", "currentColor"), None, label="tabloom monochrome"),
        "tabloom-lockup.svg": lockup(True),
        "tabloom-lockup-on-light.svg": lockup(False),
        "tabloom-lockup-300.svg": lockup(True, 300),
        "tabloom-banner.svg": banner(),
    }
    for name, body in files.items():
        (BRAND / name).write_text(body, encoding="utf-8")

    render(BRAND / "tabloom-mark-micro.svg", PNG / "tabloom-mark-16.png", 16)
    render(BRAND / "tabloom-mark-compact.svg", PNG / "tabloom-mark-32.png", 32)
    for w in (48, 64, 128, 256, 512, 1024):
        render(BRAND / "tabloom-mark.svg", PNG / f"tabloom-mark-{w}.png", w)
    for w in (128, 512):
        render(BRAND / "tabloom-mark-on-light.svg", PNG / f"tabloom-mark-on-light-{w}.png", w)
        render(BRAND / "tabloom-mark-transparent.svg", PNG / f"tabloom-mark-transparent-{w}.png", w)
    render(BRAND / "tabloom-lockup.svg", PNG / "tabloom-lockup-960.png", 960)
    render(BRAND / "tabloom-lockup-on-light.svg", PNG / "tabloom-lockup-960-on-light.png", 960)
    render(BRAND / "tabloom-banner.svg", PNG / "tabloom-banner-1280.png", 1280)
    render(BRAND / "tabloom-lockup-300.svg", PNG / "tabloom-lockup-300.png", 300)

    # .ico for the binary, plus the contact sheet
    subprocess.run([
        "magick", str(PNG / "tabloom-mark-256.png"), str(PNG / "tabloom-mark-128.png"),
        str(PNG / "tabloom-mark-48.png"), str(PNG / "tabloom-mark-32.png"),
        str(PNG / "tabloom-mark-16.png"), str(BRAND / "tabloom.ico"),
    ], check=True)
    subprocess.run([
        "magick", "montage", str(PNG / "tabloom-mark-512.png"), str(PNG / "tabloom-mark-128.png"),
        str(PNG / "tabloom-mark-48.png"), str(PNG / "tabloom-mark-32.png"), str(PNG / "tabloom-mark-16.png"),
        "-background", INK, "-geometry", "+28+28", "-tile", "5x1", str(PNG / "contact-sheet.png"),
    ], check=True)

    # extension icons: no background, so the browser theme shows through
    icons = ROOT / "extension" / "icons"
    if icons.parent.exists():
        render(BRAND / "tabloom-mark-micro.svg", icons / "icon16.png", 16)
        render(BRAND / "tabloom-mark-compact.svg", icons / "icon32.png", 32)
        for w in (48, 128):
            render(BRAND / "tabloom-mark-transparent.svg", icons / f"icon{w}.png", w)
        print("extension icons:", ", ".join(sorted(p.name for p in icons.glob("*.png"))))

    print("svg:", len(files), "| png:", len(list(PNG.glob("*.png"))),
          "| ico:", (BRAND / "tabloom.ico").stat().st_size, "bytes")


if __name__ == "__main__":
    main()
