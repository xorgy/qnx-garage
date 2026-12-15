//! Search file tools:
//! - `aks eval <file.aks> [n]` finds `n` of the file's own addresses and
//!   places, asked for as people write them (with the town, abbreviated,
//!   without the town near it, misspelt, in lowercase), and reports how
//!   often the right one comes first, or in the top five, and how long it
//!   takes.
//! - `aks find <file.aks> <query> [--routing file.akr] [--limit n]` and
//!   where to look: `--near lon,lat [--heading deg]` (the car there),
//!   `--point lon,lat` (by distance from it, with drive times from
//!   `--near` if given), `--route lon,lat lon,lat [--progress km]
//!   [--detour min] [--horizon min]` (along a route planned between the
//!   two), or `--view lon,lat`. `--avoid`, `--shortest`, `--eco` and `--electric` as for
//!   routes. With `--memory`, it starts cold and reports what the search
//!   needed resident, as `akr route --memory` does; with `--repeat n`, how
//!   long it takes warm.

use annaiki_route::file::Routing;
use annaiki_route::energy::Powertrain;
use annaiki_route::metric::{Objective, Preferences};
use annaiki_route::overlay::{self, Weights};
use annaiki_route::plan;
use annaiki_route::query::Query;
use annaiki_search::file::SearchFile;
use annaiki_search::query::{Around, Request, Searcher};
use std::time::Instant;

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

fn reset_peak() -> usize {
    let live = LIVE.load(std::sync::atomic::Ordering::Relaxed);
    PEAK.store(live, std::sync::atomic::Ordering::Relaxed);
    live
}

/// Pages of a mapping present in this process (Linux; elsewhere none).
#[cfg(target_os = "linux")]
fn resident(map: &[u8]) -> usize {
    use std::io::{Read, Seek, SeekFrom};
    let page = 4096usize;
    let mut pagemap = std::fs::File::open("/proc/self/pagemap").expect("pagemap");
    let start = map.as_ptr() as usize / page;
    let end = (map.as_ptr() as usize + map.len()).div_ceil(page);
    let mut entries = vec![0u8; (end - start) * 8];
    pagemap.seek(SeekFrom::Start(start as u64 * 8)).unwrap();
    pagemap.read_exact(&mut entries).unwrap();
    entries.chunks_exact(8).filter(|c| u64::from_le_bytes((*c).try_into().unwrap()) >> 63 == 1).count()
}

#[cfg(not(target_os = "linux"))]
fn resident(_: &[u8]) -> usize {
    0
}

/// [`resident`] for each section of a pod file.
fn by_section(map: &[u8]) -> Vec<(String, usize)> {
    let count = u32::from_le_bytes(map[8..12].try_into().unwrap()) as usize;
    let mut out: Vec<(String, usize)> = (0..count)
        .filter_map(|i| {
            let e = &map[16 + 32 * i..48 + 32 * i];
            let tag = String::from_utf8_lossy(&e[..8]).trim_end_matches('\0').to_owned();
            let offset = u64::from_le_bytes(e[8..16].try_into().unwrap()) as usize;
            let len = u64::from_le_bytes(e[16..24].try_into().unwrap()) as usize;
            let pages = resident(&map[offset..offset + len]);
            (pages > 0).then_some((tag, pages * 4))
        })
        .collect();
    out.sort_by_key(|s| std::cmp::Reverse(s.1));
    out
}

/// Map a file; for measuring, cold and without readahead.
fn open(path: &str, cold: bool) -> memmap2::Mmap {
    let file = std::fs::File::open(path).unwrap_or_else(|e| panic!("{path}: {e}"));
    #[cfg(target_os = "linux")]
    if cold {
        use std::os::fd::AsRawFd;
        unsafe { libc::posix_fadvise(file.as_raw_fd(), 0, 0, libc::POSIX_FADV_DONTNEED) };
    }
    let map = unsafe { memmap2::Mmap::map(&file) }.expect("map");
    if cold {
        map.advise(memmap2::Advice::Random).expect("madvise");
    }
    map
}

fn lonlat(s: &str) -> [i32; 2] {
    let v: Vec<f64> = s.split(',').map(|x| x.trim().parse().expect("lon,lat")).collect();
    [(v[0] * 1e7).round() as i32, (v[1] * 1e7).round() as i32]
}

fn minutes(s: f64) -> String {
    if s < 60.0 { format!("{s:.0} s") } else { format!("{:.1} min", s / 60.0) }
}

/// How well the file finds its own addresses and places, asked for the
/// ways people write them: `n` of each, picked at random.
fn eval(file: &SearchFile, g: &Routing, n: usize) {
    let searcher = Searcher::new(file, g);
    let weights = Weights::precomputed(g, 0).expect("weights");
    let mut rng = 0x9E37_79B9_7F4A_7C15u64;
    let mut next = move || {
        rng ^= rng << 13;
        rng ^= rng >> 7;
        rng ^= rng << 17;
        rng
    };
    // Kinds of query: a name for the counts, and how many found first,
    // in the top five, and how long they took.
    let kinds = ["address, town", "abbreviated, town", "address near", "misspelt, town", "lowercase", "place, town", "place near"];
    let mut tally = vec![(0usize, 0usize, 0usize, Vec::<f64>::new()); kinds.len()];
    let mut misses: Vec<String> = Vec::new();
    let shards = file.shards.len() as u64;
    let mut done = 0;
    while done < n {
        let id = (next() % shards) as u32;
        let (streets, pois) = (file.streets(id), file.pois(id));
        let with: Vec<&annaiki_search::file::Street> = streets.iter().filter(|s| s.addresses > 0).collect();
        let named: Vec<&annaiki_search::file::Poi> = pois.iter().filter(|p| !p.name.is_empty() && p.name.len() > 3).collect();
        if with.is_empty() || named.is_empty() {
            continue;
        }
        done += 1;
        let st = with[(next() % with.len() as u64) as usize];
        let (addresses, _) = annaiki_search::file::decode_addresses(&file.addresses(id), st);
        let a = &addresses[(next() % addresses.len() as u64) as usize];
        let town = searcher.place_line(&st.localities);
        let town = town.split(',').next().unwrap_or("").to_owned();
        let number = a.written();
        // Somewhere else in the region to be, and somewhere close by.
        let away = [a.point[0] + 1_500_000, a.point[1] - 1_000_000];
        let close = [a.point[0] + 15_000, a.point[1] + 10_000];
        // The longest word of the name proper misspelt, two letters swapped.
        let misspelt = {
            let mut w: Vec<String> = st.name.split(' ').map(str::to_owned).collect();
            let proper = |x: &String| x.len() >= 6 && !annaiki_search::text::is_weak(annaiki_search::text::canonical(&x.to_lowercase()));
            if let Some(long) = w.iter_mut().filter(|x| proper(x)).max_by_key(|x| x.len()) {
                let mut c: Vec<char> = long.chars().collect();
                let i = c.len() / 2;
                c.swap(i - 1, i);
                *long = c.into_iter().collect();
            }
            w.join(" ")
        };
        let p = named[(next() % named.len() as u64) as usize];
        let ptown = searcher.place_line(&p.localities);
        let ptown = ptown.split(',').next().unwrap_or("").to_owned();
        let queries = [
            (format!("{number} {}, {town}", st.name), Around::View(Some(away)), a.point, true),
            (format!("{number} {}, {town}", annaiki_format::abbrev::abbreviate(&st.name)), Around::View(Some(away)), a.point, true),
            (format!("{number} {}", st.name), Around::Car { at: close, heading: None }, a.point, true),
            (format!("{number} {misspelt}, {town}"), Around::View(Some(away)), a.point, true),
            (format!("{number} {} {town}", st.name).to_lowercase().replace(['.', ','], ""), Around::View(Some(away)), a.point, true),
            (format!("{}, {ptown}", p.name), Around::View(Some(away)), p.point, false),
            (p.name.clone(), Around::Car { at: [p.point[0] + 15_000, p.point[1] + 10_000], heading: None }, p.point, false),
        ];
        for (k, (q, around, at, address)) in queries.into_iter().enumerate() {
            if q.trim_end().ends_with(',') || q.contains(" , ") || q.starts_with(", ") {
                continue;
            }
            if k == 3 && !misspelt.contains(|c: char| c.is_alphabetic()) || (k == 3 && misspelt == st.name) {
                continue;
            }
            let t = Instant::now();
            let (hits, _) = searcher.search(&Request { text: &q, around, limit: 5, prefs: Preferences::default(), weights: Some(&weights) });
            tally[k].3.push(t.elapsed().as_secs_f64() * 1e3);
            tally[k].0 += 1;
            // Found: at the place (an address's own point, or a place within
            // a short walk of it).
            let right = |h: &annaiki_search::query::Hit| {
                let d = plan::meters(h.point, at);
                if address { h.what == annaiki_search::query::What::Address && d < 30.0 } else { d < 150.0 }
            };
            match hits.iter().position(right) {
                Some(0) => {
                    tally[k].1 += 1;
                    tally[k].2 += 1;
                }
                Some(_) => tally[k].2 += 1,
                None => {
                    if misses.len() < 40 {
                        misses.push(format!("{:<18} {q:?} → {}", kinds[k], hits.first().map_or("nothing".into(), |h| format!("{} — {}", h.name, h.detail))));
                    }
                }
            }
        }
    }
    for m in &misses {
        println!("miss: {m}");
    }
    println!("{:<20} {:>6} {:>8} {:>8} {:>9} {:>9}", "query", "asked", "first", "top 5", "median", "p95");
    for (k, (asked, first, top, mut ms)) in tally.into_iter().enumerate() {
        ms.sort_by(f64::total_cmp);
        let q = |f: f64| ms.get(((ms.len() as f64 * f) as usize).min(ms.len().saturating_sub(1))).copied().unwrap_or(0.0);
        println!(
            "{:<20} {asked:>6} {:>7.1}% {:>7.1}% {:>7.1}ms {:>7.1}ms",
            kinds[k],
            100.0 * first as f64 / asked.max(1) as f64,
            100.0 * top as f64 / asked.max(1) as f64,
            q(0.5),
            q(0.95)
        );
    }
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
    if args.first().map(String::as_str) == Some("eval") && args.len() >= 2 {
        let smap = open(&args[1], false);
        let rpath = std::path::Path::new(&args[1]).with_extension("akr");
        let rmap = open(&rpath.to_string_lossy(), false);
        let file = SearchFile::new(&smap).expect("search file");
        let g = Routing::new(&rmap).expect("routing file");
        eval(&file, &g, args.get(2).map_or(200, |n| n.parse().expect("count")));
        return;
    }
    let usage = || -> ! {
        eprintln!(
            "usage: aks find <file.aks> <query> [--routing file.akr] [--limit n] [--near lon,lat [--heading deg]] [--point lon,lat] \
             [--route lon,lat lon,lat [--progress km] [--detour min] [--horizon min]] [--view lon,lat] [--memory] [--repeat n]"
        );
        std::process::exit(2)
    };
    if args.len() < 3 || args[0] != "find" {
        usage();
    }
    let flag = |name: &str| args.iter().position(|a| a == name).and_then(|i| args.get(i + 1));
    let memory = args.iter().any(|a| a == "--memory");
    let routing_path = flag("--routing").cloned().unwrap_or_else(|| std::path::Path::new(&args[1]).with_extension("akr").to_string_lossy().into_owned());
    let smap = open(&args[1], memory);
    let rmap = open(&routing_path, memory);
    let file = SearchFile::new(&smap).expect("search file");
    let g = Routing::new(&rmap).expect("routing file");
    if !file.matches(&g) {
        eprintln!("{} was built against another routing file than {routing_path}", args[1]);
        std::process::exit(1);
    }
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
    let heading: Option<f64> = flag("--heading").map(|h| h.parse().expect("heading"));
    let near = flag("--near").map(|s| lonlat(s));
    let limit: usize = flag("--limit").map_or(10, |s| s.parse().expect("limit"));
    // A route to search along.
    let route = flag("--route").map(|from| {
        let i = args.iter().position(|a| a == "--route").unwrap();
        let to = args.get(i + 2).unwrap_or_else(|| usage());
        let weights = match annaiki_route::metric::precomputed(prefs) {
            Some(k) => Weights::precomputed(&g, k).expect("weights"),
            None => overlay::customize(&g, &annaiki_route::metric::Metric::new(&g, prefs)),
        };
        let a = plan::snap(&g, lonlat(from), None).expect("no road near the route's start");
        let b = plan::snap_destination(&g, lonlat(to)).expect("no road near the route's end");
        let r = plan::plan(&g, &weights, prefs, a, None, b, &mut Query::default()).expect("no route");
        eprintln!("route: {:.1} km, {:.0} min", r.meters / 1000.0, r.seconds / 60.0);
        r
    });
    let around = if let Some(r) = &route {
        Around::Route {
            route: r,
            progress: flag("--progress").map_or(0.0, |k| k.parse::<f64>().expect("km") * 1000.0),
            horizon: flag("--horizon").map_or(60.0, |m| m.parse::<f64>().expect("minutes")) * 60.0,
            detour: flag("--detour").map_or(10.0, |m| m.parse::<f64>().expect("minutes")) * 60.0,
        }
    } else if let Some(p) = flag("--point") {
        Around::Point { at: lonlat(p), car: near.map(|n| (n, heading)) }
    } else if let Some(n) = near {
        Around::Car { at: n, heading }
    } else {
        Around::View(flag("--view").map(|s| lonlat(s)))
    };
    let searcher = Searcher::new(&file, &g);
    let weights = if args.iter().any(|a| a == "--no-overlay") {
        None
    } else {
        Some(match annaiki_route::metric::precomputed(prefs) {
            Some(k) => Weights::precomputed(&g, k).expect("weights"),
            None => overlay::customize(&g, &annaiki_route::metric::Metric::new(&g, prefs)),
        })
    };
    let req = Request { text: &args[2], around, limit, prefs, weights: weights.as_ref() };
    let base = reset_peak();
    let t = Instant::now();
    let (hits, stats) = searcher.search(&req);
    let took = t.elapsed();
    let heap = PEAK.load(std::sync::atomic::Ordering::Relaxed) - base;
    for (i, h) in hits.iter().enumerate() {
        let mut how = Vec::new();
        if h.meters > 0.0 {
            how.push(if h.meters < 1000.0 { format!("{:.0} m", h.meters) } else { format!("{:.1} km", h.meters / 1000.0) });
        }
        if let Some(s) = h.seconds {
            how.push(format!("drive {}", minutes(s)));
        }
        if let Some(d) = h.detour {
            how.push(format!("+{}", minutes(d)));
        }
        if let Some(a) = h.ahead {
            how.push(format!("{:.1} km ahead", a / 1000.0));
        }
        if let Some(n) = h.number {
            how.push(format!("{n:?}").to_lowercase());
        }
        if let Some(a) = h.access {
            how.push(match a.side {
                1 => "right of its road".into(),
                -1 => "left of its road".into(),
                _ => "on its road".into(),
            });
        }
        println!(
            "{:>2}. {:<8} {}{}  [{}]  {:.5},{:.5}  score {:.2}",
            i + 1,
            format!("{:?}", h.what).to_lowercase(),
            h.name,
            if h.detail.is_empty() { String::new() } else { format!(" — {}", h.detail) },
            how.join(", "),
            h.point[0] as f64 * 1e-7,
            h.point[1] as f64 * 1e-7,
            h.score
        );
        if !h.ids.is_empty() {
            println!("      {}", h.ids().map(|(k, v)| format!("{k}={v}")).collect::<Vec<_>>().join("; "));
        }
    }
    let (frames, bytes) = file.unpacked();
    println!(
        "{} results in {:.2?}: {} readings, {} shards read ({frames} frames, {} KB unpacked), {} candidates, {} road segments searched",
        hits.len(),
        took,
        stats.readings,
        stats.shards,
        bytes / 1024,
        stats.candidates,
        stats.settled
    );
    if memory {
        println!(
            "resident: {} KB of the search file, {} KB of the routing file; {} KB peak heap",
            resident(&smap) * 4,
            resident(&rmap) * 4,
            heap / 1024
        );
        let show = |name: &str, map: &[u8]| {
            let parts: Vec<String> = by_section(map).iter().take(8).map(|(t, kb)| format!("{t} {kb} KB")).collect();
            println!("  {name}: {}", parts.join(", "));
        };
        show("search", &smap);
        show("routing", &rmap);
    }
    if let Some(n) = flag("--repeat").map(|n| n.parse::<usize>().expect("repeat")) {
        let t = Instant::now();
        for _ in 0..n {
            std::hint::black_box(searcher.search(&req));
        }
        println!("warm: {:.2?} a search", t.elapsed() / n as u32);
    }
}
