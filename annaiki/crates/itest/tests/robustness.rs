//! What goes wrong around the app: files missing, mismatched or damaged,
//! odd queries, places off the map, a map with no roads, and searches that
//! fail or arrive late.

use annaiki::nav::{Destination, Nav, Where};
use annaiki::ui::shell::Page;
use annaiki_format::archive::Archive;
use annaiki_route::file::Routing;
use annaiki_search::file::SearchFile;
use annaiki_itest::*;
use std::path::{Path, PathBuf};
use std::sync::LazyLock;
use std::time::{Duration, Instant};

/// Main Street east, Oak Street south from b, a café on Oak.
fn town() -> Map {
    let mut m = Map::grid(
        100.0,
        "
        a---b---c
            |
            d---e
        ",
    );
    m.way("abc", &[("highway", "primary"), ("name", "Main Street")]);
    m.way("bde", &[("highway", "residential"), ("name", "Oak Street")]);
    m.point_near('e', 10.0, 15.0, &[("amenity", "cafe"), ("name", "Bean There")]);
    m
}

static TOWN: LazyLock<Fixture> = LazyLock::new(|| Fixture::build(&town()));

/// Another town, its routing file different.
static OTHER: LazyLock<Fixture> = LazyLock::new(|| {
    let mut m = Map::grid(80.0, "f---g---h---i");
    m.way("fghi", &[("highway", "secondary"), ("name", "River Road")]);
    m.point_near('h', 0.0, 20.0, &[("shop", "bakery"), ("name", "Crumbs")]);
    Fixture::build(&m)
});

/// A directory of the test's own, gone when dropped.
struct Dir(PathBuf);

impl Dir {
    fn new(name: &str) -> Self {
        let d = std::env::temp_dir().join(format!("annaiki-robust-{}-{name}", std::process::id()));
        let _ = std::fs::remove_dir_all(&d);
        std::fs::create_dir_all(&d).unwrap();
        Dir(d)
    }
}

impl Drop for Dir {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.0);
    }
}

/// Bytes as a mapping would give them: aligned, for the program's life.
fn aligned(bytes: &[u8]) -> &'static [u8] {
    let words: &'static mut [u128] = Box::leak(vec![0u128; bytes.len().div_ceil(16)].into_boxed_slice());
    let out: &'static mut [u8] = bytemuck_bytes(words);
    out[..bytes.len()].copy_from_slice(bytes);
    &out[..bytes.len()]
}

fn bytemuck_bytes(w: &'static mut [u128]) -> &'static mut [u8] {
    let len = w.len() * 16;
    // u128 is plain bytes, sixteen to one.
    unsafe { std::slice::from_raw_parts_mut(w.as_mut_ptr() as *mut u8, len) }
}

/// What opening some bytes did: opened, refused, or panicked.
#[derive(Debug, PartialEq)]
enum Opened {
    Ok,
    Refused,
    Panicked,
}

fn opened<T, E>(f: impl FnOnce() -> Result<T, E>) -> Opened {
    match std::panic::catch_unwind(std::panic::AssertUnwindSafe(f)) {
        Ok(Ok(_)) => Opened::Ok,
        Ok(Err(_)) => Opened::Refused,
        Err(_) => Opened::Panicked,
    }
}

fn routing(bytes: &[u8]) -> Opened {
    let b = aligned(bytes);
    opened(|| Routing::new(b))
}

fn search(bytes: &[u8]) -> Opened {
    let b = aligned(bytes);
    opened(|| SearchFile::new(b))
}

fn archive(bytes: &[u8]) -> Opened {
    let b = aligned(bytes);
    opened(|| Archive::new(b))
}

/// The routing file alone in a directory of its own.
fn alone(dir: &Dir) -> PathBuf {
    let akr = dir.0.join("map.akr");
    std::fs::copy(&TOWN.akr, &akr).unwrap();
    akr
}

mod no_search_file {
    use super::*;

    /// A routing file with no search file beside it.
    /// Navigation opens without search; searches answer nothing.
    #[test]
    fn searches_answer_nothing() {
        let d = Dir::new("nosearch");
        let mut n = Nav::open(&alone(&d)).unwrap();
        assert!(n.search.is_none());
        let at = TOWN.map.ll('a');
        assert!(n.search_now("bean", Where::Car { at, heading: None }).is_empty());
        assert!(n.find("bean", Some((at, None)), None, 5).is_empty());
        assert!(n.finder().is_none());
    }

    /// Asking for a route to words with no search file.
    /// Nothing's planned, and no route is made up.
    #[test]
    fn route_to_words_fails() {
        let d = Dir::new("nosearch-words");
        let mut n = Nav::open(&alone(&d)).unwrap();
        assert!(!n.plan_to(TOWN.map.ll('a'), None, &Destination::Find("Bean There".into())));
        assert!(n.route.is_none());
        assert!(n.plan(TOWN.map.ll('a'), None, TOWN.map.ll('e')), "routes by position still plan");
    }

    /// Opening search in the viewer with no search file.
    /// The sheet doesn't stay open: there's nothing to search.
    #[test]
    fn sheet_stays_closed() {
        let d = Dir::new("nosearch-sheet");
        let akr = alone(&d);
        let mut sim = Sim::open(&akr, None, Options { at: TOWN.map.ll('a'), ..Default::default() }, d.0.join("state"));
        sim.key(keys::SLASH);
        sim.run(0.5);
        assert_eq!(sim.shell().page(), Page::Closed);
        sim.ctrl(keys::F);
        sim.run(0.5);
        assert_eq!(sim.shell().page(), Page::Closed);
    }
}

mod mismatched_search_file {
    use super::*;

    /// A search file built against another routing file.
    /// It says it doesn't match.
    #[test]
    fn matches_only_its_own() {
        assert!(TOWN.search().matches(TOWN.routing()));
        assert!(OTHER.search().matches(OTHER.routing()));
        assert!(!OTHER.search().matches(TOWN.routing()));
        assert!(!TOWN.search().matches(OTHER.routing()));
    }

    /// Another map's search file put beside a routing file.
    /// It isn't used: its places would be on roads that aren't there.
    #[test]
    fn refused_beside_the_wrong_routing_file() {
        let d = Dir::new("mismatch");
        let akr = alone(&d);
        std::fs::copy(&OTHER.aks, akr.with_extension("aks")).unwrap();
        let mut n = Nav::open(&akr).unwrap();
        assert!(n.search.is_none());
        assert!(n.search_now("crumbs", Where::Car { at: TOWN.map.ll('a'), heading: None }).is_empty());
    }

    /// The same map built twice.
    /// Each build's search file matches the other's routing file.
    #[test]
    fn rebuilt_files_match() {
        let again = Fixture::build(&town());
        assert!(again.search().matches(TOWN.routing()));
        assert!(TOWN.search().matches(again.routing()));
    }
}

mod damaged_files {
    use super::*;

    fn read(p: &Path) -> Vec<u8> {
        std::fs::read(p).unwrap()
    }

    /// Byte offset of a section's table entry, by name.
    fn entry(bytes: &[u8], name: &str) -> usize {
        let count = u32::from_le_bytes(bytes[8..12].try_into().unwrap()) as usize;
        (0..count).map(|i| 16 + i * 32).find(|&at| bytes[at..at + 8].starts_with(name.as_bytes()) && (name.len() == 8 || bytes[at + name.len()] == 0)).expect("no such section")
    }

    /// Empty, tiny, random, and another kind's files.
    /// Each kind of file refuses what isn't one of its own, without panicking.
    #[test]
    fn not_the_file() {
        let noise: Vec<u8> = (0..4096u32).map(|i| (i.wrapping_mul(2_654_435_761) >> 13) as u8).collect();
        let (akr, aks) = (read(&TOWN.akr), read(&TOWN.aks));
        for (what, bytes) in [("empty", &[][..]), ("7 bytes", &[1u8; 7][..]), ("noise", &noise[..]), ("a search file", &aks[..])] {
            assert_eq!(routing(bytes), Opened::Refused, "routing file from {what}");
        }
        for (what, bytes) in [("empty", &[][..]), ("noise", &noise[..]), ("a routing file", &akr[..])] {
            assert_eq!(search(bytes), Opened::Refused, "search file from {what}");
            assert_eq!(archive(bytes), Opened::Refused, "archive from {what}");
        }
        assert_eq!(routing(&akr), Opened::Ok);
        assert_eq!(search(&aks), Opened::Ok);
    }

    /// Files cut short at any point.
    /// Each is refused, not read past its end.
    #[test]
    fn truncated() {
        for (path, open) in [(&TOWN.akr, routing as fn(&[u8]) -> Opened), (&TOWN.aks, search)] {
            let bytes = read(path);
            for cut in [16, 40, 100, bytes.len() / 3, bytes.len() / 2, bytes.len() - 17] {
                assert_eq!(open(&bytes[..cut]), Opened::Refused, "{} cut to {cut} of {}", path.display(), bytes.len());
            }
        }
    }

    /// A routing file damaged on disk, opened as the viewer opens it.
    /// The error is reported; the viewer doesn't fall over.
    #[test]
    fn nav_reports_damage() {
        let d = Dir::new("damaged");
        let p = d.0.join("map.akr");
        let bytes = read(&TOWN.akr);
        std::fs::write(&p, &bytes[..bytes.len() / 2]).unwrap();
        assert!(Nav::open(&p).is_err());
        std::fs::write(&p, b"AKROUTE\x01").unwrap();
        assert!(Nav::open(&p).is_err());
        assert!(Nav::open(&d.0.join("missing.akr")).is_err());
        assert!(Nav::beside(&d.0.join("missing.akt")).is_none());
    }

    /// A section whose length isn't a whole number of its records.
    /// The file is refused.
    #[test]
    fn ragged_section() {
        let mut bytes = read(&TOWN.akr);
        let at = entry(&bytes, "meta");
        let len = u64::from_le_bytes(bytes[at + 16..at + 24].try_into().unwrap());
        bytes[at + 16..at + 24].copy_from_slice(&(len - 1).to_le_bytes());
        assert_eq!(routing(&bytes), Opened::Refused);
    }

    /// A section whose length overflows past the end of addressable memory.
    /// The file is refused.
    #[test]
    fn overflowing_section() {
        let mut bytes = read(&TOWN.akr);
        let at = entry(&bytes, "meta");
        bytes[at + 16..at + 24].copy_from_slice(&(u64::MAX - 8).to_le_bytes());
        assert_eq!(routing(&bytes), Opened::Refused);
    }
}

mod odd_queries {
    use super::*;

    const ODD: [&str; 12] = ["", "   ", "\t\n", "!!!,,,...", "☕", "東京駅", "مقهى", "🏳️‍🌈🏳️‍🌈", "\u{0}\u{7}", "12345", "#", "Apt"];

    /// Searches of nothing, punctuation, emoji, other scripts and control characters.
    /// Each answers, and finds nothing where nothing could match.
    #[test]
    fn answered_without_panicking() {
        let mut n = TOWN.nav();
        let at = TOWN.map.ll('a');
        for q in ODD {
            let hits = n.search_now(q, Where::Car { at, heading: Some(90.0) });
            if !q.chars().any(char::is_alphanumeric) {
                assert!(hits.is_empty(), "{q:?} found {:?}", hits.iter().map(|h| &h.name).collect::<Vec<_>>());
            }
            assert!(!hits.iter().any(|h| h.name == "Bean There"), "{q:?}");
        }
    }

    /// A query ten thousand characters long.
    /// It's answered, in well under a second.
    #[test]
    fn very_long() {
        let mut n = TOWN.nav();
        let at = TOWN.map.ll('a');
        let q = "bean there ".repeat(1000);
        let t = Instant::now();
        let _ = n.search_now(&q, Where::Car { at, heading: None });
        let _ = n.search_now(&"x".repeat(10_000), Where::Point { at, car: None });
        assert!(t.elapsed() < Duration::from_secs(2), "{:?}", t.elapsed());
    }

    /// Odd text typed and pasted into the field.
    /// The field keeps it as given, and the sheet stays usable: a real search after still finds.
    #[test]
    fn typed_into_the_field() {
        let mut sim = Sim::new(&TOWN, TOWN.map.ll('a'));
        sim.key(keys::SLASH);
        for q in ["☕", "東京駅", "🏳️‍🌈", "!!!"] {
            sim.paste(q);
            sim.settle();
            assert_eq!(sim.shell().query(), q);
            assert!(sim.shell().hits().is_empty(), "{q:?}");
            sim.ctrl(keys::A);
            sim.key(keys::BACKSPACE);
            assert_eq!(sim.shell().query(), "");
        }
        sim.paste(&"long ".repeat(400));
        sim.settle();
        sim.ctrl(keys::A);
        sim.key(keys::BACKSPACE);
        sim.type_keys("bean");
        sim.settle();
        assert_eq!(sim.shell().hits().first().map(|h| h.name.as_str()), Some("Bean There"));
    }
}

mod off_the_map {
    use super::*;

    const FAR: [f64; 2] = [-80.0, 40.0];

    /// A destination far beyond the routing file's roads.
    /// Nothing's planned, and a trip under way is kept.
    #[test]
    fn destination_off_the_map() {
        let mut n = TOWN.nav();
        let (a, e) = (TOWN.map.ll('a'), TOWN.map.ll('e'));
        assert!(!n.plan(a, None, FAR));
        assert!(n.route.is_none());
        assert!(n.plan(a, None, e));
        let meters = n.route.as_ref().unwrap().route.meters;
        assert!(!n.plan(a, None, FAR));
        assert_eq!(n.route.as_ref().map(|p| p.route.meters), Some(meters), "the trip under way stays");
    }

    /// A start far beyond the routing file's roads.
    /// Nothing's planned.
    #[test]
    fn start_off_the_map() {
        let mut n = TOWN.nav();
        assert!(!n.plan(FAR, Some(90.0), TOWN.map.ll('e')));
        assert!(n.route.is_none());
        let hit = n.search_now("bean there", Where::Car { at: TOWN.map.ll('a'), heading: None }).into_iter().next().expect("the café");
        assert!(!n.go_to(FAR, None, &hit));
        assert!(n.route.is_none());
    }

    /// Positions given latitude first, or as words.
    /// "lon,lat" reads as a position, anything else as words; swapped, nothing's planned.
    #[test]
    fn positions_given_wrongly() {
        let e = TOWN.map.ll('e');
        assert!(matches!(Destination::parse(&format!("{},{}", e[0], e[1])), Destination::At(p) if p == e));
        assert!(matches!(Destination::parse(" -84.4 , 43.1 "), Destination::At([-84.4, 43.1])));
        assert!(matches!(Destination::parse("500 Main St, Lansing"), Destination::Find(_)));
        assert!(matches!(Destination::parse("1,2,3"), Destination::Find(_)));
        let mut n = TOWN.nav();
        assert!(!n.plan_to(TOWN.map.ll('a'), None, &Destination::parse(&format!("{},{}", e[1], e[0]))));
        assert!(!n.plan_to(TOWN.map.ll('a'), None, &Destination::Find("nowhere at all".into())));
        assert!(n.route.is_none());
    }
}

mod no_roads {
    use super::*;

    static BARE: LazyLock<Fixture> = LazyLock::new(|| {
        let mut m = Map::grid(100.0, "a---b");
        let c = m.ll('a');
        m.area(c, 40.0, 30.0, &[("building", "yes"), ("name", "Lone Barn")]);
        m.point_near('b', 0.0, 0.0, &[("amenity", "cafe"), ("name", "Nowhere Café")]);
        Fixture::build(&m)
    });

    /// A map with buildings and a café but no roads, through the toolchain.
    /// Each file is written and opens; the routing file has no roads in it.
    #[test]
    fn toolchain_completes() {
        let g = BARE.routing();
        assert!(g.edges.is_empty());
        assert!(BARE.search().matches(g));
        let n = BARE.nav();
        assert!(n.search.is_some());
    }

    /// Searching and planning on a map with no roads.
    /// Nothing can be driven to: no results, no routes, no panic.
    #[test]
    fn nothing_to_drive_to() {
        let mut n = BARE.nav();
        let (a, b) = (BARE.map.ll('a'), BARE.map.ll('b'));
        assert!(n.search_now("cafe", Where::Car { at: a, heading: None }).iter().all(|h| h.access.is_none()));
        assert!(!n.plan(a, None, b));
        assert!(!n.plan_to(a, None, &Destination::Find("cafe".into())));
    }

    /// The viewer on a map with no roads, searched.
    /// The sheet opens and answers without results.
    #[test]
    fn viewer_searches() {
        let mut sim = Sim::new(&BARE, BARE.map.ll('a'));
        sim.key(keys::SLASH);
        sim.type_keys("cafe");
        sim.settle();
        assert_eq!(sim.shell().page(), Page::Search);
        assert!(!sim.shell().waiting());
        assert!(sim.shell().hits().iter().all(|h| h.access.is_none()));
    }
}

mod search_thread {
    use super::*;
    use annaiki_route::plan::Route;
    use std::sync::Arc;

    fn async_sim() -> Sim {
        Sim::with(&TOWN, Options { at: TOWN.map.ll('a'), inline: false, ..Default::default() })
    }

    /// Typing on the search thread, a frame a key.
    /// Results arrive for the words as they end up, not an earlier prefix.
    #[test]
    fn answers_what_was_typed_last() {
        let mut sim = async_sim();
        sim.key(keys::SLASH);
        sim.type_keys("bean th");
        sim.settle();
        assert!(!sim.shell().waiting());
        assert_eq!(sim.shell().query(), "bean th");
        assert_eq!(sim.shell().hits().first().map(|h| h.name.as_str()), Some("Bean There"));
    }

    /// An answer arriving for a search since superseded.
    /// It's dropped; what's listed stays.
    #[test]
    fn stale_answers_dropped() {
        let mut sim = async_sim();
        sim.key(keys::SLASH);
        sim.type_keys("bean");
        sim.settle();
        let shown: Vec<String> = sim.shell().hits().iter().map(|h| h.name.clone()).collect();
        assert!(!shown.is_empty());
        let stale = sim.nav_mut().search_now("main street", Where::Car { at: TOWN.map.ll('a'), heading: None });
        assert!(!stale.is_empty());
        sim.app.iface.shell.results(0, stale.clone());
        sim.app.iface.shell.results(1, stale);
        sim.frame();
        let now: Vec<String> = sim.shell().hits().iter().map(|h| h.name.clone()).collect();
        assert_eq!(now, shown);
    }

    /// A search that fails on the search thread.
    /// It answers nothing, and the thread goes on answering the searches after it.
    #[test]
    fn survives_a_failed_search() {
        let mut n = TOWN.nav();
        let finder = n.finder().expect("a search thread");
        let broken = Route { segments: vec![u32::MAX - 1, u32::MAX - 3], line: vec![[0, 0]], along: vec![0.0], segment_end: vec![1.0, 2.0], meters: 2.0, ..Default::default() };
        n.ask(&finder, 1, "bean".into(), Where::Route { route: Arc::new(broken), progress: 0.0 });
        let mut answers = Vec::new();
        let t = Instant::now();
        while answers.is_empty() && t.elapsed() < Duration::from_secs(5) {
            answers.extend(finder.poll());
            std::thread::sleep(Duration::from_millis(5));
        }
        assert_eq!(answers.len(), 1);
        assert_eq!(answers[0].0, 1);
        assert!(answers[0].1.is_empty());
        n.ask(&finder, 2, "bean".into(), Where::Car { at: TOWN.map.ll('a'), heading: None });
        let t = Instant::now();
        let mut later = Vec::new();
        while later.is_empty() && t.elapsed() < Duration::from_secs(5) {
            later.extend(finder.poll());
            std::thread::sleep(Duration::from_millis(5));
        }
        assert_eq!(later.len(), 1);
        assert_eq!(later[0].0, 2);
        assert_eq!(later[0].1.first().map(|h| h.name.as_str()), Some("Bean There"));
    }
}
