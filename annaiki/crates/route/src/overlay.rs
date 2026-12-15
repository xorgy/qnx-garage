//! Customization: a metric's weights for every cell's matrix.
//!
//! A bottom-level cell's matrix comes from searches over the road segments
//! inside it, one from each entry; a higher cell's from searches over its
//! subcells' matrices. Every cell at a level is independent of the others,
//! so a level's cells are computed in parallel.

use crate::file::*;
use crate::metric::Cost;
use rayon::prelude::*;
use std::cmp::Reverse;
use std::collections::BinaryHeap;

pub const INF: u32 = u32::MAX;

/// Hash maps keyed by node, with a cheap hash.
pub type Map<V> = std::collections::HashMap<u32, V, std::hash::BuildHasherDefault<Fx>>;

#[derive(Default, Clone, Copy)]
pub struct Fx(u64);

impl std::hash::Hasher for Fx {
    fn finish(&self) -> u64 {
        self.0
    }
    fn write(&mut self, bytes: &[u8]) {
        for &b in bytes {
            self.write_u64(b as u64);
        }
    }
    fn write_u32(&mut self, i: u32) {
        self.write_u64(i as u64);
    }
    fn write_u64(&mut self, i: u64) {
        self.0 = (self.0.rotate_left(5) ^ i).wrapping_mul(0x51_7c_c1_b7_27_22_0a_95);
    }
}

/// A metric's weights, by level: each cell's matrix in turn. Precomputed
/// ones are read in place from the file.
pub struct Weights<'a> {
    pub levels: Vec<std::borrow::Cow<'a, [u32]>>,
}

impl<'a> Weights<'a> {
    /// Weights a file holds, precomputed.
    pub fn precomputed(g: &Routing<'a>, metric: usize) -> Option<Self> {
        let levels: Vec<std::borrow::Cow<'a, [u32]>> = g.precomputed.get(metric)?.iter().map(|&w| w.into()).collect();
        (levels.len() == g.levels.len()).then_some(Weights { levels })
    }

    /// The weight from entry `i` to exit `j` of a cell at `level` (from 0).
    pub fn get(&self, g: &Routing, level: usize, cell: u32, i: usize, j: usize) -> u32 {
        let l = &g.levels[level];
        let exits = l.exit_first[cell as usize + 1] - l.exit_first[cell as usize];
        self.levels[level][l.matrix[cell as usize] as usize + i * exits as usize + j]
    }
}

pub fn customize(g: &Routing, cost: &impl Cost) -> Weights<'static> {
    let mut done: Vec<Vec<u32>> = Vec::with_capacity(g.levels.len());
    for (l, level) in g.levels.iter().enumerate() {
        let mut w = vec![INF; level.weights()];
        // Each cell's own part of the level's weights.
        let mut parts: Vec<&mut [u32]> = Vec::with_capacity(level.count());
        let mut rest: &mut [u32] = &mut w;
        for c in 0..level.count() {
            let len = (level.matrix[c + 1] - level.matrix[c]) as usize;
            let (part, tail) = rest.split_at_mut(len);
            parts.push(part);
            rest = tail;
        }
        let lower = done.last().map(|v| v.as_slice());
        parts.into_par_iter().enumerate().with_min_len(4).for_each_init(Search::default, |search, (c, out)| {
            if l == 0 {
                search.base_cell(g, cost, level, c as u32, out);
            } else {
                search.overlay_cell(&g.levels[l - 1], lower.unwrap(), level, c as u32, out);
            }
        });
        done.push(w);
    }
    Weights { levels: done.into_iter().map(Into::into).collect() }
}

/// A search confined to one cell, reusable.
#[derive(Default)]
pub struct Search {
    /// Each node's distance, predecessor, and (searching matrices) the
    /// vertex it reaches.
    pub dist: Map<(u32, u32, u32)>,
    heap: BinaryHeap<Reverse<(u32, u32)>>,
}

impl Search {
    fn relax(&mut self, node: u32, d: u32, pred: u32, head: u32) {
        let e = self.dist.entry(node).or_insert((INF, NONE, NONE));
        if d < e.0 {
            *e = (d, pred, head);
            self.heap.push(Reverse((d, node)));
        }
    }

    fn begin(&mut self, entry: u32, head: u32) {
        self.dist.clear();
        self.heap.clear();
        self.dist.insert(entry, (0, NONE, head));
        self.heap.push(Reverse((0, entry)));
    }

    /// From the end of `entry`, over the segments of a bottom-level cell,
    /// until `target` is settled (or everything is, for `NONE`). Exits are
    /// reached but not gone on from. Each node's distance and predecessor
    /// are left in `dist`.
    pub fn base(&mut self, g: &Routing, cost: &impl Cost, range: std::ops::Range<u32>, entry: u32, target: u32) {
        self.begin(entry, NONE);
        while let Some(Reverse((d, y))) = self.heap.pop() {
            if d > self.dist[&y].0 {
                continue;
            }
            if y == target {
                return;
            }
            let (_, h) = g.ends(y);
            if y != entry && !range.contains(&h) {
                continue;
            }
            for z in g.turns_from(y) {
                let w = cost.turn(y, z).saturating_add(cost.segment(z));
                self.relax(z, d.saturating_add(w), y, NONE);
            }
        }
    }

    /// From `entry` (reaching `head`), over the matrices of the cells below
    /// inside a cell (`range`), until `target` is settled (or everything
    /// is). Only the overlay is read: where each segment leads comes with
    /// it, from the exit lists.
    pub fn overlay(&mut self, lower: &Level, weights: &[u32], range: std::ops::Range<u32>, entry: u32, head: u32, target: u32) {
        self.begin(entry, head);
        while let Some(Reverse((d, z))) = self.heap.pop() {
            let (dz, _, h) = self.dist[&z];
            if d > dz {
                continue;
            }
            if z == target {
                return;
            }
            if z != entry && !range.contains(&h) {
                continue;
            }
            let sub = lower.cell_of(h);
            let Some(i) = lower.entry_index(sub, z) else { continue };
            let first = lower.exit_first[sub as usize] as usize;
            let exits = lower.exits(sub);
            let row = lower.matrix[sub as usize] as usize + (i - lower.entry_first[sub as usize] as usize) * exits.len();
            for (j, &w) in exits.iter().enumerate() {
                let wt = weights[row + j];
                if wt != INF {
                    self.relax(w, d.saturating_add(wt), z, lower.exit_head[first + j]);
                }
            }
        }
    }

    fn base_cell(&mut self, g: &Routing, cost: &impl Cost, level: &Level, c: u32, out: &mut [u32]) {
        let range = level.range(c);
        let exits = level.exits(c);
        for (i, &x) in level.entries(c).iter().enumerate() {
            self.base(g, cost, range.clone(), x, NONE);
            for (j, y) in exits.iter().enumerate() {
                out[i * exits.len() + j] = self.dist.get(y).map_or(INF, |d| d.0);
            }
        }
    }

    fn overlay_cell(&mut self, lower: &Level, weights: &[u32], level: &Level, c: u32, out: &mut [u32]) {
        let range = level.range(c);
        let exits = level.exits(c);
        let first = level.entry_first[c as usize] as usize;
        for (i, &x) in level.entries(c).iter().enumerate() {
            self.overlay(lower, weights, range.clone(), x, level.entry_head[first + i], NONE);
            for (j, y) in exits.iter().enumerate() {
                out[i * exits.len() + j] = self.dist.get(y).map_or(INF, |d| d.0);
            }
        }
    }
}
