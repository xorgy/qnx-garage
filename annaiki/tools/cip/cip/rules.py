"""Checks over sites and their movements, the data and the guidance made
from it. Each finding says what looks wrong or missing, and what
evidence would settle it: signs (street-level photos of the signs
before the junction), aerial (lanes seen from above), street (the
approach photographed).

Categories:
- data: OSM lacks or seems to have wrong guidance tags;
- interpretation: the data seems right, Annaiki says it wrong;
- geometry: where roads meet or join seems wrong;
- relation: a route relation seems broken or incomplete."""

from __future__ import annotations

import hashlib
import re
from dataclasses import dataclass, field

from . import osm
from .sites import Movement, Site

CLASS_TERTIARY = 4
CLASS_SECONDARY = 3


@dataclass
class Finding:
    rule: str
    category: str
    severity: int  # 1 (cosmetic) to 5 (guidance wrong or missing where it matters most)
    site: str
    movement: str
    summary: str
    details: dict = field(default_factory=dict)
    needs: list[str] = field(default_factory=list)
    # What makes it one finding, where not its movement (an approach's
    # lanes are one finding however many ways lead on).
    key: str = ""

    @property
    def id(self) -> str:
        return hashlib.sha1(f"{self.rule}|{self.site}|{self.key or self.movement}".encode()).hexdigest()[:12]


def _signed(tags: dict) -> bool:
    """Whether a way says where it leads, by place, route or street."""
    return any(tags.get(k) for k in ("destination", "destination:ref", "destination:street"))


def _unnumbered(tags: dict, road: dict) -> bool:
    """An exit to a rest area, weigh station or the like: unnumbered in the
    US and Canada."""
    said = " ".join([tags.get("destination", ""), tags.get("name", ""), road.get("destination", ""), road.get("name", "")]).lower()
    return any(w in said for w in ("rest area", "weigh station", "welcome center", "parking area", "scenic turnout", "truck parking"))


def _lanes_count(v: str) -> int:
    return len(v.split("|")) if v else 0


def _dir_tag(tags: dict, key: str, forward: bool) -> str:
    """A way's `key` for the direction driven: `key:forward` or
    `key:backward`, else `key` on a one-way road (or a two-way road for
    keys that aren't per direction)."""
    v = tags.get(f"{key}:{'forward' if forward else 'backward'}")
    if v is not None:
        return v
    oneway = tags.get("oneway") in ("yes", "1", "-1") or tags.get("highway", "").endswith("motorway_link") or tags.get("junction") == "roundabout"
    if oneway or not key.endswith("lanes"):
        return tags.get(key, "")
    return ""


def _lanes(tags: dict, forward: bool) -> int:
    v = tags.get(f"lanes:{'forward' if forward else 'backward'}")
    if v and v.isdigit():
        return int(v)
    oneway = tags.get("oneway") in ("yes", "1", "-1") or tags.get("highway", "").endswith("motorway_link") or tags.get("junction") == "roundabout"
    total = tags.get("lanes", "")
    if total.isdigit():
        return int(total) if oneway else (int(total) // 2 if int(total) % 2 == 0 else 0)
    return 0


US_STATE_ROUTE = {"US-MI": "M-"}
MODIFIERS = re.compile(r"\b(BUS|Business|ALT|Alternate|TRUCK|Truck|BYP|Bypass|SPUR|Spur|LOOP|Loop|CONN|Connector)\b")


def check_movement(d: osm.Data, site: Site, m: Movement, region: str) -> list[Finding]:
    out: list[Finding] = []
    win, wout = d.ways[m.into.way], d.ways[m.out.way]
    ti, to = win.tags, wout.tags
    step = m.step
    node = d.nodes[m.node]
    ri, ro = m.into.road, m.out.road
    sid, mid = site.id, m.id

    approach = f"{m.node}:{m.into.way}{'+' if m.into.forward else '-'}"

    def f(rule, category, severity, summary, needs=(), **details):
        key = approach if rule in ("exit-lanes", "terminal-lanes", "approach-lanes", "lanes-count") else ""
        out.append(Finding(rule, category, severity, sid, mid, summary, details, list(needs), key))

    kind = step["kind"] if step else ""
    # Lanes matter where the road enters the junction, not between its
    # crossings.
    entering = m.into.neighbor not in site.nodes
    exiting = ri["freeway"] and not ri["link"] and ro["link"]
    if exiting:
        numbered = region.startswith("US-") or region.startswith("CA-")
        if win.tags.get("highway") != "motorway":
            pass
        elif node.tags.get("highway") != "motorway_junction":
            f("junction-node", "data", 4, f"exit at node {m.node} isn't tagged highway=motorway_junction", ["signs"], node=m.node)
        elif (numbered and not node.tags.get("ref") and not to.get("junction:ref") and node.tags.get("noref") != "yes"
              and not _unnumbered(to, ro)):
            f("exit-number", "data", 4, f"exit at node {m.node} has no number (ref)", ["signs"], node=m.node)
        if not _signed(to):
            f("exit-destination", "data", 5, f"exit ramp way {m.out.way} has no destination or destination:ref", ["signs"], way=m.out.way)
        else:
            f("exit-signs-verify", "data", 2, f"exit ramp way {m.out.way} signed as {to.get('destination:ref', '')} {to.get('destination', '')}".strip(), ["signs"], way=m.out.way,
              destination=to.get("destination", ""), destination_ref=to.get("destination:ref", ""))
        if not _dir_tag(ti, "turn:lanes", m.into.forward):
            f("exit-lanes", "data", 3, f"freeway way {m.into.way} has no turn:lanes before the exit", ["aerial"], way=m.into.way, lanes=_lanes(ti, m.into.forward))
    # Onto a freeway's entrance ramp from a road: where it leads, as the
    # guide signs and trailblazers before it say.
    if (not ri["link"] and not ri["freeway"] and to.get("highway") == "motorway_link" and step and entering
            and not _signed(to)):
        f("entrance-destination", "data", 3, f"entrance ramp way {m.out.way} has no destination or destination:ref", ["signs"], way=m.out.way)
    if ri["link"] and ro["link"] and step and not _signed(to):
        f("ramp-fork-destination", "data", 4, f"ramp fork onto way {m.out.way} has no destination", ["signs"], way=m.out.way)
    if ri["link"] and not ro["link"] and not ro["freeway"] and step and step["kind"].startswith("turn") and entering:
        if not _dir_tag(ti, "turn:lanes", m.into.forward) and _lanes(ti, m.into.forward) != 1:
            f("terminal-lanes", "data", 3, f"ramp way {m.into.way} has no turn:lanes at its end", ["aerial", "street"], way=m.into.way)
        if not _signed(ti) and not _dir_tag(ti, "destination:lanes", m.into.forward):
            f("terminal-destination", "data", 2, f"ramp way {m.into.way} has no destination for its end", ["signs"], way=m.into.way)

    # Lanes: counts that disagree.
    for w, forward, leg in ((win, m.into.forward, "in"),):
        n = _lanes(w.tags, forward)
        for key in ("turn:lanes", "destination:lanes", "destination:ref:lanes", "change:lanes"):
            v = _dir_tag(w.tags, key, forward)
            if v and n and _lanes_count(v) != n:
                f("lanes-count", "data", 3, f"way {w.id} has {key}={v!r} for {n} lanes", ["aerial"], way=w.id, key=key, value=v, lanes=n)

    # Lane guidance where it's expected: an approach to a junction of major
    # roads (or a ramp's), with more than one lane or signals.
    major = ri["class"] <= CLASS_TERTIARY and ro["class"] <= CLASS_TERTIARY
    controlled = any(d.nodes[n].tags.get("highway") in ("traffic_signals", "stop") for n in site.nodes)
    if (entering and site.kind in ("intersection", "ramp_entrance") and major and not ri["link"] and not ri["freeway"]
            and kind.startswith("turn") and not _dir_tag(ti, "turn:lanes", m.into.forward)
            and (controlled or _lanes(ti, m.into.forward) >= 2 or ri["class"] <= CLASS_SECONDARY)):
        f("approach-lanes", "data", 3 if ri["class"] <= CLASS_SECONDARY else 2,
          f"approach on way {m.into.way} to {site.roads} has no turn:lanes", ["aerial", "street"], way=m.into.way, lanes=_lanes(ti, m.into.forward))

    # Guidance with nothing to say.
    if step and step["kind"].startswith(("exit", "keep")) and not step["destination"] and not step["routes"] and not step["name"]:
        f("step-unsigned", "data", 4, f"'{step['text']}' says nowhere it leads", ["signs"], way=m.out.way)
    if step and step["kind"].startswith("turn") and not step["name"] and not step["routes"] and ro["class"] <= 6 and not ro["link"]:
        f("turn-unnamed", "data", 2, f"'{step['text']}' onto way {m.out.way}, which has no name or ref", ["street"], way=m.out.way)

    # How routes are said.
    for leg, tags, road in (("in", ti, ri), ("out", to, ro)):
        ref = tags.get("ref", "")
        if MODIFIERS.search(ref) and road["routes"] and not any(MODIFIERS.search(r) for r in road["routes"]):
            f("route-modifier", "interpretation", 3, f"ref {ref!r} is said as {road['routes']}", way=tags and (m.into.way if leg == "in" else m.out.way), ref=ref, said=road["routes"])
    prefix = US_STATE_ROUTE.get(region)
    if prefix and step and re.search(r"\bRoute \d", step["text"]):
        f("route-name", "interpretation", 3, f"'{step['text']}': {region} state routes are said {prefix}N", text=step["text"], region=region)
    return out


def check_tags(d: osm.Data, site: Site) -> list[Finding]:
    """Tag values written unlike the conventions, on the site's ways."""
    out = []
    seen = set()
    for m in site.movements:
        for wid in (m.into.way, m.out.way):
            if wid in seen:
                continue
            seen.add(wid)
            t = d.ways[wid].tags
            for key in ("destination:ref", "destination:ref:forward", "destination:ref:backward"):
                v = t.get(key, "")
                if re.search(r"\b(NORTH|SOUTH|EAST|WEST)\b", v):
                    out.append(Finding("destination-ref-case", "data", 1, site.id, f"way{wid}", f"way {wid} {key}={v!r}: directions are written North, South…", {"way": wid, "key": key, "value": v}))
            name, ref = t.get("name", ""), t.get("ref", "")
            if name and ref and re.sub(r"[\s-]", "", name).upper() in {re.sub(r"[\s-]", "", r).upper() for r in ref.split(";")}:
                out.append(Finding("name-is-ref", "data", 1, site.id, f"way{wid}", f"way {wid} name={name!r} repeats ref={ref!r}", {"way": wid, "name": name, "ref": ref}))
    return out


def check_relations(d: osm.Data, area_bbox, inside=None) -> list[Finding]:
    """Road route relations: their ways should join end to end, each way
    (direction) in one piece, and ways signed as the route should be in
    them (or in its other direction's relation). Ends count only `inside`
    the area (in its box, by default), away from where its data stops."""
    out = []
    w0, s0, e0, n0 = area_bbox
    inside = inside or (lambda lon, lat: w0 <= lon <= e0 and s0 <= lat <= n0)
    # A route's relations, one a direction where it's mapped so.
    siblings: dict[tuple[str, str], set[int]] = {}
    for r in d.relations.values():
        if r.tags.get("type") == "route" and r.tags.get("route") == "road":
            siblings.setdefault((r.tags.get("network", ""), r.tags.get("ref", "")), set()).update(m.ref for m in r.members if m.type == "way")
    for r in d.relations.values():
        # A historic route (`old_ref` alone) runs over what's left of it.
        if r.tags.get("type") != "route" or r.tags.get("route") != "road" or not (r.tags.get("ref") or r.tags.get("network")):
            continue
        ways = [m for m in r.members if m.type == "way" and m.ref in d.ways]
        if not ways:
            continue
        members_of = {m.ref for m in ways}
        label = r.tags.get("ref") or r.tags.get("name") or str(r.id)
        net = r.tags.get("network", "")
        refs = {label, f"{net.split(':')[-1]} {label}" if net else label}
        signed = lambda o: any(x.strip() in refs for x in d.ways[o].tags.get("ref", "").split(";"))
        ends: dict[int, int] = {}
        for m in ways:
            w = d.ways[m.ref]
            for n in (w.nodes[0], w.nodes[-1]):
                ends[n] = ends.get(n, 0) + 1
        # Members whose end meets no other member, away from the data's edge.
        loose = []
        for m in ways:
            w = d.ways[m.ref]
            for n in (w.nodes[0], w.nodes[-1]):
                if ends[n] == 1 and len([x for x in d.node_ways(n) if x in {y.ref for y in ways}]) == 1:
                    x = d.nodes[n]
                    # A route that begins or ends at a freeway's ramps,
                    # no road signed as it going on.
                    others = [o for o in d.node_ways(n) if o not in members_of]
                    at_ramp = any(d.ways[o].tags.get("highway", "").startswith("motorway") for o in others) and not any(signed(o) for o in others)
                    if inside(x.lon, x.lat) and not at_ramp:
                        loose.append(n)
        if len(loose) > 2:
            out.append(Finding("relation-gaps", "relation", 3, f"r{r.id}", f"r{r.id}", f"route {net} {label} (r{r.id}) has {len(loose)} loose ends in the area", {"relation": r.id, "nodes": loose[:20]}))
        members = {m.ref for m in ways} | siblings.get((net, r.tags.get("ref", "")), set())
        missing = [w.id for w in d.ways.values() if "highway" in w.tags and w.id not in members
                   and any(x.strip() in refs for x in w.tags.get("ref", "").split(";")) and not w.tags["highway"].endswith("_link")]
        if missing:
            out.append(Finding("relation-missing", "relation", 2, f"r{r.id}", f"r{r.id}", f"{len(missing)} ways with ref {label} aren't in route r{r.id}", {"relation": r.id, "ways": missing[:50]}))
    return out


def check_carriageways(d: osm.Data, inside) -> list[Finding]:
    """A divided freeway's carriageway made two-way: a motorway tagged
    `oneway=no` whose ends meet only one-way motorways and ramps."""
    out = []
    one_way = lambda t: t.get("oneway", "yes") in ("yes", "1", "-1") and t.get("highway", "").startswith("motorway")
    for w in d.ways.values():
        t = w.tags
        if t.get("highway") != "motorway" or t.get("oneway") != "no":
            continue
        x = d.nodes[w.nodes[0]]
        if not inside(x.lon, x.lat):
            continue
        ends = [[o for o in d.node_ways(n) if o != w.id and "highway" in d.ways[o].tags] for n in (w.nodes[0], w.nodes[-1])]
        if all(e and all(one_way(d.ways[o].tags) for o in e) for e in ends):
            out.append(Finding("carriageway-oneway", "geometry", 4, f"way{w.id}", f"way{w.id}",
                               f"motorway way {w.id} is oneway=no between one-way carriageways", {"way": w.id}, ["aerial"]))
    return out


def check(d: osm.Data, sites: list[Site], area_bbox, inside=None) -> list[Finding]:
    out: list[Finding] = []
    for s in sites:
        for m in s.movements:
            out.extend(check_movement(d, s, m, m.region))
        out.extend(check_tags(d, s))
    out.extend(check_relations(d, area_bbox, inside))
    w0, s0, e0, n0 = area_bbox
    out.extend(check_carriageways(d, inside or (lambda lon, lat: w0 <= lon <= e0 and s0 <= lat <= n0)))
    # One interpretation finding a pattern, with where it shows.
    merged: dict[str, Finding] = {}
    for x in out:
        if x.category == "interpretation":
            key = x.details.get("ref") or x.details.get("region") or x.details.get("kind") or x.summary
            pattern = Finding(x.rule, x.category, x.severity, f"rule:{x.rule}", key, x.summary, {"key": key, "examples": []})
            p = merged.setdefault(pattern.id, pattern)
            if len(p.details["examples"]) < 12:
                p.details["examples"].append({"site": x.site, "movement": x.movement, "summary": x.summary})
            p.details["count"] = p.details.get("count", 0) + 1
            continue
        merged.setdefault(x.id, x)
    return list(merged.values())
