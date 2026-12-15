//! Routing file tools:
//! - `akr check <file.akr> [queries]` compares overlay queries with plain
//!   searches between random roads.
//! - `akr route <file.akr> <lon,lat> <lon,lat> [--heading deg] [--avoid
//!   highways,tolls,ferries,unpaved] [--shortest | --eco [--electric]]` plans a route and
//!   prints its steps, lanes and the exits it passes; with `--line`, only
//!   its line, as a JSON array of [lon, lat]. With `--memory`, it
//!   starts cold and reports what the plan needed resident: the routing
//!   file's pages it touched, by section (on Linux), and its peak heap.
//!   With `--speak <locale>` ("ja-JP"), what a voice says driving it, and
//!   where; `--speak local`, each place in its own language.
//! - `akr sites <file.akr> <minlon,minlat,maxlon,maxlat>` prints each way
//!   through each decision point in the box as a JSON line: the roads in
//!   and out as the file has them, and the step guidance gives there.

use annaiki_route::file::Routing;
use annaiki_route::file::{CLASS_SERVICE, CLASS_TERTIARY, CLASS_TRACK, EDGE_LINK, EDGE_ROUNDABOUT, EDGE_LIMITED_ACCESS};
use annaiki_route::guidance::{Guide, Kind, Step, lanes_text, route_name_in};
use annaiki_route::energy::Powertrain;
use annaiki_route::metric::{Metric, Objective, PRECOMPUTED, Preferences};
use annaiki_route::plan;
use annaiki_route::overlay::{self, Weights};
use annaiki_route::query::{Query, dijkstra};
use rayon::prelude::*;
use std::time::Instant;

/// The system allocator, counting what's live and the most that was.
struct Counting;
static LIVE: std::sync::atomic::AtomicUsize = std::sync::atomic::AtomicUsize::new(0);
static PEAK: std::sync::atomic::AtomicUsize = std::sync::atomic::AtomicUsize::new(0);

unsafe impl std::alloc::GlobalAlloc for Counting {
    unsafe fn alloc(&self, l: std::alloc::Layout) -> *mut u8 {
        use std::sync::atomic::Ordering::Relaxed;
        let p = unsafe { std::alloc::System.alloc(l) };
        if !p.is_null() {
            let now = LIVE.fetch_add(l.size(), Relaxed) + l.size();
            PEAK.fetch_max(now, Relaxed);
        }
        p
    }
    unsafe fn dealloc(&self, p: *mut u8, l: std::alloc::Layout) {
        LIVE.fetch_sub(l.size(), std::sync::atomic::Ordering::Relaxed);
        unsafe { std::alloc::System.dealloc(p, l) };
    }
}

#[global_allocator]
static ALLOC: Counting = Counting;

/// Restart the heap's peak from what's live now; return that.
fn reset_peak() -> usize {
    let live = LIVE.load(std::sync::atomic::Ordering::Relaxed);
    PEAK.store(live, std::sync::atomic::Ordering::Relaxed);
    live
}

/// The file's pages mapped into this process, by section: what it has
/// touched (with readahead and fault-around off, see `main`). Linux only:
/// elsewhere, nothing.
#[cfg(not(target_os = "linux"))]
fn touched(_: &[u8]) -> Vec<(String, usize, usize)> {
    Vec::new()
}

#[cfg(target_os = "linux")]
fn touched(map: &[u8]) -> Vec<(String, usize, usize)> {
    use std::io::{Read, Seek, SeekFrom};
    let page = 4096usize;
    let mut pagemap = std::fs::File::open("/proc/self/pagemap").expect("pagemap");
    let count = u32::from_le_bytes(map[8..12].try_into().unwrap()) as usize;
    let mut out = Vec::new();
    for i in 0..count {
        let e = &map[16 + 32 * i..48 + 32 * i];
        let tag = String::from_utf8_lossy(&e[..8]).trim_end_matches('\0').to_owned();
        let offset = u64::from_le_bytes(e[8..16].try_into().unwrap()) as usize;
        let len = u64::from_le_bytes(e[16..24].try_into().unwrap()) as usize;
        if len == 0 {
            continue;
        }
        let start = (map.as_ptr() as usize + offset) / page;
        let end = (map.as_ptr() as usize + offset + len).div_ceil(page);
        let mut entries = vec![0u8; (end - start) * 8];
        pagemap.seek(SeekFrom::Start(start as u64 * 8)).unwrap();
        pagemap.read_exact(&mut entries).unwrap();
        let present = entries.chunks_exact(8).filter(|c| u64::from_le_bytes((*c).try_into().unwrap()) >> 63 == 1).count();
        out.push((tag, present, end - start));
    }
    out
}

fn main() {
    // `--flag=value` as well as `--flag value`.
    let args: Vec<String> = std::env::args()
        .skip(1)
        .flat_map(|a| match a.split_once('=') {
            Some((f, v)) if a.starts_with("--") => vec![f.to_owned(), v.to_owned()],
            _ => vec![a],
        })
        .collect();
    let usage = || -> ! {
        eprintln!(
            "usage: akr check <file.akr> [queries]\n       akr route <file.akr> <lon,lat> <lon,lat> [--heading deg] [--avoid list] [--shortest | --eco [--electric]] [--line]\n       akr sites <file.akr> <minlon,minlat,maxlon,maxlat>"
        );
        std::process::exit(2)
    };
    if args.len() < 2 {
        usage();
    }
    let file = std::fs::File::open(&args[1]).expect("open");
    #[cfg(target_os = "linux")]
    if args.iter().any(|a| a == "--memory") {
        // Start cold: the file out of the page cache, so a fault can map
        // only the page it reads in (fault-around maps neighbours already
        // cached), and what's mapped after is what was touched.
        use std::os::fd::AsRawFd;
        let r = unsafe { libc::posix_fadvise(file.as_raw_fd(), 0, 0, libc::POSIX_FADV_DONTNEED) };
        assert_eq!(r, 0, "posix_fadvise");
    }
    let map = unsafe { memmap2::Mmap::map(&file) }.expect("map");
    if args.iter().any(|a| a == "--memory") {
        // And no readahead.
        map.advise(memmap2::Advice::Random).expect("madvise");
    }
    let g = Routing::new(&map).expect("parse");
    match args[0].as_str() {
        "check" => check(&g, &args),
        "route" if args.len() >= 4 => route(&g, &args, &map),
        "sites" if args.len() >= 3 => sites(&g, &args[2]),
        _ => usage(),
    }
}

fn lonlat(s: &str) -> [i32; 2] {
    let v: Vec<f64> = s.split(',').map(|x| x.trim().parse().expect("lon,lat")).collect();
    [(v[0] * 1e7).round() as i32, (v[1] * 1e7).round() as i32]
}

fn route(g: &Routing, args: &[String], map: &[u8]) {
    let memory = args.iter().any(|a| a == "--memory");
    let base = reset_peak();
    let flag = |name: &str| args.iter().position(|a| a == name).and_then(|i| args.get(i + 1));
    let heading: Option<f64> = flag("--heading").map(|h| h.parse().expect("heading"));
    let avoid = flag("--avoid").map_or("", |s| s.as_str());
    let prefs = Preferences {
        objective: if args.iter().any(|a| a == "--shortest") {
            Objective::Shortest
        } else if args.iter().any(|a| a == "--eco") {
            Objective::Economical
        } else {
            Objective::Fastest
        },
        avoid_highways: avoid.contains("highways"),
        avoid_tolls: avoid.contains("tolls"),
        avoid_ferries: avoid.contains("ferries"),
        avoid_unpaved: avoid.contains("unpaved"),
        powertrain: if args.iter().any(|a| a == "--electric") { Powertrain::Electric } else { Powertrain::Combustion },
    };
    let t = Instant::now();
    let weights = match annaiki_route::metric::precomputed(prefs) {
        Some(k) => Weights::precomputed(g, k).expect("precomputed weights"),
        None => overlay::customize(g, &Metric::new(g, prefs)),
    };
    let customized = t.elapsed();
    let from = plan::snap(g, lonlat(&args[2]), heading).expect("no road near the start");
    let to = plan::snap_destination(g, lonlat(&args[3])).expect("no road near the destination");
    if memory {
        let heap = PEAK.load(std::sync::atomic::Ordering::Relaxed) - base;
        let snapped: usize = touched(map).iter().map(|t| t.1).sum();
        println!("resident for snapping both ends: {} KB of the file, {} KB peak heap", snapped * 4, heap / 1024);
    }
    // Measuring allocates; what's measured from here starts after it.
    let base = reset_peak();
    let t = Instant::now();
    let mut q = Query::default();
    let Some(r) = plan::plan(g, &weights, prefs, from, heading, to, &mut q) else {
        println!("no route");
        return;
    };
    let planned = t.elapsed();
    if args.iter().any(|a| a == "--line") {
        let points: Vec<String> = r.line.iter().map(|c| format!("[{:.7},{:.7}]", c[0] as f64 / 1e7, c[1] as f64 / 1e7)).collect();
        println!("[{}]", points.join(","));
        return;
    }
    let plan_heap = PEAK.load(std::sync::atomic::Ordering::Relaxed) - base;
    let plan_pages = if memory { touched(map) } else { Vec::new() };
    let base = reset_peak();
    let guide = Guide::new(g);
    let steps = guide.steps(&r);
    let passed = guide.exits(&r);
    if let Some(locale) = args.iter().position(|a| a == "--speak").and_then(|i| args.get(i + 1)) {
        use annaiki_route::speech::{Voice, Voices};
        let voices = if locale == "local" { Voices::Local } else { Voices::Fixed(Voice::from_locale(locale).expect("a locale whose language is spoken")) };
        let places = Spoken { g, latin: annaiki_route::guidance::latin_names(g) };
        for (along, said) in annaiki_route::speech::Announcer::script(voices, g, &r, &steps, &places) {
            println!("{:>8.2} km  {:<6} {}", along / 1000.0, said.voice.tag(), said.text);
        }
        return;
    }
    if memory {
        let heap = PEAK.load(std::sync::atomic::Ordering::Relaxed) - base;
        let all = touched(map);
        let kb = |pages: usize| pages * 4;
        let total_plan: usize = plan_pages.iter().map(|t| t.1).sum();
        let total: usize = all.iter().map(|t| t.1).sum();
        println!("resident for the plan: {} KB of the file, {} KB peak heap", kb(total_plan), plan_heap / 1024);
        println!("with guidance and exits: {} KB of the file; {} KB peak heap for guidance, beside the route's", kb(total), heap / 1024);
        let mut by: Vec<&(String, usize, usize)> = all.iter().filter(|t| t.1 > 0).collect();
        by.sort_by_key(|t| std::cmp::Reverse(t.1));
        for (tag, present, pages) in by {
            println!("  {tag:<9} {:>8} KB of {:>9} KB", kb(*present), kb(*pages));
        }
    }
    println!(
        "{:.1} km, {:.0} min; {} segments, {} settled; weights {:.1?}, planned in {:.1?}",
        r.meters / 1000.0,
        r.seconds / 60.0,
        r.segments.len(),
        q.settled,
        customized,
        planned
    );
    // What it takes, by the typical car of each powertrain.
    let (e, c) = (annaiki_route::energy::ELECTRIC, annaiki_route::energy::COMBUSTION);
    let (de, dc) = (annaiki_route::energy::along(g, &r, &e), annaiki_route::energy::along(g, &r, &c));
    let (je, jc) = (de.last().copied().unwrap_or(0.0), dc.last().copied().unwrap_or(0.0));
    println!(
        "energy: {:.1} kWh ({:.0} Wh/km, {:.0}% of {:.0} kWh) electric; {:.2} L ({:.1} L/100 km) of petrol",
        e.quantity(je),
        je / 3.6 / r.meters.max(1.0),
        je / e.capacity * 100.0,
        e.quantity(e.capacity),
        c.quantity(jc),
        c.quantity(jc) / r.meters.max(1.0) * 1e5
    );
    for s in &steps {
        let lanes = if s.lanes.is_empty() { String::new() } else { format!("  lanes {}", lanes_text(&s.lanes)) };
        let shields: Vec<String> = s.routes.iter().map(|r| format!("{}{}", r.kind as char, r.number)).collect();
        println!(
            "{:>8.2} km  {}{}{}  (from {} ahead){}",
            s.at / 1000.0,
            guide.describe(s),
            if shields.is_empty() { String::new() } else { format!(" [{}]", shields.join(" ")) },
            if s.exit.is_empty() { String::new() } else { format!(" exit {}", s.exit) },
            g.conventions(s.vertex).distances.sign(s.advance),
            lanes
        );
    }
    for p in passed {
        let e = &g.exits[p.exit];
        println!(
            "{:>8.2} km  exit {:<6} {}{}",
            p.at / 1000.0,
            guide.exit_string(e.number),
            guide.exit_string(e.text),
            if p.taken { "  ← taken" } else { "" }
        );
    }
}

/// What a voice names steps with: the file's places, and names in the
/// Latin alphabet.
struct Spoken<'g, 'a> {
    g: &'g Routing<'a>,
    latin: std::collections::HashMap<String, &'a str>,
}

impl annaiki_route::speech::Places for Spoken<'_, '_> {
    fn conventions(&self, vertex: u32) -> annaiki_format::conventions::Conventions {
        self.g.conventions(vertex)
    }

    fn place(&self, vertex: u32) -> String {
        self.g.region(vertex).to_owned()
    }

    fn latin(&self, text: &str) -> Option<&str> {
        self.latin.get(text).copied()
    }
}

/// How far back a way through a site is followed, for the guidance before
/// it, and on past it, metres.
const SITE_BEFORE: f64 = 2500.0;
const SITE_AFTER: f64 = 600.0;

fn sites(g: &Routing, bbox: &str) {
    let b: Vec<f64> = bbox.split(',').map(|x| x.trim().parse().expect("minlon,minlat,maxlon,maxlat")).collect();
    let (lo, hi) = (lonlat(&format!("{},{}", b[0], b[1])), lonlat(&format!("{},{}", b[2], b[3])));
    let guide = Guide::new(g);
    let road = |s: u32| g.drivable(s) && !matches!(g.edge_of(s).class, CLASS_SERVICE | CLASS_TRACK);
    let major = |s: u32| g.edge_of(s).class <= CLASS_TERTIARY || g.edge_of(s).flags & EDGE_LINK != 0;
    let mut out = std::io::BufWriter::new(std::io::stdout().lock());
    for v in 0..g.vertices.len() as u32 {
        let c = g.vertices[v as usize].coord;
        if c[0] < lo[0] || c[1] < lo[1] || c[0] > hi[0] || c[1] > hi[1] {
            continue;
        }
        for a in g.reaching(v).filter(|&a| road(a)) {
            let outs: Vec<u32> = g.turns_from(a).filter(|&t| g.drivable(t) && g.original(t) != g.original(a) ^ 1).collect();
            if outs.len() < 2 || !(major(a) || outs.iter().any(|&t| major(t))) {
                continue;
            }
            let options: Vec<String> = outs.iter().map(|&t| format!("{:.1}", g.turn_angle(a, t))).collect();
            for &t in outs.iter().filter(|&&t| road(t)) {
                let mut before = follow(g, a, SITE_BEFORE, false);
                before.reverse();
                let after = follow(g, t, SITE_AFTER, true);
                let at = before.len();
                let segments: Vec<u32> = before.into_iter().chain([a, t]).chain(after).collect();
                let r = plan::along(g, PRECOMPUTED[0], segments);
                let steps = guide.steps(&r);
                let step = steps.iter().find(|s| s.index == at && !matches!(s.kind, Kind::Depart | Kind::Arrive(_)));
                let points = |range: std::ops::Range<f64>| -> String {
                    let pts: Vec<String> = r.line.iter().zip(&r.along).filter(|(_, d)| range.contains(d)).map(|(p, _)| format!("[{:.7},{:.7}]", p[0] as f64 * 1e-7, p[1] as f64 * 1e-7)).collect();
                    format!("[{}]", pts.join(","))
                };
                let end = r.segment_end[at];
                use std::io::Write;
                writeln!(
                    out,
                    "{{\"vertex\":{v},\"at\":[{:.7},{:.7}],\"region\":{},\"options\":[{}],\"angle\":{:.1},\"in\":{},\"out\":{},\"approach\":{},\"onward\":{},\"step\":{}}}",
                    c[0] as f64 * 1e-7,
                    c[1] as f64 * 1e-7,
                    json(g.region(v)),
                    options.join(","),
                    g.turn_angle(a, t),
                    road_json(g, a),
                    road_json(g, t),
                    points(end - SITE_BEFORE - 1.0..end + 0.5),
                    points(end - 0.5..end + SITE_AFTER),
                    step.map_or("null".to_owned(), |s| step_json(&guide, g, s)),
                )
                .unwrap();
            }
        }
    }
}

/// Segments on from `s` (back from it, unless `forward`), the straightest
/// way each time, for about `meters`.
fn follow(g: &Routing, s: u32, meters: f64, forward: bool) -> Vec<u32> {
    let mut out = Vec::new();
    let mut seen = std::collections::HashSet::from([g.original(s) / 2]);
    let (mut s, mut walked) = (s, 0.0);
    while walked < meters {
        let next = if forward {
            g.turns_from(s).filter(|&t| g.drivable(t)).min_by_key(|&t| straightness(g, s, t))
        } else {
            g.turns_to(s).filter(|&p| g.drivable(p)).min_by_key(|&p| straightness(g, p, s))
        };
        let Some(n) = next.filter(|&n| seen.insert(g.original(n) / 2)) else { break };
        walked += g.edge_of(n).length as f64;
        out.push(n);
        s = n;
    }
    out
}

/// A turn's rank for following a road: the same way first, then the
/// straightest.
fn straightness(g: &Routing, a: u32, b: u32) -> (bool, i64) {
    (g.edge_of(a).way != g.edge_of(b).way, (g.turn_angle(a, b).abs() * 10.0) as i64)
}

fn json(s: &str) -> String {
    let mut o = String::from('"');
    for c in s.chars() {
        match c {
            '"' => o.push_str("\\\""),
            '\\' => o.push_str("\\\\"),
            c if (c as u32) < 0x20 => o.push_str(&format!("\\u{:04x}", c as u32)),
            c => o.push(c),
        }
    }
    o.push('"');
    o
}

/// A road as the routing file has it, the way `s` drives it.
fn road_json(g: &Routing, s: u32) -> String {
    let (e, back) = g.segment_edge(s);
    let edge = &g.edges[e as usize];
    let w = &g.ways[edge.way as usize];
    let d = back as usize;
    let region = g.region(edge.to);
    let routes: Vec<String> = annaiki_format::signs::decode_routes(g.str(w.routes)).iter().filter(|r| !r.number.is_empty()).map(|r| json(&route_name_in(r, region))).collect();
    format!(
        "{{\"segment\":{s},\"class\":{},\"link\":{},\"freeway\":{},\"roundabout\":{},\"oneway\":{},\"name\":{},\"routes\":[{}],\"destination\":{},\"destination_ref\":{},\"turn_lanes\":{},\"destination_lanes\":{},\"junction_ref\":{},\"lanes\":{},\"maxspeed\":{},\"speed\":{},\"length\":{:.1}}}",
        edge.class,
        edge.flags & EDGE_LINK != 0,
        edge.flags & EDGE_LIMITED_ACCESS != 0,
        edge.flags & EDGE_ROUNDABOUT != 0,
        edge.speed[1 - d] == 0,
        json(g.str(w.name)),
        routes.join(","),
        json(g.str(w.destination[d])),
        json(g.str(w.destination_ref[d])),
        json(g.str(w.turn_lanes[d])),
        json(g.str(w.destination_lanes[d])),
        json(g.str(w.junction_ref)),
        w.lanes[d],
        edge.maxspeed[d],
        edge.speed[d],
        edge.length,
    )
}

fn step_json(guide: &Guide, g: &Routing, s: &Step) -> String {
    let kind = match s.kind {
        Kind::Turn(d) => format!("turn {}", d.words()),
        Kind::Continue => "continue".to_owned(),
        Kind::Keep(l) => format!("keep {}", if l { "left" } else { "right" }),
        Kind::Exit(l) => format!("exit {}", if l { "left" } else { "right" }),
        Kind::Roundabout(n) => format!("roundabout {n}"),
        Kind::UTurn => "uturn".to_owned(),
        Kind::Ferry => "ferry".to_owned(),
        Kind::Depart | Kind::Arrive(_) => String::new(),
    };
    let region = g.region(s.vertex);
    let names = |rs: &[annaiki_format::signs::Route]| rs.iter().map(|r| json(&route_name_in(r, region))).collect::<Vec<_>>().join(",");
    format!(
        "{{\"kind\":{},\"text\":{},\"name\":{},\"routes\":[{}],\"to_routes\":[{}],\"destination\":{},\"exit\":{},\"lanes\":{},\"advance\":{:.0},\"advance_text\":{},\"freeway\":{}}}",
        json(&kind),
        json(&guide.describe(s)),
        json(&s.name),
        names(&s.routes),
        names(&s.to_routes),
        json(&s.destination),
        json(&s.exit),
        json(&lanes_text(&s.lanes)),
        s.advance,
        json(&g.conventions(s.vertex).distances.sign(s.advance)),
        s.freeway,
    )
}

/// Bytes a plain search may take for each segment it labels: its label and
/// map slot, and heap entries.
const PLAIN_BYTES: u64 = 64;

/// Bytes free to use: half what's available, within this process's cgroup
/// limit if it has one.
fn memory_budget() -> u64 {
    let field = |text: &str, key: &str| -> Option<u64> {
        text.lines().find_map(|l| l.strip_prefix(key)).and_then(|v| v.split_whitespace().next()?.parse().ok())
    };
    let mut free = std::fs::read_to_string("/proc/meminfo").ok().and_then(|m| field(&m, "MemAvailable:")).map_or(u64::MAX, |kb| kb * 1024);
    let cgroup = std::fs::read_to_string("/proc/self/cgroup").ok().and_then(|c| c.lines().find_map(|l| l.strip_prefix("0::").map(str::to_owned)));
    if let Some(dir) = cgroup.map(|c| format!("/sys/fs/cgroup{c}")) {
        let read = |f: &str| std::fs::read_to_string(format!("{dir}/{f}")).ok().and_then(|v| v.trim().parse::<u64>().ok());
        if let (Some(max), Some(used)) = (read("memory.max"), read("memory.current")) {
            free = free.min(max.saturating_sub(used));
        }
    }
    free / 2
}

fn check(g: &Routing, args: &[String]) {
    let usage = || -> ! { std::process::exit(2) };
    let n: usize = args.get(2).map_or(200, |s| s.parse().unwrap_or_else(|_| usage()));
    for (k, prefs) in PRECOMPUTED.iter().enumerate() {
        let metric = Metric::new(g, *prefs);
        let stored = Weights::precomputed(g, k).expect("precomputed weights");
        let t = Instant::now();
        let fresh = overlay::customize(g, &metric);
        eprintln!("{prefs:?}: customized in {:.1?}; matches the file: {}", t.elapsed(), fresh.levels == stored.levels);
        let mut rng = 0x2545_F491_4F6C_DD1Du64;
        let mut next = || {
            rng ^= rng << 13;
            rng ^= rng >> 7;
            rng ^= rng << 17;
            rng
        };
        let segments = g.segments() as u64;
        let mut pairs = Vec::with_capacity(n);
        while pairs.len() < n {
            let (s, t) = ((next() % segments) as u32, (next() % segments) as u32);
            if g.drivable(s) && g.drivable(t) && !g.is_copy(s) && !g.is_copy(t) {
                pairs.push((s, t));
            }
        }
        // As many at once as memory holds the plain searches of, each of
        // which may label every segment.
        let threads = (memory_budget() / (g.segments() as u64 * PLAIN_BYTES).max(1)).clamp(1, rayon::current_num_threads() as u64);
        let pool = rayon::ThreadPoolBuilder::new().num_threads(threads as usize).build().expect("thread pool");
        // Each query: whether both searches agree (Some(true)), find nothing
        // (Some(false)), or differ (None); settled; overlay and plain seconds.
        let results: Vec<(Option<bool>, usize, f64, f64)> = pool.install(|| pairs
            .par_iter()
            .map_init(Query::default, |q, &(s, t)| {
                let src = [(s, metric.segment(s) as i64 / 2)];
                let dst = [(t, -(metric.segment(t) as i64 / 2))];
                let c = Instant::now();
                let a = q.run(g, &metric, &stored, &src, &dst);
                let overlay_time = c.elapsed().as_secs_f64();
                let c = Instant::now();
                let b = dijkstra(g, &metric, &src, &dst);
                let plain_time = c.elapsed().as_secs_f64();
                let outcome = match (&a, &b) {
                    (None, None) => Some(false),
                    (Some(a), Some(b)) if a.cost == b.cost => {
                        // The path drives every turn it says it does, and costs
                        // what it says.
                        let mut total = src[0].1 + dst[0].1;
                        for p in a.segments.windows(2) {
                            assert!(g.turns_from(p[0]).any(|x| x == p[1]), "no turn {} → {}", p[0], p[1]);
                            total += (metric.turn(p[0], p[1]) + metric.segment(p[1])) as i64;
                        }
                        assert_eq!(total, a.cost, "path cost");
                        Some(true)
                    }
                    _ => {
                        eprintln!("MISMATCH {s} → {t}: overlay {:?} plain {:?}", a.as_ref().map(|p| p.cost), b.as_ref().map(|p| p.cost));
                        None
                    }
                };
                (outcome, q.settled, overlay_time, plain_time)
            })
            .collect());
        let same = results.iter().filter(|r| r.0 == Some(true)).count();
        let none = results.iter().filter(|r| r.0 == Some(false)).count();
        let settled: usize = results.iter().map(|r| r.1).sum();
        let overlay_time: f64 = results.iter().map(|r| r.2).sum();
        let plain_time: f64 = results.iter().map(|r| r.3).sum();
        eprintln!(
            "  {n} queries, {threads} at a time: {same} same, {none} unreachable both ways; overlay {:.2} ms and {} settled a query, plain search {:.1} ms",
            overlay_time / n as f64 * 1e3,
            settled / n,
            plain_time / n as f64 * 1e3
        );
    }
}

