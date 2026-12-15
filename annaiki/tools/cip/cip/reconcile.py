"""From observations to decisions: each observed finding is closed (the
data matches the evidence), proposed (an edit the evidence agrees on), or
promoted (for deeper reasoning: readings disagree, the data says
otherwise, or the fix is more than tags).

Readings are voted on. A value is taken only with a clear majority of
legible, confident readings, from at least two photos; readings that
disagree with it are kept in the note for whoever looks next."""

from __future__ import annotations

import json
import re
from collections import Counter
from dataclasses import dataclass, field

from . import geo
from .pipeline import Context

# Votes a reading's kind and confidence carry.
KIND_WEIGHT = {"exit_gore": 1.0, "exit_direction": 1.5, "advance_guide": 1.0}
# Before an entrance ramp, its trailblazers count too, arrowed as a
# direction sign is.
ENTRANCE_WEIGHT = {"exit_direction": 1.5, "advance_guide": 1.0, "route_markers": 1.0}
CONF_WEIGHT = {"high": 1.0, "medium": 0.6, "low": 0.0}
MAJORITY = 0.75
MIN_VOTES = 2.0


@dataclass
class Decision:
    finding: str
    status: str
    note: str
    ops: list[dict] = field(default_factory=list)
    evidence: dict = field(default_factory=dict)


# A street type as signs abbreviate it, spelled out.
STREET_TYPES = {"rd": "road", "st": "street", "ave": "avenue", "av": "avenue", "blvd": "boulevard", "dr": "drive", "hwy": "highway",
                "pkwy": "parkway", "ln": "lane", "ct": "court", "trl": "trail", "fwy": "freeway", "expy": "expressway", "cir": "circle"}


COMPASS = {"n": "North", "s": "South", "e": "East", "w": "West"}


def _spelled(s: str) -> str:
    """`s` with its street type and leading direction spelled out, as OSM
    writes them: "N Territorial Rd" → "North Territorial Road"."""
    words = s.split()
    out = []
    for i, w in enumerate(words):
        bare = w.lower().rstrip(".")
        if i == len(words) - 1 and i > 0 and bare in STREET_TYPES:
            w = STREET_TYPES[bare].title()
        elif i == 0 and len(words) > 2 and bare in COMPASS:
            w = COMPASS[bare]
        out.append(w)
    return " ".join(out)


def _norm(s: str) -> str:
    return re.sub(r"[^a-z0-9]", "", _spelled(s).lower().replace("saint", "st"))


def _vote(items: list[tuple[object, float]]) -> tuple[object, float, float]:
    """The winning value, its share of the votes, and the votes cast."""
    c: Counter = Counter()
    for v, w in items:
        c[v] += w
    total = sum(c.values())
    if not total:
        return None, 0.0, 0.0
    v, w = c.most_common(1)[0]
    return v, w / total, total


NETWORKS = {"I": "I", "US": "US", "M": "M", "US BUS": "US BUS", "BUS US": "US BUS", "I BUS": "I BUS", "BL": "I BUS", "COUNTY": "County"}


def _ref(network: str, number: str, area_refs: set[str]) -> str:
    """A route as OSM refs write it, in the style the area's ways use."""
    net = NETWORKS.get(network.upper().strip(), network.strip())
    if net in ("US BUS", "I BUS"):
        base = net.split()[0]
        for style in (f"{base} {number} BUS", f"{base} {number} Business", f"BUS {base} {number}"):
            if style in area_refs:
                return style
        return f"{base} {number} Business"
    return f"{net} {number}".strip()


def _sign_reads(ctx: Context, fid: str) -> list[tuple[dict, dict]]:
    out = []
    for o in ctx.catalog.observations(fid):
        if o["task"] != "read_sign":
            continue
        r = json.loads(o["output"])
        if r and r.get("legible") and CONF_WEIGHT.get(r.get("confidence"), 0) > 0:
            out.append((json.loads(o["input"]), r))
    return out


SIDE_ARROWS = {True: ("up_left", "left"), False: ("up_right", "right")}


def exit_evidence(ctx: Context, fid: str, movement, entrance: bool = False) -> dict:
    """What the signs before an exit (or an entrance ramp) agree it is: its
    number, the routes and places it leads to, with the votes for each. A
    direction sign counts only if it points the exit's way."""
    left = movement.angle < 0
    kinds = ENTRANCE_WEIGHT if entrance else KIND_WEIGHT
    arrowed = ("exit_direction", "route_markers")
    reads = [(i, r) for i, r in _sign_reads(ctx, fid) if r["kind"] in kinds and -300 <= i["before"] <= 2600
             and (r["kind"] not in arrowed or any(p["arrow"] in SIDE_ARROWS[left] for p in r["panels"]))]
    weight = lambda i, r: kinds[r["kind"]] * CONF_WEIGHT[r["confidence"]] * min(1.0, len(i["images"]) / 2)
    number, n_share, n_votes = _vote([(r["exit_number"].strip().upper(), weight(i, r)) for i, r in reads if r["exit_number"].strip()])
    # The destination panel: the one for this exit (its number, or none
    # printed on a sign at the exit), arrowed off the road on direction signs.
    dests, routes = [], []
    for i, r in reads:
        if r["kind"] == "exit_gore" or (r["exit_number"] and number and r["exit_number"].strip().upper() != number):
            continue
        panels = r["panels"]
        if r["kind"] in arrowed:
            panels = [p for p in panels if p["arrow"] in SIDE_ARROWS[left]]
        else:
            panels = panels[:1]
        for p in panels:
            names = tuple(d.strip() for d in p["destinations"] if d.strip() and not re.match(r"(?i)^(exit|business|bus|next|\d)", d.strip()))
            # A distance sign (places with their miles) isn't the exit's.
            if any(re.search(r"\s\d+(\.\d+)?$", n) for n in names):
                continue
            if names:
                dests.append((names, weight(i, r)))
            rs = tuple((x["network"], x["number"].strip(), x["direction"]) for x in p["routes"] if x["number"].strip())
            if rs:
                routes.append((rs, weight(i, r)))
    # Places by normalized spelling, shown as most often read.
    spell: dict[tuple, Counter] = {}
    for names, w in dests:
        spell.setdefault(tuple(_norm(n) for n in names), Counter())[names] += w
    dest, d_share, d_votes = _vote([(tuple(_norm(n) for n in names), w) for names, w in dests])
    dest_text = tuple(_spelled(n) for n in spell[dest].most_common(1)[0][0]) if dest else ()
    # Routes: numbers voted on; a network left blank is the one the road
    # the ramp leads to has with that number, if any.
    onto_refs = _onward_refs(ctx, movement)
    area_refs = {x.strip() for w in ctx.data.ways.values() for x in w.tags.get("ref", "").split(";") if x.strip()}
    filled = []
    for rs, w in routes:
        out = []
        for net, num, direction in rs:
            if not net:
                net = next((" ".join(t for t in r.split() if t != num) for r in onto_refs if num in r.split()), "")
            out.append((net, num, direction))
        filled.append((tuple(out), w))
    route, r_share, r_votes = _vote(filled)
    refs = [(_ref(n, num, area_refs) + (f" {d}" if d else "")) for n, num, d in route] if route else []
    return {
        "number": number, "number_share": round(n_share, 2), "number_votes": round(n_votes, 1),
        "destination": list(dest_text), "destination_share": round(d_share, 2), "destination_votes": round(d_votes, 1),
        "refs": refs, "refs_share": round(r_share, 2), "refs_votes": round(r_votes, 1),
        "readings": len(reads),
    }


def _onward_refs(ctx: Context, m) -> list[str]:
    """Refs of the roads the ramp reaches: the first roads not ramps,
    following ramps from the one the movement takes."""
    d = ctx.data
    seen, todo, refs = {m.out.way}, [m.out.way], []
    while todo and len(seen) < 40:
        w = d.ways[todo.pop()]
        for n in (w.nodes[0], w.nodes[-1]):
            for o in d.node_ways(n):
                if o in seen or "highway" not in d.ways[o].tags:
                    continue
                seen.add(o)
                t = d.ways[o].tags
                if t["highway"].endswith("_link"):
                    todo.append(o)
                elif t.get("ref"):
                    refs += [x.strip() for x in t["ref"].split(";")]
    return refs


def _agreed(share: float, votes: float) -> bool:
    return share >= MAJORITY and votes >= MIN_VOTES


def _same_places(a: str, b: list[str]) -> bool:
    return [_norm(x) for x in a.split(";") if x.strip()] == [_norm(x) for x in b]


def _same_refs(a: str, b: list[str]) -> bool:
    n = lambda s: re.sub(r"\s+", " ", s.strip().lower().replace("business", "bus"))
    norm_set = lambda xs: sorted(" ".join(sorted(n(x).split())) for x in xs)
    return norm_set([x for x in a.split(";") if x.strip()]) == norm_set(b)


def _oneway(t: dict) -> bool:
    return t.get("oneway") in ("yes", "1", "-1") or t.get("highway", "").endswith("motorway_link") or t.get("junction") == "roundabout"


def decide_exit(ctx: Context, f, site, m) -> Decision:
    ev = exit_evidence(ctx, f["id"], m, entrance=f["rule"] == "entrance-destination")
    node = ctx.data.nodes[m.node]
    link = ctx.data.ways[m.out.way]
    # On a two-way way, signs are for the direction driven.
    suffix = "" if _oneway(link.tags) else (":forward" if m.out.forward else ":backward")
    ops, notes = [], []
    promote = False
    if f["rule"] in ("exit-number", "junction-node"):
        main = ctx.data.ways[m.into.way].tags.get("highway")
        if main != "motorway":
            return Decision(f["id"], "promoted", f"the road is highway={main}, not a motorway: a junction node may not belong here", [], ev)
        if not ev["number"]:
            return Decision(f["id"], "promoted" if ev["readings"] else "open", "no sign gives an exit number" if ev["readings"] else "no signs read", [], ev)
        if not _agreed(ev["number_share"], ev["number_votes"]):
            return Decision(f["id"], "promoted", f"exit number readings disagree ({ev['number']} at {ev['number_share']:.0%})", [], ev)
        have = node.tags.get("ref", "")
        if have and have != ev["number"]:
            return Decision(f["id"], "promoted", f"node ref={have} but signs say {ev['number']}", [], ev)
        tags = {"highway": "motorway_junction", "ref": ev["number"]}
        if all(node.tags.get(k) == v for k, v in tags.items()):
            return Decision(f["id"], "ok", "signs agree with the data", [], ev)
        ops.append({"op": "tag", "type": "node", "id": m.node, "set": tags})
        return Decision(f["id"], "proposed", f"signs give exit {ev['number']}", ops, ev)
    # Destinations.
    have_dest = link.tags.get("destination" + suffix, "") or link.tags.get("destination:street" + suffix, "")
    have_ref = link.tags.get("destination:ref" + suffix, "")
    got_dest = _agreed(ev["destination_share"], ev["destination_votes"])
    got_ref = _agreed(ev["refs_share"], ev["refs_votes"])
    if not got_dest and not got_ref:
        return Decision(f["id"], "promoted" if ev["readings"] else "open", "signs don't agree on where the exit leads" if ev["readings"] else "no exit signs read", [], ev)
    tags = {}
    if got_dest:
        if not have_dest:
            tags["destination" + suffix] = ";".join(ev["destination"])
        elif not _same_places(have_dest, ev["destination"]):
            notes.append(f"destination={have_dest!r}, signs say {';'.join(ev['destination'])!r}")
            promote = True
    if got_ref and ev["refs"]:
        if not have_ref:
            tags["destination:ref" + suffix] = ";".join(ev["refs"])
        elif not _same_refs(have_ref, ev["refs"]):
            notes.append(f"destination:ref={have_ref!r}, signs say {';'.join(ev['refs'])!r}")
            promote = True
    if promote:
        return Decision(f["id"], "promoted", "; ".join(notes), [{"op": "tag", "type": "way", "id": m.out.way, "set": tags}] if tags else [], ev)
    if not tags:
        return Decision(f["id"], "ok", "signs agree with the data", [], ev)
    return Decision(f["id"], "proposed", f"signs give {tags}", [{"op": "tag", "type": "way", "id": m.out.way, "set": tags}], ev)


def run(ctx: Context) -> dict:
    counts: Counter = Counter()
    movements = ctx.movements
    for f in ctx.catalog.findings(ctx.area.name, ("observed",)):
        sm = movements.get(f["movement"])
        if f["category"] == "interpretation":
            d = Decision(f["id"], "promoted", "Annaiki's to fix")
        elif not sm:
            d = Decision(f["id"], "promoted", "movement no longer in the data")
        elif f["rule"] in ("exit-number", "junction-node", "exit-destination", "exit-signs-verify", "ramp-fork-destination", "step-unsigned", "entrance-destination"):
            d = decide_exit(ctx, f, *sm)
        elif f["rule"] in ("approach-lanes", "terminal-lanes", "exit-lanes", "lanes-count"):
            from .lanes import decide_lanes

            d = decide_lanes(ctx, f, *sm)
        else:
            d = Decision(f["id"], "promoted", "no reconciliation for this rule yet")
        details = json.loads(f["details"])
        details["decision"] = {"note": d.note, "ops": d.ops, "evidence": d.evidence}
        ctx.catalog.db.execute("update findings set details=? where id=?", (json.dumps(details), f["id"]))
        ctx.catalog.set_status(f["id"], d.status, "reconcile", d.note)
        counts[d.status] += 1
    ctx.catalog.commit()
    return dict(counts)
