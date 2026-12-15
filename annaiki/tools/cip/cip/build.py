"""An area's routing file, built from its OSM data the way Annaiki builds
its own, and what guidance makes of every decision point in it."""

import json
import shutil
import subprocess
from pathlib import Path

from . import osm
from .config import BIN, Area

# Area builds are small; the cap only guards against a runaway.
CAP = ["systemd-run", "--user", "--scope", "-q", "-p", "MemoryMax=8G", "-p", "MemorySwapMax=0"]


def run(cmd: list[str]) -> str:
    full = (CAP if shutil.which("systemd-run") else []) + cmd
    p = subprocess.run(full, capture_output=True, text=True)
    if p.returncode != 0:
        raise RuntimeError(f"{' '.join(cmd)} failed:\n{p.stderr[-2000:]}")
    return p.stdout


def fetch(area: Area) -> Path:
    """The area's roads from Overpass, as `area.osm`, and the boundaries
    of the states it's in, once, as `boundaries.osm`."""
    out = area.dir / "area.osm"
    out.write_bytes(osm.overpass_corridor(area.lines, area.reach) if area.lines else osm.overpass_area(area.fetch_bbox))
    bounds = area.dir / "boundaries.osm"
    if not bounds.exists():
        bounds.write_bytes(osm.overpass_boundaries(area.bbox))
    return out


def load(area: Area) -> osm.Data:
    """The area's roads, as last fetched."""
    return osm.read(area.dir / "area.osm")


def routing(d: osm.Data, out: Path, area: Area) -> Path:
    """`out` (.akr) built from `d` and the area's boundaries."""
    bounds = osm.read(area.dir / "boundaries.osm")
    whole = d.copy()
    whole.merge(bounds)
    pbf = out.with_suffix(".osm.pbf")
    rosm = out.with_suffix(".rosm")
    osm.write_pbf(whole, pbf)
    run([str(BIN / "annaiki-tilegen"), "ingest", str(pbf), str(rosm)])
    run([str(BIN / "annaiki-tilegen"), "route", str(rosm), str(out)])
    return out




def sites(akr: Path, bbox: tuple[float, float, float, float]) -> list[dict]:
    """Each way through each decision point in `bbox`, with its guidance."""
    text = run([str(BIN / "akr"), "sites", str(akr), ",".join(f"{x:.7f}" for x in bbox)])
    return [json.loads(line) for line in text.splitlines() if line.strip()]
