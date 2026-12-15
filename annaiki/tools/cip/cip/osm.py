"""OSM data: elements, reading and writing them, and fetching them from
Overpass (an area) and the OSM API (the current versions of elements)."""

from __future__ import annotations

import copy
import math
from dataclasses import dataclass, field
from pathlib import Path

from lxml import etree

from . import http

API = "https://api.openstreetmap.org/api/0.6"
OVERPASS = "https://overpass-api.de/api/interpreter"

ROADS = "motorway|trunk|primary|secondary|tertiary|unclassified|residential|living_street|service|road|busway"


@dataclass
class Node:
    id: int
    lat: float
    lon: float
    tags: dict[str, str] = field(default_factory=dict)
    version: int = 0
    meta: dict[str, str] = field(default_factory=dict)


@dataclass
class Way:
    id: int
    nodes: list[int]
    tags: dict[str, str] = field(default_factory=dict)
    version: int = 0
    meta: dict[str, str] = field(default_factory=dict)


@dataclass
class Member:
    type: str
    ref: int
    role: str


@dataclass
class Relation:
    id: int
    members: list[Member]
    tags: dict[str, str] = field(default_factory=dict)
    version: int = 0
    meta: dict[str, str] = field(default_factory=dict)


class Data:
    """A set of elements, with the ways at each node and the relations of
    each member."""

    def __init__(self) -> None:
        self.nodes: dict[int, Node] = {}
        self.ways: dict[int, Way] = {}
        self.relations: dict[int, Relation] = {}
        self.timestamp = ""
        self._node_ways: dict[int, list[int]] | None = None
        self._parents: dict[tuple[str, int], list[int]] | None = None

    def copy(self) -> Data:
        d = Data()
        d.nodes = copy.deepcopy(self.nodes)
        d.ways = copy.deepcopy(self.ways)
        d.relations = copy.deepcopy(self.relations)
        d.timestamp = self.timestamp
        return d

    def changed(self) -> None:
        self._node_ways = None
        self._parents = None

    def node_ways(self, n: int) -> list[int]:
        if self._node_ways is None:
            nw: dict[int, list[int]] = {}
            for w in self.ways.values():
                for x in dict.fromkeys(w.nodes):
                    nw.setdefault(x, []).append(w.id)
            self._node_ways = nw
        return self._node_ways.get(n, [])

    def parents(self, type: str, ref: int) -> list[int]:
        if self._parents is None:
            p: dict[tuple[str, int], list[int]] = {}
            for r in self.relations.values():
                for m in r.members:
                    p.setdefault((m.type, m.ref), [])
                    if r.id not in p[(m.type, m.ref)]:
                        p[(m.type, m.ref)].append(r.id)
            self._parents = p
        return self._parents.get((type, ref), [])

    def get(self, type: str, id: int):
        return {"node": self.nodes, "way": self.ways, "relation": self.relations}[type].get(id)

    def merge(self, other: Data) -> None:
        """Take `other`'s elements, newer versions over older."""
        for mine, theirs in ((self.nodes, other.nodes), (self.ways, other.ways), (self.relations, other.relations)):
            for k, v in theirs.items():
                if k not in mine or mine[k].version <= v.version:
                    mine[k] = v
        self.changed()

    def coords(self, way: Way) -> list[tuple[float, float]]:
        return [(self.nodes[n].lon, self.nodes[n].lat) for n in way.nodes]


def parse(xml: bytes) -> Data:
    d = Data()
    root = etree.fromstring(xml)
    meta_keys = ("user", "uid", "timestamp", "changeset")
    base = root.find("meta")
    if base is not None:
        d.timestamp = base.get("osm_base", "")
    for e in root:
        tags = {t.get("k"): t.get("v") for t in e.findall("tag")}
        meta = {k: e.get(k) for k in meta_keys if e.get(k) is not None}
        version = int(e.get("version", 0))
        if e.tag == "node":
            d.nodes[int(e.get("id"))] = Node(int(e.get("id")), float(e.get("lat")), float(e.get("lon")), tags, version, meta)
        elif e.tag == "way":
            d.ways[int(e.get("id"))] = Way(int(e.get("id")), [int(n.get("ref")) for n in e.findall("nd")], tags, version, meta)
        elif e.tag == "relation":
            members = [Member(m.get("type"), int(m.get("ref")), m.get("role", "")) for m in e.findall("member")]
            d.relations[int(e.get("id"))] = Relation(int(e.get("id")), members, tags, version, meta)
    return d


def read(path: Path) -> Data:
    return parse(path.read_bytes())


def element_xml(kind: str, e, action: str | None = None, keep_version: bool = True) -> etree._Element:
    x = etree.Element(kind, id=str(e.id))
    if keep_version and e.version:
        x.set("version", str(e.version))
    if action:
        x.set("action", action)
    if kind == "node":
        x.set("lat", f"{e.lat:.7f}")
        x.set("lon", f"{e.lon:.7f}")
    elif kind == "way":
        for n in e.nodes:
            etree.SubElement(x, "nd", ref=str(n))
    else:
        for m in e.members:
            etree.SubElement(x, "member", type=m.type, ref=str(m.ref), role=m.role)
    for k, v in sorted(e.tags.items()):
        etree.SubElement(x, "tag", k=k, v=v)
    return x


def write(d: Data, path: Path, actions: dict[tuple[str, int], str] | None = None) -> None:
    """An .osm file of `d`; `actions` marks elements for JOSM ("modify",
    "delete"), new ones having negative ids."""
    root = etree.Element("osm", version="0.6", generator="annaiki-cip", upload="true")
    actions = actions or {}
    for kind, table in (("node", d.nodes), ("way", d.ways), ("relation", d.relations)):
        for id in sorted(table, key=lambda i: (i > 0, abs(i))):
            root.append(element_xml(kind, table[id], actions.get((kind, id))))
    path.write_bytes(etree.tostring(root, pretty_print=True, xml_declaration=True, encoding="UTF-8"))


def write_pbf(d: Data, path: Path) -> None:
    """A PBF of `d` for tilegen. Negative (new) ids become large positive
    ones, so every id stays unique and sorted."""
    import osmium

    def pid(i: int) -> int:
        return i if i > 0 else (1 << 50) - i

    if path.exists():
        path.unlink()
    w = osmium.SimpleWriter(str(path))
    try:
        for i in sorted(d.nodes, key=pid):
            n = d.nodes[i]
            w.add_node(osmium.osm.mutable.Node(id=pid(n.id), location=(n.lon, n.lat), tags=n.tags, version=max(n.version, 1)))
        for i in sorted(d.ways, key=pid):
            x = d.ways[i]
            w.add_way(osmium.osm.mutable.Way(id=pid(x.id), nodes=[pid(n) for n in x.nodes], tags=x.tags, version=max(x.version, 1)))
        for i in sorted(d.relations, key=pid):
            r = d.relations[i]
            members = [(m.type[0], pid(m.ref), m.role) for m in r.members]
            w.add_relation(osmium.osm.mutable.Relation(id=pid(r.id), members=members, tags=r.tags, version=max(r.version, 1)))
    finally:
        w.close()


def overpass_area(bbox: tuple[float, float, float, float]) -> bytes:
    """Every road in `bbox` with its nodes, and the relations they're in."""
    w, s, e, n = bbox
    q = f"""[out:xml][timeout:300][bbox:{s},{w},{n},{e}];
way["highway"~"^({ROADS})(_link)?$"];
(._;>;);
out meta;
rel(bw);
out meta;"""
    return http.post(OVERPASS, {"data": q})


def overpass_corridor(lines: list[list[tuple[float, float]]], reach: float) -> bytes:
    """Every road within about `reach` metres of `lines`, with its nodes,
    and the relations they're in."""
    from .geo import head, length

    cell = 0.01
    cells = set()
    for line in lines:
        total = length(line)
        d = 0.0
        while d <= total:
            lon, lat = head(line, d)[-1]
            r_lat = reach / 111_000
            r_lon = r_lat / max(0.2, math.cos(math.radians(lat)))
            for x in range(int((lon - r_lon) // cell), int((lon + r_lon) // cell) + 1):
                for y in range(int((lat - r_lat) // cell), int((lat + r_lat) // cell) + 1):
                    cells.add((x, y))
            d += 200.0
    # Each row's runs of cells, as one box.
    boxes = []
    for y in sorted({c[1] for c in cells}):
        xs = sorted(c[0] for c in cells if c[1] == y)
        start = prev = xs[0]
        for x in xs[1:] + [None]:
            if x is not None and x == prev + 1:
                prev = x
                continue
            boxes.append((start * cell, y * cell, (prev + 1) * cell, (y + 1) * cell))
            if x is not None:
                start = prev = x
    clauses = "".join(f'way["highway"~"^({ROADS})(_link)?$"]({s:.4f},{w:.4f},{n:.4f},{e:.4f});' for w, s, e, n in boxes)
    q = f"""[out:xml][timeout:900][maxsize:2000000000];
({clauses});
(._;>;);
out meta;
rel(bw);
out meta;"""
    return http.post(OVERPASS, {"data": q}, timeout=1200)


def overpass_boundaries(bbox: tuple[float, float, float, float]) -> bytes:
    """The states (provinces, prefectures) `bbox`'s corners and middle are
    in, whole, so the routing file knows whose roads they are."""
    w, s, e, n = bbox
    points = [(s, w), (s, e), (n, w), (n, e), ((s + n) / 2, (w + e) / 2)]
    within = "".join(f"is_in({lat},{lon});" for lat, lon in points)
    q = f"""[out:xml][timeout:300];
({within})->.a;
rel(pivot.a)["boundary"="administrative"]["admin_level"="4"]["ISO3166-2"];
(._;>;);
out;"""
    return http.post(OVERPASS, {"data": q})


def live(ways: list[int] = (), nodes: list[int] = (), relations: list[int] = ()) -> Data:
    """The current versions of these elements from the OSM API: ways with
    their nodes, and every relation any of them is in."""
    d = Data()
    for w in ways:
        d.merge(parse(http.get(f"{API}/way/{w}/full", kind="osmapi", max_age=0)))
    if nodes:
        for chunk in range(0, len(nodes), 200):
            ids = ",".join(map(str, nodes[chunk:chunk + 200]))
            d.merge(parse(http.get(f"{API}/nodes", {"nodes": ids}, kind="osmapi", max_age=0)))
    rels = set(relations)
    for w in ways:
        rels.update(parse(http.get(f"{API}/way/{w}/relations", kind="osmapi", max_age=0)).relations)
    for n in nodes:
        rels.update(parse(http.get(f"{API}/node/{n}/relations", kind="osmapi", max_age=0)).relations)
    for r in sorted(rels):
        d.merge(parse(http.get(f"{API}/relation/{r}", kind="osmapi", max_age=0)))
    return d
