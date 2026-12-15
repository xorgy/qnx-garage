"""Route markers built from their jurisdictions' dimensioned drawings, where
the drawing is a table of dimensions over a sample rather than a shape to
trace. Each is a plain SVG in inches: its blank, its words in the FHWA
series the drawing gives, and the numerals' box (see trace.py). Run
`python construct.py` to (re)make them under ~/Downloads/osm-proc/signvecs."""

from __future__ import annotations

import math
import re
import subprocess
import tempfile
from pathlib import Path

import letters

SIGNVECS = Path.home() / "Downloads" / "osm-proc" / "signvecs"
SIGNS = Path.home() / "Downloads" / "osm-proc"


def svg(w: float, h: float, body: list[str]) -> str:
    return "\n".join([f'<svg xmlns="http://www.w3.org/2000/svg" viewBox="0 0 {w} {h}" width="{w * 20}" height="{h * 20}">', *body, "</svg>"])


def inset_rect(w: float, h: float, radius: float, inset: float) -> str:
    """Path data for a w by h sign's rounded edge (corners of a radius),
    moved in by an inset."""
    r, x0, y0, x1, y1 = radius - inset, inset, inset, w - inset, h - inset
    return (f"M {x0 + r} {y0} H {x1 - r} A {r} {r} 0 0 1 {x1} {y0 + r} V {y1 - r} A {r} {r} 0 0 1 {x1 - r} {y1} "
            f"H {x0 + r} A {r} {r} 0 0 1 {x0} {y1 - r} V {y0 + r} A {r} {r} 0 0 1 {x0 + r} {y0} Z")


def new_mexico(sample: str) -> tuple[str, float]:
    """NMDOT Sign Code Listing (2005), appendix D p. 23, M1-NM-5, the state
    route marker, 24 in: black, a white circle 1/2 in in from its edges, the
    red Zia within it and 8 in Series D numerals in its middle. The Zia as
    the vector drawing measures (it gives few of its dimensions): a ring
    5/8 in wide from 8.16 in out, and four rays of 5/8 in either side of
    each axis, 0.84 and 2.37 in off it, to 11.18 and 10.44 in out."""
    w = h = 24.0
    c, ring, band, ray = 12.0, 8.16, 0.625, 0.625
    rays = [(0.84, 11.18), (2.37, 10.44)]
    cap, top = 8.0, 8.0

    def circle(r: float) -> str:
        return f"M {c - r} {c} A {r} {r} 0 1 0 {c + r} {c} A {r} {r} 0 1 0 {c - r} {c} Z"

    zia = [f"{circle(ring + band)} {circle(ring)}"]
    for off, tip in rays:
        for side in (-1, 1):
            # Each ray from within the ring out to its tip, on each axis.
            a, b = c + side * off - ray / 2, c + side * off + ray / 2
            for x0, y0, x1, y1 in [(a, c - tip, b, c - ring), (a, c + ring, b, c + tip), (c - tip, a, c - ring, b), (c + ring, a, c + tip, b)]:
                zia.append(f"M {x0:.3f} {y0:.3f} H {x1:.3f} V {y1:.3f} H {x0:.3f} Z")
    nw = letters.width("D", sample, cap)
    body = [
        f'<path fill="rgb(0,0,0)" d="M 0 0 H {w} V {h} H 0 Z"/>',
        f'<path fill="rgb(255,255,255)" d="{circle(c - 0.5)}"/>',
        f'<path fill="rgb(191,49,26)" fill-rule="evenodd" d="{zia[0]}"/>',
        f'<path fill="rgb(191,49,26)" d="{" ".join(zia[1:])}"/>',
        f'<rect fill="rgb(0,0,0)" x="{(w - nw) / 2}" y="{top}" width="{nw}" height="{cap}"/>',
    ]
    return svg(w, h, body), w


def montana(sample: str) -> tuple[str, float]:
    """MDT sign design calculations, M1-5.2 (SignDesigns, 12/2015), the
    Montana route marker: 24 in square, white; a 1 in black border 0.5 in
    in, the corners 3 in round; MONTANA 3 in Series C 3.5 in below the top,
    2.5 in above 10 in Series D numerals 5 in above the bottom."""
    w = h = 24.0
    top, word_cap, gap, cap, radius, margin, border = 3.5, 3.0, 2.5, 10.0, 3.0, 0.5, 1.0
    ww, nw = letters.width("C", "MONTANA", word_cap), letters.width("D", sample, cap)
    body = [
        f'<path fill="rgb(255,255,255)" d="{inset_rect(w, h, radius, 0)}"/>',
        f'<path fill="rgb(0,0,0)" fill-rule="evenodd" d="{inset_rect(w, h, radius, margin)} {inset_rect(w, h, radius, margin + border)}"/>',
        f'<path fill="rgb(0,0,0)" d="{letters.path("C", "MONTANA", word_cap, (w - ww) / 2, top + word_cap)}"/>',
        f'<rect fill="rgb(0,0,0)" x="{(w - nw) / 2}" y="{top + word_cap + gap}" width="{nw}" height="{cap}"/>',
    ]
    return svg(w, h, body), w


def texas(word: str, sample: str) -> tuple[str, float]:
    """TxDOT Standard Highway Sign Designs (2026), §3 p. 3-22: a Texas route
    sign for guide sign attachment use, M1-5T[A] and its alternate first
    lines (M1-5L[A] LOOP, M1-5S[A] SPUR, M1-5F[A] FM…), 24 in tall:
    white, no border, 1.5 in corner radius; the first line 4 in Series D
    2.5 in below the top, 3 in above 12 in Series D numerals 2.5 in above
    the bottom; as long as its legend with 2 in either side at the least,
    to the next whole inch."""
    h, top, word_cap, gap, num_cap, side, radius = 24.0, 2.5, 4.0, 3.0, 12.0, 2.0, 1.5
    nw = letters.width("D", sample, num_cap)
    ww = letters.width("D", word, word_cap)
    w = float(math.ceil(max(nw, ww) + 2 * side))
    word_base = top + word_cap
    num_base = word_base + gap + num_cap
    body = [
        f'<rect fill="rgb(255,255,255)" x="0" y="0" width="{w}" height="{h}" rx="{radius}" ry="{radius}"/>',
        f'<path fill="rgb(0,0,0)" d="{letters.path("D", word, word_cap, (w - ww) / 2, word_base)}"/>',
        f'<rect fill="rgb(0,0,0)" x="{(w - nw) / 2}" y="{num_base - num_cap}" width="{nw}" height="{num_cap}"/>',
    ]
    return svg(w, h, body), w


def california(sample: str) -> tuple[str, float]:
    """Caltrans sign specification G28-1 (1971), state shields on guide
    signs, its 12 in numerals' column: the spade 32 in tall, 35 in wide for
    2 digits and 40 for 3; its shoulders arcs of radius g about points j
    either side of the center line and m above the bottom, its sides
    straight down to corners of radius h about points k out and l up, its
    bottom an arc of radius f about the center line; green within a white
    border n wide, white Series D numerals 12 in tall, 13 in below the top."""
    three = len(sample) > 2
    a, f, g, h, n, c, cap = 32.0, 53 + 7 / 16, 21 + 1 / 16, 5 + 11 / 16, 1.5, 13.0, 12.0
    b, j, k, l, m = (40.0, 1 + 1 / 16, 14 + 5 / 16, 7 + 7 / 8, 10 + 15 / 16) if three else (35.0, 3 + 9 / 16, 11 + 13 / 16, 7 + 1 / 8, 11 + 1 / 4)

    def outline(inset: float) -> str:
        # x from the center line, y up from the bottom; drawn in the page's.
        pt = lambda x, y: f"{b / 2 + x:.4f} {a - y:.4f}"
        rg, rh, rf, side = g - inset, h - inset, f - inset, b / 2 - inset
        top = m + math.sqrt(rg * rg - j * j)
        dx, dy = k, l - f
        d = math.hypot(dx, dy)
        corner = (k + dx / d * rh, l + dy / d * rh)
        bottom = (dx / d * rf, f + dy / d * rf)
        arc = lambda r, x, y: f"A {r:.4f} {r:.4f} 0 0 1 {pt(x, y)}"
        return " ".join([
            f"M {pt(0, top)}", arc(rg, side, m), f"L {pt(side, l)}", arc(rh, *corner), f"L {pt(*bottom)}",
            arc(rf, -bottom[0], bottom[1]), f"L {pt(-corner[0], corner[1])}", arc(rh, -side, l), f"L {pt(-side, m)}", arc(rg, 0, top), "Z",
        ])

    nw = letters.width("D", sample, cap)
    body = [
        f'<path fill="rgb(255,255,255)" d="{outline(0)}"/>',
        f'<path fill="rgb(0,111,81)" d="{outline(n)}"/>',
        f'<rect fill="rgb(255,255,255)" x="{(b - nw) / 2}" y="{c}" width="{nw}" height="{cap}"/>',
    ]
    return svg(b, a, body), b


# The Red River from the 100th meridian east, as T-120's state outline
# detail draws it, traced: across its run and down its drop, each 0 to 1.
RIVER = [
    (0.000, 0.000), (0.020, 0.038), (0.050, 0.228), (0.070, 0.241), (0.090, 0.215), (0.095, 0.241),
    (0.105, 0.241), (0.115, 0.203), (0.125, 0.215), (0.140, 0.443), (0.165, 0.481), (0.175, 0.468),
    (0.225, 0.570), (0.250, 0.532), (0.275, 0.620), (0.295, 0.532), (0.315, 0.570), (0.335, 0.570),
    (0.350, 0.709), (0.360, 0.709), (0.365, 0.772), (0.370, 0.759), (0.375, 0.835), (0.385, 0.861),
    (0.415, 0.709), (0.425, 0.709), (0.435, 0.772), (0.450, 0.797), (0.465, 0.899), (0.500, 0.810),
    (0.505, 0.899), (0.515, 0.861), (0.520, 0.987), (0.540, 0.823), (0.550, 0.759), (0.555, 0.759),
    (0.570, 0.835), (0.585, 0.848), (0.590, 0.886), (0.605, 0.823), (0.615, 0.835), (0.640, 0.949),
    (0.665, 1.000), (0.690, 0.937), (0.705, 0.861), (0.720, 0.861), (0.735, 0.823), (0.760, 0.848),
    (0.800, 0.747), (0.825, 0.823), (0.845, 0.823), (0.870, 0.722), (0.880, 0.722), (0.890, 0.734),
    (0.935, 0.911), (0.965, 0.987), (1.000, 1.000),
]


def oklahoma(sample: str) -> tuple[str, float]:
    """ODOT traffic standards T-121 (route marker sign details, guide sign;
    2009) and T-120 (its M1-6 and state outline table): white, 24 in tall,
    24 in wide for 1 or 2 digits of 12 in Series D, 30 for 3 of Series B,
    their top 9 in below the sign's; a 3/8 in black border 1/4 in in, the
    corners 1-1/2 in round; the state's outline 1/4 in wide (as drawn: the
    sheets give no weight), by the table: B below the top, A in from either
    side, G across the top, H to the 100th meridian, J down it to the Red
    River, which falls L over K to the east side, C up which it rises
    before slanting D in to its top's corner."""
    three = len(sample) > 2
    h, top, cap, margin, border, radius, weight = 24.0, 9.0, 12.0, 0.25, 0.375, 1.5, 0.25
    w, series = (30.0, "B") if three else (24.0, "D")
    a, b, c, d, f, g, hh, j, k, l = (2.5, 3, 8.1, 5.1, 14.7, 23.5, 7.5, 6.4, 17.5, 4.2) if three else (2, 3, 6.5, 4, 11.7, 18.8, 6, 5, 14, 3.3)
    east, south, meridian = a + hh + k, b + f, a + hh
    pan = f - j - l
    river = [(meridian + u * k, b + pan + j + v * l) for u, v in RIVER]
    outline = [(a, b), (a + g, b), (a + g, south - c - d), (east, south - c), *reversed(river), (meridian, b + pan), (a, b + pan)]

    def rounded(inset: float) -> str:
        return inset_rect(w, h, radius, inset)

    nw = letters.width(series, sample, cap)
    line = " L ".join(f"{x:.3f} {y:.3f}" for x, y in outline)
    body = [
        f'<path fill="rgb(255,255,255)" d="{rounded(0)}"/>',
        f'<path fill="rgb(0,0,0)" fill-rule="evenodd" d="{rounded(margin)} {rounded(margin + border)}"/>',
        f'<path fill="none" stroke="rgb(0,0,0)" stroke-width="{weight}" d="M {line} Z"/>',
        f'<rect fill="rgb(0,0,0)" x="{(w - nw) / 2}" y="{top}" width="{nw}" height="{cap}"/>',
    ]
    return svg(w, h, body), w


def simplified(points: list[tuple[float, float]], eps: float) -> list[tuple[float, float]]:
    """Douglas-Peucker: the points a polyline needs to stay within eps."""
    if len(points) < 3:
        return points
    (ax, ay), (bx, by) = points[0], points[-1]
    norm = math.hypot(bx - ax, by - ay) or 1.0
    dist = [abs((bx - ax) * (y - ay) - (by - ay) * (x - ax)) / norm for x, y in points]
    i = max(range(len(points)), key=dist.__getitem__)
    if dist[i] <= eps:
        return [points[0], points[-1]]
    return simplified(points[: i + 1], eps)[:-1] + simplified(points[i:], eps)


def strokes(pdf: str, page: int, width: str, box: tuple[float, float, float, float], curves: bool = False) -> list[list[tuple[float, float]]]:
    """The solid strokes of a width wholly within a box (points, y down) on
    a vector drawing's page, each as a polyline, its curves sampled; only
    single curves, if `curves` (not dimension lines and arrows)."""
    with tempfile.TemporaryDirectory() as d:
        subprocess.run(["pdftocairo", "-svg", "-f", str(page), "-l", str(page), str(SIGNS / pdf), f"{d}/p.svg"], check=True)
        text = Path(f"{d}/p.svg").read_text()
    out = []
    for m in re.finditer(r'<path ([^>]*?)d="([^"]+)"([^>]*)>', text):
        attrs = m.group(1) + m.group(3)
        if f'stroke-width="{width}"' not in attrs or "dasharray" in attrs:
            continue
        if curves and not re.fullmatch(r"M[^MLZ]+(C[^MLZ]+)+", m.group(2).strip()):
            continue
        t = re.search(r"matrix\(([^)]+)\)", attrs)
        a, b, c, e, f, g = map(float, t.group(1).split(",")) if t else (1, 0, 0, 1, 0, 0)
        at = lambda x, y: (a * x + c * y + f, b * x + e * y + g)
        line, pen = [], (0.0, 0.0)
        for cmd, args in re.findall(r"([MLC])([^MLCZ]*)", m.group(2)):
            n = list(map(float, args.split()))
            if cmd == "C":
                (x1, y1, x2, y2, x3, y3), (x0, y0) = n, pen
                for k in range(1, 17):
                    u = k / 16
                    v = 1 - u
                    line.append(at(v**3 * x0 + 3 * v * v * u * x1 + 3 * v * u * u * x2 + u**3 * x3, v**3 * y0 + 3 * v * v * u * y1 + 3 * v * u * u * y2 + u**3 * y3))
                pen = (x3, y3)
            else:
                pen = (n[0], n[1])
                line.append(at(*pen))
        x0, y0, x1, y1 = box
        if line and all(x0 < x < x1 and y0 < y < y1 for x, y in line):
            out.append(line)
    return out


def chained(pieces: list[list[tuple[float, float]]]) -> list[tuple[float, float]]:
    """Pieces of an outline drawn end to end, in either direction, as one
    ring (those shorter than a point left out)."""
    pieces = [p for p in pieces if math.dist(p[0], p[-1]) > 1.0]
    ring = pieces.pop(0)
    while pieces:
        i, flip = min(((i, flip) for i in range(len(pieces)) for flip in (False, True)), key=lambda t: math.dist(ring[-1], pieces[t[0]][-1 if t[1] else 0]))
        piece = pieces.pop(i)
        ring += piece[::-1] if flip else piece
    return ring


def ring_path(ring: list[tuple[float, float]], h: float) -> tuple[str, float]:
    """A ring scaled to a height, its top left at the origin, simplified to
    a hundredth: its path data and width."""
    xs, ys = [x for x, _ in ring], [y for _, y in ring]
    k = h / (max(ys) - min(ys))
    ring = [((x - min(xs)) * k, (y - min(ys)) * k) for x, y in ring]
    # Simplified as two runs, the loop cut where it's farthest from its start.
    far = max(range(len(ring)), key=lambda i: math.dist(ring[0], ring[i]))
    points = simplified(ring[: far + 1], 0.01)[:-1] + simplified(ring[far:] + ring[:1], 0.01)[:-1]
    return f'M {" L ".join(f"{x:.3f} {y:.3f}" for x, y in points)} Z', (max(xs) - min(xs)) * k


def washington(sample: str) -> tuple[str, float]:
    """WSDOT Sign Fabrication Manual, Series M (10/25), M1-5A, the state
    route marker for guide sign use only, at 24 in: the profile white, 24
    in tall (its table's A; B, 20, is the base), black Series C numerals
    13, 11 or 8 in tall for 1, 2 or 3 digits, their top 4, 5 or 6-1/2 in
    below its, spaced about its middle. The profile is the drawing's own,
    a closed run of short strokes."""
    h = 24.0
    cap, top = {1: (13.0, 4.0), 2: (11.0, 5.0), 3: (8.0, 6.5)}[len(sample)]
    profile = [pt for line in strokes("signs-us-wa/SeriesM.pdf", 8, "0.5", (0, 0, 612, 792)) for pt in line[1:]]
    d, w = ring_path(profile, h)
    nw = letters.width("C", sample, cap)
    body = [
        f'<path fill="rgb(255,255,255)" d="{d}"/>',
        f'<rect fill="rgb(0,0,0)" x="{(w - nw) / 2}" y="{top}" width="{nw}" height="{cap}"/>',
    ]
    return svg(w, h, body), w


def oregon(sample: str) -> tuple[str, float]:
    """ODOT Oregon Standard Drawings TM212 (2024; 30-JUN-2021), Oregon route
    signs, its route shields for use as legend on regulatory and guide
    signs, 24 in tall: 24 wide for 1 or 2 digits, 12 in Series C 4-1/2 in
    below the top; 30 wide for 3, 11 in Series C 5 in below it; white with
    black numerals, spaced about the center line. The outline is the
    drawing's own."""
    three = len(sample) > 2
    h = 24.0
    cap, top = (11.0, 5.0) if three else (12.0, 4.5)
    box = (300, 100, 500, 260) if three else (120, 100, 280, 260)
    d, w = ring_path(chained(strokes("signs-us-or/TM212.pdf", 1, "0.48", box, curves=True)), h)
    nw = letters.width("C", sample, cap)
    body = [
        f'<path fill="rgb(255,255,255)" d="{d}"/>',
        f'<rect fill="rgb(0,0,0)" x="{(w - nw) / 2}" y="{top}" width="{nw}" height="{cap}"/>',
    ]
    return svg(w, h, body), w


TEXAS = {"TEXAS": "TX", "LOOP": "TX-Loop", "SPUR": "TX-Spur", "FM": "TX-FM", "RM": "TX-RM", "PARK": "TX-Park", "BELTWAY": "TX-Beltway"}
SAMPLES = {2: "35", 3: "357", 4: "1960"}


def main() -> None:
    out = SIGNVECS / "US" / "TX"
    out.mkdir(parents=True, exist_ok=True)
    for word, name in TEXAS.items():
        for digits, sample in SAMPLES.items():
            text, w = texas(word, sample)
            path = out / f"TxDOT-SHSD-3-22-{name}-{digits}.svg"
            path.write_text(text)
            print(f"{path.name}: {w:.0f} x 24 in")
    out = SIGNVECS / "US" / "CA"
    out.mkdir(parents=True, exist_ok=True)
    for digits, sample in {2: "99", 3: "999"}.items():
        text, w = california(sample)
        path = out / f"Caltrans-G28-1-{digits}.svg"
        path.write_text(text)
        print(f"{path.name}: {w:.0f} x 32 in")
    out = SIGNVECS / "US" / "OK"
    out.mkdir(parents=True, exist_ok=True)
    for digits, sample in {2: "74", 3: "259"}.items():
        text, w = oklahoma(sample)
        path = out / f"ODOT-T-121-{digits}.svg"
        path.write_text(text)
        print(f"{path.name}: {w:.0f} x 24 in")
    out = SIGNVECS / "US" / "WA"
    out.mkdir(parents=True, exist_ok=True)
    for digits, sample in {1: "5", 2: "20", 3: "512"}.items():
        text, w = washington(sample)
        path = out / f"WSDOT-M1-5A-{digits}.svg"
        path.write_text(text)
        print(f"{path.name}: {w:.1f} x 24 in")
    out = SIGNVECS / "US" / "MT"
    out.mkdir(parents=True, exist_ok=True)
    text, w = montana("44")
    (out / "MDT-M1-5.2.svg").write_text(text)
    print("MDT-M1-5.2.svg: 24 x 24 in")
    out = SIGNVECS / "US" / "NM"
    out.mkdir(parents=True, exist_ok=True)
    text, w = new_mexico("14")
    (out / "NMDOT-M1-NM-5.svg").write_text(text)
    print("NMDOT-M1-NM-5.svg: 24 x 24 in")
    out = SIGNVECS / "US" / "OR"
    out.mkdir(parents=True, exist_ok=True)
    for digits, sample in {2: "00", 3: "000"}.items():
        text, w = oregon(sample)
        path = out / f"ODOT-TM212-{digits}.svg"
        path.write_text(text)
        print(f"{path.name}: {w:.1f} x 24 in")


if __name__ == "__main__":
    main()
