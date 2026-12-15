//! `tilegen search`: the search file for a ROSM and the routing file built
//! from it (see `annaiki_search::file`).
//!
//! Localities come from admin boundaries (states, counties, townships,
//! cities and villages) and place nodes, a node merged into the boundary of
//! the same name around it, and from the towns addresses name (`addr:city`)
//! where those are neither. Streets are the routing file's named roads,
//! grouped by name within a locality and a shard. Addresses and places are
//! put on a road: an address on the nearest stretch of the street it's
//! addressed on, a place on the nearest road a car can stop on (not a
//! freeway or its ramps), each with the side of the road it's on.
//!
//! What's to be put on a road is gathered first as small records, sorted by
//! where it is, and put on its road a run of nearby ones at a time, each run
//! decoding only the roads' lines it looks at. Shards (the routing file's
//! cells) are then made a run at a time, each from its own cell's roads and
//! what was put on them: memory follows those records, not every address
//! and every road's line held at once.

use crate::rosm::{Rosm, TagView};
use annaiki_route::file::*;
use annaiki_route::plan::{meters, offset};
use annaiki_search::category::{self, CATEGORIES, PLACE_KEYS};
use annaiki_search::file::*;
use annaiki_search::text::{self, HouseNumber, NO_STATE};
use rayon::prelude::*;
use std::collections::{BTreeSet, HashMap};
use std::path::Path;
use std::time::Instant;

/// An admin area's outline, for testing points against: its edges sorted
/// into horizontal bands, so a test looks at the few that cross its band.
struct Area {
    locality: u32,
    level: u8,
    bbox: [i32; 4],
    band: f64,
    bands: Vec<Vec<[[i32; 2]; 2]>>,
}

impl Area {
    fn new(locality: u32, level: u8, rings: &[Vec<[i32; 2]>]) -> Self {
        let mut bbox = [i32::MAX, i32::MAX, i32::MIN, i32::MIN];
        let mut edges = 0;
        for r in rings {
            for p in r {
                bbox = [bbox[0].min(p[0]), bbox[1].min(p[1]), bbox[2].max(p[0]), bbox[3].max(p[1])];
            }
            edges += r.len();
        }
        let n = (edges / 8).clamp(1, 4096);
        let band = ((bbox[3] - bbox[1]) as f64 + 1.0) / n as f64;
        let mut bands = vec![Vec::new(); n];
        for r in rings {
            for i in 0..r.len() {
                let (a, b) = (r[i], r[(i + 1) % r.len()]);
                let lo = (((a[1].min(b[1]) - bbox[1]) as f64 / band) as usize).min(n - 1);
                let hi = (((a[1].max(b[1]) - bbox[1]) as f64 / band) as usize).min(n - 1);
                for band in &mut bands[lo..=hi] {
                    band.push([a, b]);
                }
            }
        }
        Area { locality, level, bbox, band, bands }
    }

    fn contains(&self, p: [i32; 2]) -> bool {
        if p[0] < self.bbox[0] || p[0] > self.bbox[2] || p[1] < self.bbox[1] || p[1] > self.bbox[3] {
            return false;
        }
        let k = (((p[1] - self.bbox[1]) as f64 / self.band) as usize).min(self.bands.len() - 1);
        let mut inside = false;
        for [a, b] in &self.bands[k] {
            if (a[1] > p[1]) != (b[1] > p[1]) {
                let x = a[0] as f64 + (p[1] - a[1]) as f64 * (b[0] - a[0]) as f64 / (b[1] - a[1]) as f64;
                if (p[0] as f64) < x {
                    inside = !inside;
                }
            }
        }
        inside
    }
}

/// Grid cells for finding areas and places: a fifth of a degree.
const GRID: i32 = 2_000_000;

fn grid_key(p: [i32; 2]) -> (i32, i32) {
    (p[0].div_euclid(GRID), p[1].div_euclid(GRID))
}

struct Loc {
    name: String,
    norm: String,
    kind: u8,
    population: u32,
    center: [i32; 2],
    radius: u32,
    state: u8,
    /// Postal towns' centres are the mean of their addresses': the sum and
    /// count so far.
    sum: [f64; 2],
    count: u32,
}

/// Localities, and which contain or are near a point.
struct Localities {
    locs: Vec<Loc>,
    areas: Vec<Area>,
    area_grid: HashMap<(i32, i32), Vec<u32>>,
    /// Localities from place nodes not merged into an area, by grid cell.
    place_grid: HashMap<(i32, i32), Vec<u32>>,
    by_norm: HashMap<String, Vec<u32>>,
}

/// What's at a point: the localities it's in or near, the one its street is
/// grouped under, and its state.
#[derive(Clone, Debug, Default)]
struct Located {
    ids: Vec<u32>,
    primary: Option<u32>,
    state: u8,
}

fn admin_kind(level: u8) -> Option<u8> {
    match level {
        4 => Some(LOC_STATE),
        // New York City is level 5; elsewhere, regions between a state and
        // its counties.
        5 | 6 => Some(LOC_COUNTY),
        7 => Some(LOC_TOWNSHIP),
        8 => Some(LOC_CITY),
        _ => None,
    }
}

fn place_kind(v: &str) -> Option<(u8, u32)> {
    Some(match v {
        "city" => (LOC_CITY, 15_000),
        "town" => (LOC_TOWN, 8_000),
        "village" => (LOC_VILLAGE, 4_000),
        "hamlet" => (LOC_HAMLET, 2_000),
        "suburb" | "quarter" => (LOC_SUBURB, 3_000),
        "neighbourhood" => (LOC_NEIGHBOURHOOD, 1_500),
        _ => return None,
    })
}

impl Localities {
    fn build(r: &Rosm) -> Self {
        let mut l = Localities { locs: Vec::new(), areas: Vec::new(), area_grid: HashMap::new(), place_grid: HashMap::new(), by_norm: HashMap::new() };
        // Admin areas.
        // Level, name, population, rings.
        type Outline = (u8, String, u32, Vec<Vec<[i32; 2]>>);
        let areas: Vec<Outline> = r
            .relations
            .par_iter()
            .filter_map(|rel| {
                let t = r.tag_slice(rel.tags);
                if !t.is("boundary", "administrative") {
                    return None;
                }
                let level: u8 = t.get("admin_level")?.parse().ok()?;
                admin_kind(level)?;
                let name = t.get("name")?;
                let members = &r.members[rel.members[0] as usize..rel.members[1] as usize];
                let ways: Vec<&[[i32; 2]]> = members
                    .iter()
                    .filter(|m| matches!(r.str(m.role), "outer" | "inner" | ""))
                    .map(|m| r.way_coords(&r.ways[m.way as usize]))
                    .collect();
                let (rings, open) = crate::geom::assemble(&ways);
                // An outline cut off by a subset's edge isn't one.
                if rings.is_empty() || !open.is_empty() {
                    return None;
                }
                let population = t.get("population").and_then(|p| p.replace(',', "").parse().ok()).unwrap_or(0);
                Some((level, name.to_owned(), population, rings))
            })
            .collect();
        for (level, name, population, rings) in areas {
            let id = l.locs.len() as u32;
            let area = Area::new(id, level, &rings);
            let b = area.bbox;
            let center = [((b[0] as i64 + b[2] as i64) / 2) as i32, ((b[1] as i64 + b[3] as i64) / 2) as i32];
            let radius = (offset([b[0], b[1]], [b[2], b[3]]).iter().map(|v| v * v).sum::<f64>().sqrt() / 2.0) as u32;
            let norm = text::normalize(&name).join(" ");
            let state = if level == 4 { text::state_by_name(&text::normalize(&name)).first().copied().unwrap_or(NO_STATE) } else { NO_STATE };
            l.locs.push(Loc { name, norm, kind: admin_kind(level).unwrap(), population, center, radius, state, sum: [0.0; 2], count: 0 });
            let ai = l.areas.len() as u32;
            for x in b[0].div_euclid(GRID)..=b[2].div_euclid(GRID) {
                for y in b[1].div_euclid(GRID)..=b[3].div_euclid(GRID) {
                    l.area_grid.entry((x, y)).or_default().push(ai);
                }
            }
            l.areas.push(area);
        }
        // Each area's state, from the state area around its middle.
        for i in 0..l.locs.len() {
            if l.locs[i].kind != LOC_STATE {
                l.locs[i].state = l.state_at(l.locs[i].center);
            }
        }
        // Place nodes, in id order: into the area of their name around them,
        // or their own.
        let mut places: Vec<&crate::rosm::Node> = r.nodes.par_iter().filter(|n| r.tag_slice(n.tags).get("place").is_some()).collect();
        places.par_sort_unstable_by_key(|n| n.id);
        for n in places {
            let t = r.tag_slice(n.tags);
            let Some((kind, radius)) = t.get("place").and_then(place_kind) else { continue };
            let Some(name) = t.get("name") else { continue };
            let norm = text::normalize(name).join(" ");
            let population: u32 = t.get("population").and_then(|p| p.replace(',', "").parse().ok()).unwrap_or(0);
            let around = l
                .areas_at(n.coord)
                .into_iter()
                .find(|&a| l.areas[a as usize].level >= 5 && l.locs[l.areas[a as usize].locality as usize].norm == norm);
            if let Some(a) = around {
                let loc = &mut l.locs[l.areas[a as usize].locality as usize];
                loc.center = n.coord;
                loc.population = loc.population.max(population);
                if kind <= LOC_VILLAGE {
                    loc.kind = kind;
                }
                continue;
            }
            let id = l.locs.len() as u32;
            let state = l.state_at(n.coord);
            l.locs.push(Loc { name: name.to_owned(), norm, kind, population, center: n.coord, radius, state, sum: [0.0; 2], count: 0 });
            l.place_grid.entry(grid_key(n.coord)).or_default().push(id);
        }
        for (i, loc) in l.locs.iter().enumerate() {
            l.by_norm.entry(loc.norm.clone()).or_default().push(i as u32);
        }
        l
    }

    fn areas_at(&self, p: [i32; 2]) -> Vec<u32> {
        self.area_grid.get(&grid_key(p)).map_or(Vec::new(), |v| v.iter().copied().filter(|&a| self.areas[a as usize].contains(p)).collect())
    }

    fn state_at(&self, p: [i32; 2]) -> u8 {
        self.areas_at(p)
            .into_iter()
            .map(|a| &self.locs[self.areas[a as usize].locality as usize])
            .find(|l| l.kind == LOC_STATE)
            .map_or(NO_STATE, |l| l.state)
    }

    /// The place node locality nearest `p` within its reach.
    fn nearest_place(&self, p: [i32; 2]) -> Option<u32> {
        let (gx, gy) = grid_key(p);
        let mut best: Option<(f64, u32)> = None;
        for x in gx - 1..=gx + 1 {
            for y in gy - 1..=gy + 1 {
                for &i in self.place_grid.get(&(x, y)).into_iter().flatten() {
                    let l = &self.locs[i as usize];
                    let d = offset(p, l.center);
                    let reach = (d[0].hypot(d[1])) / l.radius as f64;
                    if reach < 1.0 && best.is_none_or(|b| reach < b.0) {
                        best = Some((reach, i));
                    }
                }
            }
        }
        best.map(|b| b.1)
    }

    fn locate(&self, p: [i32; 2]) -> Located {
        let mut by_level: [Option<u32>; 9] = [None; 9];
        // (A level 5 area counts as a city where a city's merged into it.)
        for a in self.areas_at(p) {
            let area = &self.areas[a as usize];
            by_level[area.level as usize] = Some(area.locality);
        }
        let place = self.nearest_place(p);
        let mut ids: Vec<u32> = by_level.iter().flatten().copied().chain(place).collect();
        ids.sort_unstable();
        ids.dedup();
        let city5 = by_level[5].filter(|&l| self.locs[l as usize].kind >= LOC_CITY);
        let primary = by_level[8].or(by_level[7]).or(city5).or(place).or(by_level[6]).or(by_level[5]);
        let state = by_level[4].map_or(NO_STATE, |s| self.locs[s as usize].state);
        Located { ids, primary, state }
    }

    /// The locality a town an address names is: the nearest of that name
    /// within 50 km, or a postal town of its own.
    fn postal(&mut self, name: &str, p: [i32; 2], state: u8) -> Option<u32> {
        let norm = text::normalize(name).join(" ");
        if norm.is_empty() {
            return None;
        }
        let near = |l: &Loc| {
            let d = offset(p, l.center);
            d[0].hypot(d[1])
        };
        if let Some(&i) = self.by_norm.get(&norm).and_then(|v| v.iter().filter(|&&i| near(&self.locs[i as usize]) < 50_000.0).min_by(|&&a, &&b| near(&self.locs[a as usize]).total_cmp(&near(&self.locs[b as usize]))))
        {
            let l = &mut self.locs[i as usize];
            if l.kind == LOC_POSTAL {
                l.sum[0] += p[0] as f64;
                l.sum[1] += p[1] as f64;
                l.count += 1;
            }
            return Some(i);
        }
        let id = self.locs.len() as u32;
        self.locs.push(Loc {
            name: name.to_owned(),
            norm: norm.clone(),
            kind: LOC_POSTAL,
            population: 0,
            center: p,
            radius: 5_000,
            state,
            sum: [p[0] as f64, p[1] as f64],
            count: 1,
        });
        self.by_norm.entry(norm).or_default().push(id);
        Some(id)
    }
}

/// A position found on a road.
#[derive(Clone, Copy, Debug)]
struct OnRoad {
    edge: u32,
    fraction: f64,
    distance: f64,
    side: i8,
}

impl OnRoad {
    fn access(&self) -> Access {
        Access { edge: self.edge, fraction: self.fraction as f32, side: self.side }
    }
}

/// A canonical name's hash, to match a street by without its text.
fn name_hash(norm: &str) -> u64 {
    norm.bytes().fold(0xcbf2_9ce4_8422_2325, |h, b| (h ^ b as u64).wrapping_mul(0x100_0000_01b3))
}

/// The routing network, ready for putting points on its roads.
struct Net<'g, 'a> {
    g: &'g Routing<'a>,
    /// Each way's name, canonical.
    way_norm: Vec<String>,
    /// And each one's [`name_hash`].
    way_hash: Vec<u64>,
    /// The shards' cells, as their first vertices, then the total.
    cells: Vec<u32>,
}

impl<'g, 'a> Net<'g, 'a> {
    fn new(g: &'g Routing<'a>, level: usize) -> Self {
        let way_norm: Vec<String> = g.ways.par_iter().map(|w| text::normalize(g.str(w.name)).join(" ")).collect();
        let way_hash = way_norm.par_iter().map(|n| name_hash(n)).collect();
        let cells = match g.levels.get(level.wrapping_sub(1)) {
            Some(l) => l.cells.to_vec(),
            None => vec![0, g.vertices.len() as u32],
        };
        Net { g, way_norm, way_hash, cells }
    }

    /// The shard an edge's in: its first vertex's cell.
    fn cell(&self, e: u32) -> u32 {
        (self.cells.partition_point(|&s| s <= self.g.edges[e as usize].from) - 1) as u32
    }

    /// A cell's edges: those from its vertices.
    fn edges(&self, cell: u32) -> std::ops::Range<u32> {
        self.g.edge_first[self.cells[cell as usize] as usize]..self.g.edge_first[self.cells[cell as usize + 1] as usize]
    }

    fn drivable(&self, e: u32) -> bool {
        let e = &self.g.edges[e as usize];
        e.speed != [0, 0] && e.class != CLASS_FERRY
    }

    /// A road a car can stop at a place on: not a freeway, nor its ramps.
    fn stoppable(&self, e: u32) -> bool {
        let edge = &self.g.edges[e as usize];
        self.drivable(e) && edge.class != CLASS_MOTORWAY && edge.flags & (EDGE_LIMITED_ACCESS | EDGE_LINK) == 0
    }

    /// A named road's street: drivable, under a name.
    fn named(&self, e: u32) -> Option<&str> {
        let norm = &self.way_norm[self.g.edges[e as usize].way as usize];
        (!norm.is_empty() && self.drivable(e)).then_some(norm.as_str())
    }

    /// The point half way along an edge.
    fn middle(&self, e: u32) -> [i32; 2] {
        let pts = self.g.edge_points(e);
        let total: f64 = pts.windows(2).map(|w| meters(w[0], w[1])).sum();
        let mut walked = 0.0;
        for w in pts.windows(2) {
            let len = meters(w[0], w[1]);
            if walked + len >= total / 2.0 && len > 0.0 {
                let t = (total / 2.0 - walked) / len;
                return [w[0][0] + ((w[1][0] - w[0][0]) as f64 * t) as i32, w[0][1] + ((w[1][1] - w[0][1]) as f64 * t) as i32];
            }
            walked += len;
        }
        pts[0]
    }
}

/// Lookups of roads near points close together: each edge's line decoded
/// the first time one wants it.
struct Near<'n, 'g, 'a> {
    net: &'n Net<'g, 'a>,
    lines: foldhash::HashMap<u32, (u32, u32)>,
    points: Vec<[i32; 2]>,
}

impl<'n, 'g, 'a> Near<'n, 'g, 'a> {
    fn new(net: &'n Net<'g, 'a>) -> Self {
        Near { net, lines: Default::default(), points: Vec::new() }
    }

    fn line(&mut self, e: u32) -> std::ops::Range<usize> {
        let Near { net, lines, points } = self;
        let &mut (start, end) = lines.entry(e).or_insert_with(|| {
            let start = points.len() as u32;
            net.g.push_edge_points(e, points);
            (start, points.len() as u32)
        });
        start as usize..end as usize
    }

    /// The nearest point within `radius` metres on an edge `accept` takes: one
    /// a drive arrives on, unless none in reach is.
    fn nearest(&mut self, p: [i32; 2], radius: f64, accept: impl Fn(u32) -> bool) -> Option<OnRoad> {
        let g = self.net.g;
        let lat = (p[1] as f64 * 1e-7).to_radians();
        let rx = (radius / (111_320.0 * lat.cos().max(0.05)) * 1e7 / CELL as f64).ceil() as i32;
        let ry = (radius / 110_574.0 * 1e7 / CELL as f64).ceil() as i32;
        let c = [p[0].div_euclid(CELL), p[1].div_euclid(CELL)];
        let mut seen: Vec<u32> = Vec::new();
        for dx in -rx..=rx {
            for dy in -ry..=ry {
                seen.extend_from_slice(g.edges_in(cell([(c[0] + dx) * CELL, (c[1] + dy) * CELL])));
            }
        }
        seen.sort_unstable();
        seen.dedup();
        let (mut best, mut any): (Option<OnRoad>, Option<OnRoad>) = (None, None);
        for e in seen {
            if !accept(e) {
                continue;
            }
            let reached = g.edges[e as usize].flags & EDGE_UNREACHABLE == 0;
            let range = self.line(e);
            let pts = &self.points[range];
            let length = g.edges[e as usize].length as f64;
            let mut walked = 0.0;
            for w in pts.windows(2) {
                let ab = offset(w[0], w[1]);
                let ap = offset(w[0], p);
                let len2 = ab[0] * ab[0] + ab[1] * ab[1];
                let len = len2.sqrt();
                let t = if len2 > 0.0 { ((ap[0] * ab[0] + ap[1] * ab[1]) / len2).clamp(0.0, 1.0) } else { 0.0 };
                let d = (ap[0] - ab[0] * t).hypot(ap[1] - ab[1] * t);
                let closer = |b: Option<OnRoad>| b.is_none_or(|b| d < b.distance);
                if d <= radius && (closer(any) || reached && closer(best)) {
                    let cross = ab[0] * ap[1] - ab[1] * ap[0];
                    let side = if d < 2.0 { 0 } else if cross > 0.0 { -1 } else { 1 };
                    let fraction = if length > 0.0 { ((walked + t * len) / length).clamp(0.0, 1.0) } else { 0.0 };
                    let on = OnRoad { edge: e, fraction, distance: d, side };
                    if closer(any) {
                        any = Some(on);
                    }
                    if reached && closer(best) {
                        best = Some(on);
                    }
                }
                walked += len;
            }
        }
        best.or(any)
    }

    /// The nearest road a car can stop on, near or failing that further.
    fn stop(&mut self, p: [i32; 2]) -> Option<OnRoad> {
        let net = self.net;
        self.nearest(p, 500.0, |e| net.stoppable(e)).or_else(|| self.nearest(p, 2000.0, |e| net.stoppable(e)))
    }

    /// The nearest stretch of a street of a name.
    fn street(&mut self, p: [i32; 2], norm: u64) -> Option<OnRoad> {
        let net = self.net;
        self.nearest(p, 300.0, |e| net.drivable(e) && net.way_hash[net.g.edges[e as usize].way as usize] == norm)
    }
}

/// A point for a way: its vertices' mean.
fn way_point(coords: &[[i32; 2]]) -> [i32; 2] {
    let n = if coords.len() > 1 && coords.first() == coords.last() { coords.len() - 1 } else { coords.len() };
    let (sx, sy) = coords[..n].iter().fold((0i64, 0i64), |(x, y), p| (x + p[0] as i64, y + p[1] as i64));
    [(sx / n as i64) as i32, (sy / n as i64) as i32]
}

/// A ring's area, in square units of its coordinates, either way round.
fn ring_area(ring: &[[i32; 2]]) -> f64 {
    let Some(&o) = ring.first() else { return 0.0 };
    let d = |p: &[i32; 2]| [(p[0] - o[0]) as f64, (p[1] - o[1]) as f64];
    let mut a = 0.0;
    for (p, q) in ring.iter().zip(ring.iter().cycle().skip(1)) {
        let (p, q) = (d(p), d(q));
        a += p[0] * q[1] - q[0] * p[1];
    }
    a.abs() / 2.0
}

#[derive(Default)]
struct StreetB {
    name: String,
    norm: String,
    localities: BTreeSet<u32>,
    postcodes: BTreeSet<String>,
    /// The longest edge, and its length.
    edge: Option<(u32, f32)>,
    point: [i32; 2],
    access: Option<Access>,
    addresses: Vec<Address>,
    lines: Vec<Line>,
}

/// A street's key: its name, its locality, its shard.
type Key = (String, u32, u32);

/// An address as tagged.
struct RawAddress {
    point: [i32; 2],
    numbers: Vec<HouseNumber>,
    street: String,
    norm: String,
    city: Option<String>,
    postcode: Option<String>,
    unit: String,
}

fn raw_address(t: &TagView, point: [i32; 2]) -> Option<RawAddress> {
    if t.get("addr:street").is_none()
        && let Some(a) = japanese_address(t, point)
    {
        return Some(a);
    }
    let numbers: Vec<HouseNumber> = t.get("addr:housenumber")?.split([';', ',']).filter_map(HouseNumber::parse).collect();
    if numbers.is_empty() {
        return None;
    }
    let street = t.get("addr:street").or_else(|| t.get("addr:place"))?;
    let norm = text::normalize(street).join(" ");
    if norm.is_empty() {
        return None;
    }
    Some(RawAddress {
        point,
        numbers,
        street: street.to_owned(),
        norm,
        city: t.get("addr:city").map(str::to_owned),
        postcode: t.get("addr:postcode").and_then(postcode_of),
        unit: t.get("addr:unit").map(|u| text::words(u).join(" ")).unwrap_or_default(),
    })
}

/// A Japanese address, which names no street: its district (its 丁目, or
/// failing that its quarter) stands for one, and its block and building
/// numbers ("7-2", 7番2号) for the house number.
fn japanese_address(t: &TagView, point: [i32; 2]) -> Option<RawAddress> {
    let block = t.get("addr:block_number")?;
    let district = text::japanese_district(t.get("addr:neighbourhood").or(t.get("addr:quarter"))?);
    let number = match t.get("addr:housenumber") {
        Some(h) => format!("{block}-{h}"),
        None => block.to_owned(),
    };
    let number = HouseNumber::parse(&number)?;
    let norm = text::normalize(&district).join(" ");
    if norm.is_empty() {
        return None;
    }
    Some(RawAddress {
        point,
        numbers: vec![number],
        street: district,
        norm,
        // A designated city's ward is where its addresses are found.
        city: t.get("addr:city").map(str::to_owned),
        postcode: t.get("addr:postcode").and_then(postcode_of),
        unit: String::new(),
    })
}

fn postcode_of(s: &str) -> Option<String> {
    let w = text::words(s);
    let refs: Vec<&str> = w.iter().map(String::as_str).collect();
    text::postcode(&refs).map(|p| p.0)
}

/// A filling or charging station's identifiers, as [`Poi::ids`] keeps
/// them: none for another place.
fn ids(t: &TagView, cat: u16) -> String {
    if !matches!(CATEGORIES[cat as usize].key, "fuel" | "charging" | "fast_charging") {
        return String::new();
    }
    let kept = |k: &str| {
        matches!(k, "operator" | "operator:wikidata" | "network" | "network:wikidata" | "brand:wikidata" | "ref" | "capacity")
            || k.starts_with("ref:")
            || k.starts_with("socket:")
    };
    let mut out = String::new();
    for (k, v) in t.iter().filter(|(k, _)| kept(k)) {
        out.push_str(k);
        out.push('=');
        out.push_str(&v.replace('\n', " "));
        out.push('\n');
    }
    out
}

/// A place, as tagged: its name and words, what it is and where, but not
/// yet which road it's reached from or what it's in. And whether it's only
/// a building known by its name.
fn place(t: &TagView, p: [i32; 2], closed: bool) -> Option<(Poi, bool)> {
    let cat = category::of(|k| t.get(k));
    let placed = PLACE_KEYS.iter().any(|k| t.get(k).is_some());
    // A building known by its name (an office's), as a place.
    let building = closed && cat == category::NONE && t.get("building").is_some() && t.get("name").is_some();
    if cat == category::NONE && !placed && !building {
        return None;
    }
    // A line (a railway, a trail) is no place to go to.
    if !closed && cat == category::NONE {
        return None;
    }
    // Stops along a bus line aren't destinations.
    if t.is("highway", "bus_stop") || matches!(t.get("public_transport"), Some("platform" | "stop_position")) {
        return None;
    }
    if t.is("amenity", "parking") && matches!(t.get("access"), Some("private" | "customers" | "no")) {
        return None;
    }
    let brand = t.get("brand").unwrap_or("");
    let name = match t.get("name") {
        Some(n) => n,
        None if !brand.is_empty() => brand,
        None if CATEGORIES[cat as usize].unnamed => "",
        None => return None,
    };
    let mut words: Vec<String> = Vec::new();
    let mut named = 0;
    // Its name, and where that's Japanese its romaji after it; then its
    // other names, and readings in kana.
    let romaji = (name.chars().any(text::is_cjk)).then(|| t.get("name:en").or(t.get("name:ja-Latn")).or(t.get("name:ja_rm"))).flatten();
    let others = [
        Some(brand),
        t.get("alt_name"),
        t.get("official_name"),
        t.get("short_name"),
        t.get("name:en"),
        t.get("name:ja-Latn"),
        t.get("name:ja_rm"),
        t.get("name:ja-Hira"),
        t.get("name:ja_kana"),
        // A station, as English asks for it ("Shinjuku Station"), where its
        // name doesn't say so.
        (t.is("railway", "station") || t.is("public_transport", "station")).then_some("station"),
    ];
    let mut own = 0;
    for (i, v) in [Some(name), romaji].into_iter().chain(others).enumerate() {
        for w in text::normalize(v.unwrap_or("")) {
            if !words.contains(&w) {
                words.push(w);
            }
        }
        match i {
            0 => own = words.len() as u32,
            1 => named = own | (words.len() as u32 - own).min(0xFFFF) << 16,
            _ => {}
        }
    }
    let address = match (t.get("addr:housenumber"), t.get("addr:street")) {
        (Some(n), Some(s)) => format!("{n} {s}"),
        (None, Some(s)) => s.to_owned(),
        _ => String::new(),
    };
    let poi = Poi {
        name: name.to_owned(),
        words,
        named,
        category: cat,
        brand: brand.to_owned(),
        address,
        hours: t.get("opening_hours").unwrap_or("").to_owned(),
        ids: ids(t, cat),
        point: p,
        access: None,
        localities: Vec::new(),
    };
    Some((poi, building && !placed))
}

/// What's put on a road, by kind; a shard takes them in this order, each
/// kind needing the streets those before it made.
const ADDRESS_NODE: u8 = 0;
const ADDRESS_WAY: u8 = 1;
const LINE: u8 = 2;
const PLACE_NODE: u8 = 3;
const PLACE_WAY: u8 = 4;
const PLACE_RELATION: u8 = 5;

/// Something to put on a road: its kind, its node, way or relation (by
/// index), where it is and the routing grid cell that's in, and for a
/// place whether it's only a building known by its name.
#[derive(Clone, Copy)]
struct Candidate {
    grid: u32,
    kind: u8,
    building: bool,
    src: u32,
    point: [i32; 2],
    /// An address's or line's street, by [`name_hash`].
    street: u64,
}

/// Where a candidate went: the shard and road it's on, and for an address
/// whether that's its own street's.
#[derive(Clone, Copy)]
struct Placement {
    shard: u32,
    kind: u8,
    on_street: bool,
    building: bool,
    src: u32,
    access: Access,
    /// Where it is, as its candidate had it.
    point: [i32; 2],
}

fn tags_of<'a, 'r>(r: &'r Rosm<'a>, kind: u8, src: u32) -> TagView<'a, 'r> {
    match kind {
        ADDRESS_NODE | PLACE_NODE => r.tag_slice(r.nodes[src as usize].tags),
        PLACE_RELATION => r.tag_slice(r.relations[src as usize].tags),
        _ => r.tag_slice(r.ways[src as usize].tags),
    }
}

/// A place a node, way or relation is, as [`place`].
fn place_of(r: &Rosm, kind: u8, src: u32, point: [i32; 2]) -> Option<(Poi, bool)> {
    let closed = match kind {
        PLACE_WAY => {
            let c = r.way_coords(&r.ways[src as usize]);
            if c.len() < 2 {
                return None;
            }
            c.first() == c.last()
        }
        _ => true,
    };
    place(&tags_of(r, kind, src), point, closed)
}

/// A multipolygon's point: at its largest outer ring.
fn multipolygon_point(r: &Rosm, rel: u32) -> Option<[i32; 2]> {
    let rel = &r.relations[rel as usize];
    let outers: Vec<&[[i32; 2]]> = r.members[rel.members[0] as usize..rel.members[1] as usize]
        .iter()
        .filter(|m| r.str(m.role) != "inner")
        .map(|m| r.way_coords(&r.ways[m.way as usize]))
        .collect();
    let rings = crate::geom::assemble_rings(&outers);
    let largest = rings.iter().filter(|ring| ring.len() >= 3).max_by(|a, b| ring_area(a).total_cmp(&ring_area(b)))?;
    Some(way_point(largest))
}

/// A numbered node's number and street.
type Number = (u32, String);

/// Numbered nodes, by where they are: interpolation lines' ends.
type Numbered = HashMap<[i32; 2], Number>;

/// An interpolation line's step, and the number and street at each end.
fn interpolation<'n>(r: &Rosm, w: &crate::rosm::Way, numbered: &'n Numbered) -> Option<(u32, &'n Number, &'n Number)> {
    let kind = r.tag_slice(w.tags).get("addr:interpolation")?;
    let coords = r.way_coords(w);
    let (a, b) = (numbered.get(&coords[0])?, numbered.get(&coords[coords.len() - 1])?);
    let step = match kind {
        "odd" | "even" => 2,
        "all" => 1,
        s => s.parse::<u32>().ok().filter(|&n| n > 0)?,
    };
    (a.0 != b.0).then_some((step, a, b))
}

/// A shard's streets and places, made from its roads and what's on them.
#[derive(Default)]
struct Made {
    streets: Vec<StreetB>,
    pois: Vec<Poi>,
    /// Towns addresses name, for their streets: the street, the town, and
    /// the address's point and state.
    postal: Vec<(u32, String, [i32; 2], u8)>,
    /// Postcodes, with their addresses' points and states.
    postcodes: Vec<(String, [i32; 2], u8)>,
    named_roads: usize,
    own_streets: usize,
    addresses: usize,
    lines: usize,
}

/// A shard's streets: its cell's named roads, by name and locality, then
/// those only addresses name. Its addresses, lines and places, from what
/// was put on its roads (`placed`, in kind order).
fn make_shard(r: &Rosm, net: &Net, locs: &Localities, numbered: &Numbered, cell: u32, placed: &[Placement]) -> Made {
    let g = net.g;
    let mut m = Made::default();
    let mut by_key: HashMap<Key, u32> = HashMap::new();
    let edges = net.edges(cell);
    let mut edge_street = vec![u32::MAX; edges.len()];
    for e in edges.clone() {
        let Some(norm) = net.named(e) else { continue };
        m.named_roads += 1;
        let mid = net.middle(e);
        let at = locs.locate(mid);
        let s = *by_key.entry((norm.to_owned(), at.primary.unwrap_or(u32::MAX), cell)).or_insert_with(|| {
            m.streets.push(StreetB { name: g.str(g.ways[g.edges[e as usize].way as usize].name).to_owned(), norm: norm.to_owned(), ..Default::default() });
            m.streets.len() as u32 - 1
        });
        edge_street[(e - edges.start) as usize] = s;
        let st = &mut m.streets[s as usize];
        st.localities.extend(at.ids);
        let length = g.edges[e as usize].length;
        if st.edge.is_none_or(|b| length > b.1) {
            st.edge = Some((e, length));
            st.point = mid;
            st.access = Some(Access { edge: e, fraction: 0.5, side: 0 });
        }
    }
    for p in placed {
        let access = p.access;
        match p.kind {
            ADDRESS_NODE | ADDRESS_WAY => {
                let Some(a) = raw_address(&tags_of(r, p.kind, p.src), p.point) else { continue };
                let at = locs.locate(a.point);
                let s = if p.on_street {
                    edge_street[(access.edge - edges.start) as usize]
                } else {
                    *by_key.entry((a.norm.clone(), at.primary.unwrap_or(u32::MAX), cell)).or_insert_with(|| {
                        m.own_streets += 1;
                        m.streets.push(StreetB { name: a.street.clone(), norm: a.norm.clone(), point: a.point, access: Some(access), ..Default::default() });
                        m.streets.len() as u32 - 1
                    })
                };
                let st = &mut m.streets[s as usize];
                st.localities.extend(at.ids.iter().copied());
                if let Some(city) = &a.city {
                    m.postal.push((s, city.clone(), a.point, at.state));
                }
                if let Some(pc) = &a.postcode {
                    st.postcodes.insert(pc.clone());
                    m.postcodes.push((pc.clone(), a.point, at.state));
                }
                m.addresses += a.numbers.len();
                for n in &a.numbers {
                    let text = if n.plain() { String::new() } else { n.text.clone() };
                    st.addresses.push(Address { number: n.number, text, unit: a.unit.clone(), point: a.point, access: Some(access) });
                }
            }
            LINE => {
                let w = &r.ways[p.src as usize];
                let Some((step, a, b)) = interpolation(r, w, numbered) else { continue };
                let mut line = r.way_coords(w).to_vec();
                let (from, to) = if a.0 < b.0 {
                    (a.0, b.0)
                } else {
                    line.reverse();
                    (b.0, a.0)
                };
                m.streets[edge_street[(access.edge - edges.start) as usize] as usize].lines.push(Line { from, to, step, line });
                m.lines += 1;
            }
            _ => {
                let point = p.point;
                let Some((mut poi, _)) = place_of(r, p.kind, p.src, point) else { continue };
                poi.access = Some(access);
                poi.localities = locs.locate(point).ids;
                m.pois.push(poi);
            }
        }
    }
    m
}

/// A shard as stored: each street's addresses in order, once each.
fn finish_shard(streets: Vec<StreetB>, pois: Vec<Poi>) -> Shard {
    let streets = streets
        .into_iter()
        .map(|mut st| {
            st.addresses.sort_by(|a, b| (a.number, &a.text, &a.unit).cmp(&(b.number, &b.text, &b.unit)));
            st.addresses.dedup_by(|a, b| a.number == b.number && a.text == b.text && a.unit == b.unit);
            let street = Street {
                words: st.norm.split(' ').map(str::to_owned).collect(),
                name: st.name,
                localities: st.localities.into_iter().collect(),
                postcodes: st.postcodes.into_iter().collect(),
                point: st.point,
                access: st.access,
                ..Default::default()
            };
            (street, st.addresses, st.lines)
        })
        .collect();
    Shard { streets, pois }
}

pub fn build(rosm_path: &Path, akr_path: &Path, out: &Path, level: usize) {
    let t = Instant::now();
    let file = std::fs::File::open(rosm_path).expect("open rosm");
    let map = unsafe { memmap2::Mmap::map(&file) }.expect("map rosm");
    let r = Rosm::new(&map).expect("parse rosm");
    let rfile = std::fs::File::open(akr_path).expect("open routing file");
    let rmap = unsafe { memmap2::Mmap::map(&rfile) }.expect("map routing file");
    let g = Routing::new(&rmap).expect("parse routing file");

    let mut locs = Localities::build(&r);
    eprintln!("search: {} localities, {} admin areas; {} ({:.1?})", locs.locs.len(), locs.areas.len(), crate::ingest::memory(), t.elapsed());
    let net = Net::new(&g, level);

    // Numbered nodes at interpolation lines' ends.
    let ends: foldhash::HashSet<[i32; 2]> = r
        .ways
        .par_iter()
        .filter(|w| r.tag_slice(w.tags).get("addr:interpolation").is_some())
        .flat_map_iter(|w| {
            let c = r.way_coords(w);
            [c[0], c[c.len() - 1]]
        })
        .collect();
    // In id order, the last where two share a place.
    let mut at_ends: Vec<(i64, RawAddress)> = r
        .nodes
        .par_iter()
        .filter(|n| ends.contains(&n.coord))
        .filter_map(|n| Some((n.id, raw_address(&r.tag_slice(n.tags), n.coord)?)))
        .collect();
    drop(ends);
    at_ends.par_sort_unstable_by_key(|a| a.0);
    let mut numbered = Numbered::new();
    for (_, a) in at_ends {
        numbered.insert(a.point, (a.numbers[0].number, a.norm));
    }

    // Everything to put on a road, by where it is.
    let candidate = |kind: u8, src: usize, point: [i32; 2], building: bool, street: u64| Candidate { grid: cell(point), kind, building, src: src as u32, point, street };
    let mut candidates: Vec<Candidate> = r
        .nodes
        .par_iter()
        .enumerate()
        .flat_map_iter(|(i, n)| {
            let t = r.tag_slice(n.tags);
            let address = raw_address(&t, n.coord).map(|a| candidate(ADDRESS_NODE, i, n.coord, false, name_hash(&a.norm)));
            let place = place(&t, n.coord, true).map(|(_, b)| candidate(PLACE_NODE, i, n.coord, b, 0));
            address.into_iter().chain(place)
        })
        .collect();
    candidates.par_extend(r.ways.par_iter().enumerate().flat_map_iter(|(i, w)| {
        let t = r.tag_slice(w.tags);
        let point = way_point(r.way_coords(w));
        let address = t
            .get("addr:housenumber")
            .or(t.get("addr:block_number"))
            .and_then(|_| raw_address(&t, point))
            .map(|a| candidate(ADDRESS_WAY, i, point, false, name_hash(&a.norm)));
        let line = interpolation(&r, w, &numbered).map(|(_, a, _)| {
            let norm = t.get("addr:street").map_or_else(|| a.1.clone(), |s| text::normalize(s).join(" "));
            candidate(LINE, i, point, false, name_hash(&norm))
        });
        let place = place_of(&r, PLACE_WAY, i as u32, point).map(|(_, b)| candidate(PLACE_WAY, i, point, b, 0));
        address.into_iter().chain(line).chain(place)
    }));
    candidates.par_extend(r.relations.par_iter().enumerate().filter_map(|(i, rel)| {
        let t = r.tag_slice(rel.tags);
        if !t.is("type", "multipolygon") || !PLACE_KEYS.iter().any(|k| t.get(k).is_some()) {
            return None;
        }
        let p = multipolygon_point(&r, i as u32)?;
        place(&t, p, true).map(|(_, b)| candidate(PLACE_RELATION, i, p, b, 0))
    }));
    let count = |k: &[u8]| candidates.par_iter().filter(|c| k.contains(&c.kind)).count();
    let (on_nodes, tagged, lines) = (count(&[ADDRESS_NODE]), count(&[ADDRESS_NODE, ADDRESS_WAY]), count(&[LINE]));
    // By what they are, not where the file has them.
    let id = |kind: u8, src: u32| match kind {
        ADDRESS_NODE | PLACE_NODE => r.nodes[src as usize].id,
        PLACE_RELATION => r.relations[src as usize].id,
        _ => r.ways[src as usize].id,
    };
    // Near each other in Morton order of their routing grid cells (whose
    // numbers run up columns pole to pole): each run of them then reads one
    // small part of the routing file, as its cells are compact too.
    let grid_order = |g: u32| crate::rosm::morton(g / 18_000, g % 18_000);
    candidates.par_sort_unstable_by_key(|c| (grid_order(c.grid), c.kind, id(c.kind, c.src)));
    eprintln!(
        "search: {tagged} addresses tagged ({on_nodes} on nodes), {lines} interpolation lines, {} places; {} ({:.1?})",
        candidates.len() - tagged - lines,
        crate::ingest::memory(),
        t.elapsed()
    );

    // Each on a road, a run of them near each other at a time: an address
    // on its street, else the nearest road it's reached from; a place on
    // the nearest a car can stop on.
    let placed: Vec<Option<Placement>> = candidates
        .par_chunks(1 << 12)
        .flat_map_iter(|run| {
            let mut near = Near::new(&net);
            run.iter()
                .map(|c| {
                    let p = c.point;
                    let (on, on_street) = match c.kind {
                        ADDRESS_NODE | ADDRESS_WAY => match near.street(p, c.street) {
                            Some(on) => (on, true),
                            None => (near.stop(p)?, false),
                        },
                        LINE => (near.street(p, c.street).filter(|on| net.named(on.edge).is_some())?, true),
                        _ => (near.stop(p)?, false),
                    };
                    Some(Placement { shard: net.cell(on.edge), kind: c.kind, on_street, building: c.building, src: c.src, access: on.access(), point: c.point })
                })
                .collect::<Vec<_>>()
        })
        .collect();
    drop(candidates);
    let dropped = placed.iter().filter(|p| p.is_none()).count();
    let mut placed: Vec<Placement> = placed.into_iter().flatten().collect();

    // A named building that a place inside or by it is named for already
    // is that place, not another.
    let name_of = |p: &Placement| {
        let t = tags_of(&r, p.kind, p.src);
        t.get("name").or(t.get("brand")).unwrap_or("")
    };
    let named: Vec<(&str, [i32; 2])> = placed.par_iter().filter(|p| p.kind >= PLACE_NODE && !p.building).map(|p| (name_of(p), p.point)).collect();
    let mut by_name: HashMap<&str, Vec<[i32; 2]>> = HashMap::new();
    for (name, point) in named {
        by_name.entry(name).or_default().push(point);
    }
    let twins: Vec<bool> = placed
        .par_iter()
        .map(|p| p.building && by_name.get(name_of(p)).is_some_and(|v| v.iter().any(|&q| meters(p.point, q) < 250.0)))
        .collect();
    drop(by_name);
    let mut twin = twins.into_iter();
    placed.retain(|_| !twin.next().unwrap());
    placed.par_sort_unstable_by_key(|p| (p.shard, p.kind, id(p.kind, p.src)));
    eprintln!("search: {} put on roads, {dropped} too far from one; {} ({:.1?})", placed.len(), crate::ingest::memory(), t.elapsed());

    // Shards, a run of cells at a time: each made from its roads and what's
    // on them, in parallel; the towns their addresses name then found, in
    // order; then each packed, in parallel, and added in order.
    let mut fw = FileWriter::default();
    let mut loc_shards: Vec<Vec<u32>> = Vec::new();
    let mut pc_cells: HashMap<u32, u32> = HashMap::new();
    let mut postcodes: HashMap<String, ([f64; 2], u32, BTreeSet<u32>, u8)> = HashMap::new();
    let mut made_total = Made::default();
    let mut streets = 0;
    let cells: Vec<u32> = (0..net.cells.len() as u32 - 1).collect();
    let mut rest = &placed[..];
    for run in cells.chunks(256) {
        let last = *run.last().unwrap();
        let (now, later) = rest.split_at(rest.partition_point(|p| p.shard <= last));
        rest = later;
        let mut made: Vec<Made> = run
            .par_iter()
            .map(|&c| {
                let (lo, hi) = (now.partition_point(|p| p.shard < c), now.partition_point(|p| p.shard <= c));
                make_shard(&r, &net, &locs, &numbered, c, &now[lo..hi])
            })
            .collect();
        for (&c, m) in run.iter().zip(&mut made) {
            for (s, city, p, state) in m.postal.drain(..) {
                if let Some(l) = locs.postal(&city, p, state) {
                    m.streets[s as usize].localities.insert(l);
                }
            }
            for (pc, p, state) in m.postcodes.drain(..) {
                let e = postcodes.entry(pc).or_insert(([0.0; 2], 0, BTreeSet::new(), state));
                e.0[0] += p[0] as f64;
                e.0[1] += p[1] as f64;
                e.1 += 1;
                e.2.insert(c);
            }
            made_total.named_roads += m.named_roads;
            made_total.own_streets += m.own_streets;
            made_total.addresses += m.addresses;
            made_total.lines += m.lines;
            streets += m.streets.len();
        }
        let packed: Vec<(u32, Shard, Packed)> = run
            .par_iter()
            .zip(made)
            .filter(|(_, m)| !m.streets.is_empty() || !m.pois.is_empty())
            .map(|(&c, m)| {
                let shard = finish_shard(m.streets, m.pois);
                let packed = shard.pack();
                (c, shard, packed)
            })
            .collect();
        loc_shards.resize(locs.locs.len(), Vec::new());
        for (c, shard, packed) in packed {
            let id = fw.shard_count() as u32;
            pc_cells.insert(c, id);
            let streets = shard.streets.iter().flat_map(|s| &s.0.localities);
            for &l in streets.chain(shard.pois.iter().flat_map(|p| &p.localities)) {
                loc_shards[l as usize].push(id);
            }
            fw.add_packed(c, &shard, packed);
        }
    }
    drop(placed);
    eprintln!(
        "search: {streets} streets from {} named roads and {} addresses alone, {} addresses, {} interpolation lines; {} ({:.1?})",
        made_total.named_roads,
        made_total.own_streets,
        made_total.addresses,
        made_total.lines,
        crate::ingest::memory(),
        t.elapsed()
    );
    loc_shards.resize(locs.locs.len(), Vec::new());
    fw.localities = locs
        .locs
        .iter()
        .zip(loc_shards)
        .map(|(l, mut shards)| {
            shards.sort_unstable();
            shards.dedup();
            let center = if l.kind == LOC_POSTAL && l.count > 0 {
                [(l.sum[0] / l.count as f64) as i32, (l.sum[1] / l.count as f64) as i32]
            } else {
                l.center
            };
            (Locality { center, population: l.population, name: 0, radius: l.radius, kind: l.kind, state: l.state, _pad: 0 }, l.name.clone(), shards)
        })
        .collect();
    fw.postcodes = postcodes
        .into_iter()
        .filter_map(|(code, (sum, n, cells, state))| {
            let mut c = [0u8; 8];
            if code.len() > 8 {
                return None;
            }
            c[..code.len()].copy_from_slice(code.as_bytes());
            let mut shards: Vec<u32> = cells.iter().filter_map(|c| pc_cells.get(c).copied()).collect();
            shards.sort_unstable();
            Some((Postcode { code: c, center: [(sum[0] / n as f64) as i32, (sum[1] / n as f64) as i32], count: n, state, _pad: [0; 3] }, shards))
        })
        .collect();
    fw.meta = annaiki_search::file::Meta { version: annaiki_search::file::VERSION, level: level as u32, edges: g.edges.len() as u32, vertices: g.vertices.len() as u32, check: routing_check(&g), _pad: 0 };
    let (shards, words, localities, postcodes) = (fw.shard_count(), fw.words.len(), fw.localities.len(), fw.postcodes.len());
    let mut f = std::io::BufWriter::new(std::fs::File::create(out).expect("create search file"));
    fw.write(&mut f).expect("write search file");
    drop(f);
    let size = std::fs::metadata(out).map_or(0, |m| m.len());
    eprintln!(
        "wrote {}: {:.1} MB; {shards} shards, {words} words, {localities} localities, {postcodes} postcodes; {} ({:.1?})",
        out.display(),
        size as f64 / 1e6,
        crate::ingest::memory(),
        t.elapsed()
    );
}

#[cfg(test)]
mod tests {
    use super::*;

    /// A square with a square hole: inside the ring, not in the hole.
    #[test]
    fn outlines() {
        let outer = vec![[0, 0], [1000, 0], [1000, 1000], [0, 1000]];
        let hole = vec![[400, 400], [600, 400], [600, 600], [400, 600]];
        let a = Area::new(0, 8, &[outer, hole]);
        assert!(a.contains([100, 100]));
        assert!(a.contains([900, 500]));
        assert!(!a.contains([500, 500]), "in the hole");
        assert!(!a.contains([1100, 500]), "outside");
        assert!(!a.contains([500, -1]));
    }

    #[test]
    fn postcodes() {
        assert_eq!(postcode_of("48879-1234").as_deref(), Some("48879"));
        assert_eq!(postcode_of("K1A 0B1").as_deref(), Some("K1A0B1"));
        assert_eq!(postcode_of("Lansing"), None);
    }
}
