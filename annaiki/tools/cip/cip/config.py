"""Areas, paths and credentials."""

import json
import os
import subprocess
import tomllib
from dataclasses import dataclass, field
from pathlib import Path

TOOLS = Path(__file__).resolve().parent.parent
REPO = TOOLS.parent.parent
BIN = REPO / "target" / "release"
DATA = Path(os.environ.get("CIP_DATA", Path.home() / "Downloads" / "osm-proc" / "cip"))
MAPILLARY_TOKEN_FILE = Path(os.environ.get("CIP_MAPILLARY_TOKEN", Path.home() / "rnd" / "mapillary_token.toml"))
USER_AGENT = "annaiki-cip/0.1"


@dataclass
class Area:
    name: str
    bbox: tuple[float, float, float, float]
    margin: float
    focus_refs: list[str] = field(default_factory=list)
    focus_names: list[str] = field(default_factory=list)
    place: str = ""
    # A trip's area: its lines both ways, sites within `corridor` metres of
    # them, and roads fetched within `reach`.
    lines: list[list[tuple[float, float]]] = field(default_factory=list)
    corridor: float = 0.0
    reach: float = 0.0
    _near: object = None

    @property
    def dir(self) -> Path:
        d = DATA / self.name
        d.mkdir(parents=True, exist_ok=True)
        return d

    @property
    def fetch_bbox(self) -> tuple[float, float, float, float]:
        w, s, e, n = self.bbox
        m = self.margin
        return (w - m, s - m, e + m, n + m)

    def contains(self, lon: float, lat: float) -> bool:
        w, s, e, n = self.bbox
        if not (w <= lon <= e and s <= lat <= n):
            return False
        return not self.lines or self.near((lon, lat)) <= self.corridor

    def near(self, p: tuple[float, float], bearing: float | None = None) -> float:
        """Metres from the trip's lines (those heading `bearing`, if given)."""
        from .geo import Near

        if self._near is None:
            self._near = Near(self.lines)
        return self._near.nearest(p, bearing)

    def on_route(self, p: tuple[float, float], bearing: float, within: float = 20.0) -> bool:
        """Whether a road at `p` heading `bearing` is the trip's."""
        return self.near(p, bearing) <= within


def area(name: str) -> Area:
    path = Path(name)
    if not path.exists():
        path = TOOLS / "areas" / f"{name}.toml"
    t = tomllib.loads(path.read_text())
    f = t.get("focus", {})
    if "trip" not in t:
        return Area(t["name"], tuple(t["bbox"]), t.get("margin", 0.03), f.get("refs", []), f.get("names", []), t.get("place", ""))
    trip = t["trip"]
    lines = trip_lines(t["name"], [tuple(p) for p in trip["ends"]], DATA.parent / trip["plan_with"])
    corridor = trip.get("corridor", 150.0)
    pad = corridor / 80_000
    pts = [p for line in lines for p in line]
    bbox = (min(p[0] for p in pts) - pad, min(p[1] for p in pts) - pad, max(p[0] for p in pts) + pad, max(p[1] for p in pts) + pad)
    return Area(t["name"], bbox, 0.0, f.get("refs", []), f.get("names", []), t.get("place", ""), lines, corridor, trip.get("reach", 1500.0))


def trip_lines(name: str, ends: list[tuple[float, float]], akr: Path) -> list[list[tuple[float, float]]]:
    """The trip between `ends`, each way, as planned on `akr`; kept with
    the area's data, so the area stays put as data changes."""
    keep = DATA / name / "trip.json"
    if keep.exists():
        return [[tuple(p) for p in line] for line in json.loads(keep.read_text())]
    lines = []
    for a, b in (ends, ends[::-1]):
        out = subprocess.run([str(BIN / "akr"), "route", str(akr), f"{a[0]},{a[1]}", f"{b[0]},{b[1]}", "--line"], capture_output=True, text=True, check=True)
        lines.append([tuple(p) for p in json.loads(out.stdout)])
    keep.parent.mkdir(parents=True, exist_ok=True)
    keep.write_text(json.dumps(lines))
    return lines


def mapillary_token() -> str:
    if tok := os.environ.get("MAPILLARY_TOKEN"):
        return tok
    return tomllib.loads(MAPILLARY_TOKEN_FILE.read_text())["mapillary"]["access_token"]


def cache_dir(kind: str) -> Path:
    d = DATA / "cache" / kind
    d.mkdir(parents=True, exist_ok=True)
    return d
