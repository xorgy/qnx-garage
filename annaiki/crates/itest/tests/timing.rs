//! Time budgets on real data. Budgets hold in optimized builds
//! (`cargo test --release`); unoptimized, the work is only done.

use annaiki::ui::shell::Id;
use annaiki_itest::real::{self, Real};
use annaiki_itest::{Options, Sim, e7};
use annaiki_route::file::Routing;
use annaiki_route::metric::Preferences;
use annaiki_route::overlay::Weights;
use annaiki_route::plan::{self, Route};
use annaiki_route::query::Query;
use annaiki_search::file::SearchFile;
use annaiki_search::query::{Around, Request, Searcher};
use std::sync::OnceLock;
use std::time::{Duration, Instant};

const DETROIT: [f64; 2] = [-83.047, 42.3315];
const GRAND_RAPIDS: [f64; 2] = [-85.668, 42.963];
const ST_JOHNS: [f64; 2] = [-84.5592, 43.0011];

struct Files {
    data: Real,
    g: &'static Routing<'static>,
    s: &'static SearchFile<'static>,
    w: Weights<'static>,
}

fn leak(path: &std::path::Path) -> &'static [u8] {
    let file = std::fs::File::open(path).expect("open");
    Box::leak(Box::new(unsafe { memmap2::Mmap::map(&file) }.expect("map")))
}

fn load(name: &str) -> Option<Files> {
    let data = real::data(name)?;
    let g: &'static Routing<'static> = Box::leak(Box::new(Routing::new(leak(&data.akr)).expect("routing file")));
    let s: &'static SearchFile<'static> = Box::leak(Box::new(SearchFile::new(leak(&data.aks)).expect("search file")));
    let w = Weights::precomputed(g, 0).expect("weights");
    Some(Files { data, g, s, w })
}

fn michigan() -> Option<&'static Files> {
    static F: OnceLock<Option<Files>> = OnceLock::new();
    F.get_or_init(|| load("michigan")).as_ref()
}

fn stjohns() -> Option<&'static Files> {
    static F: OnceLock<Option<Files>> = OnceLock::new();
    F.get_or_init(|| load("stjohns")).as_ref()
}

/// The median of `n` runs, once warmed by one.
fn median(n: usize, mut f: impl FnMut()) -> Duration {
    f();
    let mut times: Vec<Duration> = (0..n)
        .map(|_| {
            let t = Instant::now();
            f();
            t.elapsed()
        })
        .collect();
    times.sort();
    times[n / 2]
}

/// Report a time, and hold it to `budget` when optimized.
fn within(what: &str, took: Duration, budget: Duration) {
    eprintln!("{what}: {took:.2?} (budget {budget:.0?})");
    if !cfg!(debug_assertions) {
        assert!(took <= budget, "{what} took {took:.2?}, over its {budget:.0?}");
    }
}

fn route(f: &Files, a: [f64; 2], b: [f64; 2], q: &mut Query) -> Route {
    let a = plan::snap(f.g, e7(a), None).expect("no road at the start");
    let b = plan::snap_destination(f.g, e7(b)).expect("no road at the end");
    plan::plan(f.g, &f.w, Preferences::default(), a, None, b, q).expect("no route")
}

fn search(f: &Files, text: &str, around: Around) -> usize {
    Searcher::new(f.s, f.g).search(&Request { text, around, limit: 10, prefs: Preferences::default(), weights: Some(&f.w) }).0.len()
}

mod routing {
    use super::*;

    /// Planning Detroit to Grand Rapids, 254 km across Michigan.
    /// Under 50 ms warm.
    #[test]
    fn plan_across_michigan() {
        let Some(f) = michigan() else { return };
        let mut q = Query::default();
        let took = median(5, || {
            route(f, DETROIT, GRAND_RAPIDS, &mut q);
        });
        within("plan Detroit → Grand Rapids", took, Duration::from_millis(50));
    }

    /// Planning St Johns to Lansing, 38 km.
    /// Under 20 ms warm.
    #[test]
    fn plan_across_town() {
        let Some(f) = stjohns() else { return };
        let mut q = Query::default();
        let took = median(9, || {
            route(f, [-84.56, 43.00], [-84.55, 42.73], &mut q);
        });
        within("plan St Johns → Lansing", took, Duration::from_millis(20));
    }

    /// Planning with guidance and the exits passed, as the viewer does a leg.
    /// Under 100 ms for Detroit to Grand Rapids.
    #[test]
    fn plan_with_guidance() {
        let Some(f) = michigan() else { return };
        let guide = annaiki_route::guidance::Guide::new(f.g);
        let mut q = Query::default();
        let took = median(5, || {
            let r = route(f, DETROIT, GRAND_RAPIDS, &mut q);
            assert!(guide.steps(&r).len() > 3);
            assert!(!guide.exits(&r).is_empty());
        });
        within("plan Detroit → Grand Rapids with guidance", took, Duration::from_millis(100));
    }

    /// Opening the Michigan routing and search files as the viewer starts.
    /// Under 50 ms: they're mapped, not read.
    #[test]
    fn open_files() {
        let Some(f) = michigan() else { return };
        let took = median(5, || {
            f.data.nav();
        });
        within("open michigan.akr and .aks", took, Duration::from_millis(50));
    }
}

mod searching {
    use super::*;

    /// "coffee" near the car in downtown Detroit.
    /// Under 30 ms warm.
    #[test]
    fn kind_near_the_car() {
        let Some(f) = michigan() else { return };
        let took = median(9, || {
            assert!(search(f, "coffee", Around::Car { at: e7(DETROIT), heading: None }) > 0);
        });
        within("\"coffee\" near the car", took, Duration::from_millis(30));
    }

    /// "gas" along Detroit to Grand Rapids.
    /// Under 150 ms warm.
    #[test]
    fn kind_along_a_route() {
        let Some(f) = michigan() else { return };
        let r = route(f, DETROIT, GRAND_RAPIDS, &mut Query::default());
        let took = median(5, || {
            assert!(search(f, "gas", Around::Route { route: &r, progress: 0.0, horizon: 3600.0, detour: 600.0 }) > 0);
        });
        within("\"gas\" along a 254 km route", took, Duration::from_millis(150));
    }

    /// An address with its town, from nowhere in particular.
    /// Under 10 ms warm.
    #[test]
    fn address_with_town() {
        let Some(f) = stjohns() else { return };
        let took = median(9, || {
            assert!(search(f, "200 E Railroad St, St Johns", Around::View(None)) > 0);
        });
        within("an address with its town", took, Duration::from_millis(10));
    }

    /// A word being typed, one letter at a time, near the car.
    /// Each partial query under 30 ms warm, so typing never waits.
    #[test]
    fn as_typed() {
        let Some(f) = michigan() else { return };
        let word = "starbucks";
        let mut worst = Duration::ZERO;
        for n in 1..=word.len() {
            let took = median(3, || {
                search(f, &word[..n], Around::Car { at: e7(DETROIT), heading: None });
            });
            worst = worst.max(took);
        }
        within("the slowest prefix of \"starbucks\" near the car", worst, Duration::from_millis(30));
    }
}

mod interface {
    use super::*;

    fn sim(f: &Files) -> Sim {
        let state = std::env::temp_dir().join(format!("annaiki-itest-{}", std::process::id())).join("timing-state");
        Sim::open(&f.data.akr, None, Options { at: ST_JOHNS, ..Default::default() }, state)
    }

    /// A frame with the results sheet showing twelve places.
    /// The interface lays out in under 4 ms, a quarter of a 60 Hz frame.
    #[test]
    fn frame_with_results() {
        let Some(f) = stjohns() else { return };
        let mut s = sim(f);
        s.key(annaiki_itest::keys::SLASH);
        s.type_keys("coffee");
        s.settle();
        assert!(s.shell().hits().len() >= 5);
        let took = median(30, || s.frame());
        within("a frame with results", took, Duration::from_millis(4));
    }

    /// A frame with a place's card showing.
    /// Under 4 ms.
    #[test]
    fn frame_with_card() {
        let Some(f) = stjohns() else { return };
        let mut s = sim(f);
        s.key(annaiki_itest::keys::SLASH);
        s.type_keys("waypoint");
        s.settle();
        s.click(Id::Result(0));
        s.settle();
        let took = median(30, || s.frame());
        within("a frame with a card", took, Duration::from_millis(4));
    }

    /// A frame following a trip, the trip bar and route progress updated.
    /// Under 4 ms.
    #[test]
    fn frame_navigating() {
        let Some(f) = stjohns() else { return };
        let mut s = sim(f);
        s.nav_mut().plan(ST_JOHNS, None, [-84.55, 42.73]);
        s.fix(ST_JOHNS, 180.0);
        s.frame();
        s.drive(500.0, 20.0);
        let took = median(30, || {
            s.drive(10.0, 20.0);
        });
        within("a frame navigating", took, Duration::from_millis(4));
    }
}
