//! Upcoming freeway exits: which corridor the vehicle is on, and what's
//! ahead along it.

use annaiki_format::archive::Archive;
use annaiki_format::conventions::Conventions;
use annaiki_format::exits::*;
use annaiki_format::signs::{Route, decode_routes};
use std::collections::HashMap;

/// An exit ahead, ready to list.
#[derive(Clone, Debug)]
pub struct Upcoming {
    pub kind: u8,
    pub number: String,
    pub text: String,
    pub routes: Vec<Route>,
    /// Metres ahead.
    pub distance: f32,
    /// A rest area or the like it also serves: its kind (0 for none) and
    /// name.
    pub area: u8,
    pub area_name: String,
    /// The route being followed leaves by it.
    pub taken: bool,
    /// Its ramps are closed.
    pub closed: bool,
    /// Its text in the Latin alphabet, where that's in another.
    pub text_latin: String,
    /// The conventions of the place it's in.
    pub conventions: annaiki_format::conventions::Conventions,
    /// Where a stop at the area it serves is.
    pub stop: Option<[i32; 2]>,
}

impl Upcoming {
    /// The area a stop here is at, as a search would have found it: its
    /// name and kind, at its stop.
    pub fn stop_place(&self) -> Option<annaiki_search::query::Hit> {
        use annaiki_search::category::CATEGORIES;
        let point = self.stop?;
        let (kind, name) = if self.area != 0 { (self.area, &self.area_name) } else { (self.kind, &self.text) };
        let key = match kind {
            EXIT_REST_AREA | EXIT_WELCOME_CENTER | EXIT_SERVICES => "rest_area",
            EXIT_PARKING_AREA => "parking",
            _ => return None,
        };
        let category = CATEGORIES.iter().position(|c| c.key == key).unwrap_or(0) as u16;
        let name = if name.is_empty() { crate::panel::area_name(kind).to_owned() } else { name.clone() };
        Some(annaiki_search::query::Hit {
            what: annaiki_search::query::What::Place,
            name,
            detail: String::new(),
            point,
            access: None,
            score: 1.0,
            number: None,
            category,
            meters: 0.0,
            seconds: None,
            detour: None,
            ahead: Some(self.distance as f64),
            energy: None,
            energy_added: None,
            rank: 0.0,
            address: String::new(),
            town: String::new(),
            hours: String::new(),
            ids: String::new(),
        })
    }
}

pub struct ExitIndex {
    corridors: Vec<Corridor>,
    points: Vec<CorridorPoint>,
    exits: Vec<Exit>,
    strings: Vec<u8>,
    /// Beside each exit, its text in the Latin alphabet (a string offset).
    latin: Vec<u32>,
    /// Beside each exit, where a stop at the area it serves is.
    stops: Vec<[i32; 2]>,
    /// Beside each corridor, its route's region (a string offset, 0 for
    /// none; none at all in older archives).
    regions: Vec<u32>,
    /// Grid cell → (corridor, segment start point).
    grid: HashMap<(i32, i32), Vec<(u32, u32)>>,
    /// The corridor matched last, kept while it still fits.
    current: Option<u32>,
}

/// About 1 km cells, in 1e-7 degrees.
const CELL: i32 = 100_000;

fn meters(a: [f64; 2], b: [f64; 2]) -> [f64; 2] {
    let lat = ((a[1] + b[1]) * 0.5).to_radians();
    [(b[0] - a[0]) * 111_320.0 * lat.cos(), (b[1] - a[1]) * 110_574.0]
}

fn deg(c: [i32; 2]) -> [f64; 2] {
    [c[0] as f64 * 1e-7, c[1] as f64 * 1e-7]
}

impl ExitIndex {
    pub fn load(archive: &Archive) -> Self {
        let corridors: Vec<Corridor> = bytemuck::pod_collect_to_vec(archive.section("corridor"));
        let points: Vec<CorridorPoint> = bytemuck::pod_collect_to_vec(archive.section("cpoints"));
        let exits: Vec<Exit> = bytemuck::pod_collect_to_vec(archive.section("exits"));
        let strings = archive.section("exitstr").to_vec();
        let latin: Vec<u32> = bytemuck::pod_collect_to_vec(archive.section("exitlat"));
        let stops: Vec<[i32; 2]> = bytemuck::pod_collect_to_vec(archive.section("exitstop"));
        let regions: Vec<u32> = bytemuck::pod_collect_to_vec(archive.section("exitrgn"));
        let mut grid: HashMap<(i32, i32), Vec<(u32, u32)>> = HashMap::new();
        for (ci, c) in corridors.iter().enumerate() {
            for p in c.points[0]..c.points[1].saturating_sub(1) {
                let (a, b) = (points[p as usize].coord, points[p as usize + 1].coord);
                let (x0, x1) = (a[0].min(b[0]).div_euclid(CELL), a[0].max(b[0]).div_euclid(CELL));
                let (y0, y1) = (a[1].min(b[1]).div_euclid(CELL), a[1].max(b[1]).div_euclid(CELL));
                for x in x0..=x1 {
                    for y in y0..=y1 {
                        grid.entry((x, y)).or_default().push((ci as u32, p));
                    }
                }
            }
        }
        ExitIndex { corridors, points, exits, strings, latin, stops, regions, grid, current: None }
    }

    fn string(&self, offset: u32) -> &str {
        string(&self.strings, offset)
    }

    /// The corridor named like "I96 E" (kind letter, number, direction).
    pub fn find(&self, name: &str) -> Option<u32> {
        self.corridors
            .iter()
            .enumerate()
            .filter(|(_, c)| format!("{}{} {}", c.kind as char, self.string(c.number), c.direction as char) == name)
            .max_by(|a, b| a.1.length.total_cmp(&b.1.length))
            .map(|(i, _)| i as u32)
    }

    pub fn length(&self, corridor: u32) -> f32 {
        self.corridors[corridor as usize].length
    }

    /// Where along a corridor `along` metres is, and the heading there
    /// (radians clockwise from north, looking `ahead` metres on).
    pub fn position(&self, corridor: u32, along: f32, ahead: f32) -> ([f64; 2], f64) {
        let c = &self.corridors[corridor as usize];
        let pts = &self.points[c.points[0] as usize..c.points[1] as usize];
        let at = |d: f32| -> [f64; 2] {
            let i = pts.partition_point(|p| p.along <= d).clamp(1, pts.len() - 1) - 1;
            let (a, b) = (&pts[i], &pts[i + 1]);
            let t = ((d - a.along) / (b.along - a.along).max(1e-3)).clamp(0.0, 1.0) as f64;
            let (pa, pb) = (deg(a.coord), deg(b.coord));
            [pa[0] + (pb[0] - pa[0]) * t, pa[1] + (pb[1] - pa[1]) * t]
        };
        let here = at(along);
        let v = meters(here, at(along + ahead));
        (here, v[0].atan2(v[1]))
    }

    /// The corridor and distance along it of a position (lon, lat) heading
    /// `heading`: the nearest segment within 80 m running within 60° of the
    /// heading, the current corridor winning near-ties so parallel
    /// carriageways don't trade places.
    pub fn locate(&mut self, lonlat: [f64; 2], heading: f64) -> Option<(u32, f32)> {
        let c = [(lonlat[0] * 1e7) as i32, (lonlat[1] * 1e7) as i32];
        let (cx, cy) = (c[0].div_euclid(CELL), c[1].div_euclid(CELL));
        let mut best: Option<(f64, u32, f32)> = None;
        for dx in -1..=1 {
            for dy in -1..=1 {
                let Some(segs) = self.grid.get(&(cx + dx, cy + dy)) else { continue };
                for &(ci, p) in segs {
                    let (a, b) = (&self.points[p as usize], &self.points[p as usize + 1]);
                    let ab = meters(deg(a.coord), deg(b.coord));
                    let ap = meters(deg(a.coord), lonlat);
                    let len2 = ab[0] * ab[0] + ab[1] * ab[1];
                    if len2 <= 0.0 {
                        continue;
                    }
                    let t = ((ap[0] * ab[0] + ap[1] * ab[1]) / len2).clamp(0.0, 1.0);
                    let d = ((ap[0] - ab[0] * t).powi(2) + (ap[1] - ab[1] * t).powi(2)).sqrt();
                    let mut turn = (ab[0].atan2(ab[1]) - heading).abs() % std::f64::consts::TAU;
                    if turn > std::f64::consts::PI {
                        turn = std::f64::consts::TAU - turn;
                    }
                    if d > 80.0 || turn > 1.05 {
                        continue;
                    }
                    let score = d - if self.current == Some(ci) { 25.0 } else { 0.0 };
                    if best.is_none_or(|b| score < b.0) {
                        best = Some((score, ci, a.along + (b.along - a.along) * t as f32));
                    }
                }
            }
        }
        self.current = best.map(|b| b.1);
        best.map(|b| (b.1, b.2))
    }

    /// Every corridor running along the one located, here: concurrent
    /// routes sharing the carriageway, most significant first.
    pub fn concurrent(&self, corridor: u32, along: f32) -> Vec<(Route, u8)> {
        let (here, heading) = self.position(corridor, along, 50.0);
        let c = [(here[0] * 1e7) as i32, (here[1] * 1e7) as i32];
        let mut out: Vec<(Route, u8)> = vec![self.corridor_route(corridor)];
        let Some(segs) = self.grid.get(&(c[0].div_euclid(CELL), c[1].div_euclid(CELL))) else { return out };
        for &(ci, p) in segs {
            if ci == corridor || out.iter().any(|r| r.0 == self.corridor_route(ci).0) {
                continue;
            }
            let (a, b) = (&self.points[p as usize], &self.points[p as usize + 1]);
            let ab = meters(deg(a.coord), deg(b.coord));
            let ap = meters(deg(a.coord), here);
            let len2 = ab[0] * ab[0] + ab[1] * ab[1];
            if len2 <= 0.0 {
                continue;
            }
            let t = ((ap[0] * ab[0] + ap[1] * ab[1]) / len2).clamp(0.0, 1.0);
            let d = ((ap[0] - ab[0] * t).powi(2) + (ap[1] - ab[1] * t).powi(2)).sqrt();
            let mut turn = (ab[0].atan2(ab[1]) - heading).abs() % std::f64::consts::TAU;
            if turn > std::f64::consts::PI {
                turn = std::f64::consts::TAU - turn;
            }
            if d < 12.0 && turn < 0.5 {
                out.push(self.corridor_route(ci));
            }
        }
        out.sort_by_key(|r| (r.0.kind != b'I', r.0.number.len(), r.0.number.clone()));
        out
    }

    /// The route the vehicle is on and its direction, as "I 96 E".
    pub fn corridor_route(&self, corridor: u32) -> (Route, u8) {
        let c = &self.corridors[corridor as usize];
        let county = self.regions.get(corridor as usize).map_or("", |&o| self.string(o)).to_owned();
        (Route { kind: c.kind, number: self.string(c.number).to_owned(), county, direction: 0 }, c.direction)
    }

    /// Exits ahead of `along` on a corridor, nearest first: signed as its
    /// route's country signs, or for a road known only by name or a state's
    /// route, as the place it's in (`place`, by coordinate) does.
    pub fn ahead(&self, corridor: u32, along: f32, max: usize, place: impl Fn([i32; 2]) -> Option<Conventions>) -> Vec<Upcoming> {
        let c = &self.corridors[corridor as usize];
        let exits = &self.exits[c.exits[0] as usize..c.exits[1] as usize];
        let first = exits.partition_point(|e| e.along < along - 20.0);
        let by_kind = annaiki_format::conventions::of_route_kind(c.kind);
        let conventions = match exits.get(first).or(exits.last()) {
            // A road known by name, or a state's route (Puerto Rico's signs
            // give kilometers), as its place signs.
            Some(e) if c.kind == annaiki_format::signs::SHIELD_NAMED || annaiki_format::signs::regional(c.kind) => place(e.coord).unwrap_or(by_kind),
            _ => by_kind,
        };
        let latin = |i: usize| self.latin.get(c.exits[0] as usize + i).map_or(String::new(), |&l| self.string(l).to_owned());
        exits
            .iter()
            .enumerate()
            .skip(first)
            .take(max)
            .map(|(i, e)| Upcoming {
                kind: e.kind,
                number: self.string(e.number).to_owned(),
                text: self.string(e.text).to_owned(),
                text_latin: latin(i),
                conventions,
                routes: decode_routes(self.string(e.routes)).into_iter().filter(|r| !r.number.is_empty()).collect(),
                distance: (e.along - along).max(0.0),
                area: e.area,
                area_name: self.string(e.area_name).to_owned(),
                taken: false,
                closed: e.closed != 0,
                stop: self.stops.get(c.exits[0] as usize + i).copied().filter(|&s| s != NO_STOP),
            })
            .collect()
    }
}
