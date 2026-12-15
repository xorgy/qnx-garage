"""What the catalog holds for an area: findings by stage and rule, the
proposals ready to submit, what's Annaiki's to fix, the spend, and what
reviewers say would improve the evidence."""

from __future__ import annotations

import json
from collections import Counter, defaultdict

from .pipeline import Context


def text(ctx: Context) -> str:
    db, area = ctx.catalog.db, ctx.area.name
    out = [f"# {area}", ""]
    rows = db.execute("select rule, category, status, count(*) n from findings where area=? and status != 'gone' group by rule, category, status", (area,)).fetchall()
    table: dict = defaultdict(Counter)
    statuses = ["open", "observed", "promoted", "proposed", "ready", "ok", "rejected", "submitted"]
    for r in rows:
        table[(r["category"], r["rule"])][r["status"]] += r["n"]
    out.append("findings          " + " ".join(f"{s:>9}" for s in statuses))
    for (cat, rule), c in sorted(table.items()):
        out.append(f"{cat[:4]} {rule:<22}"[:28].ljust(28) + " ".join(f"{c.get(s, 0):>9}" for s in statuses))
    out.append("")
    props = db.execute("select * from proposals where area=? order by status, id", (area,)).fetchall()
    if props:
        out.append("proposals")
        for p in props:
            flag = f" ({p['note']})" if p["status"] == "ready" and p["note"] else ""
            out.append(f"  {p['status']:<9} {p['id']}: {p['summary']}{flag}" + (f"\n            {p['dir']}" if p["status"] == "ready" else f"\n            {p['note'][:200]}"))
        out.append("")
    interp = db.execute("select * from findings where area=? and category='interpretation' and status != 'gone'", (area,)).fetchall()
    if interp:
        out.append("Annaiki's to fix")
        for f in interp:
            d = json.loads(f["details"])
            ex = d.get("examples", [{}])[0]
            out.append(f"  {f['rule']}: {d.get('key')} ({d.get('count', 1)} places), e.g. {ex.get('summary', f['summary'])}")
        out.append("")
    spend = db.execute("select model, task, sum(cost) c, count(*) n, sum(cached) k from spend group by model, task").fetchall()
    if spend:
        out.append("spend (all areas)")
        for s in spend:
            out.append(f"  {s['model']:<7} {s['task']:<18} ${s['c']:.3f} for {s['n']} asks ({s['k']} cached)")
        out.append("")
    out += agreement(ctx)
    notes = db.execute("select note from events where action='process_note' order by ts desc limit 12").fetchall()
    if notes:
        out.append("from reviewers, on the evidence and tools")
        out += [f"  - {n['note']}" for n in notes]
    return "\n".join(out)


def finding(ctx: Context, fid: str) -> str:
    db = ctx.catalog.db
    f = db.execute("select * from findings where id=? or id like ?", (fid, fid + "%")).fetchone()
    if not f:
        return "no such finding"
    out = [f"{f['id']} {f['status']} {f['rule']} ({f['category']}, severity {f['severity']})", f["summary"], f"site {f['site']}  movement {f['movement']}", ""]
    d = json.loads(f["details"])
    out.append(json.dumps(d, indent=1, ensure_ascii=False)[:6000])
    out.append("")
    for o in ctx.catalog.observations(f["id"]):
        i, r = json.loads(o["input"]), json.loads(o["output"])
        ev = i.get("evidence")
        out.append(f"{o['task']}: {json.dumps(r, ensure_ascii=False)[:600]}\n    evidence: {ev}")
    for e in db.execute("select * from events where ref=? order by ts", (f["id"],)).fetchall():
        out.append(f"  event {e['actor']} {e['action']} {e['note'][:200]}")
    return "\n".join(out)


def agreement(ctx: Context) -> list[str]:
    """How often each tier's lane reading matches what was decided (by the
    deep tier, or a reviewed proposal): the measure of which model to trust
    with what."""
    db, area = ctx.catalog.db, ctx.area.name
    from .lanes import _arrows

    tally: dict[str, Counter] = defaultdict(Counter)
    for f in db.execute("select * from findings where area=? and rule in ('approach-lanes','terminal-lanes') and status in ('ready','ok')", (area,)).fetchall():
        ops = (json.loads(f["details"]).get("decision") or {}).get("ops") or []
        final = next((op for op in ops if op["op"] == "lanes"), None)
        for o in ctx.catalog.observations(f["id"]):
            if o["task"] != "read_lanes":
                continue
            r = json.loads(o["output"]) or {}
            if final:
                same = r.get("lanes_at_junction") == final["lanes"] and "|".join(_arrows(r)) == final["turn:lanes"]
                count = r.get("lanes_at_junction") == final["lanes"]
            else:
                same = count = None
            if same is not None:
                tally[o["model"]]["count right"] += bool(count)
                tally[o["model"]]["all right"] += bool(same)
                tally[o["model"]]["readings"] += 1
    if not tally:
        return []
    out = ["lane readings against what was decided"]
    for model, c in tally.items():
        out.append(f"  {model:<7} {c['readings']} readings: lane count right {c['count right']}, count and arrows right {c['all right']}")
    return out + [""]
