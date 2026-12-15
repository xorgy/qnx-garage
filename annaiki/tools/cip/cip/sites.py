"""Sites: the decision points of an area, each way through them tied to
the OSM ways and nodes it drives, with what Annaiki's guidance says.

A site is a junction as a driver sees it: the decision points within a
few metres of each other (a divided road's two crossings are one
junction), with every way through them (a movement)."""

from __future__ import annotations

from dataclasses import dataclass, field

from . import geo, osm
from .config import Area

CLASSES = ["motorway", "trunk", "primary", "secondary", "tertiary", "unclassified", "residential", "living_street", "service", "track", "ferry"]
# Decision points closer than this are one junction, metres.
CLUSTER = 45.0


@dataclass
class Leg:
    """One road into or out of a decision point, as OSM has it: the way,
    the node next to the junction on it, and whether it's driven in the
    way's direction."""

    way: int
    neighbor: int
    forward: bool
    road: dict  # the routing file's view (akr sites "in"/"out")

    @property
    def direction(self) -> str:
        return "forward" if self.forward else "backward"


@dataclass
class Movement:
    id: str
    node: int
    at: tuple[float, float]
    angle: float
    options: list[float]
    into: Leg
    out: Leg
    approach: list[tuple[float, float]]
    onward: list[tuple[float, float]]
    step: dict | None
    region: str = ""

    @property
    def bearing_in(self) -> float:
        a = self.approach
        return geo.bearing(a[-2], a[-1]) if len(a) >= 2 else 0.0


@dataclass
class Site:
    id: str
    kind: str
    at: tuple[float, float]
    nodes: list[int]
    movements: list[Movement] = field(default_factory=list)
    priority: float = 0.0
    roads: list[str] = field(default_factory=list)
    focus: bool = False


def _node_index(d: osm.Data) -> dict[tuple[int, int], int]:
    idx = {}
    road_nodes = {n for w in d.ways.values() if "highway" in w.tags for n in w.nodes}
    for n in road_nodes:
        x = d.nodes.get(n)
        if x:
            idx[(round(x.lon * 1e7), round(x.lat * 1e7))] = n
    return idx


def _leg(d: osm.Data, node: int, toward: tuple[float, float], bearing: float, incoming: bool, road: dict) -> Leg | None:
    """The OSM way and direction a movement drives at `node`: the way whose
    neighbour of `node` lies along `bearing` (the approach's, arriving;
    the way on's, leaving)."""
    best = None
    for wid in d.node_ways(node):
        w = d.ways[wid]
        if "highway" not in w.tags:
            continue
        t = w.tags
        oneway = "-1" if t.get("oneway") == "-1" else "yes" if (t.get("oneway") in ("yes", "1") or t.get("highway", "").endswith("motorway_link")
                                                                 or t.get("highway") == "motorway" or t.get("junction") in ("roundabout", "circular")) and t.get("oneway") != "no" else ""
        for i, n in enumerate(w.nodes):
            if n != node:
                continue
            for j, forward in ((i - 1, incoming), (i + 1, not incoming)):
                if not 0 <= j < len(w.nodes):
                    continue
                # Only the way it can be driven.
                if (oneway == "yes" and not forward) or (oneway == "-1" and forward):
                    continue
                nb = d.nodes[w.nodes[j]]
                here = d.nodes[node]
                b = geo.bearing((nb.lon, nb.lat), (here.lon, here.lat)) if incoming else geo.bearing((here.lon, here.lat), (nb.lon, nb.lat))
                score = abs(geo.turn(b, bearing)) + geo.meters((nb.lon, nb.lat), toward) * 0.01
                if best is None or score < best[0]:
                    best = (score, Leg(wid, w.nodes[j], forward, road))
    return best[1] if best else None


def movements(d: osm.Data, raw: list[dict]) -> list[Movement]:
    idx = _node_index(d)
    out = []
    for m in raw:
        at = tuple(m["at"])
        node = idx.get((round(at[0] * 1e7), round(at[1] * 1e7)))
        if node is None:
            continue
        approach = [tuple(p) for p in m["approach"]]
        onward = [tuple(p) for p in m["onward"]]
        if len(approach) < 2 or len(onward) < 2:
            continue
        b_in = geo.bearing(approach[-2], approach[-1])
        b_out = geo.bearing(onward[0], onward[1])
        into = _leg(d, node, approach[-2], b_in, True, m["in"])
        leave = _leg(d, node, onward[1], b_out, False, m["out"])
        if not into or not leave:
            continue
        mid = f"{node}:{into.way}{'+' if into.forward else '-'}>{leave.way}{'+' if leave.forward else '-'}"
        out.append(Movement(mid, node, at, m["angle"], m["options"], into, leave, approach, onward, m["step"], m["region"]))
    return out


def _kind(ms: list[Movement]) -> str:
    def k(m: Movement) -> str:
        i, o = m.into.road, m.out.road
        if i["roundabout"] or o["roundabout"]:
            return "roundabout"
        if i["freeway"] and not i["link"]:
            if o["link"]:
                return "freeway_exit"
            if o["freeway"] and m.step:
                return "freeway_split"
            return "freeway"
        if i["link"] and o["link"]:
            return "ramp_fork"
        if i["link"]:
            return "ramp_terminal"
        if o["link"]:
            return "ramp_entrance"
        return "intersection"

    order = ["freeway_exit", "freeway_split", "ramp_fork", "ramp_terminal", "ramp_entrance", "roundabout", "intersection", "freeway"]
    return min((k(m) for m in ms), key=order.index)


def _road_label(r: dict) -> str:
    return " / ".join(r["routes"]) or r["name"] or r["destination"] or CLASSES[r["class"]]


def is_focus(area: Area, r: dict, tags: dict[str, str]) -> bool:
    refs = [x.strip() for x in tags.get("ref", "").split(";")]
    name = tags.get("name", "")
    return any(f in refs for f in area.focus_refs) or any(f in name for f in area.focus_names)


def sites(area: Area, d: osm.Data, raw: list[dict]) -> list[Site]:
    ms = movements(d, raw)
    by_node: dict[int, list[Movement]] = {}
    for m in ms:
        by_node.setdefault(m.node, []).append(m)
    # Cluster nodes: union nearby ones that share a road.
    nodes = list(by_node)
    parent = {n: n for n in nodes}

    def find(n: int) -> int:
        while parent[n] != n:
            parent[n] = parent[parent[n]]
            n = parent[n]
        return n

    coords = {n: (d.nodes[n].lon, d.nodes[n].lat) for n in nodes}
    labels = {n: {_road_label(m.into.road) for m in by_node[n]} | {_road_label(m.out.road) for m in by_node[n]} for n in nodes}
    cell: dict[tuple[int, int], list[int]] = {}
    for n in nodes:
        c = coords[n]
        cell.setdefault((int(c[0] * 1000), int(c[1] * 1000)), []).append(n)
    for n in nodes:
        c = coords[n]
        kx, ky = int(c[0] * 1000), int(c[1] * 1000)
        for dx in (-1, 0, 1):
            for dy in (-1, 0, 1):
                for o in cell.get((kx + dx, ky + dy), []):
                    if o <= n or geo.meters(c, coords[o]) > CLUSTER:
                        continue
                    if len(labels[n] & labels[o]) >= 2:
                        parent[find(o)] = find(n)
    groups: dict[int, list[int]] = {}
    for n in nodes:
        groups.setdefault(find(n), []).append(n)
    out = []
    for members in groups.values():
        members.sort()
        mov = [m for n in members for m in by_node[n]]
        lon = sum(coords[n][0] for n in members) / len(members)
        lat = sum(coords[n][1] for n in members) / len(members)
        if not area.contains(lon, lat):
            continue
        s = Site(f"n{members[0]}", _kind(mov), (lon, lat), members, mov)
        s.roads = sorted({_road_label(m.into.road) for m in mov} | {_road_label(m.out.road) for m in mov})
        if area.lines:
            s.focus = any(area.on_route(m.approach[-1], m.bearing_in) for m in mov)
        else:
            s.focus = any(is_focus(area, m.into.road, d.ways[m.into.way].tags) or is_focus(area, m.out.road, d.ways[m.out.way].tags) for m in mov)
        best = min(min(m.into.road["class"], m.out.road["class"]) for m in mov)
        kind_weight = {"freeway_exit": 10, "freeway_split": 10, "ramp_fork": 8, "ramp_terminal": 8, "ramp_entrance": 7, "roundabout": 5, "intersection": 3, "freeway": 1}[s.kind]
        s.priority = kind_weight + (6 - min(best, 6)) + (5 if s.focus else 0)
        out.append(s)
    out.sort(key=lambda s: -s.priority)
    return out
