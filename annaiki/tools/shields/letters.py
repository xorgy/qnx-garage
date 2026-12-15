"""FHWA lettering from the Roadgeek 2014 UFO sources, as SVG path data."""

from __future__ import annotations

from functools import lru_cache
from pathlib import Path

from fontTools.pens.boundsPen import BoundsPen
from fontTools.pens.svgPathPen import SVGPathPen
from fontTools.pens.transformPen import TransformPen
from fontTools.ufoLib import UFOReader

FONTS = Path.home() / "src" / "roadgeek-fonts"
NAMES = {str(d): n for d, n in enumerate(["zero", "one", "two", "three", "four", "five", "six", "seven", "eight", "nine"])}


class _Advance:
    width = 0


@lru_cache(maxsize=None)
def font(series: str):
    gs = UFOReader(FONTS / f"RG2014{series}.ufo").getGlyphSet()
    b = BoundsPen(gs)
    gs["H"].draw(b)
    return gs, b.bounds[3]  # glyphs, cap height (font units)


def advance(series: str, ch: str) -> float:
    gs, _ = font(series)
    a = _Advance()
    gs.readGlyph(NAMES.get(ch, ch), a)
    return a.width


def width(series: str, text: str, cap: float) -> float:
    """The run's width, lettered `cap` tall (its advances, less the last's
    side bearing as signs measure a legend: ink to ink)."""
    gs, capu = font(series)
    s = cap / capu
    total = sum(advance(series, c) for c in text)
    b = BoundsPen(gs)
    gs[NAMES.get(text[0], text[0])].draw(b)
    lead = b.bounds[0]
    b = BoundsPen(gs)
    gs[NAMES.get(text[-1], text[-1])].draw(b)
    trail = advance(series, text[-1]) - b.bounds[2]
    return (total - lead - trail) * s


def path(series: str, text: str, cap: float, x: float, baseline: float) -> str:
    """SVG path data for `text`, its ink beginning at `x`, on `baseline`
    (y down), `cap` tall."""
    gs, capu = font(series)
    s = cap / capu
    b = BoundsPen(gs)
    gs[NAMES.get(text[0], text[0])].draw(b)
    pen_x = x - b.bounds[0] * s
    out = []
    for c in text:
        name = NAMES.get(c, c)
        p = SVGPathPen(gs)
        gs[name].draw(TransformPen(p, (s, 0, 0, -s, pen_x, baseline)))
        out.append(p.getCommands())
        pen_x += advance(series, c) * s
    return " ".join(out)
