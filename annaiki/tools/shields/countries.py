"""Route markers of the countries outside North America and Japan, each
built from its standard's dimensions (see the SPEC.md beside each
country's sources in ~/Downloads/osm-proc/signs-<cc>/). Each marker is a
plain SVG of its paint, and a line of signvecs/countries/markers.tsv says
where its legend goes:

    region  characters  file  number box  [name box]

a box being `center_x,baseline,cap,max_width,series,rrggbb,skip` in the
marker's heights (series 0 to 4: FHWA B, C, D, E, E(M), the stand-ins for
the national alphabets until those are lettered). Run `python
countries.py` to (re)make them."""

from __future__ import annotations

import math
from pathlib import Path

from fontTools.pens.svgPathPen import SVGPathPen
from fontTools.pens.transformPen import TransformPen
from fontTools.ttLib import TTFont

import letters

OUT = Path.home() / "Downloads" / "osm-proc" / "signvecs" / "countries"
CJK = Path("/usr/share/fonts/adobe-source-han-sans")
SERIES = {"B": 0, "C": 1, "D": 2, "E": 3, "EM": 4}
NAMES = {**letters.NAMES, " ": "space", "-": "hyphen", ".": "period", "(": "parenleft", ")": "parenright"}

# One line per template.
LINES: list[str] = []


def width(series: str, text: str, cap: float) -> float:
    """A run's advance width, `cap` tall."""
    gs, capu = letters.font(series)
    total = 0.0
    for c in text:
        a = letters._Advance()
        gs.readGlyph(NAMES.get(c, c), a)
        total += a.width
    return total * cap / capu


def latin(series: str, text: str, cap: float, cx: float, baseline: float) -> str:
    """Path data for `text` centred on `cx`."""
    gs, capu = letters.font(series)
    s = cap / capu
    x = cx - width(series, text, cap) / 2
    out = []
    for c in text:
        name = NAMES.get(c, c)
        p = SVGPathPen(gs)
        gs[name].draw(TransformPen(p, (s, 0, 0, -s, x, baseline)))
        out.append(p.getCommands())
        a = letters._Advance()
        gs.readGlyph(name, a)
        x += a.width * s
    return " ".join(out)


_cjk: dict[str, TTFont] = {}


def hanzi(text: str, size: float, cx: float, cy: float, face: str = "CN", spacing: float = 0.0) -> str:
    """Path data for CJK `text`, its em `size`, centred on (cx, cy), its
    characters `spacing` em apart."""
    if face not in _cjk:
        _cjk[face] = TTFont(CJK / f"SourceHanSans{face}-Bold.otf")
    f = _cjk[face]
    gs, cmap, upem = f.getGlyphSet(), f.getBestCmap(), f["head"].unitsPerEm
    s = size / upem
    total = len(text) + spacing * (len(text) - 1)
    x = cx - total * size / 2
    # The ideographic em box: 0.88 above the baseline, 0.12 below.
    baseline = cy + 0.38 * size
    out = []
    for c in text:
        p = SVGPathPen(gs)
        gs[cmap[ord(c)]].draw(TransformPen(p, (s, 0, 0, -s, x, baseline)))
        out.append(p.getCommands())
        x += size * (1 + spacing)
    return " ".join(out)


def rgb(h: str) -> str:
    return f"rgb({int(h[0:2], 16)},{int(h[2:4], 16)},{int(h[4:6], 16)})"


def rrect(x: float, y: float, w: float, h: float, r: float) -> str:
    r = max(0.0, min(r, w / 2, h / 2))
    if r == 0:
        return f"M {x} {y} H {x + w} V {y + h} H {x} Z"
    return (f"M {x + r} {y} H {x + w - r} A {r} {r} 0 0 1 {x + w} {y + r} V {y + h - r} A {r} {r} 0 0 1 {x + w - r} {y + h} "
            f"H {x + r} A {r} {r} 0 0 1 {x} {y + h - r} V {y + r} A {r} {r} 0 0 1 {x + r} {y} Z")


def poly(points: list[tuple[float, float]]) -> str:
    return "M " + " L ".join(f"{x:.3f} {y:.3f}" for x, y in points) + " Z"


def inset(points: list[tuple[float, float]], d: float) -> list[tuple[float, float]]:
    """A polygon (clockwise, y down) moved in by `d`: a convex one, or one
    whose hollows are gentle beside `d`."""
    n = len(points)
    lines = []
    for i in range(n):
        (x0, y0), (x1, y1) = points[i], points[(i + 1) % n]
        dx, dy = x1 - x0, y1 - y0
        length = math.hypot(dx, dy)
        nx, ny = -dy / length, dx / length
        lines.append(((x0 + nx * d, y0 + ny * d), (dx, dy)))
    out = []
    for i in range(n):
        (p, u), (q, v) = lines[i - 1], lines[i]
        det = u[0] * v[1] - u[1] * v[0]
        if abs(det) < 1e-9 * math.hypot(*u) * math.hypot(*v):
            out.append(q)
            continue
        t = ((q[0] - p[0]) * v[1] - (q[1] - p[1]) * v[0]) / det
        out.append((p[0] + u[0] * t, p[1] + u[1] * t))
    return out


def fillet(points: list[tuple[float, float]], radii: list[float]) -> str:
    """Path data for a polygon, each corner rounded by its radius (a
    quadratic about the corner; 0 for a sharp one)."""
    n = len(points)
    out = []
    for i, (px, py) in enumerate(points):
        (ax, ay), (bx, by), r = points[i - 1], points[(i + 1) % n], radii[i]
        la, lb = math.hypot(ax - px, ay - py), math.hypot(bx - px, by - py)
        ux, uy, vx, vy = (ax - px) / la, (ay - py) / la, (bx - px) / lb, (by - py) / lb
        half = math.acos(max(-1.0, min(1.0, ux * vx + uy * vy))) / 2
        t = min(r / math.tan(half), 0.45 * la, 0.45 * lb) if r > 0 else 0.0
        enter, leave = (px + ux * t, py + uy * t), (px + vx * t, py + vy * t)
        out.append(f"{'M' if i == 0 else 'L'} {enter[0]:.3f} {enter[1]:.3f}" + (f" Q {px:.3f} {py:.3f} {leave[0]:.3f} {leave[1]:.3f}" if t else ""))
    return " ".join(out) + " Z"


def spline(points: list[tuple[float, float]], n: int = 4) -> list[tuple[float, float]]:
    """A Catmull-Rom curve through `points`, `n` steps to each span."""
    out = []
    for i in range(len(points) - 1):
        p0, p1, p2, p3 = points[max(i - 1, 0)], points[i], points[i + 1], points[min(i + 2, len(points) - 1)]
        for k in range(n):
            t = k / n
            out.append(tuple(0.5 * (2 * b + (c - a) * t + (2 * a - 5 * b + 4 * c - d) * t * t + (3 * b - a - 3 * c + d) * t ** 3) for a, b, c, d in zip(p0, p1, p2, p3)))
    return out + [points[-1]]


def circle(cx: float, cy: float, r: float) -> str:
    return f"M {cx - r} {cy} A {r} {r} 0 1 0 {cx + r} {cy} A {r} {r} 0 1 0 {cx - r} {cy} Z"


def ellipse(cx: float, cy: float, rx: float, ry: float) -> str:
    return f"M {cx - rx} {cy} A {rx} {ry} 0 1 0 {cx + rx} {cy} A {rx} {ry} 0 1 0 {cx - rx} {cy} Z"


def framed(w: float, h: float, field: str, rim: str, band: float, r_band: float, r_in: float, edge: float = 0.0, r: float | None = None) -> list[tuple[str, str]]:
    """A plate in `field` within a `band` of `rim`, the band `edge` in from
    the plate's edge (a strip of `field` outside it), its corners `r_band`
    round outside and `r_in` within; the plate's own corners `r` round
    (by default the band's, beyond the strip)."""
    r = r_band + edge if r is None else r
    layers = [(field, rrect(0, 0, w, h, r))] if edge or r != r_band else []
    e, b = edge, edge + band
    return layers + [(rim, rrect(e, e, w - 2 * e, h - 2 * e, r_band)), (field, rrect(b, b, w - 2 * b, h - 2 * b, r_in))]


def pointed(w: float, h: float, side: float, d: float, radii: tuple[float, float, float, float, float]) -> str:
    """A shield, flat topped, its sides straight down `side` and in to a
    point at the foot, moved in by `d`; its corners (top left, top right,
    right, point, left) `radii` round less `d`, the rounded point's foot at
    `h`."""
    # The point drawn sharp as far below `h` as its rounding takes back.
    foot = h
    for _ in range(3):
        slope = math.atan2(foot - side, w / 2)
        foot = h + radii[3] / math.tan(math.pi / 2 - slope) * math.sin(slope) / 2
    pts = [(0, 0), (w, 0), (w, side), (w / 2, foot), (0, side)]
    if d:
        pts = inset(pts, d)
    return fillet(pts, [max(r - d, min(r, 1.0)) if r else 0 for r in radii])


# The heraldic shield of Romania's national roads (and Moldova's
# magistrals), half its outline from the middle of its top as Commons
# draws it (RO_F39.svg, rasterized): x from the centre line, y down, in its
# height (its width 1.04). The top's arch to the ear, then from the
# shoulder (a 45° cut from the ear) down the waisted side to the point.
HERALDIC_TOP = [(0, 0.133), (0.064, 0.128), (0.114, 0.118), (0.165, 0.101), (0.216, 0.077), (0.267, 0.044), (0.317, 0)]
HERALDIC_SIDE = [(0.510, 0.197), (0.490, 0.240), (0.464, 0.291), (0.451, 0.342), (0.447, 0.392), (0.455, 0.443), (0.472, 0.494), (0.499, 0.545),
                 (0.515, 0.596), (0.520, 0.646), (0.516, 0.697), (0.500, 0.747), (0.472, 0.798), (0.444, 0.830), (0.419, 0.852), (0.394, 0.869),
                 (0.368, 0.882), (0.343, 0.891), (0.317, 0.899), (0.267, 0.904), (0.216, 0.907), (0.165, 0.916), (0.115, 0.932), (0.064, 0.955), (0, 1.0)]


def heraldic(w: float, h: float, d: float = 0.0) -> str:
    """The heraldic shield `w` by `h`, moved in by `d`: the measured points
    moved in, then a curve through them."""
    s = w / 1.04
    top = [(w / 2 + x * s, y * h) for x, y in HERALDIC_TOP]
    side = [(w / 2 + x * s, y * h) for x, y in HERALDIC_SIDE]
    if d:
        whole = inset(top + side + [(w - x, y) for x, y in reversed(side[:-1])] + [(w - x, y) for x, y in reversed(top[1:])], d)
        top, side = whole[:len(top)], whole[len(top):len(top) + len(side)]
    right = spline(top) + spline(side)
    return poly(right + [(w - x, y) for x, y in reversed(right[1:-1])])


# The national alphabets of the plates sized by their legends (France's
# L4, Spain's Carretera, Poland's Drogowskaz, Turkey's KGM series) are
# narrower than Series D: Series C stands in.
NARROW = "C"


def box(cx, baseline, cap, max_width, series, color, h, skip=0) -> str:
    return f"{cx / h:.4f},{baseline / h:.4f},{cap / h:.4f},{max_width / h:.4f},{SERIES[series]},{color},{skip}"


def write(region: str, chars: int, name: str, w: float, h: float, layers: list[tuple[str, str]], number: str, word: str | None = None):
    """A marker `w` by `h`: its layers (colour, path data) bottom up."""
    body = "\n".join(f'<path fill="{rgb(c)}" d="{d}"/>' for c, d in layers)
    svg = f'<svg xmlns="http://www.w3.org/2000/svg" viewBox="0 0 {w:.3f} {h:.3f}" width="{w * 4:.1f}" height="{h * 4:.1f}">\n{body}\n</svg>\n'
    path = OUT / name
    path.parent.mkdir(parents=True, exist_ok=True)
    path.write_text(svg)
    LINES.append("\t".join([region, str(chars), f"countries/{name}", number] + ([word] if word else [])))


# Australia: AS 1742.15:2019 as the states' supplements give it (VicRoads,
# TMR's Q-series, MRWA's layout guidelines); colours the fills of TMR's
# vector drawings.
AU_GREEN, AU_YELLOW, AU_BLUE, AU_BLACK, WHITE = "1E5B35", "FFF200", "2E3092", "231F20", "FFFFFF"


def au_alphanumeric():
    """The free-standing alphanumeric marker (G8-11-2, Victoria's
    G8-V11-2, A size): green, a white border 0.15 of the legend's height
    (140 mm) inside a green edge strip of 0.10, corners 75 mm round;
    700 wide for up to two digits after the letter, 900 for three;
    fluorescent yellow Series E(M) capitals, centred."""
    h, cap, b, es, r = 400.0, 140.0, 21.0, 14.0, 75.0
    for chars, w in [(3, 700.0), (4, 900.0)]:
        layers = [(AU_GREEN, rrect(0, 0, w, h, r)), (WHITE, rrect(es, es, w - 2 * es, h - 2 * es, r - es)),
                  (AU_GREEN, rrect(es + b, es + b, w - 2 * (es + b), h - 2 * (es + b), r - es - b))]
        for region in ["AU:M", "AU:A", "AU:B", "AU:C"]:
            write(region, chars, f"AU/alphanumeric-{chars}.svg", w, h, layers, box(w / 2, h / 2 + cap / 2, cap, w - 2 * (es + b) - 60, "EM", AU_YELLOW, h))


def au_shield(inset_by: float, w: float = 310.0, h: float = 360.0) -> str:
    """AS 1743's route shield (G8-1-1), as NZTA dimensions it for its
    urban route marker (310 by 360): straight sides, a flat top with its
    corners 40 round, a shallow V from 64 above the point, 65 round where
    it meets the sides and 15 at the point; moved in by `inset_by`."""
    d = inset_by
    x0, x1, y0 = d, w - d, d
    point = h - d
    side = h - 64.0
    r = max(40.0 - d, 1.0)
    # The V's halves, each from the side to the point, rounded at both.
    return (f"M {x0 + r} {y0} H {x1 - r} A {r} {r} 0 0 1 {x1} {y0 + r} V {side - 20} "
            f"Q {x1} {side} {x1 - 30} {side + 8} L {w / 2 + 6} {point - 1.5} Q {w / 2} {point} {w / 2 - 6} {point - 1.5} "
            f"L {x0 + 30} {side + 8} Q {x0} {side} {x0} {side - 20} V {y0 + r} A {r} {r} 0 0 1 {x0 + r} {y0} Z")


def au_shields():
    """The shield systems the states keep: the National Route marker
    (white, black border and Series E numerals 180 high from 71 below the
    top), the State Route's (blue, white) on the same outline, and the
    National Highway's (green, yellow, NATIONAL across its top: no
    dimensions found, so laid out as the others)."""
    w, h = 310.0, 360.0
    for region, field, rim, ink in [("AU:NR", WHITE, AU_BLACK, AU_BLACK), ("AU:S", AU_BLUE, WHITE, WHITE), ("AU:VIC:S", AU_BLUE, WHITE, WHITE), ("NZ:UR", WHITE, AU_BLACK, AU_BLACK)]:
        for chars in [2, 3]:
            layers = [(WHITE if field != WHITE else WHITE, au_shield(0)), (rim, au_shield(12)), (field, au_shield(24))]
            if field != WHITE:
                layers = [(field, au_shield(0)), (rim, au_shield(12)), (field, au_shield(24))]
            series = "E" if chars < 3 else "D"
            write(region, chars, f"AU/{region.replace(':', '-')}-{chars}.svg", w, h, layers, box(w / 2, 71 + 180, 180, w - 2 * 24 - 30, series, ink, h))
    for chars in [2, 3]:
        layers = [(AU_GREEN, au_shield(0)), (AU_YELLOW, au_shield(12)), (AU_GREEN, au_shield(24)), (AU_YELLOW, latin("D", "NATIONAL", 34, w / 2, 40 + 34))]
        write("AU:NH", chars, f"AU/NH-{chars}.svg", w, h, layers, box(w / 2, 110 + 160, 160, w - 2 * 24 - 30, "E" if chars < 3 else "D", AU_YELLOW, h))


def au_metroad():
    """The Metroad's hexagon (G8-209), blue, a white border, white
    numerals: no dimensions found, its proportions as signs show it."""
    w, h = 420.0, 360.0
    pts = [(w * 0.22, 0), (w * 0.78, 0), (w, h / 2), (w * 0.78, h), (w * 0.22, h), (0, h / 2)]
    layers = [(AU_BLUE, poly(pts)), (WHITE, poly(inset(pts, 12))), (AU_BLUE, poly(inset(pts, 24)))]
    write("AU:MR", 2, "AU/MR.svg", w, h, layers, box(w / 2, h / 2 + 90, 180, w * 0.6, "E", WHITE, h))


# New Zealand: MOTSAM Part 1 §7.8 (Figs 7.8.1 and 7.8.2), the state highway
# shield, 390 square: a flat top 307 wide, its sides arcs of 257 about
# points 62 either side of the centre line and 140 below the top, crossing
# at the foot; a white border 15; Series D numerals 200 high for one
# digit (top at 63), 150 for two (top at 75).
NZ_RED = "BA312B"


def nz_state_highway():
    w = h = 390.0
    c = w / 2

    def outline(d: float) -> str:
        r = 257.0 - d
        # Where each arc meets the top (y = d) and the foot.
        def at_top(sign: int) -> float:
            dy = 140.0 - d
            return c + sign * 62.0 - sign * math.sqrt(r * r - dy * dy)
        left, right = at_top(1), at_top(-1)
        foot = 140.0 + math.sqrt(r * r - 62.0 ** 2)
        return f"M {left:.3f} {d} H {right:.3f} A {r} {r} 0 0 1 {c} {foot:.3f} A {r} {r} 0 0 1 {left:.3f} {d} Z"

    layers = [(WHITE, outline(0)), (NZ_RED, outline(15))]
    write("NZ:SH", 1, "NZ/SH-1.svg", w, h, layers, box(c, 63 + 200, 200, 230, "D", WHITE, h))
    write("NZ:SH", 3, "NZ/SH-2.svg", w, h, layers, box(c, 75 + 150, 150, 270, "D", WHITE, h))


# South Africa: SARTSM Vol 4 §4.3.12–4.3.16, the urban confirmation
# markers: green within a white border 20, the route's letter yellow over
# its yellow numerals (DIN 1451 B; Series D here), without a cardinal
# letter. Colours from the manual's CIE boxes.
ZA_GREEN, ZA_YELLOW = "00704D", "FFB700"


def south_africa():
    # The national route's pentagon, 720 by 600, point up: its sides' corners
    # 240 below the top, its foot 480 wide.
    w, h = 720.0, 600.0
    pts = [(w / 2, 0), (w, 240), (w - 120, h), (120, h), (0, 240)]
    layers = [(WHITE, poly(pts)), (ZA_GREEN, poly(inset(pts, 20))), (ZA_YELLOW, latin("D", "N", 112, w / 2, 93 + 112))]
    write("ZA:N", 3, "ZA/N.svg", w, h, layers, box(w / 2, 250 + 280, 280, 440, "D", ZA_YELLOW, h, skip=1))
    # The provincial route's diamond, a 600 square on its point.
    s = 600.0 * math.sqrt(2)
    pts = [(s / 2, 0), (s, s / 2), (s / 2, s), (0, s / 2)]
    layers = [(WHITE, poly(pts)), (ZA_GREEN, poly(inset(pts, 20))), (ZA_YELLOW, latin("D", "R", 112, s / 2, 132 + 112))]
    write("ZA:R2", 3, "ZA/R2.svg", s, s, layers, box(s / 2, 284 + 280, 280, 420, "D", ZA_YELLOW, s, skip=1))
    # The regional route's rectangle, 700 by 600, corners 60 round.
    w, h = 700.0, 600.0
    layers = [(WHITE, rrect(0, 0, w, h, 60)), (ZA_GREEN, rrect(20, 20, w - 40, h - 40, 40)), (ZA_YELLOW, latin("D", "R", 112, w / 2, 70 + 112))]
    write("ZA:R3", 4, "ZA/R3.svg", w, h, layers, box(w / 2, 240 + 280, 280, 600, "D", ZA_YELLOW, h, skip=1))
    # The metropolitan route's upright one, 400 by 600: its letter over
    # 210 numerals, the pair centred where the cardinal letter is left out.
    w, h = 400.0, 600.0
    layers = [(WHITE, rrect(0, 0, w, h, 60)), (ZA_GREEN, rrect(20, 20, w - 40, h - 40, 40)), (ZA_YELLOW, latin("D", "M", 112, w / 2, 124 + 112))]
    write("ZA:M", 4, "ZA/M.svg", w, h, layers, box(w / 2, 266 + 210, 210, 330, "D", ZA_YELLOW, h, skip=1))


# Malaysia: JKR Arahan Teknik (Jalan) 2B/85 (2019), Figs 7a–7c: one
# yellow hexagon for federal, state and expressway routes, pointed top and
# bottom, 700 wide and 525 high, its sides 350; a black border and
# numerals 300 high, condensed for three and four characters.
MY_YELLOW = "FFCC00"


def malaysia():
    w, h = 700.0, 525.0
    pts = [(0, 87.5), (w / 2, 0), (w, 87.5), (w, 437.5), (w / 2, h), (0, 437.5)]
    layers = [(MY_YELLOW, poly(pts)), ("000000", poly(inset(pts, 6))), (MY_YELLOW, poly(inset(pts, 18)))]
    for region in ["MY:F", "MY:S", "MY:E"]:
        write(region, 4, "MY/route.svg", w, h, layers, box(w / 2, h / 2 + 150, 300, 560, "E", "000000", h))


# The Philippines: DPWH's Road Signs and Pavement Markings Manual (2012),
# its route markers as redrawn on Commons (the manual's page A78 wasn't
# reached): a shield 0.892 of its height wide, its top corners 0.116
# round, its sides straight to 0.737 and then in to a point; a white
# margin 0.035 and a black border 0.034; black numerals 0.57 high.
def ph_shield(d: float, w: float, h: float) -> str:
    r = max(0.116 * h - d, 1.0)
    side = 0.737 * h
    x0, x1, y0 = d, w - d, d
    point = h - d * 1.6
    return f"M {x0 + r} {y0} H {x1 - r} A {r} {r} 0 0 1 {x1} {y0 + r} V {side} L {w / 2} {point} L {x0} {side} V {y0 + r} A {r} {r} 0 0 1 {x0 + r} {y0} Z"


def philippines():
    h = 600.0
    w = 0.892 * h
    for region, field in [("PH:N1", WHITE), ("PH:N2", WHITE), ("PH:N3", WHITE), ("PH:E", "FEDD00")]:
        layers = [(field, ph_shield(0, w, h)), ("000000", ph_shield(0.035 * h, w, h)), (field, ph_shield(0.069 * h, w, h))]
        write(region, 3, f"PH/{region.replace(':', '-')}.svg", w, h, layers, box(w / 2, 0.12 * h + 0.5 * h, 0.5 * h, w * 0.78, "D", "000000", h))


# Indonesia: Permenhub PM 13/2014, drawing 10b–e (vector, measured): a
# white hexagon pointed left and right, its height 0.903 of its width, a
# header band in its class's colour lettered white, black numerals.
ID_RED, ID_BLUE = "C8102E", "0050A0"


def indonesia():
    w = 1000.0
    h = 0.903 * w
    pts = [(0.25 * w, 0), (0.75 * w, 0), (w, h / 2), (0.75 * w, h), (0.25 * w, h), (0, h / 2)]
    for region, color, word in [("ID:N", ID_RED, "NASIONAL"), ("ID:P", ID_BLUE, "PROVINSI"), ("ID:K", "000000", "KABUPATEN")]:
        # The header, a trapezoid along the upper edges.
        t0, t1 = 0.02 * h, 0.22 * h
        slope = (0.25 * w) / (h / 2)
        header = [(0.25 * w + 0.01 * w, t0), (0.75 * w - 0.01 * w, t0), (0.75 * w + slope * t1 - 0.02 * w, t1), (0.25 * w - slope * t1 + 0.02 * w, t1)]
        layers = [("000000", poly(pts)), (WHITE, poly(inset(pts, 3))), (color, poly(header)), (WHITE, latin("D", word, 0.114 * h, w / 2, (t0 + t1) / 2 + 0.057 * h))]
        write(region, 3, f"ID/{region.replace(':', '-')}.svg", w, h, layers, box(w / 2, 0.775 * h, 0.414 * h, 0.73 * w, "D", "000000", h))


# China: GB 5768.2-2022, Fig. 3 and Table C.1. An expressway's marker:
# green, a white border, a band at its top (国家高速 white on red, a
# province's "苏高速" black on yellow) over its white number; 100 by 100
# for one digit, 125 for two, 170 for four. A road's: red, yellow or
# white, its legend 1/1.93 of its height, 3.85 legends wide.
CN_GREEN, CN_RED, CN_YELLOW, CN_BLUE = "006B45", "D7262C", "F5D400", "1F4E9A"


def china():
    h = 100.0
    for chars, w in [(2, 100.0), (3, 125.0), (5, 170.0)]:
        def plate(band: str, ink: str, word: str) -> list[tuple[str, str]]:
            b = 2.9
            return [(WHITE, rrect(0, 0, w, h, 11.5)), (CN_GREEN, rrect(b, b, w - 2 * b, h - 2 * b, 8.7)),
                    (band, f"M {b + 8.7} {b} H {w - b - 8.7} A 8.7 8.7 0 0 1 {w - b} {b + 8.7} V {b + 20} H {b} V {b + 8.7} A 8.7 8.7 0 0 1 {b + 8.7} {b} Z"),
                    (ink, hanzi(word, 10, w / 2, b + 10, spacing=0.6 if len(word) < 4 else 0.25))]
        number = box(w / 2, 36.9 + 45, 45, w - 16, "D", WHITE, h)
        write("CN:G", chars, f"CN/G-{chars}.svg", w, h, plate(CN_RED, WHITE, "国家高速"), number)
        for code, abbr in CN_PROVINCES.items():
            write(f"CN:S:{code}", chars, f"CN/S-{code}-{chars}.svg", w, h, plate(CN_YELLOW, "000000", f"{abbr}高速"), number)
    legend = 50.0
    h, w = 1.93 * legend, 3.85 * legend
    for region, field, ink in [("CN:GR", CN_RED, WHITE), ("CN:SR", CN_YELLOW, "000000"), ("CN:X", WHITE, "000000")]:
        layers = [(field, rrect(0, 0, w, h, 0.37 * legend)), (ink, rrect(0.1 * legend, 0.1 * legend, w - 0.2 * legend, h - 0.2 * legend, 0.29 * legend)),
                  (field, rrect(0.19 * legend, 0.19 * legend, w - 0.38 * legend, h - 0.38 * legend, 0.19 * legend))]
        write(region, 4, f"CN/{region.replace(':', '-')}.svg", w, h, layers, box(w / 2, h / 2 + legend / 2, legend, w - 0.6 * legend, "D", ink, h))


CN_PROVINCES = {
    "BJ": "京", "TJ": "津", "HE": "冀", "SX": "晋", "NM": "蒙", "LN": "辽", "JL": "吉", "HL": "黑", "SH": "沪", "JS": "苏", "ZJ": "浙",
    "AH": "皖", "FJ": "闽", "JX": "赣", "SD": "鲁", "HA": "豫", "HB": "鄂", "HN": "湘", "GD": "粤", "GX": "桂", "HI": "琼", "CQ": "渝",
    "SC": "川", "GZ": "贵", "YN": "云", "XZ": "藏", "SN": "陕", "GS": "甘", "QH": "青", "NX": "宁", "XJ": "新",
}


# Hong Kong: TPDM Vol 3, Diagram 3.5.7.1, the strategic route shield, in
# stroke widths: yellow, no border, flat topped, its short sides down to
# arcs meeting at the foot; black numerals 5.6 high on a baseline at 7.
HK_YELLOW = "FFD400"


def hong_kong():
    # One digit: 9 by 9, its sides to 3.19, arcs of 6 about (6, 3.19) and
    # (3, 3.19) meeting at (4.5, 9).
    w = h = 9.0
    d = "M 0 0 H 9 V 3.19 A 6 6 0 0 1 4.5 9 A 6 6 0 0 1 0 3.19 Z"
    write("HK:R", 1, "HK/route-1.svg", w, h, [(HK_YELLOW, d)], box(4.5, 7.0, 5.6, 6.6, "E", "000000", h))
    # Two: 12 by 9, its sides to 3.70, its foot's arcs of 9 about (7.5,
    # 0.13) and (4.5, 0.13).
    w = 12.0
    d = "M 0 0 H 12 V 3.70 A 9 9 0 0 1 6 9 A 9 9 0 0 1 0 3.70 Z"
    write("HK:R", 2, "HK/route-2.svg", w, h, [(HK_YELLOW, d)], box(6.0, 6.5, 5.6, 9.4, "E", "000000", h))


# Taiwan: the Freeway Bureau's standard drawings (FT-6-1, cm). The
# freeway's plum blossom: five petals, their centres 22 from its own, a
# white field (petals of 14 about a disc) within a green border 9; black
# numerals 32 high on its middle. The provincial highway's shield, 73 by
# 76: its top's corners 12 round, its sides arcs of 77 to its foot; white,
# blue and white edges of 2.3, 1.5 and 2.3 about its blue field (red for
# the expressways, 61 to 88), white numerals 35 high (31 for two).
TW_GREEN, TW_BLUE, TW_RED = "00873C", "003366", "E2231A"


def taiwan():
    c, cy = 44.0, 45.0

    def blossom(r: float, core: float) -> str:
        out = [circle(c, cy, core)]
        for k in range(5):
            a = math.radians(72 * k)
            out.append(circle(c + 22 * math.sin(a), cy - 22 * math.cos(a), r))
        return " ".join(out)

    w, h = 88.0, 86.0
    layers = [(TW_GREEN, blossom(23, 30)), (WHITE, blossom(14, 22))]
    write("TW:F", 2, "TW/freeway.svg", w, h, layers, box(c, cy + 16, 32, 56, "D", "000000", h))

    w, h = 73.0, 76.0

    def shield(d: float) -> str:
        r = 12.0 - d
        return (f"M {d + r} {d} H {w - d - r} A {r} {r} 0 0 1 {w - d} {d + r} "
                f"A {77 - d} {77 - d} 0 0 1 {w / 2} {h - d} A {77 - d} {77 - d} 0 0 1 {d} {d + r} A {r} {r} 0 0 1 {d + r} {d} Z")

    for region, field in [("TW:P", TW_BLUE), ("TW:E", TW_RED)]:
        layers = [(WHITE, shield(0)), (field, shield(2.3)), (WHITE, shield(3.8)), (field, shield(6.1))]
        write(region, 1, f"TW/{region[3:]}-1.svg", w, h, layers, box(w / 2, 14 + 35, 35, 40, "D", WHITE, h))
        write(region, 3, f"TW/{region[3:]}-2.svg", w, h, layers, box(w / 2, 16 + 31, 31, 52, "D", WHITE, h))
    # County and city roads: a white square, a black border, 60 by 60 with
    # numerals 24 high.
    w = h = 60.0
    layers = [(WHITE, rrect(0, 0, w, h, 3)), ("000000", rrect(1.5, 1.5, w - 3, h - 3, 2)), (WHITE, rrect(4.5, 4.5, w - 9, h - 9, 1))]
    write("TW:C", 3, "TW/C.svg", w, h, layers, box(w / 2, 30 + 12, 24, 42, "D", "000000", h))
    # A branch ("108甲", 指3.2): the rectangle half as wide again, the
    # branch's character beside the numerals.
    w = 90.0
    layers = [(WHITE, rrect(0, 0, w, h, 3)), ("000000", rrect(1.5, 1.5, w - 3, h - 3, 2)), (WHITE, rrect(4.5, 4.5, w - 9, h - 9, 1))]
    write("TW:C", 4, "TW/C-branch.svg", w, h, layers, box(w / 2, 30 + 12, 24, 72, "D", "000000", h))


# Korea: 도로표지규칙 별표 3 and the 2023 지침, in H, the Hangul's height:
# the expressway's shield, red over blue, 1.89H square, a white bar under
# its red top (0.483H) and white numerals 0.8H; the national road's blue
# oval, 2.1H by 1.4H, a white ring, white numerals 0.9H; the local road's
# yellow rectangle, 1.26H high, blue numerals.
KR_BLUE, KR_RED, KR_YELLOW = "00569B", "CE0014", "EDA600"


def korea():
    H = 100.0
    w = h = 1.89 * H

    def shield(d: float) -> list[tuple[float, float]]:
        """The Interstate's outline, as Korea's copies it: its top two
        shallow arches, its sides swelling to a rounded point; moved in by
        `d`, roughly."""
        def bez(p0, p1, p2, p3, n=24):
            return [((1 - t) ** 3 * p0[0] + 3 * (1 - t) ** 2 * t * p1[0] + 3 * (1 - t) * t * t * p2[0] + t ** 3 * p3[0],
                     (1 - t) ** 3 * p0[1] + 3 * (1 - t) ** 2 * t * p1[1] + 3 * (1 - t) * t * t * p2[1] + t ** 3 * p3[1]) for t in (i / n for i in range(n))]
        x0, x1, top, mid, foot = d, w - d, 0.10 * h + d, 0.16 * h + d, h - d
        out = bez((x0, top), (w * 0.2, d), (w * 0.35, d), (w / 2, mid))
        out += bez((w / 2, mid), (w * 0.65, d), (w * 0.8, d), (x1, top))
        out += bez((x1, top), (x1, 0.6 * h), (w * 0.8, 0.85 * h), (w / 2, foot))
        out += bez((w / 2, foot), (w * 0.2, 0.85 * h), (x0, 0.6 * h), (x0, top))
        return out

    o = 0.115 * H * 0.5
    red, bar = 0.483 * H, 0.598 * H
    layers = [(WHITE, poly(shield(0))), (KR_BLUE, poly(shield(o))), (KR_RED, poly(slab(shield(o), 0, red))), (WHITE, poly(slab(shield(o), red, bar)))]
    write("KR:E", 3, "KR/expressway.svg", w, h, layers, box(w / 2, bar + 0.1 * H + 0.75 * H, 0.75 * H, w * 0.66, "D", WHITE, h))
    w, h = 2.1 * H, 1.4 * H
    layers = [(WHITE, ellipse(w / 2, h / 2, w / 2, h / 2)), (KR_BLUE, ellipse(w / 2, h / 2, w / 2 - 6, h / 2 - 6)), (WHITE, ellipse(w / 2, h / 2, w / 2 - 12, h / 2 - 12)),
              (KR_BLUE, ellipse(w / 2, h / 2, w / 2 - 18, h / 2 - 18))]
    write("KR:N", 3, "KR/national.svg", w, h, layers, box(w / 2, h / 2 + 0.45 * H, 0.9 * H, w * 0.68, "D", WHITE, h))
    h = 1.26 * H
    for chars, w in [(2, 1.57 * H), (3, 1.9 * H)]:
        layers = [(WHITE, rrect(0, 0, w, h, 10)), (KR_YELLOW, rrect(6, 6, w - 12, h - 12, 6))]
        write("KR:L", chars, f"KR/local-{chars}.svg", w, h, layers, box(w / 2, h / 2 + 0.4 * H, 0.8 * H, w - 30, "D", KR_BLUE, h))


def slab(points: list[tuple[float, float]], y0: float, y1: float) -> list[tuple[float, float]]:
    """A polygon clipped to the band between y0 and y1 (y down)."""
    def clip(pts, inside, cut):
        out = []
        for i, p in enumerate(pts):
            q = pts[i - 1]
            if inside(p):
                if not inside(q):
                    out.append(cut(q, p))
                out.append(p)
            elif inside(q):
                out.append(cut(q, p))
        return out

    def at(y):
        return lambda a, b: (a[0] + (b[0] - a[0]) * (y - a[1]) / (b[1] - a[1]), y)

    return clip(clip(points, lambda p: p[1] >= y0, at(y0)), lambda p: p[1] <= y1, at(y1))


# Britain: TSM Chapter 7 (Fig 3-9), the route number patch in stroke
# widths: 9.5 tall (a white bordered one 10.5), the tile's 1.5 above its
# capitals' tile, flush below, 1 either side, corners 1 round; capitals
# 5.6 on a baseline 2 above the tile's foot. Motorways white on blue,
# primary routes yellow on green, other A and B roads black on white.
GB_BLUE, GB_GREEN, GB_YELLOW = "0072BB", "00633A", "FFD500"


def britain():
    for chars, sample in [(2, "M6"), (3, "A38"), (4, "A470"), (5, "A4232"), (6, "A1(M)X")]:
        tw = width("E", sample, 5.6) + 2.0
        for region, field, ink, rim in [("GB:M", GB_BLUE, WHITE, None), ("GB:AP", GB_GREEN, GB_YELLOW, None), ("GB:A", WHITE, "000000", "000000"), ("GB:B", WHITE, "000000", "000000")]:
            h = 10.5 if rim else 9.5
            w = tw + (1.0 if rim else 0.0)
            layers = [(field, rrect(0, 0, w, h, 1.5 if rim else 1.0))]
            if rim:
                layers = [(rim, rrect(0, 0, w, h, 1.5)), (field, rrect(0.5, 0.5, w - 1, h - 1, 1.0))]
            base = h - (0.5 if rim else 0) - 2.0
            write(region, chars, f"GB/{region[3:]}-{chars}.svg", w, h, layers, box(w / 2, base, 5.6, tw - 1.6, "E", ink, h))


# France: IISR 5e partie art. 99-4, the cartouches (E40), as drawn: a
# capital height Hc, margins of a quarter of it about the legend, so
# 1.5 Hc tall, corners 0.2 Hc round, no border; the letter and number
# half Hc apart.
FR_RED, FR_YELLOW, FR_GREEN, FR_CYAN = "E41F12", "FFCF00", "009353", "0099CC"


def france():
    hc = 10.0
    h = 1.5 * hc
    for chars, sample in [(3, "A 6"), (4, "N 89"), (5, "D 906"), (6, "D 1006")]:
        w = width(NARROW, sample, hc) + 0.5 * hc
        for region, field, ink in [("FR:A", FR_RED, WHITE), ("FR:N", FR_RED, WHITE), ("FR:D", FR_YELLOW, "000000"), ("FR:C", WHITE, "000000"), ("FR:M", FR_CYAN, WHITE), ("FR:E", FR_GREEN, WHITE)]:
            write(region, chars, f"FR/{region[3:]}-{chars}.svg", w, h, [(field, rrect(0, 0, w, h, 0.2 * hc))], box(w / 2, h / 2 + hc / 2, hc, w - 0.4 * hc, NARROW, ink, h))


# Germany: the marker of an Autobahn (Z 405), 600 by 360: a white plate,
# a blue hexagon within it 20 in at its sides and 15 at its points, its
# top and foot rising to them, the sides 250 high; white numerals 200
# high. A Bundesstraße's (Z 401), 380 by 250, corners 40: a yellow rim
# 10 outside a black band 15, black numerals 140. A European route's (Z
# 410): green, a white rim 22, white "E 45" 200 high. Dimensions after
# RWBA drawings as Commons has them (RWB itself isn't public).
DE_BLUE, DE_YELLOW, DE_GREEN = "154889", "F0C900", "008754"


def germany():
    for chars, w in [(2, 600.0), (3, 680.0)]:
        h = 360.0
        hexagon = [(20, 55), (w / 2, 15), (w - 20, 55), (w - 20, 305), (w / 2, 345), (20, 305)]
        layers = [(WHITE, rrect(0, 0, w, h, 36)), (DE_BLUE, poly(hexagon))]
        write("DE:A", chars, f"DE/A-{chars}.svg", w, h, layers, box(w / 2, h / 2 + 100, 200, w - 120, "D", WHITE, h))
    for chars, w in [(2, 380.0), (3, 450.0)]:
        h = 250.0
        layers = [(DE_YELLOW, rrect(0, 0, w, h, 40)), ("000000", rrect(10, 10, w - 20, h - 20, 30)), (DE_YELLOW, rrect(25, 25, w - 50, h - 50, 15))]
        write("DE:B", chars, f"DE/B-{chars}.svg", w, h, layers, box(w / 2, h / 2 + 70, 140, w - 90, "D", "000000", h))
    for chars, w in [(4, 600.0), (5, 720.0)]:
        h = 360.0
        layers = [(DE_GREEN, rrect(0, 0, w, h, 36)), (WHITE, rrect(8, 8, w - 16, h - 16, 30)), (DE_GREEN, rrect(30, 30, w - 60, h - 60, 12))]
        write("DE:E", chars, f"DE/E-{chars}.svg", w, h, layers, box(w / 2, h / 2 + 100, 200, w - 100, "D", WHITE, h))


# Italy: DPR 495/1992 art. 129, figs II.256–260, Tabella II.6 and II.20.
# The autostrada's twelve-sided green shield, a white border 1.0 in from
# a green margin 0.5 (at 60); "A 25" 0.385 of its height. The
# rectangles' as tall as half their length, their border 1.5 % of it, the
# margin half that, corners 6 %: E routes green, statali and regionali
# blue, provinciali blue, comunali white with black.
IT_GREEN, IT_BLUE = "009366", "005EBB"


def italy():
    s = 60.0
    unit = [(0.5, 0), (0.875, 0.0625), (0.9375, 0.125), (1, 0.5), (0.9375, 0.875), (0.875, 0.9375), (0.5, 1), (0.125, 0.9375), (0.0625, 0.875), (0, 0.5), (0.0625, 0.125), (0.125, 0.0625)]
    pts = [(x * s, y * s) for x, y in unit]
    layers = [(IT_GREEN, poly(pts)), (WHITE, poly(inset(pts, 0.5))), (IT_GREEN, poly(inset(pts, 1.5)))]
    for chars in [3, 4]:
        write("IT:A", chars, f"IT/A-{chars}.svg", s, s, layers, box(s / 2, s / 2 + 0.385 * s / 2, 0.385 * s, 0.75 * s, "D", WHITE, s))
    for chars, length in [(4, 100.0), (6, 120.0)]:
        h = length / 2
        b, gap, r = 0.015 * length, 0.0075 * length, 0.06 * length
        for region, field, rim, ink, cap in [("IT:E", IT_GREEN, WHITE, WHITE, 0.51), ("IT:SS", IT_BLUE, WHITE, WHITE, 0.52), ("IT:SR", IT_BLUE, WHITE, WHITE, 0.52),
                                             ("IT:SP", IT_BLUE, WHITE, WHITE, 0.6), ("IT:RA", IT_GREEN, WHITE, WHITE, 0.52), ("IT:SC", WHITE, "000000", "000000", 0.52)]:
            layers = [(field, rrect(0, 0, length, h, r)), (rim, rrect(gap, gap, length - 2 * gap, h - 2 * gap, r - gap)),
                      (field, rrect(gap + b, gap + b, length - 2 * (gap + b), h - 2 * (gap + b), r - gap - b))]
            write(region, chars, f"IT/{region[3:]}-{chars}.svg", length, h, layers, box(length / 2, h / 2 + cap * h / 2, cap * h, length * 0.84, "C" if region == "IT:SP" else "D", ink, h))


# Spain: Norma 8.1-IC (2014) and the 2025 catalogue, the cajetines: square
# cornered, no border, the legend H with H/4 above and below and 0.36 H
# either side; in their network's colour.
ES = {"ES:blue": ("0055A4", WHITE), "ES:red": ("D52B1E", WHITE), "ES:orange": ("F39200", "000000"), "ES:green": ("007A3D", WHITE),
      "ES:yellow": ("FFD500", "000000"), "ES:brown": ("7A4A1E", WHITE), "ES:E": ("007A3D", WHITE)}


def spain():
    hc = 10.0
    h = 1.5 * hc
    for chars, sample in [(3, "A-7"), (4, "A-66"), (5, "N-340"), (6, "BV-211"), (7, "GIV-630"), (8, "GIV-6303")]:
        w = width(NARROW, sample, hc) + 0.72 * hc
        for region, (field, ink) in ES.items():
            write(region, chars, f"ES/{region[3:]}-{chars}.svg", w, h, [(field, rrect(0, 0, w, h, 0))], box(w / 2, h / 2 + hc / 2, hc, w - 0.5 * hc, NARROW, ink, h))


# India: IRC:2-1968 Plate 2 (the NH marker), as MoRTH's 2023 guidelines
# keep it: a canary yellow shield, its black border 12 in from the plate's
# edge 10 at the sides and 25 at the top (to a small crown), straight
# sides 360 long and a round foot; "NH" 1/6 of the plate's height over the
# numerals' 1/3, in black. The expressways' white on blue, the states'
# white on green, the same.
IN_YELLOW, IN_BLUE, IN_GREEN = "E6C200", "0A3D9A", "00703C"


def india():
    w, h = 450.0, 600.0

    def shield(d: float) -> str:
        x0, x1, top = 10 + d, w - 10 - d, 25 + d
        side = 25 + 360
        return (f"M {x0} {top + 20} L {w / 2 - 30} {top + 20} L {w / 2} {top - 12 + d * 0.5} L {w / 2 + 30} {top + 20} L {x1} {top + 20} "
                f"V {side} A {(x1 - x0) / 2} {h - 15 - d - side} 0 0 1 {x0} {side} Z")

    for region, field, ink, word in [("IN:NH", IN_YELLOW, "000000", "NH"), ("IN:NE", IN_BLUE, WHITE, "NE"), ("IN:SH", IN_GREEN, WHITE, "SH")]:
        layers = [(field, rrect(0, 0, w, h, 12)), (ink, shield(0)), (field, shield(12)), (ink, latin("D", word, 100, w / 2, 150 + 100 / 2 + 25))]
        for chars in [4, 6]:
            write(region, chars, f"IN/{region[3:]}-{chars}.svg", w, h, layers, box(w / 2, 300 + 200, 200, 330, "D", ink, h, skip=2))


# Pakistan: no dimensioned drawing published; the motorways' marker as
# signs show it, a green bowl (flat top, round foot) outlined white,
# "M-2" white; the national highways' a plate, "N-5" black on white.
def pakistan():
    w, h = 500.0, 400.0
    bowl = lambda d: f"M {d} {d} H {w - d} V {h * 0.45} A {w / 2 - d} {h * 0.55 - d} 0 0 1 {d} {h * 0.45} Z"
    write("PK:M", 4, "PK/M.svg", w, h, [(WHITE, bowl(0)), ("00703C", bowl(14))], box(w / 2, h * 0.42 + 80, 160, w - 120, "D", WHITE, h))
    write("PK:N", 4, "PK/N.svg", w, h * 0.6, [("000000", rrect(0, 0, w, h * 0.6, 20)), (WHITE, rrect(12, 12, w - 24, h * 0.6 - 24, 10))],
          box(w / 2, h * 0.3 + 70, 140, w - 80, "D", "000000", h * 0.6))


# Thailand: DOH sign standard (2561) vol. 1, the national highway marker
# น.19: a white square, corners 0.2 of its side round, a black border
# side/37.5 set 0.02 in, black numerals 25/60 of its side (Series D for
# two digits, B for three and four, 20/60) under the Garuda (12.5/60,
# whose drawing isn't public: left out). Motorways' green, a white border
# side/30 at the edge.
def thailand():
    a = 600.0
    layers = [(WHITE, rrect(0, 0, a, a, 0.2 * a)), ("000000", rrect(0.02 * a, 0.02 * a, a - 0.04 * a, a - 0.04 * a, 0.18 * a)),
              (WHITE, rrect(0.02 * a + a / 37.5, 0.02 * a + a / 37.5, a - 0.04 * a - 2 * a / 37.5, a - 0.04 * a - 2 * a / 37.5, 0.17 * a))]
    write("TH:N", 2, "TH/N-2.svg", a, a, layers, box(a / 2, 0.42 * a + 250, 250, 0.8 * a, "D", "000000", a))
    write("TH:N", 4, "TH/N-4.svg", a, a, layers, box(a / 2, 0.46 * a + 200, 200, 0.84 * a, "B", "000000", a))
    layers = [(WHITE, rrect(0, 0, a, a, 0.2 * a)), ("00703C", rrect(a / 30, a / 30, a - a / 15, a - a / 15, 0.2 * a - a / 30))]
    write("TH:M", 2, "TH/M-2.svg", a, a, layers, box(a / 2, a / 2 + 125, 250, 0.8 * a, "D", WHITE, a))
    write("TH:M", 4, "TH/M-4.svg", a, a, layers, box(a / 2, a / 2 + 100, 200, 0.84 * a, "B", WHITE, a))


# Vietnam: QCVN 41:2019 (Điều 50), the route plates: 100 by 50 for
# letters 30 high, a keyline 0.75 wide 0.75 in, corners 2 round; black on
# white, the expressways' black on fluorescent yellow.
def vietnam():
    h = 50.0
    for chars, w in [(4, 100.0), (6, 125.0)]:
        for region, field in [("VN:QL", WHITE), ("VN:DT", WHITE), ("VN:DH", WHITE), ("VN:CT", "FAED01")]:
            layers = [(field, rrect(0, 0, w, h, 2)), ("000000", rrect(0.75, 0.75, w - 1.5, h - 1.5, 1.6)), (field, rrect(1.5, 1.5, w - 3, h - 3, 1.2))]
            write(region, chars, f"VN/{region[3:]}-{chars}.svg", w, h, layers, box(w / 2, h / 2 + 15, 30, w - 12, "D", "000000", h))


# Brazil: CONTRAN Manual Vol. III, pp. 291–293. The federal shield, a
# square a (600): flat topped, its foot's corners arcs of 5a/24 and a cusp
# a/12 deep; a white margin 10 and a black border 10; the state's
# abbreviation over a black bar, "BR 116" under it, a/6 high, Series D. A
# state's pentagon, point up, as high as its foot is wide, its shoulders
# 1.267 of it; the abbreviation over its number a/3 high.
def brazil():
    a = 600.0
    d, c = 5 * a / 24, a / 12

    def shield(i: float) -> str:
        x0, x1, y0, foot = i, a - i, i, a - c - i * 0.5
        return (f"M {x0} {y0} H {x1} V {foot - d} A {d - i} {d - i} 0 0 1 {x1 - d + i} {foot} Q {a * 0.6} {foot} {a / 2} {a - i * 1.2} "
                f"Q {a * 0.4} {foot} {x0 + d - i} {foot} A {d - i} {d - i} 0 0 1 {x0} {foot - d} Z")

    bar_y = 0.36 * a
    layers = [(WHITE, shield(0)), ("000000", shield(10)), (WHITE, shield(20)), ("000000", f"M 20 {bar_y} H {a - 20} V {bar_y + 10} H 20 Z")]
    write("BR:F", 6, "BR/federal.svg", a, a, layers, box(a / 2, bar_y + 10 + 78 + a / 6, a / 6, a * 0.8, "D", "000000", a),
          box(a / 2, 53 + 75, 75, a * 0.6, "D", "000000", a))
    for chars, shoulders in [(2, 1.213), (3, 1.267)]:
        w = shoulders * a
        pts = [(w / 2, 0), (w, 0.38 * a), (w - (w - a) / 2, a), ((w - a) / 2, a), (0, 0.38 * a)]
        layers = [(WHITE, poly(pts)), ("000000", poly(inset(pts, 10))), (WHITE, poly(inset(pts, 20)))]
        write("BR:S", chars, f"BR/state-{chars}.svg", w, a, layers, box(w / 2, 0.52 * a + a / 3, a / 3, a * 0.8, "D", "000000", a),
              box(w / 2, 0.22 * a + 0.1 * a, 0.1 * a * 1.4, a * 0.4, "D", "000000", a))


# Argentina: DNV Manual de señalamiento vertical (2017): the national
# route's white pointed shield, 400 by 600 (its sides 400, a V 200 deep), a
# white margin 15 and a black border 15, its bare number black, 200 high
# (Series C; B, 180, for three digits); the provincial route's rectangle,
# 500 by 400.
def argentina():
    w, h = 400.0, 600.0

    def pointed(d: float) -> list[tuple[float, float]]:
        return [(d, d), (w - d, d), (w - d, 400 - d * 0.4), (w / 2, h - d * 1.4), (d, 400 - d * 0.4)]

    layers = [(WHITE, poly(pointed(0))), ("000000", poly(pointed(15))), (WHITE, poly(pointed(30)))]
    write("AR:RN", 2, "AR/RN-2.svg", w, h, layers, box(w / 2, 180 + 200, 200, 300, "C", "000000", h))
    write("AR:RN", 3, "AR/RN-3.svg", w, h, layers, box(w / 2, 190 + 180, 180, 310, "B", "000000", h))
    w, h = 500.0, 400.0
    layers = [(WHITE, rrect(0, 0, w, h, 3)), ("000000", rrect(15, 15, w - 30, h - 30, 3)), (WHITE, rrect(30, 30, w - 60, h - 60, 3))]
    write("AR:RP", 3, "AR/RP.svg", w, h, layers, box(w / 2, h / 2 + 100, 200, 400, "C", "000000", h))


# Saudi Arabia: SHC 602 (2023), the route markers: green squares, their
# numbers black on a white emblem: the kingdom's map for its national
# routes (not drawn: no vector published; a rounded field stands in), an
# arch for its arterials, an ellipse for its collectors.
SA_GREEN = "005632"


def saudi():
    a = 600.0
    layers = [(SA_GREEN, rrect(0, 0, a, a, 30)), (WHITE, rrect(60, 90, a - 120, a - 170, 120))]
    write("SA:1", 2, "SA/national.svg", a, a, layers, box(a / 2, a / 2 + 20 + 120, 240, a - 180, "D", "000000", a))
    arch = f"M 70 {a - 80} V 260 A {a / 2 - 70} 190 0 0 1 {a - 70} 260 V {a - 80} Z"
    write("SA:3", 3, "SA/arterial.svg", a, a, [(SA_GREEN, rrect(0, 0, a, a, 30)), (WHITE, arch)], box(a / 2, 330 + 100, 200, a - 180, "D", "000000", a))
    write("SA:4", 4, "SA/collector.svg", a, a, [(SA_GREEN, rrect(0, 0, a, a, 30)), (WHITE, ellipse(a / 2, a / 2, a / 2 - 40, a / 2 - 120))],
          box(a / 2, a / 2 + 90, 180, a - 160, "D", "000000", a))


# The Emirates: Abu Dhabi TR-511 (2024), the federal E route marker, four
# x-heights by three, blue on white (the falcon's outline isn't published:
# a shield stands in), its "E" and number yellow; Dubai's D routes on
# their green tower (secondary sources), "D" and number yellow.
def emirates():
    w, h = 300.0, 400.0
    falcon = f"M 30 40 H {w - 30} V 230 Q {w - 30} 330 {w / 2} {h - 25} Q 30 330 30 230 Z"
    write("AE:E", 4, "AE/E.svg", w, h, [(WHITE, rrect(0, 0, w, h, 24)), ("00346B", falcon)], box(w / 2, 175 + 110, 110, w - 90, "D", "FFD100", h))
    tower = f"M 40 60 H 80 V 30 H 120 V 60 H 180 V 30 H 220 V 60 H {w - 40} V {h - 30} H 40 Z"
    write("AE:D", 4, "AE/D.svg", w, h, [(WHITE, rrect(0, 0, w, h, 24)), ("00703C", tower)], box(w / 2, 175 + 110, 110, w - 110, "D", "FFD100", h))


# Poland: Dz.U. 2019 poz. 2311, Tab. 9.5.3: digits 162 high on a marker
# 300 high (stand-alone), its border 20, the text 122 from its ends,
# corners 30 round. Motorways and expressways ("A4", "S7") and national
# roads white on red within a white border; voivodeship roads black on
# yellow within a black one; European routes white on green.
def poland():
    h, cap = 300.0, 162.0
    for chars, sample in [(1, "8"), (2, "A4"), (3, "719"), (4, "E 40")]:
        w = width(NARROW, sample, cap) + 2 * 122
        for region, field, rim in [("PL:A", "E5322C", WHITE), ("PL:S", "E5322C", WHITE), ("PL:N", "E5322C", WHITE), ("PL:W", "FFF010", "000000"), ("PL:E", "009641", WHITE)]:
            ink = "000000" if field == "FFF010" else WHITE
            layers = [(field, rrect(0, 0, w, h, 30)), (rim, rrect(10, 10, w - 20, h - 20, 24)), (field, rrect(30, 30, w - 60, h - 60, 14))]
            write(region, chars, f"PL/{region[3:]}-{chars}.svg", w, h, layers, box(w / 2, h / 2 + cap / 2, cap, w - 140, NARROW, ink, h))


# The Netherlands: RVV 1990 Bijlage 1 (K signs), as its images measure:
# a plate about 2.33 to 1, capitals 0.6 of it; A roads white on red in a
# white border, N roads black on yellow, E routes white on green, city
# routes black on white with round ends.
def netherlands():
    h = 100.0
    for chars, w in [(3, 233.0), (4, 280.0)]:
        for region, field, ink in [("NL:A", "E2001A", WHITE), ("NL:N", "FFD200", "000000"), ("NL:E", "008D4C", WHITE)]:
            layers = [(field, rrect(0, 0, w, h, 10)), (WHITE if ink == WHITE else field, rrect(5, 5, w - 10, h - 10, 7)), (field, rrect(11, 11, w - 22, h - 22, 4))]
            write(region, chars, f"NL/{region[3:]}-{chars}.svg", w, h, layers, box(w / 2, h / 2 + 30, 60, w - 40, "D", ink, h))
    for chars, w in [(4, 260.0)]:
        layers = [("000000", rrect(0, 0, w, h, h / 2)), (WHITE, rrect(6, 6, w - 12, h - 12, h / 2 - 6))]
        write("NL:S", chars, f"NL/S-{chars}.svg", w, h, layers, box(w / 2, h / 2 + 28, 56, w - 60, "D", "000000", h))


# Belgium: the 2024 Code (F23), as its images measure: plates 3 to 2,
# capitals 0.63 of them; N roads white on blue, motorways and E routes
# white on green, rings black on white in a black border.
def belgium():
    h = 100.0
    for chars, w in [(3, 150.0), (4, 180.0)]:
        for region, field, ink in [("BE:N", "006DB0", WHITE), ("BE:A", "009036", WHITE), ("BE:E", "009036", WHITE), ("BE:R", WHITE, "000000")]:
            layers = [(field, rrect(0, 0, w, h, 8))]
            if field == WHITE:
                layers = [("000000", rrect(0, 0, w, h, 8)), (WHITE, rrect(5, 5, w - 10, h - 10, 5))]
            write(region, chars, f"BE/{region[3:]}-{chars}.svg", w, h, layers, box(w / 2, h / 2 + 31.5, 63, w - 30, "D", ink, h))


# Czechia: vyhláška 294/2015 and TP 100 (2017), as its figures measure: a
# plate 1.69 of its height wide, digits 0.51 of it; motorways white on red,
# class I and II roads white on blue, European routes white on green.
def czechia():
    h = 100.0
    for region, field in [("CZ:D", "DE2723"), ("CZ:I", "1650A1"), ("CZ:II", "1650A1")]:
        w = 169.0
        layers = [(field, rrect(0, 0, w, h, 8)), (WHITE, rrect(4, 4, w - 8, h - 8, 5)), (field, rrect(9, 9, w - 18, h - 18, 3))]
        write(region, 3, f"CZ/{region[3:]}.svg", w, h, layers, box(w / 2, h / 2 + 25.5, 51, w - 30, "D", WHITE, h))
    for chars, w in [(4, 210.0), (5, 250.0)]:
        layers = [("008D4C", rrect(0, 0, w, h, 8)), (WHITE, rrect(4, 4, w - 8, h - 8, 5)), ("008D4C", rrect(9, 9, w - 18, h - 18, 3))]
        write("CZ:E", chars, f"CZ/E-{chars}.svg", w, h, layers, box(w / 2, h / 2 + 25.5, 51, w - 30, "D" if chars < 5 else "C", WHITE, h))


# Turkey: KGM Karayolu Trafik İşaretleme Standartları 2 (2020), its letter
# series 8 (capitals 200): rectangles 320 high, their border 20, the legend
# 80 from their ends; state roads white on blue within white, provincial
# roads blue on white within blue, E routes white on green; the
# motorways' plate 400 high, an orange hexagon (its points 20 in, 40 down
# from them) within black, "O-4" black.
def turkey():
    cap = 200.0
    for chars, sample in [(3, "O-4"), (4, "E-90"), (5, "D-400")]:
        w = width(NARROW, sample, cap) + 2 * (20 + 80)
        h = 320.0
        for region, field, ink in [("TR:D", "1650A1", WHITE), ("TR:E", "008D4C", WHITE), ("TR:IL", WHITE, "1650A1")]:
            rim = WHITE if field != WHITE else "1650A1"
            layers = [(field, rrect(0, 0, w, h, 20)), (rim, rrect(8, 8, w - 16, h - 16, 14)), (field, rrect(28, 28, w - 56, h - 56, 6))]
            write(region, chars, f"TR/{region[3:]}-{chars}.svg", w, h, layers, box(w / 2, h / 2 + cap / 2, cap, w - 160, NARROW, ink, h))
        h = 400.0
        a, c = 20.0, 40.0
        hexagon = [(a, a + c), (w / 2, a), (w - a, a + c), (w - a, h - a - c), (w / 2, h - a), (a, h - a - c)]
        write("TR:O", chars, f"TR/O-{chars}.svg", w, h, [("000000", rrect(0, 0, w, h, 10)), ("F39200", poly(hexagon))], box(w / 2, h / 2 + cap / 2, cap, w - 160, NARROW, "000000", h))


# Russia: GOST R 52290-2024, sign 6.14.1 (Table Д.8, §4.4, §4.8–4.10):
# 350 high, 700 long for three or four characters, square for two (as the
# p.100 grid measures "М5"); corners 45 round, a white border 18 at the
# edge, its inner corners 45 round; capitals 150. Blue off the motorways,
# green on them, E routes always green; the colors the standard's figures
# print (measured).
RU_BLUE, RU_GREEN = "283CA0", "008C3C"


def russia():
    h, cap = 350.0, 150.0
    for chars, w in [(2, 350.0), (4, 700.0)]:
        for region, field in [("RU:B", RU_BLUE), ("RU:G", RU_GREEN), ("RU:E", RU_GREEN)]:
            if region == "RU:E" and chars < 3:
                continue
            write(region, chars, f"RU/{region[3:]}-{chars}.svg", w, h, framed(w, h, field, WHITE, 18, 45, 45),
                  box(w / 2, h / 2 + cap / 2, cap, w - 36 - (24 if chars < 3 else 60), "D", WHITE, h))


# Belarus: STB 1140-2013 5.29.1 (§4.5.3.4–4.5.3.8), sized by no table: its
# letters L a step below the guide signs' hп (0.74 of it, as Fig. Г.1
# measures), so in L its white border 0.16 (0.12 hп), the field's corners
# 0.4 round (0.3 hп); the field 2.2 L high and 3.4, 4.4 and 5.0 L long for
# "М-5", "E 95" and "E 271" (measured from Fig. Г.1), 6.2 for "Н-4670"
# (derived: its legend in Series D within the measured plates' margins).
# Н roads' white, a white edge 0.08 L (0.06 hп) about a red band 0.16 L,
# red numerals as Fig. A.5 draws them. Colors the figures'.
BY_RED, BY_GREEN = "D51B2D", "049646"


def belarus():
    L = 100.0
    b, field_h, r_in = 16.0, 220.0, 40.0
    h = field_h + 2 * b
    fields = {3: 340.0, 4: 440.0, 5: 500.0, 6: 620.0}
    for region, field, lengths in [("BY:M", BY_RED, [3, 4]), ("BY:R", BY_RED, [4, 5]), ("BY:E", BY_GREEN, [4, 5])]:
        for chars in lengths:
            w = fields[chars] + 2 * b
            write(region, chars, f"BY/{region[3:]}-{chars}.svg", w, h, framed(w, h, field, WHITE, b, r_in + b, r_in),
                  box(w / 2, h / 2 + L / 2, L, fields[chars] - 2 * r_in, "D", WHITE, h))
    w = fields[6] + 2 * b
    layers = framed(w, h, WHITE, BY_RED, 16, 40, 24, edge=8)
    write("BY:N", 6, "BY/N-6.svg", w, h, layers, box(w / 2, h / 2 + L / 2, L, w - 2 * 24 - 60, "D", BY_RED, h))


# Ukraine: DSTU 4100:2021, sign 5.66 (§7.2.8, Table 5): a plate hugging
# its legend; as the p.18 figures measure, its field 1.65 of the numerals'
# height L and 2.1 of its own height long for "М-01", 3.2 for "Т-25-01"
# (2.5 for "E 471", derived); a white border 0.12 L (§7.1.19's, its use
# on 5.66 unverified), the field's corners 0.15 L round (§7.1.18).
# Colors measured from the figures.
UA_RED, UA_BLUE, UA_GREEN = "CC3630", "285F9B", "21914A"


def ukraine():
    L, b, field_h, r_in = 100.0, 12.0, 165.0, 15.0
    h = field_h + 2 * b
    for region, field, lengths in [("UA:M", UA_RED, [4]), ("UA:N", UA_RED, [4]), ("UA:R", UA_BLUE, [4]), ("UA:T", UA_BLUE, [7]), ("UA:E", UA_GREEN, [4, 5])]:
        for chars in lengths:
            fw = {4: 2.1, 5: 2.5, 7: 3.2}[chars] * field_h
            w = fw + 2 * b
            write(region, chars, f"UA/{region[3:]}-{chars}.svg", w, h, framed(w, h, field, WHITE, b, r_in + b, r_in),
                  box(w / 2, h / 2 + L / 2, L, fw - 50, "D", WHITE, h))


# Moldova: the RCR's signs 5.71.1–5.71.2 as the 2023 draft annex draws
# them (p.25, measured; corner radii guessed), in the Ukrainian
# standard's measured colors and a yellow guessed: the magistrals' red
# heraldic shield (the older design), 1.26 of its height wide for "M3",
# its capitals 0.35 of it; the republican roads' blue plate, a white
# border, square for one digit and 1.75 of its height long for "R20",
# capitals 0.43 of it; the regional roads' small yellow shield (p.24),
# 1.3 of its height wide for "G15", straight sides to 0.62 of it, black
# numerals 0.46 of its height above them, outlined white as the blue
# signs show it; the
# E routes' green plate 2.4 of its height long. Longer legends' plates
# widen by their extra characters (derived).
MD_RED, MD_BLUE, MD_GREEN, MD_YELLOW = "CC3630", "285F9B", "21914A", "F5C800"


def moldova():
    h = 100.0
    for chars, w in [(2, 126.0), (4, 160.0)]:
        write("MD:M", chars, f"MD/M-{chars}.svg", w, h, [(WHITE, heraldic(w, h)), (MD_RED, heraldic(w, h, 4))], box(w / 2, 66, 35, 0.74 * w, "D", WHITE, h))
    for chars, w in [(2, 103.0), (3, 175.0), (5, 225.0)]:
        write("MD:R", chars, f"MD/R-{chars}.svg", w, h, framed(w, h, MD_BLUE, WHITE, 5, 12, 7), box(w / 2, 50 + 21.5, 43, w - 30, "D", WHITE, h))
    for chars, w in [(3, 130.0), (4, 155.0), (6, 195.0)]:
        layers = [(WHITE, pointed(w, h, 62, 0, (6, 6, 12, 4, 12))), (MD_YELLOW, pointed(w, h, 62, 4, (6, 6, 12, 4, 12)))]
        write("MD:G", chars, f"MD/G-{chars}.svg", w, h, layers, box(w / 2, 62, 46, 0.76 * w, NARROW, "000000", h))
    w = 240.0
    write("MD:E", 4, "MD/E.svg", w, h, framed(w, h, MD_GREEN, WHITE, 5, 12, 7), box(w / 2, 50 + 27.5, 55, w - 30, "D", WHITE, h))


# Kazakhstan: ST RK 1125-2002, sign 5.29.1 (Figs 5 and 8, §6.6, §6.8):
# 350 high, square (corners 20 round) for one or two digits, 700 long
# (corners 45) for more; a white border 18, its inner corners 45, within
# a strip of the field (5, guessed: the grid only shows it); numerals 150.
# The 2024 indices ("KZ04-02") have no drawing: a plate 1050 long, as
# 5.29.2's with its arrow, holds them (guessed). Blue off the motorways,
# green on them, E routes always green: the blue the photos' (the
# figures' are washed out), the green Russia's figures'.
KZ_BLUE, KZ_GREEN = "0152A2", "008C3C"


def kazakhstan():
    h, cap = 350.0, 150.0
    for chars, w, r in [(2, 350.0, 20.0), (5, 700.0, 45.0), (7, 1050.0, 45.0)]:
        for region, field in [("KZ:B", KZ_BLUE), ("KZ:G", KZ_GREEN), ("KZ:E", KZ_GREEN)]:
            if region == "KZ:E" and chars != 5:
                continue
            write(region, chars, f"KZ/{region[3:]}-{chars}.svg", w, h, framed(w, h, field, WHITE, 18, r - 5, 45, edge=5, r=r),
                  box(w / 2, h / 2 + cap / 2, cap, w - 46 - (24 if chars < 3 else 60), "D", WHITE, h))


# Georgia: Decree 546 (2023), sign 7.14.1, as its figure measures (image227;
# corners guessed 0.10 of the height): a plate 1.98 of its height long, a
# white border 0.036 of it at the edge, the legend 0.64 of it (the E
# route's 0.41); blue, green on a motorway, E routes green. The Georgian
# letter and up to three digits; the national alphabet is condensed.
GE_BLUE, GE_GREEN = "0072BA", "009559"


def georgia():
    h, b = 100.0, 3.6
    w = 1.98 * h
    for region, field, cap, series in [("GE:S", GE_BLUE, 64, NARROW), ("GE:SG", GE_GREEN, 64, NARROW), ("GE:Sh", GE_BLUE, 64, NARROW), ("GE:E", GE_GREEN, 41, "D")]:
        write(region, 4, f"GE/{region[3:]}.svg", w, h, framed(w, h, field, WHITE, b, 10, 10 - b), box(w / 2, h / 2 + cap / 2, cap, w - 2 * b - 16, series, WHITE, h))


# Azerbaijan: GOST 10807-78's sign 5.29.1 (§3.6, §3.8), as the law's
# annex keeps it: 350 by 700, corners 45 round, a white border 18 at the
# edge, its inner corners 45; capitals 150. Road numbers blue (green on a
# motorway), E routes green; colors GOST's preferred boxes'. Signs put up
# since 2021 have square corners and a thinner border (photographed).
AZ_BLUE, AZ_GREEN = "21508C", "246542"


def azerbaijan():
    w, h, cap = 700.0, 350.0, 150.0
    for region, field in [("AZ:M", AZ_BLUE), ("AZ:R", AZ_BLUE), ("AZ:E", AZ_GREEN)]:
        write(region, 5, f"AZ/{region[3:]}.svg", w, h, framed(w, h, field, WHITE, 18, 45, 45), box(w / 2, h / 2 + cap / 2, cap, w - 96, "D", WHITE, h))


# Mongolia: MNS 4597:2014, sign 5.38.а (Tables 9 and 11, §4.3; the p.73
# grid measured): 350 by 700, corners 40 round, its numerals 0.43 of its
# height; square (corners 25) for one or two digits, 0.65 of it; a white
# border 10 within an edge of the field 10. Green on a тууш зам, blue on
# other roads; colors the standard's figures'.
MN_GREEN, MN_BLUE = "008836", "0290C2"


def mongolia():
    h = 350.0
    for chars, w, r, cap in [(2, 350.0, 25.0, 0.65 * h), (5, 700.0, 40.0, 0.43 * h)]:
        for region, field in [("MN:T", MN_GREEN), ("MN:O", MN_BLUE)]:
            write(region, chars, f"MN/{region[3:]}-{chars}.svg", w, h, framed(w, h, field, WHITE, 10, r - 10, r - 20, edge=10),
                  box(w / 2, h / 2 + cap / 2, cap, w - 60, "D", WHITE, h))


# Norway: N300 (2025) 8.5.1, sign 723 (Tabs 8.5.1.1-1/-2, the MS group): a
# plate 360 high, numerals 180 from 90 above its foot. Green ones (E
# routes, riksveg) a white border 15 at the edge, corners 30 round outside
# and 15 within; fylkesveg's white, a black border 18 set 9 in, corners 36
# and 18 (Krav 8.2.6-1). 600 long but for E routes of two digits (680)
# and three (720). Trafikkalfabetet is narrower than Series D. Colors
# the PMS chart's.
NO_GREEN, NO_BLACK = "009460", "231F20"


def norway():
    h, cap = 360.0, 180.0
    for region, lengths in [("NO:E", [(3, 600.0), (4, 680.0), (5, 720.0)]), ("NO:R", [(3, 600.0)]), ("NO:F", [(3, 600.0)])]:
        for chars, w in lengths:
            if region == "NO:F":
                layers, ink = framed(w, h, WHITE, NO_BLACK, 18, 36, 18, edge=9), NO_BLACK
            else:
                layers, ink = framed(w, h, NO_GREEN, WHITE, 15, 30, 15), WHITE
            write(region, chars, f"NO/{region[3:]}-{chars}.svg", w, h, layers, box(w / 2, h - 90, cap, w - 150, NARROW, ink, h))


# Finland: Traficom's annex 7 (F28–F32, p.305–322): numerals h = 300 on a
# plate 500 high, square cornered; its band 30, 60 round outside and 30
# within, white at the edge of the green, red and blue ones and black 15
# in on the yellow and white. Its length fixed by digit count: 500 for
# one, 600 for two, 900 for three, 1100 for four; "E 8" 700, "E 63" 900.
# The Traficom alphabet is narrower than Series D. Colors the drawings'
# fills.
FI_GREEN, FI_RED, FI_YELLOW, FI_BLUE, FI_BLACK = "009775", "E4002B", "FFCD00", "005EB8", "101820"


def finland():
    h, cap, c, e = 500.0, 300.0, 30.0, 15.0
    for region, field, lengths in [("FI:E", FI_GREEN, [(3, 700.0), (4, 900.0)]), ("FI:V", FI_RED, [(1, 500.0), (2, 600.0)]), ("FI:K", FI_YELLOW, [(2, 600.0)]),
                                   ("FI:S", WHITE, [(3, 900.0)]), ("FI:Y", FI_BLUE, [(4, 1100.0)])]:
        light = field in (FI_YELLOW, WHITE)
        for chars, w in lengths:
            layers = framed(w, h, field, FI_BLACK if light else WHITE, c, 2 * c, c, edge=e if light else 0.0, r=0.0)
            write(region, chars, f"FI/{region[3:]}-{chars}.svg", w, h, layers, box(w / 2, h / 2 + cap / 2, cap, w - 2 * (c + (e if light else 0) + 30), NARROW, FI_BLACK if light else WHITE, h))


# Estonia: signs 652a–d (määrus 12, Lisa 6, measured; EVS 613 wasn't
# obtained): a square cornered plate, its band 0.07 of its height (0.08
# black) 0.02 in (guessed), 0.14 round outside; its legend 0.57 of it. 1.29
# of its height long for one or two characters, 1.85 for three ("133", "E
# 77"), 2.45 for four ("E 263"), 3.05 for five (extrapolated). Main roads
# white on red, secondary ones black on yellow, minor ones black on white,
# E routes white on green; colors the figures'.
EE_RED, EE_YELLOW, EE_GREEN, EE_BLACK = "EF2B2F", "F8E415", "56AC1B", "201E1C"


def estonia():
    h, cap = 100.0, 57.0
    lengths = {2: 129.0, 3: 185.0, 4: 245.0, 5: 305.0}
    # Characters as the viewer counts them: "E 77"'s space among them.
    for region, field, ink, plates in [("EE:P", EE_RED, WHITE, [(2, 2)]), ("EE:T", EE_YELLOW, EE_BLACK, [(2, 2)]), ("EE:K", WHITE, EE_BLACK, [(3, 3), (4, 4), (5, 5)]),
                                       ("EE:E", EE_GREEN, WHITE, [(4, 3), (5, 4)])]:
        band = 8.0 if ink == EE_BLACK else 7.0
        for chars, glyphs in plates:
            w = lengths[glyphs]
            write(region, chars, f"EE/{region[3:]}-{chars}.svg", w, h, framed(w, h, field, ink, band, 12, 12 - band, edge=2, r=0),
                  box(w / 2, h / 2 + cap / 2, cap, w - 2 * (2 + band + 8), "D", ink, h))


# Latvia: CSN (MK 279, 2015) signs 740–742, as their figures measure
# (IMAGE299–301): 1.69 of its height long for "A 12", "P 28", "E 20" (1.98
# for three digits, derived: a digit more), a white border 0.045 within an
# edge of the field (0.015, guessed), corners 0.10 round; capitals 0.52.
# DIN 1451 is narrower than Series D. Colors the figures'.
LV_RED, LV_NAVY, LV_GREEN = "D82336", "25216B", "4CAD34"


def latvia():
    h, cap, edge, b = 100.0, 52.0, 1.5, 4.5
    for region, field, lengths in [("LV:A", LV_RED, [4]), ("LV:P", LV_NAVY, [4, 5]), ("LV:E", LV_GREEN, [4, 5])]:
        for chars in lengths:
            w = {4: 169.0, 5: 198.0}[chars]
            write(region, chars, f"LV/{region[3:]}-{chars}.svg", w, h, framed(w, h, field, WHITE, b, 10 - edge, 10 - edge - b, edge=edge),
                  box(w / 2, h / 2 + cap / 2, cap, w - 2 * (edge + b + 12), NARROW, WHITE, h))


# Lithuania: KET sign 626 (rules point 212, 276), its plate hugging its
# legend as the KET 622 figures measure it (table 5's fixed sizes are
# blanks): the field 0.6 of its height its legend's, 1.29 of it long for
# "A1", 1.85 for "129", 2.46 for "E262", 2.52 for "2222"; its border 0.05
# of the legend's height, the field's corners 0.15 of it round. Colors
# the figures'.
LT_RED, LT_YELLOW, LT_BLUE, LT_GREEN, LT_BLACK = "E3000F", "FFF021", "004E9E", "00963F", "1A1A18"


def lithuania():
    field_h, cap, b, r_in = 100.0, 60.0, 3.0, 9.0
    h = field_h + 2 * b
    for region, field, ink, lengths in [("LT:A", LT_RED, WHITE, [(2, 129.0), (3, 185.0)]), ("LT:K", LT_YELLOW, LT_BLACK, [(3, 185.0)]), ("LT:R", LT_BLUE, WHITE, [(4, 252.0)]),
                                        ("LT:E", LT_GREEN, WHITE, [(3, 185.0), (4, 246.0)])]:
        for chars, fw in lengths:
            w = fw + 2 * b
            write(region, chars, f"LT/{region[3:]}-{chars}.svg", w, h, framed(w, h, field, ink, b, r_in + b, r_in), box(w / 2, h / 2 + cap / 2, cap, fw - 24, "D", ink, h))


# Slovakia: VL 6.1 (2023), signs Z 350, 352, 353 as its vector drawings
# give them (p.494–503): 1.60 of its height long whatever its legend,
# corners 0.16 round, a white strip 0.056 at the edge, the field's corners
# 0.10; capitals 0.559 on a baseline 0.222 above its foot. Tern is
# narrower than Series D (long E routes in Tern Narrow). Class I and II
# roads blue, motorways and expressways red, E routes green; colors the
# drawings' fills.
SK_BLUE, SK_RED, SK_GREEN = "005B8C", "BB1E10", "008C27"


def slovakia():
    h = 100.0
    w = 1.6 * h
    for region, field, chars in [("SK:D", SK_RED, 3), ("SK:I", SK_BLUE, 2), ("SK:II", SK_BLUE, 3), ("SK:E", SK_GREEN, 4)]:
        write(region, chars, f"SK/{region[3:]}.svg", w, h, framed(w, h, field, WHITE, 5.6, 16, 10), box(w / 2, h - 22.2, 55.9, w - 2 * (5.6 + 8), NARROW, WHITE, h))


# Hungary: ÚTIR §4.2 and KRESZ figs 136–145, the számpajzs as their
# figures measure it (ÚT 2-1.131 wasn't obtained): flat topped, its sides
# straight to 0.75 of its height and in to a point (KRESZ 145's V is
# 0.34 of it, ÚTIR fig. 1's 0.2), 1.10 of its height wide for "M1" and
# 1.45 for three characters (ÚTIR's); a white border 0.04, capitals 0.46
# from 0.21 below its top. Motorways blue, main roads green; E routes a
# green rectangle, square cornered, 1.42 of its height long for "E 5" and
# 1.8 for "E 75", capitals 0.6. Colors the EN 12899-1 class II boxes'
# (as signs-by derives them): the scans' are dulled.
HU_BLUE, HU_GREEN = "00428C", "00734A"


def hungary():
    h = 100.0
    radii = (6, 6, 4, 3, 4)
    for chars, w in [(2, 110.0), (3, 145.0)]:
        for region, field in [("HU:M", HU_BLUE), ("HU:F", HU_GREEN)]:
            layers = [(WHITE, pointed(w, h, 75, 0, radii)), (field, pointed(w, h, 75, 4, radii))]
            write(region, chars, f"HU/{region[3:]}-{chars}.svg", w, h, layers, box(w / 2, 21 + 46, 46, w - 26, "D", WHITE, h))
    for chars, w in [(3, 142.0), (4, 180.0)]:
        write("HU:E", chars, f"HU/E-{chars}.svg", w, h, [(WHITE, rrect(0, 0, w, h, 0)), (HU_GREEN, rrect(4, 4, w - 8, h - 8, 0))], box(w / 2, h / 2 + 30, 60, w - 24, "D", WHITE, h))


# Romania: SR 1848-1 wasn't obtained; its markers as Commons draws them
# (RO_F39–F45, unofficial), measured, in their colors. The motorways' green
# plate, a white border 0.076 of its height, corners 0.19 round, 1.44 of
# its height long for "A1" (1.75 for "A10", derived), capitals 0.61; the E
# routes' 1.59 long, a border 0.03, corners 0.075, numerals 0.5. The
# national roads' red heraldic shield, a white border 0.04, numerals 0.47
# from 0.30 below its top; the county roads' blue pointed shield, square
# topped, its sides to 0.65, 1.32 of its height wide, a white border, and
# the communal roads' yellow, black bordered, 1.12 wide, its sides to 0.64.
RO_RED, RO_BLUE, RO_YELLOW, RO_GREEN = "D10F0E", "2847A3", "FFCC00", "008033"


def romania():
    h = 330.0
    for chars, w in [(2, 475.0), (3, 575.0)]:
        write("RO:A", chars, f"RO/A-{chars}.svg", w, h, framed(w, h, RO_GREEN, WHITE, 25, 62.5, 37.5), box(w / 2, 265, 200, w - 110, NARROW, WHITE, h))
    w, h = 795.0, 500.0
    write("RO:E", 5, "RO/E.svg", w, h, framed(w, h, RO_GREEN, WHITE, 15, 37.5, 22.5), box(w / 2, 395, 250, w - 110, NARROW, WHITE, h))
    h = 100.0
    w = 1.04 * h
    write("RO:DN", 3, "RO/DN.svg", w, h, [(WHITE, heraldic(w, h)), (RO_RED, heraldic(w, h, 4))], box(w / 2, 77, 47, 0.74 * w, NARROW, WHITE, h))
    radii = (0, 0, 27, 19, 27)
    w = 132.4
    layers = [(WHITE, pointed(w, h, 64.8, 0, radii)), (RO_BLUE, pointed(w, h, 64.8, 4.1, radii))]
    write("RO:DJ", 4, "RO/DJ.svg", w, h, layers, box(w / 2, 66.4, 41, w - 22, NARROW, WHITE, h))
    w = 112.3
    layers = [("000000", pointed(w, h, 64.4, 0, radii)), (RO_YELLOW, pointed(w, h, 64.4, 4.1, radii))]
    write("RO:DC", 3, "RO/DC.svg", w, h, layers, box(w / 2, 65, 48, w - 20, NARROW, "000000", h))


if __name__ == "__main__":
    for f in [au_alphanumeric, au_shields, au_metroad, nz_state_highway, south_africa, malaysia, philippines, indonesia, china, hong_kong, taiwan, korea, britain, france, germany, italy, spain, india, pakistan, thailand, vietnam,
              brazil, argentina, saudi, emirates, poland, netherlands, belgium, czechia, turkey, russia, belarus, ukraine, moldova, kazakhstan, georgia,
              azerbaijan, mongolia, norway, finland, estonia, latvia, lithuania, slovakia, hungary, romania]:
        f()
    (OUT / "markers.tsv").write_text("\n".join(LINES) + "\n")
    print(f"{len(LINES)} markers")
