//! Planning a route between two positions: finding the roads they're on,
//! searching, and laying the result out along its line.

use crate::file::*;
use crate::metric::{Metric, Preferences};
use crate::overlay::Weights;
use crate::query::{Path, Query};

/// Metres east and north of `a` to `b` (equirectangular, fine at these
/// spans).
pub fn offset(a: [i32; 2], b: [i32; 2]) -> [f64; 2] {
    let lat = ((a[1] as f64 + b[1] as f64) * 0.5e-7).to_radians();
    [(b[0] - a[0]) as f64 * 1e-7 * 111_320.0 * lat.cos(), (b[1] - a[1]) as f64 * 1e-7 * 110_574.0]
}

pub fn meters(a: [i32; 2], b: [i32; 2]) -> f64 {
    let d = offset(a, b);
    d[0].hypot(d[1])
}

/// Degrees clockwise from north, from `a` to `b`.
pub fn bearing(a: [i32; 2], b: [i32; 2]) -> f64 {
    let d = offset(a, b);
    d[0].atan2(d[1]).to_degrees().rem_euclid(360.0)
}

fn angle_between(a: f64, b: f64) -> f64 {
    let d = (a - b).rem_euclid(360.0);
    d.min(360.0 - d)
}

/// A position on a road.
#[derive(Clone, Copy, Debug)]
pub struct Snap {
    pub edge: u32,
    /// How far along the edge from its first vertex, as a share of its
    /// length.
    pub fraction: f64,
    pub point: [i32; 2],
    /// Metres from the position snapped.
    pub distance: f64,
    /// The road's heading there, forward along the edge.
    pub bearing: f64,
    /// Which side of the edge (driven forward) the position snapped is on:
    /// 1 right, -1 left, 0 on it or not known.
    pub side: i8,
}

/// The side a place is on for a car driving `segment`, from its side of
/// the segment's edge (1 right, -1 left of the edge driven forward):
/// 1 the right, -1 the left, 0 not known.
pub fn side_driving(segment: u32, side: i8) -> i8 {
    if segment.is_multiple_of(2) { side } else { -side }
}

/// What arriving by `segment` costs on top of driving it, when the place
/// is across the road (`side` of its edge, as [`Snap::side`]): nothing on
/// the near side or a one-way road, a little across a quiet road, more
/// across a busy one, whose traffic (or median) is in the way.
pub fn arrival_penalty(g: &Routing, segment: u32, side: i8) -> i64 {
    let e = g.edge_of(segment);
    let left_hand = g.vertices[e.from as usize].flags & VERTEX_LEFT_HAND != 0;
    let near = if left_hand { -1 } else { 1 };
    let s = side_driving(g.original(segment), side);
    if s == 0 || s == near || e.speed[0] == 0 || e.speed[1] == 0 {
        0
    } else if e.class <= CLASS_SECONDARY {
        ACROSS_BUSY_SECONDS * 10
    } else {
        ACROSS_QUIET_SECONDS * 10
    }
}

/// Seconds counted against arriving across a busy road, or a quiet one.
pub const ACROSS_BUSY_SECONDS: i64 = 30;
pub const ACROSS_QUIET_SECONDS: i64 = 5;

/// The road nearest `at` within about a kilometre to start from: one a car
/// can drive at least one way, and away from to the rest of the network
/// (see [`crate::reach`]) unless none nearby can be. With a heading, roads
/// running another way count as further off, so a car keeps to its own
/// carriageway.
pub fn snap(g: &Routing, at: [i32; 2], heading: Option<f64>) -> Option<Snap> {
    nearest(g, at, heading, EDGE_TRAPPED)
}

/// [`snap`] for a destination: the nearest road a drive from the rest of the
/// network arrives on, unless none nearby is.
pub fn snap_destination(g: &Routing, at: [i32; 2]) -> Option<Snap> {
    nearest(g, at, None, EDGE_UNREACHABLE)
}

/// The nearest road, preferring those without the `cut` flag.
fn nearest(g: &Routing, at: [i32; 2], heading: Option<f64>, cut: u16) -> Option<Snap> {
    let c = [at[0].div_euclid(CELL), at[1].div_euclid(CELL)];
    // The best on roads without the flag, and the best on any.
    let mut best: Option<(f64, Snap)> = None;
    let mut any: Option<(f64, Snap)> = None;
    let mut seen: Vec<u32> = Vec::new();
    for dx in -1..=1 {
        for dy in -1..=1 {
            seen.extend_from_slice(g.edges_in(cell([(c[0] + dx) * CELL, (c[1] + dy) * CELL])));
        }
    }
    seen.sort_unstable();
    seen.dedup();
    for e in seen {
        let edge = &g.edges[e as usize];
        if edge.speed == [0, 0] || edge.class == CLASS_FERRY {
            continue;
        }
        let pts = g.edge_points(e);
        let mut walked = 0.0;
        for w in pts.windows(2) {
            let ab = offset(w[0], w[1]);
            let ap = offset(w[0], at);
            let len2 = ab[0] * ab[0] + ab[1] * ab[1];
            let len = len2.sqrt();
            let t = if len2 > 0.0 { ((ap[0] * ab[0] + ap[1] * ab[1]) / len2).clamp(0.0, 1.0) } else { 0.0 };
            let d = (ap[0] - ab[0] * t).hypot(ap[1] - ab[1] * t);
            let b = bearing(w[0], w[1]);
            let mut score = d;
            if let Some(h) = heading {
                // The closer of the directions it can be driven in.
                let off = [(0, b), (1, (b + 180.0) % 360.0)]
                    .iter()
                    .filter(|(dir, _)| edge.speed[*dir] > 0)
                    .map(|&(_, b)| angle_between(b, h))
                    .fold(180.0f64, f64::min);
                score += (off - 30.0).max(0.0) * 0.5;
            }
            let joined = edge.flags & cut == 0;
            if any.as_ref().is_none_or(|x| score < x.0) || joined && best.as_ref().is_none_or(|x| score < x.0) {
                let point = [w[0][0] + ((w[1][0] - w[0][0]) as f64 * t) as i32, w[0][1] + ((w[1][1] - w[0][1]) as f64 * t) as i32];
                let fraction = if edge.length > 0.0 { ((walked + t * len) / edge.length as f64).clamp(0.0, 1.0) } else { 0.0 };
                // Left of the edge's way is anticlockwise of it.
                let cross = ab[0] * ap[1] - ab[1] * ap[0];
                let side = if d < 2.0 { 0 } else if cross > 0.0 { -1 } else { 1 };
                let snap = Snap { edge: e, fraction, point, distance: d, bearing: b, side };
                if any.as_ref().is_none_or(|x| score < x.0) {
                    any = Some((score, snap));
                }
                if joined && best.as_ref().is_none_or(|x| score < x.0) {
                    best = Some((score, snap));
                }
            }
            walked += len;
        }
    }
    best.or(any).map(|b| b.1)
}

/// The position a share `fraction` of the way along `edge`, for a place
/// at `place` on `side` of it (as [`Snap::side`]): a destination already
/// put on its road, as a search result is.
pub fn snap_at(g: &Routing, edge: u32, fraction: f64, side: i8, place: [i32; 2]) -> Snap {
    let pts = g.edge_points(edge);
    let length = g.edges[edge as usize].length as f64;
    let goal = fraction.clamp(0.0, 1.0) * length;
    let mut walked = 0.0;
    let mut point = pts[0];
    let mut b = 0.0;
    for w in pts.windows(2) {
        let len = meters(w[0], w[1]);
        b = bearing(w[0], w[1]);
        if walked + len >= goal {
            let t = if len > 0.0 { ((goal - walked) / len).clamp(0.0, 1.0) } else { 0.0 };
            point = [w[0][0] + ((w[1][0] - w[0][0]) as f64 * t) as i32, w[0][1] + ((w[1][1] - w[0][1]) as f64 * t) as i32];
            break;
        }
        walked += len;
        point = w[1];
    }
    Snap { edge, fraction: fraction.clamp(0.0, 1.0), point, distance: meters(point, place), bearing: b, side }
}

/// A route found: its segments, and where along the first and last it
/// starts and ends, as shares of their length in the direction driven.
#[derive(Clone, Debug, Default)]
pub struct Route {
    pub segments: Vec<u32>,
    pub start: f64,
    pub end: f64,
    pub cost: i64,
    /// Expected time, seconds, and length, metres.
    pub seconds: f64,
    pub meters: f64,
    /// The line driven, and the distance along it at each point.
    pub line: Vec<[i32; 2]>,
    pub along: Vec<f64>,
    /// Distance along the route at which each segment's vertex is reached
    /// (its end), the last at the destination.
    pub segment_end: Vec<f64>,
    /// The side the destination is on, arriving: 1 right, -1 left, 0 not
    /// known.
    pub arrive_side: i8,
    /// It starts the other way from the car's heading: turning round first.
    pub turn_round: bool,
}

/// Plan from `from` (heading `heading`, if known) to `to`.
#[allow(clippy::too_many_arguments)]
pub fn plan(g: &Routing, weights: &Weights, prefs: Preferences, from: Snap, heading: Option<f64>, to: Snap, q: &mut Query) -> Option<Route> {
    let metric = Metric::new(g, prefs);
    let e = from.edge;
    let mut sources = Vec::new();
    let mut turned = Vec::new();
    for (s, remaining) in [(2 * e, 1.0 - from.fraction), (2 * e + 1, from.fraction)] {
        if !g.drivable(s) {
            continue;
        }
        let mut c = (metric.segment(s) as f64 * remaining).round() as i64;
        // Facing the other way: turning round first costs as a U-turn does.
        if let Some(h) = heading {
            let b = if s % 2 == 0 { from.bearing } else { (from.bearing + 180.0) % 360.0 };
            if angle_between(b, h) > 100.0 {
                c += (UTURN_SECONDS * 10.0) as i64;
                turned.push(s);
            }
        }
        sources.push((s, c));
    }
    let mut targets = Vec::new();
    let te = to.edge;
    for (t, past) in [(2 * te, 1.0 - to.fraction), (2 * te + 1, to.fraction)] {
        if !g.drivable(t) {
            continue;
        }
        let off = -(metric.segment(t) as f64 * past).round() as i64 + arrival_penalty(g, t, to.side);
        targets.push((t, off));
        // Arriving on a copy is arriving all the same.
        targets.extend(g.copies_of(t).map(|c| (c, off)));
    }
    let mut path = q.run(g, &metric, weights, &sources, &targets);
    // Both on one road, the destination ahead: straight there.
    if from.edge == to.edge {
        for (s, ahead) in [(2 * e, to.fraction - from.fraction), (2 * e + 1, from.fraction - to.fraction)] {
            if ahead >= 0.0 && g.drivable(s) {
                let src = sources.iter().find(|x| x.0 == s).map_or(0, |x| x.1);
                let tgt = targets.iter().find(|x| x.0 == s).map_or(0, |x| x.1);
                let direct = src + tgt;
                if path.as_ref().is_none_or(|p| direct < p.cost) && direct >= 0 {
                    path = Some(Path { cost: direct, segments: vec![s] });
                }
            }
        }
    }
    let path = path?;
    let first = path.segments[0];
    let last = *path.segments.last().unwrap();
    let start = if first % 2 == 0 || g.is_copy(first) && g.original(first).is_multiple_of(2) { from.fraction } else { 1.0 - from.fraction };
    let end = if g.original(last).is_multiple_of(2) { to.fraction } else { 1.0 - to.fraction };
    let mut r = lay_out(g, &metric, path, start, end);
    r.arrive_side = if to.distance < 2.0 { 0 } else { side_driving(g.original(last), to.side) };
    r.turn_round = turned.contains(&first);
    Some(r)
}

/// A segment's points in the direction it's driven.
pub fn segment_points(g: &Routing, s: u32) -> Vec<[i32; 2]> {
    let (e, back) = g.segment_edge(s);
    let mut pts = g.edge_points(e);
    if back {
        pts.reverse();
    }
    pts
}

/// The part of a polyline from `a` to `b` of its length (shares).
fn cut(pts: &[[i32; 2]], a: f64, b: f64) -> Vec<[i32; 2]> {
    let total: f64 = pts.windows(2).map(|w| meters(w[0], w[1])).sum();
    let (a, b) = (a * total, b * total);
    let mut out = Vec::new();
    let mut walked = 0.0;
    let at = |w: &[[i32; 2]], d: f64, len: f64| -> [i32; 2] {
        let t = if len > 0.0 { (d / len).clamp(0.0, 1.0) } else { 0.0 };
        [w[0][0] + ((w[1][0] - w[0][0]) as f64 * t) as i32, w[0][1] + ((w[1][1] - w[0][1]) as f64 * t) as i32]
    };
    for w in pts.windows(2) {
        let len = meters(w[0], w[1]);
        let next = walked + len;
        if out.is_empty() && next >= a {
            out.push(at(w, a - walked, len));
        }
        if !out.is_empty() {
            if next >= b {
                out.push(at(w, b - walked, len));
                return out;
            }
            out.push(w[1]);
        }
        walked = next;
    }
    if out.is_empty() {
        out.push(pts[pts.len() - 1]);
    }
    out
}

/// The route along `segments`, end to end, as if planned.
pub fn along(g: &Routing, prefs: Preferences, segments: Vec<u32>) -> Route {
    lay_out(g, &Metric::new(g, prefs), Path { cost: 0, segments }, 0.0, 1.0)
}

fn lay_out(g: &Routing, metric: &Metric, path: Path, start: f64, end: f64) -> Route {
    let n = path.segments.len();
    let mut r = Route { start, end, cost: path.cost, ..Default::default() };
    for (i, &s) in path.segments.iter().enumerate() {
        let pts = segment_points(g, s);
        let a = if i == 0 { start } else { 0.0 };
        let b = if i == n - 1 { end } else { 1.0 };
        let part = cut(&pts, a, b.max(a));
        for p in part {
            if r.line.last() != Some(&p) {
                let d = r.line.last().map_or(0.0, |&q| meters(q, p));
                r.along.push(r.along.last().unwrap_or(&0.0) + d);
                r.line.push(p);
            }
        }
        r.segment_end.push(*r.along.last().unwrap_or(&0.0));
        r.seconds += metric.segment_seconds(s) * (b - a).max(0.0);
        if i > 0 {
            r.seconds += metric.turn_seconds(path.segments[i - 1], s);
        }
    }
    r.meters = *r.along.last().unwrap_or(&0.0);
    r.segments = path.segments;
    r
}

impl Route {
    /// The point `d` metres along, and the heading there.
    pub fn at(&self, d: f64) -> ([i32; 2], f64) {
        let n = self.line.len();
        if n < 2 {
            return (self.line.first().copied().unwrap_or([0, 0]), 0.0);
        }
        let i = self.along.partition_point(|&a| a <= d).clamp(1, n - 1) - 1;
        let (a, b) = (self.line[i], self.line[i + 1]);
        let len = self.along[i + 1] - self.along[i];
        let t = if len > 0.0 { ((d - self.along[i]) / len).clamp(0.0, 1.0) } else { 0.0 };
        ([a[0] + ((b[0] - a[0]) as f64 * t) as i32, a[1] + ((b[1] - a[1]) as f64 * t) as i32], bearing(a, b))
    }

    /// Which segment `d` metres along is on (index into `segments`).
    pub fn segment_at(&self, d: f64) -> usize {
        self.segment_end.partition_point(|&e| e < d).min(self.segments.len().saturating_sub(1))
    }
}
