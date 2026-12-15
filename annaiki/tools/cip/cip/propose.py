"""Proposals: the agreed edits of a site, made against the area's data and
checked against the OSM API's current versions, written for a mapper to
review and submit, with what Annaiki's guidance says before and after.

Each proposal directory holds:
- change.osc: the osmChange to upload;
- josm.osm: the same for JOSM (open it, look, upload from there);
- changeset.json: the changeset's tags;
- README.md: what changes and why, with the evidence;
- guidance.txt: Annaiki's steps through the site before and after."""

from __future__ import annotations

import json
import shutil
from collections import defaultdict
from pathlib import Path

from . import build, edit, geo, http, mapillary, osm
from .pipeline import Context


def _versions(kinds: dict[str, list[int]]) -> dict[tuple[str, int], int]:
    """Current versions from the OSM API."""
    out = {}
    for kind, ids in kinds.items():
        for i in range(0, len(ids), 200):
            chunk = [x for x in ids[i:i + 200] if x > 0]
            if not chunk:
                continue
            xml = http.get(f"{osm.API}/{kind}s", {f"{kind}s": ",".join(map(str, chunk))}, kind="osmapi", max_age=0)
            d = osm.parse(xml)
            for table in (d.nodes, d.ways, d.relations):
                for e in table.values():
                    out[(kind, e.id)] = e.version
    return out


def _spell_places(key: str, value: str) -> str:
    """A destination's places with their street types spelled out, as OSM
    writes names, whoever drafted it."""
    from .reconcile import _spelled

    if not key.startswith(("destination", "destination:street")) or key.startswith(("destination:ref", "destination:symbol", "destination:colour")):
        return value
    return "|".join(";".join(_spelled(p.strip()) for p in lane.split(";")) for lane in value.split("|"))


def _merge_ops(ops: list[dict]) -> list[dict]:
    tags: dict[tuple[str, int], dict] = {}
    out = []
    for op in ops:
        if op["op"] == "tag":
            key = (op["type"], op["id"])
            if key not in tags:
                tags[key] = {"op": "tag", "type": op["type"], "id": op["id"], "set": {}}
                out.append(tags[key])
            tags[key]["set"].update({k: _spell_places(k, v) for k, v in op.get("set", {}).items()})
        else:
            out.append(op)
    return out


def _evidence_images(ctx: Context, fids: list[str]) -> list[str]:
    ids = []
    for fid in fids:
        for o in ctx.catalog.observations(fid):
            i = json.loads(o["input"])
            ids += i.get("images", [])
            if i.get("source") and i["source"] != "aerial":
                ids.append(i["source"])
    return list(dict.fromkeys(ids))


def _steps_near(raw: list[dict], at: tuple[float, float], radius: float = 120.0) -> dict[tuple, str]:
    """Guidance at decision points near `at`, keyed by where it's made
    and the way in and out (bearings, to the nearest 10°)."""
    out = {}
    for r in raw:
        if geo.meters(tuple(r["at"]), at) > radius:
            continue
        a, o = r["approach"], r["onward"]
        if len(a) < 2 or len(o) < 2:
            continue
        key = (round(r["at"][0], 5), round(r["at"][1], 5), round(geo.bearing(tuple(a[-2]), tuple(a[-1])) / 10) % 36, round(geo.bearing(tuple(o[0]), tuple(o[1])) / 10) % 36)
        s = r["step"]
        text = "—" if not s else f"{s['text']}" + (f"  lanes {s['lanes']}" if s["lanes"] else "") + (f"  [{', '.join(s['routes'])}]" if s["routes"] else "")
        frm = " / ".join(r["in"]["routes"]) or r["in"]["name"] or "ramp"
        out[key] = (frm, text)
    return out


def run(ctx: Context, live: bool = True) -> dict:
    area = ctx.area.name
    by_site: dict[str, list] = defaultdict(list)
    for f in ctx.catalog.findings(area, ("ready",)):
        by_site[f["site"]].append(f)
    if not by_site:
        return {"proposals": 0}
    root = ctx.area.dir / "proposals"
    root.mkdir(exist_ok=True)
    results = {"written": 0, "failed": 0, "stale": 0}
    everything = edit.Edit(ctx.data)
    made = []
    for site, fs in by_site.items():
        ops = _merge_ops([op for f in fs for op in json.loads(f["details"])["decision"]["ops"]])
        e = edit.Edit(ctx.data)
        pid = f"{area}-{site}"
        try:
            e.apply(ops)
            problems = e.check()
        except edit.EditError as err:
            problems = [str(err)]
        if problems:
            ctx.catalog.upsert_proposal(pid, area, site, [f["id"] for f in fs], "failed", "", "; ".join(problems), ops)
            # Back to the deep tier, with why, without its last answer.
            for f in fs:
                details = json.loads(f["details"])
                details["reviews"] = [r for r in details.get("reviews", []) if not r.get("model", "").startswith("opus")]
                details["failed_edit"] = {"ops": ops, "problems": problems}
                ctx.catalog.db.execute("update findings set details=? where id=?", (json.dumps(details), f["id"]))
                ctx.catalog.set_status(f["id"], "promoted", "propose", f"edit refused: {'; '.join(problems)}")
            if (root / pid).exists():
                shutil.rmtree(root / pid)
            results["failed"] += 1
            continue
        if live:
            touched = defaultdict(list)
            for kind, id in e.modified:
                touched[kind].append(id)
            now = _versions(touched)
            stale = [f"{k} {i} v{ctx.data.get(k, i).version}→v{now.get((k, i))}" for k, i in e.modified if now.get((k, i)) != ctx.data.get(k, i).version]
            if stale:
                ctx.catalog.upsert_proposal(pid, area, site, [f["id"] for f in fs], "stale", "", "changed since the area was fetched: " + ", ".join(stale), ops)
                results["stale"] += 1
                continue
        everything.apply(ops)
        made.append((site, fs, ops, e, pid))
    # Proposals of sites with nothing ready any more go.
    keep = {pid for *_, pid in made}
    for d in root.glob(f"{area}-*"):
        if d.is_dir() and d.name not in keep:
            shutil.rmtree(d)
    # One build with every proposal applied, for the guidance after.
    after_raw: list[dict] = []
    if made:
        work = ctx.area.dir / "after"
        work.mkdir(exist_ok=True)
        akr = build.routing(everything.d, work / "area.akr", ctx.area)
        after_raw = build.sites(akr, ctx.area.bbox)
    before_raw = build.sites(ctx.area.dir / "area.akr", ctx.area.bbox)
    # Elements more than one proposal changes: those go up together, or one
    # at a time with a fetch between.
    shared: dict[tuple[str, int], list[str]] = defaultdict(list)
    for site, fs, ops, e, pid in made:
        for k in e.modified:
            shared[k].append(pid)
    for site, fs, ops, e, pid in made:
        s = next((x for x in ctx.sites if x.id == site), None)
        at = s.at if s else (0.0, 0.0)
        d = root / pid
        if d.exists():
            shutil.rmtree(d)
        d.mkdir()
        e.osc(d / "change.osc")
        e.josm(d / "josm.osm")
        images = _evidence_images(ctx, [f["id"] for f in fs])
        used_aerial = any(op["op"] == "lanes" for op in ops)
        sources = (["Mapillary"] if images else []) + (["Bing aerial imagery"] if used_aerial else [])
        from .sites import CLASSES

        named = [r for r in (s.roads if s else []) if r not in CLASSES and ";" not in r]
        roads = " / ".join(dict.fromkeys(part for r in named for part in r.split(" / "))) or site
        what = sorted({f["rule"] for f in fs})
        comment = _comment(what, roads, ops) + (f", {ctx.area.place}" if ctx.area.place else "")
        cs = {"comment": comment, "source": ";".join(sources), "created_by": "annaiki-cip"}
        if images:
            cs["mapillary"] = ";".join(images[:20])
        (d / "changeset.json").write_text(json.dumps(cs, indent=2, ensure_ascii=False) + "\n")
        before, after = _steps_near(before_raw, at), _steps_near(after_raw, at)
        lines = []
        for key in sorted(set(before) | set(after)):
            b, a = before.get(key, ("", "")), after.get(key, ("", ""))
            mark = "  " if b[1] == a[1] else "* "
            lines.append(f"{mark}from {b[0] or a[0]} (heading {key[2] * 10}°): {b[1]}" + ("" if b[1] == a[1] else f"\n    after: {a[1]}"))
        (d / "guidance.txt").write_text("\n".join(lines) + "\n")
        changed = any(line.startswith("* ") for line in lines)
        readme = [f"# {comment}", "", f"Site {site} ({s.kind if s else ''}) at {at[1]:.6f}, {at[0]:.6f}: {roads}", "", "## Changes", "", "```", e.summary(), "```", ""]
        if not changed:
            readme += ["Annaiki's guidance through the site doesn't change with this edit: how it reads these tags is Annaiki's to improve.", ""]
            results["no_effect"] = results.get("no_effect", 0) + 1
        readme += ["## Why", ""]
        said = set()
        for f in fs:
            dec = json.loads(f["details"])["decision"]
            if dec["note"] in said:
                continue
            said.add(dec["note"])
            readme.append(f"- {f['summary']}: {dec['note']}")
            ev = dec.get("evidence") or {}
            if "number" in ev:
                readme.append(f"  - signs read: {ev['readings']}; exit {ev['number']!r} ({ev['number_share']:.0%} of {ev['number_votes']} votes); "
                              f"destination {ev['destination']} ({ev['destination_share']:.0%}); refs {ev['refs']} ({ev['refs_share']:.0%})")
        overlap = sorted({f"{k[0]} {k[1]}: also {', '.join(x for x in shared[k] if x != pid)}" for k in e.modified if len(shared[k]) > 1})
        if overlap:
            readme += ["", "## Shared with other proposals", "", "Upload these together (`ALL/`), or upload this one and fetch again (`cip run --fetch`) before the next:", ""]
            readme += [f"- {o}" for o in overlap]
        readme += ["", "## Evidence", ""]
        readme += [f"- {mapillary.link(i)}" for i in images[:12]]
        readme += ["", "## Guidance through the site (Annaiki, before → after)", "", "```", *lines, "```", ""]
        (d / "README.md").write_text("\n".join(readme))
        ctx.catalog.upsert_proposal(pid, area, site, [f["id"] for f in fs], "ready", str(d), comment, ops, "" if changed else "no guidance effect")
        results["written"] += 1
    if made:
        d = root / "ALL"
        if d.exists():
            shutil.rmtree(d)
        d.mkdir()
        problems = everything.check()
        everything.osc(d / "change.osc")
        everything.josm(d / "josm.osm")
        (d / "README.md").write_text(f"# Every ready proposal in {area}, as one change\n\n" + "\n".join(f"- {pid}" for *_, pid in made) + "\n"
                                     + (f"\nProblems: {problems}\n" if problems else ""))
    ctx.catalog.commit()
    return results


def _comment(rules: list[str], roads: str, ops: list[dict] = ()) -> str:
    parts = []
    if {"exit-number", "junction-node"} & set(rules):
        parts.append("exit number")
    if {"exit-destination", "exit-signs-verify", "ramp-fork-destination", "step-unsigned", "terminal-destination", "entrance-destination"} & set(rules):
        parts.append("destination signs")
    if {"approach-lanes", "terminal-lanes", "exit-lanes", "lanes-count"} & set(rules):
        arrows = any(v.strip() not in ("", "none") for op in ops if op.get("op") == "lanes" for v in op.get("turn:lanes", "").split("|"))
        parts.append("turn lanes" if arrows else "lane counts")
    return f"Add {' and '.join(parts) or 'guidance tags'} at {roads}"

