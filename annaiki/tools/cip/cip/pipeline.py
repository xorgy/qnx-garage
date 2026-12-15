"""An area's state for the stages: its data, routing file and sites, built
again when the data is newer."""

from __future__ import annotations

from dataclasses import dataclass

from . import build, rules, sites
from .catalog import Catalog
from .config import Area, area as load_area
from .osm import Data


@dataclass
class Context:
    area: Area
    data: Data
    sites: list[sites.Site]
    catalog: Catalog

    @property
    def movements(self) -> dict:
        return {m.id: (s, m) for s in self.sites for m in s.movements}


def context(name: str, fetch: bool = False) -> Context:
    a = load_area(name)
    osm_path = a.dir / "area.osm"
    if fetch or not osm_path.exists():
        build.fetch(a)
    d = build.load(a)
    akr = a.dir / "area.akr"
    if not akr.exists() or akr.stat().st_mtime < osm_path.stat().st_mtime:
        build.routing(d, akr, a)
    raw = build.sites(akr, a.bbox)
    return Context(a, d, sites.sites(a, d, raw), Catalog())


def scan(ctx: Context) -> dict:
    found = rules.check(ctx.data, ctx.sites, ctx.area.bbox, ctx.area.contains)
    ctx.catalog.upsert_sites(ctx.area.name, ctx.sites)
    counts = ctx.catalog.upsert_findings(ctx.area.name, found)
    counts["sites"] = len(ctx.sites)
    counts["findings"] = len(found)
    return counts
