"""Mexico's route shields as drawings the tile builder reads: the federal
(SII-7), federal direct toll (SII-8) and state (SII-9) shields of SCT's
Manual de señalización vial y dispositivos de seguridad (2014, chapter
II.4, pages 15–16), which NOM-034-SCT2/SEDATU-2022 §6.4.1.1.2 refers to.

The manual gives the shields as small images, 3:4 as its Table II.4-4
sizes them. Their outlines (the white blank, its black border and the
band's rule) are traced from those images; their lettering is set in the
FHWA alphabets the builder matches legends against, which the manual's
series follow closely (Serie 3 ~ Series D, Serie 4 ~ C, Serie 5 ~ B):
"MEXICO", the toll road's "D", the state's abbreviation and sample
numerals.

    python3 mx_shields.py MANUAL.pdf FONTS_DIR OUT_DIR
"""

import re
import subprocess
import sys
import tempfile
from pathlib import Path

from fontTools.pens.boundsPen import BoundsPen
from fontTools.pens.svgPathPen import SVGPathPen
from fontTools.pens.transformPen import TransformPen
from fontTools.ufoLib import UFOReader
from PIL import Image, ImageChops, ImageDraw, ImageFilter

# Each shield's page in the manual (1-based) and its image there.
FEDERAL = (163, 0)
TOLL = (163, 1)
STATE = (164, 1)
# Traced at this many times the images' size.
SCALE = 8
# In the images' pixels: the federal shields' band, inside its border, and
# the toll shield's "D".
BAND = (17, 22, 143, 66)
DEE = (55, 150, 106, 196)


def image(pdf: Path, at: tuple[int, int], tmp: Path) -> Image.Image:
    page, index = at
    prefix = tmp / f"p{page}"
    subprocess.run(["pdfimages", "-f", str(page), "-l", str(page), "-png", str(pdf), str(prefix)], check=True)
    return Image.open(sorted(tmp.glob(f"p{page}-*.png"))[index]).convert("L")


def trace(mask: Image.Image, tmp: Path, name: str) -> str:
    """A 1-bit mask's black as SVG path data in the mask's pixels (y down)."""
    bmp = tmp / f"{name}.bmp"
    mask.save(bmp)
    svg = tmp / f"{name}.svg"
    subprocess.run(["potrace", "-s", "--flat", "-t", "8", "-a", "1.1", "-O", "0.4", "-o", str(svg), str(bmp)], check=True)
    text = svg.read_text()
    tx, ty, sx, sy = (float(v) for v in re.search(r'translate\(([-\d.]+),([-\d.]+)\) scale\(([-\d.]+),([-\d.]+)\)', text).groups())
    out = []
    for d in re.findall(r'<path d="([^"]+)"', text, re.S):
        tokens = re.findall(r"[MmLlCcZz]|-?[\d.]+", d)
        cur, start, cmd, i = (0.0, 0.0), (0.0, 0.0), "M", 0
        while i < len(tokens):
            t = tokens[i]
            if t.isalpha():
                cmd = t
                i += 1
                if cmd in "Zz":
                    out.append("Z")
                    cur = start
                continue
            n = 6 if cmd in "Cc" else 2
            vals = [float(v) for v in tokens[i:i + n]]
            i += n
            pts = []
            for j in range(0, n, 2):
                x, y = vals[j], vals[j + 1]
                if cmd.islower():
                    x, y = cur[0] + x, cur[1] + y
                pts.append((x, y))
            cur = pts[-1]
            if cmd in "Mm":
                start = cur
            out.append(cmd.upper() + " " + " ".join(f"{tx + x * sx:.1f} {ty + y * sy:.1f}" for x, y in pts))
            # Pairs after a move are lines.
            cmd = {"M": "L", "m": "l"}.get(cmd, cmd)
    return " ".join(out)


def outlines(img: Image.Image, cleared: list[tuple[int, int, int, int]], tmp: Path, name: str) -> tuple[str, str]:
    """An image's blank (all within the hairline round it) and its border,
    traced; the `cleared` boxes (its lettering) left out of the border."""
    big = img.resize((img.width * SCALE, img.height * SCALE), Image.BICUBIC)
    edge = big.point(lambda v: 0 if v < 245 else 255)
    for corner in ((0, 0), (edge.width - 1, 0), (0, edge.height - 1), (edge.width - 1, edge.height - 1)):
        ImageDraw.floodfill(edge, corner, 128)
    # Black where the blank is, white outside it.
    outside = edge.point(lambda v: 255 if v == 128 else 0)
    # The border: the black well inside the blank's edge, not the hairline
    # drawn round it.
    inner = outside.filter(ImageFilter.MaxFilter(2 * SCALE + 1))
    black = ImageChops.lighter(big.point(lambda v: 0 if v < 128 else 255), inner).convert("1")
    draw = ImageDraw.Draw(black)
    for box in cleared:
        draw.rectangle([c * SCALE for c in box], fill=255)
    return trace(outside.convert("1"), tmp, name + "-blank"), trace(black, tmp, name + "-border")


class Lettering:
    """An FHWA series' outlines, from its UFO."""

    def __init__(self, ufo: Path):
        self.glyphs = UFOReader(str(ufo)).getGlyphSet()
        self.names = {chr(u): name for name, us in self.glyphs.getUnicodes().items() for u in us}
        self.widths = {}
        for c, name in self.names.items():
            g = type("Glyph", (), {})()
            self.glyphs.readGlyph(name, g)
            self.widths[c] = g.width
        b = BoundsPen(self.glyphs)
        self.glyphs[self.names["H"]].draw(b)
        self.cap = b.bounds[3] - b.bounds[1]

    def run(self, text: str, cx: float, baseline: float, cap: float) -> list[str]:
        """Each character's outline, the text centred on `cx`, its capitals
        `cap` tall on `baseline` (y down)."""
        k = cap / self.cap
        x = cx - sum(self.widths[c] for c in text) * k / 2
        out = []
        for c in text:
            g = self.glyphs[self.names[c]]
            pen = SVGPathPen(self.glyphs)
            g.draw(TransformPen(pen, (k, 0, 0, -k, x, baseline)))
            out.append(pen.getCommands())
            x += self.widths[c] * k
        return out


def write(path: Path, w: int, h: int, blank: str, border: str, legend: list[str]):
    paths = [f'<path fill="#ffffff" fill-rule="evenodd" d="{blank}"/>', f'<path fill="#000000" fill-rule="evenodd" d="{border}"/>']
    paths += [f'<path fill="#000000" d="{d}"/>' for d in legend]
    path.write_text(f'<svg xmlns="http://www.w3.org/2000/svg" viewBox="0 0 {w} {h}" width="{w}" height="{h}">\n' + "\n".join(paths) + "\n</svg>\n")


def main(pdf: Path, fonts: Path, out: Path):
    out.mkdir(parents=True, exist_ok=True)
    series = {s: Lettering(fonts / f"RG2014{s}.ufo") for s in ("B", "C", "D")}
    with tempfile.TemporaryDirectory() as t:
        tmp = Path(t)
        fed, toll, state = image(pdf, FEDERAL, tmp), image(pdf, TOLL, tmp), image(pdf, STATE, tmp)
        w, h = fed.width * SCALE, fed.height * SCALE
        fed_blank, fed_border = outlines(fed, [BAND], tmp, "federal")
        toll_blank, toll_border = outlines(toll, [BAND, DEE], tmp, "toll")
        # The state shield's blank runs to the image's edge along its top
        # and sides, where its edge is drawn dark.
        state_blank, state_border = outlines(state, [], tmp, "state")

        mexico = series["C"].run("MEXICO", w / 2, 63.0 * SCALE, 33.0 * SCALE)
        for digits, sample, s in ((2, "15", "C"), (3, "200", "B")):
            cap = 0.30 * h
            write(out / f"MX-federal-{digits}.svg", w, h, fed_blank, fed_border, mexico + series[s].run(sample, w / 2, 0.70 * h, cap))
            # The toll road's number stands over its "D".
            legend = mexico + series[s].run(sample, w / 2, 0.615 * h, 0.25 * h) + series["C"].run("D", w / 2, 0.86 * h, 0.14 * h)
            write(out / f"MX-federal-toll-{digits}.svg", w, h, toll_blank, toll_border, legend)
            legend = series["D"].run("NL", w / 2, 0.285 * h, 0.13 * h) + series[s].run(sample, w / 2, 0.72 * h, cap)
            write(out / f"MX-state-{digits}.svg", w, h, state_blank, state_border, legend)


if __name__ == "__main__":
    main(Path(sys.argv[1]), Path(sys.argv[2]), Path(sys.argv[3]))
