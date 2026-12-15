"""Gathering evidence for findings and having the triage model look at it.

Evidence is gathered a subject at a time (the signs along one approach,
the lanes of one approach), however many findings share it, and every
question for a batch of findings is asked at once."""

from __future__ import annotations

import hashlib
import json
from concurrent.futures import ThreadPoolExecutor
from dataclasses import dataclass, field
from pathlib import Path

from . import aerial, geo, llm, mapillary, tasks
from .catalog import Catalog
from .config import Area
from .osm import Data
from .sites import Movement, Site

LANE_SIGN_VALUES = [
    "regulatory--turn-left--g1", "regulatory--turn-right--g1", "regulatory--go-straight--g1",
    "regulatory--go-straight-or-turn-left--g1", "regulatory--go-straight-or-turn-right--g1",
    "regulatory--turn-left-or-turn-right--g1", "regulatory--left-turn-yield-on-green--g1",
    "regulatory--keep-right--g1", "regulatory--keep-left--g1",
]
MARKING_VALUES = [
    "marking--discrete--arrow--left", "marking--discrete--arrow--right", "marking--discrete--arrow--straight",
    "marking--discrete--arrow--straight-left", "marking--discrete--arrow--straight-right",
]


@dataclass
class SignRead:
    feature: str
    value: str
    at: tuple[float, float]
    before: float  # metres before the junction along the approach (negative: past it, on the way on)
    offset: float
    images: list[str]
    read: dict | None
    evidence: list[str] = field(default_factory=list)


@dataclass
class LaneRead:
    source: str  # "aerial" or a Mapillary image id
    read: dict | None
    evidence: str = ""
    meta: dict = field(default_factory=dict)


def _turn_word(angle: float) -> str:
    a = abs(angle)
    side = "right" if angle > 0 else "left"
    return "straight" if a < 25 else (f"slight {side}" if a < 60 else (side if a < 150 else "back"))


def _subject(kind: str, m: Movement) -> str:
    return f"{kind}-{m.node}-{m.into.way}{'f' if m.into.forward else 'b'}"


class Observer:
    def __init__(self, area: Area, data: Data, sites: list[Site], catalog: Catalog, model: str = llm.TIERS["triage"]) -> None:
        self.area, self.data, self.catalog, self.model = area, data, catalog, model
        self.sites = {s.id: s for s in sites}
        self.movements = {m.id: (s, m) for s in sites for m in s.movements}
        self._features: dict[str, dict] | None = None
        self.signs: dict[str, list[SignRead]] = {}
        self.lanes: dict[str, list[LaneRead]] = {}
        self.dir = area.dir / "evidence"
        self.dir.mkdir(exist_ok=True)

    def features(self, lines: list[list[tuple[float, float]]]) -> list[dict]:
        """Guide and lane signs near these lines."""
        pts = [p for line in lines for p in line]
        pad = 0.0006
        bbox = (min(p[0] for p in pts) - pad, min(p[1] for p in pts) - pad, max(p[0] for p in pts) + pad, max(p[1] for p in pts) + pad)
        if self._features is None:
            self._features = {}
        for f in mapillary.features(bbox, mapillary.GUIDE_SIGNS + LANE_SIGN_VALUES):
            self._features.setdefault(f["id"], f)
        return [f for f in self._features.values() if bbox[0] <= f["geometry"]["coordinates"][0] <= bbox[2] and bbox[1] <= f["geometry"]["coordinates"][1] <= bbox[3]]

    def _save(self, subject: str, name: str, data: bytes) -> str:
        d = self.dir / subject
        d.mkdir(exist_ok=True)
        p = d / name
        p.write_bytes(data)
        return str(p)

    # Signs.

    def sign_asks(self, site: Site, m: Movement) -> list[tuple[str, SignRead, llm.Ask | None]]:
        """The signs along `m`'s approach (and just past the junction, where
        a gore sign stands), each with its crops and the question."""
        subject = _subject("signs", m)
        if subject in self.signs:
            return []
        exiting = m.into.road["freeway"] and m.out.road["link"]
        reach = 2500.0 if exiting else (600.0 if m.into.road["link"] or site.kind.startswith("ramp") else 300.0)
        approach = geo.tail(m.approach, reach)
        onward = geo.head(m.onward, 250.0 if exiting else 40.0)
        total = geo.length(approach)
        travel = m.bearing_in
        out = []
        reads: list[SignRead] = []
        self.signs[subject] = reads
        candidates = []
        for f in self.features([approach, onward]):
            if f["object_value"] not in mapillary.GUIDE_SIGNS and not f["object_value"].startswith("regulatory--"):
                continue
            p = tuple(f["geometry"]["coordinates"])
            a_along, a_off, a_bearing = geo.project(approach, p)
            o_along, o_off, o_bearing = geo.project(onward, p)
            if abs(a_off) <= 35 and 0 < a_along < total:
                candidates.append((f, p, total - a_along, a_off, a_bearing))
            elif abs(o_off) <= 25 and 0 < o_along < geo.length(onward):
                candidates.append((f, p, -o_along, o_off, o_bearing))

        def crops_of(c):
            f, p, before, off, b = c
            if not mapillary.facing(f, b):
                return None
            crops = []
            for det in mapillary.pick_detections(mapillary.feature_detections(f["id"]), p, b):
                try:
                    x = mapillary.crop_detection(det, p)
                except Exception:
                    x = None
                if x and x.image not in {y.image for y in crops}:
                    crops.append(x)
                if len(crops) >= 3:
                    break
            return crops

        with ThreadPoolExecutor(8) as pool:
            results = list(pool.map(crops_of, candidates))
        for (f, p, before, off, b), crops in zip(candidates, results):
            if crops is None:
                continue
            r = SignRead(f["id"], f["object_value"], p, before, off, [c.image for c in crops], None)
            reads.append(r)
            if not crops:
                out.append((subject, r, None))
                continue
            r.evidence = [self._save(subject, f"sign-{f['id']}-{c.image}.jpg", c.jpeg) for c in crops]
            road = " / ".join(m.into.road["routes"]) or m.into.road["name"] or "the road"
            where = f"{before:.0f} m before the junction" if before >= 0 else f"{-before:.0f} m past where the ramp leaves"
            context = f"Seen by drivers heading {travel:.0f}° on {road}, {where}. Mapillary classed it '{f['object_value']}'."
            ask = llm.Ask("read_sign", tasks.READ_SIGN_SYSTEM, tasks.read_sign_text(context, len(crops)), tasks.READ_SIGN_SCHEMA, [c.jpeg for c in crops], self.model)
            out.append((subject, r, ask))
        return out

    # Lanes.

    def lane_asks(self, site: Site, m: Movement) -> list[tuple[str, LaneRead, llm.Ask]]:
        subject = _subject("lanes", m)
        if subject in self.lanes:
            return []
        self.lanes[subject] = []
        out = []
        approach = m.approach
        total = geo.length(approach)
        before = min(180.0, total)
        lines = []
        near = {w for n in site.nodes for w in self.data.node_ways(n)}
        for wid in near:
            lines.append((self.data.coords(self.data.ways[wid]), (255, 60, 60, 110)))
        # The road of interest, marked where it's well back from the junction.
        far = [p for p, d in zip(approach, geo.cumulative(approach)) if total - d >= 60.0]
        ours = lines + ([(far, (0, 255, 255, 230))] if len(far) >= 2 else [])
        # A two-way road's lanes this way are right of its centreline (a
        # left-turn lane may open over it); the other way's are left out.
        oneway = m.into.road["oneway"]
        shift = 0.0 if oneway else 4.0
        img, meta = aerial.ribbon(approach, before=before, after=30.0, width=30.0, lines=ours, across=shift)
        close, _ = aerial.ribbon(approach, before=min(70.0, total), after=10.0, width=22.0, mpp=0.07, lines=[], ticks=10.0, across=shift)
        lr = LaneRead("aerial", None, self._save(subject, "aerial.jpg", img), meta)
        self._save(subject, "aerial-close.jpg", close)
        self.lanes[subject].append(lr)
        road = " / ".join(m.into.road["routes"]) or m.into.road["name"] or "the road"
        cross = ", ".join(r for r in site.roads if r != road)
        lanes = m.into.road["lanes"]
        turns = sorted({_turn_word(a) for a in m.options})
        context = (f"The road is {road}{' (one-way)' if oneway else ''}, mapped with {lanes or 'an unknown number of'} lane(s) this way, arriving at its junction with {cross}, "
                   f"where it can go {', '.join(turns)} (no other way, so no lane leads elsewhere). "
                   "Image 1: the approach, the road of interest marked cyan further back. Image 2: a close-up of its last 70 m, for painted arrows.")
        lr.meta["context"] = context
        out.append((subject, lr, llm.Ask("read_lanes", tasks.LANES_SYSTEM, tasks.lanes_text(context), tasks.LANES_SCHEMA, [img, close], self.model)))
        # Street level: a couple of photos taken approaching.
        for iid in self.approach_photos(m):
            img = mapillary.view(iid, m.at)
            if not img:
                continue
            meta = mapillary.image_meta(iid)
            d = geo.meters(mapillary.position(meta), m.at)
            lr = LaneRead(iid, None, self._save(subject, f"street-{iid}.jpg", img), {"distance": round(d, 1), "captured_at": meta.get("captured_at")})
            self.lanes[subject].append(lr)
            ctx = f"Taken {d:.0f} m before the junction of {road} with {cross}, facing it."
            out.append((subject, lr, llm.Ask("read_street_lanes", tasks.STREET_LANES_SYSTEM, tasks.street_text(ctx), tasks.STREET_LANES_SCHEMA, [img], self.model)))
        return out

    def approach_photos(self, m: Movement, k: int = 2) -> list[str]:
        line = geo.tail(m.approach, 120.0)
        lons = [p[0] for p in line]
        lats = [p[1] for p in line]
        bbox = (min(lons) - 0.0004, min(lats) - 0.0004, max(lons) + 0.0004, max(lats) + 0.0004)
        total = geo.length(line)
        travel = m.bearing_in
        scored = []
        for im in mapillary.images(bbox):
            p = mapillary.position(im)
            along, off, b = geo.project(line, p)
            before = total - along
            if abs(off) > 10 or not 20 <= before <= 100:
                continue
            if not im.get("is_pano") and abs(geo.turn(b, mapillary.heading(im))) > 25:
                continue
            age = mapillary.recency(im.get("captured_at", 0))
            scored.append((age + (0.5 if im.get("is_pano") else 0) + abs(before - 45) / 60, im["id"], im.get("sequence")))
        scored.sort()
        out, seqs = [], set()
        for _, iid, seq in scored:
            if seq in seqs:
                continue
            seqs.add(seq)
            out.append(iid)
            if len(out) >= k:
                break
        return out

    # Running.

    def observe(self, findings: list, workers: int = 6) -> dict:
        """Gather and ask for every finding that needs evidence; record
        the readings. Returns spend and counts."""
        sign_jobs, lane_jobs = [], []
        by_finding: dict[str, list[str]] = {}
        for f in findings:
            needs = json.loads(f["needs"])
            if not needs:
                continue
            sm = self.movements.get(f["movement"])
            if not sm:
                continue
            site, m = sm
            subjects = []
            if "signs" in needs:
                sign_jobs += self.sign_asks(site, m)
                subjects.append(_subject("signs", m))
            if "aerial" in needs or "street" in needs:
                lane_jobs += self.lane_asks(site, m)
                subjects.append(_subject("lanes", m))
            by_finding[f["id"]] = subjects
        jobs = [j for j in sign_jobs if j[2] is not None] + lane_jobs
        answers = llm.ask_many([j[2] for j in jobs], self.catalog, workers)
        cost = 0.0
        for (subject, rec, ask), ans in zip(jobs, answers):
            rec.read = ans.output
            cost += ans.cost
        for fid, subjects in by_finding.items():
            self.catalog.clear_observations(fid)
            for subject in subjects:
                for r in self.signs.get(subject, []):
                    self.catalog.add_observation(fid, "read_sign", self.model, {"feature": r.feature, "value": r.value, "at": r.at, "before": r.before, "offset": r.offset, "images": r.images, "evidence": r.evidence}, r.read or {}, 0.0)
                for r in self.lanes.get(subject, []):
                    self.catalog.add_observation(fid, "read_lanes" if r.source == "aerial" else "read_street_lanes", self.model, {"source": r.source, "evidence": r.evidence, "meta": r.meta}, r.read or {}, 0.0)
            self.catalog.set_status(fid, "observed", "observe")
        self.catalog.commit()
        return {"asked": len(jobs), "cost": cost, "cached": sum(a.cached for a in answers), "failed": sum(a.output is None for a in answers)}
