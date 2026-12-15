"""Small-scale geometry: metres, bearings and polylines in lon/lat."""

import math

R = 6_371_008.8


def meters(a: tuple[float, float], b: tuple[float, float]) -> float:
    lat = math.radians((a[1] + b[1]) / 2)
    dx = math.radians(b[0] - a[0]) * math.cos(lat) * R
    dy = math.radians(b[1] - a[1]) * R
    return math.hypot(dx, dy)


def bearing(a: tuple[float, float], b: tuple[float, float]) -> float:
    lat = math.radians((a[1] + b[1]) / 2)
    dx = math.radians(b[0] - a[0]) * math.cos(lat)
    dy = math.radians(b[1] - a[1])
    return math.degrees(math.atan2(dx, dy)) % 360


def turn(a: float, b: float) -> float:
    """Signed degrees from bearing `a` to `b`, right positive."""
    return (b - a + 180) % 360 - 180


def offset(p: tuple[float, float], east: float, north: float) -> tuple[float, float]:
    lat = math.radians(p[1])
    return (p[0] + math.degrees(east / (R * math.cos(lat))), p[1] + math.degrees(north / R))


def local(origin: tuple[float, float], p: tuple[float, float]) -> tuple[float, float]:
    """`p` as metres east and north of `origin`."""
    lat = math.radians(origin[1])
    return (math.radians(p[0] - origin[0]) * math.cos(lat) * R, math.radians(p[1] - origin[1]) * R)


def length(line: list[tuple[float, float]]) -> float:
    return sum(meters(a, b) for a, b in zip(line, line[1:]))


def cumulative(line: list[tuple[float, float]]) -> list[float]:
    out = [0.0]
    for a, b in zip(line, line[1:]):
        out.append(out[-1] + meters(a, b))
    return out


def point_at(line: list[tuple[float, float]], d: float) -> tuple[tuple[float, float], float]:
    """The point `d` metres along, and the bearing there."""
    along = cumulative(line)
    d = max(0.0, min(d, along[-1]))
    for i in range(len(line) - 1):
        if along[i + 1] >= d or i == len(line) - 2:
            seg = along[i + 1] - along[i]
            t = (d - along[i]) / seg if seg > 0 else 0.0
            a, b = line[i], line[i + 1]
            return (a[0] + (b[0] - a[0]) * t, a[1] + (b[1] - a[1]) * t), bearing(a, b)
    return line[-1], 0.0


def project(line: list[tuple[float, float]], p: tuple[float, float]) -> tuple[float, float, float]:
    """Where `p` falls on `line`: (metres along, metres off it, right
    positive, bearing of the line there)."""
    best = (math.inf, 0.0, 0.0, 0.0)
    walked = 0.0
    for a, b in zip(line, line[1:]):
        ax, ay = local(a, a)
        bx, by = local(a, b)
        px, py = local(a, p)
        seg2 = bx * bx + by * by
        t = max(0.0, min(1.0, (px * bx + py * by) / seg2)) if seg2 > 0 else 0.0
        cx, cy = bx * t, by * t
        dist = math.hypot(px - cx, py - cy)
        side = 1.0 if (bx * py - by * px) < 0 else -1.0
        if dist < best[0]:
            best = (dist, walked + math.sqrt(seg2) * t, side * dist, bearing(a, b))
        walked += math.sqrt(seg2)
    return best[1], best[2], best[3]


def tail(line: list[tuple[float, float]], meters_: float) -> list[tuple[float, float]]:
    """The last `meters_` of a line."""
    along = cumulative(line)
    start = along[-1] - meters_
    out = []
    for i, p in enumerate(line):
        if along[i] >= start:
            if not out and i > 0:
                out.append(point_at(line, start)[0])
            out.append(p)
    return out or line[-1:]


def head(line: list[tuple[float, float]], meters_: float) -> list[tuple[float, float]]:
    along = cumulative(line)
    out = [p for i, p in enumerate(line) if along[i] <= meters_]
    if len(out) < len(line):
        out.append(point_at(line, meters_)[0])
    return out


def simplify(line: list[tuple[float, float]], tolerance: float) -> list[tuple[float, float]]:
    """`line` with the points that stray less than `tolerance` metres from
    it left out (Douglas–Peucker)."""
    if len(line) < 3:
        return list(line)
    keep = [False] * len(line)
    keep[0] = keep[-1] = True
    stack = [(0, len(line) - 1)]
    while stack:
        i, j = stack.pop()
        far, at = 0.0, -1
        for k in range(i + 1, j):
            d = abs(project([line[i], line[j]], line[k])[1])
            if d > far:
                far, at = d, k
        if far > tolerance:
            keep[at] = True
            stack += [(i, at), (at, j)]
    return [p for p, k in zip(line, keep) if k]


bearing_of = bearing


class Near:
    """Lines indexed for what lies near them: how far a point is, and the
    bearing of the nearest line there."""

    CELL = 500.0

    def __init__(self, lines: list[list[tuple[float, float]]]):
        self.origin = lines[0][0]
        self.cells: dict[tuple[int, int], list[tuple[tuple[float, float], tuple[float, float]]]] = {}
        for line in lines:
            for a, b in zip(line, line[1:]):
                (ax, ay), (bx, by) = local(self.origin, a), local(self.origin, b)
                for cx in range(int(min(ax, bx) // self.CELL) - 1, int(max(ax, bx) // self.CELL) + 2):
                    for cy in range(int(min(ay, by) // self.CELL) - 1, int(max(ay, by) // self.CELL) + 2):
                        self.cells.setdefault((cx, cy), []).append((a, b))

    def nearest(self, p: tuple[float, float], bearing: float | None = None, within: float = 35.0) -> float:
        """Metres to the nearest line (inf beyond a cell of every one), of
        those heading within `within` degrees of `bearing` if it's given."""
        x, y = local(self.origin, p)
        best = math.inf
        for a, b in self.cells.get((int(x // self.CELL), int(y // self.CELL)), ()):
            if bearing is not None and abs(turn(bearing_of(a, b), bearing)) > within:
                continue
            best = min(best, abs(project([a, b], p)[1]))
        return best
