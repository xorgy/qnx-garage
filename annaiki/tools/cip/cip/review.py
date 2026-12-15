"""The review tier: a stronger model checks each draft proposal against
its evidence, and each promoted finding that has a drafted edit. Approved
proposals are ready; changed ones are drafted again with the reviewer's
values; rejected ones go back as promoted, with the reason.

What reviewers say about the evidence and tools (process notes) is kept,
for improving the pipeline."""

from __future__ import annotations

import json
from pathlib import Path

from . import llm, tasks
from .pipeline import Context

MAX_IMAGES = 6


def _images(ctx: Context, fids: list[str]) -> list[bytes]:
    """The evidence a reviewer sees: the sign crops nearest the junction,
    the aerial strips."""
    signs, aerials = [], []
    for fid in fids:
        for o in ctx.catalog.observations(fid):
            i = json.loads(o["input"])
            r = json.loads(o["output"]) or {}
            if o["task"] == "read_sign" and r.get("legible") and r.get("kind") in ("exit_direction", "exit_gore", "advance_guide", "lane_control", "route_markers"):
                for p in i.get("evidence", [])[:1]:
                    signs.append((abs(i.get("before", 0)), p))
            elif o["task"] == "read_lanes":
                p = i.get("evidence")
                if p:
                    aerials += [p, p.replace("aerial.jpg", "aerial-close.jpg")]
    signs.sort()
    paths = list(dict.fromkeys(aerials + [p for _, p in signs]))[:MAX_IMAGES]
    return [Path(p).read_bytes() for p in paths if Path(p).exists()]


def _compiled(ctx: Context, ops: list[dict]) -> list[str]:
    """The edit as it would be made: each step, and the tags of every way
    it touches after, with its direction and length."""
    from . import edit, geo

    e = edit.Edit(ctx.data)
    try:
        e.apply(ops)
    except edit.EditError as err:
        return [f"(the edit can't be made: {err})"]
    out = e.summary().splitlines()
    for kind, id in sorted(e.created | e.modified):
        if kind == "way":
            w = e.d.ways[id]
            out.append(f"way {id} after ({geo.length(e.d.coords(w)):.0f} m, from node {w.nodes[0]} to {w.nodes[-1]}): {json.dumps(w.tags, ensure_ascii=False)}")
    return out


def _current(ctx: Context, ops: list[dict]) -> list[str]:
    out = []
    for op in ops:
        if op["op"] == "tag":
            e = ctx.data.get(op["type"], op["id"])
            out.append(f"{op['type']} {op['id']} now: {json.dumps(e.tags, ensure_ascii=False) if e else 'missing'}")
        elif op["op"] == "lanes":
            w = ctx.data.ways.get(op["way"])
            out.append(f"way {op['way']} now: {json.dumps(w.tags, ensure_ascii=False) if w else 'missing'}")
    return out


def _ask(ctx: Context, model: str, fids: list[str], ops: list[dict], readme: str) -> llm.Ask:
    findings = [ctx.catalog.db.execute("select * from findings where id=?", (f,)).fetchone() for f in fids]
    lines = ["Proposed edit (operations):", json.dumps(ops, ensure_ascii=False, indent=1), "", "Current data:", *_current(ctx, ops), "",
             "The edit as it would be made (lanes ops: 'forward' means traffic drives in the way's node order, so its tags take :forward on a two-way way):",
             *_compiled(ctx, ops), "", "Findings and what triage concluded:"]
    for f in findings:
        dec = json.loads(f["details"]).get("decision", {})
        lines.append(f"- {f['summary']}: {dec.get('note', '')}")
        ev = dec.get("evidence") or {}
        lines.append(f"  evidence summary: {json.dumps(ev, ensure_ascii=False)[:1500]}")
    if readme:
        lines += ["", "Proposal as written:", readme[:4000]]
    lines += ["", "The images are the evidence: sign crops (nearest the junction first) and, for lanes, the aerial strip and its close-up "
              "(traffic drives up the page; yellow numbers are metres back from the junction, marked magenta)."]
    return llm.Ask("review", tasks.REVIEW_SYSTEM, "\n".join(lines), tasks.REVIEW_SCHEMA, _images(ctx, fids), model)


def _apply_changes(ops: list[dict], changes: list[dict]) -> list[dict]:
    for c in changes:
        for op in ops:
            if op["op"] == "tag" and c["element"] in (f"{op['type']} {op['id']}", f"{op['type'][0]}{op['id']}", str(op["id"])):
                if c["value"]:
                    op["set"][c["key"]] = c["value"]
                else:
                    op["set"].pop(c["key"], None)
            elif op["op"] == "lanes" and c["key"] in ("turn:lanes", "lanes") and str(op["way"]) in c["element"]:
                if c["key"] == "lanes" and c["value"].isdigit():
                    op["lanes"] = int(c["value"])
                elif c["key"] == "turn:lanes" and c["value"]:
                    op["turn:lanes"] = c["value"]
    return [op for op in ops if op["op"] != "tag" or op["set"]]


def _check_reads(ctx: Context, model: str) -> int:
    """A blind second reading of the lanes, by `model`, for each lane
    finding triage couldn't settle: the same images and question triage
    had, not its answer."""
    jobs = []
    for f in ctx.catalog.findings(ctx.area.name, ("promoted",)):
        if f["rule"] not in ("approach-lanes", "terminal-lanes"):
            continue
        obs = ctx.catalog.observations(f["id"])
        if any(o["task"] == "read_lanes" and o["model"] == model for o in obs):
            continue
        for o in obs:
            if o["task"] == "read_lanes":
                i = json.loads(o["input"])
                p = Path(i["evidence"])
                images = [p.read_bytes(), p.with_name("aerial-close.jpg").read_bytes()]
                ask = llm.Ask("check_lanes", tasks.LANES_SYSTEM, tasks.lanes_text(i["meta"].get("context", "")), tasks.LANES_SCHEMA, images, model)
                jobs.append((f["id"], i, ask))
                break
    answers = llm.ask_many([j[2] for j in jobs], ctx.catalog, workers=4)
    for (fid, i, ask), ans in zip(jobs, answers):
        if ans.output:
            ctx.catalog.add_observation(fid, "read_lanes", model, i, ans.output, ans.cost)
    ctx.catalog.commit()
    return len(jobs)


def run(ctx: Context, model: str) -> dict:
    """Check readings for drafted lanes, then a review of each proposed
    finding (and each promoted tag edit): approved ones are ready to go
    into a site's proposal; rejected ones are promoted, with the reason."""
    from . import reconcile

    checked = _check_reads(ctx, model)
    if checked:
        for f in ctx.catalog.findings(ctx.area.name, ("promoted",)):
            if any(o["task"] == "read_lanes" and o["model"] == model for o in ctx.catalog.observations(f["id"])):
                ctx.catalog.set_status(f["id"], "observed", f"review:{model}", "checked")
        ctx.catalog.commit()
        reconcile.run(ctx)
    area = ctx.area.name
    jobs = []
    for f in ctx.catalog.findings(area, ("proposed", "promoted")):
        ops = json.loads(f["details"]).get("decision", {}).get("ops") or []
        lanes = any(op["op"] == "lanes" for op in ops)
        if not ops or f["category"] != "data" or (f["status"] == "promoted" and lanes):
            continue
        if any(r["model"] == model for r in json.loads(f["details"]).get("reviews", [])) and f["status"] == "promoted":
            continue
        jobs.append((f["id"], ops, _ask(ctx, model, [f["id"]], ops, "")))
    answers = llm.ask_many([j[2] for j in jobs], ctx.catalog, workers=4)
    counts = {"checked": checked, "approve": 0, "change": 0, "reject": 0, "failed": 0}
    for (fid, ops, _), ans in zip(jobs, answers):
        r = ans.output
        if not r:
            counts["failed"] += 1
            continue
        verdict = r["verdict"]
        counts[verdict] += 1
        if r.get("process_note"):
            ctx.catalog.event(fid, f"review:{model}", "process_note", r["process_note"])
        row = ctx.catalog.db.execute("select details from findings where id=?", (fid,)).fetchone()
        details = json.loads(row["details"])
        details.setdefault("reviews", []).append({"model": model, "verdict": verdict, "reason": r["reason"], "changes": r.get("changes", [])})
        if verdict == "change":
            details["decision"]["ops"] = _apply_changes(json.loads(json.dumps(ops)), r.get("changes", []))
        ctx.catalog.db.execute("update findings set details=? where id=?", (json.dumps(details), fid))
        if verdict in ("approve", "change") and details["decision"]["ops"]:
            ctx.catalog.set_status(fid, "ready", f"review:{model}", r["reason"])
        else:
            ctx.catalog.set_status(fid, "promoted", f"review:{model}", f"rejected: {r['reason']}")
    ctx.catalog.commit()
    return counts
