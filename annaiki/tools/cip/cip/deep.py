"""The deep tier: the strongest model takes each promoted finding with all
its evidence and every reading so far, and fixes it, closes it, says what
evidence would settle it, or hands it to Annaiki. Its edits are made and
checked like any other before they're ready."""

from __future__ import annotations

import json
from pathlib import Path

from . import edit, llm, tasks
from .pipeline import Context

MAX_IMAGES = 8


def _evidence(ctx: Context, fid: str) -> tuple[list[bytes], list[str]]:
    images, lines, seen = [], [], set()
    signs = []
    for o in ctx.catalog.observations(fid):
        i, r = json.loads(o["input"]), json.loads(o["output"]) or {}
        if o["task"] == "read_lanes":
            p = Path(i["evidence"])
            for q in (p, p.with_name("aerial-close.jpg")):
                if q.exists() and str(q) not in seen:
                    seen.add(str(q))
                    images.append((0, q, f"image: aerial {'close-up' if 'close' in q.name else 'strip'}"))
            lines.append(f"{o['model']} aerial reading: {json.dumps(r, ensure_ascii=False)}")
        elif o["task"] == "read_street_lanes":
            p = Path(i["evidence"])
            if p.exists() and str(p) not in seen:
                seen.add(str(p))
                images.append((1, p, f"image: street photo {i.get('meta', {}).get('distance', '?')} m back"))
            lines.append(f"{o['model']} street reading ({i.get('meta', {}).get('distance', '?')} m back): {json.dumps(r, ensure_ascii=False)}")
        elif o["task"] == "read_sign" and r.get("legible"):
            if i.get("evidence"):
                signs.append((abs(i.get("before", 0)), Path(i["evidence"][0]), f"image: sign {i.get('before', 0):.0f} m before the junction"))
            lines.append(f"sign {i.get('before', 0):.0f} m before: {r.get('kind')} '{r.get('text')}' ({r.get('confidence')})")
    signs.sort(key=lambda x: x[0])
    chosen = sorted(images, key=lambda x: x[0])[:MAX_IMAGES - min(4, len(signs))] + [(2, p, t) for _, p, t in signs[:4]]
    return [p.read_bytes() for _, p, _ in chosen], [t for _, _, t in chosen] + lines


def _ops(raw: list[dict], drafted: list[dict], forward: bool | None) -> list[dict]:
    """The answer's ops as the edit engine takes them. A lanes op leaving out
    its direction or the other direction's lanes takes them from the drafted
    op on the same way and node, else the approach's direction."""
    out = []
    for op in raw:
        if op.get("op") == "tag" and op.get("type") and op.get("id"):
            out.append({"op": "tag", "type": op["type"], "id": op["id"], "set": {kv["key"]: kv["value"] for kv in op.get("set", [])}})
        elif op.get("op") == "lanes" and op.get("way") and op.get("node") and op.get("lanes"):
            turn = op.get("turn_lanes") or op.get("turn:lanes")
            if not turn or "|" not in turn and op["lanes"] > 1:
                continue
            draft = next((d for d in drafted if d.get("op") == "lanes" and d.get("way") == op["way"] and d.get("node") == op["node"]), {})
            ahead = op.get("forward", draft.get("forward", forward))
            x = {"op": "lanes", "way": op["way"], "node": op["node"], "forward": bool(ahead), "from_m": op.get("from_m") or None, "lanes": op["lanes"],
                 "turn:lanes": "|".join("" if v.strip() == "none" else v.strip() for v in turn.split("|"))}
            other = op.get("other_lanes", draft.get("other_lanes"))
            if other is not None and other >= 0:
                x["other_lanes"] = other
            out.append(x)
    return out


def _whole_ways(ctx: Context, ops: list[dict]) -> list[str]:
    """Turn lanes or a lane split set on all of a way longer than a block:
    they belong on the stretch the lanes run, with a lanes op."""
    from . import geo
    from .lanes import WHOLE_BLOCK

    out = []
    for op in ops:
        if op["op"] != "tag" or op["type"] != "way" or op["id"] not in ctx.data.ways:
            continue
        if not any(k.startswith(("lanes:", "turn:lanes")) for k in op["set"]):
            continue
        pts = ctx.data.coords(ctx.data.ways[op["id"]])
        length = sum(geo.meters(a, b) for a, b in zip(pts, pts[1:]))
        if length > WHOLE_BLOCK:
            out.append(f"way {op['id']}: lane tags set on all {length:.0f} m of it; give the lanes where they run with a lanes op and from_m")
    return out


# The least severity the deep tier spends on, and its spend a run, dollars.
MIN_SEVERITY = 3
BUDGET = 3.0


def run(ctx: Context, model: str, limit: int = 0, budget: float = BUDGET, min_severity: int = MIN_SEVERITY, again: bool = True) -> dict:
    movements = ctx.movements
    jobs = []
    for f in ctx.catalog.findings(ctx.area.name, ("promoted",)):
        if f["category"] != "data" or f["severity"] < min_severity:
            continue
        details = json.loads(f["details"])
        if any(r.get("model") == model for r in details.get("reviews", [])):
            continue
        images, ev = _evidence(ctx, f["id"])
        if not images:
            continue
        sm = movements.get(f["movement"])
        lines = [f"Finding: {f['summary']}", f"Where it stands: {f['note']}"]
        if sm:
            site, m = sm
            win, wout = ctx.data.ways[m.into.way], ctx.data.ways[m.out.way]
            lines += [f"Junction node {m.node} {json.dumps(ctx.data.nodes[m.node].tags)}; roads {site.roads}; turn options (degrees, right +): {m.options}",
                      f"Way in {m.into.way}, driven {'forward (its node order)' if m.into.forward else 'backward (against its node order)'}: {json.dumps(win.tags, ensure_ascii=False)}",
                      f"Way out {m.out.way}: {json.dumps(wout.tags, ensure_ascii=False)}",
                      f"Annaiki says here: {(m.step or {}).get('text', '(nothing)')} {(m.step or {}).get('lanes', '')}"]
        for r in details.get("reviews", []):
            lines.append(f"{r['model']} review: {r['verdict']}: {r['reason']}")
        drafted = details.get("decision", {}).get("ops")
        if drafted:
            lines.append(f"Drafted edit: {json.dumps(drafted, ensure_ascii=False)}")
        if details.get("failed_edit"):
            lines.append(f"An earlier edit, {json.dumps(details['failed_edit']['ops'], ensure_ascii=False)}, was refused by the edit checks: {'; '.join(details['failed_edit']['problems'])}")
        lines += ["", "Evidence (images in this order, then readings):", *ev]
        jobs.append((f, llm.Ask("deep", tasks.DEEP_SYSTEM, "\n".join(lines), tasks.DEEP_SCHEMA, images, model)))
    # Within budget: at about this much an ask (images dominate).
    per_ask = 0.06
    jobs = jobs[: min(limit or len(jobs), int(budget / per_ask))]
    answers = llm.ask_many([j[1] for j in jobs], ctx.catalog, workers=3)
    counts = {"fix": 0, "ok": 0, "unsure": 0, "annaiki": 0, "failed": 0, "invalid": 0, "retried": 0, "cost": 0.0}
    for (f, _), ans in zip(jobs, answers):
        counts["cost"] += ans.cost
        r = ans.output
        if not r:
            counts["failed"] += 1
            continue
        details = json.loads(f["details"])
        details.setdefault("reviews", []).append({"model": model, "verdict": r["verdict"], "reason": r["note"], "needs": r.get("needs", "")})
        if r.get("process_note"):
            ctx.catalog.event(f["id"], f"deep:{model}", "process_note", r["process_note"])
        status, note = "promoted", r["note"]
        if r["verdict"] == "fix":
            sm = movements.get(f["movement"])
            ops = _ops(r["ops"], details.get("decision", {}).get("ops") or [], sm[1].into.forward if sm else None)
            e = edit.Edit(ctx.data)
            try:
                e.apply(ops)
                problems = e.check() + _whole_ways(ctx, ops)
            except edit.EditError as err:
                problems = [str(err)]
            if ops and not problems:
                details["decision"] = {"note": r["note"], "ops": ops, "evidence": details.get("decision", {}).get("evidence", {})}
                status = "ready"
            else:
                counts["invalid"] += 1
                problems = problems or ["no usable ops"]
                note = f"deep fix not made: {'; '.join(problems)}: {r['note']}"
                # Asked again once, with what the edit checks found.
                if not details.get("failed_edit", {}).get("deep"):
                    details["reviews"].pop()
                    details["failed_edit"] = {"ops": ops or r["ops"], "problems": problems, "deep": True}
                    counts["retried"] += 1
        elif r["verdict"] == "ok":
            status = "ok"
        elif r["verdict"] == "unsure":
            note = f"needs: {r.get('needs', '')}: {r['note']}"
        else:
            note = f"Annaiki's to fix: {r['note']}"
        counts[r["verdict"]] += 1
        ctx.catalog.db.execute("update findings set details=? where id=?", (json.dumps(details), f["id"]))
        ctx.catalog.set_status(f["id"], status, f"deep:{model}", note)
    ctx.catalog.commit()
    if again and counts["retried"] and budget - counts["cost"] >= per_ask:
        more = run(ctx, model, limit, budget - counts["cost"], min_severity, again=False)
        counts = {k: counts[k] + more.get(k, 0) for k in counts} | {"retried": counts["retried"]}
    counts["cost"] = round(counts["cost"], 3)
    return counts
