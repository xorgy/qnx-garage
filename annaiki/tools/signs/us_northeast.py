"""State route markers of the Northeast and Mid-Atlantic, as the shield
templates read them: one SVG a marker and width, in inches, from each
state's own drawing of its guide-sign marker.

Each legend is drawn as a box of its numerals' cap height and the room
they may take, for the build to set the route's number in (the spec's
`series`). Shapes come from the drawings' dimensions, or where a state
draws its outline alone, from that outline.

  python3 tools/signs/us_northeast.py [osm-proc dir]

Reads the drawings under <osm-proc>/signs-us-<st>/ and writes
<osm-proc>/signvecs/US/<ST>/."""

from __future__ import annotations

import math
import re
import subprocess
import sys
import tempfile
from pathlib import Path

BLACK, WHITE = "#000000", "#ffffff"
# The viewer's guide sign green, so a green marker matches its panels.
GREEN = "#006f51"


def rrect(x: float, y: float, w: float, h: float, r: float) -> str:
    """A rounded rectangle's path."""
    r = max(0.0, min(r, w / 2, h / 2))
    if r == 0:
        return f"M{x},{y} H{x + w} V{y + h} H{x} Z"
    return (f"M{x + r},{y} H{x + w - r} A{r},{r} 0 0 1 {x + w},{y + r} V{y + h - r} A{r},{r} 0 0 1 {x + w - r},{y + h} "
            f"H{x + r} A{r},{r} 0 0 1 {x},{y + h - r} V{y + r} A{r},{r} 0 0 1 {x + r},{y} Z")


def poly(points: list[tuple[float, float]]) -> str:
    return "M" + " L".join(f"{x:.4f},{y:.4f}" for x, y in points) + " Z"


def svg(w: float, h: float, paths: list[tuple[str, str]], evenodd: set[int] = frozenset()) -> str:
    body = "\n".join(
        f'  <path fill="{c}"{" fill-rule=\"evenodd\"" if i in evenodd else ""} d="{d}"/>' for i, (c, d) in enumerate(paths)
    )
    return f'<svg xmlns="http://www.w3.org/2000/svg" width="{w}" height="{h}" viewBox="0 0 {w} {h}">\n{body}\n</svg>\n'


def legend(cx: float, top: float, cap: float, room: float) -> str:
    """The numerals' box: cap height `cap` from `top`, `room` wide."""
    return f"M{cx - room / 2},{top} H{cx + room / 2} V{top + cap} H{cx - room / 2} Z"


def write(out: Path, name: str, text: str) -> None:
    out.mkdir(parents=True, exist_ok=True)
    (out / name).write_text(text)
    print(out / name)


# Massachusetts: MassDOT, Standard Drawings for Signs and Supports (1990),
# sheet 3, M1-6A Standard State Route Marker: 24 x 24 (1 or 2 digits),
# 30 x 24 (3); 3/8" margin, 5/8" black border, 1 1/2" corner radius,
# 12" Series D numerals 6" from the top.
def rectangle(w: float) -> str:
    h, m, b, r = 24.0, 0.375, 0.625, 1.5
    ring = rrect(m, m, w - 2 * m, h - 2 * m, r - m) + " " + rrect(m + b, m + b, w - 2 * (m + b), h - 2 * (m + b), r - m - b)
    return svg(w, h, [(WHITE, rrect(0, 0, w, h, r)), (BLACK, ring), (BLACK, legend(w / 2, 6, 12, w - 4))], {1})


# Maryland: MDOT SHA Standard Sign Book, M1-5(1) Maryland Route Shield
# (for guide sign use): 24 x 24 (1, 2 digits), 30 x 24 (3); 1/2" black
# border, 1 1/2" corner radius, a 1 1/4" bar 7 1/4" from the top, 12" Series
# D numerals 1 1/4" below it (Series C for 3), 2 1/4" from the bottom.
def maryland(w: float) -> str:
    h, b, r = 24.0, 0.5, 1.5
    return svg(w, h, [
        (BLACK, rrect(0, 0, w, h, r)),
        (WHITE, rrect(b, b, w - 2 * b, h - 2 * b, r - b)),
        (BLACK, f"M{b},7.25 H{w - b} V8.5 H{b} Z"),
        (BLACK, legend(w / 2, 9.75, 12, w - 3)),
    ])


# Pennsylvania: PennDOT Publication 236, Handbook of Approved Signs
# (2026-03), M1-5 Pennsylvania Route Marker: the keystone of the 24 x 24
# (1, 2 digits) and 30 x 24 (3) markers, H = 1" inside the sign's top and
# bottom; its cap G each side of the middle at the top, F = 5" down to the
# shoulders, its sides at 80.5°; its foot J = 3.6" in from the sign's
# edges; numerals 12" Series D, C = 5.4" from the sign's top. On guide
# signs the keystone alone, white, in the black outline it's drawn with:
# 3/8", thin enough to clear the numerals 0.4" under the shoulders.
def keystone(w: float, g: float) -> str:
    top, shoulder, foot, j, border = 1.0, 5.0, 23.0, 3.6, 0.375
    slope = 1 / math.tan(math.radians(80.5))
    cap = (shoulder - top) * slope
    side = (foot - shoulder) * slope
    cx = w / 2
    pts = [
        (cx - g, top), (cx + g, top), (cx + g - cap, shoulder), (w - j + side, shoulder),
        (w - j, foot), (j, foot), (j - side, shoulder), (cx - g + cap, shoulder),
    ]
    inner = inset(pts, border)
    x0 = j - side
    move = lambda q: [(x - x0, y - top) for x, y in q]
    sw, sh = w - 2 * x0, foot - top
    # The numerals' room: the keystone's inside at their feet, less a
    # margin, for the 8% the build lets them run over it.
    feet = 5.4 + 12
    room = (w - 2 * (j - (foot - feet) * slope) - 2 * border - 1) / 1.08
    return svg(round(sw, 4), sh, [(BLACK, poly(move(pts))), (WHITE, poly(move(inner))), (BLACK, legend(sw / 2, 5.4 - top, 12, room))])


def inset(pts: list[tuple[float, float]], d: float) -> list[tuple[float, float]]:
    """A polygon's outline moved `d` inward (clockwise order, y down)."""
    n = len(pts)
    lines = []
    for i in range(n):
        (x0, y0), (x1, y1) = pts[i], pts[(i + 1) % n]
        dx, dy = x1 - x0, y1 - y0
        k = math.hypot(dx, dy)
        nx, ny = -dy / k, dx / k  # left of travel: inward for clockwise with y down
        lines.append(((x0 + nx * d, y0 + ny * d), (dx, dy)))
    out = []
    for i in range(n):
        (p, r), (q, s) = lines[i - 1], lines[i]
        cross = r[0] * s[1] - r[1] * s[0]
        t = ((q[0] - p[0]) * s[1] - (q[1] - p[1]) * s[0]) / cross
        out.append((p[0] + r[0] * t, p[1] + r[1] * t))
    return out


# Vermont: VTrans Standard E-136B, State Route Marker Sign Details (rev.
# 2024-06-25), state route marker for guide sign use: green, a Q = 1/2"
# white border, P = 1 1/2" corner radius; a white panel L = 22" x D = 6",
# C = 1 1/2" from the top, lettered VERMONT in 4" Series C; under it, E =
# 1" lower, a white panel F = 14" high bounded by circles M = 11" in radius
# (two, N = 3" each side of the middle, for 3 digits) with 12" Series D
# numerals; G = 1 1/2" from the bottom. Text and numerals green.
def vermont(w: float, n: float, word: str) -> str:
    h, q, p = 24.0, 0.5, 1.5
    cx = w / 2
    top, bottom, r = 8.5, 22.5, 11.0
    cy = (top + bottom) / 2
    a = math.asin((bottom - top) / 2 / r)
    steps = 24
    # The number panel's band, bounded by the circles' arcs: right top to
    # bottom, then left bottom to top.
    right = [(cx + n + r * math.cos(-a + 2 * a * i / steps), cy + r * math.sin(-a + 2 * a * i / steps)) for i in range(steps + 1)]
    left = [(cx - n + r * math.cos(math.pi - a + 2 * a * i / steps), cy + r * math.sin(math.pi - a + 2 * a * i / steps)) for i in range(steps + 1)]
    return svg(w, h, [
        (WHITE, rrect(0, 0, w, h, p)),
        (GREEN, rrect(q, q, w - 2 * q, h - 2 * q, p - q)),
        # Both white panels as one shape, so neither reads as the legend.
        (WHITE, rrect(1, 1.5, w - 2, 6, 1.0) + " " + poly(right + left)),
        (GREEN, word),
        (GREEN, legend(cx, cy - 6, 12, 2 * (r + n) - 4)),
    ])


def series_word(text: str, series: str, cap: float, cx: float, baseline: float) -> str:
    """`text` set in an FHWA series (the Roadgeek reproduction of the
    Standard Alphabets) at `cap` inches, centered on `cx`."""
    from fontTools.pens.svgPathPen import SVGPathPen
    from fontTools.pens.transformPen import TransformPen
    from fontTools.ufoLib import UFOReader

    from fontTools.pens.boundsPen import BoundsPen

    ufo = UFOReader(str(Path.home() / f"src/roadgeek-fonts/RG2014{series}.ufo"))
    glyphs = ufo.getGlyphSet()
    cmap = ufo.getCharacterMapping()
    names = [cmap[ord(c)][0] for c in text]
    # Capitals' height: an H's.
    bounds = BoundsPen(glyphs)
    glyphs[cmap[ord("H")][0]].draw(bounds)
    scale = cap / bounds.bounds[3]

    def advance(name: str) -> float:
        g = type("G", (), {})()
        glyphs.readGlyph(name, g)
        return g.width

    width = sum(advance(nm) for nm in names) * scale
    x = cx - width / 2
    out = []
    for nm in names:
        g = glyphs[nm]
        pen = SVGPathPen(glyphs)
        g.draw(TransformPen(pen, (scale, 0, 0, -scale, x, baseline)))
        out.append(pen.getCommands())
        x += advance(nm) * scale
    return " ".join(out)


# Virginia: VDOT, 2011 Virginia Standard Highway Signs Book, M1-V1b and
# M1-V1d, Virginia Primary Route Sign for Guide Sign Use: a white shield A
# wide, its top corners rounded (3 3/4"), its sides falling into arcs of
# radius F (15", 17" for 3 digits) tangent to them, meeting at the foot
# (G, H: the arcs' centers 9.3028" and 7.1181" down); 12" Series C
# numerals 4" from the top.
def virginia(w: float, rad: float) -> str:
    h, rc = 24.0, 3.75
    cy = h - math.sqrt(rad * rad - (rad - w / 2) ** 2)  # the arcs' centers' depth
    steps = 32
    right = [(w - rad + rad * math.cos(a), cy + rad * math.sin(a))
             for a in (math.asin(0) + i * (math.asin((h - cy) / rad)) / steps for i in range(steps + 1))]
    left = [(w - x, y) for x, y in reversed(right)]
    top = [(rc - rc * math.cos(a), rc - rc * math.sin(a)) for a in (i * math.pi / 2 / 8 for i in range(9))]
    top_r = [(w - x, y) for x, y in reversed(top)]
    pts = [(0, cy)] + top + top_r + [(w, cy)] + right[1:] + left[1:]
    return svg(w, h, [(WHITE, poly(pts)), (BLACK, legend(w / 2, 4, 12, w - 6))])


# Virginia's secondary routes: M1-V2b (3 digits), Virginia Circular
# Secondary Route Sign for Guide Sign Use: a white circle 24" across,
# 12" Series B numerals.
def virginia_secondary() -> str:
    d = 24.0
    circle = f"M0,{d / 2} A{d / 2},{d / 2} 0 1 1 {d},{d / 2} A{d / 2},{d / 2} 0 1 1 0,{d / 2} Z"
    return svg(d, d, [(WHITE, circle), (BLACK, legend(d / 2, 6, 12, d - 5))])


# New Hampshire: NHDOT Standard Plans, SG-1 Route Marker Details (rev.
# 2010-02-26): for guide signs, "black text on a cut out white 'Old Man'
# outline", the white of the M1-5 marker inside its border and profile;
# 14" Series C numerals for 2 digits, 12" Series B for 3, on 24 x 24.
def new_hampshire(src: Path, cap: float) -> str:
    out = subprocess.run(["pdftocairo", "-svg", str(src), "-"], capture_output=True, text=True, check=True).stdout
    best = None
    for it in re.findall(r"<path ([^>]*)/>", out):
        f = re.search(r'fill="([^"]*)"', it)
        if not f or "69.92" not in f.group(1):
            continue
        m = [float(x) for x in re.search(r'transform="matrix\(([^)]*)\)"', it).group(1).split(",")]
        subs, cur = [], []
        for tok in re.findall(r"[MLZ][^MLZ]*", re.search(r'\bd="([^"]*)"', it).group(1)):
            nums = [float(x) for x in tok[1:].split()]
            if tok[0] == "M" and cur:
                subs.append(cur)
                cur = []
            cur += [(m[0] * x + m[2] * y + m[4], m[1] * x + m[3] * y + m[5]) for x, y in zip(nums[0::2], nums[1::2])]
        subs.append(cur)
        # The M1-5 (1 or 2 digits): the top left of the four.
        x0 = min(p[0] for s in subs for p in s)
        y0 = min(p[1] for s in subs for p in s)
        if best is None or (y0, x0) < (best[0], best[1]):
            best = (y0, x0, subs)
    _, _, subs = best
    # Its border's outside, and the white inside the border and profile.
    area = lambda s: (max(p[0] for p in s) - min(p[0] for p in s)) * (max(p[1] for p in s) - min(p[1] for p in s))
    outer = max(subs, key=area)
    inner = min(subs, key=area)
    side = max(p[0] for p in outer) - min(p[0] for p in outer)  # the marker's 24"
    k = 24.0 / side
    ox, oy = min(p[0] for p in inner), min(p[1] for p in inner)
    shape = [((x - ox) * k, (y - oy) * k) for x, y in inner]
    w = max(p[0] for p in shape)
    h = max(p[1] for p in shape)
    # The numerals in the white right of the profile ("optically placed"):
    # between its deepest point across their height and the right side.
    top = (h - cap) / 2
    left = max(x for x, y in shape if top <= y <= top + cap and x < w / 2)
    cx = (left + w) / 2
    return svg(round(w, 4), round(h, 4), [(WHITE, poly(shape)), (BLACK, legend(cx, top, cap, w - left - 2))])


# New York: NYSDOT, New York State Supplement to the MUTCD (2011),
# Appendix 1, Sign Drawing SD-G11, New York State Route Signs NYM3-1 (1 or
# 2 characters, 24 x 24) and NYM3-2 (3, 30 x 24): the white shield on its
# black square, traced from the drawing; 12" Series D numerals (10" for 3).
def new_york(img: Path, crop: tuple[int, int, int, int], cap_in: float, side_in: float) -> str:
    from PIL import Image

    im = Image.open(img).convert("L").crop(crop)
    # The white inside the black square: its pixels joined to the middle.
    w0, h0 = im.size
    px = im.load()
    black = [[px[x, y] < 128 for x in range(w0)] for y in range(h0)]
    # The square's bounds: the black's.
    ys = [y for y in range(h0) if any(black[y])]
    xs = [x for x in range(w0) if any(black[y][x] for y in range(h0))]
    sq = (min(xs), min(ys), max(xs), max(ys))
    # Flood the white from a point under the numerals' feet, inside.
    seed = ((sq[0] + sq[2]) // 2, sq[3] - (sq[3] - sq[1]) // 8)
    inside = set()
    todo = [seed]
    while todo:
        x, y = todo.pop()
        if (x, y) in inside or not (sq[0] <= x <= sq[2] and sq[1] <= y <= sq[3]) or black[y][x]:
            continue
        inside.add((x, y))
        todo += [(x + 1, y), (x - 1, y), (x, y + 1), (x, y - 1)]
    # The shield: the white region with the numerals' holes filled.
    rows = {}
    for x, y in inside:
        lo, hi = rows.get(y, (x, x))
        rows[y] = (min(lo, x), max(hi, x))
    mask = Image.new("1", (w0, h0), 1)
    mp = mask.load()
    for y, (lo, hi) in rows.items():
        for x in range(lo, hi + 1):
            mp[x, y] = 0
    with tempfile.TemporaryDirectory() as t:
        bmp = Path(t) / "s.pbm"
        mask.save(bmp)
        svgout = subprocess.run(["potrace", "-s", "-o", "-", "--turdsize", "20", "--alphamax", "1.0", "--opttolerance", "0.2", str(bmp)],
                                capture_output=True, text=True, check=True).stdout
    d = re.search(r'<path d="([^"]*)"', svgout).group(1)
    tr = re.search(r'<g transform="([^"]*)"', svgout).group(1)
    # The traced shape's bounds, in pixels, from its rows.
    y_lo, y_hi = min(rows), max(rows)
    x_lo = min(v[0] for v in rows.values())
    x_hi = max(v[1] for v in rows.values())
    k = side_in / (sq[3] - sq[1] + 1)  # inches a pixel, by the square's 24"
    w = (x_hi - x_lo + 1) * k
    h = (y_hi - y_lo + 1) * k
    # The numerals: black inside the shield's rows, their bounds.
    ink = [(x, y) for y, (lo, hi) in rows.items() for x in range(lo, hi + 1) if black[y][x]]
    ny0 = min(p[1] for p in ink)
    ny1 = max(p[1] for p in ink)
    top = (ny0 - y_lo) * k
    cap = cap_in
    top += ((ny1 - ny0 + 1) * k - cap) / 2
    shape = f'<g transform="translate({-x_lo * k},{-y_lo * k}) scale({k}) {tr}"><path fill="{WHITE}" d="{d}"/></g>'
    box = legend(w / 2, top, cap, w - 4)
    return (f'<svg xmlns="http://www.w3.org/2000/svg" width="{w:.4f}" height="{h:.4f}" viewBox="0 0 {w:.4f} {h:.4f}">\n'
            f'  {shape}\n  <path fill="{BLACK}" d="{box}"/>\n</svg>\n')


def main() -> None:
    base = Path(sys.argv[1]) if len(sys.argv) > 1 else Path.home() / "Downloads/osm-proc"
    vecs = base / "signvecs/US"
    write(vecs / "MA", "MassDOT-1990-M1-6A-24x24.svg", rectangle(24))
    write(vecs / "MA", "MassDOT-1990-M1-6A-30x24.svg", rectangle(30))
    write(vecs / "MD", "MDOT-SHA-M1-5(1)-24x24.svg", maryland(24))
    write(vecs / "MD", "MDOT-SHA-M1-5(1)-30x24.svg", maryland(30))
    write(vecs / "PA", "PennDOT-Pub236-M1-5-24x24-keystone.svg", keystone(24, 7.0))
    write(vecs / "PA", "PennDOT-Pub236-M1-5-30x24-keystone.svg", keystone(30, 10.0))
    word = lambda w: series_word("VERMONT", "C", 4.0, w / 2, 1.5 + 3 + 2)
    write(vecs / "VT", "VTrans-E-136B-guide-24x24.svg", vermont(24, 0, word(24)))
    write(vecs / "VT", "VTrans-E-136B-guide-30x24.svg", vermont(30, 3, word(30)))
    write(vecs / "VA", "VDOT-SHS-2011-M1-V1b-24x24.svg", virginia(24, 15))
    write(vecs / "VA", "VDOT-SHS-2011-M1-V1d-30x24.svg", virginia(30, 17))
    write(vecs / "VA", "VDOT-SHS-2011-M1-V2b-24x24.svg", virginia_secondary())
    sg1 = base / "signs-us-nh/sg-1.pdf"
    write(vecs / "NH", "NHDOT-SG-1-guide-2digit.svg", new_hampshire(sg1, 14))
    write(vecs / "NH", "NHDOT-SG-1-guide-3digit.svg", new_hampshire(sg1, 12))
    # SD-G11's markers, as the page's image (pdfimages -f 256 -l 256 -j)
    # holds them: NYM3-1 and NYM3-2.
    img = base / "signs-us-ny/SD-G11-p256.jpg"
    write(vecs / "NY", "NYSDOT-SD-G11-NYM3-1-24x24.svg", new_york(img, (10, 20, 245, 252), 12.0, 24.0))
    write(vecs / "NY", "NYSDOT-SD-G11-NYM3-2-30x24.svg", new_york(img, (385, 20, 672, 252), 10.0, 24.0))


if __name__ == "__main__":
    main()
