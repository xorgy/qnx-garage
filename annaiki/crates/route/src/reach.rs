//! Which roads the main network reaches, and which reach it.
//!
//! A driveway mapped one way out of a garage whose ramp isn't mapped, or a
//! stub of road cut off by a missing junction, is somewhere nothing can
//! drive to, or away from. Snapping a destination there finds no route, so
//! such roads are flagged: [`EDGE_UNREACHABLE`] where no drive from the main
//! network arrives, [`EDGE_TRAPPED`] where no drive from it gets back. The
//! main network is every strongly connected set of segments (through turns,
//! restrictions kept) at least [`MAIN_SEGMENTS`] large: a continent, an
//! island's roads, or one joined to them by ferry. A network with no such set
//! has nothing to be cut off from, so nothing in it is flagged.

use crate::file::*;

/// The fewest segments a strongly connected set has to be part of the main
/// network.
pub const MAIN_SEGMENTS: u32 = 1000;

/// Each edge's [`EDGE_UNREACHABLE`] and [`EDGE_TRAPPED`] flags.
pub fn cut_off(g: &Routing) -> Vec<u16> {
    let n = g.segments();
    let main = main_network(g);
    if !main.contains(&true) {
        return vec![0; g.edges.len()];
    }
    let arrive = sweep(g, &main, true);
    let leave = sweep(g, &main, false);
    let mut arrives = vec![false; g.edges.len()];
    let mut leaves = vec![false; g.edges.len()];
    for s in 0..n as u32 {
        let e = (g.original(s) / 2) as usize;
        arrives[e] |= arrive[s as usize];
        leaves[e] |= leave[s as usize];
    }
    (0..g.edges.len())
        .map(|e| if arrives[e] { 0 } else { EDGE_UNREACHABLE } | if leaves[e] { 0 } else { EDGE_TRAPPED })
        .collect()
}

/// Whether each segment is in the main network (Tarjan's algorithm, without
/// recursion).
fn main_network(g: &Routing) -> Vec<bool> {
    let n = g.segments();
    let mut t = Tarjan {
        g,
        index: vec![NONE; n],
        low: vec![0; n],
        on_stack: vec![false; n],
        stack: Vec::new(),
        frames: Vec::new(),
        next: Vec::new(),
        counter: 0,
        sizes: Vec::new(),
    };
    for root in 0..n as u32 {
        if t.index[root as usize] == NONE && g.drivable(root) {
            t.from(root);
        }
    }
    (0..n).map(|s| t.index[s] != NONE && t.sizes[t.low[s] as usize] >= MAIN_SEGMENTS).collect()
}

const NONE: u32 = u32::MAX;

struct Tarjan<'g, 'a> {
    g: &'g Routing<'a>,
    index: Vec<u32>,
    /// The least index reachable, while a segment's set is open; then the
    /// set's.
    low: Vec<u32>,
    on_stack: Vec<bool>,
    stack: Vec<u32>,
    /// The search's path: each segment, and where its successors not yet
    /// followed start in `next`.
    frames: Vec<(u32, usize)>,
    next: Vec<u32>,
    counter: u32,
    /// Each set's size.
    sizes: Vec<u32>,
}

impl Tarjan<'_, '_> {
    /// Number `s`, put it on the stack, and list where it turns onto.
    fn enter(&mut self, s: u32) {
        self.index[s as usize] = self.counter;
        self.low[s as usize] = self.counter;
        self.counter += 1;
        self.stack.push(s);
        self.on_stack[s as usize] = true;
        self.frames.push((s, self.next.len()));
        let g = self.g;
        self.next.extend(g.turns_from(s).filter(|&t| g.drivable(t)));
    }

    /// Every set found from `root`.
    fn from(&mut self, root: u32) {
        self.enter(root);
        while let Some(&(s, first)) = self.frames.last() {
            if self.next.len() > first {
                let t = self.next.pop().unwrap();
                if self.index[t as usize] == NONE {
                    self.enter(t);
                } else if self.on_stack[t as usize] {
                    self.low[s as usize] = self.low[s as usize].min(self.index[t as usize]);
                }
                continue;
            }
            self.frames.pop();
            if let Some(&(parent, _)) = self.frames.last() {
                self.low[parent as usize] = self.low[parent as usize].min(self.low[s as usize]);
            }
            if self.low[s as usize] == self.index[s as usize] {
                let at = self.stack.iter().rposition(|&x| x == s).unwrap();
                let id = self.sizes.len() as u32;
                self.sizes.push((self.stack.len() - at) as u32);
                for &x in &self.stack[at..] {
                    self.on_stack[x as usize] = false;
                    self.low[x as usize] = id;
                }
                self.stack.truncate(at);
            }
        }
    }
}

/// The segments a drive from the main network arrives at (`forward`), or
/// that a drive from gets back to it.
fn sweep(g: &Routing, main: &[bool], forward: bool) -> Vec<bool> {
    let mut seen = main.to_vec();
    let mut todo: Vec<u32> = (0..seen.len() as u32).filter(|&s| seen[s as usize]).collect();
    while let Some(s) = todo.pop() {
        let mut visit = |t: u32| {
            if g.drivable(t) && !seen[t as usize] {
                seen[t as usize] = true;
                todo.push(t);
            }
        };
        if forward {
            g.turns_from(s).for_each(&mut visit);
        } else {
            g.turns_to(s).for_each(&mut visit);
        }
    }
    seen
}
