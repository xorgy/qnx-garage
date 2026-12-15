"""Aerial imagery (Bing, as the OSM editors use it) of a road approaching
a junction: a strip turned so traffic drives up the page, with the
distance back from the junction marked down its side, and the mapped
centrelines drawn faintly over it."""

from __future__ import annotations

import io
import math
import re

from PIL import Image, ImageDraw, ImageFont

from . import geo, http
from .config import cache_dir

# The tile address JOSM is given (its imagery metadata, with the
# generation in use).
BING = "https://ecn.t{s}.tiles.virtualearth.net/tiles/a{q}.jpeg?g=15642&pr=odbl"
TILE = 256
# A tile Bing sends where it has no imagery is small and blank.
EMPTY_BYTES = 1500


def _quadkey(x: int, y: int, z: int) -> str:
    q = []
    for i in range(z, 0, -1):
        m = 1 << (i - 1)
        q.append(str((1 if x & m else 0) + (2 if y & m else 0)))
    return "".join(q)


def world(lon: float, lat: float, z: int) -> tuple[float, float]:
    """Web Mercator pixel coordinates at zoom `z`."""
    n = TILE * 2 ** z
    la = math.radians(lat)
    return ((lon + 180) / 360 * n, (1 - math.log(math.tan(la) + 1 / math.cos(la)) / math.pi) / 2 * n)


def tile(x: int, y: int, z: int) -> Image.Image | None:
    path = cache_dir("bing") / f"{z}_{x}_{y}.jpg"
    if path.exists():
        data = path.read_bytes()
    else:
        data = http.get(BING.format(s=(x + y) % 4, q=_quadkey(x, y, z)), kind="bing-raw")
        path.write_bytes(data)
    if len(data) < EMPTY_BYTES:
        return None
    return Image.open(io.BytesIO(data)).convert("RGB")


def mosaic(bounds: tuple[float, float, float, float], z: int) -> tuple[Image.Image, float, float, int]:
    """Tiles covering (min_x, min_y, max_x, max_y) world pixels: the image,
    its origin, and how many tiles had no imagery."""
    x0, y0, x1, y1 = (int(bounds[0] // TILE), int(bounds[1] // TILE), int(bounds[2] // TILE), int(bounds[3] // TILE))
    im = Image.new("RGB", ((x1 - x0 + 1) * TILE, (y1 - y0 + 1) * TILE), (40, 40, 40))
    missing = 0
    for tx in range(x0, x1 + 1):
        for ty in range(y0, y1 + 1):
            t = tile(tx, ty, z)
            if t is None:
                missing += 1
                continue
            im.paste(t, ((tx - x0) * TILE, (ty - y0) * TILE))
    return im, x0 * TILE, y0 * TILE, missing


def _font(size: int):
    for f in ("/usr/share/fonts/noto/NotoSans-Bold.ttf", "/usr/share/fonts/TTF/DejaVuSans-Bold.ttf"):
        try:
            return ImageFont.truetype(f, size)
        except OSError:
            continue
    return ImageFont.load_default()


def ribbon(line: list[tuple[float, float]], before: float = 160.0, after: float = 30.0, width: float = 50.0,
           mpp: float = 0.14, z: int = 20, lines: list[tuple[list[tuple[float, float]], tuple[int, int, int, int]]] = (),
           ticks: float = 20.0, across: float = 0.0, band: float = 3.0) -> tuple[bytes, dict]:
    """Imagery along a road arriving at a junction (`line`, in driving
    order, ending there), straightened so traffic drives up the page:
    `before` metres back and `after` on (straight on past its end),
    `width` across, at `mpp` metres a pixel. `lines` are drawn over it:
    (points, RGBA). `across` moves the strip's middle that many metres to
    the right of the line."""
    W, H = int(width / mpp), int((before + after) / mpp)
    total = geo.length(line)
    end_bearing = geo.bearing(geo.point_at(line, max(0.0, total - 15.0))[0], line[-1])

    def frame(s: float) -> tuple[tuple[float, float], float]:
        """The centreline `s` metres back from the junction (negative: on
        past it), and the heading there, smoothed over a few metres."""
        if s <= 0:
            th = math.radians(end_bearing)
            return geo.offset(line[-1], -s * math.sin(th), -s * math.cos(th)), end_bearing
        d = total - s
        a = geo.point_at(line, max(0.0, d - 6.0))[0]
        b = geo.point_at(line, min(total, d + 6.0))[0]
        return geo.point_at(line, d)[0], geo.bearing(a, b)

    def ground(u: float, s: float) -> tuple[float, float]:
        p, b = frame(s)
        th = math.radians(b)
        e = (u - W / 2) * mpp + across
        return geo.offset(p, math.cos(th) * e, -math.sin(th) * e)

    rows = []
    v = 0.0
    while v < H:
        rows.append(v)
        v += band / mpp
    rows.append(float(H))
    corners = [ground(u, v * mpp - after) for v in rows for u in (0, W)]
    for zoom in (z, z - 1):
        px = [world(lon, lat, zoom) for lon, lat in corners]
        bounds = (min(p[0] for p in px), min(p[1] for p in px), max(p[0] for p in px), max(p[1] for p in px))
        im, ox, oy, missing = mosaic(bounds, zoom)
        if missing == 0 or zoom == z - 1:
            break
    mesh = []
    for v0, v1 in zip(rows, rows[1:]):
        q = []
        for u, v in ((0, v0), (0, v1), (W, v1), (W, v0)):
            x, y = world(*ground(u, v * mpp - after), zoom)
            q += [x - ox, y - oy]
        mesh.append(((0, int(v0), W, int(math.ceil(v1))), q))
    out = im.transform((W, H), Image.MESH, mesh, resample=Image.BICUBIC)
    draw = ImageDraw.Draw(out, "RGBA")
    ext = [frame(s)[0] for s in (-after - 5.0, 0.0)]
    centre = line + [ext[0]]

    def to_px(p: tuple[float, float]) -> tuple[float, float] | None:
        along, off, _ = geo.project(centre, p)
        if abs(off) > width:
            return None
        return (W / 2 + (off - across) / mpp, (after + (total - along)) / mpp)

    for pts, color in lines:
        xy = [to_px(p) for p in pts]
        run: list = []
        for q in xy + [None]:
            if q is None:
                if len(run) >= 2:
                    draw.line(run, fill=color, width=1)
                run = []
            else:
                run.append(q)
    font = _font(max(12, int(2.0 / mpp)))
    d0 = 0.0
    while d0 <= before:
        y = (after + d0) / mpp
        draw.line([(0, y), (18, y)], fill=(255, 255, 0, 255), width=2)
        draw.line([(W - 18, y), (W, y)], fill=(255, 255, 0, 255), width=2)
        draw.text((21, y - font.size / 2), f"{int(d0)}", fill=(255, 255, 0, 255), font=font, stroke_width=2, stroke_fill=(0, 0, 0, 255))
        d0 += ticks
    jy, jx = after / mpp, W / 2 - across / mpp
    draw.line([(jx - 12, jy), (jx + 12, jy)], fill=(255, 0, 255, 220), width=2)
    buf = io.BytesIO()
    out.save(buf, "JPEG", quality=88)
    return buf.getvalue(), {"zoom": zoom, "mpp": mpp, "before": before, "after": after, "width": width, "across": across, "missing_tiles": missing}
