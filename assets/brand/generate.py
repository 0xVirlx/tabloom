#!/usr/bin/env python3
"""Tabloom brand kit.

House rules: zero corner radius, 1 px hairlines, micro typography in monospace with wide
tracking, near-black background and a single accent (blue). Amber is the secondary, kept for
the cursor only.

The SVGs are written by hand, with no dependencies. PNGs are rasterized with rsvg-convert
always passing the width (-w): with -h the banner comes out square.
"""

import pathlib
import subprocess

ROOT = pathlib.Path(__file__).resolve().parents[2]
BRAND = ROOT / "assets" / "brand"
PNG = BRAND / "png"

INK = "#0D0D0F"
PANEL = "#141416"
LINE = "#303032"
TEXT = "#E8E8EC"
MUTED = "rgba(232,232,236,0.62)"
FAINT = "rgba(232,232,236,0.38)"
ACCENT = "#6D95FF"
AMBER = "#E0A53F"
PAPER = "#E9E6DA"
PAPER_TEXT = "#1F1C15"
PAPER_LINE = "#D8D2BF"
PAPER_ACCENT = "#2F5FD8"
PAPER_FAINT = "rgba(31,28,21,0.38)"

MONO = "'IBM Plex Mono', 'JetBrains Mono', 'DejaVu Sans Mono', monospace"


def mark(fg=TEXT, accent=ACCENT, dim=FAINT, cut=INK):
    """Square window, tab strip and the agent inside: solid block plus an amber cursor.

    Everything is orthogonal and square-cornered so it survives at 16 px without tricks.
    """
    return "\n  ".join([
        f'<rect x="56" y="56" width="400" height="400" fill="none" stroke="{fg}" stroke-width="20"/>',
        f'<line x1="56" y1="152" x2="456" y2="152" stroke="{fg}" stroke-width="12"/>',
        f'<rect x="96" y="92" width="20" height="20" fill="{dim}"/>',
        f'<rect x="132" y="92" width="20" height="20" fill="{dim}"/>',
        f'<rect x="176" y="216" width="160" height="160" fill="{accent}"/>',
        f'<rect x="256" y="296" width="80" height="80" fill="{cut}"/>',
        f'<rect x="360" y="216" width="12" height="160" fill="{AMBER}"/>',
    ])


def mark_compact(fg=TEXT, accent=ACCENT, amber=AMBER, cut=INK):
    """Variant for 16 and 32 px: the tab-strip micro typography goes, the blocks get thicker.

    The amber cursor turns from a 12 px hairline into a solid block: at 16 px a hairline
    smears into the border and the mark reads as a blue blob with no identity.
    """
    return "\n  ".join([
        f'<rect x="56" y="56" width="400" height="400" fill="none" stroke="{fg}" stroke-width="28"/>',
        f'<line x1="56" y1="168" x2="456" y2="168" stroke="{fg}" stroke-width="26"/>',
        f'<rect x="104" y="216" width="184" height="184" fill="{accent}"/>',
        f'<rect x="176" y="288" width="112" height="112" fill="{cut}"/>',
        f'<rect x="316" y="288" width="96" height="112" fill="{amber}"/>',
    ])


def mark_micro(fg=TEXT, accent=ACCENT, amber=AMBER):
    """At 16 px only four things fit: frame, strip, blue block and amber block.

    No notches and no thin strokes: any detail under 2 px disappears when rasterized.
    """
    return "\n  ".join([
        f'<rect x="60" y="60" width="392" height="392" fill="none" stroke="{fg}" stroke-width="44"/>',
        f'<line x1="60" y1="168" x2="452" y2="168" stroke="{fg}" stroke-width="40"/>',
        f'<rect x="104" y="212" width="196" height="196" fill="{accent}"/>',
        f'<rect x="300" y="212" width="104" height="196" fill="{amber}"/>',
    ])


def doc(body, bg, w=512, h=512, label="tabloom"):
    box = f'<rect width="{w}" height="{h}" fill="{bg}"/>' if bg else ""
    return (f'<svg xmlns="http://www.w3.org/2000/svg" viewBox="0 0 {w} {h}" width="{w}" height="{h}" '
            f'role="img" aria-label="{label}">\n  {box}\n  {body}\n</svg>\n')


def lockup(dark=True, width=960):
    bg = INK if dark else PAPER
    fg, accent, dim = (TEXT, ACCENT, FAINT) if dark else (PAPER_TEXT, PAPER_ACCENT, PAPER_FAINT)
    return f'''<svg xmlns="http://www.w3.org/2000/svg" viewBox="0 0 960 260" width="{width}" height="{round(width * 260 / 960)}" role="img" aria-label="tabloom">
  <rect width="960" height="260" fill="{bg}"/>
  <g transform="translate(48 40) scale(0.335)">
  {mark(fg, accent, dim, bg)}
  </g>
  <text x="248" y="156" font-family="{MONO}" font-size="84" letter-spacing="10" fill="{fg}">tabloom</text>
  <text x="252" y="204" font-family="{MONO}" font-size="18" letter-spacing="4" fill="{dim}">REAL BROWSER · MCP</text>
</svg>
'''


def banner(width=1280):
    return f'''<svg xmlns="http://www.w3.org/2000/svg" viewBox="0 0 1280 340" width="{width}" height="{round(width * 340 / 1280)}" role="img" aria-label="tabloom">
  <rect width="1280" height="340" fill="{INK}"/>
  <rect x="28.5" y="28.5" width="1223" height="283" fill="{PANEL}" stroke="{LINE}" stroke-width="1"/>
  <text x="72" y="84" font-family="{MONO}" font-size="12.5" letter-spacing="4.6" fill="{MUTED}">RUST RELAY + MV3 EXTENSION</text>
  <g transform="translate(72 112) scale(0.34)">
  {mark(TEXT, ACCENT, FAINT, PANEL)}
  </g>
  <text x="310" y="178" font-family="{MONO}" font-size="60" letter-spacing="7" fill="{TEXT}">tabloom</text>
  <text x="316" y="216" font-family="{MONO}" font-size="14.5" letter-spacing="3.2" fill="{FAINT}">YOUR REAL BROWSER, YOUR SESSIONS, FOR ANY AI AGENT</text>
  <line x1="72" y1="252" x2="1207" y2="252" stroke="{LINE}" stroke-width="1"/>
  <circle cx="82" cy="284" r="4" fill="{ACCENT}"/>
  <text x="104" y="289" font-family="{MONO}" font-size="12.5" letter-spacing="2.6" fill="{MUTED}">MCP · ROUTE · STATE · REQUEST · READ · PDF · CODE MODE</text>
  <text x="1207" y="289" text-anchor="end" font-family="{MONO}" font-size="12.5" letter-spacing="2.6" fill="{AMBER}">AGPL-3.0</text>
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
        "tabloom-mark-transparent.svg": doc(mark(), None),
        "tabloom-mark-on-light.svg": doc(mark(PAPER_TEXT, PAPER_ACCENT, PAPER_FAINT, PAPER), PAPER),
        "tabloom-mark-mono.svg": doc(mark("currentColor", "currentColor", "currentColor", "none"), None, label="tabloom monochrome"),
        "tabloom-lockup.svg": lockup(True),
        "tabloom-lockup-on-light.svg": lockup(False),
        "tabloom-lockup-300.svg": lockup(True, 300),
        "tabloom-banner.svg": banner(),
    }
    for name, text in files.items():
        (BRAND / name).write_text(text, encoding="utf-8")

    render(BRAND / "tabloom-mark-micro.svg", PNG / "tabloom-mark-16.png", 16)
    render(BRAND / "tabloom-mark-compact.svg", PNG / "tabloom-mark-32.png", 32)
    for w in (48, 64, 128, 256, 512, 1024):
        render(BRAND / "tabloom-mark.svg", PNG / f"tabloom-mark-{w}.png", w)
    for w in (128, 512):
        render(BRAND / "tabloom-mark-on-light.svg", PNG / f"tabloom-mark-on-light-{w}.png", w)
        render(BRAND / "tabloom-mark-transparent.svg", PNG / f"tabloom-mark-transparent-{w}.png", w)
    render(BRAND / "tabloom-lockup.svg", PNG / "tabloom-lockup-960.png", 960)
    render(BRAND / "tabloom-banner.svg", PNG / "tabloom-banner-1280.png", 1280)
    render(BRAND / "tabloom-lockup-300.svg", PNG / "tabloom-lockup-300.png", 300)

    # .ico for the binary, plus the contact sheets
    subprocess.run([
        "magick", str(PNG / "tabloom-mark-256.png"), str(PNG / "tabloom-mark-128.png"),
        str(PNG / "tabloom-mark-48.png"), str(PNG / "tabloom-mark-32.png"),
        str(PNG / "tabloom-mark-16.png"), str(BRAND / "tabloom.ico"),
    ], check=True)
    subprocess.run([
        "magick", "montage", str(PNG / "tabloom-mark-512.png"), str(PNG / "tabloom-mark-128.png"),
        str(PNG / "tabloom-mark-48.png"), str(PNG / "tabloom-mark-32.png"), str(PNG / "tabloom-mark-16.png"),
        "-background", INK, "-geometry", "+24+24", "-tile", "5x1", str(PNG / "contact-sheet.png"),
    ], check=True)

    # extension icons: no background, so the browser theme shows through
    icons = ROOT / "extension" / "icons"
    if icons.parent.exists():
        render(BRAND / "tabloom-mark-micro.svg", icons / "icon16.png", 16)
        render(BRAND / "tabloom-mark-compact.svg", icons / "icon32.png", 32)
        for w in (48, 128):
            render(BRAND / "tabloom-mark-transparent.svg", icons / f"icon{w}.png", w)
        print("extension icons:", ", ".join(sorted(p.name for p in icons.glob("*.png"))))

    print("svg:", len(files), "| png:", len(list(PNG.glob("*.png"))), "| ico:", (BRAND / "tabloom.ico").stat().st_size, "bytes")


if __name__ == "__main__":
    main()
