"""Edits to OSM data that stay geometrically and topologically sound, the
way an editor makes them: tags set; nodes added on a way's line (and on
every way sharing that stretch); ways split with every relation they're
in kept whole (route members replaced in order, restriction members
replaced by the piece at the via); and the result checked before it's
written as an osmChange.

Operations (as reconcile drafts them):
- {"op": "tag", "type": t, "id": i, "set": {k: v}, "remove": [k]}
- {"op": "lanes", "way": w, "node": junction, "forward": bool,
   "from_m": metres back or null, "lanes": n, "turn:lanes": "...",
   "other": {k: v}}: lane tags on the stretch of `way` arriving at
   `junction` driven `forward` (in the way's node order or not), from
   `from_m` back (or the previous junction), split out as needed."""

from __future__ import annotations

import copy
from dataclasses import dataclass, field
from pathlib import Path

from lxml import etree

from . import geo, osm


class EditError(Exception):
    pass


@dataclass
class Edit:
    base: osm.Data
    d: osm.Data = field(init=False)
    created: set[tuple[str, int]] = field(default_factory=set)
    modified: set[tuple[str, int]] = field(default_factory=set)
    log: list[str] = field(default_factory=list)
    next_id: int = -1
    # Each split way's pieces, so later operations on it find theirs.
    pieces: dict[int, list[int]] = field(default_factory=dict)

    def __post_init__(self) -> None:
        self.d = self.base.copy()

    def _new_id(self) -> int:
        i = self.next_id
        self.next_id -= 1
        return i

    def _touch(self, kind: str, id: int) -> None:
        if (kind, id) not in self.created:
            self.modified.add((kind, id))

    # Tags.

    def tag(self, kind: str, id: int, set_: dict[str, str], remove: list[str] = ()) -> None:
        if kind == "way" and len(self.pieces.get(id, [])) > 1 and set_.keys() - {"lanes", "turn:lanes"} and not any(k.startswith(("lanes:", "turn:lanes:")) for k in set_):
            raise EditError(f"way {id} was split; which piece its tags belong on isn't known")
        e = self.d.get(kind, id)
        if e is None:
            raise EditError(f"{kind} {id} isn't in the data")
        before = dict(e.tags)
        for k in remove:
            e.tags.pop(k, None)
        for k, v in set_.items():
            if v == "":
                e.tags.pop(k, None)
            else:
                e.tags[k] = v
        if e.tags != before:
            self._touch(kind, id)
            changes = [f"{k}={v}" for k, v in e.tags.items() if before.get(k) != v] + [f"-{k}" for k in before if k not in e.tags]
            self.log.append(f"{kind} {id}: {', '.join(changes)}")

    # Nodes on ways.

    def node_on(self, way: int, at: tuple[float, float], snap: float = 0.0) -> int:
        """A node on `way` at the point of its line nearest `at`: an
        existing one within `snap` metres, else a new one, put on every
        way sharing that stretch of line."""
        w = self.d.ways[way]
        pts = self.d.coords(w)
        along, off, _ = geo.project(pts, at)
        cum = geo.cumulative(pts)
        # An existing node near enough.
        best = min(range(len(w.nodes)), key=lambda i: abs(cum[i] - along))
        if abs(cum[best] - along) <= snap:
            return w.nodes[best]
        i = max(k for k in range(len(cum) - 1) if cum[k] <= along)
        a, b = w.nodes[i], w.nodes[i + 1]
        p, _ = geo.point_at(pts, along)
        nid = self._new_id()
        self.d.nodes[nid] = osm.Node(nid, round(p[1], 7), round(p[0], 7))
        self.created.add(("node", nid))
        # Every way with the stretch a–b (either way round) gets it.
        for other in list(self.d.node_ways(a)):
            ow = self.d.ways[other]
            for k in range(len(ow.nodes) - 1):
                if {ow.nodes[k], ow.nodes[k + 1]} == {a, b}:
                    ow.nodes.insert(k + 1, nid)
                    self._touch("way", other)
                    break
        self.d.changed()
        self.log.append(f"new node {nid} on way {way} between {a} and {b}")
        return nid

    # Splitting.

    def split(self, way: int, at: int) -> tuple[int, int]:
        """Split `way` at its interior node `at`: (the piece ending at
        `at`, the piece starting there). The longer piece keeps the way's
        id and history."""
        w = self.d.ways[way]
        relations = list(self.d.parents("way", way))
        if w.nodes[0] == w.nodes[-1]:
            raise EditError(f"way {way} is closed; not split")
        idx = [i for i, n in enumerate(w.nodes) if n == at]
        if len(idx) != 1 or idx[0] in (0, len(w.nodes) - 1):
            raise EditError(f"node {at} isn't once inside way {way}")
        i = idx[0]
        first, second = w.nodes[: i + 1], w.nodes[i:]
        length = lambda ns: geo.length([(self.d.nodes[n].lon, self.d.nodes[n].lat) for n in ns])
        keep_first = length(first) >= length(second)
        nid = self._new_id()
        new = osm.Way(nid, second if keep_first else first, dict(w.tags))
        w.nodes = first if keep_first else second
        self.d.ways[nid] = new
        self.created.add(("way", nid))
        self._touch("way", way)
        a_id, b_id = (way, nid) if keep_first else (nid, way)
        root = next((r for r, ps in self.pieces.items() if way in ps), way)
        self.pieces.setdefault(root, [root]).append(nid)
        for rid in relations:
            self._split_member(rid, way, a_id, b_id)
        self.d.changed()
        self.log.append(f"split way {way} at node {at}: {a_id} then {b_id}")
        return a_id, b_id

    def _split_member(self, rid: int, way: int, a_id: int, b_id: int) -> None:
        r = self.d.relations.get(rid)
        if r is None:
            raise EditError(f"relation {rid} of way {way} isn't in the data; fetch it before splitting")
        if not any(m.type == "way" and m.ref == way for m in r.members):
            return
        kind = r.tags.get("type", "")
        a_nodes, b_nodes = self.d.ways[a_id].nodes, self.d.ways[b_id].nodes
        out: list[osm.Member] = []
        for k, m in enumerate(r.members):
            if m.type != "way" or m.ref != way:
                out.append(m)
                continue
            if kind.startswith("restriction") or kind in ("destination_sign", "connectivity"):
                if m.role in ("from", "to"):
                    vias = [x for x in r.members if x.role in ("via", "intersection")]
                    touch = set()
                    for v in vias:
                        if v.type == "node":
                            touch.add(v.ref)
                        elif v.type == "way" and v.ref in self.d.ways:
                            vw = self.d.ways[v.ref]
                            touch.update((vw.nodes[0], vw.nodes[-1]))
                    piece = (a_id if touch & {a_nodes[0], a_nodes[-1]} else b_id if touch & {b_nodes[0], b_nodes[-1]}
                             else a_id if touch & set(a_nodes) else b_id if touch & set(b_nodes) else None)
                    if piece is None:
                        raise EditError(f"relation {rid}: neither piece of way {way} meets the via")
                    out.append(osm.Member("way", piece, m.role))
                else:
                    raise EditError(f"relation {rid}: way {way} is its via; not split")
                continue
            # Ordered relations: the pieces in the order that joins the
            # members either side.
            def ends(ref: int) -> set[int]:
                x = self.d.ways.get(ref) if ref not in (way,) else None
                return {x.nodes[0], x.nodes[-1]} if x else set()

            prev = next((x for x in reversed(r.members[:k]) if x.type == "way"), None)
            nxt = next((x for x in r.members[k + 1:] if x.type == "way"), None)
            # The member before meets the first piece's start (or the
            # second's end, driven backward); failing that, the member
            # after meets the second's end (or the first's start). Checked
            # in that order, as at a couplet both ends may meet the next.
            a_start, b_end = a_nodes[0], b_nodes[-1]
            order = [a_id, b_id]
            if prev and a_start in ends(prev.ref):
                order = [a_id, b_id]
            elif prev and b_end in ends(prev.ref):
                order = [b_id, a_id]
            elif nxt and b_end in ends(nxt.ref):
                order = [a_id, b_id]
            elif nxt and a_start in ends(nxt.ref):
                order = [b_id, a_id]
            out += [osm.Member("way", p, m.role) for p in order]
        r.members = out
        self._touch("relation", rid)

    # Lanes.

    def _piece(self, way: int, node: int, forward: bool) -> int:
        """The piece of `way` (split or not) arriving at `node`."""
        for p in self.pieces.get(way, [way]):
            ns = self.d.ways[p].nodes
            if node in ns and (ns.index(node) > 0 if forward else ns.index(node) < len(ns) - 1):
                return p
        raise EditError(f"node {node} isn't on way {way}")

    def lanes(self, op: dict) -> None:
        node, forward = op["node"], op["forward"]
        way = self._piece(op["way"], node, forward)
        w = self.d.ways[way]
        ow = w.tags.get("oneway")
        implied = w.tags.get("highway") in ("motorway", "motorway_link") or w.tags.get("junction") in ("roundabout", "circular")
        if (ow in ("yes", "1") or (implied and ow != "no")) and not forward or ow == "-1" and forward:
            raise EditError(f"way {way} can't be driven that way to node {node}")
        # The piece arriving at `node`: split there if the way goes on.
        j = w.nodes.index(node)
        if forward and j != len(w.nodes) - 1:
            way, _ = self.split(way, node)
        elif not forward and j != 0:
            _, way = self.split(way, node)
        w = self.d.ways[way]
        # Its start: `from_m` back, or the junction before.
        nodes = w.nodes if forward else list(reversed(w.nodes))
        line = [(self.d.nodes[n].lon, self.d.nodes[n].lat) for n in nodes]
        total = geo.length(line)
        start = None
        if op.get("from_m"):
            back = float(op["from_m"])
            if back < total - 8:
                p, _ = geo.point_at(line, total - back)
                start = self.node_on(way, p, snap=8.0)
        else:
            for k in range(len(nodes) - 2, 0, -1):
                if any(x != way and _road(self.d.ways[x]) for x in self.d.node_ways(nodes[k])):
                    start = nodes[k]
                    break
        if start is not None:
            w = self.d.ways[way]
            if start in w.nodes[1:-1]:
                a, b = self.split(way, start)
                way = b if forward else a
        w = self.d.ways[way]
        oneway = w.tags.get("oneway") in ("yes", "1", "-1") or w.tags.get("highway", "").endswith("motorway_link") or w.tags.get("junction") == "roundabout"
        n = int(op["lanes"])
        tags: dict[str, str] = {}
        # No lane painted with an arrow: the count alone, as nothing's
        # painted to record (and an old value of the old count goes).
        marked = any(v.strip() not in ("", "none") for v in op["turn:lanes"].split("|"))

        def turn(key: str) -> None:
            if marked:
                tags[key] = op["turn:lanes"]
            elif key in w.tags:
                tags[key] = ""

        if oneway:
            tags["lanes"] = str(n)
            turn("turn:lanes")
        else:
            side = "forward" if forward else "backward"
            other = "backward" if forward else "forward"
            total_lanes = w.tags.get("lanes", "")
            other_n = w.tags.get(f"lanes:{other}")
            if other_n is None and total_lanes.isdigit():
                have_side = w.tags.get(f"lanes:{side}")
                other_n = str(int(total_lanes) - int(have_side)) if have_side and have_side.isdigit() else (str(int(total_lanes) // 2) if int(total_lanes) % 2 == 0 else None)
            if other_n is None and op.get("other_lanes") is not None:
                other_n = str(op["other_lanes"])
            if other_n is None:
                raise EditError(f"way {way}: the other direction's lanes aren't known")
            both = w.tags.get("lanes:both_ways", "0")
            # A left-turn bay where a centre turn lane runs on: the bay is
            # the centre lane, given over to this direction.
            if both.isdigit() and int(both) > 0 and op["turn:lanes"].split("|")[0].startswith("left"):
                tags["lanes:both_ways"] = ""
                tags["turn:lanes:both_ways"] = ""
                both = "0"
            tags[f"lanes:{side}"] = str(n)
            tags[f"lanes:{other}"] = other_n
            tags["lanes"] = str(n + int(other_n) + (int(both) if both.isdigit() else 0))
            turn(f"turn:lanes:{side}")
        tags.update(op.get("other", {}))
        self.tag("way", way, tags)

    def apply(self, ops: list[dict]) -> None:
        for op in ops:
            if op["op"] == "tag":
                self.tag(op["type"], op["id"], op.get("set", {}), op.get("remove", []))
            elif op["op"] == "lanes":
                self.lanes(op)
            else:
                raise EditError(f"unknown op {op['op']}")

    # Checking.

    def check(self) -> list[str]:
        """What's wrong with the edited data, if anything."""
        problems = []
        d, base = self.d, self.base
        for kind, id in self.created | self.modified:
            if kind == "way":
                w = d.ways[id]
                if len(w.nodes) < 2:
                    problems.append(f"way {id} has {len(w.nodes)} nodes")
                if any(a == b for a, b in zip(w.nodes, w.nodes[1:])):
                    problems.append(f"way {id} repeats a node")
                if any(n not in d.nodes for n in w.nodes):
                    problems.append(f"way {id} has nodes not in the data")
                problems += _lane_problems(id, w.tags)
        # Splits keep every way's line: the pieces of a way cover it.
        for id, w0 in base.ways.items():
            if ("way", id) not in self.modified:
                continue
            w1 = d.ways[id]
            pieces = [w1] + [d.ways[k] for kind, k in self.created if kind == "way" and d.ways[k].tags.get("highway") == w0.tags.get("highway")]
            covered = set()
            for p in pieces:
                covered.update(p.nodes)
            missing = [n for n in w0.nodes if n not in covered]
            if missing:
                problems.append(f"way {id}'s nodes {missing[:5]} are on no piece")
        for kind, id in self.created:
            if kind == "node":
                n = d.nodes[id]
                ways = d.node_ways(id)
                if not ways:
                    problems.append(f"new node {id} is on no way")
        # Relations: no more gaps than before; restrictions still meet.
        for kind, id in self.modified:
            if kind != "relation":
                continue
            r0, r1 = base.relations[id], d.relations[id]
            if r1.tags.get("type") == "route":
                g0, g1 = _pieces(base, r0), _pieces(d, r1)
                if g1 > g0:
                    problems.append(f"relation {id}'s ways are in {g1} pieces after, {g0} before")
                if len([m for m in r1.members if m.type == "way"]) < len([m for m in r0.members if m.type == "way"]):
                    problems.append(f"relation {id} lost members")
            elif r1.tags.get("type", "").startswith("restriction"):
                problems += _restriction_problems(d, r1)
        return problems

    # Writing.

    def osc(self, path: Path) -> None:
        root = etree.Element("osmChange", version="0.6", generator="annaiki-cip")
        create = etree.SubElement(root, "create")
        modify = etree.SubElement(root, "modify")
        etree.SubElement(root, "delete")
        for kind in ("node", "way", "relation"):
            for k, id in sorted(self.created, key=lambda x: -x[1]):
                if k == kind:
                    create.append(osm.element_xml(kind, self.d.get(kind, id), keep_version=False))
        for kind in ("node", "way", "relation"):
            for k, id in sorted(self.modified):
                if k == kind:
                    modify.append(osm.element_xml(kind, self.d.get(kind, id)))
        path.write_bytes(etree.tostring(root, pretty_print=True, xml_declaration=True, encoding="UTF-8"))

    def josm(self, path: Path) -> None:
        """An .osm file for JOSM: what changed, marked so, and what it
        needs (every node of the ways, the members' ways)."""
        out = osm.Data()
        actions = {}
        for kind, id in self.created | self.modified:
            e = self.d.get(kind, id)
            getattr(out, {"node": "nodes", "way": "ways", "relation": "relations"}[kind])[id] = e
            actions[(kind, id)] = "modify"
        for w in list(out.ways.values()):
            for n in w.nodes:
                out.nodes.setdefault(n, self.d.nodes[n])
        for r in list(out.relations.values()):
            for m in r.members:
                if m.type == "way" and m.ref in self.d.ways and m.ref not in out.ways:
                    mw = self.d.ways[m.ref]
                    out.ways[m.ref] = mw
                    for n in mw.nodes:
                        out.nodes.setdefault(n, self.d.nodes[n])
        osm.write(out, path, actions)

    def summary(self) -> str:
        return "\n".join(self.log)


def _road(w: osm.Way) -> bool:
    """A road another road's lanes end at: not a driveway or path."""
    import re

    return bool(re.fullmatch(f"({osm.ROADS.replace('|service', '')})(_link)?", w.tags.get("highway", "")))


DIRECTIONAL = ("destination", "destination:ref", "destination:street", "destination:ref:to", "destination:lanes", "turn:lanes", "destination:direction")


def _lane_problems(id: int, t: dict) -> list[str]:
    out = []
    oneway = t.get("oneway") in ("yes", "1", "-1") or t.get("highway", "").endswith("motorway_link") or t.get("junction") == "roundabout"
    if not oneway:
        for k in DIRECTIONAL:
            if k in t:
                out.append(f"way {id} is two-way: {k} needs :forward or :backward")
    for suffix in ("", ":forward", ":backward"):
        n = t.get(f"lanes{suffix}") if suffix else t.get("lanes")
        if suffix == "" and not oneway:
            continue
        if not n or not n.isdigit():
            continue
        for key in ("turn:lanes", "destination:lanes", "destination:ref:lanes", "change:lanes"):
            v = t.get(f"{key}{suffix}")
            if v is not None and len(v.split("|")) != int(n):
                out.append(f"way {id}: {key}{suffix} has {len(v.split('|'))} lanes, lanes{suffix}={n}")
    f, b, total = t.get("lanes:forward"), t.get("lanes:backward"), t.get("lanes")
    if f and b and total and all(x.isdigit() for x in (f, b, total)):
        both = int(t.get("lanes:both_ways", "0") or 0)
        if int(f) + int(b) + both != int(total):
            out.append(f"way {id}: lanes={total} but forward {f} + backward {b} + both ways {both}")
    return out


def _pieces(d: osm.Data, r: osm.Relation) -> int:
    """How many separate pieces a route's ways make (ways sharing a node are
    one piece): a split route can't come apart, however its members are
    ordered (a couplet's two ways can't both join in order)."""
    ways = [d.ways[m.ref] for m in r.members if m.type == "way" and m.ref in d.ways]
    parent = list(range(len(ways)))

    def find(i: int) -> int:
        while parent[i] != i:
            parent[i] = parent[parent[i]]
            i = parent[i]
        return i

    at: dict[int, int] = {}
    for i, w in enumerate(ways):
        for n in w.nodes:
            if n in at:
                parent[find(i)] = find(at[n])
            else:
                at[n] = i
    return len({find(i) for i in range(len(ways))})


def _gaps(d: osm.Data, r: osm.Relation) -> int:
    """Places a route's ways, in member order, don't join (per role: a
    forward or backward member may join either way's chain)."""
    ways = [m for m in r.members if m.type == "way" and m.ref in d.ways]
    gaps = 0
    for a, b in zip(ways, ways[1:]):
        wa, wb = d.ways[a.ref], d.ways[b.ref]
        if not {wa.nodes[0], wa.nodes[-1]} & {wb.nodes[0], wb.nodes[-1]}:
            gaps += 1
    return gaps


def _restriction_problems(d: osm.Data, r: osm.Relation) -> list[str]:
    vias = [m for m in r.members if m.role == "via"]
    touch = set()
    for v in vias:
        if v.type == "node":
            touch.add(v.ref)
        elif v.ref in d.ways:
            vw = d.ways[v.ref]
            touch.update((vw.nodes[0], vw.nodes[-1]))
    out = []
    for m in r.members:
        if m.role in ("from", "to") and m.type == "way" and m.ref in d.ways:
            w = d.ways[m.ref]
            if not touch & {w.nodes[0], w.nodes[-1]}:
                out.append(f"restriction {r.id}: {m.role} way {m.ref} doesn't end at its via")
    return out
