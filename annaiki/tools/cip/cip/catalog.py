"""The catalog: every site, finding, piece of evidence, observation and
proposal, and what happened to each, in one SQLite file a data directory.

A finding moves through:
- open: found by a check;
- observed: evidence gathered and looked at by the triage model;
- ok: the evidence shows the data is right (closed);
- proposed: an edit is drafted from agreeing observations;
- promoted: needs deeper reasoning (observations disagree, the data says
  otherwise, the fix is more than tags, or it's Annaiki's to fix);
- ready: a proposal passed review, ready for a mapper to submit;
- rejected: review turned it down (closed);
- submitted: uploaded (closed);
- gone: the check no longer finds it (closed)."""

from __future__ import annotations

import json
import sqlite3
import time
from pathlib import Path

from .config import DATA

SCHEMA = """
create table if not exists sites (
    id text, area text, kind text, lon real, lat real, priority real, focus integer,
    roads text, nodes text, seen real, primary key (area, id));
create table if not exists findings (
    id text primary key, area text, site text, movement text, rule text, category text,
    severity integer, status text, summary text, details text, needs text,
    first_seen real, last_seen real, updated real, note text);
create index if not exists findings_status on findings (area, status);
create table if not exists evidence (
    id integer primary key, finding text, kind text, path text, meta text, created real);
create table if not exists observations (
    id integer primary key, finding text, task text, model text, input text,
    output text, cost real, created real);
create table if not exists proposals (
    id text primary key, area text, site text, findings text, status text, dir text,
    summary text, ops text, created real, updated real, note text);
create table if not exists finding_areas (
    finding text, area text, primary key (finding, area));
create table if not exists events (
    ts real, ref text, actor text, action text, note text);
create table if not exists spend (
    ts real, model text, task text, cost real, input_tokens integer, output_tokens integer, cached integer);
"""

CLOSED = ("ok", "rejected", "submitted", "gone")


class Catalog:
    def __init__(self, path: Path | None = None) -> None:
        self.path = path or DATA / "catalog.db"
        self.path.parent.mkdir(parents=True, exist_ok=True)
        self.db = sqlite3.connect(self.path, timeout=60, check_same_thread=False)
        self.db.row_factory = sqlite3.Row
        self.db.executescript(SCHEMA)

    def commit(self) -> None:
        self.db.commit()

    def event(self, ref: str, actor: str, action: str, note: str = "") -> None:
        self.db.execute("insert into events values (?,?,?,?,?)", (time.time(), ref, actor, action, note))

    def upsert_sites(self, area: str, sites) -> None:
        now = time.time()
        for s in sites:
            self.db.execute(
                "insert into sites values (?,?,?,?,?,?,?,?,?,?) on conflict (area, id) do update set kind=excluded.kind, lon=excluded.lon, lat=excluded.lat,"
                " priority=excluded.priority, focus=excluded.focus, roads=excluded.roads, nodes=excluded.nodes, seen=excluded.seen",
                (s.id, area, s.kind, s.at[0], s.at[1], s.priority, int(s.focus), json.dumps(s.roads), json.dumps(s.nodes), now),
            )

    def upsert_findings(self, area: str, findings) -> dict[str, int]:
        """Record a scan's findings: new ones open, ones seen again keep
        their status (reopened if gone), and open ones not seen are gone."""
        now = time.time()
        counts = {"new": 0, "seen": 0, "gone": 0}
        ids = set()
        for f in findings:
            ids.add(f.id)
            # Every area it's found in: one area's site may be another's too.
            self.db.execute("insert or ignore into finding_areas values (?,?)", (f.id, area))
            row = self.db.execute("select status, details from findings where id=?", (f.id,)).fetchone()
            if row is None:
                self.db.execute(
                    "insert into findings values (?,?,?,?,?,?,?,?,?,?,?,?,?,?,?)",
                    (f.id, area, f.site, f.movement, f.rule, f.category, f.severity, "open", f.summary, json.dumps(f.details), json.dumps(f.needs), now, now, now, ""),
                )
                counts["new"] += 1
            else:
                status = "open" if row["status"] == "gone" else row["status"]
                # What later stages decided stays with it.
                old = json.loads(row["details"])
                details = dict(f.details, **{k: old[k] for k in ("decision", "reviews") if k in old})
                self.db.execute(
                    "update findings set last_seen=?, summary=?, details=?, needs=?, severity=?, status=? where id=?",
                    (now, f.summary, json.dumps(details), json.dumps(f.needs), f.severity, status, f.id),
                )
                counts["seen"] += 1
        for row in self.db.execute("select id from findings where area=? and status in ('open','observed','proposed','promoted','ready')", (area,)).fetchall():
            if row["id"] not in ids:
                self.set_status(row["id"], "gone", "scan", "not found by the checks")
                counts["gone"] += 1
        for row in self.db.execute("select finding from finding_areas where area=?", (area,)).fetchall():
            if row["finding"] not in ids:
                self.db.execute("delete from finding_areas where finding=? and area=?", (row["finding"], area))
        self.commit()
        return counts

    def set_status(self, fid: str, status: str, actor: str, note: str = "") -> None:
        self.db.execute("update findings set status=?, updated=?, note=? where id=?", (status, time.time(), note, fid))
        self.event(fid, actor, status, note)

    def findings(self, area: str, status: tuple[str, ...] | None = None, rules: tuple[str, ...] | None = None) -> list[sqlite3.Row]:
        q = ("select f.*, s.priority as site_priority, s.focus as site_focus, s.kind as site_kind from findings f left join sites s on s.id=f.site and s.area=?"
             " where (f.area=? or f.id in (select finding from finding_areas where area=?))")
        args: list = [area, area, area]
        if status:
            q += f" and f.status in ({','.join('?' * len(status))})"
            args += status
        if rules:
            q += f" and f.rule in ({','.join('?' * len(rules))})"
            args += rules
        q += " order by s.focus desc, f.severity desc, s.priority desc"
        return self.db.execute(q, args).fetchall()

    def add_evidence(self, fid: str, kind: str, path: str, meta: dict) -> None:
        self.db.execute("insert into evidence (finding, kind, path, meta, created) values (?,?,?,?,?)", (fid, kind, path, json.dumps(meta), time.time()))

    def evidence(self, fid: str) -> list[sqlite3.Row]:
        return self.db.execute("select * from evidence where finding=? order by id", (fid,)).fetchall()

    def add_observation(self, fid: str, task: str, model: str, input: dict, output: dict, cost: float) -> None:
        self.db.execute(
            "insert into observations (finding, task, model, input, output, cost, created) values (?,?,?,?,?,?,?)",
            (fid, task, model, json.dumps(input), json.dumps(output), cost, time.time()),
        )

    def clear_observations(self, fid: str) -> None:
        self.db.execute("delete from observations where finding=?", (fid,))

    def observations(self, fid: str) -> list[sqlite3.Row]:
        return self.db.execute("select * from observations where finding=? order by id", (fid,)).fetchall()

    def add_spend(self, model: str, task: str, cost: float, tin: int, tout: int, cached: bool) -> None:
        self.db.execute("insert into spend values (?,?,?,?,?,?,?)", (time.time(), model, task, cost, tin, tout, int(cached)))

    def site(self, area: str, sid: str) -> sqlite3.Row | None:
        return self.db.execute("select * from sites where area=? and id=?", (area, sid)).fetchone()

    def upsert_proposal(self, pid: str, area: str, site: str, findings: list[str], status: str, dir: str, summary: str, ops: list[dict], note: str = "") -> None:
        now = time.time()
        self.db.execute(
            "insert into proposals values (?,?,?,?,?,?,?,?,?,?,?) on conflict (id) do update set findings=excluded.findings, status=excluded.status,"
            " dir=excluded.dir, summary=excluded.summary, ops=excluded.ops, updated=excluded.updated, note=excluded.note",
            (pid, area, site, json.dumps(findings), status, dir, summary, json.dumps(ops), now, now, note),
        )
        self.event(pid, "propose", status, summary)

    def proposals(self, area: str, status: tuple[str, ...] | None = None) -> list[sqlite3.Row]:
        q = "select * from proposals where area=?"
        args: list = [area]
        if status:
            q += f" and status in ({','.join('?' * len(status))})"
            args += status
        return self.db.execute(q + " order by created", args).fetchall()
