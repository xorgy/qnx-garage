//! `tilegen route`: the routing file for a ROSM (see `annaiki_route::file`).

mod graph;
mod lanes;
mod profile;
mod restrict;

pub use profile::left_hand;

use crate::rosm::Rosm;
use annaiki_format::podfile::PodStream;
use annaiki_route::file::*;
use annaiki_route::metric::{Metric, PRECOMPUTED};
use annaiki_route::{overlay, partition};
use rayon::prelude::*;
use std::path::Path;
use std::time::Instant;

/// Cells at each level hold at most this many vertices: sixteen times as
/// many as the level's below, up to as many levels as the network needs.
const LEVEL_SIZES: [usize; 6] = [256, 1 << 12, 1 << 16, 1 << 20, 1 << 24, 1 << 28];

/// One level of the overlay, owned.
struct OwnedLevel {
    cells: Vec<u32>,
    entry_first: Vec<u32>,
    entries: Vec<u32>,
    exit_first: Vec<u32>,
    exits: Vec<u32>,
    matrix: Vec<u64>,
    entry_head: Vec<u32>,
    entry_tail: Vec<u32>,
    entry_level: Vec<u8>,
    exit_head: Vec<u32>,
    exit_level: Vec<u8>,
}

/// The finished network, renumbered, as the file holds it.
struct Built {
    meta: Meta,
    vertices: Vec<Vertex>,
    edges: Vec<Edge>,
    edge_first: Vec<u32>,
    by_to: Vec<u32>,
    to_first: Vec<u32>,
    points: Vec<u32>,
    copies: Vec<u32>,
    headings: Vec<[u8; 2]>,
    forbid: Vec<[u32; 2]>,
    forbid_to: Vec<[u32; 2]>,
    extra: Vec<[u32; 2]>,
    extra_to: Vec<[u32; 2]>,
    boundary_level: Vec<u8>,
    levels: Vec<OwnedLevel>,
    ways: Vec<WayInfo>,
    strings: Vec<u8>,
    grid: (Vec<u32>, Vec<u32>, Vec<u32>),
}

impl Built {
    fn view(&self) -> Routing<'_> {
        Routing {
            meta: self.meta,
            vertices: &self.vertices,
            edges: &self.edges,
            edge_first: &self.edge_first,
            by_to: &self.by_to,
            to_first: &self.to_first,
            points: &self.points,
            copies: &self.copies,
            headings: &self.headings,
            forbid: &self.forbid,
            forbid_to: &self.forbid_to,
            extra: &self.extra,
            extra_to: &self.extra_to,
            boundary_level: &self.boundary_level,
            levels: self
                .levels
                .iter()
                .map(|l| Level {
                    cells: &l.cells,
                    entry_first: &l.entry_first,
                    entries: &l.entries,
                    exit_first: &l.exit_first,
                    exits: &l.exits,
                    matrix: &l.matrix,
                    entry_head: &l.entry_head,
                    entry_tail: &l.entry_tail,
                    entry_level: &l.entry_level,
                    exit_head: &l.exit_head,
                    exit_level: &l.exit_level,
                })
                .collect(),
            precomputed: Vec::new(),
            ways: &self.ways,
            strings: &self.strings,
            way_latin: &[],
            grid_cells: &self.grid.0,
            grid_first: &self.grid.1,
            grid_edges: &self.grid.2,
            exits: &[],
            exit_strings: &[],
            exit_latin: &[],
            exit_stops: &[],
            corridors: &[],
            exit_vertex: &[],
            exits_by_vertex: &[],
            regions: &[],
        }
    }
}

/// Lists by key as offsets and values: `first[k]..first[k + 1]` index
/// `values` for key `k`; each key's values ascending.
fn csr(keys: usize, mut pairs: Vec<(u32, u32)>) -> (Vec<u32>, Vec<u32>) {
    pairs.par_sort_unstable();
    let mut first = vec![0u32; keys + 1];
    for &(k, _) in &pairs {
        first[k as usize + 1] += 1;
    }
    for i in 0..keys {
        first[i + 1] += first[i];
    }
    (first, pairs.into_iter().map(|p| p.1).collect())
}

pub fn build(input: &Path, output: &Path) {
    let t = Instant::now();
    let file = std::fs::File::open(input).expect("open rosm");
    let map = unsafe { memmap2::Mmap::map(&file) }.expect("map rosm");
    let rosm = Rosm::new(&map).expect("parse rosm");
    let road = |w: &crate::rosm::Way| {
        let t = rosm.tag_slice(w.tags);
        t.get("highway").is_some() || t.is("route", "ferry")
    };
    assert!(!rosm.ref_ways.is_empty() || !rosm.ways.iter().any(road), "{} has no node ids for its roads: ingest it again", input.display());

    // Exits first, so their working set is gone before the network's built.
    let exit_data = crate::exits::extract(&rosm, &crate::routes::way_routes(&rosm));
    crate::ingest::trim();
    let mut net = graph::build(&rosm);
    let stats = restrict::apply(&rosm, &mut net);
    net.vertex_ids = Vec::new();
    crate::ingest::trim();
    eprintln!(
        "routing: restrictions: {} via nodes, {} via ways ({} copied segments), {} not applied; {} turns forbidden, {} added; {} ({:.1?})",
        stats.via_node,
        stats.via_way,
        net.copies.len(),
        stats.skipped,
        net.forbid.len(),
        net.extra.len(),
        crate::ingest::memory(),
        t.elapsed()
    );

    // Cells: the junctions bisected, and renumbered so each cell's a range.
    let coords: Vec<[f32; 2]> = net
        .vertices
        .iter()
        .map(|v| {
            let (lon, lat) = (v.coord[0] as f64 * 1e-7, v.coord[1] as f64 * 1e-7);
            [(lon * lat.to_radians().cos()) as f32, lat as f32]
        })
        .collect();
    let pairs: Vec<(u32, u32)> = net.edges.iter().map(|e| (e.from, e.to)).collect();
    let capacity: Vec<u8> = net.edges.iter().map(|e| e.speed.iter().filter(|&&s| s > 0).count() as u8).collect();
    // Seams: ferries, and roads from one country into another.
    let country: Vec<&str> = net.regions.iter().map(|c| c.split('-').next().unwrap_or(c)).collect();
    let country_of = |v: u32| match net.vertices[v as usize].region {
        0 => None,
        r => Some(country[r as usize - 1]),
    };
    let seam: Vec<bool> = net
        .edges
        .iter()
        .map(|e| e.class == CLASS_FERRY || matches!((country_of(e.from), country_of(e.to)), (Some(a), Some(b)) if a != b))
        .collect();
    let part = partition::bisect(&coords, &pairs, &capacity, &seam, LEVEL_SIZES[0]);
    drop((coords, pairs, capacity, seam));
    crate::ingest::trim();
    let nv = net.vertices.len();
    let mut new_vertex = vec![0u32; nv];
    for (new, &old) in part.order.iter().enumerate() {
        new_vertex[old as usize] = new as u32;
    }
    let level_cells: Vec<Vec<u32>> =
        LEVEL_SIZES.iter().take_while(|&&size| size < nv).map(|&size| part.cells(size)).collect();
    eprintln!(
        "routing: partitioned into {} levels of {:?} cells; {} ({:.1?})",
        level_cells.len(),
        level_cells.iter().map(|c| c.len() - 1).collect::<Vec<_>>(),
        crate::ingest::memory(),
        t.elapsed()
    );

    // Edges by their first vertex, renumbered; segments with them.
    let ne = net.edges.len();
    let mut by: Vec<u32> = (0..ne as u32).collect();
    by.par_sort_unstable_by_key(|&e| {
        let e2 = &net.edges[e as usize];
        (new_vertex[e2.from as usize], new_vertex[e2.to as usize], e)
    });
    let mut new_edge = vec![0u32; ne];
    for (new, &old) in by.iter().enumerate() {
        new_edge[old as usize] = new as u32;
    }
    // Copies after the originals, ordered by what they copy, so a
    // segment's copies are found by search.
    let original_new = |o: u32| 2 * new_edge[(o / 2) as usize] + o % 2;
    let mut copy_order: Vec<u32> = (0..net.copies.len() as u32).collect();
    copy_order.sort_by_key(|&i| (original_new(net.copies[i as usize]), i));
    let mut copy_new = vec![0u32; net.copies.len()];
    for (new, &old) in copy_order.iter().enumerate() {
        copy_new[old as usize] = new as u32;
    }
    let seg = |s: u32| -> u32 {
        if (s as usize) < 2 * ne { original_new(s) } else { (2 * ne) as u32 + copy_new[s as usize - 2 * ne] }
    };
    let mut vertices = vec![Vertex::default(); nv];
    for (old, v) in std::mem::take(&mut net.vertices).into_iter().enumerate() {
        vertices[new_vertex[old] as usize] = v;
    }
    // Each edge's line between its vertices, simplified to half a metre, a
    // run of edges at a time.
    let mut edges = Vec::with_capacity(ne);
    let mut points: Vec<u32> = Vec::new();
    for run in by.chunks(1 << 20) {
        let encoded: Vec<(Vec<u32>, Vec<usize>)> = run
            .par_chunks(1 << 10)
            .map(|chunk| {
                let (mut words, mut ends) = (Vec::new(), Vec::with_capacity(chunk.len()));
                for &old in chunk {
                    let pts = net.edge_points(old);
                    let o = pts[0];
                    let local: Vec<[f64; 2]> = pts.iter().map(|&p| graph::offset(o, p)).collect();
                    let keep = crate::geom::simplify_mask(&local, 0.5);
                    let interior: Vec<[i32; 2]> = (1..pts.len().saturating_sub(1)).filter(|&i| keep[i]).map(|i| pts[i]).collect();
                    encode_points(pts[0], &interior, &mut words);
                    ends.push(words.len());
                }
                (words, ends)
            })
            .collect();
        let mut olds = run.iter();
        for (words, ends) in encoded {
            let (base, mut start) = (points.len(), 0);
            for end in ends {
                let mut e = net.edges[*olds.next().unwrap() as usize];
                e.from = new_vertex[e.from as usize];
                e.to = new_vertex[e.to as usize];
                e.points = u32::try_from(base + start).expect("over 4G point words");
                edges.push(e);
                start = end;
            }
            points.extend_from_slice(&words);
        }
    }
    // The file's edges from here on.
    net.edges = Vec::new();
    crate::ingest::trim();
    // Edges by their first vertex, as they're ordered, and by their second.
    let mut edge_first = vec![0u32; nv + 1];
    for e in &edges {
        edge_first[e.from as usize + 1] += 1;
    }
    for i in 0..nv {
        edge_first[i + 1] += edge_first[i];
    }
    let (to_first, by_to) = csr(nv, edges.iter().enumerate().map(|(i, e)| (e.to, i as u32)).collect());
    let copies: Vec<u32> = copy_order.iter().map(|&old| original_new(net.copies[old as usize])).collect();
    let remap = |list: &[[u32; 2]]| -> (Vec<[u32; 2]>, Vec<[u32; 2]>) {
        let mut a: Vec<[u32; 2]> = list.iter().map(|p| [seg(p[0]), seg(p[1])]).collect();
        let mut b: Vec<[u32; 2]> = a.iter().map(|p| [p[1], p[0]]).collect();
        a.par_sort_unstable();
        b.par_sort_unstable();
        (a, b)
    };
    let (forbid, forbid_to) = remap(&net.forbid);
    let (extra, extra_to) = remap(&net.extra);
    let segments = 2 * ne + copies.len();
    // The new segment's original, in the old numbering, for its headings.
    let mut old_of = vec![0u32; segments];
    for s in 0..segments as u32 {
        old_of[seg(s) as usize] = s;
    }
    let headings: Vec<[u8; 2]> = old_of
        .par_iter()
        .map(|&o| {
            let (leave, arrive) = net.headings(o);
            [heading_byte(leave), heading_byte(arrive)]
        })
        .collect();
    drop(old_of);
    let ends = |s: u32| -> (u32, u32) {
        let o = if (s as usize) < 2 * ne { s } else { copies[s as usize - 2 * ne] };
        let e = &edges[(o / 2) as usize];
        if o % 2 == 1 { (e.to, e.from) } else { (e.from, e.to) }
    };
    let drivable = |s: u32| -> bool {
        let o = if (s as usize) < 2 * ne { s } else { copies[s as usize - 2 * ne] };
        edges[(o / 2) as usize].speed[(o % 2) as usize] > 0
    };

    // Each level's entries and exits, and each segment's boundary level.
    let all: Vec<u32> = (0..segments as u32).filter(|&s| drivable(s)).collect();
    let mut boundary_level = vec![0u8; segments];
    let mut levels = Vec::new();
    for (l, cells) in level_cells.iter().enumerate() {
        let cell_of = |v: u32| (cells.partition_point(|&s| s <= v) - 1) as u32;
        let crossing: Vec<(u32, u32, u32)> = all
            .par_iter()
            .filter_map(|&s| {
                let (a, b) = ends(s);
                let (ca, cb) = (cell_of(a), cell_of(b));
                (ca != cb).then_some((s, ca, cb))
            })
            .collect();
        for &(s, _, _) in &crossing {
            boundary_level[s as usize] = (l + 1) as u8;
        }
        let count = cells.len() - 1;
        let (entry_first, entries) = csr(count, crossing.iter().map(|&(s, _, cb)| (cb, s)).collect());
        let (exit_first, exits) = csr(count, crossing.iter().map(|&(s, ca, _)| (ca, s)).collect());
        let mut matrix = vec![0u64; count + 1];
        for c in 0..count {
            let n = (entry_first[c + 1] - entry_first[c]) as u64 * (exit_first[c + 1] - exit_first[c]) as u64;
            matrix[c + 1] = matrix[c] + n;
        }
        let max = (0..count).map(|c| entry_first[c + 1] - entry_first[c]).max().unwrap_or(0);
        eprintln!(
            "routing: level {}: {} cells, {} boundary segments (at most {} into a cell), {} weights",
            l + 1,
            count,
            entries.len(),
            max,
            matrix[count]
        );
        levels.push(OwnedLevel {
            cells: cells.clone(),
            entry_first,
            entries,
            exit_first,
            exits,
            matrix,
            entry_head: Vec::new(),
            entry_tail: Vec::new(),
            entry_level: Vec::new(),
            exit_head: Vec::new(),
            exit_level: Vec::new(),
        });
    }
    // Beside each entry and exit, its ends and boundary level, once every
    // level's are known.
    for l in &mut levels {
        l.entry_head = l.entries.par_iter().map(|&s| ends(s).1).collect();
        l.entry_tail = l.entries.par_iter().map(|&s| ends(s).0).collect();
        l.entry_level = l.entries.iter().map(|&s| boundary_level[s as usize]).collect();
        l.exit_head = l.exits.par_iter().map(|&s| ends(s).1).collect();
        l.exit_level = l.exits.iter().map(|&s| boundary_level[s as usize]).collect();
    }

    let mut built = Built {
        meta: Meta {
            version: VERSION,
            levels: levels.len() as u32,
            edges: ne as u32,
            copies: copies.len() as u32,
            metrics: PRECOMPUTED.len() as u32,
            _pad: [0; 3],
        },
        vertices,
        edges,
        edge_first,
        by_to,
        to_first,
        points,
        copies,
        headings,
        forbid,
        forbid_to,
        extra,
        extra_to,
        boundary_level,
        levels,
        ways: std::mem::take(&mut net.ways),
        strings: std::mem::take(&mut net.strings.blob),
        grid: Default::default(),
    };
    let net_regions = std::mem::take(&mut net.regions);
    let net_latin = std::mem::take(&mut net.latin);
    drop(net);
    built.grid = grid(&built);
    // Roads cut off from the main network, which snapping passes over.
    let c = Instant::now();
    let cut = annaiki_route::reach::cut_off(&built.view());
    let count = |flag: u16| cut.iter().filter(|&&f| f & flag != 0).count();
    eprintln!(
        "routing: {} edges unreachable, {} trapped, of {}; {} ({:.1?})",
        count(EDGE_UNREACHABLE),
        count(EDGE_TRAPPED),
        cut.len(),
        crate::ingest::memory(),
        c.elapsed()
    );
    for (e, f) in built.edges.iter_mut().zip(cut) {
        e.flags |= f;
    }

    // The metrics most used, ready to query.
    let metrics: Vec<overlay::Weights> = {
        let g = built.view();
        PRECOMPUTED
            .iter()
            .map(|prefs| {
                let c = Instant::now();
                let w = overlay::customize(&g, &Metric::new(&g, *prefs));
                eprintln!("routing: customized {:?} in {:.1?}", prefs, c.elapsed());
                w
            })
            .collect()
    };
    let exits = exits(exit_data, &built);

    let mut out = PodStream::create(output, MAGIC, 160).expect("create routing file");
    let w = |out: &mut PodStream, name: &str, bytes: &[u8]| {
        out.begin(name).expect("write");
        out.write(bytes).expect("write");
        out.end().expect("write");
    };
    let b = &built;
    w(&mut out, "meta", bytemuck::bytes_of(&b.meta));
    w(&mut out, "vertices", bytemuck::cast_slice(&b.vertices));
    w(&mut out, "edges", bytemuck::cast_slice(&b.edges));
    w(&mut out, "efirst", bytemuck::cast_slice(&b.edge_first));
    w(&mut out, "byto", bytemuck::cast_slice(&b.by_to));
    w(&mut out, "tofirst", bytemuck::cast_slice(&b.to_first));
    w(&mut out, "points", bytemuck::cast_slice(&b.points));
    w(&mut out, "copies", bytemuck::cast_slice(&b.copies));
    w(&mut out, "headings", bytemuck::cast_slice(&b.headings));
    w(&mut out, "forbid", bytemuck::cast_slice(&b.forbid));
    w(&mut out, "forbidto", bytemuck::cast_slice(&b.forbid_to));
    w(&mut out, "extra", bytemuck::cast_slice(&b.extra));
    w(&mut out, "extrato", bytemuck::cast_slice(&b.extra_to));
    w(&mut out, "blevel", &b.boundary_level);
    for (i, l) in b.levels.iter().enumerate() {
        let n = i + 1;
        w(&mut out, &format!("cells{n}"), bytemuck::cast_slice(&l.cells));
        w(&mut out, &format!("entf{n}"), bytemuck::cast_slice(&l.entry_first));
        w(&mut out, &format!("ent{n}"), bytemuck::cast_slice(&l.entries));
        w(&mut out, &format!("extf{n}"), bytemuck::cast_slice(&l.exit_first));
        w(&mut out, &format!("ext{n}"), bytemuck::cast_slice(&l.exits));
        w(&mut out, &format!("mof{n}"), bytemuck::cast_slice(&l.matrix));
        w(&mut out, &format!("enth{n}"), bytemuck::cast_slice(&l.entry_head));
        w(&mut out, &format!("entt{n}"), bytemuck::cast_slice(&l.entry_tail));
        w(&mut out, &format!("entb{n}"), &l.entry_level);
        w(&mut out, &format!("exth{n}"), bytemuck::cast_slice(&l.exit_head));
        w(&mut out, &format!("extb{n}"), &l.exit_level);
    }
    for (k, m) in metrics.iter().enumerate() {
        for (i, l) in m.levels.iter().enumerate() {
            w(&mut out, &format!("m{k}w{}", i + 1), bytemuck::cast_slice(&l[..]));
        }
    }
    w(&mut out, "ways", bytemuck::cast_slice(&b.ways));
    w(&mut out, "strings", &b.strings);
    w(&mut out, "wlatin", bytemuck::cast_slice(&net_latin));
    w(&mut out, "gcells", bytemuck::cast_slice(&b.grid.0));
    w(&mut out, "gfirst", bytemuck::cast_slice(&b.grid.1));
    w(&mut out, "gedges", bytemuck::cast_slice(&b.grid.2));
    let regions: Vec<u8> = net_regions.iter().flat_map(|c| c.bytes().chain([0])).collect();
    w(&mut out, "regions", &regions);
    w(&mut out, "exits", bytemuck::cast_slice(&exits.0.exits));
    w(&mut out, "exitstr", &exits.0.strings);
    w(&mut out, "exitlat", bytemuck::cast_slice(&exits.0.latin));
    w(&mut out, "exitstop", bytemuck::cast_slice(&exits.0.stops));
    w(&mut out, "exitrgn", bytemuck::cast_slice(&exits.0.regions));
    w(&mut out, "corridor", bytemuck::cast_slice(&exits.0.corridors));
    w(&mut out, "exitvtx", bytemuck::cast_slice(&exits.1));
    let mut by_vertex: Vec<[u32; 2]> = exits.1.iter().enumerate().filter(|&(_, &v)| v != NONE).map(|(i, &v)| [v, i as u32]).collect();
    by_vertex.sort_unstable();
    w(&mut out, "exitbyv", bytemuck::cast_slice(&by_vertex));
    out.finish().expect("finish routing file");
    let size = std::fs::metadata(output).map_or(0, |m| m.len());
    eprintln!("wrote {}: {:.1} MB; {} ({:.1?})", output.display(), size as f64 / 1e6, crate::ingest::memory(), t.elapsed());
}

/// Edges by the grid cells their lines pass through: the cells, ascending,
/// and each one's edges.
fn grid(b: &Built) -> (Vec<u32>, Vec<u32>, Vec<u32>) {
    let g = b.view();
    let mut pairs: Vec<(u32, u32)> = (0..b.edges.len() as u32)
        .into_par_iter()
        .flat_map_iter(|e| {
            let pts = g.edge_points(e);
            let mut cells: Vec<u32> = Vec::new();
            for w in pts.windows(2) {
                // Steps under half a cell, so no cell crossed is missed.
                let steps = ((w[1][0] - w[0][0]).abs().max((w[1][1] - w[0][1]).abs()) / (CELL / 2)) as i64 + 1;
                for k in 0..=steps {
                    let f = k as f64 / steps as f64;
                    let p = [
                        w[0][0] + ((w[1][0] - w[0][0]) as f64 * f) as i32,
                        w[0][1] + ((w[1][1] - w[0][1]) as f64 * f) as i32,
                    ];
                    cells.push(cell(p));
                }
            }
            if pts.len() == 1 {
                cells.push(cell(pts[0]));
            }
            cells.sort_unstable();
            cells.dedup();
            cells.into_iter().map(move |c| (c, e))
        })
        .collect();
    pairs.par_sort_unstable();
    let mut cells = Vec::new();
    let mut first = Vec::new();
    for (i, p) in pairs.iter().enumerate() {
        if cells.last() != Some(&p.0) {
            cells.push(p.0);
            first.push(i as u32);
        }
    }
    first.push(pairs.len() as u32);
    (cells, first, pairs.into_iter().map(|p| p.1).collect())
}

/// The freeway exits, and the vertex each leaves its freeway at.
fn exits(data: crate::exits::ExitData, b: &Built) -> (crate::exits::ExitData, Vec<u32>) {
    let mut by_coord: Vec<([i32; 2], u32)> = b.vertices.iter().enumerate().map(|(i, v)| (v.coord, i as u32)).collect();
    by_coord.par_sort_unstable();
    let vertex: Vec<u32> = data
        .exits
        .iter()
        .map(|e| match by_coord.binary_search_by(|p| p.0.cmp(&e.coord)) {
            Ok(i) => by_coord[i].1,
            Err(_) => NONE,
        })
        .collect();
    let found = vertex.iter().filter(|&&v| v != NONE).count();
    eprintln!("routing: {} of {} exits at a vertex", found, vertex.len());
    (data, vertex)
}
