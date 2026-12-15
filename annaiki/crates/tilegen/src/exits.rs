//! Freeway exit listings, extracted from the road network.
//!
//! Each limited-access route is followed along its carriageways, one directed
//! line per direction. Wherever a ramp leaves (or a `motorway_junction` node
//! sits), there's an exit; its ramp is followed over links and service roads
//! until it reaches a public road or another freeway, which says what the exit
//! is for: the routes and streets it reaches, another freeway, or a rest area.
//! A ramp that rejoins its own freeway without reaching a public road is a
//! parking or rest area even when nothing is tagged as one.

use crate::rosm::Rosm;
use crate::routes;
use annaiki_format::exits::*;
use annaiki_format::signs::*;
use rayon::prelude::*;
use std::collections::{HashMap, HashSet, VecDeque};

type C = [i32; 2];

/// Metres between two coordinates (equirectangular, fine at these spans).
fn meters(a: C, b: C) -> f64 {
    let lat = ((a[1] as f64 + b[1] as f64) * 0.5e-7).to_radians();
    let dx = (b[0] - a[0]) as f64 * 1e-7 * 111_320.0 * lat.cos();
    let dy = (b[1] - a[1]) as f64 * 1e-7 * 110_574.0;
    (dx * dx + dy * dy).sqrt()
}

/// Metres from `p` to the segment `a`–`b`.
fn to_segment(p: C, a: C, b: C) -> f64 {
    let lat = (a[1] as f64 * 1e-7).to_radians();
    let local = |c: C| [(c[0] - a[0]) as f64 * 1e-7 * 111_320.0 * lat.cos(), (c[1] - a[1]) as f64 * 1e-7 * 110_574.0];
    let (b, p) = (local(b), local(p));
    let len2 = b[0] * b[0] + b[1] * b[1];
    let t = if len2 > 0.0 { ((p[0] * b[0] + p[1] * b[1]) / len2).clamp(0.0, 1.0) } else { 0.0 };
    (p[0] - b[0] * t).hypot(p[1] - b[1] * t)
}

/// Radians clockwise from north.
fn bearing(a: C, b: C) -> f64 {
    let lat = ((a[1] as f64 + b[1] as f64) * 0.5e-7).to_radians();
    let dx = (b[0] - a[0]) as f64 * lat.cos();
    let dy = (b[1] - a[1]) as f64;
    dx.atan2(dy)
}

fn turn(a: f64, b: f64) -> f64 {
    let mut d = (b - a).abs() % std::f64::consts::TAU;
    if d > std::f64::consts::PI {
        d = std::f64::consts::TAU - d;
    }
    d
}

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
enum Kind {
    Motorway,
    Link,
    /// Service roads: rest area lanes, parking aisles; traversed, not reached.
    Service,
    /// Every other public road: what an exit reaches.
    Road,
}

fn kind_of(highway: &str) -> Option<Kind> {
    Some(match highway {
        "motorway" => Kind::Motorway,
        "motorway_link" | "trunk_link" | "primary_link" | "secondary_link" | "tertiary_link" => Kind::Link,
        "service" => Kind::Service,
        "trunk" | "primary" | "secondary" | "tertiary" | "unclassified" | "residential" | "road" | "living_street" => {
            Kind::Road
        }
        _ => return None,
    })
}

/// A road way's direction: 1 forward only, -1 backward only, 0 both.
fn oneway(tags: &crate::rosm::TagView, kind: Kind) -> i8 {
    match tags.get("oneway") {
        Some("yes" | "true" | "1") => 1,
        Some("-1" | "reverse") => -1,
        Some("no" | "false" | "0") => 0,
        // Motorways and their ramps are one way unless tagged otherwise.
        _ if matches!(kind, Kind::Motorway | Kind::Link) || tags.is("junction", "roundabout") => 1,
        _ => 0,
    }
}

/// Road vertices by coordinate, sorted: each coordinate's (road, vertex)
/// pairs side by side.
struct Vertices {
    coords: Vec<C>,
    refs: Vec<(u32, u32)>,
}

impl Vertices {
    /// Road vertices near freeways, `roads` read in `stored` order.
    fn new(rosm: &Rosm, roads: &[Road], stored: &[u32], near: &foldhash::HashSet<(i32, i32)>) -> Self {
        let mut all: Vec<(C, u32, u32)> = stored
            .par_iter()
            .flat_map_iter(|&ri| {
                rosm.way_coords(&rosm.ways[roads[ri as usize].way as usize])
                    .iter()
                    .enumerate()
                    .filter(|(_, c)| near.contains(&cell(**c)))
                    .map(move |(vi, &c)| (c, ri, vi as u32))
            })
            .collect();
        all.par_sort_unstable();
        let coords = all.iter().map(|e| e.0).collect();
        let refs = all.iter().map(|e| (e.1, e.2)).collect();
        Self { coords, refs }
    }

    /// The (road, vertex) pairs at a coordinate.
    fn get(&self, c: &C) -> Option<&[(u32, u32)]> {
        let start = self.coords.partition_point(|x| x < c);
        let end = start + self.coords[start..].partition_point(|x| x == c);
        (end > start).then(|| &self.refs[start..end])
    }

    /// Distinct coordinates.
    fn len(&self) -> usize {
        self.coords.chunk_by(|a, b| a == b).count()
    }
}

struct Road {
    way: u32,
    kind: Kind,
    oneway: i8,
    /// Open to passenger cars: not closed to them by its access tags, nor an
    /// emergency crossover.
    cars: bool,
}

/// Whether access tags leave a road open to passenger cars.
fn open_to_cars(tags: &crate::rosm::TagView) -> bool {
    let closed = |v: Option<&str>| {
        matches!(v, Some("no" | "private" | "emergency" | "official" | "military" | "permit" | "delivery" | "agricultural" | "forestry"))
    };
    let open = |v: Option<&str>| matches!(v, Some("yes" | "designated" | "permissive" | "destination"));
    let car = ["motorcar", "motor_vehicle", "vehicle"].iter().map(|k| tags.get(k)).find(|v| v.is_some()).flatten();
    if tags.is("service", "emergency_access") || closed(car) {
        return false;
    }
    !closed(tags.get("access")) || open(car)
}

/// The kind of area a sign's text names, if it names one.
fn signed_area_kind(text: &str) -> Option<u8> {
    let l = text.to_lowercase();
    if l.contains("welcome center") {
        Some(EXIT_WELCOME_CENTER)
    } else if l.contains("rest area") || l.contains("rest stop") {
        Some(EXIT_REST_AREA)
    } else if l.contains("travel plaza") || l.contains("service plaza") {
        Some(EXIT_SERVICES)
    } else {
        None
    }
}

/// Destinations signed for traffic other than passenger cars: weigh
/// stations, ports of entry for trucks, police and maintenance yards.
fn not_for_cars(destination: &str) -> bool {
    let d = destination.to_lowercase();
    // "Rest Area, Weigh Station": there's a rest area too.
    if d.contains("rest area") {
        return false;
    }
    [
        "port of entry",
        // Weigh stations, weighbridges, and the common "weight station".
        "weigh",
        "inspection",
        "check station",
        "truck scale",
        "patrol",
        "police",
        "authorized vehicles",
        "authorised vehicles",
        "emergency vehicles",
        "official use",
        "maintenance",
    ]
    .iter()
    .any(|p| d.contains(p))
}

/// A rest area or service area, as a polygon or point.
struct Area {
    kind: u8,
    name: String,
    ring: Vec<C>,
    bbox: [i32; 4],
    /// Mapped as a point; its ring a square around it.
    point: bool,
    /// Where a stop there is: its largest car lot, else its middle.
    stop: C,
}

/// A polygon's centroid (its vertices' mean, if it has no area).
fn centroid(ring: &[C]) -> C {
    let o = ring[0];
    let (mut a, mut x, mut y) = (0.0, 0.0, 0.0);
    for w in ring.windows(2) {
        let (x0, y0) = ((w[0][0] - o[0]) as f64, (w[0][1] - o[1]) as f64);
        let (x1, y1) = ((w[1][0] - o[0]) as f64, (w[1][1] - o[1]) as f64);
        let cross = x0 * y1 - x1 * y0;
        a += cross;
        x += (x0 + x1) * cross;
        y += (y0 + y1) * cross;
    }
    if a.abs() < 1.0 {
        let n = ring.len() as f64;
        let (sx, sy) = ring.iter().fold((0.0, 0.0), |s, c| (s.0 + (c[0] - o[0]) as f64, s.1 + (c[1] - o[1]) as f64));
        return [o[0] + (sx / n) as i32, o[1] + (sy / n) as i32];
    }
    [o[0] + (x / (3.0 * a)) as i32, o[1] + (y / (3.0 * a)) as i32]
}

/// A polygon's area, in square 1e-7 degrees.
fn ring_area(ring: &[C]) -> f64 {
    let o = ring[0];
    let twice: f64 = ring.windows(2).map(|w| (w[0][0] - o[0]) as f64 * (w[1][1] - o[1]) as f64 - (w[1][0] - o[0]) as f64 * (w[0][1] - o[1]) as f64).sum();
    twice.abs() * 0.5
}

/// Whether a parking lot is for trucks rather than cars.
fn for_trucks(tags: &crate::rosm::TagView) -> bool {
    let name = tags.get("name").unwrap_or("").to_ascii_lowercase();
    let cars = |k: &str| matches!(tags.get(k), Some("yes" | "designated"));
    ["truck", "hgv", "lorry"].iter().any(|w| name.contains(w))
        || matches!(tags.get("hgv"), Some("designated" | "only")) && !cars("motorcar") && !cars("motor_vehicle")
        || tags.is("motorcar", "no")
        || tags.is("access", "no") && matches!(tags.get("hgv"), Some("yes" | "designated"))
}

fn inside(p: C, ring: &[C]) -> bool {
    let mut c = false;
    let mut j = ring.len() - 1;
    for i in 0..ring.len() {
        let (a, b) = (ring[i], ring[j]);
        if (a[1] > p[1]) != (b[1] > p[1]) {
            let x = a[0] as f64 + (p[1] - a[1]) as f64 / (b[1] - a[1]) as f64 * (b[0] - a[0]) as f64;
            if (p[0] as f64) < x {
                c = !c;
            }
        }
        j = i;
    }
    c
}

/// Cells for spatial lookups: about a kilometre.
fn cell(c: C) -> (i32, i32) {
    (c[0].div_euclid(100_000), c[1].div_euclid(100_000))
}

pub struct ExitData {
    pub corridors: Vec<Corridor>,
    pub points: Vec<CorridorPoint>,
    pub exits: Vec<Exit>,
    pub strings: Vec<u8>,
    /// Beside each exit, its text in the Latin alphabet where it's in
    /// another (a string offset, 0 for none).
    pub latin: Vec<u32>,
    /// Beside each exit, where a stop at the area it serves is
    /// ([`NO_STOP`] for none).
    pub stops: Vec<C>,
    /// Beside each corridor, its route's region ("TX", a string offset, 0
    /// for none), for its state's marker.
    pub regions: Vec<u32>,
}

struct Strings {
    blob: Vec<u8>,
    index: HashMap<String, u32>,
}

impl Strings {
    fn add(&mut self, s: &str) -> u32 {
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

pub fn extract(rosm: &Rosm, way_routes: &routes::WayRoutes) -> ExitData {
    let t = std::time::Instant::now();
    // Roads, and the routes of the motorways.
    let roads: Vec<Road> = rosm
        .ways
        .par_iter()
        .enumerate()
        .filter_map(|(i, w)| {
            let tags = rosm.tag_slice(w.tags);
            let kind = tags.get("highway").and_then(kind_of)?;
            Some(Road { way: i as u32, kind, oneway: oneway(&tags, kind), cars: open_to_cars(&tags) })
        })
        .collect();
    // In id order, so what's found doesn't follow the file's order; but
    // read where it's all wanted in the file's, as it's stored.
    let mut roads = roads;
    roads.par_sort_by_key(|r| rosm.ways[r.way as usize].id);
    let mut stored: Vec<u32> = (0..roads.len() as u32).collect();
    stored.par_sort_unstable_by_key(|&ri| roads[ri as usize].way);
    // Index road vertices near freeways: cells any motorway or ramp touches.
    let mut cells: Vec<(i32, i32)> = stored
        .par_iter()
        .map(|&ri| &roads[ri as usize])
        .filter(|r| matches!(r.kind, Kind::Motorway | Kind::Link))
        .flat_map_iter(|r| rosm.way_coords(&rosm.ways[r.way as usize]).iter().map(|&c| cell(c)))
        .collect();
    cells.par_sort_unstable();
    cells.dedup();
    let near: foldhash::HashSet<(i32, i32)> =
        cells.iter().flat_map(|&(x, y)| (-1..=1).flat_map(move |dx| (-1..=1).map(move |dy| (x + dx, y + dy)))).collect();
    drop(cells);
    // Coordinate → (road, vertex) for every road vertex near a freeway.
    let at = Vertices::new(rosm, &roads, &stored, &near);
    eprintln!("exits: {} roads, {} freeway-side vertices indexed ({:.1?})", roads.len(), at.len(), t.elapsed());

    // Junction nodes, and rest and service areas.
    let mut junctions: HashMap<C, u32> = HashMap::new();
    let mut areas: Vec<Area> = Vec::new();
    let area_kind = |tags: &crate::rosm::TagView| -> Option<u8> {
        let name = tags.get("name").unwrap_or("");
        // A store's lot where trucks may stop overnight isn't a rest area,
        // nor is a weigh station mapped as one.
        if matches!(tags.get("access"), Some("private" | "customers" | "permissive" | "no")) || not_for_cars(name) {
            return None;
        }
        match tags.get("highway") {
            Some("rest_area") if name.contains("Welcome") => Some(EXIT_WELCOME_CENTER),
            Some("rest_area") => Some(EXIT_REST_AREA),
            Some("services") => Some(EXIT_SERVICES),
            _ => None,
        }
    };
    let mut add_area = |kind: u8, name: &str, ring: Vec<C>, point: bool| {
        let mut b = [i32::MAX, i32::MAX, i32::MIN, i32::MIN];
        for c in &ring {
            b = [b[0].min(c[0]), b[1].min(c[1]), b[2].max(c[0]), b[3].max(c[1])];
        }
        let stop = if point { [(b[0] + b[2]) / 2, (b[1] + b[3]) / 2] } else { centroid(&ring) };
        areas.push(Area { kind, name: name.to_owned(), ring, bbox: b, point, stop });
    };
    // Car parking lots open to all: (centroid, area).
    let mut lots: Vec<(C, f64)> = Vec::new();
    let found: Vec<(usize, bool, Option<u8>)> = rosm
        .nodes
        .par_iter()
        .enumerate()
        .filter_map(|(i, n)| {
            let tags = rosm.tag_slice(n.tags);
            let (junction, area) = (tags.is("highway", "motorway_junction"), area_kind(&tags));
            (junction || area.is_some()).then_some((i, junction, area))
        })
        .collect();
    // In id order, as they're found by place after.
    let mut found = found;
    found.par_sort_unstable_by_key(|f| rosm.nodes[f.0].id);
    for (i, junction, area) in found {
        let n = &rosm.nodes[i];
        let tags = rosm.tag_slice(n.tags);
        if junction {
            junctions.insert(n.coord, i as u32);
        }
        if let Some(k) = area {
            // A point: a small square around it, about 250 m.
            let d = 25_000;
            let c = n.coord;
            add_area(k, tags.get("name").unwrap_or(""), vec![[c[0] - d, c[1] - d], [c[0] + d, c[1] - d], [c[0] + d, c[1] + d], [c[0] - d, c[1] + d]], true);
        }
    }
    let closed = |c: &[C]| c.len() >= 4 && c.first() == c.last();
    let found: Vec<(usize, Option<u8>, bool)> = rosm
        .ways
        .par_iter()
        .enumerate()
        .filter_map(|(i, w)| {
            let tags = rosm.tag_slice(w.tags);
            let area = area_kind(&tags);
            let lot = tags.is("amenity", "parking") && !for_trucks(&tags) && !matches!(tags.get("access"), Some("private" | "no" | "customers"));
            (area.is_some() || lot).then_some((i, area, lot)).filter(|_| closed(rosm.way_coords(w)))
        })
        .collect();
    let mut found = found;
    found.par_sort_unstable_by_key(|f| rosm.ways[f.0].id);
    for (i, area, lot) in found {
        let w = &rosm.ways[i];
        let c = rosm.way_coords(w);
        if let Some(k) = area {
            add_area(k, rosm.tag_slice(w.tags).get("name").unwrap_or(""), c.to_vec(), false);
        }
        if lot {
            lots.push((centroid(c), ring_area(c)));
        }
    }
    // A mapped area's stop: the largest car lot within it.
    areas.par_iter_mut().filter(|a| !a.point).for_each(|a| {
        let within = |c: &C| c[0] >= a.bbox[0] && c[0] <= a.bbox[2] && c[1] >= a.bbox[1] && c[1] <= a.bbox[3] && inside(*c, &a.ring);
        if let Some((c, _)) = lots.iter().filter(|(c, _)| within(c)).max_by(|x, y| x.1.total_cmp(&y.1)) {
            a.stop = *c;
        }
    });
    let mut area_cells: HashMap<(i32, i32), Vec<usize>> = HashMap::new();
    for (i, a) in areas.iter().enumerate() {
        let (x0, y0) = cell([a.bbox[0], a.bbox[1]]);
        let (x1, y1) = cell([a.bbox[2], a.bbox[3]]);
        for x in x0..=x1 {
            for y in y0..=y1 {
                area_cells.entry((x, y)).or_default().push(i);
            }
        }
    }
    let area_at = |c: C| -> Option<usize> {
        area_cells.get(&cell(c))?.iter().copied().find(|&i| {
            let a = &areas[i];
            c[0] >= a.bbox[0] && c[0] <= a.bbox[2] && c[1] >= a.bbox[1] && c[1] <= a.bbox[3] && inside(c, &a.ring)
        })
    };

    // A road's coordinates in its direction of travel from the vertex it's
    // entered at, or None if it can't be travelled that way.
    let coords = |ri: u32| rosm.way_coords(&rosm.ways[roads[ri as usize].way as usize]);
    let routes_of = |ri: u32| -> Vec<Route> {
        let r = &roads[ri as usize];
        let w = &rosm.ways[r.way as usize];
        routes::for_way(r.way, &rosm.tag_slice(w.tags), rosm.way_coords(w)[0], way_routes)
    };

    // Carriageways: motorway ways by route, directed, chained head to tail.
    #[derive(Clone, Copy)]
    struct Directed {
        road: u32,
        reverse: bool,
    }
    // By route, and for a state's route its state ("TX"): its marker's.
    let mut by_route: HashMap<(u8, String, String), Vec<Directed>> = HashMap::new();
    for (ri, r) in roads.iter().enumerate() {
        if r.kind != Kind::Motorway {
            continue;
        }
        let mut routes = routes_of(ri as u32);
        // A freeway without a number, by its name.
        if routes.is_empty()
            && let Some(name) = rosm.tag_slice(rosm.ways[r.way as usize].tags).get("name")
        {
            routes.push(Route { kind: SHIELD_NAMED, number: name.to_owned(), county: String::new(), direction: 0 });
        }
        for route in routes {
            let region = if regional(route.kind) { route.county.clone() } else { String::new() };
            let v = by_route.entry((route.kind, route.number.clone(), region)).or_default();
            if r.oneway >= 0 {
                v.push(Directed { road: ri as u32, reverse: false });
            }
            if r.oneway <= 0 {
                v.push(Directed { road: ri as u32, reverse: true });
            }
        }
    }
    let ends = |d: &Directed| {
        let c = coords(d.road);
        if d.reverse { (c[c.len() - 1], c[0]) } else { (c[0], c[c.len() - 1]) }
    };
    let line = |d: &Directed| -> Vec<C> {
        let c = coords(d.road);
        if d.reverse { c.iter().rev().copied().collect() } else { c.to_vec() }
    };

    let romaji = crate::romaji::Romaji::build(rosm);
    let mut keys: Vec<_> = by_route.keys().cloned().collect();
    keys.sort();
    let empty = || ExitData { corridors: Vec::new(), points: Vec::new(), exits: Vec::new(), strings: Vec::new(), latin: Vec::new(), stops: Vec::new(), regions: Vec::new() };
    let new_strings = || Strings { blob: vec![0], index: HashMap::new() };
    // Each route's corridors at once, each with strings of its own; then put
    // together in route order, as if made one after another.
    let parts: Vec<(ExitData, Strings)> = keys.par_iter().map(|key| {
        let (mut out, mut strings) = (empty(), new_strings());
        let ways = &by_route[key];
        let mut starting: HashMap<C, Vec<usize>> = HashMap::new();
        let mut ending: HashSet<C> = HashSet::new();
        for (i, d) in ways.iter().enumerate() {
            let (s, e) = ends(d);
            starting.entry(s).or_default().push(i);
            ending.insert(e);
        }
        let mut used = vec![false; ways.len()];
        let mut chains: Vec<(Vec<C>, HashSet<u32>)> = Vec::new();
        // Chains from where the route begins, then any loops left over.
        let mut order: Vec<usize> = (0..ways.len()).filter(|&i| !ending.contains(&ends(&ways[i]).0)).collect();
        order.extend(0..ways.len());
        for first in order {
            if used[first] {
                continue;
            }
            used[first] = true;
            let mut chain: Vec<usize> = vec![first];
            let mut pts = line(&ways[first]);
            loop {
                let end = *pts.last().unwrap();
                let heading = bearing(pts[pts.len() - 2], end);
                let next = starting.get(&end).and_then(|v| {
                    v.iter()
                        .copied()
                        .filter(|&i| !used[i])
                        .min_by(|&a, &b| {
                            let la = line(&ways[a]);
                            let lb = line(&ways[b]);
                            turn(heading, bearing(la[0], la[1])).total_cmp(&turn(heading, bearing(lb[0], lb[1])))
                        })
                });
                let Some(next) = next else { break };
                used[next] = true;
                chain.push(next);
                pts.extend(line(&ways[next]).into_iter().skip(1));
            }
            let own: HashSet<u32> = chain.iter().map(|&i| ways[i].road).collect();
            chains.push((pts, own));
        }
        // Bridge gaps: a route's carriageway breaks where its relation does,
        // or where it runs concurrently and the ways are someone else's.
        // A chain that ends just short of another's start, heading on into
        // it, continues as it.
        // A chain whose walk found no other's start won't later: joins only
        // take starts away, and leave its end where it was.
        let mut stuck = vec![false; chains.len()];
        loop {
            let mut joined = false;
            let mut starts: HashMap<C, Vec<usize>> = HashMap::new();
            for (j, c) in chains.iter().enumerate() {
                starts.entry(c.0[0]).or_default().push(j);
            }
            'outer: for i in 0..chains.len() {
                if stuck[i] {
                    continue;
                }
                let (end, heading) = {
                    let p = &chains[i].0;
                    (p[p.len() - 1], bearing(p[p.len() - 2], p[p.len() - 1]))
                };
                // Walk on along whatever freeway carries on from the end,
                // straightest first, looking for another chain's start (the
                // last of those starting there).
                let start_of = |c: &C| starts.get(c).and_then(|v| v.iter().rev().find(|&&j| j != i).copied());
                let (bridge, found) = walk_freeway(end, heading, &roads, &at, rosm, &start_of, 20_000.0);
                if let Some(j) = found {
                    let (pts, own) = chains.remove(j);
                    stuck.remove(j);
                    let i = if j < i { i - 1 } else { i };
                    chains[i].0.extend(bridge);
                    chains[i].0.extend(pts.into_iter().skip(1));
                    chains[i].1.extend(own);
                    joined = true;
                    break 'outer;
                }
                stuck[i] = true;
            }
            if !joined {
                break;
            }
        }
        for (pts, own) in chains {
            let length: f64 = pts.windows(2).map(|w| meters(w[0], w[1])).sum();
            if length < 3000.0 {
                continue;
            }
            corridor(key, &pts, length, &own, &mut out, &mut strings, &Context {
                roads: &roads,
                at: &at,
                junctions: &junctions,
                rosm,
                areas: &areas,
                area_at: &area_at,
                routes_of: &routes_of,
                way_routes,
                romaji: &romaji,
            });
        }
        (out, strings)
    }).collect();
    let (mut out, mut strings) = (empty(), new_strings());
    for (part, local) in parts {
        // Its strings, in the order it first used them.
        let mut moved: HashMap<u32, u32> = HashMap::from([(0, 0)]);
        let mut at = 1;
        while at < local.blob.len() {
            let end = at + local.blob[at..].iter().position(|&b| b == 0).unwrap();
            moved.insert(at as u32, strings.add(std::str::from_utf8(&local.blob[at..end]).unwrap()));
            at = end + 1;
        }
        let m = |o: u32| moved[&o];
        let (exits, points) = (out.exits.len() as u32, out.points.len() as u32);
        out.exits.extend(part.exits.into_iter().map(|e| Exit { number: m(e.number), text: m(e.text), routes: m(e.routes), area_name: m(e.area_name), ..e }));
        out.latin.extend(part.latin.into_iter().map(m));
        out.stops.extend(part.stops);
        out.points.extend(part.points);
        out.regions.extend(part.regions.into_iter().map(m));
        out.corridors.extend(part.corridors.into_iter().map(|c| Corridor {
            number: m(c.number),
            points: c.points.map(|p| p + points),
            exits: c.exits.map(|e| e + exits),
            ..c
        }));
    }
    out.strings = strings.blob;
    eprintln!("exits: {} corridors, {} exits ({:.1?})", out.corridors.len(), out.exits.len(), t.elapsed());
    out
}

/// Follow motorway carriageways from `from`, heading `heading`, choosing the
/// straightest continuation each time, until a vertex `targets` names or
/// `limit` metres. Returns the points walked (excluding `from` and the
/// target) and the target reached.
fn walk_freeway(
    from: C,
    mut heading: f64,
    roads: &[Road],
    at: &Vertices,
    rosm: &Rosm,
    targets: &dyn Fn(&C) -> Option<usize>,
    limit: f64,
) -> (Vec<C>, Option<usize>) {
    let mut out = Vec::new();
    let mut here = from;
    let mut walked = 0.0;
    let mut seen: HashSet<u32> = HashSet::new();
    while walked < limit {
        // Motorway ways continuing from here in their direction of travel.
        let next = at.get(&here).and_then(|v| {
            v.iter()
                .copied()
                .filter(|&(ri, vi)| {
                    let r = &roads[ri as usize];
                    let len = rosm.way_coords(&rosm.ways[r.way as usize]).len() as u32;
                    r.kind == Kind::Motorway && r.oneway >= 0 && vi + 1 < len && !seen.contains(&ri)
                })
                .min_by(|&(a, av), &(b, bv)| {
                    let ca = rosm.way_coords(&rosm.ways[roads[a as usize].way as usize]);
                    let cb = rosm.way_coords(&rosm.ways[roads[b as usize].way as usize]);
                    turn(heading, bearing(ca[av as usize], ca[av as usize + 1]))
                        .total_cmp(&turn(heading, bearing(cb[bv as usize], cb[bv as usize + 1])))
                })
        });
        let Some((ri, vi)) = next else { break };
        seen.insert(ri);
        let c = rosm.way_coords(&rosm.ways[roads[ri as usize].way as usize]);
        if turn(heading, bearing(c[vi as usize], c[vi as usize + 1])) > 1.2 {
            break;
        }
        for k in vi as usize + 1..c.len() {
            walked += meters(c[k - 1], c[k]);
            if let Some(t) = targets(&c[k]) {
                return (out, Some(t));
            }
            out.push(c[k]);
            heading = bearing(c[k - 1], c[k]);
        }
        here = c[c.len() - 1];
    }
    (out, None)
}

struct Context<'a, 'r> {
    roads: &'a [Road],
    at: &'a Vertices,
    junctions: &'a HashMap<C, u32>,
    rosm: &'a Rosm<'r>,
    areas: &'a [Area],
    area_at: &'a dyn Fn(C) -> Option<usize>,
    routes_of: &'a dyn Fn(u32) -> Vec<Route>,
    way_routes: &'a routes::WayRoutes,
    romaji: &'a crate::romaji::Romaji,
}

/// What a ramp leads to, found by following it.
#[derive(Default)]
struct Reached {
    routes: Vec<Route>,
    names: Vec<String>,
    freeway: bool,
    rejoined: bool,
    public: bool,
    area: Option<usize>,
    /// The points walked on ramps and service roads.
    walked: Vec<C>,
}

/// How far past the first public road an exit is followed, looking for a
/// rest area or welcome center it serves (off the roundabout at the end of
/// the ramp, say), in metres.
const BEYOND: f64 = 500.0;

fn follow(ctx: &Context, start_road: u32, start_vertex: u32, own: &HashSet<u32>) -> Reached {
    let mut reached = Reached::default();
    // A rest area mapped as a point is matched by a square around it, which
    // can take in a ramp that merely passes; it counts only for an exit that
    // reaches no public road.
    let mut point_area: Option<usize> = None;
    // (road, vertex entered at, distance so far, past a public road) to walk.
    let mut queue: VecDeque<(u32, u32, f64, bool)> = VecDeque::from([(start_road, start_vertex, 0.0, false)]);
    let (mut seen, mut seen_beyond): (HashSet<u32>, HashSet<u32>) = (HashSet::new(), HashSet::new());
    while let Some((ri, vi, dist, beyond)) = queue.pop_front() {
        let first = if beyond { seen_beyond.insert(ri) } else { seen.insert(ri) };
        if !first || seen.len() + seen_beyond.len() > 400 {
            continue;
        }
        let road = &ctx.roads[ri as usize];
        let c = ctx.rosm.way_coords(&ctx.rosm.ways[road.way as usize]);
        // Walk the way from where it was entered, in each allowed direction.
        let mut walks: Vec<Vec<C>> = Vec::new();
        if road.oneway >= 0 {
            walks.push(c[vi as usize..].to_vec());
        }
        if road.oneway <= 0 {
            walks.push(c[..=vi as usize].iter().rev().copied().collect());
        }
        for walk in walks {
            let mut d = dist;
            for (k, &p) in walk.iter().enumerate() {
                if k > 0 {
                    d += meters(walk[k - 1], p);
                }
                if let Some(a) = (ctx.area_at)(p) {
                    // Past the public road, only rest areas mapped as areas,
                    // and not services: a truck stop by an interchange doesn't
                    // stand in for where the exit goes.
                    let area = &ctx.areas[a];
                    if !beyond {
                        if area.point { point_area.get_or_insert(a) } else { reached.area.get_or_insert(a) };
                    } else if !area.point && area.kind != EXIT_SERVICES {
                        reached.area.get_or_insert(a);
                    }
                }
                if d > if beyond { BEYOND } else { 4000.0 } {
                    break;
                }
                if matches!(road.kind, Kind::Link | Kind::Service) {
                    reached.walked.push(p);
                }
                let Some(here) = ctx.at.get(&p) else { continue };
                for &(other, ov) in here {
                    let o = &ctx.roads[other as usize];
                    if other == ri || !o.cars {
                        continue;
                    }
                    if beyond {
                        if !seen_beyond.contains(&other) && o.kind != Kind::Motorway {
                            queue.push_back((other, ov, d, true));
                        }
                        continue;
                    }
                    if seen.contains(&other) {
                        continue;
                    }
                    match o.kind {
                        Kind::Motorway => {
                            if own.contains(&other) {
                                reached.rejoined = true;
                            } else {
                                reached.freeway = true;
                                // Which way the ramp joins it.
                                let oc = ctx.rosm.way_coords(&ctx.rosm.ways[o.way as usize]);
                                let ov = ov as usize;
                                let b = if ov + 1 < oc.len() { bearing(oc[ov], oc[ov + 1]) } else { bearing(oc[ov - 1], oc[ov]) };
                                let b = if o.oneway < 0 { b + std::f64::consts::PI } else { b };
                                reached.routes.extend((ctx.routes_of)(other).into_iter().map(|mut r| {
                                    r.direction = cardinal(&r, b);
                                    r
                                }));
                            }
                        }
                        Kind::Road => {
                            reached.public = true;
                            reached.routes.extend((ctx.routes_of)(other));
                            let tags = ctx.rosm.tag_slice(ctx.rosm.ways[o.way as usize].tags);
                            if let Some(n) = tags.get("name")
                                && !reached.names.iter().any(|x| x == n)
                            {
                                reached.names.push(n.to_owned());
                            }
                            queue.push_back((other, ov, 0.0, true));
                        }
                        Kind::Link | Kind::Service => queue.push_back((other, ov, d, false)),
                    }
                }
            }
        }
    }
    if !reached.public {
        reached.area = reached.area.or(point_area);
    }
    routes::order(&mut reached.routes);
    reached
}

fn corridor(key: &(u8, String, String), pts: &[C], length: f64, own: &HashSet<u32>, out: &mut ExitData, strings: &mut Strings, ctx: &Context) {
    // Direction: Interstates and US routes by their number's parity, others
    // by which way they mostly run.
    let (a, b) = (pts[0], pts[pts.len() - 1]);
    let (dx, dy) = (b[0] as f64 - a[0] as f64, b[1] as f64 - a[1] as f64);
    let digits: String = key.1.chars().take_while(|c| c.is_ascii_digit()).collect();
    let east_west = match (key.0, digits.parse::<u32>()) {
        (SHIELD_INTERSTATE | SHIELD_US | SHIELD_US_BUSINESS, Ok(n)) => n % 2 == 0,
        _ => dx.abs() * ((a[1] as f64) * 1e-7).to_radians().cos() > dy.abs(),
    };
    let direction = if east_west { if dx > 0.0 { b'E' } else { b'W' } } else if dy > 0.0 { b'N' } else { b'S' };

    // Distance along each vertex.
    let mut along = Vec::with_capacity(pts.len());
    let mut d = 0.0;
    along.push(0.0);
    for w in pts.windows(2) {
        d += meters(w[0], w[1]);
        along.push(d);
    }

    let first_exit = out.exits.len() as u32;
    let mut last_along = f64::MIN;
    for (i, &p) in pts.iter().enumerate().take(pts.len() - 1) {
        let junction = ctx.junctions.get(&p).copied();
        // Ramps leaving here: links (or another freeway) that start at this
        // vertex and aren't the carriageway itself.
        let ramps: Vec<(u32, u32)> = ctx
            .at
            .get(&p)
            .map(|v| {
                v.iter()
                    .copied()
                    .filter(|&(ri, vi)| {
                        let r = &ctx.roads[ri as usize];
                        !own.contains(&ri) && matches!(r.kind, Kind::Link | Kind::Motorway) && ((r.oneway >= 0 && vi == 0) || r.oneway == 0)
                    })
                    .collect()
            })
            .unwrap_or_default();
        // A ramp whose first stretch heads back the way we came is an
        // on-ramp joining here from the other side; skip it.
        let heading = bearing(p, pts[i + 1]);
        let ramps: Vec<(u32, u32)> = ramps
            .into_iter()
            .filter(|&(ri, vi)| {
                let c = ctx.rosm.way_coords(&ctx.rosm.ways[ctx.roads[ri as usize].way as usize]);
                (vi as usize + 1) < c.len() && turn(heading, bearing(c[vi as usize], c[vi as usize + 1])) < 1.4
            })
            .collect();
        let (mut leaving, shut): (Vec<_>, Vec<_>) = ramps.into_iter().partition(|&(ri, _)| ctx.roads[ri as usize].cars);
        // Its only ramps closed to cars: still signed where it goes, and
        // shown closed.
        let closed = leaving.is_empty() && !shut.is_empty() && junction.is_some();
        if closed {
            leaving = shut;
        }
        if junction.is_none() && leaving.is_empty() {
            continue;
        }
        if along[i] - last_along < 30.0 {
            continue;
        }
        last_along = along[i];

        let mut reached = Reached::default();
        let mut tagged_dest: Vec<String> = Vec::new();
        let mut tagged_refs: Vec<Route> = Vec::new();
        let mut ramp_numbers: Vec<String> = Vec::new();
        for &(ri, vi) in &leaving {
            let r = follow(ctx, ri, vi, own);
            reached.routes.extend(r.routes);
            reached.names.extend(r.names);
            reached.freeway |= r.freeway;
            reached.rejoined |= r.rejoined;
            reached.public |= r.public;
            reached.area = reached.area.or(r.area);
            reached.walked.extend(r.walked);
            let tags = ctx.rosm.tag_slice(ctx.rosm.ways[ctx.roads[ri as usize].way as usize].tags);
            if let Some(d) = tags.get("destination").or(tags.get("exit_to")).or(tags.get("destination:street")) {
                tagged_dest.extend(d.split([';', '/']).map(|s| s.trim().to_owned()).filter(|s| !s.is_empty()));
            }
            if let Some(r) = tags.get("destination:ref") {
                tagged_refs.extend(routes::from_ref(r, ctx.way_routes.place(ctx.roads[ri as usize].way, p)));
            }
            if let Some(n) = tags.get("junction:ref").filter(|n| !ramp_numbers.iter().any(|m| m == n)) {
                ramp_numbers.push(n.to_owned());
            }
        }
        let jtags = junction.map(|j| ctx.rosm.tag_slice(ctx.rosm.nodes[j as usize].tags));
        // The junction's number, else its ramps'.
        let number = jtags.and_then(|t| t.get("ref")).map_or_else(|| ramp_numbers.join("/"), |n| n.replace(';', "/"));
        if let Some(t) = jtags
            && tagged_dest.is_empty()
            && let Some(d) = t.get("exit_to").or(t.get("destination"))
        {
            tagged_dest.extend(d.split([';', '/']).map(|s| s.trim().to_owned()).filter(|s| !s.is_empty()));
        }
        // Not for passenger cars: everywhere it's signed for is a weigh
        // station, a police post, a maintenance yard. Where it's signed for
        // those and somewhere else, just the somewhere else.
        if !tagged_dest.is_empty() {
            tagged_dest.retain(|d| !not_for_cars(d));
            if tagged_dest.is_empty() {
                continue;
            }
        }
        // The freeway's own route isn't a destination.
        let own_route = |r: &Route| r.kind == key.0 && r.number == key.1;
        // A crossover to the other carriageway, and nothing else.
        if reached.freeway
            && !reached.routes.is_empty()
            && reached.routes.iter().all(own_route)
            && !reached.public
            && reached.area.is_none()
            && tagged_dest.is_empty()
        {
            continue;
        }
        let mut exit_routes: Vec<Route> = if tagged_refs.is_empty() { reached.routes.clone() } else { tagged_refs };
        exit_routes.retain(|r| !own_route(r));
        routes::order(&mut exit_routes);
        exit_routes.truncate(3);

        // A rest area or the like it reaches, and what it says of it.
        let area = reached.area.filter(|_| !reached.freeway).map(|a| &ctx.areas[a]);
        let area_text = |a: &Area| {
            if !a.name.is_empty() {
                return a.name.clone();
            }
            match a.kind {
                EXIT_SERVICES => "Services",
                EXIT_WELCOME_CENTER => "Welcome Center",
                _ => "Rest Area",
            }
            .to_owned()
        };
        // Where else it goes: signed destinations that aren't the area, the
        // junction's name, or the roads it reaches.
        let names_area = |d: &str| signed_area_kind(d).is_some() || area.is_some_and(|a| !a.name.is_empty() && a.name == d);
        // An area signed for where nothing was mapped as one.
        let signed_area = tagged_dest
            .iter()
            .map(|d| d.as_str())
            .chain(jtags.and_then(|t| t.get("name")))
            .find_map(|d| signed_area_kind(d).map(|k| (k, d.to_owned())))
            .filter(|_| area.is_none() && !reached.freeway);
        let signed: Vec<&str> = tagged_dest.iter().map(|d| d.as_str()).filter(|d| !names_area(d)).collect();
        let road_text = if !signed.is_empty() {
            signed[..signed.len().min(2)].join(" / ")
        } else if let Some(n) = jtags.and_then(|t| t.get("name")).filter(|n| !names_area(n)) {
            n.to_owned()
        } else {
            reached.names[..reached.names.len().min(2)].join(" / ")
        };
        let mut area_kind = 0u8;
        let mut area_name = String::new();
        let (kind, text) = if let Some(a) = area {
            // An interchange with a public road that also serves the area
            // (US 26 at Dwyer Junction): the interchange, the area with it.
            if reached.public && (!exit_routes.is_empty() || !road_text.is_empty()) {
                area_kind = a.kind;
                area_name = area_text(a);
                (EXIT_INTERCHANGE, road_text)
            } else {
                (a.kind, area_text(a))
            }
        } else if let Some((k, name)) = signed_area {
            if reached.public && (!exit_routes.is_empty() || !road_text.is_empty()) {
                area_kind = k;
                area_name = name;
                (EXIT_INTERCHANGE, road_text)
            } else {
                (k, name)
            }
        } else if reached.rejoined && !reached.public && !reached.freeway && junction.is_none() {
            (EXIT_PARKING_AREA, "Parking Area".to_owned())
        } else if reached.freeway && !reached.public {
            // Where it's signed for, else its own name.
            let text = if !tagged_dest.is_empty() {
                tagged_dest[..tagged_dest.len().min(2)].join(" / ")
            } else {
                jtags.and_then(|t| t.get("name")).unwrap_or_default().to_owned()
            };
            (EXIT_JUNCTION, text)
        } else {
            (EXIT_INTERCHANGE, road_text)
        };
        // Named for a weigh station or the like, wherever the name came from.
        if not_for_cars(&text) {
            continue;
        }
        // Nothing to tell a driver: no number, nowhere signed, no route.
        if number.is_empty() && text.is_empty() && exit_routes.is_empty() {
            continue;
        }
        // In the Latin alphabet: the junction's own where its name's the
        // text, else the places it names.
        let latin = jtags
            .filter(|t| t.get("name") == Some(text.as_str()))
            .and_then(|t| crate::romaji::own(&t, "name"))
            .or_else(|| ctx.romaji.latin(&text))
            .unwrap_or_default();
        out.latin.push(strings.add(&latin));
        // A stop at the area it serves: on the road through it nearest its
        // car lot (or middle); at a parking area found by its ramps alone,
        // where they reach farthest from the freeway.
        let on_road = |target: C| {
            let d = |w: &C| meters(*w, target);
            reached.walked.iter().filter(|w| d(w) < 250.0).min_by(|a, b| d(a).total_cmp(&d(b))).copied().unwrap_or(target)
        };
        let stop = if let Some(a) = area {
            Some(on_road(a.stop))
        } else if matches!(kind, EXIT_PARKING_AREA | EXIT_REST_AREA | EXIT_SERVICES | EXIT_WELCOME_CENTER) {
            // The carriageway near the exit, either way.
            let near: Vec<C> = pts.iter().zip(&along).filter(|(_, a)| (**a - along[i]).abs() < 4000.0).map(|(c, _)| *c).collect();
            let off = |w: &C| near.windows(2).map(|s| to_segment(*w, s[0], s[1])).fold(f64::MAX, f64::min);
            // The middle of those nearly the farthest: an aisle's middle.
            let far = reached.walked.iter().map(off).fold(0.0, f64::max);
            let farthest: Vec<C> = reached.walked.iter().filter(|w| off(w) >= far - 10.0).copied().collect();
            farthest.get(farthest.len() / 2).copied()
        } else {
            None
        };
        out.stops.push(stop.unwrap_or(NO_STOP));
        out.exits.push(Exit {
            along: along[i] as f32,
            coord: p,
            kind,
            area: area_kind,
            closed: closed as u8,
            _pad: 0,
            number: strings.add(&number),
            text: strings.add(&text),
            routes: strings.add(&encode_routes(&exit_routes)),
            area_name: strings.add(&area_name),
        });
    }

    // The line, simplified to a few metres, for matching a position to it.
    let first_point = out.points.len() as u32;
    let mut keep = vec![false; pts.len()];
    keep[0] = true;
    *keep.last_mut().unwrap() = true;
    let mut stack = vec![(0usize, pts.len() - 1)];
    while let Some((s, e)) = stack.pop() {
        let (mut best, mut best_d) = (0, 5.0);
        for k in s + 1..e {
            // Distance from pts[k] to the chord, in metres.
            let ab = meters(pts[s], pts[e]).max(1e-6);
            let (ak, kb) = (meters(pts[s], pts[k]), meters(pts[k], pts[e]));
            let semi = (ab + ak + kb) * 0.5;
            let area = (semi * (semi - ab) * (semi - ak) * (semi - kb)).max(0.0).sqrt();
            let dist = 2.0 * area / ab;
            if dist > best_d {
                best = k;
                best_d = dist;
            }
        }
        if best != 0 {
            keep[best] = true;
            stack.push((s, best));
            stack.push((best, e));
        }
    }
    for (k, &p) in pts.iter().enumerate() {
        if keep[k] {
            out.points.push(CorridorPoint { coord: p, along: along[k] as f32 });
        }
    }
    out.regions.push(strings.add(&key.2));
    out.corridors.push(Corridor {
        kind: key.0,
        direction,
        _pad: 0,
        number: strings.add(&key.1),
        points: [first_point, out.points.len() as u32],
        exits: [first_exit, out.exits.len() as u32],
        length: length as f32,
    });
}

/// Print a corridor's exits, for checking against the real road.
pub fn print(data: &ExitData, filter: &str) {
    let s = |o: u32| string(&data.strings, o);
    for c in &data.corridors {
        let name = format!("{}{} {}", c.kind as char, s(c.number), c.direction as char);
        if !name.contains(filter) {
            continue;
        }
        println!("== {name}: {:.1} km, {} exits", c.length / 1000.0, c.exits[1] - c.exits[0]);
        for (i, e) in data.exits.iter().enumerate().take(c.exits[1] as usize).skip(c.exits[0] as usize) {
            let kind = ["exit", "JCT", "REST", "SVC", "PARK", "WELCOME"][e.kind as usize];
            let mut area = if e.area != 0 { format!("  [+{} {}]", ["exit", "JCT", "REST", "SVC", "PARK", "WELCOME"][e.area as usize], s(e.area_name)) } else { String::new() };
            if e.closed != 0 {
                area.push_str("  CLOSED");
            }
            if let Some(&l) = data.latin.get(i).filter(|&&l| l != 0) {
                area.push_str(&format!("  | {}", s(l)));
            }
            if let Some(&p) = data.stops.get(i).filter(|&&p| p != NO_STOP) {
                area.push_str(&format!("  stop {:.6},{:.6}", p[0] as f64 * 1e-7, p[1] as f64 * 1e-7));
            }
            println!(
                "  {:7.1} km  {:7} {:>6}  {:24} {}{area}",
                e.along / 1000.0,
                kind,
                s(e.number),
                s(e.routes),
                s(e.text)
            );
        }
    }
}
