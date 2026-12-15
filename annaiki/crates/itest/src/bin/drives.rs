//! Test drives between random roads of a market, each driven to its end as
//! the viewer drives a route, and checked as it goes:
//! - guidance: the card shows the maneuver the car is coming to until it's
//!   made, never the one after while the car is still short of it, in a
//!   junction or on a ramp; every maneuver the route's way makes (off the
//!   straightest way, or at a fork) has a step;
//! - the navigator keeps up with the car, and doesn't replan without cause;
//! - the car keeps its lane, pulls, brakes and changes its acceleration as
//!   drivers do, gets there, and stays parked there.
//!
//! `drives <file.akr> <CC>[,<CC>…] [--trips n] [--seed s] [--out file.tsv]`
//! writes each finding with its place and the trip's ends, to replay with
//! `annaiki <file.akt> --route-from … --route-to … --drive-route`.

use annaiki_format::conventions::country;
use annaiki_itest::{Moment, Options, Sim, worst};
use annaiki_route::file::{CLASS_SERVICE, CLASS_TRACK, EDGE_LINK, EDGE_PRIVATE, EDGE_ROUNDABOUT, Routing};
use annaiki_route::guidance::Step;
use annaiki_route::plan::Route;
use std::collections::HashMap;
use std::fmt::Write as _;
use std::io::Write as _;

/// Trips, in turn: their lengths, km, and whether they're between ramps'
/// ends (by the freeways, mostly): in town, across a city, out on the
/// highways, and between interchanges.
const TRIPS: [(f64, f64, bool); 4] = [(1.0, 5.0, false), (5.0, 20.0, false), (20.0, 60.0, false), (10.0, 80.0, true)];
const DT: f64 = 1.0 / 60.0;
/// Seconds parked at the end, to see it stays there.
const PARKED: f64 = 20.0;

struct Rng(u64);

impl Rng {
    fn next(&mut self) -> u64 {
        self.0 = self.0.wrapping_add(0x9E37_79B9_7F4A_7C15);
        let mut z = self.0;
        z = (z ^ (z >> 30)).wrapping_mul(0xBF58_476D_1CE4_E5B9);
        z = (z ^ (z >> 27)).wrapping_mul(0x94D0_49BB_1331_11EB);
        z ^ (z >> 31)
    }

    fn below(&mut self, n: usize) -> usize {
        (self.next() % n as u64) as usize
    }

    fn unit(&mut self) -> f64 {
        (self.next() >> 11) as f64 / (1u64 << 53) as f64
    }
}

fn degrees(c: [i32; 2]) -> [f64; 2] {
    [c[0] as f64 * 1e-7, c[1] as f64 * 1e-7]
}

fn meters(a: [f64; 2], b: [f64; 2]) -> f64 {
    let k = 111_320.0 * (0.5 * (a[1] + b[1])).to_radians().cos();
    ((a[0] - b[0]) * k).hypot((a[1] - b[1]) * 110_574.0)
}

/// A market's roads to start and end on: its junctions on roads a trip
/// might be to, and where ramps meet them, by tenth-of-a-degree cell.
struct Market {
    cells: HashMap<(i32, i32), Vec<u32>>,
    keys: Vec<(i32, i32)>,
    ramps: HashMap<(i32, i32), Vec<u32>>,
    ramp_keys: Vec<(i32, i32)>,
}

fn cell(c: [i32; 2]) -> (i32, i32) {
    (c[0].div_euclid(1_000_000), c[1].div_euclid(1_000_000))
}

impl Market {
    fn new(g: &Routing, code: &str) -> Market {
        let regions: Vec<u16> =
            g.regions.split(|&b| b == 0).zip(1u16..).filter(|(r, _)| std::str::from_utf8(r).is_ok_and(|r| country(r) == code)).map(|(_, n)| n).collect();
        let mut cells: HashMap<(i32, i32), Vec<u32>> = HashMap::new();
        let mut ramps: HashMap<(i32, i32), Vec<u32>> = HashMap::new();
        for (v, x) in g.vertices.iter().enumerate() {
            if x.roads < 3 || !regions.contains(&x.region) {
                continue;
            }
            let ordinary = g.leaving(v as u32).any(|s| {
                let e = g.edge_of(s);
                e.class < CLASS_SERVICE && e.flags & (EDGE_PRIVATE | EDGE_LINK) == 0
            });
            if ordinary {
                cells.entry(cell(x.coord)).or_default().push(v as u32);
                if g.leaving(v as u32).any(|s| g.edge_of(s).flags & EDGE_LINK != 0) {
                    ramps.entry(cell(x.coord)).or_default().push(v as u32);
                }
            }
        }
        let sorted = |m: &HashMap<(i32, i32), Vec<u32>>| {
            let mut k: Vec<(i32, i32)> = m.keys().copied().collect();
            k.sort();
            k
        };
        let (keys, ramp_keys) = (sorted(&cells), sorted(&ramps));
        Market { cells, keys, ramps, ramp_keys }
    }

    fn junctions(&self) -> usize {
        self.cells.values().map(Vec::len).sum()
    }

    /// A trip's ends: a junction anywhere (or a ramp's end), and one about
    /// `km` from it.
    fn trip(&self, g: &Routing, rng: &mut Rng, km: (f64, f64), ramps: bool) -> Option<([f64; 2], [f64; 2])> {
        let (cells, keys) = if ramps && !self.ramp_keys.is_empty() { (&self.ramps, &self.ramp_keys) } else { (&self.cells, &self.keys) };
        let pick = |rng: &mut Rng, k: &(i32, i32)| cells.get(k).map(|c| c[rng.below(c.len())]);
        for _ in 0..50 {
            let k = keys[rng.below(keys.len())];
            let a = degrees(g.vertices[pick(rng, &k)? as usize].coord);
            let d = km.0 + (km.1 - km.0) * rng.unit();
            let bearing = rng.unit() * std::f64::consts::TAU;
            let to = [a[0] + d * 1000.0 * bearing.sin() / (111_320.0 * a[1].to_radians().cos()), a[1] + d * 1000.0 * bearing.cos() / 110_574.0];
            let to = [(to[0] * 1e7) as i32, (to[1] * 1e7) as i32];
            if let Some(b) = pick(rng, &cell(to)) {
                return Some((a, degrees(g.vertices[b as usize].coord)));
            }
        }
        None
    }
}

/// Where a route's way makes a maneuver a driver must be told of: off the
/// straightest way on (by more than a bend's worth), or at a fork with
/// another way about as straight; not staying on a freeway past its
/// ramps, nor round a roundabout. Each as (segment index, metres along).
fn maneuvers(g: &Routing, r: &Route) -> Vec<(usize, f64)> {
    let mut out = Vec::new();
    for i in 0..r.segments.len().saturating_sub(1) {
        let (a, b) = (r.segments[i], r.segments[i + 1]);
        let (ea, eb) = (g.edge_of(a), g.edge_of(b));
        if ea.flags & EDGE_ROUNDABOUT != 0 || g.original(b) == g.original(a) ^ 1 {
            continue;
        }
        let minor = |e: &annaiki_route::file::Edge| e.class >= CLASS_SERVICE || e.flags & EDGE_PRIVATE != 0;
        let others: Vec<f64> = g
            .turns_from(a)
            .filter(|&t| g.original(t) != g.original(b) && g.original(t) != g.original(a) ^ 1)
            .filter(|&t| {
                let e = g.edge_of(t);
                // Driveways and lots aren't another way on, but from one.
                (!minor(e) || minor(eb)) && e.class != CLASS_TRACK
            })
            .filter(|&t| {
                // A freeway's carriageway past a ramp leaving it.
                let main = |e: &annaiki_route::file::Edge| e.class <= 1 && e.flags & EDGE_LINK == 0;
                !(main(ea) && main(eb) && g.edge_of(t).flags & EDGE_LINK != 0)
            })
            .map(|t| g.turn_angle(a, t))
            .collect();
        if others.is_empty() {
            continue;
        }
        let angle = g.turn_angle(a, b);
        // Straight on along its road past a slip lane or a lesser road
        // leaving it is no fork.
        let name = |e: &annaiki_route::file::Edge| g.ways[e.way as usize].name;
        let slip = |t: u32| {
            let e = g.edge_of(t);
            eb.flags & EDGE_LINK == 0 && name(ea) == name(eb) && (e.flags & EDGE_LINK != 0 || e.class > eb.class) && g.turn_angle(a, t).abs() > angle.abs()
        };
        let others: Vec<f64> = g
            .turns_from(a)
            .filter(|&t| g.original(t) != g.original(b) && g.original(t) != g.original(a) ^ 1 && !slip(t))
            .map(|t| g.turn_angle(a, t))
            .filter(|o| others.iter().any(|x| (x - o).abs() < 1e-9))
            .collect();
        let off = angle.abs() > 30.0 && others.iter().any(|o| o.abs() + 10.0 < angle.abs());
        let fork = angle.abs() <= 30.0 && others.iter().any(|o| (o - angle).abs() < 25.0);
        if off || fork {
            out.push((i, r.segment_end[i]));
        }
    }
    out
}

/// What a trip found, each where along the route it was.
struct Finding {
    kind: &'static str,
    along: f64,
    at: [f64; 2],
    detail: String,
}

/// The step the card shows: its index in `steps`.
fn shown(steps: &[Step], progress: f64) -> Option<usize> {
    steps.iter().enumerate().skip(1).find(|(_, s)| s.until > progress + 1.0 || (s.at < 1.0 && progress < 1.0)).map(|(i, _)| i)
}

fn describe(s: &Step) -> String {
    let name = if s.name.is_empty() { s.routes.first().map_or(String::new(), |r| r.number.clone()) } else { s.name.clone() };
    format!("{:?} {name} @{:.0}", s.kind, s.at)
}

/// Metres right of the route's line `at` is, by its nearest stretch
/// within 30 m of `along`.
fn beside(r: &Route, at: [f64; 2], along: f64) -> f64 {
    let k = 111_320.0 * at[1].to_radians().cos();
    let local = |p: [i32; 2]| [(p[0] as f64 * 1e-7 - at[0]) * k, (p[1] as f64 * 1e-7 - at[1]) * 110_574.0];
    let mut best = (f64::INFINITY, 0.0);
    let first = r.along.partition_point(|&a| a < along - 30.0).saturating_sub(1);
    for i in first..r.line.len().saturating_sub(1) {
        if r.along[i] > along + 30.0 {
            break;
        }
        let (a, b) = (local(r.line[i]), local(r.line[i + 1]));
        let ab = [b[0] - a[0], b[1] - a[1]];
        let len2 = ab[0] * ab[0] + ab[1] * ab[1];
        if len2 < 1e-6 {
            continue;
        }
        let t = (-(a[0] * ab[0] + a[1] * ab[1]) / len2).clamp(0.0, 1.0);
        let d = (a[0] + ab[0] * t).hypot(a[1] + ab[1] * t);
        if d < best.0 {
            best = (d, (a[0] * ab[1] - a[1] * ab[0]).signum() * d);
        }
    }
    best.1
}

/// The way the route runs straight `along` metres in: its heading turns by
/// less than 10° over 40 m either side.
fn straight(r: &Route, along: f64) -> bool {
    let h = |d: f64| r.at(d.clamp(0.0, r.meters)).1;
    let turn = |a: f64, b: f64| ((a - b + 540.0).rem_euclid(360.0) - 180.0).abs();
    [-40.0, -20.0, 20.0, 40.0].iter().all(|d| turn(h(along), h(along + d)) < 10.0)
}

/// How far the car shown, from its fixes, is from the car.
fn fix_off(s: &Sim) -> f64 {
    s.moment().and_then(|m| m.shown.map(|(p, _)| meters(p, m.at))).unwrap_or(0.0)
}

struct Trip {
    from: [f64; 2],
    to: [f64; 2],
    meters: f64,
    seconds: f64,
    driven: f64,
    findings: Vec<Finding>,
}

fn drive(akr: &std::path::Path, from: [f64; 2], to: [f64; 2], state: std::path::PathBuf, dump: bool) -> Option<Trip> {
    let mut s = Sim::open(akr, None, Options { at: from, dt: DT, ..Default::default() }, state);
    if !s.nav_mut().plan(from, None, to) {
        return None;
    }
    let g = s.nav().g;
    let (length, seconds) = s.nav().route.as_ref().map(|p| (p.route.meters, p.route.seconds))?;
    s.app.drive_from(0.0);
    let mut trip = Trip { from, to, meters: length, seconds, driven: 0.0, findings: Vec::new() };
    let find = |trip: &mut Trip, kind: &'static str, along: f64, r: &Route, detail: String| {
        // Once each kind a stretch: the first frame of a run says it.
        if trip.findings.iter().any(|f| f.kind == kind && (f.along - along).abs() < 200.0) {
            return;
        }
        trip.findings.push(Finding { kind, along, at: degrees(r.at(along.clamp(0.0, r.meters)).0), detail });
    };
    let mut leg = 0;
    let mut trace: Vec<Moment> = Vec::new();
    let mut progress: Vec<f64> = Vec::new();
    let (mut ahead_since, mut still_since, mut parked_at): (Option<f64>, Option<f64>, Option<(f64, [f64; 2])>) = (None, None, None);
    let (mut lane_t, mut off_since): (f64, Option<f64>) = (0.0, None);
    let limit = 2.5 * seconds + 240.0;
    loop {
        s.frame();
        let Some(d) = s.app.drive.as_ref() else {
            let r = &s.nav().route.as_ref()?.route;
            find(&mut trip, "drive ended", 0.0, r, format!("t {:.0}", s.t));
            break;
        };
        let (along, speed, parked, waiting) = (d.along, d.speed, d.parked(), d.waiting());
        let p = s.nav().route.as_ref()?;
        let r = &p.route;
        if p.id != leg {
            if leg != 0 {
                find(&mut trip, "replanned", along, r, format!("t {:.0}, leg {} of {:.0} m", s.t, p.id, r.meters));
            }
            leg = p.id;
            for (i, m) in maneuvers(g, r) {
                let exact = p.steps.iter().any(|st| st.index == i || (st.at <= m + 1.0 && st.until >= m - 1.0));
                let before = p.steps.iter().rposition(|st| st.at <= m + 1.0 && st.at >= m - 80.0);
                match (exact, before) {
                    (true, _) => {}
                    (false, Some(k)) if p.steps[k].at < m - 10.0 => {
                        let turn = g.turn_angle(r.segments[i], r.segments[i + 1]);
                        find(&mut trip, "step ends short of its maneuver", m, r, format!("{} ends {:.0} m before the {:.0}° turn", describe(&p.steps[k]), m - p.steps[k].at, turn));
                    }
                    (false, Some(_)) => {}
                    (false, None) => {
                        let turn = g.turn_angle(r.segments[i], r.segments[i + 1]);
                        let next = p.steps.iter().find(|st| st.at > m).map_or("none".to_owned(), describe);
                        find(&mut trip, "unguided maneuver", m, r, format!("{turn:.0}° off the straightest way; next step {next}"));
                    }
                }
            }
        }
        if d.leg != p.id {
            continue;
        }
        trip.driven = along;
        if let Some(m) = s.moment() {
            trace.push(m);
            progress.push(p.progress);
        }
        // The card, by the navigator's progress, against where the car is.
        if !p.arrived()
            && let Some(k) = shown(&p.steps, p.progress)
            && let Some(due) = shown(&p.steps, along + 15.0)
            && k > due
        {
            let kind = if fix_off(&s) > p.progress - along - 5.0 { "guidance ahead with the fix" } else { "guidance ahead of the car" };
            find(&mut trip, kind, along, r, format!("shows {} while {:.0} m short of {}", describe(&p.steps[k]), p.steps[due].at - along, describe(&p.steps[due])));
        }
        // The navigator's progress against the car's: where the fix is that
        // far off, the receiver's (dead reckoning out of a tunnel, say).
        if !p.arrived() && p.progress > along + 15.0 {
            let since = *ahead_since.get_or_insert(s.t);
            if s.t - since > 1.0 {
                let kind = if fix_off(&s) > p.progress - along - 5.0 { "fix ahead (receiver)" } else { "navigator ahead" };
                find(&mut trip, kind, along, r, format!("{:.0} m ahead, the fix {:.0} m off", p.progress - along, fix_off(&s)));
            }
        } else if !p.arrived() && p.progress < along - 40.0 {
            let since = *ahead_since.get_or_insert(s.t);
            if s.t - since > 3.0 {
                find(&mut trip, "navigator behind", along, r, format!("{:.0} m behind", along - p.progress));
            }
        } else {
            ahead_since = None;
        }
        // Its lane, where the way is straight.
        if s.t - lane_t >= 0.25
            && let Some(m) = trace.last()
        {
            lane_t = s.t;
            if speed > 3.0 && along > 30.0 && along < r.meters - 30.0 && straight(r, along) {
                // Held a while: where lanes are added the road's line jumps
                // across, and the lane the car means to be in after it.
                let off = beside(r, m.at, along) + m.offset;
                if off.abs() > 1.5 {
                    let since = *off_since.get_or_insert(s.t);
                    if s.t - since > 2.0 {
                        find(&mut trip, "off its lane", along, r, format!("{off:.1} m from its lane at {speed:.0} m/s"));
                    }
                } else {
                    off_since = None;
                }
            }
        }
        // Stuck, short of the end.
        if speed < 0.3 && !parked && !waiting {
            let since = *still_since.get_or_insert(s.t);
            if s.t - since > 60.0 {
                find(&mut trip, "stuck", along, r, format!("standing {:.0} s", s.t - since));
            }
        } else {
            still_since = None;
        }
        match parked_at {
            None if parked => parked_at = Some((s.t, s.moment().map_or([0.0; 2], |m| m.at))),
            Some((t, at)) => {
                let moved = s.moment().map_or(0.0, |m| meters(m.at, at));
                if !parked || moved > 0.05 {
                    find(&mut trip, "moved after parking", along, r, format!("{moved:.1} m at {speed:.1} m/s"));
                    break;
                }
                if s.t > t + PARKED {
                    break;
                }
            }
            None => {}
        }
        if s.t > limit {
            find(&mut trip, "never arrived", along, r, format!("{:.0} of {:.0} m in {:.0} s, at {speed:.1} m/s", along, r.meters, s.t));
            break;
        }
    }
    // The worst of each stretch it's moving: coming to rest isn't a jerk.
    let w = trace.split(|m| m.speed == 0.0).filter(|run| run.len() > 12).map(worst).fold(annaiki_itest::Worst::default(), |a, b| {
        let most = |x: (f64, f64), y: (f64, f64)| if y.0 > x.0 { y } else { x };
        annaiki_itest::Worst {
            pull: most(a.pull, b.pull),
            acceleration: most(a.acceleration, b.acceleration),
            braking: most(a.braking, b.braking),
            jerk: most(a.jerk, b.jerk),
            turning: most(a.turning, b.turning),
            fix: most(a.fix, b.fix),
        }
    });
    let r = s.nav().route.as_ref().map(|p| p.route.clone())?;
    let steps = s.nav().route.as_ref().map(|p| p.steps.clone())?;
    let town = !trace.iter().any(|m| m.speed > 25.0);
    for (kind, (v, along), most) in [
        ("pull", w.pull, if town { 4.6 } else { 4.0 }),
        ("acceleration", w.acceleration, 2.3),
        ("braking", w.braking, 3.5),
        ("jerk", w.jerk, 4.5),
    ] {
        if v > most {
            find(&mut trip, kind, along, &r, format!("{v:.1} (most {most})"));
        }
    }
    if dump {
        let ways_at = |i: usize| {
            let a = r.segments[i];
            let taken = g.original(r.segments[i + 1]);
            let e = g.edge_of(a);
            eprintln!("      from: class {} link {} {}", e.class, e.flags & EDGE_LINK != 0, g.str(g.ways[e.way as usize].name));
            for t in g.turns_from(a) {
                let e = g.edge_of(t);
                let w = &g.ways[e.way as usize];
                eprintln!("      {} {:.0}° class {} link {} {}", if g.original(t) == taken { "taken" } else { "other" }, g.turn_angle(a, t), e.class, e.flags & EDGE_LINK != 0, g.str(w.name));
            }
        };
        for f in &trip.findings {
            eprintln!("  -- {} at {:.0}: {}", f.kind, f.along, f.detail);
            // The junction it's at, where it's at one.
            if let Some(i) = r.segment_end.iter().position(|&e| (e - f.along).abs() < 1.0).filter(|&i| i + 1 < r.segments.len()) {
                eprintln!("    junction:");
                ways_at(i);
            }
            for st in steps.iter().filter(|st| (st.at - f.along).abs() < 300.0) {
                eprintln!("    step {}", describe(st));
                // The ways on there.
                if st.index + 1 < r.segments.len() {
                    ways_at(st.index);
                }
            }
            // Its moments either side, a tenth of a second apart.
            let i = trace.partition_point(|m| m.along < f.along);
            let span = i.saturating_sub(180)..(i + 180).min(trace.len());
            for (m, p) in trace[span.clone()].iter().zip(&progress[span]).step_by(6) {
                eprintln!(
                    "    t {:.1} along {:.1} progress {:.1} v {:.2} k {:.4} lane {:.2} beside {:.2}",
                    m.t,
                    m.along,
                    p,
                    m.speed,
                    m.curvature,
                    m.offset,
                    -beside(&r, m.at, m.along)
                );
            }
        }
    }
    Some(trip)
}

fn main() {
    // Each drive's receiver solving as it did last time, unless told when.
    if std::env::var_os("ANNAIKI_DRIVE_UTC").is_none() {
        // SAFETY: before any thread is started.
        unsafe { std::env::set_var("ANNAIKI_DRIVE_UTC", "1762300800.04") };
    }
    let args: Vec<String> = std::env::args().skip(1).collect();
    let flag = |name: &str| args.iter().position(|a| a == name).and_then(|i| args.get(i + 1));
    if args.len() < 2 {
        eprintln!("usage: drives <file.akr> <CC>[,<CC>…] [--trips n] [--seed s] [--out file.tsv]");
        std::process::exit(2);
    }
    let akr = std::path::PathBuf::from(&args[0]);
    let trips: usize = flag("--trips").map_or(30, |n| n.parse().expect("trips"));
    let seed: u64 = flag("--seed").map_or(1, |n| n.parse().expect("seed"));
    let out = flag("--out").map(std::path::PathBuf::from);
    // One trip of the run alone, its findings' moments printed.
    let only: Option<usize> = flag("--only").map(|n| n.parse().expect("trip"));
    let file = std::fs::File::open(&akr).expect("open routing file");
    let map = unsafe { memmap2::Mmap::map(&file) }.expect("map routing file");
    let g = Routing::new(&map).expect("routing file");
    let state = std::env::temp_dir().join(format!("annaiki-drives-{}", std::process::id()));
    let mut report = String::from("market\ttrip\tkind\tlon,lat\talong\tdetail\tfrom\tto\n");
    let mut counts: HashMap<(String, &'static str), usize> = HashMap::new();
    for code in args[1].split(',') {
        let t = std::time::Instant::now();
        let market = Market::new(&g, code);
        eprintln!("{code}: {} junctions in {} cells ({:.1?})", market.junctions(), market.cells.len(), t.elapsed());
        if market.keys.is_empty() {
            continue;
        }
        let mut rng = Rng(seed ^ code.bytes().fold(0u64, |h, b| h.wrapping_mul(31).wrapping_add(b as u64)));
        let (mut driven, mut planned, mut clean) = (0.0, 0, 0);
        for n in 0..trips {
            let (lo, hi, ramps) = TRIPS[n % TRIPS.len()];
            let Some((from, to)) = market.trip(&g, &mut rng, (lo, hi), ramps) else { continue };
            if only.is_some_and(|o| o != n) {
                continue;
            }
            let t = std::time::Instant::now();
            let ran = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| drive(&akr, from, to, state.join(format!("{code}-{n}")), only.is_some())));
            let ll = |p: [f64; 2]| format!("{:.5},{:.5}", p[0], p[1]);
            let trip = match ran {
                Ok(Some(trip)) => trip,
                Ok(None) => continue,
                Err(e) => {
                    let what = e.downcast_ref::<String>().cloned().or_else(|| e.downcast_ref::<&str>().map(|s| s.to_string())).unwrap_or_default();
                    Trip { from, to, meters: 0.0, seconds: 0.0, driven: 0.0, findings: vec![Finding { kind: "panic", along: 0.0, at: from, detail: what }] }
                }
            };
            planned += 1;
            driven += trip.driven;
            if trip.findings.is_empty() {
                clean += 1;
            }
            eprintln!(
                "{code} {n}: {:.1} km, {:.0} min planned; {} findings ({:.1?})",
                trip.meters / 1000.0,
                trip.seconds / 60.0,
                trip.findings.len(),
                t.elapsed()
            );
            for f in &trip.findings {
                *counts.entry((code.to_owned(), f.kind)).or_default() += 1;
                eprintln!("  {}: {} at {} ({:.0} m in): {}", f.kind, code, ll(f.at), f.along, f.detail);
                let _ = writeln!(report, "{code}\t{n}\t{}\t{}\t{:.0}\t{}\t{}\t{}", f.kind, ll(f.at), f.along, f.detail, ll(trip.from), ll(trip.to));
            }
        }
        eprintln!("{code}: {planned} trips, {:.0} km driven, {clean} without findings", driven / 1000.0);
    }
    let mut counts: Vec<_> = counts.into_iter().collect();
    counts.sort();
    for ((code, kind), n) in counts {
        println!("{code}\t{kind}\t{n}");
    }
    if let Some(out) = out {
        std::fs::File::create(&out).and_then(|mut f| f.write_all(report.as_bytes())).expect("write the report");
    }
    let _ = std::fs::remove_dir_all(&state);
}
