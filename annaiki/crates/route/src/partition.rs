//! A nested partition of the road network into cells, by recursive
//! bisection with inertial flow cuts (Schild and Sommer).
//!
//! Each bisection projects the junctions onto a line in a few directions,
//! takes the first and last quarter along it as source and sink, and finds
//! a minimum cut between them by max flow, each road costing its number of
//! directions to cut. The direction with the smallest cut wins. Recursing
//! until parts are small gives a binary tree; listing its leaves' vertices
//! left to right numbers the vertices so that every node of the tree, and so
//! every cell at every level, is a contiguous range.
//!
//! A large part is cut where it's thin on a coarser graph first: its
//! vertices drawn together into small clusters, that graph bisected the same
//! way, and the cut refined by one flow through the clusters near it. A
//! bottleneck (a few ferries, a border's crossings, a river's bridges) shows
//! as plainly there, at a fraction of the cost of flows across millions of
//! junctions. Clusters don't cross seams, the edges the network naturally
//! comes apart at (ferries, roads across a border), so a cut can follow one.

use rayon::prelude::*;
use std::sync::atomic::{AtomicUsize, Ordering};

/// A bisection tree over the vertices, renumbered.
pub struct Partition {
    /// The vertices, by new number: `order[new] = old`.
    pub order: Vec<u32>,
    /// The tree's nodes, as ranges of new numbers, root first.
    pub nodes: Vec<Node>,
}

#[derive(Clone, Copy, Debug)]
pub struct Node {
    pub start: u32,
    pub end: u32,
    /// Children's indices in `nodes`, or 0 for a leaf.
    pub children: [u32; 2],
}

impl Partition {
    /// The cells at a level: the largest tree nodes of at most `size`
    /// vertices, as their starts, ascending, then the total.
    pub fn cells(&self, size: usize) -> Vec<u32> {
        let mut starts = Vec::new();
        let mut stack = vec![0usize];
        while let Some(i) = stack.pop() {
            let n = self.nodes[i];
            if (n.end - n.start) as usize <= size || n.children == [0, 0] {
                starts.push(n.start);
            } else {
                stack.push(n.children[1] as usize);
                stack.push(n.children[0] as usize);
            }
        }
        starts.push(self.order.len() as u32);
        starts
    }
}

/// Bisect an undirected graph until parts have at most `leaf` vertices.
/// `coords` are the vertices' positions in any planar projection; `edges`
/// may repeat and loop, and each costs its `capacity` to cut; `seam` marks
/// those the network naturally comes apart at.
///
/// Only the network's core is bisected: trees hanging off it (dead ends,
/// driveways, cul-de-sacs) are peeled away, and chains of vertices with
/// two roads each are drawn together into one edge, cut at its narrowest.
/// Each core vertex weighs what it stands for, and the vertices taken away
/// are numbered right after the core vertex they hang from, so they share
/// its cells. That's about half the vertices on a road network, and the
/// flows that cut it, on paths half as long, take a fraction of the time.
pub fn bisect(coords: &[[f32; 2]], edges: &[(u32, u32)], capacity: &[u8], seam: &[bool], leaf: usize) -> Partition {
    let core = reduce(coords.len(), edges, capacity, seam);
    let core_coords: Vec<[f32; 2]> = core.verts.iter().map(|&v| coords[v as usize]).collect();
    let g = Graph {
        coords: &core_coords,
        edges: &core.edges,
        capacity: &core.capacity,
        seam: &core.seam,
        weight: &core.weight,
        leaf: leaf.max(1),
    };
    let all = Sub::new((0..core.verts.len() as u32).collect(), &core.edges, (0..core.edges.len() as u32).collect());
    let tree = solve(&g, all);
    let mut p = Partition { order: Vec::with_capacity(core.verts.len()), nodes: Vec::new() };
    flatten(tree, &mut p);
    // Back to every vertex: each core vertex's own after it, and the tree's
    // ranges stretched to match.
    let mut at = vec![0u32; core.verts.len() + 1];
    let mut order = Vec::with_capacity(coords.len());
    for (i, &c) in p.order.iter().enumerate() {
        at[i] = order.len() as u32;
        order.push(core.verts[c as usize]);
        order.extend_from_slice(core.hanging(c));
    }
    at[core.verts.len()] = order.len() as u32;
    for n in &mut p.nodes {
        n.start = at[n.start as usize];
        n.end = at[n.end as usize];
    }
    p.order = order;
    p
}

/// A network's core: its vertices (by original id), the edges between them
/// (chains drawn together, a seam if any of theirs is), and what hangs from
/// each.
struct Core {
    verts: Vec<u32>,
    edges: Vec<(u32, u32)>,
    capacity: Vec<u8>,
    seam: Vec<bool>,
    weight: Vec<u32>,
    /// Vertices hanging from each core vertex, by `hang_first`.
    hang_first: Vec<u32>,
    hang: Vec<u32>,
}

impl Core {
    fn hanging(&self, c: u32) -> &[u32] {
        &self.hang[self.hang_first[c as usize] as usize..self.hang_first[c as usize + 1] as usize]
    }
}

fn reduce(n: usize, edges: &[(u32, u32)], capacity: &[u8], seam: &[bool]) -> Core {
    // Adjacency without loops: (neighbour, edge) by vertex.
    let mut first = vec![0u32; n + 1];
    for &(a, b) in edges {
        if a != b {
            first[a as usize + 1] += 1;
            first[b as usize + 1] += 1;
        }
    }
    for i in 0..n {
        first[i + 1] += first[i];
    }
    let mut adj = vec![(0u32, 0u32); first[n] as usize];
    let mut fill = first.clone();
    for (e, &(a, b)) in edges.iter().enumerate() {
        if a != b {
            adj[fill[a as usize] as usize] = (b, e as u32);
            fill[a as usize] += 1;
            adj[fill[b as usize] as usize] = (a, e as u32);
            fill[b as usize] += 1;
        }
    }
    drop(fill);
    let arcs = |v: u32| &adj[first[v as usize] as usize..first[v as usize + 1] as usize];
    let mut alive = vec![true; edges.len()];
    let mut degree: Vec<u32> = (0..n).map(|v| first[v + 1] - first[v]).collect();
    const NONE: u32 = u32::MAX;
    // What each removed vertex hangs from.
    let mut parent = vec![NONE; n];
    // Peel leaves until none are left.
    let mut queue: Vec<u32> = (0..n as u32).filter(|&v| degree[v as usize] == 1).collect();
    while let Some(v) = queue.pop() {
        if degree[v as usize] != 1 {
            continue;
        }
        let &(w, e) = arcs(v).iter().find(|a| alive[a.1 as usize]).unwrap();
        alive[e as usize] = false;
        parent[v as usize] = w;
        degree[v as usize] = 0;
        degree[w as usize] -= 1;
        if degree[w as usize] == 1 {
            queue.push(w);
        }
    }
    // Chains: from each vertex that isn't on one, along each road through
    // vertices with two, to the next that isn't.
    let chain: Vec<bool> = (0..n).map(|v| parent[v] == NONE && degree[v] == 2).collect();
    let mut contracted: Vec<(u32, u32, u8, bool)> = Vec::new();
    for u in 0..n as u32 {
        if parent[u as usize] != NONE || chain[u as usize] {
            continue;
        }
        for &(x, e) in arcs(u) {
            if !alive[e as usize] {
                continue;
            }
            if !chain[x as usize] {
                // Each direct edge once, from its lower end.
                if u < x {
                    contracted.push((u, x, capacity[e as usize], seam[e as usize]));
                }
                continue;
            }
            if parent[x as usize] != NONE {
                // Walked already, from its other end.
                continue;
            }
            let (mut prev_edge, mut cur, mut cap, mut on_seam) = (e, x, capacity[e as usize], seam[e as usize]);
            loop {
                parent[cur as usize] = u;
                let &(next, ne) = arcs(cur).iter().find(|a| alive[a.1 as usize] && a.1 != prev_edge).unwrap();
                cap = cap.min(capacity[ne as usize]);
                on_seam |= seam[ne as usize];
                if !chain[next as usize] {
                    if next != u {
                        contracted.push((u, next, cap, on_seam));
                    }
                    break;
                }
                prev_edge = ne;
                cur = next;
            }
        }
    }
    // Rings of two-road vertices alone: one vertex stands for the rest.
    for v in 0..n as u32 {
        if !chain[v as usize] || parent[v as usize] != NONE {
            continue;
        }
        let mut cur = v;
        let mut prev_edge = u32::MAX;
        while let Some(&(next, ne)) = arcs(cur).iter().find(|a| alive[a.1 as usize] && a.1 != prev_edge) {
            if next == v || parent[next as usize] != NONE {
                break;
            }
            parent[next as usize] = v;
            prev_edge = ne;
            cur = next;
        }
    }
    // Core vertices, renumbered; everything else by the core vertex it
    // comes down to.
    let mut index = vec![NONE; n];
    let mut verts = Vec::new();
    for v in 0..n {
        if parent[v] == NONE {
            index[v] = verts.len() as u32;
            verts.push(v as u32);
        }
    }
    let mut root = vec![NONE; n];
    let mut path = Vec::new();
    for v in 0..n as u32 {
        let mut x = v;
        while parent[x as usize] != NONE && root[x as usize] == NONE {
            path.push(x);
            x = parent[x as usize];
        }
        let r = if parent[x as usize] == NONE { x } else { root[x as usize] };
        for p in path.drain(..) {
            root[p as usize] = r;
        }
    }
    let nc = verts.len();
    let mut hang_first = vec![0u32; nc + 1];
    for v in 0..n {
        if parent[v] != NONE {
            hang_first[index[root[v] as usize] as usize + 1] += 1;
        }
    }
    for i in 0..nc {
        hang_first[i + 1] += hang_first[i];
    }
    let mut hang = vec![0u32; hang_first[nc] as usize];
    let mut at = hang_first.clone();
    for v in 0..n {
        if parent[v] != NONE {
            let c = index[root[v] as usize] as usize;
            hang[at[c] as usize] = v as u32;
            at[c] += 1;
        }
    }
    let weight: Vec<u32> = (0..nc).map(|c| 1 + hang_first[c + 1] - hang_first[c]).collect();
    let edges = contracted.iter().map(|&(a, b, _, _)| (index[a as usize], index[b as usize])).collect();
    let capacity = contracted.iter().map(|c| c.2).collect();
    let seam = contracted.iter().map(|c| c.3).collect();
    Core { verts, edges, capacity, seam, weight, hang_first, hang }
}

/// A subtree, before numbering.
enum Tree {
    Leaf(Vec<u32>),
    Split(Box<Tree>, Box<Tree>),
}

fn flatten(tree: Tree, p: &mut Partition) -> u32 {
    let at = p.nodes.len();
    let start = p.order.len() as u32;
    p.nodes.push(Node { start, end: start, children: [0, 0] });
    match tree {
        Tree::Leaf(verts) => p.order.extend(verts),
        Tree::Split(a, b) => {
            let a = flatten(*a, p);
            let b = flatten(*b, p);
            p.nodes[at].children = [a, b];
        }
    }
    p.nodes[at].end = p.order.len() as u32;
    at as u32
}

/// The whole graph.
struct Graph<'a> {
    coords: &'a [[f32; 2]],
    edges: &'a [(u32, u32)],
    capacity: &'a [u8],
    seam: &'a [bool],
    /// What each vertex stands for.
    weight: &'a [u32],
    leaf: usize,
}

/// A subgraph: its vertices (global ids) and the edges among them (global
/// ids), with adjacency by local vertex.
struct Sub {
    verts: Vec<u32>,
    edges: Vec<u32>,
    first: Vec<u32>,
    /// Neighbour (local), and the edge's local index (into `edges`) with
    /// its direction from here: +1 from its first end, -1 from its second.
    adj: Vec<(u32, u32, i8)>,
}

impl Sub {
    fn new(verts: Vec<u32>, all: &[(u32, u32)], edges: Vec<u32>) -> Self {
        // Global → local, by sorted lookup: verts come ascending.
        debug_assert!(verts.windows(2).all(|w| w[0] < w[1]));
        let local = |g: u32| verts.binary_search(&g).expect("edge inside the subgraph") as u32;
        let n = verts.len();
        let mut deg = vec![0u32; n + 1];
        let ends: Vec<(u32, u32)> = edges.iter().map(|&e| (local(all[e as usize].0), local(all[e as usize].1))).collect();
        for &(a, b) in &ends {
            if a != b {
                deg[a as usize + 1] += 1;
                deg[b as usize + 1] += 1;
            }
        }
        for i in 0..n {
            deg[i + 1] += deg[i];
        }
        let first = deg.clone();
        let mut adj = vec![(0, 0, 0i8); first[n] as usize];
        let mut at = deg;
        for (i, &(a, b)) in ends.iter().enumerate() {
            if a != b {
                adj[at[a as usize] as usize] = (b, i as u32, 1);
                at[a as usize] += 1;
                adj[at[b as usize] as usize] = (a, i as u32, -1);
                at[b as usize] += 1;
            }
        }
        Sub { verts, edges, first, adj }
    }

    fn n(&self) -> usize {
        self.verts.len()
    }

    fn arcs(&self, v: u32) -> &[(u32, u32, i8)] {
        &self.adj[self.first[v as usize] as usize..self.first[v as usize + 1] as usize]
    }

    /// Split by a vertex labelling: each part's subgraph, and the edges
    /// between parts.
    fn split(&self, all: &[(u32, u32)], part: &[u32], parts: usize) -> (Vec<Sub>, Vec<u32>) {
        let mut verts: Vec<Vec<u32>> = vec![Vec::new(); parts];
        for (v, &p) in part.iter().enumerate() {
            verts[p as usize].push(self.verts[v]);
        }
        let mut edges: Vec<Vec<u32>> = vec![Vec::new(); parts];
        let mut cut = Vec::new();
        let local = |g: u32| self.verts.binary_search(&g).unwrap();
        for &e in &self.edges {
            let (a, b) = all[e as usize];
            let (pa, pb) = (part[local(a)], part[local(b)]);
            if pa == pb {
                edges[pa as usize].push(e);
            } else {
                cut.push(e);
            }
        }
        let subs = verts.into_iter().zip(edges).map(|(v, e)| Sub::new(v, all, e)).collect();
        (subs, cut)
    }
}

fn solve(g: &Graph, sub: Sub) -> Tree {
    let total: usize = sub.verts.iter().map(|&v| g.weight[v as usize] as usize).sum();
    if total <= g.leaf || sub.n() <= 1 {
        return Tree::Leaf(sub.verts);
    }
    let all = g.edges;
    let (comp, count) = components(&sub);
    let side = if count > 1 {
        // Apart already: components into two groups of about equal size,
        // largest first, each to the smaller group.
        let mut sizes = vec![0usize; count];
        for (v, &c) in comp.iter().enumerate() {
            sizes[c as usize] += g.weight[sub.verts[v] as usize] as usize;
        }
        let mut by: Vec<usize> = (0..count).collect();
        by.sort_unstable_by_key(|&c| std::cmp::Reverse(sizes[c]));
        let mut group = vec![0u32; count];
        let mut total = [0usize; 2];
        for c in by {
            let g = if total[0] <= total[1] { 0 } else { 1 };
            group[c] = g as u32;
            total[g] += sizes[c];
        }
        comp.iter().map(|&c| group[c as usize]).collect()
    } else {
        best_cut(g, &sub)
    };
    let (mut subs, _cut) = sub.split(all, &side, 2);
    drop(sub);
    let b = subs.pop().unwrap();
    let a = subs.pop().unwrap();
    if a.n() == 0 || b.n() == 0 {
        // Nothing to cut (every vertex at one point, say): stop here.
        let mut verts = a.verts;
        verts.extend(b.verts);
        verts.sort_unstable();
        return Tree::Leaf(verts);
    }
    let (ta, tb) = rayon::join(|| solve(g, a), || solve(g, b));
    Tree::Split(Box::new(ta), Box::new(tb))
}

/// Connected components: a label per vertex, and how many.
fn components(sub: &Sub) -> (Vec<u32>, usize) {
    let mut comp = vec![u32::MAX; sub.n()];
    let mut count = 0;
    let mut queue = Vec::new();
    for s in 0..sub.n() as u32 {
        if comp[s as usize] != u32::MAX {
            continue;
        }
        comp[s as usize] = count;
        queue.clear();
        queue.push(s);
        while let Some(x) = queue.pop() {
            for &(y, _, _) in sub.arcs(x) {
                if comp[y as usize] == u32::MAX {
                    comp[y as usize] = count;
                    queue.push(y);
                }
            }
        }
        count += 1;
    }
    (comp, count as usize)
}

/// A bisection: what crossing it costs, how uneven it is, and each vertex's
/// side (0 or 1).
struct Cut {
    size: usize,
    imbalance: usize,
    side: Vec<u32>,
}

fn cut_size(g: &Graph, sub: &Sub, side: &[u32]) -> usize {
    (0..sub.n() as u32)
        .filter(|&v| side[v as usize] == 0)
        .map(|v| sub.arcs(v).iter().filter(|a| side[a.0 as usize] == 1).map(|a| g.capacity[sub.edges[a.1 as usize] as usize] as usize).sum::<usize>())
        .sum()
}

/// Subgraphs larger than this are cut on a coarser graph first.
const COARSEN: usize = 1 << 20;

/// Vertices a cluster of the coarser graph draws together, at most.
const CLUSTER: usize = 16;

/// Clusters out from a coarse cut that its refinement may move through.
const STEPS: usize = 6;

/// Refinements of a coarse cut, at most.
const ROUNDS: usize = 3;

/// The smallest of the directions' cuts, as a side (0 or 1) per vertex. A
/// direction is given up once its flow exceeds a cut another found.
fn best_cut(g: &Graph, sub: &Sub) -> Vec<u32> {
    const DIRECTIONS: [f32; 8] = [0.0, 22.5, 45.0, 67.5, 90.0, 112.5, 135.0, 157.5];
    let n = sub.n();
    if n > COARSEN {
        return coarse_cut(g, sub);
    }
    let best = AtomicUsize::new(usize::MAX);
    let cuts: Vec<Cut> = DIRECTIONS
        .par_iter()
        .filter_map(|deg| {
            let (s, c) = deg.to_radians().sin_cos();
            let mut by: Vec<(f32, u32)> = (0..n as u32)
                .map(|v| {
                    let p = g.coords[sub.verts[v as usize] as usize];
                    (p[0] * c + p[1] * s, v)
                })
                .collect();
            by.sort_unstable_by(|a, b| a.0.total_cmp(&b.0).then(a.1.cmp(&b.1)));
            // A quarter of the weight at each end, a vertex at least.
            let weight = |v: u32| g.weight[sub.verts[v as usize] as usize] as usize;
            let total: usize = (0..n as u32).map(weight).sum();
            let mut role = vec![0u8; n];
            let (mut i, mut w) = (0, 0);
            while i < n - 1 && (i == 0 || w < total / 4) {
                role[by[i].1 as usize] = SOURCE;
                w += weight(by[i].1);
                i += 1;
            }
            let (mut j, mut w) = (n, 0);
            while j > i && (j == n || w < total / 4) {
                j -= 1;
                role[by[j].1 as usize] = SINK;
                w += weight(by[j].1);
            }
            let side = min_cut(g, sub, &role, &best)?;
            let size: usize = (0..n as u32).filter(|&v| side[v as usize] == 0).map(weight).sum();
            let cut = cut_size(g, sub, &side);
            best.fetch_min(cut, Ordering::Relaxed);
            Some(Cut { size: cut, imbalance: size.abs_diff(total - size), side })
        })
        .collect();
    // Imbalance as a tie-break.
    cuts.into_iter().min_by_key(|c| (c.size, c.imbalance)).unwrap().side
}

/// A large subgraph's cut, found where it's thin on a coarser graph: its
/// vertices drawn together into small connected clusters (never across a
/// seam), that graph bisected, and the cut it gives refined by a flow
/// through the clusters near it, everything beyond held to its side.
fn coarse_cut(g: &Graph, sub: &Sub) -> Vec<u32> {
    let n = sub.n();
    let seam = |e: u32| g.seam[sub.edges[e as usize] as usize];
    // Clusters, grown breadth first from each vertex not yet in one.
    let mut cluster = vec![u32::MAX; n];
    let mut count = 0u32;
    let mut queue = Vec::new();
    for s in 0..n as u32 {
        if cluster[s as usize] != u32::MAX {
            continue;
        }
        cluster[s as usize] = count;
        queue.clear();
        queue.push(s);
        let mut head = 0;
        while head < queue.len() && queue.len() < CLUSTER {
            let x = queue[head];
            head += 1;
            for &(y, e, _) in sub.arcs(x) {
                if cluster[y as usize] == u32::MAX && !seam(e) && queue.len() < CLUSTER {
                    cluster[y as usize] = count;
                    queue.push(y);
                }
            }
        }
        count += 1;
    }
    let clusters = count as usize;
    let mut weight = vec![0u32; clusters];
    let mut middle = vec![[0f64; 2]; clusters];
    for (&v, &c) in sub.verts.iter().zip(&cluster) {
        let (w, c) = (g.weight[v as usize], c as usize);
        weight[c] += w;
        let p = g.coords[v as usize];
        middle[c][0] += p[0] as f64 * w as f64;
        middle[c][1] += p[1] as f64 * w as f64;
    }
    let coords: Vec<[f32; 2]> = middle.iter().zip(&weight).map(|(m, &w)| [(m[0] / w as f64) as f32, (m[1] / w as f64) as f32]).collect();
    drop(middle);
    // Edges between clusters, each once, from its first end.
    let (mut edges, mut capacity, mut seams) = (Vec::new(), Vec::new(), Vec::new());
    for v in 0..n as u32 {
        for &(y, e, dir) in sub.arcs(v) {
            let (a, b) = (cluster[v as usize], cluster[y as usize]);
            if dir == 1 && a != b {
                edges.push((a, b));
                capacity.push(g.capacity[sub.edges[e as usize] as usize]);
                seams.push(seam(e));
            }
        }
    }
    let cg = Graph { coords: &coords, edges: &edges, capacity: &capacity, seam: &seams, weight: &weight, leaf: g.leaf };
    let csub = Sub::new((0..count).collect(), &edges, (0..edges.len() as u32).collect());
    let coarse = best_cut(&cg, &csub);
    // Refined by a flow through a band of clusters within a few steps of
    // the cut, each side's vertices beyond it a source or a sink; again
    // about the cut that gives, while it's smaller. A cut leaving less than
    // a quarter a side (which the directions never do) is tried again in a
    // narrower band.
    let weigh = |side: &[u32]| -> usize { (0..n).filter(|&v| side[v] == 0).map(|v| g.weight[sub.verts[v] as usize] as usize).sum() };
    let total = weigh(&vec![0; n]);
    let cut = |side: Vec<u32>| {
        let size = weigh(&side);
        Cut { size: cut_size(g, sub, &side), imbalance: size.abs_diff(total - size), side }
    };
    let mut best = cut(cluster.iter().map(|&c| coarse[c as usize]).collect());
    let mut steps = STEPS;
    for _ in 0..ROUNDS {
        let Some(refined) = refine(g, sub, &csub, &cluster, &best.side, steps).map(cut) else { break };
        if refined.imbalance > total / 2 && steps > 1 {
            steps /= 2;
            continue;
        }
        if refined.imbalance > total / 2 || refined.size >= best.size {
            break;
        }
        best = refined;
    }
    best.side
}

/// A cut's minimum within a band of clusters (`csub`'s) out to `steps`
/// from it, the vertices beyond on each side held there; None if the band
/// takes in all of either side.
fn refine(g: &Graph, sub: &Sub, csub: &Sub, cluster: &[u32], side: &[u32], steps: usize) -> Option<Vec<u32>> {
    let n = sub.n();
    // Clusters the cut runs through, then their neighbors'.
    let mut near = vec![false; csub.n()];
    let mut front: Vec<u32> = Vec::new();
    for v in 0..n as u32 {
        for &(y, _, _) in sub.arcs(v) {
            if side[v as usize] != side[y as usize] {
                for c in [cluster[v as usize], cluster[y as usize]] {
                    if !near[c as usize] {
                        near[c as usize] = true;
                        front.push(c);
                    }
                }
            }
        }
    }
    for _ in 1..steps {
        let mut next = Vec::new();
        for &c in &front {
            for &(d, _, _) in csub.arcs(c) {
                if !near[d as usize] {
                    near[d as usize] = true;
                    next.push(d);
                }
            }
        }
        front = next;
    }
    let role: Vec<u8> = (0..n)
        .map(|v| match (near[cluster[v] as usize], side[v]) {
            (true, _) => 0,
            (false, 0) => SOURCE,
            (false, _) => SINK,
        })
        .collect();
    (role.contains(&SOURCE) && role.contains(&SINK)).then(|| min_cut(g, sub, &role, &AtomicUsize::new(usize::MAX)).unwrap())
}

const SOURCE: u8 = 1;
const SINK: u8 = 2;

/// A minimum edge cut between the sources and sinks, each edge's capacity
/// the same either way, by Dinic's algorithm. Returns 0 for the vertices on
/// the sources' side, 1 for the rest; None once the flow exceeds `bound`.
fn min_cut(g: &Graph, sub: &Sub, role: &[u8], bound: &AtomicUsize) -> Option<Vec<u32>> {
    let n = sub.n();
    let cap: Vec<i8> = sub.edges.iter().map(|&e| g.capacity[e as usize] as i8).collect();
    // Flow on each edge: positive from its first end to its second.
    let mut flow = vec![0i8; sub.edges.len()];
    let residual = |flow: &[i8], e: u32, dir: i8| cap[e as usize] - dir * flow[e as usize] > 0;
    // Levels: sources 0 for good, the rest unset between phases. Only
    // sources next to something else start paths.
    let mut level = vec![u32::MAX; n];
    let mut seeds = Vec::new();
    for v in 0..n as u32 {
        if role[v as usize] == SOURCE {
            level[v as usize] = 0;
            if sub.arcs(v).iter().any(|a| role[a.0 as usize] != SOURCE) {
                seeds.push(v);
            }
        }
    }
    let mut queue: Vec<u32> = Vec::with_capacity(n);
    let mut next = sub.first.clone();
    let mut stack: Vec<(u32, u32)> = Vec::new();
    let mut paths = 0;
    loop {
        // Breadth first from the seeds, through everything but sinks. Paths
        // to further sinks are augmented in the same phase as the nearest:
        // any path rising a level an arc is fine, and there are far fewer
        // phases.
        queue.clear();
        queue.extend_from_slice(&seeds);
        let mut head = 0;
        let mut sink_level = u32::MAX;
        while head < queue.len() {
            let x = queue[head];
            head += 1;
            let lx = level[x as usize];
            if role[x as usize] == SINK {
                sink_level = sink_level.min(lx);
                continue;
            }
            for &(y, e, dir) in sub.arcs(x) {
                if level[y as usize] == u32::MAX && residual(&flow, e, dir) {
                    level[y as usize] = lx + 1;
                    queue.push(y);
                }
            }
        }
        if sink_level == u32::MAX {
            break;
        }
        // A blocking flow: augmenting paths along the levels, each arc
        // tried once per phase.
        for &v in &queue {
            next[v as usize] = sub.first[v as usize];
        }
        for &s in &seeds {
            loop {
                stack.clear();
                let mut x = s;
                let found = loop {
                    if role[x as usize] == SINK {
                        break true;
                    }
                    let end = sub.first[x as usize + 1];
                    let mut advanced = false;
                    while next[x as usize] < end {
                        let i = next[x as usize];
                        let (y, e, dir) = sub.adj[i as usize];
                        if level[y as usize] == level[x as usize].wrapping_add(1) && residual(&flow, e, dir) {
                            stack.push((x, i));
                            x = y;
                            advanced = true;
                            break;
                        }
                        next[x as usize] += 1;
                    }
                    if !advanced {
                        match stack.pop() {
                            Some((p, i)) => {
                                // A dead end: never again this phase.
                                level[x as usize] = u32::MAX - 1;
                                next[p as usize] = i + 1;
                                x = p;
                            }
                            None => break false,
                        }
                    }
                };
                if !found {
                    break;
                }
                for &(_, i) in &stack {
                    let (_, e, dir) = sub.adj[i as usize];
                    flow[e as usize] += dir;
                }
                paths += 1;
                if paths > bound.load(Ordering::Relaxed) {
                    return None;
                }
            }
        }
        // Unset the levels this phase gave, sources' aside.
        for &v in &queue {
            if role[v as usize] != SOURCE {
                level[v as usize] = u32::MAX;
            }
        }
    }
    // The sources' side: what they still reach.
    let mut side = vec![1u32; n];
    queue.clear();
    for v in 0..n as u32 {
        if role[v as usize] == SOURCE {
            side[v as usize] = 0;
            queue.push(v);
        }
    }
    while let Some(x) = queue.pop() {
        for &(y, e, dir) in sub.arcs(x) {
            if side[y as usize] == 1 && residual(&flow, e, dir) {
                side[y as usize] = 0;
                queue.push(y);
            }
        }
    }
    Some(side)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn grid(side: u32) -> (Vec<[f32; 2]>, Vec<(u32, u32)>) {
        let mut coords = Vec::new();
        for y in 0..side {
            for x in 0..side {
                coords.push([x as f32, y as f32]);
            }
        }
        let mut edges = Vec::new();
        for y in 0..side {
            for x in 0..side {
                let v = y * side + x;
                if x + 1 < side {
                    edges.push((v, v + 1));
                }
                if y + 1 < side {
                    edges.push((v, v + side));
                }
            }
        }
        (coords, edges)
    }

    /// A grid halves straight across its middle, and every cell at every
    /// level is a range of vertices joined up.
    #[test]
    fn grid_cells() {
        let side = 40u32;
        let (coords, edges) = grid(side);
        let p = bisect(&coords, &edges, &vec![1; edges.len()], &vec![false; edges.len()], 16);
        let mut seen = p.order.clone();
        seen.sort_unstable();
        assert_eq!(seen, (0..side * side).collect::<Vec<_>>());
        // The root's halves: one side of a straight line each.
        let root = p.nodes[0];
        let left = p.nodes[root.children[0] as usize];
        let xs: Vec<f32> = p.order[left.start as usize..left.end as usize].iter().map(|&v| coords[v as usize][0]).collect();
        let ys: Vec<f32> = p.order[left.start as usize..left.end as usize].iter().map(|&v| coords[v as usize][1]).collect();
        let straight = |v: &[f32]| v.iter().all(|&x| x < 20.0) || v.iter().all(|&x| x >= 20.0);
        assert!(straight(&xs) || straight(&ys));
        for size in [16, 64, 256] {
            let cells = p.cells(size);
            assert_eq!(*cells.last().unwrap(), side * side);
            for w in cells.windows(2) {
                assert!(w[1] > w[0] && (w[1] - w[0]) as usize <= size);
            }
        }
    }

    /// A grid with a tail and a dangling tree: the tree and the tail's
    /// chain hang off the core, and every vertex is numbered once.
    #[test]
    fn reduction() {
        let side = 10u32;
        let (mut coords, mut edges) = grid(side);
        // A chain of five off the corner, then a little tree off its end.
        let mut last = 0u32;
        for i in 0..5 {
            coords.push([-(i as f32) - 1.0, 0.0]);
            let v = coords.len() as u32 - 1;
            edges.push((last, v));
            last = v;
        }
        for k in 0..3 {
            coords.push([-6.0, k as f32]);
            edges.push((last, coords.len() as u32 - 1));
        }
        let cap = vec![1; edges.len()];
        let core = reduce(coords.len(), &edges, &cap, &vec![false; edges.len()]);
        // Corners have two roads and are chained too: the grid's own core
        // is its interior and edge vertices but the three free corners.
        assert_eq!(core.weight.iter().sum::<u32>() as usize, coords.len());
        assert!(core.verts.len() < (side * side) as usize);
        let p = bisect(&coords, &edges, &cap, &vec![false; edges.len()], 16);
        let mut seen = p.order.clone();
        seen.sort_unstable();
        assert_eq!(seen, (0..coords.len() as u32).collect::<Vec<_>>());
        assert_eq!(p.nodes[0].end as usize, coords.len());
    }

    fn cut_of(coords: &[[f32; 2]], edges: &[(u32, u32)]) -> (usize, usize, usize) {
        let n = coords.len();
        let (cap, seam, weight) = (vec![1u8; edges.len()], vec![false; edges.len()], vec![1u32; n]);
        let g = Graph { coords, edges, capacity: &cap, seam: &seam, weight: &weight, leaf: 1 };
        let sub = Sub::new((0..n as u32).collect(), edges, (0..edges.len() as u32).collect());
        let side = coarse_cut(&g, &sub);
        let left = side.iter().filter(|&&s| s == 0).count();
        (cut_size(&g, &sub, &side), left, n - left)
    }

    /// Cut on clusters and refined, a grid still halves about straight
    /// across.
    #[test]
    fn coarse_grid() {
        let side = 120u32;
        let (coords, edges) = grid(side);
        let (cut, a, b) = cut_of(&coords, &edges);
        assert!(cut <= side as usize * 5 / 4, "cut {cut}");
        assert!(a.min(b) >= (side * side / 4) as usize, "{a} and {b}");
    }

    /// Two grids joined by two roads: those are the cut.
    #[test]
    fn coarse_bottleneck() {
        let side = 80u32;
        let (mut coords, mut edges) = grid(side);
        let n = coords.len() as u32;
        coords.extend(coords.clone().iter().map(|p| [p[0] + side as f32 + 10.0, p[1]]));
        edges.extend(edges.clone().iter().map(|&(a, b)| (a + n, b + n)));
        for y in [10, 60] {
            edges.push((y * side + side - 1, n + y * side));
        }
        let (cut, a, b) = cut_of(&coords, &edges);
        assert_eq!((cut, a, b), (2, n as usize, n as usize));
    }

    #[test]
    fn min_cut_finds_the_bottleneck() {
        // Two triangles joined by one edge.
        let edges = [(0, 1), (1, 2), (2, 0), (2, 3), (3, 4), (4, 5), (5, 3)];
        let sub = Sub::new((0..6).collect(), &edges, (0..edges.len() as u32).collect());
        let role = [SOURCE, 0, 0, 0, 0, SINK];
        let g = Graph { coords: &[[0.0; 2]; 6], edges: &edges, capacity: &[1; 7], seam: &[false; 7], weight: &[1; 6], leaf: 1 };
        assert_eq!(min_cut(&g, &sub, &role, &AtomicUsize::new(usize::MAX)).unwrap(), vec![0, 0, 0, 1, 1, 1]);
    }
}
