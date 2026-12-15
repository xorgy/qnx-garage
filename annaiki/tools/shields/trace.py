"""Route markers traced from their jurisdictions' drawings.

A DOT's drawing of its marker (a page of a vector PDF, or a scan) is
rendered at a high resolution, its dimension lines and annotations cleaned
away, and each color of the sign traced (potrace) into a plain SVG of the
marker alone: its blank, its shapes in their colors, and in place of the
sample numerals a box, in the legend's color, of the numerals' size,
which the tile build takes as where the route's number goes (with the
series the drawing specifies). Run `python trace.py` to (re)make every
marker in `markers.py` under ~/Downloads/osm-proc/signvecs."""

from __future__ import annotations

import subprocess
import sys
import tempfile
from dataclasses import dataclass, field
from pathlib import Path

import numpy as np
from PIL import Image
from scipy import ndimage

OSM = Path.home() / "Downloads" / "osm-proc"
SIGNS = OSM
SIGNVECS = OSM / "signvecs"


@dataclass
class Layer:
    """A color of the sign: the drawing's pixels near `source` (RGB), painted
    `paint`. `blank` fills the layer's holes, for a blank whose drawing is its
    border alone (the paper standing for its white)."""

    source: tuple[int, int, int]
    paint: tuple[int, int, int]
    tolerance: int = 90
    blank: bool = False
    # Gaps in the layer (a border broken for a dimension, a dimension line
    # drawn across a fill in the paper's color) closed, up to this many
    # points.
    close_pt: float = 0.0
    # A blank's own border beyond the drawing's, in points (a white border
    # for guide signs the drawing leaves to the paper).
    grow_pt: float = 0.0


@dataclass
class Marker:
    """One marker: `page` of `pdf` (relative to osm-proc), the sign within
    `crop` (x0, y0, x1, y1 in page widths and heights), its layers bottom to
    top, the sample numerals' box (in the crop's fractions) and the color
    the legend is lettered in."""

    out: str
    pdf: str
    page: int
    crop: tuple[float, float, float, float]
    layers: list[Layer]
    numerals: tuple[float, float, float, float]
    legend: tuple[int, int, int] = (0, 0, 0)
    # Erased before tracing (crop fractions): annotations on the sign.
    erase: list[tuple[float, float, float, float]] = field(default_factory=list)
    # Rules thinner than this many points are dimension lines.
    hairline_pt: float = 1.2
    # Degrees the page is turned (counterclockwise) to stand the sign up.
    rotate: int = 0
    # The blank and its border as the drawing dimensions them rather than
    # as traced, where dimension lines cross and arrows touch them: a
    # rounded rectangle about the border's outer edge, its corner radius and
    # border width in shares of its height, white within black. The layers
    # are then what lies inside the border.
    frame: tuple[float, float] | None = None
    # Shapes smaller than this share of the sign are annotations (ticks,
    # arrowheads, dimension letters).
    speck: float = 0.0004
    dpi: int = 1200


def render(m: Marker) -> np.ndarray:
    """The crop as RGB pixels, the page turned upright first."""
    with tempfile.TemporaryDirectory() as d:
        subprocess.run(["pdftoppm", "-f", str(m.page), "-l", str(m.page), "-r", str(m.dpi), "-png", str(SIGNS / m.pdf), f"{d}/p"], check=True)
        Image.MAX_IMAGE_PIXELS = None
        page = Image.open(next(Path(d).glob("p*.png"))).convert("RGB")
        if m.rotate:
            page = page.rotate(m.rotate, expand=True)
        w, h = page.size
        x0, y0, x1, y1 = m.crop
        page = page.crop((int(x0 * w), int(y0 * h), int(x1 * w), int(y1 * h)))
        return np.array(page).astype(np.int32)


def nearest(px: np.ndarray, palette: list[tuple[int, int, int]]) -> np.ndarray:
    """Each pixel's nearest color of the palette, by index."""
    d = np.stack([np.abs(px - np.array(c)).sum(axis=2) for c in palette])
    return d.argmin(axis=0)


def without_hairlines(mask: np.ndarray, px_per_pt: float, hairline_pt: float) -> np.ndarray:
    """The mask less what's thinner than a hairline: an opening, then what
    the opening took from shapes put back where it touches them."""
    r = max(1, int(round(hairline_pt * px_per_pt / 2)))
    structure = np.ones((2 * r + 1, 2 * r + 1), bool)
    opened = ndimage.binary_opening(mask, structure=structure)
    return ndimage.binary_dilation(opened, structure=structure) & mask


def rounded(x0: float, y0: float, x1: float, y1: float, r: float) -> str:
    """Path data for a rounded rectangle."""
    return (f"M {x0 + r} {y0} H {x1 - r} A {r} {r} 0 0 1 {x1} {y0 + r} V {y1 - r} A {r} {r} 0 0 1 {x1 - r} {y1} "
            f"H {x0 + r} A {r} {r} 0 0 1 {x0} {y1 - r} V {y0 + r} A {r} {r} 0 0 1 {x0 + r} {y0} Z")


def trace(mask: np.ndarray) -> str:
    """Potrace's path data for a mask, in its pixels (y down)."""
    with tempfile.TemporaryDirectory() as d:
        img = Image.fromarray(np.where(mask, 0, 255).astype(np.uint8))
        img.save(f"{d}/m.pbm")
        subprocess.run(["potrace", "-s", "--flat", "-u", "1", "-t", "4", "-a", "1.0", "-O", "0.2", f"{d}/m.pbm", "-o", f"{d}/m.svg"], check=True)
        svg = Path(f"{d}/m.svg").read_text()
    # One path, in potrace's 10x units under a flipped transform.
    import re
    t = re.search(r'transform="translate\(([-\d.]+),([-\d.]+)\) scale\(([-\d.]+),([-\d.]+)\)"', svg)
    ds = re.findall(r' d="([^"]+)"', svg)
    return t.groups(), " ".join(ds)


def build(m: Marker) -> Path:
    px = render(m)
    h, w = px.shape[:2]
    px_per_pt = m.dpi / 72.0
    for e in m.erase:
        px[int(e[1] * h):int(e[3] * h), int(e[0] * w):int(e[2] * w)] = 255
    nb = m.numerals
    box = np.zeros((h, w), bool)
    box[int(nb[1] * h):int(nb[3] * h), int(nb[0] * w):int(nb[2] * w)] = True
    # Each pixel as the color of the sign (or the paper) it's nearest.
    palette = [(255, 255, 255)] + list(dict.fromkeys([layer.source for layer in m.layers] + [m.legend]))
    which = nearest(px, palette)
    mask_of = lambda color: which == palette.index(color)
    # The numerals: shapes in the legend's color wholly within their box.
    shapes, n = ndimage.label(without_hairlines(mask_of(m.legend), px_per_pt, m.hairline_pt))
    inside = [i + 1 for i, sl in enumerate(ndimage.find_objects(shapes)) if box[sl[0].start, sl[1].start] and box[sl[0].stop - 1, sl[1].stop - 1]]
    legend = np.isin(shapes, inside)
    ys, xs = np.where(legend)
    assert len(ys), f"{m.out}: no numerals in their box"
    nx0, ny0, nx1, ny1 = xs.min(), ys.min(), xs.max() + 1, ys.max() + 1
    paths, ink = [], np.zeros((h, w), bool)
    inside = np.ones((h, w), bool)
    if m.frame:
        # The border's edges: the rows and columns it runs most of.
        black = without_hairlines(mask_of((0, 0, 0)), px_per_pt, m.hairline_pt)
        rows, cols = black.sum(axis=1), black.sum(axis=0)
        ys, xs = np.flatnonzero(rows > 0.6 * rows.max()), np.flatnonzero(cols > 0.6 * cols.max())
        fx0, fy0, fx1, fy1 = xs[0], ys[0], xs[-1] + 1, ys[-1] + 1
        radius, border = (share * (fy1 - fy0) for share in m.frame)
        paths.append(f'<path fill="rgb(255,255,255)" d="{rounded(fx0, fy0, fx1, fy1, radius)}"/>')
        inner = (fx0 + border, fy0 + border, fx1 - border, fy1 - border, radius - border)
        paths.append(f'<path fill="rgb(0,0,0)" fill-rule="evenodd" d="{rounded(fx0, fy0, fx1, fy1, radius)} {rounded(*inner)}"/>')
        ink[fy0:fy1, fx0:fx1] = True
        # Clear of the border by a hairline, so what touches it falls away.
        gap = int(np.ceil(border + m.hairline_pt * px_per_pt))
        inside[:] = False
        inside[fy0 + gap:fy1 - gap, fx0 + gap:fx1 - gap] = True
    for layer in m.layers:
        mask = without_hairlines(mask_of(layer.source), px_per_pt, m.hairline_pt) & inside
        ink |= mask
        if not layer.blank:
            lab, n = ndimage.label(mask)
            if n:
                sizes = ndimage.sum(mask, lab, range(1, n + 1))
                mask &= np.isin(lab, 1 + np.flatnonzero(sizes >= m.speck * h * w))
        if layer.source == m.legend and layer.paint == m.legend:
            # The sample numerals out: their box stands for them.
            mask &= ~legend
        else:
            # What lies under them, whole.
            mask |= ndimage.binary_fill_holes(mask) & box
        if layer.close_pt:
            r = int(round(layer.close_pt * px_per_pt))
            mask = ndimage.binary_closing(np.pad(mask, r), structure=np.ones((2 * r + 1, 2 * r + 1), bool))[r:-r, r:-r]
        if layer.blank:
            mask = ndimage.binary_fill_holes(mask)
            # The sign: its largest shape.
            lab, n = ndimage.label(mask)
            if n > 1:
                mask = lab == 1 + np.argmax(ndimage.sum(mask, lab, range(1, n + 1)))
            if layer.grow_pt:
                r = int(round(layer.grow_pt * px_per_pt))
                yy, xx = np.ogrid[-r:r + 1, -r:r + 1]
                mask = ndimage.binary_dilation(mask, structure=xx * xx + yy * yy <= r * r)
                ink |= mask
        (tx, ty, sx, sy), d = trace(mask)
        paths.append(f'<path fill="rgb{layer.paint}" transform="translate({tx},{ty}) scale({sx},{sy})" d="{d}"/>')
    ys, xs = np.where(ink)
    x0, y0, x1, y1 = xs.min(), ys.min(), xs.max() + 1, ys.max() + 1
    svg = [f'<svg xmlns="http://www.w3.org/2000/svg" viewBox="{x0} {y0} {x1 - x0} {y1 - y0}" width="{x1 - x0}" height="{y1 - y0}">']
    svg += paths
    svg.append(f'<rect fill="rgb{m.legend}" x="{nx0}" y="{ny0}" width="{nx1 - nx0}" height="{ny1 - ny0}"/>')
    svg.append("</svg>")
    out = SIGNVECS / m.out
    out.parent.mkdir(parents=True, exist_ok=True)
    out.write_text("\n".join(svg))
    print(f"{m.out}: {x1 - x0}x{y1 - y0} px; numerals {(nx1 - nx0) / (y1 - y0):.3f} wide, {(ny1 - ny0) / (y1 - y0):.3f} tall, top {(ny0 - y0) / (y1 - y0):.3f}")
    return out


if __name__ == "__main__":
    sys.path.insert(0, str(Path(__file__).parent))
    from markers import MARKERS

    only = set(sys.argv[1:])
    for m in MARKERS:
        if not only or any(o in m.out for o in only):
            build(m)
