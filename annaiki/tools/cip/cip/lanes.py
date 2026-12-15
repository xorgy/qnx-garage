"""Lane readings to lane tags.

The aerial strip and close-up give the lane count and the painted arrows;
street photos confirm them. turn:lanes records what's painted: a lane
without an arrow beside marked ones is left empty (`left||`), as OSM
writes no indication, not filled in from the turns the junction allows. A
proposal needs the aerial reading confident, any street reading of the
same count agreeing, and every lane known; otherwise the drafted tags go
up for review with what's uncertain."""

from __future__ import annotations

import json

from .reconcile import CONF_WEIGHT, Decision

# Read as no arrow: a lane with none painted, or none made out.
UNMARKED = ("unknown", "none", "")

VALID = {"left", "slight_left", "sharp_left", "through", "slight_right", "right", "sharp_right", "reverse", "merge_to_left", "merge_to_right", "none"}


def _arrow(v: str) -> str:
    parts = [p.strip().lower().replace(" ", "_") for p in v.replace(",", ";").split(";") if p.strip()]
    parts = ["through" if p in ("straight", "ahead") else p for p in parts]
    if not parts or any(p not in VALID | {"unknown"} for p in parts):
        return "unknown"
    if "unknown" in parts:
        return "unknown"
    order = ["reverse", "sharp_left", "left", "slight_left", "through", "slight_right", "right", "sharp_right", "merge_to_left", "merge_to_right", "none"]
    return ";".join(sorted(set(parts), key=order.index))


# Without an observed start, lane tags run back to the junction before
# only if it's this near, metres; else over this much.
WHOLE_BLOCK = 250.0
MARKED = 120.0


def readings(ctx, fid: str, model: str | None = None) -> tuple[dict | None, list[dict]]:
    """The best aerial reading (by `model`, if given) and the street
    readings."""
    aerial, street = None, []
    for o in ctx.catalog.observations(fid):
        r = json.loads(o["output"])
        if not r:
            continue
        if o["task"] == "read_lanes" and r.get("visible") and (model is None or o["model"] == model):
            if aerial is None or CONF_WEIGHT.get(r.get("confidence"), 0) > CONF_WEIGHT.get(aerial.get("confidence"), 0):
                aerial = r
        elif o["task"] == "read_street_lanes" and r.get("junction_visible"):
            street.append(dict(r, distance=json.loads(o["input"]).get("meta", {}).get("distance", 0)))
    return aerial, street


def _first_fewer(r: dict, n: int) -> int | None:
    """The first tick back from the junction with fewer than `n` lanes
    (where the added lanes have begun, short of it), or None if the
    profile keeps `n` (or has none)."""
    prof = sorted((p["at_m"], p["lanes"]) for p in r.get("profile") or [] if p.get("at_m", -1) >= 0)
    for at, lanes in prof:
        if at > 0 and 0 < lanes < n:
            return at
    return None


def _arrows(r: dict) -> list[str]:
    return [_arrow(a) for a in r.get("arrows", [])]


def decide_lanes(ctx, f, site, m) -> Decision:
    from .llm import TIERS

    aerial, street = readings(ctx, f["id"], TIERS["triage"])
    check, _ = readings(ctx, f["id"], TIERS["review"])
    ev = {"aerial": aerial, "street": street, "check": check}
    if f["rule"] == "exit-lanes":
        return Decision(f["id"], "promoted", "lanes at a freeway exit: drop or deceleration lane, for review", [], ev)
    if not aerial:
        return Decision(f["id"], "promoted" if street else "open", "no clear aerial reading", [], ev)
    n = int(aerial.get("lanes_at_junction") or 0)
    arrows = _arrows(aerial)
    if n < 1 or len(arrows) != n:
        return Decision(f["id"], "promoted", f"aerial reading inconsistent: {n} lanes, arrows {arrows}", [], ev)
    uncertain = []
    added = aerial.get("added") or []
    begins = max((a.get("begins_m") or 0 for a in added), default=0)
    # Street readings of the same count fill or contradict lanes; one from
    # before the added lanes begin sees fewer.
    for s in street:
        sa = _arrows(s)
        if int(s.get("lanes") or 0) != n or len(sa) != n:
            early = s.get("distance", 0) > begins - 10 and int(s.get("lanes") or 0) < n
            if CONF_WEIGHT.get(s.get("confidence"), 0) >= 0.6 and not early:
                uncertain.append(f"street photo {s.get('distance', 0):.0f} m back sees {s.get('lanes')} lanes")
            continue
        for i, (a, b) in enumerate(zip(arrows, sa)):
            if a == "unknown" and b != "unknown":
                arrows[i] = b
            elif b != "unknown" and a != b:
                uncertain.append(f"lane {i + 1}: aerial {a}, street {b}")
    if n == 1 and m.into.road["lanes"] in (0, 1):
        return Decision(f["id"], "ok", "one lane: nothing to guide", [], ev)
    unmarked = []
    if any(a not in UNMARKED for a in arrows):
        for i, a in enumerate(arrows):
            if a in UNMARKED:
                arrows[i] = ""
                unmarked.append(i + 1)
    if all(a in UNMARKED for a in arrows):
        # Both readings: the same lanes all the way, and nothing painted.
        if check and int(check.get("lanes_at_junction") or 0) == n and all(a in UNMARKED + ("through",) for a in _arrows(check)) \
                and _first_fewer(aerial, n) is None and _first_fewer(check, n) is None:
            return Decision(f["id"], "ok", f"{n} lanes, unmarked, all the way in: nothing to guide", [], ev)
        return Decision(f["id"], "promoted", f"lanes {arrows}: none marked", [], ev)
    if all(a in ("through", "") for a in arrows):
        return Decision(f["id"], "ok", f"{n} through or unmarked lanes: nothing to guide", [], ev)
    # How far back the lanes are as tagged: where the count drops, as both
    # readings' profiles have it (within a tick).
    fewer = _first_fewer(aerial, n)
    if check is not None:
        cf = _first_fewer(check, n)
        if (fewer is None) != (cf is None) or (fewer is not None and abs(fewer - cf) > 20):
            return Decision(f["id"], "promoted", f"the readings have fewer lanes from {fewer} and {cf} m back", [], ev)
        fewer = max(fewer, cf) if fewer is not None else None
    if fewer is not None:
        from_m = fewer
    elif aerial.get("profile"):
        from_m = None if _block(ctx, m) <= WHOLE_BLOCK else MARKED
    else:
        return Decision(f["id"], "promoted", "no lane profile", [], ev)
    op = {"op": "lanes", "way": m.into.way, "node": m.node, "forward": m.into.forward, "from_m": from_m, "lanes": n, "turn:lanes": "|".join(arrows)}
    other = aerial.get("lanes_other_way")
    if isinstance(other, int) and other >= 0:
        op["other_lanes"] = other
    note = f"turn:lanes={op['turn:lanes']}" + (f" (lane {', '.join(map(str, unmarked))} unmarked)" if unmarked else "") + (f"; {'; '.join(uncertain)}" if uncertain else "")
    # A second, blind reading by the review tier has to agree.
    if check is None:
        return Decision(f["id"], "promoted", note + "; awaiting a check reading", [op], ev)
    cn, ca = int(check.get("lanes_at_junction") or 0), _arrows(check)
    mismatch = cn != n or len(ca) != n or any(c not in UNMARKED and c != a for a, c in zip(arrows, ca))
    if mismatch:
        return Decision(f["id"], "promoted", note + f"; the check reads {cn} lanes {ca}", [op], ev)
    if uncertain:
        return Decision(f["id"], "promoted", note, [op], ev)
    return Decision(f["id"], "proposed", note + "; the check agrees", [op], ev)


def _block(ctx, m) -> float:
    """Metres back along the approach to the junction before."""
    d = ctx.data
    w = d.ways[m.into.way]
    nodes = w.nodes if m.into.forward else list(reversed(w.nodes))
    j = nodes.index(m.node)
    walked = 0.0
    from . import geo

    for k in range(j, 0, -1):
        a, b = d.nodes[nodes[k]], d.nodes[nodes[k - 1]]
        walked += geo.meters((a.lon, a.lat), (b.lon, b.lat))
        if len([x for x in d.node_ways(nodes[k - 1]) if d.ways[x].tags.get("highway", "") not in ("", "service", "footway", "path", "cycleway")]) > 1:
            return walked
    return walked
