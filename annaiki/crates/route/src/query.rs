//! Shortest paths over the overlay.
//!
//! A bidirectional search over segments. Near its ends it goes turn by turn;
//! further off, at a segment entering a cell that holds none of the query's
//! end vertices, it crosses the whole cell at once by the cell's matrix: the
//! highest level's such cell that the segment enters. The cell hops of the
//! path found are then unpacked, level by level, by searching the cell again
//! below.
//!
//! The forward search's distance at a segment is the cost to its end; the
//! backward search's is the cost from its end to the target. A source starts
//! with the part of its segment still to drive; a target with minus the part
//! of it past the target.
//!
//! A path leaves its first segment: a target on a source's own segment is
//! reached by coming round to it again, never by driving it backwards. The
//! caller takes the direct way to a target ahead on the same segment.

use crate::file::*;
use crate::metric::Cost;
use crate::overlay::{INF, Map, Search, Weights};
use std::cmp::Reverse;
use std::collections::BinaryHeap;

/// How a search reached a segment: from the start, by a turn from another,
/// or across a cell at a level (1 up) from another.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Via {
    Start,
    Turn(u32),
    Cell(u32, u8),
}

/// A search's label on a segment. Reached across a cell, it also carries
/// the vertex the search goes on from (forward, the segment's end; backward,
/// its start) and the segment's boundary level, from the overlay's lists,
/// so the search needn't read the network for them.
#[derive(Clone, Copy, Debug)]
struct Label {
    dist: i64,
    via: Via,
    end: u32,
    level: u8,
}

#[derive(Default)]
struct Side {
    label: Map<Label>,
    heap: BinaryHeap<Reverse<(i64, u32)>>,
}

impl Side {
    fn start(&mut self, ends: &[(u32, i64)]) {
        self.label.clear();
        self.heap.clear();
        for &(s, d) in ends {
            self.relax(s, d, Via::Start, NONE, 0);
        }
    }

    fn relax(&mut self, node: u32, d: i64, via: Via, end: u32, level: u8) -> bool {
        let e = self.label.entry(node).or_insert(Label { dist: i64::MAX, via: Via::Start, end: NONE, level: 0 });
        if d < e.dist {
            *e = Label { dist: d, via, end, level };
            self.heap.push(Reverse((d, node)));
            true
        } else {
            false
        }
    }

    fn dist(&self, node: u32) -> Option<i64> {
        self.label.get(&node).map(|l| l.dist)
    }

    fn top(&mut self) -> Option<i64> {
        while let Some(&Reverse((d, v))) = self.heap.peek() {
            if d > self.label[&v].dist {
                self.heap.pop();
            } else {
                return Some(d);
            }
        }
        None
    }
}

/// A query's working state, reusable.
#[derive(Default)]
pub struct Query {
    forward: Side,
    backward: Side,
    search: Search,
    /// How many segments the last query settled.
    pub settled: usize,
}

/// A path: its cost and its segments, source to target.
#[derive(Debug, Clone, PartialEq)]
pub struct Path {
    pub cost: i64,
    pub segments: Vec<u32>,
}

impl Query {
    /// The cheapest path from a source to a target, of at least one turn;
    /// each source with the cost of what's left of it to drive, each target
    /// with minus what's past it.
    pub fn run(&mut self, g: &Routing, cost: &impl Cost, w: &Weights, sources: &[(u32, i64)], targets: &[(u32, i64)]) -> Option<Path> {
        // The vertices the query starts and ends around: cells holding any
        // are searched turn by turn.
        let mut ends: Vec<u32> = sources.iter().chain(targets).flat_map(|&(s, _)| {
            let (a, b) = g.ends(s);
            [a, b]
        }).collect();
        ends.sort_unstable();
        ends.dedup();
        let free = |level: &Level, v: u32| {
            let r = level.range(level.cell_of(v));
            let i = ends.partition_point(|&e| e < r.start);
            i == ends.len() || ends[i] >= r.end
        };
        // The level a segment crosses its cell at going forward (into the
        // cell its end is in) or backward (out of its start's): the highest
        // it's a boundary at whose cell there holds none of the query's ends.
        let query_level = |boundary: u8, v: u32| -> usize {
            let top = (boundary as usize).min(g.levels.len());
            (1..=top).rev().find(|&l| free(&g.levels[l - 1], v)).unwrap_or(0)
        };
        // Where a label goes on from, and its boundary level: carried, or
        // read from the network near the ends.
        let forward_end = |x: u32, l: &Label| if l.end != NONE { (l.end, l.level) } else { (g.ends(x).1, g.boundary_level[x as usize]) };
        let backward_end = |y: u32, l: &Label| if l.end != NONE { (l.end, l.level) } else { (g.ends(y).0, g.boundary_level[y as usize]) };

        self.forward.start(sources);
        self.backward.start(targets);
        self.settled = 0;
        let mut best: Option<(i64, u32)> = None;
        let meet = |best: &mut Option<(i64, u32)>, node: u32, total: i64| {
            if best.is_none_or(|b| total < b.0) {
                *best = Some((total, node));
            }
        };
        loop {
            let (tf, tb) = (self.forward.top(), self.backward.top());
            let bound = match (tf, tb) {
                (Some(a), Some(b)) => a + b,
                _ => break,
            };
            if best.is_some_and(|b| bound >= b.0) {
                break;
            }
            self.settled += 1;
            if tf.unwrap() <= tb.unwrap() {
                let Reverse((d, x)) = self.forward.heap.pop().unwrap();
                let (v, boundary) = forward_end(x, &self.forward.label[&x]);
                let ql = query_level(boundary, v);
                let cell = (ql > 0)
                    .then(|| {
                        let level = &g.levels[ql - 1];
                        let c = level.cell_of(v);
                        Some((c, level.entry_index(c, x)? - level.entry_first[c as usize] as usize))
                    })
                    .flatten();
                if let Some((c, i)) = cell {
                    let level = &g.levels[ql - 1];
                    let first = level.exit_first[c as usize] as usize;
                    for (j, &y) in level.exits(c).iter().enumerate() {
                        let wt = w.get(g, ql - 1, c, i, j);
                        if wt == INF {
                            continue;
                        }
                        let nd = d + wt as i64;
                        if self.forward.relax(y, nd, Via::Cell(x, ql as u8), level.exit_head[first + j], level.exit_level[first + j])
                            && let Some(b) = self.backward.dist(y)
                        {
                            meet(&mut best, y, nd + b);
                        }
                    }
                } else {
                    for t in g.turns_from(x) {
                        let nd = d + cost.turn(x, t).saturating_add(cost.segment(t)) as i64;
                        if self.forward.relax(t, nd, Via::Turn(x), NONE, 0)
                            && let Some(b) = self.backward.dist(t)
                        {
                            meet(&mut best, t, nd + b);
                        }
                    }
                }
            } else {
                let Reverse((d, y)) = self.backward.heap.pop().unwrap();
                let (u, boundary) = backward_end(y, &self.backward.label[&y]);
                let ql = query_level(boundary, u);
                let cell = (ql > 0)
                    .then(|| {
                        let level = &g.levels[ql - 1];
                        let c = level.cell_of(u);
                        Some((c, level.exit_index(c, y)? - level.exit_first[c as usize] as usize))
                    })
                    .flatten();
                if let Some((c, j)) = cell {
                    let level = &g.levels[ql - 1];
                    let first = level.entry_first[c as usize] as usize;
                    for (i, &x) in level.entries(c).iter().enumerate() {
                        let wt = w.get(g, ql - 1, c, i, j);
                        if wt == INF {
                            continue;
                        }
                        let nd = d + wt as i64;
                        if self.backward.relax(x, nd, Via::Cell(y, ql as u8), level.entry_tail[first + i], level.entry_level[first + i])
                            && let Some(f) = self.forward.dist(x)
                        {
                            meet(&mut best, x, nd + f);
                        }
                    }
                } else {
                    let through = cost.segment(y);
                    for s in g.turns_to(y) {
                        let nd = d + cost.turn(s, y).saturating_add(through) as i64;
                        if self.backward.relax(s, nd, Via::Turn(y), NONE, 0)
                            && let Some(f) = self.forward.dist(s)
                        {
                            meet(&mut best, s, nd + f);
                        }
                    }
                }
            }
        }
        let (cost_total, m) = best?;
        // Hops back from the meeting segment to a source, then on to a
        // target; a cell hop with a vertex in the cell it crosses.
        let mut hops: Vec<(u32, u32, u8, u32)> = Vec::new();
        let mut x = m;
        loop {
            match self.forward.label[&x].via {
                Via::Start => break,
                Via::Turn(p) => {
                    hops.push((p, x, 0, NONE));
                    x = p;
                }
                Via::Cell(p, l) => {
                    hops.push((p, x, l, forward_end(p, &self.forward.label[&p]).0));
                    x = p;
                }
            }
        }
        let first = x;
        hops.reverse();
        let mut y = m;
        loop {
            match self.backward.label[&y].via {
                Via::Start => break,
                Via::Turn(n) => {
                    hops.push((y, n, 0, NONE));
                    y = n;
                }
                Via::Cell(n, l) => {
                    hops.push((y, n, l, backward_end(n, &self.backward.label[&n]).0));
                    y = n;
                }
            }
        }
        let mut segments = vec![first];
        for (a, b, l, inside) in hops {
            self.unpack(g, cost, w, a, b, l as usize, inside, &mut segments);
        }
        Some(Path { cost: cost_total, segments })
    }

    /// Append the segments from `a` (exclusive) to `b` (inclusive), crossing
    /// the cell at `level` (0 for a turn) that holds vertex `inside`.
    #[allow(clippy::too_many_arguments)]
    fn unpack(&mut self, g: &Routing, cost: &impl Cost, w: &Weights, a: u32, b: u32, level: usize, inside: u32, out: &mut Vec<u32>) {
        if level == 0 {
            out.push(b);
            return;
        }
        let l = &g.levels[level - 1];
        let c = l.cell_of(inside);
        let range = l.range(c);
        if level == 1 {
            self.search.base(g, cost, range, a, b);
        } else {
            let head = l.entry_head[l.entry_index(c, a).expect("a cell hop starts at one of its entries")];
            self.search.overlay(&g.levels[level - 2], &w.levels[level - 2][..], range, a, head, b);
        }
        // Each step with the vertex it starts from, inside the cell below it
        // crosses.
        let mut chain = vec![b];
        let mut x = b;
        while x != a {
            x = self.search.dist[&x].1;
            chain.push(x);
        }
        chain.reverse();
        let steps: Vec<(u32, u32, u32)> = chain.windows(2).map(|p| (p[0], p[1], self.search.dist[&p[0]].2)).collect();
        for (p, q, head) in steps {
            self.unpack(g, cost, w, p, q, level - 1, head, out);
        }
    }
}

/// The cheapest path by searching every turn, without the overlay: what
/// the overlay's answers are checked against. Like [`Query::run`], of at
/// least one turn.
pub fn dijkstra(g: &Routing, cost: &impl Cost, sources: &[(u32, i64)], targets: &[(u32, i64)]) -> Option<Path> {
    let mut side = Side::default();
    side.start(sources);
    let goal: Map<i64> = targets.iter().map(|&(t, d)| (t, d)).collect();
    let most_back = goal.values().map(|v| -v).max().unwrap_or(0);
    // Cost, target, and the segment it's turned into from.
    let mut best: Option<(i64, u32, u32)> = None;
    while let Some(Reverse((d, x))) = side.heap.pop() {
        if d > side.label[&x].dist {
            continue;
        }
        if best.is_some_and(|b| d >= b.0 + most_back) {
            break;
        }
        for t in g.turns_from(x) {
            let nd = d + cost.turn(x, t).saturating_add(cost.segment(t)) as i64;
            // A target is checked on each turn into it: one that's also a
            // source is labelled already, from the start.
            if let Some(&off) = goal.get(&t)
                && best.is_none_or(|b| nd + off < b.0)
            {
                best = Some((nd + off, t, x));
            }
            side.relax(t, nd, Via::Turn(x), NONE, 0);
        }
    }
    let (total, t, mut x) = best?;
    let mut segments = vec![t, x];
    while let Via::Turn(p) = side.label[&x].via {
        x = p;
        segments.push(x);
    }
    segments.reverse();
    Some(Path { cost: total, segments })
}

/// A start of a [`spread`]: a segment, the cost it starts with (forward,
/// at its end; backward, from its end on), and the base its budget is
/// counted from.
#[derive(Clone, Copy, Debug)]
pub struct Start {
    pub segment: u32,
    pub cost: i64,
    pub base: i64,
}

/// A place a [`spread`] looks for: a segment, and what to add to its label
/// for the place (forward, minus the part of the segment past it; backward,
/// the part after it).
#[derive(Clone, Copy, Debug)]
pub struct Goal {
    pub segment: u32,
    pub offset: i64,
    /// Goals of one group are one place (its road both ways, say): a
    /// search for the nearest counts it once.
    pub group: u32,
}

/// What a [`spread`] found.
#[derive(Clone, Debug, Default)]
pub struct Spread {
    /// Each goal's cost, if reached within the budget.
    pub costs: Vec<Option<i64>>,
    pub settled: usize,
}

/// A search over the network itself from many starts at once: forward,
/// what it costs to get from the nearest start to each goal; backward, from
/// each goal on to the nearest start. Nothing is followed further than
/// `budget` past the base of the start it came from, so a search from a
/// whole route stays within a band along it. With `nearest`, it stops once
/// that many groups of goals are found: the nearest, exactly.
///
/// Goals wait in the queue beside segments: reaching a goal's segment
/// queues the goal at what it would cost by that label, and since a goal
/// costs no less than the label of the segment it's on, less the part past
/// it, nothing found later can come in under a goal already taken off the
/// queue.
pub fn spread(g: &Routing, cost: &impl Cost, starts: &[Start], goals: &[Goal], backward: bool, budget: i64, nearest: Option<usize>) -> Spread {
    #[derive(Clone, Copy)]
    struct Label {
        dist: i64,
        base: i64,
    }
    let mut by_segment: Vec<(u32, u32)> = goals.iter().enumerate().map(|(i, g)| (g.segment, i as u32)).collect();
    by_segment.sort_unstable();
    let on = |s: u32| {
        let a = by_segment.partition_point(|p| p.0 < s);
        by_segment[a..].iter().take_while(move |p| p.0 == s).map(|p| p.1)
    };
    let mut label: Map<Label> = Map::default();
    // Queued: (cost, segment or goal, whether a goal).
    let mut heap: BinaryHeap<Reverse<(i64, u32, bool)>> = BinaryHeap::new();
    let relax = |label: &mut Map<Label>, heap: &mut BinaryHeap<Reverse<(i64, u32, bool)>>, s: u32, d: i64, base: i64| {
        if d - base > budget {
            return;
        }
        let e = label.entry(s).or_insert(Label { dist: i64::MAX, base });
        if d < e.dist {
            *e = Label { dist: d, base };
            heap.push(Reverse((d, s, false)));
            for i in on(s) {
                heap.push(Reverse((d + goals[i as usize].offset, i, true)));
            }
        }
    };
    for s in starts {
        relax(&mut label, &mut heap, s.segment, s.cost, s.base);
    }
    let mut out = Spread { costs: vec![None; goals.len()], settled: 0 };
    let mut left = goals.len();
    let mut groups: Map<()> = Map::default();
    while let Some(Reverse((d, x, goal))) = heap.pop() {
        if goal {
            let i = x as usize;
            if out.costs[i].is_some() {
                continue;
            }
            out.costs[i] = Some(d);
            left -= 1;
            groups.insert(goals[i].group, ());
            if left == 0 || nearest.is_some_and(|k| groups.len() >= k) {
                break;
            }
            continue;
        }
        let l = label[&x];
        if d > l.dist {
            continue;
        }
        out.settled += 1;
        if backward {
            let through = cost.segment(x);
            for s in g.turns_to(x) {
                relax(&mut label, &mut heap, s, d + cost.turn(s, x).saturating_add(through) as i64, l.base);
            }
        } else {
            for t in g.turns_from(x) {
                relax(&mut label, &mut heap, t, d + cost.turn(x, t).saturating_add(cost.segment(t)) as i64, l.base);
            }
        }
    }
    out
}

/// [`spread`] over the overlay: a cell holding no start or goal is crossed
/// a matrix at a time, at the highest level that holds none, as [`Query`]
/// crosses cells away from a route's ends. Weights are the metric's.
#[allow(clippy::too_many_arguments)]
pub fn spread_overlay(
    g: &Routing,
    cost: &impl Cost,
    w: &Weights,
    starts: &[Start],
    goals: &[Goal],
    backward: bool,
    budget: i64,
    nearest: Option<usize>,
) -> Spread {
    #[derive(Clone, Copy)]
    struct Label {
        dist: i64,
        base: i64,
        /// Reached across a cell: the vertex it goes on from, and its
        /// boundary level, so the network needn't be read for them.
        end: u32,
        level: u8,
    }
    let mut ends: Vec<u32> = starts
        .iter()
        .map(|s| s.segment)
        .chain(goals.iter().map(|g| g.segment))
        .flat_map(|s| {
            let (a, b) = g.ends(s);
            [a, b]
        })
        .collect();
    ends.sort_unstable();
    ends.dedup();
    let free = |level: &Level, v: u32| {
        let r = level.range(level.cell_of(v));
        let i = ends.partition_point(|&e| e < r.start);
        i == ends.len() || ends[i] >= r.end
    };
    let query_level = |boundary: u8, v: u32| -> usize {
        let top = (boundary as usize).min(g.levels.len());
        (1..=top).rev().find(|&l| free(&g.levels[l - 1], v)).unwrap_or(0)
    };
    let mut by_segment: Vec<(u32, u32)> = goals.iter().enumerate().map(|(i, g)| (g.segment, i as u32)).collect();
    by_segment.sort_unstable();
    let on = |s: u32| {
        let a = by_segment.partition_point(|p| p.0 < s);
        by_segment[a..].iter().take_while(move |p| p.0 == s).map(|p| p.1)
    };
    let mut label: Map<Label> = Map::default();
    let mut heap: BinaryHeap<Reverse<(i64, u32, bool)>> = BinaryHeap::new();
    let relax = |label: &mut Map<Label>, heap: &mut BinaryHeap<Reverse<(i64, u32, bool)>>, s: u32, d: i64, base: i64, end: u32, level: u8| {
        if d - base > budget {
            return;
        }
        let e = label.entry(s).or_insert(Label { dist: i64::MAX, base, end, level });
        if d < e.dist {
            *e = Label { dist: d, base, end, level };
            heap.push(Reverse((d, s, false)));
            for i in on(s) {
                heap.push(Reverse((d + goals[i as usize].offset, i, true)));
            }
        }
    };
    for s in starts {
        relax(&mut label, &mut heap, s.segment, s.cost, s.base, NONE, 0);
    }
    let mut out = Spread { costs: vec![None; goals.len()], settled: 0 };
    let mut left = goals.len();
    let mut groups: Map<()> = Map::default();
    while let Some(Reverse((d, x, goal))) = heap.pop() {
        if goal {
            let i = x as usize;
            if out.costs[i].is_some() {
                continue;
            }
            out.costs[i] = Some(d);
            left -= 1;
            groups.insert(goals[i].group, ());
            if left == 0 || nearest.is_some_and(|k| groups.len() >= k) {
                break;
            }
            continue;
        }
        let l = label[&x];
        if d > l.dist {
            continue;
        }
        out.settled += 1;
        if !backward {
            let (v, boundary) = if l.end != NONE { (l.end, l.level) } else { (g.ends(x).1, g.boundary_level[x as usize]) };
            let ql = query_level(boundary, v);
            let cell = (ql > 0)
                .then(|| {
                    let level = &g.levels[ql - 1];
                    let c = level.cell_of(v);
                    Some((c, level.entry_index(c, x)? - level.entry_first[c as usize] as usize))
                })
                .flatten();
            if let Some((c, i)) = cell {
                let level = &g.levels[ql - 1];
                let first = level.exit_first[c as usize] as usize;
                for (j, &y) in level.exits(c).iter().enumerate() {
                    let wt = w.get(g, ql - 1, c, i, j);
                    if wt != INF {
                        relax(&mut label, &mut heap, y, d + wt as i64, l.base, level.exit_head[first + j], level.exit_level[first + j]);
                    }
                }
            } else {
                for t in g.turns_from(x) {
                    relax(&mut label, &mut heap, t, d + cost.turn(x, t).saturating_add(cost.segment(t)) as i64, l.base, NONE, 0);
                }
            }
        } else {
            let (u, boundary) = if l.end != NONE { (l.end, l.level) } else { (g.ends(x).0, g.boundary_level[x as usize]) };
            let ql = query_level(boundary, u);
            let cell = (ql > 0)
                .then(|| {
                    let level = &g.levels[ql - 1];
                    let c = level.cell_of(u);
                    Some((c, level.exit_index(c, x)? - level.exit_first[c as usize] as usize))
                })
                .flatten();
            if let Some((c, j)) = cell {
                let level = &g.levels[ql - 1];
                let first = level.entry_first[c as usize] as usize;
                for (i, &e) in level.entries(c).iter().enumerate() {
                    let wt = w.get(g, ql - 1, c, i, j);
                    if wt != INF {
                        relax(&mut label, &mut heap, e, d + wt as i64, l.base, level.entry_tail[first + i], level.entry_level[first + i]);
                    }
                }
            } else {
                let through = cost.segment(x);
                for s in g.turns_to(x) {
                    relax(&mut label, &mut heap, s, d + cost.turn(s, x).saturating_add(through) as i64, l.base, NONE, 0);
                }
            }
        }
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    /// A grid of two-way streets, `n` by `n` vertices 100 m apart, with an
    /// overlay of cells of four by four.
    fn grid(n: u32) -> (Vec<Vertex>, Vec<Edge>, Vec<u32>, Vec<u32>, Vec<u32>, Vec<[u8; 2]>) {
        let mut vertices = Vec::new();
        for y in 0..n {
            for x in 0..n {
                vertices.push(Vertex { coord: [x as i32 * 10_000, y as i32 * 10_000], flags: 0, roads: 4, region: 0 });
            }
        }
        let mut edges = Vec::new();
        for y in 0..n {
            for x in 0..n {
                let v = y * n + x;
                for (to, ok) in [(v + 1, x + 1 < n), (v + n, y + 1 < n)] {
                    if ok {
                        edges.push(Edge { from: v, to, length: 100.0, speed: [36, 36], class: CLASS_RESIDENTIAL, ..Default::default() });
                    }
                }
            }
        }
        edges.sort_by_key(|e| (e.from, e.to));
        let nv = vertices.len();
        let mut edge_first = vec![0u32; nv + 1];
        for e in &edges {
            edge_first[e.from as usize + 1] += 1;
        }
        for i in 0..nv {
            edge_first[i + 1] += edge_first[i];
        }
        let mut pairs: Vec<(u32, u32)> = edges.iter().enumerate().map(|(i, e)| (e.to, i as u32)).collect();
        pairs.sort_unstable();
        let mut to_first = vec![0u32; nv + 1];
        for p in &pairs {
            to_first[p.0 as usize + 1] += 1;
        }
        for i in 0..nv {
            to_first[i + 1] += to_first[i];
        }
        let by_to = pairs.into_iter().map(|p| p.1).collect();
        let headings = (0..2 * edges.len()).map(|_| [0u8, 0u8]).collect();
        (vertices, edges, edge_first, to_first, by_to, headings)
    }

    /// The overlay's answers are the network's: every goal costs the same
    /// either way, forward and backward, with several starts.
    #[test]
    fn overlay_spreads_agree() {
        let n = 12u32;
        let (vertices, edges, edge_first, to_first, by_to, headings) = grid(n);
        // Cells: the grid's 3 by 3 blocks of 4 by 4 vertices, renumbered so
        // each is a range... here vertices are numbered by rows, so a
        // single level of row bands keeps cells as ranges.
        let cells: Vec<u32> = (0..=n / 4).map(|k| k * 4 * n).collect();
        let segments = 2 * edges.len();
        let cell_of = |v: u32| v / (4 * n);
        let ends = |s: usize| {
            let e = &edges[s / 2];
            if s % 2 == 1 { (e.to, e.from) } else { (e.from, e.to) }
        };
        let crossing: Vec<(u32, u32, u32)> =
            (0..segments).filter_map(|s| { let (a, b) = ends(s); (cell_of(a) != cell_of(b)).then_some((s as u32, cell_of(a), cell_of(b))) }).collect();
        let mut boundary_level = vec![0u8; segments];
        for c in &crossing {
            boundary_level[c.0 as usize] = 1;
        }
        let count = cells.len() - 1;
        let list = |key: &dyn Fn(&(u32, u32, u32)) -> u32| {
            let mut first = vec![0u32; count + 1];
            let mut items: Vec<(u32, u32)> = crossing.iter().map(|c| (key(c), c.0)).collect();
            items.sort_unstable();
            for i in &items {
                first[i.0 as usize + 1] += 1;
            }
            for i in 0..count {
                first[i + 1] += first[i];
            }
            (first, items.into_iter().map(|i| i.1).collect::<Vec<u32>>())
        };
        let (entry_first, entries) = list(&|c| c.2);
        let (exit_first, exits) = list(&|c| c.1);
        let mut matrix = vec![0u64; count + 1];
        for c in 0..count {
            matrix[c + 1] = matrix[c] + ((entry_first[c + 1] - entry_first[c]) * (exit_first[c + 1] - exit_first[c])) as u64;
        }
        let entry_head: Vec<u32> = entries.iter().map(|&s| ends(s as usize).1).collect();
        let entry_tail: Vec<u32> = entries.iter().map(|&s| ends(s as usize).0).collect();
        let entry_level: Vec<u8> = entries.iter().map(|&s| boundary_level[s as usize]).collect();
        let exit_head: Vec<u32> = exits.iter().map(|&s| ends(s as usize).1).collect();
        let exit_level: Vec<u8> = exits.iter().map(|&s| boundary_level[s as usize]).collect();
        let g = Routing {
            meta: Meta { version: VERSION, levels: 1, edges: edges.len() as u32, ..Default::default() },
            vertices: &vertices,
            edges: &edges,
            edge_first: &edge_first,
            by_to: &by_to,
            to_first: &to_first,
            points: &[],
            copies: &[],
            headings: &headings,
            forbid: &[],
            forbid_to: &[],
            extra: &[],
            extra_to: &[],
            boundary_level: &boundary_level,
            levels: vec![Level {
                cells: &cells,
                entry_first: &entry_first,
                entries: &entries,
                exit_first: &exit_first,
                exits: &exits,
                matrix: &matrix,
                entry_head: &entry_head,
                entry_tail: &entry_tail,
                entry_level: &entry_level,
                exit_head: &exit_head,
                exit_level: &exit_level,
            }],
            precomputed: Vec::new(),
            ways: &[],
            strings: &[],
            way_latin: &[],
            regions: &[],
            grid_cells: &[],
            grid_first: &[],
            grid_edges: &[],
            exits: &[],
            exit_strings: &[],
            exit_latin: &[],
            exit_stops: &[],
            corridors: &[],
            exit_vertex: &[],
            exits_by_vertex: &[],
        };
        let metric = crate::metric::Metric::new(&g, Default::default());
        let w = crate::overlay::customize(&g, &metric);
        let starts = [Start { segment: 0, cost: 50, base: 0 }, Start { segment: 2 * 40 + 1, cost: 70, base: 0 }];
        // Goals only in the far band of cells, so the middle one is crossed
        // by its matrix.
        let goals: Vec<Goal> = (0..segments as u32)
            .filter(|&s| cell_of(ends(s as usize).0) == 2 && cell_of(ends(s as usize).1) == 2)
            .step_by(3)
            .enumerate()
            .map(|(i, s)| Goal { segment: s, offset: -(i as i64 % 5), group: i as u32 })
            .collect();
        for backward in [false, true] {
            let a = spread(&g, &metric, &starts, &goals, backward, i64::MAX / 4, None);
            let b = spread_overlay(&g, &metric, &w, &starts, &goals, backward, i64::MAX / 4, None);
            assert_eq!(a.costs, b.costs, "backward {backward}");
            assert!(a.costs.iter().all(Option::is_some));
            // The nearest few are the same few, at the same costs.
            let k = 5;
            let a = spread(&g, &metric, &starts, &goals, backward, i64::MAX / 4, Some(k));
            let b = spread_overlay(&g, &metric, &w, &starts, &goals, backward, i64::MAX / 4, Some(k));
            let found = |s: &Spread| s.costs.iter().filter(|c| c.is_some()).count();
            assert_eq!(found(&a), k);
            assert_eq!(a.costs, b.costs);
            assert!(b.settled < a.settled, "{} vs {}", b.settled, a.settled);
        }
    }
}
