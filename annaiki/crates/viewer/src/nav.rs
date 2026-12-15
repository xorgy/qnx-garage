//! Navigation: routes planned on the routing file beside the archive, and
//! followed.

use annaiki_format::conventions::Conventions;
use crate::exits::Upcoming;
use annaiki_format::exits::string;
use annaiki_format::signs::{Route as Shield, decode_routes};
use annaiki_route::energy::{self, Vehicle};
use annaiki_route::file::{EDGE_LIMITED_ACCESS, EDGE_LINK, Routing};
use annaiki_route::guidance::{Guide, Passed, Step};
use annaiki_route::metric::{Metric, Preferences};
use annaiki_route::overlay::{self, Weights};
use annaiki_route::plan::{self, Route, meters};
use annaiki_route::query::Query;
use annaiki_search::file::SearchFile;
use annaiki_search::query::{Around, Hit, Request, Searcher};
use std::path::Path;
use std::sync::Arc;
use std::sync::mpsc::{Receiver, Sender, channel};

/// Further off the route than this, the vehicle has left it...
const OFF_ROUTE: f64 = 60.0;
/// ...once it's been off this long: a receiver's noise in a city's canyons
/// isn't a wrong turn.
const OFF_ROUTE_SECONDS: f64 = 3.0;
/// Further along the route than a fix can carry the vehicle, metres, and
/// what each metre beyond costs a match, as metres off the route.
const JUMP: f64 = 50.0;
const JUMP_COST: f64 = 0.03;
/// A route's exits passed within this many metres of a place on it say
/// which way it's signed there.
const PASSED_NEAR: f64 = 8000.0;
/// A ramp longer than this, metres, isn't taken as joining the freeway at
/// its end.
const RAMP_REACH: f64 = 3000.0;

/// Where a route goes: a position, or what to search for.
#[derive(Clone, Debug)]
pub enum Destination {
    At([f64; 2]),
    Find(String),
}

impl Destination {
    /// "lon,lat", or else words to look for.
    pub fn parse(s: &str) -> Self {
        let ll: Option<Vec<f64>> = s.split(',').map(|p| p.trim().parse().ok()).collect();
        match ll.as_deref() {
            Some(&[lon, lat]) => Destination::At([lon, lat]),
            _ => Destination::Find(s.to_owned()),
        }
    }
}

pub struct Nav {
    pub g: &'static Routing<'static>,
    /// The search file beside the routing file, built against it.
    pub search: Option<&'static SearchFile<'static>>,
    guide: Guide<'static, 'static>,
    pub prefs: Preferences,
    weights: Option<(Preferences, Arc<Weights<'static>>)>,
    query: Query,
    /// The leg being driven: to the next stop, or the destination.
    pub route: Option<Planned>,
    /// The legs after it, stop by stop.
    pub legs: Vec<Planned>,
    /// Since when the vehicle's been off the route.
    off_since: Option<std::time::Instant>,
    /// Names, destinations and exits' texts in the Latin alphabet, for
    /// signs that give both: gathered when first wanted, whether they have
    /// been, and whether they've been drawn since.
    latin: Arc<std::sync::OnceLock<std::collections::HashMap<String, &'static str>>>,
    latin_wanted: std::sync::atomic::AtomicBool,
    latin_drawn: bool,
    /// The car, as its energy goes, and how much it has now, J.
    pub vehicle: Vehicle,
    pub level: f64,
    /// The air outside, °C, as the car reads it; else the climate's.
    pub outside: Option<f64>,
    /// Where the car was last followed.
    at: Option<[f64; 2]>,
    pub(crate) advisor: crate::advice::Advisor,
    /// Work otherwise done off the main thread (advice) done here and now,
    /// for screenshots.
    pub inline: bool,
}

/// A route being followed.
pub struct Planned {
    /// Which leg this is: a new one for every plan.
    pub id: u64,
    pub route: Route,
    pub steps: Vec<Step>,
    pub passed: Vec<Passed>,
    /// Metres along the route the vehicle has got to.
    pub progress: f64,
    pub destination: [f64; 2],
    /// Where on its road the destination is.
    pub target: Option<plan::Snap>,
    /// What it's called.
    pub name: String,
    /// Planned for the vehicle having left the route before it.
    pub rerouted: bool,
    /// Energy the car draws along it, J, summed to each segment's end.
    pub energy: Vec<f64>,
    /// A stop to charge or fill up at.
    pub refuel: bool,
}

impl Planned {
    /// Seconds still to drive on this leg, by the share of it left.
    pub fn seconds_left(&self) -> f64 {
        let m = self.route.meters.max(1.0);
        self.route.seconds * (1.0 - self.progress / m).clamp(0.0, 1.0)
    }

    pub fn meters_left(&self) -> f64 {
        (self.route.meters - self.progress).max(0.0)
    }

    /// Within a few car lengths of its end.
    pub fn arrived(&self) -> bool {
        self.meters_left() < 40.0
    }

    /// Energy still to draw on this leg, J.
    pub fn energy_left(&self) -> f64 {
        self.energy_total() - energy::at(&self.route, &self.energy, self.progress)
    }

    pub fn energy_total(&self) -> f64 {
        self.energy.last().copied().unwrap_or(0.0)
    }

    /// Where it goes, to plan to again.
    pub fn stop(&self) -> Stop {
        Stop { destination: self.destination, target: self.target, name: self.name.clone(), refuel: self.refuel }
    }
}

/// A place a trip goes to: a stop on the way, or where it ends.
#[derive(Clone, Debug)]
pub struct Stop {
    pub destination: [f64; 2],
    pub target: Option<plan::Snap>,
    pub name: String,
    pub refuel: bool,
}

/// A trip's stop (or its end), as it's coming up.
#[derive(Clone, Debug)]
pub struct Waypoint {
    pub name: String,
    /// Seconds from now until it's reached, and metres.
    pub seconds: f64,
    pub meters: f64,
    /// How full the car is reaching it, a share of capacity.
    pub level: f64,
    /// It's to charge or fill up at: how long that takes, and to what.
    pub refuel: Option<(f64, f64)>,
}

/// A trip under way, summed over its legs.
pub struct TripSummary {
    pub seconds: f64,
    pub meters: f64,
    pub destination: String,
    pub stops: Vec<String>,
    pub arriving: bool,
    pub arriving_at: String,
    /// Each stop and the end, in order.
    pub waypoints: Vec<Waypoint>,
}

/// Where a search off the main thread looks: as [`Around`], owned.
#[derive(Clone)]
pub enum Where {
    Car { at: [f64; 2], heading: Option<f64> },
    Point { at: [f64; 2], car: Option<([f64; 2], Option<f64>)> },
    Route { route: Arc<Route>, progress: f64 },
}

struct Job {
    generation: u64,
    text: String,
    at: Where,
    prefs: Preferences,
    weights: Arc<Weights<'static>>,
    vehicle: Vehicle,
}

/// A search where `at` says, each place found with the energy it takes to
/// reach from the car.
pub(crate) fn run_search(file: &SearchFile, g: &Routing, weights: &Weights, prefs: Preferences, vehicle: &Vehicle, text: &str, at: &Where) -> Vec<Hit> {
    let around = match at {
        Where::Car { at, heading } => Around::Car { at: e7(*at), heading: *heading },
        Where::Point { at, car } => Around::Point { at: e7(*at), car: car.map(|(c, h)| (e7(c), h)) },
        Where::Route { route, progress } => Around::Route { route, progress: *progress, horizon: 3600.0, detour: 600.0 },
    };
    let mut hits = Searcher::new(file, g).search(&Request { text, around, limit: 12, prefs, weights: Some(weights) }).0;
    reach(g, weights, prefs, vehicle, at, &mut hits);
    hits
}

/// Past where a stop leaves the route, how far on it's taken to rejoin
/// it, metres: what it adds is reckoned to there.
const REJOIN: f64 = 5000.0;

/// The energy each hit takes to drive to from the car, and along a route
/// what a stop there adds: the way there, and on from it to the route a
/// little further along, less what the route would have taken.
pub(crate) fn reach(g: &Routing, weights: &Weights, prefs: Preferences, vehicle: &Vehicle, at: &Where, hits: &mut [Hit]) {
    let start = match at {
        Where::Car { at, heading } => plan::snap(g, e7(*at), *heading).map(|s| (s, *heading)),
        Where::Point { car: Some((c, h)), .. } => plan::snap(g, e7(*c), *h).map(|s| (s, *h)),
        Where::Point { car: None, .. } => None,
        Where::Route { route, progress } => on_route(g, route, *progress).map(|s| (s, Some(route.at(*progress).1))),
    };
    let Some((from, heading)) = start else { return };
    let along = match at {
        Where::Route { route, progress } => Some((route, *progress, energy::along(g, route, vehicle))),
        _ => None,
    };
    let mut q = Query::default();
    let drawn = |r: &Route| energy::along(g, r, vehicle).last().copied().unwrap_or(0.0);
    for h in hits.iter_mut() {
        if !matches!(h.what, annaiki_search::query::What::Place | annaiki_search::query::What::Address) {
            continue;
        }
        let to = match h.access {
            Some(a) => plan::snap_at(g, a.edge, a.fraction as f64, a.side, h.point),
            None => match plan::snap_destination(g, h.point) {
                Some(s) => s,
                None => continue,
            },
        };
        let Some(there) = plan::plan(g, weights, prefs, from, heading, to, &mut q) else { continue };
        let there = drawn(&there);
        h.energy = Some(there);
        if let (Some((route, progress, sums)), Some(ahead)) = (&along, h.ahead) {
            let rejoin = (progress + ahead + REJOIN).min(route.meters);
            if let Some(back) = on_route(g, route, rejoin).and_then(|b| plan::plan(g, weights, prefs, to, None, b, &mut q)) {
                let kept = energy::at(route, sums, rejoin) - energy::at(route, sums, *progress);
                h.energy_added = Some((there + drawn(&back) - kept).max(0.0));
            }
        }
    }
}

/// Searches on a thread of their own, so typing never holds a frame up;
/// a new one supersedes any not yet started.
pub struct Finder {
    jobs: Sender<Job>,
    results: Receiver<(u64, Vec<Hit>)>,
}

impl Finder {
    pub fn poll(&self) -> Vec<(u64, Vec<Hit>)> {
        self.results.try_iter().collect()
    }
}

/// The position `d` metres along a route, on its road, facing the way
/// the route goes.
pub(crate) fn on_route(g: &Routing, r: &Route, d: f64) -> Option<plan::Snap> {
    let i = r.segment_at(d);
    let s = *r.segments.get(i)?;
    let (e, back) = g.segment_edge(s);
    let length = g.edges[e as usize].length as f64;
    let begins = if i == 0 { 0.0 } else { r.segment_end[i - 1] };
    let first = if i == 0 { r.start } else { 0.0 };
    let share = if length > 0.0 { (first + (d - begins) / length).clamp(0.0, 1.0) } else { 0.0 };
    let (point, heading) = r.at(d);
    Some(plan::Snap {
        edge: e,
        fraction: if back { 1.0 - share } else { share },
        point,
        distance: 0.0,
        bearing: if back { (heading + 180.0) % 360.0 } else { heading },
        side: 0,
    })
}

/// Names voice input leans toward, and how far along the route (and how
/// often) they're looked for, metres.
const NAMES: usize = 2000;
const NAMES_AHEAD: f64 = 60_000.0;
const NAMES_EVERY: f64 = 5_000.0;

fn e7(ll: [f64; 2]) -> [i32; 2] {
    [(ll[0] * 1e7).round() as i32, (ll[1] * 1e7).round() as i32]
}

pub fn degrees(c: [i32; 2]) -> [f64; 2] {
    [c[0] as f64 * 1e-7, c[1] as f64 * 1e-7]
}

impl Nav {
    /// The car in the air outside now: as read, or as the climate has it
    /// where the car is (or the route starts) at this time of year and day.
    pub fn car(&self) -> Vehicle {
        let celsius = self.outside.unwrap_or_else(|| {
            let at = self.at.or_else(|| self.route.as_ref().map(|p| degrees(p.route.at(p.progress).0))).unwrap_or([0.0, 45.0]);
            let secs = std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).map_or(0.0, |d| d.as_secs_f64());
            let days = secs / 86_400.0;
            let day = ((days / 365.2425).fract()) * 365.2425;
            let hour = ((days.fract() * 24.0) + at[0] / 15.0).rem_euclid(24.0);
            energy::climate(at[1], day, hour)
        });
        self.vehicle.in_weather(celsius)
    }

    /// Open a routing file; it's mapped for the program's life.
    pub fn open(path: &Path) -> std::io::Result<Self> {
        let file = std::fs::File::open(path)?;
        let map: &'static annaiki_pager::FileMap = Box::leak(Box::new(annaiki_pager::FileMap::open(&file)?));
        let g: &'static Routing<'static> = Box::leak(Box::new(Routing::new(map)?));
        let search = Self::open_search(&path.with_extension("aks"), g);
        Ok(Nav { g, search, guide: Guide::new(g), prefs: Preferences::default(), weights: None, query: Query::default(), route: None, legs: Vec::new(), off_since: None, latin: Default::default(), latin_wanted: Default::default(), latin_drawn: false, vehicle: Vehicle::default(), level: Vehicle::default().capacity, outside: None, at: None, advisor: Default::default(), inline: false })
    }

    /// A search file, if there is one and it was built against `g`.
    fn open_search(path: &Path, g: &Routing) -> Option<&'static SearchFile<'static>> {
        let say = |e: std::io::Error| eprintln!("{}: {e}: no search", path.display());
        let file = std::fs::File::open(path).map_err(say).ok()?;
        let map: &'static annaiki_pager::FileMap = Box::leak(Box::new(annaiki_pager::FileMap::open(&file).map_err(say).ok()?));
        let f = SearchFile::new(map).map_err(say).ok()?;
        if !f.matches(g) {
            eprintln!("{}: built against another routing file; not searching", path.display());
            return None;
        }
        Some(Box::leak(Box::new(f)))
    }

    /// The overlay's weights for the preferences set, customized if they
    /// aren't precomputed.
    pub(crate) fn weights(&mut self) -> Arc<Weights<'static>> {
        let (g, prefs) = (self.g, self.prefs);
        if self.weights.as_ref().is_none_or(|w| w.0 != prefs) {
            let t = std::time::Instant::now();
            let w = annaiki_route::metric::precomputed(prefs)
                .and_then(|k| Weights::precomputed(g, k))
                .unwrap_or_else(|| overlay::customize(g, &Metric::new(g, prefs)));
            eprintln!("route weights for {prefs:?} in {:.1?}", t.elapsed());
            self.weights = Some((prefs, Arc::new(w)));
        }
        self.weights.as_ref().unwrap().1.clone()
    }

    /// A searcher on a thread of its own, if there's a search file.
    pub fn finder(&self) -> Option<Finder> {
        let file = self.search?;
        let g = self.g;
        let (jobs, take) = channel::<Job>();
        let (give, results) = channel();
        std::thread::Builder::new()
            .name("search".into())
            .spawn(move || {
                while let Ok(mut job) = take.recv() {
                    // Only the latest of what's waiting.
                    while let Ok(newer) = take.try_recv() {
                        job = newer;
                    }
                    // A search that fails mustn't take searching with it.
                    let hits = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| run_search(file, g, &job.weights, job.prefs, &job.vehicle, &job.text, &job.at)))
                        .unwrap_or_else(|_| {
                            eprintln!("search {:?} failed", job.text);
                            Vec::new()
                        });
                    if give.send((job.generation, hits)).is_err() {
                        break;
                    }
                }
            })
            .ok()?;
        Some(Finder { jobs, results })
    }

    /// A search, here and now.
    pub fn search_now(&mut self, text: &str, at: Where) -> Vec<Hit> {
        let Some(file) = self.search else { return Vec::new() };
        let weights = self.weights();
        run_search(file, self.g, &weights, self.prefs, &self.car(), text, &at)
    }

    /// Ask a finder for a search.
    pub fn ask(&mut self, finder: &Finder, generation: u64, text: String, at: Where) {
        let weights = self.weights();
        let _ = finder.jobs.send(Job { generation, text, at, prefs: self.prefs, weights, vehicle: self.car() });
    }

    /// The route being driven, to search along.
    /// The names someone here might say, looked up when called: places,
    /// streets and localities around `here`, and along the next hour or so
    /// of the route, if there is one.
    pub fn names_around(&self, here: [f64; 2]) -> impl FnOnce() -> Vec<String> + Send + 'static {
        let search = self.search;
        let mut points = vec![e7(here)];
        if let Some(p) = &self.route {
            let ahead = p.route.meters.min(p.progress + NAMES_AHEAD);
            points.extend((1..).map(|i| p.progress + i as f64 * NAMES_EVERY).take_while(|&d| d <= ahead).map(|d| p.route.at(d).0));
        }
        move || search.map_or_else(Vec::new, |s| s.names_near(&points, NAMES))
    }

    pub fn route_arc(&self) -> Option<(Arc<Route>, f64)> {
        self.route.as_ref().map(|p| (Arc::new(p.route.clone()), p.progress))
    }

    /// The trip under way, if one is.
    pub fn trip(&self) -> Option<TripSummary> {
        let p = self.route.as_ref()?;
        let last = self.legs.last().unwrap_or(p);
        let mut stops: Vec<String> = Vec::new();
        if !self.legs.is_empty() {
            stops.push(p.name.clone());
            stops.extend(self.legs[..self.legs.len() - 1].iter().map(|l| l.name.clone()));
        }
        let waypoints = self.waypoints();
        let end = waypoints.last();
        Some(TripSummary {
            seconds: end.map_or(0.0, |w| w.seconds),
            meters: end.map_or(0.0, |w| w.meters),
            destination: last.name.clone(),
            stops,
            arriving: p.arrived(),
            arriving_at: p.name.clone(),
            waypoints,
        })
    }

    /// The trip's stops and its end, each with when it's reached and how
    /// full the car is then: charging or filling up at a stop takes time
    /// and brings the level up for the legs after it.
    pub fn waypoints(&self) -> Vec<Waypoint> {
        let Some(p) = &self.route else { return Vec::new() };
        let v = &self.vehicle;
        let capacity = v.capacity.max(1.0);
        let (mut seconds, mut meters, mut level) = (0.0, 0.0, self.level / capacity);
        let mut out: Vec<Waypoint> = Vec::new();
        for (i, leg) in std::iter::once(p).chain(&self.legs).enumerate() {
            if let Some(w) = out.last()
                && let Some((dwell, to)) = w.refuel
            {
                seconds += dwell;
                level = to;
            }
            let (s, m, e) = if i == 0 { (leg.seconds_left(), leg.meters_left(), leg.energy_left()) } else { (leg.route.seconds, leg.route.meters, leg.energy_total()) };
            seconds += s;
            meters += m;
            level -= e / capacity;
            let refuel = (leg.refuel && i < self.legs.len()).then(|| {
                let to = v.refueled(level);
                (v.refuel_seconds(level, to), to)
            });
            out.push(Waypoint { name: leg.name.clone(), seconds, meters, level, refuel });
        }
        out
    }

    /// The trip's stops and its end, in order.
    pub fn stops(&self) -> Vec<Stop> {
        self.route.iter().chain(&self.legs).map(Planned::stop).collect()
    }

    /// The trip planned anew through `stops`, in order, from where the car
    /// is: none of it changed if any leg can't be planned.
    pub fn arrange(&mut self, from: [f64; 2], heading: Option<f64>, stops: &[Stop]) -> bool {
        if stops.is_empty() {
            self.end();
            return true;
        }
        let mut legs = Vec::with_capacity(stops.len());
        for (i, s) in stops.iter().enumerate() {
            let Some(to) = s.target.or_else(|| plan::snap_destination(self.g, e7(s.destination))) else { return false };
            let leg = if i == 0 { self.leg(from, heading, to, s.destination, s.name.clone()) } else { self.leg(stops[i - 1].destination, None, to, s.destination, s.name.clone()) };
            let Some(mut leg) = leg else { return false };
            leg.refuel = s.refuel;
            legs.push(leg);
        }
        self.route = Some(legs.remove(0));
        self.legs = legs;
        true
    }

    /// Whether a stop at a search's result is to charge or fill up: a
    /// charger for an electric car, a filling station for another.
    pub fn refuels(&self, h: &Hit) -> bool {
        let keys: &[&str] = if self.vehicle.electric() { &["charging", "fast_charging"] } else { &["fuel"] };
        h.what == annaiki_search::query::What::Place && annaiki_search::category::CATEGORIES.get(h.category as usize).is_some_and(|c| keys.contains(&c.key))
    }

    /// Go to a search's result: the trip there replaces any other.
    pub fn go_to(&mut self, from: [f64; 2], heading: Option<f64>, h: &Hit) -> bool {
        let Some(to) = self.snap_hit(h) else { return false };
        let Some(mut leg) = self.leg(from, heading, to, degrees(h.point), h.name.clone()) else { return false };
        leg.refuel = self.refuels(h);
        self.route = Some(leg);
        self.legs.clear();
        true
    }

    /// Stop at a search's result on the way: a leg there, then one on to
    /// where this leg was going.
    pub fn add_stop(&mut self, from: [f64; 2], heading: Option<f64>, h: &Hit) -> bool {
        let Some(current) = self.route.take() else { return self.go_to(from, heading, h) };
        let Some(stop) = self.snap_hit(h) else {
            self.route = Some(current);
            return false;
        };
        let next = current.target.or_else(|| plan::snap_destination(self.g, e7(current.destination)));
        let first = self.leg(from, heading, stop, degrees(h.point), h.name.clone());
        let then = next.and_then(|n| self.leg(degrees(h.point), None, n, current.destination, current.name.clone()));
        match (first, then) {
            (Some(mut a), Some(mut b)) => {
                a.refuel = self.refuels(h);
                b.refuel = current.refuel;
                self.route = Some(a);
                self.legs.insert(0, b);
                true
            }
            _ => {
                self.route = Some(current);
                false
            }
        }
    }

    /// The route from `from` to a search's result, planned on a thread of
    /// its own (or here and now, `inline`): what a place's card proposes.
    pub fn propose(&mut self, from: [f64; 2], heading: Option<f64>, h: &Hit, inline: bool) -> Option<Receiver<Option<Route>>> {
        let to = self.snap_hit(h)?;
        let (start, heading) = self.start(from, heading)?;
        let (g, prefs, weights) = (self.g, self.prefs, self.weights());
        let (give, take) = channel();
        let work = move || {
            let route = plan::plan(g, &weights, prefs, start, heading, to, &mut Query::default());
            let _ = give.send(route);
        };
        if inline {
            work();
        } else {
            std::thread::Builder::new().name("propose".into()).spawn(work).ok()?;
        }
        Some(take)
    }

    /// On from a stop reached: the next leg, from where the car is now.
    pub fn continue_trip(&mut self, from: [f64; 2], heading: Option<f64>) -> bool {
        if self.legs.is_empty() {
            self.end();
            return false;
        }
        // Leaving a stop to charge or fill up, the car has.
        if self.route.as_ref().is_some_and(|p| p.refuel && p.arrived()) {
            let v = &self.vehicle;
            self.level = v.refueled(self.level / v.capacity) * v.capacity;
        }
        let next = self.legs.remove(0);
        let to = next.target.or_else(|| plan::snap_destination(self.g, e7(next.destination)));
        match to.and_then(|t| self.leg(from, heading, t, next.destination, next.name.clone())) {
            Some(mut leg) => {
                leg.refuel = next.refuel;
                self.route = Some(leg);
            }
            None => self.route = Some(next),
        }
        true
    }

    pub fn end(&mut self) {
        self.route = None;
        self.legs.clear();
    }

    pub(crate) fn snap_hit(&self, h: &Hit) -> Option<plan::Snap> {
        match h.access {
            Some(a) => Some(plan::snap_at(self.g, a.edge, a.fraction as f64, a.side, h.point)),
            None => plan::snap_destination(self.g, h.point),
        }
    }

    /// Search: along the route being followed, if there is one; else near
    /// the vehicle (at `near`, heading degrees), or around the view.
    pub fn find(&mut self, text: &str, near: Option<([f64; 2], Option<f64>)>, view: Option<[f64; 2]>, limit: usize) -> Vec<Hit> {
        let Some(file) = self.search else {
            eprintln!("no search file beside the routing file");
            return Vec::new();
        };
        let (g, prefs) = (self.g, self.prefs);
        self.weights();
        let weights = self.weights();
        let weights = &*weights;
        let around = match (&self.route, near) {
            (Some(p), _) => Around::Route { route: &p.route, progress: p.progress, horizon: 3600.0, detour: 600.0 },
            (None, Some((at, heading))) => Around::Car { at: e7(at), heading },
            (None, None) => Around::View(view.map(e7)),
        };
        let t = std::time::Instant::now();
        let (hits, _) = Searcher::new(file, g).search(&Request { text, around, limit, prefs, weights: Some(weights) });
        eprintln!("search {text:?}: {} results in {:.1?}", hits.len(), t.elapsed());
        hits
    }

    /// Plan from `from` (heading `heading`, degrees, if known) to a
    /// destination: a position, or the best match for words, near `from`.
    pub fn plan_to(&mut self, from: [f64; 2], heading: Option<f64>, to: &Destination) -> bool {
        match to {
            Destination::At(ll) => self.plan(from, heading, *ll),
            Destination::Find(text) => {
                // Near the start, not along a route it replaces.
                let old = self.route.take();
                let hits = self.find(text, Some((from, heading)), None, 1);
                let Some(h) = hits.into_iter().next() else {
                    eprintln!("route: nothing found for {text:?}");
                    self.route = old;
                    return false;
                };
                eprintln!("route destination: {} — {}", h.name, h.detail);
                let going = self.go_to(from, heading, &h);
                if !going {
                    self.route = old;
                }
                going
            }
        }
    }

    /// The routing file beside an archive, if there is one.
    pub fn beside(archive: &Path) -> Option<Self> {
        let path = archive.with_extension("akr");
        Nav::open(&path).map_err(|e| eprintln!("{}: {e}: no routes or search", path.display())).ok()
    }

    /// Plan from `from` (heading `heading`, degrees, if known) to `to`.
    pub fn plan(&mut self, from: [f64; 2], heading: Option<f64>, to: [f64; 2]) -> bool {
        let g = self.g;
        // The destination on the nearest road within a kilometre, said where.
        let snap = |what: &str, ll: [f64; 2]| {
            let s = plan::snap_destination(g, e7(ll));
            match &s {
                Some(s) => {
                    let e = &g.edges[s.edge as usize];
                    let name = g.str(g.ways[e.way as usize].name);
                    eprintln!("route {what}: {:.5},{:.5} is {:.0} m from {}", ll[0], ll[1], s.distance, if name.is_empty() { "an unnamed road" } else { name });
                }
                None => {
                    let swapped = ll[0].abs() <= 90.0 && ll[1].abs() > 90.0 || (ll[0] > 0.0 && ll[1] < 0.0 && ll[1] > -180.0);
                    eprintln!(
                        "route {what}: no road within a kilometre of {:.5},{:.5} (longitude first, then latitude){}",
                        ll[0],
                        ll[1],
                        if swapped { "; are these the other way round?" } else { "; is it outside the routing file's area?" }
                    );
                }
            }
            s
        };
        let Some(b) = snap("destination", to) else { return false };
        let name = {
            let e = &g.edges[b.edge as usize];
            let road = g.str(g.ways[e.way as usize].name);
            if road.is_empty() { "Dropped pin".to_owned() } else { road.to_owned() }
        };
        match self.leg(from, heading, b, to, name) {
            Some(leg) => {
                self.route = Some(leg);
                self.legs.clear();
                true
            }
            None => false,
        }
    }

    /// Plan from `from` to a destination already on its road.
    fn plan_snapped(&mut self, from: [f64; 2], heading: Option<f64>, b: plan::Snap, to: [f64; 2]) -> bool {
        let (name, refuel) = self.route.as_ref().map_or((String::new(), false), |p| (p.name.clone(), p.refuel));
        match self.leg(from, heading, b, to, name) {
            Some(mut leg) => {
                leg.refuel = refuel;
                self.route = Some(leg);
                true
            }
            None => false,
        }
    }

    /// A leg from `from` to a destination on its road.
    fn leg(&mut self, from: [f64; 2], heading: Option<f64>, b: plan::Snap, to: [f64; 2], name: String) -> Option<Planned> {
        let g = self.g;
        let Some((a, heading)) = self.start(from, heading) else {
            eprintln!("route start: no road within a kilometre of {:.5},{:.5}", from[0], from[1]);
            return None;
        };
        let prefs = self.prefs;
        let weights = self.weights();
        let t = std::time::Instant::now();
        let route = plan::plan(g, &weights, prefs, a, heading, b, &mut self.query)?;
        Some(self.planned(route, b, to, name, t))
    }

    /// A leg along `route`, to `to` on its road at `b`.
    fn planned(&mut self, route: Route, b: plan::Snap, to: [f64; 2], name: String, t: std::time::Instant) -> Planned {
        let g = self.g;
        let steps = self.guide.steps(&route);
        let passed = self.guide.exits(&route);
        eprintln!(
            "route: {:.1} km, {:.0} min, {} steps, {} exits passed; planned in {:.1?}",
            route.meters / 1000.0,
            route.seconds / 60.0,
            steps.len(),
            passed.len(),
            t.elapsed()
        );
        static LEGS: std::sync::atomic::AtomicU64 = std::sync::atomic::AtomicU64::new(1);
        let id = LEGS.fetch_add(1, std::sync::atomic::Ordering::Relaxed);
        let energy = energy::along(g, &route, &self.car());
        Planned { id, route, steps, passed, progress: 0.0, destination: to, target: Some(b), name, rerouted: false, energy, refuel: false }
    }

    /// The leg under way driven along `route` instead, from where the car
    /// has got to: false if there's none, or its end isn't known.
    pub fn adopt(&mut self, route: Route) -> bool {
        let Some(p) = &self.route else { return false };
        let (Some(b), to, name, refuel) = (p.target, p.destination, p.name.clone(), p.refuel) else { return false };
        let mut leg = self.planned(route, b, to, name, std::time::Instant::now());
        leg.refuel = refuel;
        self.route = Some(leg);
        true
    }

    /// Where a plan from `from` starts: where the car has got to on the
    /// route, when it's there, so a new plan carries on from the very
    /// spot and way it's going; else the road nearest, as `heading` has it.
    fn start(&self, from: [f64; 2], heading: Option<f64>) -> Option<(plan::Snap, Option<f64>)> {
        if let Some(p) = &self.route
            && let Some(s) = on_route(self.g, &p.route, p.progress)
            && meters(e7(from), s.point) < 25.0
        {
            let ahead = p.route.at(p.progress).1;
            return Some((s, Some(ahead)));
        }
        plan::snap(self.g, e7(from), heading).map(|s| (s, heading))
    }

    /// Follow the vehicle at `ll` heading `heading` (degrees) at `now`:
    /// where along the route it's got to; if it's left the route, replanned
    /// from there when `replan` (a real position), else left where it was.
    pub fn follow(&mut self, ll: [f64; 2], heading: f64, replan: bool, now: std::time::Instant) {
        self.at = Some(ll);
        // A stop reached and left: on to the next leg.
        if replan
            && let Some(p) = &self.route
            && p.arrived()
            && !self.legs.is_empty()
            && meters(e7(ll), e7(p.destination)) > 150.0
        {
            self.continue_trip(ll, Some(heading));
        }
        let Some(p) = &mut self.route else { return };
        // At the end: nothing to follow until it's ended or continued.
        if p.arrived() {
            return;
        }
        let at = e7(ll);
        let r = &p.route;
        // Near where it was: a little behind, a good way ahead.
        let (lo, hi) = (p.progress - 30.0, p.progress + 1500.0);
        let first = r.along.partition_point(|&a| a < lo).saturating_sub(1);
        let mut best: Option<(f64, f64)> = None;
        for i in first..r.line.len().saturating_sub(1) {
            if r.along[i] > hi {
                break;
            }
            let (a, b) = (r.line[i], r.line[i + 1]);
            let ab = plan::offset(a, b);
            let ap = plan::offset(a, at);
            let len2 = ab[0] * ab[0] + ab[1] * ab[1];
            let t = if len2 > 0.0 { ((ap[0] * ab[0] + ap[1] * ab[1]) / len2).clamp(0.0, 1.0) } else { 0.0 };
            let d = (ap[0] - ab[0] * t).hypot(ap[1] - ab[1] * t);
            let mut turn = (plan::bearing(a, b) - heading).rem_euclid(360.0);
            turn = turn.min(360.0 - turn);
            let along = r.along[i] + len2.sqrt() * t;
            // A car partway round a corner still on the way it's turning
            // from, a road it crosses not, nor one well away it faces down
            // while it turns round; one going against the route off it at
            // once; one in its lane short of an exit where it is, not on the
            // ramp beyond that passes nearer.
            let facing = (turn - 60.0).clamp(0.0, 10.0) + (turn - 135.0).max(0.0) * 2.5;
            let score = d + facing + (along - p.progress - JUMP).max(0.0) * JUMP_COST;
            if best.is_none_or(|x| score < x.0) {
                best = Some((score, along));
            }
        }
        match best {
            Some((score, along)) if score < OFF_ROUTE => {
                p.progress = along.max(p.progress - 30.0);
                self.off_since = None;
            }
            _ if !replan => {}
            _ if now.saturating_duration_since(*self.off_since.get_or_insert(now)).as_secs_f64() < OFF_ROUTE_SECONDS => {}
            _ => {
                self.off_since = None;
                let (to, target) = (p.destination, p.target);
                eprintln!("off route: replanning");
                let planned = match target {
                    Some(b) => self.plan_snapped(ll, Some(heading), b, to),
                    None => self.plan(ll, Some(heading), to),
                };
                if !planned {
                    self.route = None;
                } else if let Some(p) = &mut self.route {
                    p.rerouted = true;
                }
            }
        }
    }

    /// Where `along` metres down the route is, and the heading there
    /// (degrees), looking `ahead` metres on.
    pub fn position(&self, along: f64, ahead: f64) -> Option<([f64; 2], f64)> {
        let r = &self.route.as_ref()?.route;
        let (here, _) = r.at(along);
        let (there, _) = r.at(along + ahead);
        let heading = if meters(here, there) > 1.0 { plan::bearing(here, there) } else { r.at(along).1 };
        Some((degrees(here), heading))
    }

    /// The next step, and how far off it is: one being made (round a
    /// roundabout, a turnaround) stays next, nothing off, until it's made.
    /// Turning round at the start stays next until the car's under way.
    pub fn next_step(&self) -> Option<(&Step, f64)> {
        let p = self.route.as_ref()?;
        p.steps.iter().skip(1).find(|s| s.until > p.progress + 1.0 || (s.at < 1.0 && p.progress < 1.0)).map(|s| (s, (s.at - p.progress).max(0.0)))
    }

    /// The stretch of freeway the route is on from where the car has got
    /// to, ramps and all: the first of its segments on a freeway's own
    /// carriageways, and the distance along at which the route leaves the
    /// last. None off the freeways, or on a ramp off them for good.
    fn freeway_run(&self) -> Option<(usize, f64)> {
        let p = self.route.as_ref()?;
        let (g, r) = (self.g, &p.route);
        let limited = |s: u32| g.edge_of(s).flags & EDGE_LIMITED_ACCESS != 0;
        let mut i = r.segment_at(p.progress);
        if !limited(r.segments[i]) {
            return None;
        }
        let mut main = None;
        while i < r.segments.len() && limited(r.segments[i]) {
            if main.is_none() && g.edge_of(r.segments[i]).flags & EDGE_LINK == 0 {
                main = Some(i);
            }
            i += 1;
        }
        Some((main?, r.segment_end[i - 1]))
    }

    /// The direction `route` is signed for, driven on `bearing` (degrees)
    /// `along` metres into the route: that of the corridor whose exits the
    /// route passes nearest there, else of its corridor that way, else as
    /// its number's parity says.
    pub fn signed_direction(&self, route: &Shield, bearing: f64, along: f64) -> u8 {
        // Where routes aren't signed with one (Japan's, Mexico's), none.
        if !annaiki_format::signs::signs_cardinal(route) {
            return 0;
        }
        let s = |o: u32| string(self.g.exit_strings, o);
        let corridors = || self.g.corridors.iter().filter(|c| c.kind == route.kind && s(c.number) == route.number);
        // A route north–south a while on an east–west number says nothing
        // by its bearing; the exits it passes are its own corridor's.
        let passed = self.route.as_ref().into_iter().flat_map(|p| &p.passed).filter(|x| (x.at - along).abs() < PASSED_NEAR);
        // Concurrent routes each have their exits, at the same places.
        let exits = &self.g.exits;
        let same = |a: [i32; 2], b: [i32; 2]| meters(a, b) < 40.0;
        if let Some((_, d)) = passed
            .filter_map(|x| {
                let at = exits[x.exit].coord;
                let c = corridors().find(|c| (c.exits[0]..c.exits[1]).any(|e| e as usize == x.exit || same(exits[e as usize].coord, at)))?;
                Some(((x.at - along).abs(), c.direction))
            })
            .min_by(|a, b| a.0.total_cmp(&b.0))
        {
            return d;
        }
        corridors()
            .map(|c| c.direction)
            .find(|&d| {
                let cardinal = match d {
                    b'N' => 0.0,
                    b'E' => 90.0,
                    b'S' => 180.0,
                    _ => 270.0,
                };
                let off = (cardinal - bearing).rem_euclid(360.0);
                off.min(360.0 - off) < 90.0
            })
            .unwrap_or_else(|| annaiki_format::signs::cardinal(route, bearing.to_radians()))
    }

    /// The freeway the route is on, or is joining from a ramp: each of its
    /// routes, with the direction it's signed for.
    pub fn freeway_here(&self) -> Vec<(Shield, u8)> {
        let (Some(p), Some((main, _))) = (&self.route, self.freeway_run()) else { return Vec::new() };
        let r = &p.route;
        let begins = if main == 0 { 0.0 } else { r.segment_end[main - 1] };
        let at = p.progress.max(begins);
        let bearing = r.at(at + 1.0).1;
        let w = &self.g.ways[self.g.edge_of(r.segments[main]).way as usize];
        let routes: Vec<(Shield, u8)> = decode_routes(self.g.str(w.routes)).into_iter().filter(|x| !x.number.is_empty()).map(|x| {
            let d = self.signed_direction(&x, bearing, at);
            (x, d)
        }).collect();
        // A freeway without a number, by its name.
        let name = self.g.str(w.name);
        if routes.is_empty() && !name.is_empty() {
            return vec![(Shield { kind: annaiki_format::signs::SHIELD_NAMED, number: name.to_owned(), county: String::new(), direction: 0 }, 0)];
        }
        routes
    }

    /// The name of the freeway the route is on, or is joining.
    pub fn freeway_name(&self) -> &'static str {
        let (Some(p), Some((main, _))) = (&self.route, self.freeway_run()) else { return "" };
        self.g.str(self.g.ways[self.g.edge_of(p.route.segments[main]).way as usize].name)
    }

    /// The freeway exits ahead along the route, nearest first, for as long
    /// as it keeps to freeways: on through the junctions and ramps it takes
    /// from one to the next, up to and including the exit it leaves them
    /// by. None off the freeways.
    pub fn exits_ahead(&self, max: usize) -> Vec<Upcoming> {
        let (Some(p), Some((_, leaves))) = (&self.route, self.freeway_run()) else { return Vec::new() };
        let s = |o: u32| string(self.g.exit_strings, o).to_owned();
        p.passed
            .iter()
            .filter(|x| x.at >= p.progress - 20.0 && x.at <= leaves + 1.0)
            .take(max)
            .map(|x| {
                let e = &self.g.exits[x.exit];
                let latin = self.g.exit_latin.get(x.exit).map_or(String::new(), |&l| s(l));
                let at = self.g.exit_vertex.get(x.exit).copied().filter(|&v| v != annaiki_route::file::NONE);
                Upcoming {
                    kind: e.kind,
                    number: s(e.number),
                    text: s(e.text),
                    text_latin: latin,
                    conventions: at.map_or_else(|| self.conventions_at(e.coord), |v| self.g.conventions(v)),
                    routes: decode_routes(&s(e.routes)).into_iter().filter(|r| !r.number.is_empty()).collect(),
                    distance: (x.at - p.progress).max(0.0) as f32,
                    area: e.area,
                    area_name: s(e.area_name),
                    taken: x.taken,
                    closed: e.closed != 0,
                    stop: self.g.exit_stops.get(x.exit).copied().filter(|&s| s != annaiki_format::exits::NO_STOP),
                }
            })
            .collect()
    }

    /// The directions a step's routes are signed for, route by route (0
    /// where none is): as its exit's sign gives them, or where the road
    /// taken is a freeway, the way it's driven.
    pub fn step_directions(&self, step: &Step) -> Vec<u8> {
        let Some(p) = &self.route else { return vec![0; step.routes.len()] };
        let s = |o: u32| string(self.g.exit_strings, o);
        let signed: Vec<Shield> = p
            .passed
            .iter()
            .filter(|x| x.taken && (x.at - step.at).abs() < 50.0)
            .flat_map(|x| decode_routes(s(self.g.exits[x.exit].routes)))
            .collect();
        let r = &p.route;
        let mainline = |n: u32| {
            let e = self.g.edge_of(n);
            e.flags & EDGE_LIMITED_ACCESS != 0 && e.flags & EDGE_LINK == 0
        };
        let freeway = r.segments.get(step.index + 1).is_some_and(|&n| mainline(n));
        // Onto a ramp: the freeway it joins, where it joins, with its routes.
        let joined = (!freeway)
            .then(|| (step.index + 1..r.segments.len()).take_while(|&i| r.segment_end[i] - step.at < RAMP_REACH).find(|&i| mainline(r.segments[i])))
            .flatten()
            .filter(|&i| (step.index + 1..i).all(|k| self.g.edge_of(r.segments[k]).flags & EDGE_LINK != 0))
            .map(|i| {
                let at = r.segment_end[i - 1];
                let w = &self.g.ways[self.g.edge_of(r.segments[i]).way as usize];
                (at, r.at(at + 1.0).1, decode_routes(self.g.str(w.routes)))
            });
        step.routes
            .iter()
            .map(|route| {
                let exit = if route.direction != 0 { route.direction } else { signed.iter().find(|x| x.kind == route.kind && x.number == route.number).map_or(0, |x| x.direction) };
                match &joined {
                    _ if !annaiki_format::signs::signs_cardinal(route) => 0,
                    _ if exit != 0 => exit,
                    _ if freeway => self.signed_direction(route, step.bearing, step.at),
                    Some((at, bearing, routes)) if routes.iter().any(|x| x.kind == route.kind && x.number == route.number) => self.signed_direction(route, *bearing, *at),
                    _ => 0,
                }
            })
            .collect()
    }

    /// Whether distances here are signed in kilometres: by the routes of
    /// the road the vehicle is on.
    /// The conventions where the vehicle is on the route.
    pub fn conventions_here(&self) -> Conventions {
        let Some(p) = &self.route else { return Conventions::default() };
        let s = p.route.segments[p.route.segment_at(p.progress)];
        self.conventions(self.g.ends(s).0)
    }

    /// Whether traffic keeps left at a vertex.
    pub fn left_hand(&self, vertex: u32) -> bool {
        self.g.vertices[vertex as usize].flags & annaiki_route::file::VERTEX_LEFT_HAND != 0
    }

    /// A name, destination or exit's text in the Latin alphabet, as signs
    /// give it under the Japanese, if the routing file knows it. The first
    /// asking starts gathering them, off the frame: until they're gathered,
    /// none (see `latin_arrived`).
    pub fn latin(&self, text: &str) -> Option<&'static str> {
        let Some(map) = self.latin.get() else {
            if !self.latin_wanted.swap(true, std::sync::atomic::Ordering::Relaxed) {
                let (g, latin) = (self.g, self.latin.clone());
                std::thread::spawn(move || latin.get_or_init(|| annaiki_route::guidance::latin_names(g)).len());
            }
            return None;
        };
        map.get(text).copied()
    }

    /// The texts in the Latin alphabet gathered now, if they're not yet.
    pub fn gather_latin(&self) {
        self.latin.get_or_init(|| annaiki_route::guidance::latin_names(self.g));
    }

    /// Whether the texts in the Latin alphabet were gathered since this was
    /// last asked, so what was drawn without them is to be drawn again.
    pub fn latin_arrived(&mut self) -> bool {
        self.latin_wanted.load(std::sync::atomic::Ordering::Relaxed) && self.latin.get().is_some() && !std::mem::replace(&mut self.latin_drawn, true)
    }

    /// The conventions of the place a vertex is in; where no boundary
    /// says, those of the country whose routes its roads carry, else of a
    /// place where traffic keeps as it does there.
    pub fn conventions(&self, vertex: u32) -> Conventions {
        let g = self.g;
        let code = g.region(vertex);
        if !code.is_empty() {
            return annaiki_format::conventions::of(code);
        }
        let v = vertex as usize;
        let edges = (g.edge_first[v]..g.edge_first[v + 1]).chain((g.to_first[v]..g.to_first[v + 1]).map(|i| g.by_to[i as usize]));
        for e in edges {
            if let Some(r) = decode_routes(g.str(g.ways[g.edges[e as usize].way as usize].routes)).first() {
                return annaiki_format::conventions::of_route_kind(r.kind);
            }
        }
        if self.left_hand(vertex) { annaiki_format::conventions::of("GB") } else { Conventions::default() }
    }

    /// The conventions near a point: its nearest road's place, or where
    /// that's not known, the country of the nearest town.
    pub fn conventions_near(&self, at: [i32; 2]) -> Option<Conventions> {
        if let Some(s) = annaiki_route::plan::snap(self.g, at, None) {
            let code = self.g.region(self.g.edges[s.edge as usize].from);
            if !code.is_empty() {
                return Some(annaiki_format::conventions::of(code));
            }
        }
        self.search.and_then(|f| f.country_near(at)).map(annaiki_format::conventions::of)
    }

    /// The conventions near a point, or the default where none's known.
    pub fn conventions_at(&self, at: [i32; 2]) -> Conventions {
        self.conventions_near(at).unwrap_or_default()
    }

    /// The route still to drive, as longitude and latitude.
    pub fn remaining(&self) -> Vec<[f64; 2]> {
        let Some(p) = &self.route else { return Vec::new() };
        let r = &p.route;
        let i = r.along.partition_point(|&a| a <= p.progress);
        let mut out = vec![degrees(r.at(p.progress).0)];
        out.extend(r.line[i.min(r.line.len())..].iter().map(|&c| degrees(c)));
        out
    }
}

impl annaiki_route::speech::Places for Nav {
    fn conventions(&self, vertex: u32) -> Conventions {
        Nav::conventions(self, vertex)
    }

    fn place(&self, vertex: u32) -> String {
        match self.g.region(vertex) {
            "" => annaiki_format::conventions::country_at(self.g.vertices[vertex as usize].coord).to_owned(),
            code => code.to_owned(),
        }
    }

    fn directions(&self, step: &Step) -> Vec<u8> {
        self.step_directions(step)
    }

    fn latin(&self, text: &str) -> Option<&str> {
        Nav::latin(self, text)
    }
}
