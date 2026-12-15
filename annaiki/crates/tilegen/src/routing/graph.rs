//! The road network as a car drives it, from a ROSM.
//!
//! Vertices are the nodes where roads meet (a node id shared by ways, or
//! visited twice by one), where they end, and closed barriers. Edges are
//! the roads between consecutive vertices. A segment is an edge driven one
//! way (`2e` forward, `2e + 1` backward), and a turn a move from one segment
//! onto another at the vertex between them; which turns there are follows
//! from the vertices and edges (see `annaiki_route::file::turn_allowed`),
//! so they're listed here only to apply restrictions to.

use super::lanes;
use super::profile::{self, NodeProfile};
use crate::rosm::Rosm;
use crate::routes;
use annaiki_format::signs::encode_routes;
use annaiki_route::file::*;
use rayon::prelude::*;
use std::collections::HashMap;
use std::time::Instant;

/// A turn: between segments, and its angle, degrees (positive right).
#[derive(Clone, Copy, Debug)]
pub struct TurnTmp {
    pub from: u32,
    pub to: u32,
    pub angle: f32,
}

pub struct Network<'a> {
    pub vertices: Vec<Vertex>,
    pub edges: Vec<Edge>,
    /// Each edge's way, by its index in the ROSM, and its first and last
    /// node's index along the way: its points are the ROSM's, in place.
    pub edge_way: Vec<(u32, u32, u32)>,
    rosm_ways: &'a [crate::rosm::Way],
    rosm_coords: &'a [[i32; 2]],
    /// Turns restrictions take away, and add (from or to copies).
    pub forbid: Vec<[u32; 2]>,
    pub extra: Vec<[u32; 2]>,
    /// The segment each copy (`2 * edges + i`) copies.
    pub copies: Vec<u32>,
    pub ways: Vec<WayInfo>,
    pub strings: StringTable,
    /// Vertex node ids, ascending (vertex `i` is node `vertex_ids[i]`).
    pub vertex_ids: Vec<i64>,
    /// The jurisdictions vertices' `region`s number, from 1.
    pub regions: Vec<String>,
    /// Beside each of `ways`, its name and destinations (forward, backward)
    /// in the Latin alphabet, where they're in another.
    pub latin: Vec<[u32; 3]>,
}

/// Interned NUL-terminated strings; 0 is the empty one.
pub struct StringTable {
    pub blob: Vec<u8>,
    index: HashMap<String, u32>,
}

impl Default for StringTable {
    fn default() -> Self {
        StringTable { blob: vec![0], index: HashMap::new() }
    }
}

impl StringTable {
    pub fn add(&mut self, s: &str) -> u32 {
        if s.is_empty() {
            return 0;
        }
        if let Some(&i) = self.index.get(s) {
            return i;
        }
        let at = self.blob.len() as u32;
        self.blob.extend_from_slice(s.as_bytes());
        self.blob.push(0);
        self.index.insert(s.to_owned(), at);
        at
    }
}

/// Metres east and north from `a` to `b` (equirectangular).
pub fn offset(a: [i32; 2], b: [i32; 2]) -> [f64; 2] {
    let lat = ((a[1] as f64 + b[1] as f64) * 0.5e-7).to_radians();
    [(b[0] - a[0]) as f64 * 1e-7 * 111_320.0 * lat.cos(), (b[1] - a[1]) as f64 * 1e-7 * 110_574.0]
}

/// Metres between two coordinates (equirectangular, fine at these spans).
pub fn meters(a: [i32; 2], b: [i32; 2]) -> f64 {
    let lat = ((a[1] as f64 + b[1] as f64) * 0.5e-7).to_radians();
    let dx = (b[0] - a[0]) as f64 * 1e-7 * 111_320.0 * lat.cos();
    let dy = (b[1] - a[1]) as f64 * 1e-7 * 110_574.0;
    (dx * dx + dy * dy).sqrt()
}

/// Degrees clockwise from north, from `a` to `b`.
pub fn bearing(a: [i32; 2], b: [i32; 2]) -> f64 {
    let lat = ((a[1] as f64 + b[1] as f64) * 0.5e-7).to_radians();
    let dx = (b[0] - a[0]) as f64 * lat.cos();
    let dy = (b[1] - a[1]) as f64;
    dx.atan2(dy).to_degrees()
}

/// The bearing a polyline leaves its first point at, looking far enough
/// along that a jog where it meets a junction doesn't count.
pub fn leaving(points: impl Iterator<Item = [i32; 2]>) -> f64 {
    const LOOK: f64 = 12.0;
    let mut it = points;
    let Some(a) = it.next() else { return 0.0 };
    let mut last = a;
    let mut walked = 0.0;
    for p in it {
        walked += meters(last, p);
        last = p;
        if walked >= LOOK {
            break;
        }
    }
    bearing(a, last)
}

/// A turn from heading `a` to heading `b`: degrees, positive to the right.
pub fn turn_angle(a: f64, b: f64) -> f64 {
    let mut d = (b - a) % 360.0;
    if d > 180.0 {
        d -= 360.0;
    } else if d <= -180.0 {
        d += 360.0;
    }
    d
}

struct EdgeTmp {
    from: u32,
    to: u32,
    way: u32,
    info: u32,
    /// The way's nodes this covers, by index along it.
    first: u32,
    last: u32,
    coords: u64,
    length: f32,
    speed: [u8; 2],
    maxspeed: [u8; 2],
    class: u8,
    flags: u16,
    signals: [u8; 2],
    stops: [u8; 2],
}

pub fn build<'a>(rosm: &Rosm<'a>) -> Network<'a> {
    let t = Instant::now();
    let way_routes = routes::way_routes(rosm);
    // Roads a car may drive.
    let routable: Vec<(usize, profile::WayProfile)> = rosm
        .ref_ways
        .par_iter()
        .enumerate()
        .filter_map(|(i, rw)| Some((i, profile::way(&rosm.tag_slice(rosm.ways[rw.way as usize].tags))?)))
        .collect();
    // Nodes that matter to a car passing: signals, signs, barriers; by id.
    let mut special: Vec<(i64, NodeProfile)> = rosm
        .nodes
        .par_iter()
        .filter_map(|n| {
            let p = profile::node(&rosm.tag_slice(n.tags));
            (p.flags != 0 || p.toll).then_some((n.id, p))
        })
        .collect();
    special.par_sort_unstable_by_key(|s| s.0);
    let special_at = |id: i64| special.binary_search_by_key(&id, |s| s.0).ok().map(|i| special[i].1);
    eprintln!("routing: {} roads, {} signals and barriers ({:.1?})", routable.len(), special.len(), t.elapsed());

    // Vertices: nodes on two roads (or twice on one), ends, closed barriers.
    let mut ids: Vec<i64> = routable.par_iter().flat_map_iter(|(i, _)| rosm.ref_way_ids(*i).iter().copied()).collect();
    ids.par_sort_unstable();
    let mut vertex_ids: Vec<i64> = ids.chunk_by(|a, b| a == b).filter(|c| c.len() > 1).map(|c| c[0]).collect();
    for (i, _) in &routable {
        let r = rosm.ref_way_ids(*i);
        vertex_ids.push(r[0]);
        vertex_ids.push(r[r.len() - 1]);
    }
    for (id, p) in &special {
        if p.flags & VERTEX_BARRIER != 0 && ids.binary_search(id).is_ok() {
            vertex_ids.push(*id);
        }
    }
    drop(ids);
    vertex_ids.par_sort_unstable();
    vertex_ids.dedup();
    let vertex_of = |id: i64| vertex_ids.binary_search(&id).ok().map(|v| v as u32);
    eprintln!("routing: {} vertices; {} ({:.1?})", vertex_ids.len(), crate::ingest::memory(), t.elapsed());

    // Way details for guidance, interned.
    let mut strings = StringTable::default();
    let mut ways: Vec<WayInfo> = Vec::new();
    let mut latin: Vec<[u32; 3]> = Vec::new();
    let mut way_index: HashMap<([u32; size_of::<WayInfo>() / 4], [u32; 3]), u32> = HashMap::new();
    let romaji = crate::romaji::Romaji::build(rosm);
    // Each road's details, worked out in parallel a chunk at a time, then
    // interned in road order.
    struct Details<'a> {
        name: &'a str,
        routes: String,
        destination: [String; 2],
        destination_ref: [&'a str; 2],
        destination_to: [String; 2],
        lanes: [lanes::Lanes; 2],
        junction_ref: &'a str,
        latin: [String; 3],
    }
    let details = |&(i, ref p): &(usize, profile::WayProfile)| -> Details {
        let wi = rosm.ref_ways[i].way;
        let way = &rosm.ways[wi as usize];
        let tags = rosm.tag_slice(way.tags);
        let two_way = p.speed[0] > 0 && p.speed[1] > 0;
        // Signs for each direction of travel: `key:forward` and
        // `key:backward` on a two-way road; a one-way road's plain `key`
        // is for the way it goes.
        let each = |key: &str| -> [&str; 2] {
            let fwd = tags.get(&format!("{key}:forward"));
            let bwd = tags.get(&format!("{key}:backward"));
            let plain = tags.get(key).filter(|_| !two_way);
            [if p.speed[0] > 0 { fwd.or(plain) } else { None }, if p.speed[1] > 0 { bwd.or(plain) } else { None }]
                .map(|v| v.unwrap_or(""))
        };
        let legends = {
            let [d, street, to] = [each("destination"), each("destination:street"), each("destination:to")];
            let list = |v: &str| -> Vec<String> { v.split(';').map(str::trim).filter(|v| !v.is_empty()).map(str::to_owned).collect() };
            [0, 1].map(|k| Legends { places: list(d[k]), streets: list(street[k]), to_places: list(to[k]), ..Default::default() })
        };
        // The places as one, for their romaji.
        let destination = legends.each_ref().map(|l| l.toward().join(";"));
        let place = way_routes.place(wi, rosm.way_coords(way)[0]);
        let left_hand = profile::left_hand(rosm.way_coords(way)[0]);
        // In the Latin alphabet, for signs that give both: the name and
        // each way's destinations.
        let name = tags.get("name").unwrap_or("");
        let name_latin = romaji.road(name).map(str::to_owned).or_else(|| crate::romaji::own(&tags, "name")).or_else(|| romaji.latin(name)).unwrap_or_default();
        let signed_latin = each("destination:en");
        let [forward_latin, backward_latin] = [0, 1].map(|k| {
            if !signed_latin[k].is_empty() { signed_latin[k].replace(';', " / ") } else { romaji.latin(&destination[k]).unwrap_or_default() }
        });
        Details {
            name,
            routes: encode_routes(&routes::for_way(wi, &tags, rosm.way_coords(way)[0], &way_routes)),
            destination: legends.each_ref().map(|l| l.encode()),
            destination_ref: each("destination:ref"),
            destination_to: each("destination:ref:to").map(|r| encode_routes(&routes::from_ref(r, place))),
            lanes: [false, true].map(|back| {
                if p.speed[back as usize] > 0 { lanes::lanes(&tags, back, two_way, left_hand) } else { lanes::Lanes::default() }
            }),
            junction_ref: tags.get("junction:ref").unwrap_or(""),
            latin: [name_latin, forward_latin, backward_latin],
        }
    };
    let mut infos: Vec<u32> = Vec::with_capacity(routable.len());
    for chunk in routable.chunks(1 << 16) {
        let found: Vec<Details> = chunk.par_iter().map(details).collect();
        for d in found {
            let own_latin = d.latin.each_ref().map(|l| strings.add(l));
            let mut add2 = |v: [&str; 2]| [strings.add(v[0]), strings.add(v[1])];
            let destination = add2([d.destination[0].as_str(), d.destination[1].as_str()]);
            let destination_ref = add2(d.destination_ref);
            let destination_to = add2([d.destination_to[0].as_str(), d.destination_to[1].as_str()]);
            let turn_lanes = add2([d.lanes[0].turn.as_str(), d.lanes[1].turn.as_str()]);
            let destination_lanes = add2([d.lanes[0].destinations.as_str(), d.lanes[1].destinations.as_str()]);
            let info = WayInfo {
                name: strings.add(d.name),
                routes: strings.add(&d.routes),
                destination,
                destination_ref,
                destination_to,
                turn_lanes,
                destination_lanes,
                junction_ref: strings.add(d.junction_ref),
                lanes: d.lanes.each_ref().map(|l| l.count),
                flags: d.lanes.each_ref().map(|l| l.flags),
                reserved: d.lanes.each_ref().map(|l| l.reserved),
            };
            let key: [u32; size_of::<WayInfo>() / 4] = bytemuck::cast_slice::<WayInfo, u32>(std::slice::from_ref(&info)).try_into().unwrap();
            infos.push(*way_index.entry((key, own_latin)).or_insert_with(|| {
                ways.push(info);
                latin.push(own_latin);
                ways.len() as u32 - 1
            }));
        }
    }
    drop(way_index);

    // Edges: each road split at its vertices, a run of roads at a time.
    let road_edges = |(i, p): &(usize, profile::WayProfile), info: u32| -> Vec<EdgeTmp> {
        let rw = &rosm.ref_ways[*i];
        let way = &rosm.ways[rw.way as usize];
        let refs = rosm.ref_way_ids(*i);
        let coords = rosm.way_coords(way);
        let mut out = Vec::new();
        let mut start = 0usize;
        let mut from = vertex_of(refs[0]).expect("way ends are vertices");
        for k in 1..refs.len() {
            let Some(to) = vertex_of(refs[k]) else { continue };
            let length: f64 = coords[start..=k].windows(2).map(|w| meters(w[0], w[1])).sum();
            if !(from == to && length == 0.0) {
                let (mut signals, mut stops, mut flags) = ([0u8; 2], [0u8; 2], p.flags);
                for &id in &refs[start + 1..k] {
                    let Some(n) = special_at(id) else { continue };
                    let dirs: &[usize] = match n.direction {
                        1 => &[0],
                        -1 => &[1],
                        _ => &[0, 1],
                    };
                    for &d in dirs {
                        if n.flags & VERTEX_SIGNALS != 0 {
                            signals[d] = signals[d].saturating_add(1);
                        }
                        if n.flags & (VERTEX_STOP | VERTEX_GIVE_WAY | VERTEX_SLOW) != 0 {
                            stops[d] = stops[d].saturating_add(1);
                        }
                    }
                    if n.toll {
                        flags |= EDGE_TOLL;
                    }
                }
                out.push(EdgeTmp {
                    from,
                    to,
                    way: rw.way,
                    info,
                    first: start as u32,
                    last: k as u32,
                    coords: way.coords[0] + start as u64,
                    length: length as f32,
                    speed: p.speed,
                    maxspeed: p.posted,
                    class: p.class,
                    flags,
                    signals,
                    stops,
                });
            }
            start = k;
            from = to;
        }
        let n = out.len();
        for (k, e) in out.iter_mut().enumerate() {
            if k + 1 < n {
                e.flags |= EDGE_WAY_ON;
            }
            if k > 0 {
                e.flags |= EDGE_WAY_BEFORE;
            }
        }
        // A ferry's speed is its crossing time over its length.
        if let Some(d) = p.duration.filter(|&d| d > 0.0) {
            let total: f32 = out.iter().map(|e| e.length).sum();
            let kmh = (total / d * 3.6).round().clamp(1.0, 255.0) as u8;
            for e in &mut out {
                e.speed = e.speed.map(|s| if s > 0 { kmh } else { 0 });
            }
        }
        out
    };
    let mut vertices: Vec<Vertex> = vec![Vertex::default(); vertex_ids.len()];
    let mut edges: Vec<Edge> = Vec::new();
    let mut edge_way = Vec::new();
    for (roads, infos) in routable.chunks(1 << 20).zip(infos.chunks(1 << 20)) {
        let run: Vec<Vec<EdgeTmp>> = roads
            .par_chunks(1 << 10)
            .zip(infos.par_chunks(1 << 10))
            .map(|(roads, infos)| roads.iter().zip(infos).flat_map(|(r, &info)| road_edges(r, info)).collect())
            .collect();
        for e in run.into_iter().flatten() {
            vertices[e.from as usize].coord = rosm.coords[e.coords as usize];
            vertices[e.to as usize].coord = rosm.coords[e.coords as usize + (e.last - e.first) as usize];
            edges.push(Edge {
                from: e.from,
                to: e.to,
                way: e.info,
                points: 0,
                length: e.length,
                speed: e.speed,
                class: e.class,
                _pad: 0,
                flags: e.flags,
                signals: e.signals,
                stops: e.stops,
                maxspeed: e.maxspeed,
            });
            edge_way.push((e.way, e.first, e.last));
        }
    }
    drop(infos);
    let jurisdictions = &way_routes.jurisdictions;
    let region = jurisdictions.assign(&vertices.iter().map(|v| v.coord).collect::<Vec<_>>());
    eprintln!(
        "routing: {} jurisdictions, {} of {} vertices in one ({:.1?})",
        jurisdictions.codes.len(),
        region.iter().filter(|&&r| r != 0).count(),
        region.len(),
        t.elapsed()
    );
    vertices.par_iter_mut().enumerate().for_each(|(i, v)| {
        if let Some(p) = special_at(vertex_ids[i]) {
            v.flags |= p.flags;
            if p.toll {
                v.flags |= VERTEX_TOLL;
            }
        }
        v.region = region[i];
        // Which side traffic keeps to: as its jurisdiction says, or where
        // that's unknown, as the places that keep left are.
        let left = match region[i] {
            0 => profile::left_hand(v.coord),
            n => annaiki_format::conventions::of(&jurisdictions.codes[n as usize - 1]).drives_left,
        };
        if left {
            v.flags |= VERTEX_LEFT_HAND;
        }
    });
    eprintln!("routing: {} edges, {} way details; {} ({:.1?})", edges.len(), ways.len(), crate::ingest::memory(), t.elapsed());

    for e in &edges {
        for v in [e.from, e.to] {
            let r = &mut vertices[v as usize].roads;
            *r = r.saturating_add(1);
        }
    }
    
    Network {
        vertices,
        edges,
        edge_way,
        rosm_ways: rosm.ways,
        rosm_coords: rosm.coords,
        forbid: Vec::new(),
        extra: Vec::new(),
        copies: Vec::new(),
        ways,
        strings,
        vertex_ids,
        regions: jurisdictions.codes.clone(),
        latin,
    }
}

impl<'a> Network<'a> {
    pub fn edge_points(&self, edge: u32) -> &'a [[i32; 2]] {
        let (way, first, last) = self.edge_way[edge as usize];
        let start = self.rosm_ways[way as usize].coords[0] as usize + first as usize;
        &self.rosm_coords[start..=start + (last - first) as usize]
    }

    /// Segments, copies included.
    pub fn segments(&self) -> usize {
        2 * self.edge_way.len() + self.copies.len()
    }

    /// The original segment a copy copies, or the segment itself.
    pub fn original(&self, s: u32) -> u32 {
        let base = 2 * self.edge_way.len() as u32;
        if s >= base { self.copies[(s - base) as usize] } else { s }
    }

    /// Whether a segment's edge can be driven its way.
    pub fn drivable(&self, s: u32) -> bool {
        let o = self.original(s);
        self.edges[(o / 2) as usize].speed[(o % 2) as usize] > 0
    }

    /// The vertices a segment leaves and reaches.
    pub fn ends(&self, s: u32) -> (u32, u32) {
        let o = self.original(s);
        let e = &self.edges[(o / 2) as usize];
        if o % 2 == 1 { (e.to, e.from) } else { (e.from, e.to) }
    }

    /// The heading a segment leaves its start with, and reaches its end
    /// with, degrees.
    pub fn headings(&self, s: u32) -> (f64, f64) {
        let o = self.original(s);
        let pts = self.edge_points(o / 2);
        let flip = |h: f64| (h + 180.0) % 360.0;
        if o % 2 == 1 {
            (leaving(pts.iter().rev().copied()), flip(leaving(pts.iter().copied())))
        } else {
            (leaving(pts.iter().copied()), flip(leaving(pts.iter().rev().copied())))
        }
    }
}

/// Every turn between original segments that [`turn_allowed`] allows at
/// the `vertices` given (ascending), by (from, to).
pub fn turns_at(net: &Network, vertices: &[u32]) -> Vec<TurnTmp> {
    let index = |v: u32| vertices.binary_search(&v).ok();
    let mut ins: Vec<Vec<u32>> = vec![Vec::new(); vertices.len()];
    let mut outs: Vec<Vec<u32>> = vec![Vec::new(); vertices.len()];
    for s in 0..2 * net.edges.len() as u32 {
        if net.drivable(s) {
            let (a, b) = net.ends(s);
            if let Some(i) = index(a) {
                outs[i].push(s);
            }
            if let Some(i) = index(b) {
                ins[i].push(s);
            }
        }
    }
    let mut turns: Vec<TurnTmp> = (0..vertices.len())
        .into_par_iter()
        .flat_map_iter(|i| {
            let vertex = &net.vertices[vertices[i] as usize];
            let mut out = Vec::new();
            for &s in &ins[i] {
                let arrive = net.headings(s).1;
                for &t in &outs[i] {
                    let uturn = t == s ^ 1;
                    if turn_allowed(vertex, &net.edges[(s / 2) as usize], uturn) {
                        out.push(TurnTmp { from: s, to: t, angle: turn_angle(arrive, net.headings(t).0) as f32 });
                    }
                }
            }
            out
        })
        .collect();
    turns.par_sort_unstable_by_key(|t| (t.from, t.to));
    turns
}
