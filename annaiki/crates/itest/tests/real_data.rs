//! Real data: St Johns, MI, Michigan, and Cheyenne, WY. Skipped where
//! it's missing.

use annaiki::ui::shell::{Context, Id, Page};
use annaiki_itest::real::{self, Real};
use annaiki_itest::{Options, Sim, degrees, e7, meters};
use annaiki_route::file::Routing;
use annaiki_route::guidance::{FREEWAY_ADVANCE, Guide, Kind};
use annaiki_route::metric::Preferences;
use annaiki_route::overlay::Weights;
use annaiki_route::plan::{self, Route};
use annaiki_route::query::Query;
use annaiki_search::file::SearchFile;
use annaiki_search::query::{Around, Hit, Request, Searcher, What};
use annaiki_format::exits::string;
use std::sync::OnceLock;

const ST_JOHNS: [f64; 2] = [-84.5592, 43.0011];
const LANSING: [f64; 2] = [-84.55, 42.73];
const DETROIT: [f64; 2] = [-83.047, 42.3315];
const GRAND_RAPIDS: [f64; 2] = [-85.668, 42.963];
const WAYPOINT: [f64; 2] = [-84.55681, 43.00432];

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

fn stjohns() -> Option<&'static Files> {
    static F: OnceLock<Option<Files>> = OnceLock::new();
    F.get_or_init(|| load("stjohns")).as_ref()
}

fn michigan() -> Option<&'static Files> {
    static F: OnceLock<Option<Files>> = OnceLock::new();
    F.get_or_init(|| load("michigan")).as_ref()
}

fn find(f: &Files, text: &str, around: Around) -> Vec<Hit> {
    Searcher::new(f.s, f.g).search(&Request { text, around, limit: 10, prefs: Preferences::default(), weights: Some(&f.w) }).0
}

fn car(at: [f64; 2], heading: Option<f64>) -> Around<'static> {
    Around::Car { at: e7(at), heading }
}

fn route(f: &Files, a: [f64; 2], b: [f64; 2]) -> Route {
    let a = plan::snap(f.g, e7(a), None).expect("no road at the start");
    let b = plan::snap_destination(f.g, e7(b)).expect("no road at the end");
    plan::plan(f.g, &f.w, Preferences::default(), a, None, b, &mut Query::default()).expect("no route")
}

/// Among hits matching the words equally well, nearer drives first.
fn by_time_within_score(hits: &[Hit]) -> bool {
    hits.iter().enumerate().all(|(i, a)| hits[i + 1..].iter().all(|b| a.score != b.score || a.seconds.unwrap() <= b.seconds.unwrap() + 1e-6))
}

fn far(h: &Hit, at: [f64; 2]) -> f64 {
    meters(degrees(h.point), at)
}

fn state() -> std::path::PathBuf {
    std::env::temp_dir().join(format!("annaiki-itest-{}", std::process::id())).join(format!(
        "real-state-{}",
        std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).unwrap().as_nanos()
    ))
}

/// The viewer on real data, a frame a fifth of a second.
fn sim(f: &Files, at: [f64; 2], tiles: bool) -> Sim {
    let opts = Options { at, dt: 0.2, ..Default::default() };
    Sim::open(&f.data.akr, tiles.then_some(f.data.akt.as_path()), opts, state())
}

mod waypoint {
    use super::*;

    /// Waypoint Coffee Co asked for by name, from nowhere in particular.
    /// It comes first, a café at its own address on East Railroad Street, with a road to drive to.
    #[test]
    fn by_name() {
        let Some(f) = stjohns() else { return };
        let hits = find(f, "Waypoint Coffee Co", Around::View(None));
        let h = hits.first().expect("found");
        assert_eq!(h.name, "Waypoint Coffee Co");
        assert_eq!(h.what, What::Place);
        assert!(far(h, WAYPOINT) < 50.0, "{} m off", far(h, WAYPOINT));
        assert!(h.detail.contains("East Railroad Street"), "{}", h.detail);
        assert!(h.access.is_some());
    }

    /// "coffee" asked from downtown St Johns.
    /// Waypoint is among the first three, a minute or two away; places matching as well rank by drive time.
    #[test]
    fn by_kind_downtown() {
        let Some(f) = stjohns() else { return };
        let hits = find(f, "coffee", car(ST_JOHNS, None));
        assert!(hits.iter().all(|h| h.seconds.is_some()));
        assert!(hits.windows(2).all(|w| w[0].rank >= w[1].rank));
        assert!(by_time_within_score(&hits), "{:?}", hits.iter().map(|h| (h.score, h.seconds)).collect::<Vec<_>>());
        let i = hits.iter().position(|h| h.name == "Waypoint Coffee Co").expect("Waypoint listed");
        assert!(i < 3, "Waypoint is {}th", i + 1);
        assert!(hits[i].seconds.unwrap() < 180.0);
    }

    /// Typing "waypoint" into the search sheet in St Johns.
    /// The first row is Waypoint Coffee Co with its drive time, and choosing it shows its card with Go.
    #[test]
    fn in_the_sheet() {
        let Some(f) = stjohns() else { return };
        let mut s = sim(f, ST_JOHNS, false);
        s.key(annaiki_itest::keys::SLASH);
        s.type_keys("waypoint");
        s.settle();
        assert_eq!(s.shell().hits().first().map(|h| h.name.as_str()), Some("Waypoint Coffee Co"));
        assert!(s.sees("Waypoint Coffee Co"), "{:?}", s.lines());
        assert!(s.sees("min"), "{:?}", s.lines());
        s.click(Id::Result(0));
        s.settle();
        assert_eq!(s.shell().page(), Page::Place);
        assert!(s.showing(Id::Go));
    }

    /// Tiles built from the St Johns data.
    /// A business label (a point of interest) is anchored on Waypoint Coffee Co at the deepest zoom.
    #[test]
    fn labelled_in_tiles() {
        let Some(akt) = tiles::stjohns() else { return };
        let labels = tiles::labels_near(akt, WAYPOINT, 14);
        let poi = annaiki_format::class::LabelClass::Poi as u8;
        let near: Vec<_> = labels.iter().filter(|l| l.0 == poi && l.1 < 40.0).collect();
        assert!(!near.is_empty(), "no POI label within 40 m; nearest labels: {:?}", &labels[..labels.len().min(6)]);
        // The name's glyphs: "Waypoint Coffee Co" is 18 characters.
        assert!(near.iter().any(|l| (15..=18).contains(&l.2)), "{near:?}");
    }
}

/// Labels read out of a tile archive.
mod tiles {
    use super::*;
    use annaiki_format::archive::Archive;
    use annaiki_format::tile::{EXTENT, TileId, TileView};

    /// An archive built from the St Johns resolved OSM, as `tilegen build` makes it.
    pub fn stjohns() -> Option<&'static Archive<'static>> {
        static A: OnceLock<Option<Archive<'static>>> = OnceLock::new();
        A.get_or_init(|| {
            let rosm = real::dir().join("stjohns.rosm");
            let opts = annaiki_itest::fixture::tile_assets();
            if !rosm.exists() || opts.is_none() {
                eprintln!("skipped: no stjohns.rosm or tile assets");
                return None;
            }
            let out = super::state().with_extension("akt");
            std::fs::create_dir_all(out.parent().unwrap()).unwrap();
            annaiki_tilegen::build::build(&rosm, &out, &opts.unwrap());
            Some(Archive::new(leak(&out)).expect("archive"))
        })
        .as_ref()
    }

    /// Each label in the tile at zoom `z` holding `at`: its class, metres from `at`, and glyphs.
    pub fn labels_near(a: &Archive, at: [f64; 2], z: u8) -> Vec<(u8, f64, u16)> {
        let n = (1u64 << z) as f64;
        let lat = at[1].to_radians();
        let fx = (at[0] + 180.0) / 360.0 * n;
        let fy = (1.0 - (lat.tan() + 1.0 / lat.cos()).ln() / std::f64::consts::PI) / 2.0 * n;
        let id = TileId::new(z, fx as u32, fy as u32);
        let (compressed, raw) = a.get(id).expect("tile present");
        let mut payload = zstd::bulk::decompress(compressed, raw).expect("decompress");
        annaiki_format::codec::decode(&mut payload, &mut Vec::new());
        let view = TileView::new(&payload).expect("tile");
        let m_per_unit = 40_075_016.0 * lat.cos() / n / EXTENT as f64;
        let mut out: Vec<(u8, f64, u16)> = view
            .labels
            .iter()
            .filter(|l| l.path_count == 0)
            .map(|l| {
                let dx = (l.anchor[0] as f64 - (fx - id.x as f64) * EXTENT as f64) * m_per_unit;
                let dy = (l.anchor[1] as f64 - (fy - id.y as f64) * EXTENT as f64) * m_per_unit;
                (l.class, dx.hypot(dy), l.glyph_count)
            })
            .collect();
        out.sort_by(|a, b| a.1.total_cmp(&b.1));
        out
    }
}

mod address {
    use super::*;

    /// "200 E Railroad St, St Johns", abbreviated as people write it.
    /// The house itself comes first, found exactly.
    #[test]
    fn abbreviated_with_town() {
        let Some(f) = stjohns() else { return };
        let hits = find(f, "200 E Railroad St, St Johns", Around::View(None));
        let h = &hits[0];
        assert_eq!(h.what, What::Address);
        assert_eq!(h.name, "200 East Railroad Street");
        assert_eq!(h.number, Some(annaiki_search::query::Number::Exact));
        assert!(far(h, [-84.55664, 43.00419]) < 30.0);
    }

    /// "601 east state street st johns": lowercase, no commas.
    /// The same house as with proper spelling, first.
    #[test]
    fn lowercase_no_commas() {
        let Some(f) = stjohns() else { return };
        let a = find(f, "601 East State Street, St. Johns", Around::View(None));
        let b = find(f, "601 east state street st johns", Around::View(None));
        assert_eq!(a[0].what, What::Address);
        assert_eq!(a[0].point, b[0].point);
        assert_eq!(b[0].name, "601 East State Street");
    }

    /// A house number the street doesn't have.
    /// No address is made up: the street itself comes first, its number marked missing.
    #[test]
    fn number_not_there() {
        let Some(f) = stjohns() else { return };
        let hits = find(f, "99999 East State Street, St. Johns", Around::View(None));
        assert!(hits.iter().all(|h| h.what != What::Address), "{:?}", hits.iter().map(|h| &h.name).collect::<Vec<_>>());
        assert_eq!(hits[0].what, What::Street);
        assert_eq!(hits[0].name, "East State Street");
        assert_eq!(hits[0].number, Some(annaiki_search::query::Number::Missing));
    }

    /// An address searched with the car nearby, no town given.
    /// Found first, with a drive time from the car.
    #[test]
    fn near_the_car_without_town() {
        let Some(f) = stjohns() else { return };
        let hits = find(f, "601 East State Street", car(ST_JOHNS, None));
        assert_eq!(hits[0].name, "601 East State Street");
        let s = hits[0].seconds.expect("drive time");
        assert!(s > 30.0 && s < 300.0, "{s}");
    }
}

mod gas_near_car {
    use super::*;

    /// "gas" from downtown St Johns.
    /// Stations come nearest drive first: the Marathon on East State Street leads, all within a few minutes.
    #[test]
    fn by_drive_time() {
        let Some(f) = stjohns() else { return };
        let hits = find(f, "gas", car(ST_JOHNS, None));
        assert!(hits.len() >= 4);
        let secs: Vec<f64> = hits.iter().map(|h| h.seconds.expect("drive time")).collect();
        assert!(secs.windows(2).all(|w| w[0] <= w[1] + 1e-6), "{secs:?}");
        assert!(hits[0].detail.contains("601 East State Street"), "{}", hits[0].detail);
        assert!(hits.iter().take(4).all(|h| h.seconds.unwrap() < 300.0 && h.detail.contains("St. Johns")));
    }

    /// The same search with the car's heading known.
    /// No station is quicker than without a heading: turning round to reach one costs time.
    #[test]
    fn heading_counts() {
        let Some(f) = stjohns() else { return };
        let free = find(f, "gas", car(ST_JOHNS, None));
        let west = find(f, "gas", car(ST_JOHNS, Some(270.0)));
        for h in &west {
            if let Some(g) = free.iter().find(|g| g.point == h.point) {
                assert!(h.seconds.unwrap() + 1e-6 >= g.seconds.unwrap(), "{} faster with a heading", h.name);
            }
        }
        let first = |hs: &[Hit]| hs[0].seconds.unwrap();
        assert!(first(&west) > first(&free), "facing away should cost something");
    }

    /// The car in downtown Lansing instead.
    /// The nearest stations are Lansing's, none of St Johns'.
    #[test]
    fn follows_the_car() {
        let Some(f) = stjohns() else { return };
        let hits = find(f, "gas", car(LANSING, None));
        assert!(hits.iter().take(3).all(|h| far(h, LANSING) < 8_000.0), "{:?}", hits.iter().map(|h| (&h.name, far(h, LANSING))).collect::<Vec<_>>());
        assert!(hits.iter().all(|h| !h.detail.contains("St. Johns")));
    }
}

mod route_to_lansing {
    use super::*;

    /// St Johns to downtown Lansing.
    /// About 38 km in about half an hour.
    #[test]
    fn length_and_time() {
        let Some(f) = stjohns() else { return };
        let r = route(f, [-84.56, 43.00], LANSING);
        assert!((30_000.0..45_000.0).contains(&r.meters), "{} m", r.meters);
        assert!((20.0 * 60.0..40.0 * 60.0).contains(&r.seconds), "{} s", r.seconds);
        let kmh = r.meters / r.seconds * 3.6;
        assert!((50.0..110.0).contains(&kmh), "{kmh} km/h");
    }

    /// The route's line.
    /// It starts at the start and ends at the destination, measured along without gaps.
    #[test]
    fn geometry() {
        let Some(f) = stjohns() else { return };
        let r = route(f, [-84.56, 43.00], LANSING);
        assert!(meters(degrees(r.line[0]), [-84.56, 43.00]) < 200.0);
        assert!(meters(degrees(*r.line.last().unwrap()), LANSING) < 300.0);
        assert!(r.along.windows(2).all(|w| w[0] <= w[1]));
        assert!((r.along.last().unwrap() - r.meters).abs() < 50.0, "{} vs {}", r.along.last().unwrap(), r.meters);
        let longest = r.line.windows(2).map(|w| plan::meters(w[0], w[1])).fold(0.0, f64::max);
        assert!(longest < 5_000.0, "a gap of {longest} m in the line");
    }

    /// The guidance for it.
    /// Departs, turns, and arrives, in order along the route, each said in words.
    #[test]
    fn steps() {
        let Some(f) = stjohns() else { return };
        let r = route(f, [-84.56, 43.00], LANSING);
        let guide = Guide::new(f.g);
        let steps = guide.steps(&r);
        assert!(matches!(steps[0].kind, Kind::Depart));
        assert!(matches!(steps.last().unwrap().kind, Kind::Arrive(_)));
        assert!(steps.iter().any(|s| matches!(s.kind, Kind::Turn(_))));
        assert!(steps.windows(2).all(|w| w[0].at <= w[1].at));
        assert!(steps.iter().all(|s| s.at >= 0.0 && s.at <= r.meters + 1.0));
        assert!(steps.iter().all(|s| !guide.describe(s).is_empty()));
        assert!(steps.len() < 40, "{} steps for a mostly straight drive", steps.len());
    }

    /// The way back, Lansing to St Johns.
    /// Much the same distance as the way there.
    #[test]
    fn way_back() {
        let Some(f) = stjohns() else { return };
        let there = route(f, [-84.56, 43.00], LANSING);
        let back = route(f, LANSING, [-84.56, 43.00]);
        assert!((there.meters - back.meters).abs() / there.meters < 0.15, "{} vs {}", there.meters, back.meters);
    }
}

/// A trip planned through the sheet from St Johns, started with a fix.
fn trip_to_lansing(f: &Files) -> Sim {
    let mut s = sim(f, ST_JOHNS, false);
    s.fix(ST_JOHNS, 180.0);
    s.frame();
    s.key(annaiki_itest::keys::SLASH);
    s.type_keys("337 South Washington Square, Lansing");
    s.settle();
    let i = s.shell().hits().iter().position(|h| h.name.contains("337 South Washington")).expect("address listed");
    s.click(Id::Result(i));
    s.settle();
    s.click(Id::Go);
    s.settle();
    assert!(s.nav().route.is_some(), "no route planned");
    s
}

mod trip {
    use super::*;

    /// An address in Lansing chosen in the sheet with a fix in St Johns.
    /// A route is planned there and the view follows the car.
    #[test]
    fn go_to_address() {
        let Some(f) = stjohns() else { return };
        let s = trip_to_lansing(f);
        let p = s.nav().route.as_ref().unwrap();
        assert!(meters(p.destination, [-84.55204, 42.73009]) < 300.0);
        assert!(s.app.following);
        let t = s.trip().unwrap();
        assert!(t.meters > 30_000.0 && t.stops.is_empty());
        assert!(!s.shell().is_open());
    }

    /// Coffee along the way, added as a stop a few kilometres in.
    /// The trip becomes two legs: the café next, Lansing after; the time grows and the toast says so.
    #[test]
    fn stop_added_part_way() {
        let Some(f) = stjohns() else { return };
        let mut s = trip_to_lansing(f);
        s.drive(3_000.0, 25.0);
        let before = s.trip().unwrap();
        let destination = before.destination.clone();
        s.click(Id::TripSearch);
        s.settle();
        assert_eq!(s.shell().context(), Context::Route);
        s.type_keys("coffee");
        s.settle();
        let hits = s.shell().hits().to_vec();
        let i = hits.iter().position(|h| h.detour.is_some() && h.ahead.is_some_and(|a| a > 300.0)).expect("a café ahead");
        let name = hits[i].name.clone();
        s.click(Id::Result(i));
        s.settle();
        s.click(Id::Go);
        s.settle();
        let after = s.trip().unwrap();
        assert_eq!(s.nav().legs.len(), 1);
        assert_eq!(s.nav().route.as_ref().unwrap().name, name);
        assert_eq!(after.stops, vec![name.clone()]);
        assert_eq!(after.destination, destination);
        assert!(after.seconds + 1.0 >= before.seconds, "{} → {}", before.seconds, after.seconds);
        assert!(s.shell().toast_text().is_some_and(|t| t.starts_with("Stop added")), "{:?}", s.shell().toast_text());
    }

    /// Driving to the stop, then Continue, then on to Lansing.
    /// At the stop the trip bar offers Continue; it leads to Lansing, where the trip arrives.
    #[test]
    fn stop_then_continue_then_arrive() {
        let Some(f) = stjohns() else { return };
        let mut s = trip_to_lansing(f);
        s.drive(3_000.0, 25.0);
        s.click(Id::TripSearch);
        s.settle();
        s.type_keys("coffee");
        s.settle();
        let i = s.shell().hits().iter().position(|h| h.ahead.is_some_and(|a| a > 300.0)).expect("a café ahead");
        s.click(Id::Result(i));
        s.settle();
        s.click(Id::Go);
        s.settle();
        s.drive_to_end(30.0);
        s.run(1.0);
        assert!(s.nav().route.as_ref().unwrap().arrived());
        assert!(s.trip().unwrap().arriving);
        assert!(s.showing(Id::TripContinue), "{:?}", s.lines());
        s.click(Id::TripContinue);
        s.settle();
        assert!(s.nav().legs.is_empty());
        assert!(meters(s.nav().route.as_ref().unwrap().destination, [-84.55204, 42.73009]) < 300.0);
        s.drive_to_end(30.0);
        s.run(1.0);
        let t = s.trip().unwrap();
        assert!(t.arriving && t.meters < 40.0, "{} m left", t.meters);
    }

    /// Driving on from a stop without pressing Continue.
    /// Once the car is 150 m on its way, the trip continues to Lansing by itself.
    #[test]
    fn stop_left_continues_by_itself() {
        let Some(f) = stjohns() else { return };
        let mut s = trip_to_lansing(f);
        s.drive(3_000.0, 25.0);
        s.click(Id::TripSearch);
        s.settle();
        s.type_keys("coffee");
        s.settle();
        let i = s.shell().hits().iter().position(|h| h.ahead.is_some_and(|a| a > 300.0)).expect("a café ahead");
        s.click(Id::Result(i));
        s.settle();
        s.click(Id::Go);
        s.settle();
        s.drive_to_end(30.0);
        let next: Vec<[f64; 2]> = s.nav().legs[0].route.line.iter().map(|&c| degrees(c)).collect();
        let mut path = vec![next[0]];
        let mut d = 0.0;
        for w in next.windows(2) {
            path.push(w[1]);
            d += meters(w[0], w[1]);
            if d > 400.0 {
                break;
            }
        }
        s.drive_path(&path, 15.0);
        s.run(0.5);
        assert!(s.nav().legs.is_empty(), "still at the stop");
        assert!(meters(s.nav().route.as_ref().unwrap().destination, [-84.55204, 42.73009]) < 300.0);
    }
}

mod energy {
    use super::*;
    use annaiki::advice::{Advice, Why};
    use annaiki_route::energy::{COMBUSTION, ELECTRIC, Vehicle};
    use annaiki_search::category::CATEGORIES;

    const ANN_ARBOR: [f64; 2] = [-83.7060, 42.3025];
    const TRAVERSE_CITY: [f64; 2] = [-85.6, 44.75];
    const CHEBOYGAN: [f64; 2] = [-84.48, 45.65];
    const MARQUETTE: [f64; 2] = [-87.3954, 46.5436];

    /// A trip from `from` to `to` in `v`, `level` full, with a fix at the start.
    fn trip(f: &Files, v: Vehicle, level: f64, from: [f64; 2], to: [f64; 2]) -> Sim {
        let mut s = sim(f, from, false);
        s.nav_mut().vehicle = v;
        s.nav_mut().level = level * v.capacity;
        s.nav_mut().prefs.powertrain = v.powertrain;
        // A cool autumn day, whenever it's run.
        s.nav_mut().outside = Some(8.0);
        assert!(s.nav_mut().plan(from, None, to));
        s.settle();
        s
    }

    fn key(h: &Hit) -> &'static str {
        CATEGORIES[h.category as usize].key
    }

    /// Along the way to Ann Arbor, gas stations ahead.
    /// Each says how full the tank gets there and what a stop adds, less the further ahead.
    #[test]
    fn found_with_energy() {
        let Some(f) = michigan() else { return };
        let mut s = trip(f, COMBUSTION, 0.5, ST_JOHNS, ANN_ARBOR);
        s.click(Id::TripSearch);
        s.settle();
        s.type_keys("gas");
        s.settle();
        let hits: Vec<Hit> = s.shell().hits().iter().filter(|h| h.ahead.is_some()).cloned().collect();
        assert!(hits.len() > 3);
        let level = s.nav().level;
        for h in &hits {
            let e = h.energy.expect("energy there");
            assert!(e > 0.0 && e < level, "{}: {e}", h.name);
            assert!(h.energy_added.is_some_and(|a| a >= 0.0 && a < e + 1e7), "{}: {:?}", h.name, h.energy_added);
        }
        let far = hits.iter().max_by(|a, b| a.ahead.unwrap().total_cmp(&b.ahead.unwrap())).unwrap();
        let near = hits.iter().min_by(|a, b| a.ahead.unwrap().total_cmp(&b.ahead.unwrap())).unwrap();
        assert!(far.energy > near.energy);
    }

    /// Two stops added on the way to Ann Arbor, then in the trip's sheet the first moved down and the end taken off.
    /// The legs follow the new order, and the trip ends at the last stop.
    #[test]
    fn stops_rearranged() {
        let Some(f) = michigan() else { return };
        let mut s = trip(f, ELECTRIC, 0.8, ST_JOHNS, ANN_ARBOR);
        for text in ["coffee", "gas"] {
            s.click(Id::TripSearch);
            s.settle();
            s.type_keys(text);
            s.settle();
            let i = s.shell().hits().iter().position(|h| h.ahead.is_some_and(|a| a > 500.0)).expect("one ahead");
            s.click(Id::Result(i));
            s.settle();
            s.click(Id::Go);
            s.settle();
        }
        let names = |s: &Sim| s.nav().stops().iter().map(|x| x.name.clone()).collect::<Vec<_>>();
        let before = names(&s);
        assert_eq!(before.len(), 3, "{before:?}");
        s.click(Id::TripOpen);
        s.settle();
        assert_eq!(s.shell().page(), Page::Trip);
        assert!(s.sees(&before[0]) && s.sees(&before[2]));
        s.click(Id::StopDown(0));
        s.settle();
        assert_eq!(names(&s), vec![before[1].clone(), before[0].clone(), before[2].clone()]);
        s.click(Id::StopRemove(2));
        s.settle();
        assert_eq!(names(&s), vec![before[1].clone(), before[0].clone()]);
        assert_eq!(s.trip().unwrap().destination, before[0]);
        let w = s.trip().unwrap().waypoints;
        assert!(w[0].seconds < w[1].seconds && w[0].level > w[1].level, "{w:?}");
    }

    /// Traverse City to Cheboygan in the electric car: I-75 is quickest, the lakeshore by Petoskey takes a quarter less.
    /// The greener way is offered, drawn, and taken.
    #[test]
    fn greener_way_taken() {
        let Some(f) = michigan() else { return };
        let mut s = trip(f, ELECTRIC, 0.9, TRAVERSE_CITY, CHEBOYGAN);
        let before = s.trip().unwrap();
        let Some(Advice::Greener { saves, slower, .. }) = s.nav().advice().cloned() else { panic!("{:?}", s.nav().advice()) };
        assert!(saves / ELECTRIC.capacity > 0.05 && slower < 600.0, "{saves} J, {slower} s");
        assert!(s.sees("A greener way"), "{:?}", s.lines());
        s.click(Id::AdviceTake);
        s.settle();
        let after = s.trip().unwrap();
        assert!(after.meters < before.meters - 10_000.0, "{} → {}", before.meters, after.meters);
        assert!(after.waypoints[0].level > before.waypoints[0].level + 0.05);
        assert!(s.nav().advice().is_none());
        assert!(s.shell().toast_text().is_some_and(|t| t.contains("greener")));
    }

    /// St Johns to Marquette, 600 km, with the battery at 40%.
    /// A fast charger short of where it would run low is offered; taking each offer until none comes, the car arrives with charge in hand.
    #[test]
    fn charges_on_the_way_when_short() {
        let Some(f) = michigan() else { return };
        let mut s = trip(f, ELECTRIC, 0.4, ST_JOHNS, MARQUETTE);
        assert!(s.trip().unwrap().waypoints[0].level < 0.0);
        let mut taken = 0;
        while let Some(Advice::Refuel { hit, why, arrive, .. }) = s.nav().advice().cloned() {
            assert!(matches!(why, Why::Low(_)), "{why:?}");
            assert_eq!(key(&hit), "fast_charging", "{}", hit.name);
            assert!(arrive > 0.05, "{arrive}");
            s.click(Id::AdviceTake);
            s.settle();
            taken += 1;
            assert!(taken < 4, "{:?}", s.trip().unwrap().waypoints);
        }
        let w = s.trip().unwrap().waypoints;
        assert!(taken >= 1 && w.iter().filter(|w| w.refuel.is_some()).count() == taken, "{w:?}");
        assert!(w.iter().all(|w| w.level > 0.05), "{w:?}");
    }

    /// The same six hours in a car with a full tank.
    /// Nothing runs low, but a stop for gas is offered about two hours in.
    #[test]
    fn long_leg_has_a_break() {
        let Some(f) = michigan() else { return };
        let s = trip(f, COMBUSTION, 0.95, ST_JOHNS, MARQUETTE);
        let Some(Advice::Refuel { hit, why, .. }) = s.nav().advice().cloned() else { panic!("{:?}", s.nav().advice()) };
        assert_eq!((why, key(&hit)), (Why::Long, "fuel"));
        assert!(hit.seconds.is_some_and(|t| (5400.0..=9000.0).contains(&t)), "{:?}", hit.seconds);
    }
}

mod off_route {
    use super::*;

    /// A position a few hundred metres to the side of the route, square to it.
    fn aside(s: &Sim, by: f64) -> [f64; 2] {
        let (at, h) = s.gps.unwrap();
        let (sin, cos) = (h + 90.0).to_radians().sin_cos();
        [at[0] + by * sin / (111_320.0 * at[1].to_radians().cos()), at[1] + by * cos / 110_574.0]
    }

    /// Leaving the route and staying off it.
    /// After three seconds off, the route is planned again from where the car is, to the same place.
    #[test]
    fn replanned_from_the_car() {
        let Some(f) = stjohns() else { return };
        let mut s = trip_to_lansing(f);
        s.drive(2_000.0, 20.0);
        let to = s.nav().route.as_ref().unwrap().destination;
        let off = aside(&s, 400.0);
        let here = s.gps.unwrap().0;
        s.drive_path(&[here, off], 15.0);
        s.wait(4.0);
        let p = s.nav().route.as_ref().expect("still a route");
        assert!(meters(degrees(p.route.line[0]), off) < 400.0, "the route starts {} m from the car", meters(degrees(p.route.line[0]), off));
        assert_eq!(p.destination, to);
        assert!(p.progress < 100.0);
    }

    /// A fix that wanders 30 m either side of the road.
    /// The route is kept and progress still grows.
    #[test]
    fn noise_is_not_a_wrong_turn() {
        let Some(f) = stjohns() else { return };
        let mut s = trip_to_lansing(f);
        s.drive(1_000.0, 20.0);
        let start = s.nav().route.as_ref().unwrap().route.line[0];
        let before = s.nav().route.as_ref().unwrap().progress;
        for k in 0..50 {
            let p = s.nav().route.as_ref().unwrap();
            let (at, h) = s.nav().position(p.progress + 4.0, 8.0).unwrap();
            let side = if k % 2 == 0 { 30.0 } else { -30.0 };
            let (sin, cos) = (h + 90.0).to_radians().sin_cos();
            s.fix([at[0] + side * sin / (111_320.0 * at[1].to_radians().cos()), at[1] + side * cos / 110_574.0], h);
            s.frame();
        }
        let p = s.nav().route.as_ref().unwrap();
        assert_eq!(p.route.line[0], start, "replanned");
        assert!(p.progress > before + 100.0, "{before} → {}", p.progress);
    }

    /// A short excursion off the route, back on within two seconds.
    /// The route is kept.
    #[test]
    fn brief_excursion_kept() {
        let Some(f) = stjohns() else { return };
        let mut s = trip_to_lansing(f);
        s.drive(1_500.0, 20.0);
        let start = s.nav().route.as_ref().unwrap().route.line[0];
        let here = s.gps.unwrap().0;
        let off = aside(&s, 150.0);
        s.drive_path(&[here, off, here], 200.0);
        s.wait(0.6);
        assert_eq!(s.nav().route.as_ref().unwrap().route.line[0], start);
    }

    /// The view moved far off the route with no fix.
    /// Nothing is replanned: the view's centre isn't the car.
    #[test]
    fn no_fix_no_replan() {
        let Some(f) = stjohns() else { return };
        let mut s = trip_to_lansing(f);
        s.lose_fix();
        s.app.following = false;
        let start = s.nav().route.as_ref().unwrap().route.line[0];
        s.app.camera.set_lon_lat([-84.70, 42.90]);
        s.wait(5.0);
        assert_eq!(s.nav().route.as_ref().unwrap().route.line[0], start);
    }
}

mod map_area {
    use super::*;

    /// Searching "coffee" in Map area from St Johns, until settled.
    fn searched(f: &Files) -> Sim {
        let mut s = sim(f, ST_JOHNS, false);
        s.key(annaiki_itest::keys::SLASH);
        s.key(annaiki_itest::keys::TAB);
        assert_eq!(s.shell().context(), Context::MapArea);
        s.type_keys("coffee");
        s.settle();
        s.run(2.0);
        s
    }

    /// A Map area search.
    /// The area is held where it was asked, though the map then frames what was found; places matching as well rank by distance.
    #[test]
    fn area_held() {
        let Some(f) = stjohns() else { return };
        let s = searched(f);
        let area = s.app.iface.search_area().expect("an area held");
        assert!(meters(area, ST_JOHNS) < 3_000.0);
        assert!(!s.app.iface.area_moved());
        assert!(!s.showing(Id::SearchHere));
        let hits = s.shell().hits();
        assert!(hits.iter().take(3).all(|h| far(h, ST_JOHNS) < 3_000.0));
        assert!(
            hits.iter().enumerate().all(|(i, a)| hits[i + 1..].iter().all(|b| a.score != b.score || a.meters <= b.meters + 1e-6)),
            "places matching as well should rank by distance"
        );
    }

    /// The map moved by hand to Lansing after a Map area search.
    /// "Search this area" is offered; the area stays where it was until it's pressed.
    #[test]
    fn moved_offers_search_here() {
        let Some(f) = stjohns() else { return };
        let mut s = searched(f);
        let area = s.app.iface.search_area().unwrap();
        s.app.camera.set_lon_lat(LANSING);
        s.run(1.0);
        assert!(s.app.iface.area_moved());
        assert!(s.showing(Id::SearchHere));
        assert_eq!(s.app.iface.search_area(), Some(area));
    }

    /// "Search this area" pressed over Lansing.
    /// The area moves to the map's middle and Lansing's cafés come first, by distance from there.
    #[test]
    fn search_here_moves_area() {
        let Some(f) = stjohns() else { return };
        let mut s = searched(f);
        s.app.camera.set_lon_lat(LANSING);
        s.app.camera.zoom = 14.0;
        s.run(1.0);
        s.click(Id::SearchHere);
        s.settle();
        let area = s.app.iface.search_area().expect("an area held");
        assert!(meters(area, LANSING) < 5_000.0, "{} m from Lansing", meters(area, LANSING));
        let hits = s.shell().hits();
        assert!(far(&hits[0], LANSING) < 5_000.0, "{} first", hits[0].name);
        assert!(!s.app.iface.area_moved());
    }
}

mod freeway_route {
    use super::*;

    fn detroit_to_grand_rapids(f: &Files) -> Route {
        route(f, DETROIT, GRAND_RAPIDS)
    }

    /// Downtown Detroit to downtown Grand Rapids.
    /// About 254 km in two and a half hours, mostly on I-96.
    #[test]
    fn length_and_time() {
        let Some(f) = michigan() else { return };
        let r = detroit_to_grand_rapids(f);
        assert!((235_000.0..275_000.0).contains(&r.meters), "{} m", r.meters);
        assert!((130.0 * 60.0..190.0 * 60.0).contains(&r.seconds), "{} s", r.seconds);
        let steps = Guide::new(f.g).steps(&r);
        assert!(steps.iter().any(|s| s.routes.iter().any(|x| x.number == "96")), "no step onto I-96");
    }

    /// Its freeway exits.
    /// Exit 18C onto I-696 toward Lansing on the left, and exit 77C toward Ottawa Avenue at the end, each announced 2 miles out.
    #[test]
    fn exit_steps() {
        let Some(f) = michigan() else { return };
        let r = detroit_to_grand_rapids(f);
        let steps = Guide::new(f.g).steps(&r);
        let exit = |n: &str| steps.iter().find(|s| matches!(s.kind, Kind::Exit(_)) && s.exit == n).unwrap_or_else(|| panic!("no exit {n}"));
        let a = exit("18C");
        assert!(matches!(a.kind, Kind::Exit(true)), "18C leaves to the left");
        assert!(a.destination.contains("Lansing"), "{}", a.destination);
        let b = exit("77C");
        assert!(matches!(b.kind, Kind::Exit(false)));
        assert!(b.destination.contains("Ottawa"), "{}", b.destination);
        assert!(a.freeway && b.freeway);
        assert_eq!(a.advance, FREEWAY_ADVANCE);
        assert!(a.at < b.at);
    }

    /// The exits the route passes.
    /// Dozens, in order along it, with Howell's among them; only those it leaves by are marked taken.
    #[test]
    fn exits_passed() {
        let Some(f) = michigan() else { return };
        let r = detroit_to_grand_rapids(f);
        let guide = Guide::new(f.g);
        let passed = guide.exits(&r);
        assert!(passed.len() > 40, "{}", passed.len());
        assert!(passed.windows(2).all(|w| w[0].at <= w[1].at));
        let text = |x: &annaiki_route::guidance::Passed| guide.exit_string(f.g.exits[x.exit].text).to_owned();
        assert!(passed.iter().any(|x| text(x).contains("Howell")));
        let taken: Vec<_> = passed.iter().filter(|x| x.taken).collect();
        assert!(!taken.is_empty() && taken.len() < 8, "{} taken", taken.len());
    }

    /// The trip followed in the viewer, 50 km in.
    /// The exits ahead start past the car and end at the one the route leaves by.
    #[test]
    fn exits_ahead_while_driving() {
        let Some(f) = michigan() else { return };
        let mut s = sim(f, DETROIT, false);
        s.nav_mut().plan(DETROIT, None, GRAND_RAPIDS);
        s.fix(DETROIT, 180.0);
        s.frame();
        s.drive(50_000.0, 35.0);
        let rows = s.nav().exits_ahead(8);
        assert!(!rows.is_empty());
        assert!(rows.windows(2).all(|w| w[0].distance <= w[1].distance));
        assert!(rows[0].distance >= 0.0);
        let last = rows.last().unwrap();
        assert!(rows.len() == 8 || last.taken, "the list ends at the exit taken");
    }
}

mod exit_list {
    use super::*;

    /// The viewer following I-96 east without a route, 140 km in.
    fn on_i96(f: &Files) -> Option<Sim> {
        let mut s = sim(f, DETROIT, true);
        let c = s.app.exits.as_ref()?.find("I96 E").expect("I-96 east corridor");
        s.app.corridor = Some((c, 140_000.0));
        s.run(1.0);
        Some(s)
    }

    /// Driving I-96 east with no route.
    /// The exit list is drawn at the screen's right.
    #[test]
    fn shown_without_a_route() {
        let Some(f) = michigan() else { return };
        let Some(s) = on_i96(f) else { return };
        assert!(s.nav().route.is_none());
        assert!(s.exit_parts.0 > 0 && s.exit_parts.1 > 0, "{:?}", s.exit_parts);
        let r = s.exit_rect.expect("a list");
        assert!(r[0] > s.app.camera.viewport[0] as f32 * 0.5, "{r:?}");
    }

    /// The exits ahead on the corridor, a kilometre apart in time.
    /// Nearest first; a kilometre on, the nearest is a kilometre closer or passed.
    #[test]
    fn nearest_first_and_counting_down() {
        let Some(f) = michigan() else { return };
        let Some(mut s) = on_i96(f) else { return };
        let (c, along) = s.app.corridor.unwrap();
        let rows = s.app.exits.as_ref().unwrap().ahead(c, along, 6, |_| None);
        assert!(rows.len() >= 3);
        assert!(rows.windows(2).all(|w| w[0].distance <= w[1].distance));
        let first = rows[0].clone();
        s.run(1_000.0 / annaiki::app::DRIVE_SPEED as f64);
        let (_, along2) = s.app.corridor.unwrap();
        let later = s.app.exits.as_ref().unwrap().ahead(c, along2, 6, |_| None);
        let moved = (along2 - along) as f64;
        assert!((moved - 1_000.0).abs() < 100.0, "{moved}");
        if let Some(same) = later.iter().find(|r| r.number == first.number && r.text == first.text) {
            assert!(((first.distance - same.distance) as f64 - moved).abs() < 50.0, "{} → {}", first.distance, same.distance);
        }
    }

    /// The car's position matched back to a corridor as it drives.
    /// It stays on I-96 east the whole way.
    #[test]
    fn stays_on_the_corridor() {
        let Some(f) = michigan() else { return };
        let Some(mut s) = on_i96(f) else { return };
        let (c, _) = s.app.corridor.unwrap();
        for _ in 0..10 {
            s.run(2.0);
            let (ll, heading) = (s.app.camera.lon_lat(), s.app.camera.heading());
            let got = s.app.exits.as_mut().unwrap().locate(ll, heading).map(|x| x.0);
            assert_eq!(got, Some(c));
        }
    }

    /// The view in a city street grid away from any freeway.
    /// No exit list is drawn.
    #[test]
    fn none_off_the_freeway() {
        let Some(f) = michigan() else { return };
        let mut s = sim(f, ST_JOHNS, true);
        s.run(0.5);
        assert_eq!(s.exit_parts, (0, 0));
        assert!(s.exit_rect.is_none());
    }
}

mod along_route {
    use super::*;

    fn gas(f: &Files, r: &Route, progress: f64) -> Vec<Hit> {
        find(f, "gas", Around::Route { route: r, progress, horizon: 3600.0, detour: 600.0 })
    }

    /// "gas" along Detroit to Grand Rapids.
    /// Each costs at most the detour allowed, and they come in the order they're passed.
    #[test]
    fn in_order_within_the_detour() {
        let Some(f) = michigan() else { return };
        let r = route(f, DETROIT, GRAND_RAPIDS);
        let hits = gas(f, &r, 0.0);
        assert!(hits.len() >= 5);
        assert!(hits.iter().all(|h| h.detour.is_some_and(|d| (0.0..=600.0).contains(&d))));
        let ahead: Vec<f64> = hits.iter().map(|h| h.ahead.unwrap()).collect();
        assert!(ahead.windows(2).all(|w| w[0] <= w[1]), "{ahead:?}");
        assert!(ahead.iter().all(|&a| a <= r.meters));
    }

    /// The same search 100 km along.
    /// Nothing behind the car is listed, and how far ahead counts from the car.
    #[test]
    fn nothing_behind() {
        let Some(f) = michigan() else { return };
        let r = route(f, DETROIT, GRAND_RAPIDS);
        let hits = gas(f, &r, 100_000.0);
        assert!(!hits.is_empty());
        for h in &hits {
            let beside = (0..r.line.len()).min_by(|&a, &b| plan::meters(r.line[a], h.point).total_cmp(&plan::meters(r.line[b], h.point))).unwrap();
            assert!(r.along[beside] > 100_000.0 - 1_000.0, "{} is {} km along", h.name, r.along[beside] / 1000.0);
            let ahead = h.ahead.unwrap();
            assert!((ahead - (r.along[beside] - 100_000.0)).abs() < 3_000.0, "{} said {} km ahead", h.name, ahead / 1000.0);
        }
    }

    /// Gas along the route asked in the viewer while following it.
    /// The sheet looks along the route, and each row is a stop that adds little.
    #[test]
    fn in_the_sheet() {
        let Some(f) = michigan() else { return };
        let mut s = sim(f, DETROIT, false);
        s.nav_mut().plan(DETROIT, None, GRAND_RAPIDS);
        s.fix(DETROIT, 180.0);
        s.frame();
        s.drive(20_000.0, 35.0);
        s.click(Id::TripSearch);
        s.settle();
        assert_eq!(s.shell().context(), Context::Route);
        s.type_keys("gas");
        s.settle();
        let progress = s.nav().route.as_ref().unwrap().progress;
        let hits = s.shell().hits();
        assert!(!hits.is_empty());
        assert!(hits.iter().all(|h| h.detour.is_some_and(|d| d <= 600.0) && h.ahead.is_some_and(|a| (0.0..=144_000.0).contains(&a))));
        assert!(progress > 15_000.0);
    }
}

/// The two-lane roundabout where East Pershing Boulevard, Converse Avenue
/// and East 19th Street meet, in Cheyenne, WY: five legs.
mod cheyenne_roundabout {
    use super::*;

    /// Westbound on East Pershing Boulevard, 300 m east of the roundabout.
    const FROM: [f64; 2] = [-104.7862, 41.14569];

    /// The roundabout step of a route from `FROM` to `to`.
    fn through(to: [f64; 2]) -> Option<annaiki_route::guidance::Step> {
        let mut n = real::data("cheyenne")?.nav();
        assert!(n.plan(FROM, Some(270.0), to));
        n.route.unwrap().steps.into_iter().find(|s| matches!(s.kind, Kind::Roundabout(_)))
    }

    /// Out to Converse Avenue northbound.
    /// Exit 1 of five, its arrow to the right.
    #[test]
    fn converse_north() {
        let Some(s) = through([-104.7901, 41.1480]) else { return };
        let rb = s.roundabout.expect("a diagram");
        assert_eq!((s.kind, rb.exits.len(), rb.taken), (Kind::Roundabout(1), 5, 0));
        assert!((60.0..120.0).contains(&rb.exits[0]), "{:?}", rb.exits);
    }

    /// On westbound along East Pershing Boulevard.
    /// Exit 2, about straight across.
    #[test]
    fn pershing_west() {
        let Some(s) = through([-104.7935, 41.14583]) else { return };
        let rb = s.roundabout.expect("a diagram");
        assert_eq!((s.kind, rb.taken), (Kind::Roundabout(2), 1));
        assert!(rb.exits[1] < 45.0 || rb.exits[1] > 315.0, "{:?}", rb.exits);
    }

    /// Out to Converse Avenue southbound.
    /// Exit 4, its arrow to the left; the exits go round anticlockwise
    /// from the way in, the last back east.
    #[test]
    fn converse_south() {
        let Some(s) = through([-104.79005, 41.1436]) else { return };
        let rb = s.roundabout.expect("a diagram");
        assert_eq!((s.kind, rb.taken), (Kind::Roundabout(4), 3));
        assert!((240.0..300.0).contains(&rb.exits[3]), "{:?}", rb.exits);
        let mut from = 180.0;
        for &a in &rb.exits {
            let round = (from - a).rem_euclid(360.0);
            assert!(round > 0.0 && round < 180.0, "{:?} not anticlockwise", rb.exits);
            from = a;
        }
    }
}

mod drive_to_ann_arbor {
    use super::*;
    use annaiki_format::signs::{SHIELD_INTERSTATE, SHIELD_US};

    const ANN_ARBOR: [f64; 2] = [-83.7060, 42.3025];
    const MPH: f64 = 0.44704;

    /// St Johns to Ann Arbor, planned.
    fn planned(f: &Files) -> Sim {
        let mut s = sim(f, ST_JOHNS, false);
        assert!(s.nav_mut().plan(ST_JOHNS, None, ANN_ARBOR));
        s
    }

    fn drive(s: &Sim) -> &annaiki::drive::Drive {
        s.app.drive.as_ref().expect("driving")
    }

    /// The whole way driven by each typical car, its battery or tank
    /// metered as it goes: what it drew is within a tenth of what the
    /// route's energy was expected to be.
    #[test]
    fn drew_what_was_expected() {
        let Some(f) = michigan() else { return };
        for v in [annaiki_route::energy::ELECTRIC, annaiki_route::energy::COMBUSTION] {
            let mut s = sim(f, ST_JOHNS, false);
            s.nav_mut().vehicle = v;
            s.nav_mut().level = 0.9 * v.capacity;
            s.nav_mut().outside = Some(8.0);
            assert!(s.nav_mut().plan(ST_JOHNS, None, ANN_ARBOR));
            let expected = s.nav().route.as_ref().unwrap().energy_total();
            s.app.drive_from(0.0);
            let t0 = s.t;
            while !drive(&s).parked() && s.t - t0 < 2.0 * 3600.0 {
                s.frame();
            }
            let drawn = 0.9 * v.capacity - s.nav().level;
            eprintln!("{:?}: drew {:.2}, expected {:.2} ({:+.1}%)", v.powertrain, v.quantity(drawn), v.quantity(expected), (drawn / expected - 1.0) * 100.0);
            assert!((drawn / expected - 1.0).abs() < 0.1, "{:?}: drew {drawn:.0} J, expected {expected:.0}", v.powertrain);
        }
    }

    /// The whole way at 60 frames a second, measured as a car is.
    /// Its sideways pull is within a town corner's, and at freeway speeds
    /// within a brisk curve's; it accelerates, brakes and changes its
    /// acceleration as drivers do; its receiver's fixes read back stay
    /// within a few metres.
    #[test]
    fn plausible_all_the_way() {
        let Some(f) = michigan() else { return };
        let mut s = planned(f);
        s.opts.dt = 1.0 / 60.0;
        s.app.drive_from(0.0);
        let mut trace = Vec::new();
        while !drive(&s).parked() && s.t < 2.0 * 3600.0 {
            s.frame();
            trace.push(s.moment().unwrap());
        }
        let w = annaiki_itest::worst(&trace);
        assert!(w.pull.0 < 3.5 && w.acceleration.0 < 2.3 && w.braking.0 < 2.5 && w.jerk.0 < 4.5 && w.fix.0 < 4.5, "{w:?}");
        let fast: Vec<&annaiki_itest::Moment> = trace.iter().filter(|x| x.speed > 20.0).collect();
        let pull = fast.iter().map(|x| x.speed * x.speed * x.curvature.abs()).fold(0.0, f64::max);
        // An interchange's curves, unposted, taken a little briskly.
        assert!(pull < 3.0, "{pull:.2} m/s² at speed");
    }

    /// The whole way driven by the simulated car.
    /// It pulls away from a standstill, takes the turn onto State Street
    /// slowly, holds US 127's posted 75 mph and never goes over it, and
    /// stops at the end, in about the time the limits allow.
    #[test]
    fn driven_as_a_driver_would() {
        let Some(f) = michigan() else { return };
        let mut s = planned(f);
        s.app.drive_from(0.0);
        let t0 = s.t;
        let (mut turn, mut top) = (f64::INFINITY, 0.0f64);
        while !drive(&s).parked() && s.t - t0 < 2.0 * 3600.0 {
            s.frame();
            let d = drive(&s);
            if (30.0..60.0).contains(&d.along) {
                turn = turn.min(d.speed);
            }
            top = top.max(d.speed);
        }
        let minutes = (s.t - t0) / 60.0;
        assert!(drive(&s).parked(), "arrived and stopped");
        assert!(turn < 18.0 * MPH, "the turn onto State Street at {:.1} mph", turn / MPH);
        assert!((top - 75.0 * MPH).abs() < 0.5 * MPH, "top speed {:.1} mph", top / MPH);
        assert!((65.0..85.0).contains(&minutes), "{minutes:.1} min");
    }

    /// The whole way at 60 frames a second.
    /// Through curves the car holds a speed rather than braking and pulling
    /// away by turns: where it changes from slowing to speeding up and back
    /// within 30 m, by under 1.5 m/s.
    #[test]
    fn holds_a_speed_through_curves() {
        let Some(f) = michigan() else { return };
        let mut s = planned(f);
        s.opts.dt = 1.0 / 60.0;
        s.app.drive_from(0.0);
        let (mut was, mut rising, mut turns) = (0.0f64, None::<bool>, Vec::new());
        while !drive(&s).parked() && s.t < 2.0 * 3600.0 {
            s.frame();
            let d = drive(&s);
            let dv = d.speed - was;
            if dv.abs() > 1e-6 {
                if rising.is_some_and(|r| r != (dv > 0.0)) {
                    turns.push((d.along, d.speed));
                }
                rising = Some(dv > 0.0);
            }
            was = d.speed;
        }
        let sawing: Vec<_> = turns.windows(2).filter(|w| w[1].0 - w[0].0 < 30.0 && (w[1].1 - w[0].1).abs() >= 1.5).collect();
        assert!(sawing.is_empty(), "{sawing:?}");
    }

    /// The whole way followed at 60 frames a second, steadily and with
    /// frames of no time between (a display time predicted, then missed).
    /// At speed the view turns under half a degree a frame, eased, never
    /// snapping to the car's heading.
    #[test]
    fn the_view_turns_smoothly() {
        let Some(f) = michigan() else { return };
        for uneven in [false, true] {
            let mut s = planned(f);
            s.app.drive_from(0.0);
            let off = |a: f64, b: f64| ((a - b + 540.0).rem_euclid(360.0) - 180.0).abs();
            let mut view = s.app.camera.heading().to_degrees();
            let (mut worst, mut at, mut k) = (0.0f64, 0.0, 0u64);
            while !drive(&s).parked() && s.t < 2.0 * 3600.0 {
                k += 1;
                let dt = match k % 7 {
                    0 if uneven => 0.0,
                    1 if uneven => 2.0 / 60.0,
                    _ => 1.0 / 60.0,
                };
                s.step(dt);
                let v = s.app.camera.heading().to_degrees();
                if drive(&s).speed > 15.0 && off(v, view) > worst {
                    (worst, at) = (off(v, view), drive(&s).along);
                }
                view = v;
            }
            assert!(worst < 0.5, "{worst:.2}° in a frame at {at:.0} m along (uneven frames: {uneven})");
        }
    }

    /// Driving on I-96 at 70 mph, a stop added from the search along the
    /// route.
    /// The car carries on from where it is, at the speed it was going, on
    /// a leg from there to the stop.
    #[test]
    fn a_stop_added_while_driving_carries_on() {
        let Some(f) = michigan() else { return };
        let mut s = planned(f);
        s.app.drive_from(60_000.0);
        s.app.cruise();
        s.run(2.0);
        let (at, _) = s.app.car(None).unwrap();
        let (leg, speed) = (drive(&s).leg, drive(&s).speed);
        s.click(Id::TripSearch);
        s.settle();
        s.type_keys("gas");
        s.settle();
        let i = s.shell().hits().iter().position(|h| h.ahead.is_some_and(|a| a > 2_000.0)).expect("gas ahead");
        s.click(Id::Result(i));
        s.settle();
        // The card shows the way there from the car.
        let line = s.app.iface.proposed().expect("a proposed route").to_vec();
        let (car, _) = s.app.car(None).unwrap();
        assert!(meters(line[0], car) < 120.0, "from the car: {} m", meters(line[0], car));
        assert!(meters(*line.last().unwrap(), degrees(s.shell().place().unwrap().point)) < 300.0);
        let before = s.app.car(None).unwrap().0;
        s.click(Id::Go);
        s.frame();
        let after = s.app.car(None).unwrap().0;
        let d = drive(&s);
        assert_ne!(d.leg, leg, "on the new leg");
        assert!(d.along < 100.0, "from its start: {}", d.along);
        assert!(meters(before, after) < 2.0 * speed * s.opts.dt + 1.0, "no jump: {} m", meters(before, after));
        assert!((d.speed - speed).abs() < 3.0, "speed kept: {speed} → {}", d.speed);
        assert_eq!(s.nav().legs.len(), 1);
        assert!(meters(at, after) > 10.0, "it kept driving meanwhile");
        assert!(s.app.iface.proposed().is_none());
    }

    /// The exit list along the trip: on I-96 short of exit 148, on the
    /// ramp to US 23 south, and off the freeways at Plymouth Road.
    /// On I-96 it lists on past exit 148 into US 23's exits, by US 23's
    /// own numbers where M-14 runs with it; on the ramp its head is US 23
    /// south; past exit 41 there's none.
    #[test]
    fn exit_list_follows_the_route() {
        let Some(f) = michigan() else { return };
        let mut s = planned(f);
        let at = |s: &mut Sim, m: f64| {
            s.app.drive_from(m);
            s.app.cruise();
            s.frame();
        };
        let p = s.nav().route.as_ref().unwrap();
        let x148 = p.passed.iter().find(|x| string(f.g.exit_strings, f.g.exits[x.exit].number).starts_with("148")).expect("exit 148").at;
        at(&mut s, x148 - 3_000.0);
        let head = s.nav().freeway_here();
        assert_eq!(head.first().map(|r| (r.0.kind, r.0.number.as_str(), r.1)), Some((SHIELD_INTERSTATE, "96", b'E')), "{head:?}");
        let rows = s.nav().exits_ahead(40);
        let numbers: Vec<&str> = rows.iter().map(|r| r.number.as_str()).collect();
        let i = numbers.iter().position(|n| n.starts_with("148")).expect("148 listed");
        assert!(rows[i].taken && i + 1 < rows.len(), "{numbers:?}");
        // Exit 42, where M-14 east leaves US 23, isn't taken.
        let x42 = rows.iter().find(|r| r.number == "42").expect("exit 42");
        assert_eq!((x42.text.as_str(), x42.taken), ("Plymouth / Livonia", false));
        at(&mut s, x148 + 600.0);
        let head = s.nav().freeway_here();
        assert_eq!(head.first().map(|r| (r.0.kind, r.0.number.as_str(), r.1)), Some((SHIELD_US, "23", b'S')), "{head:?}");
        let x41 = s.nav().route.as_ref().unwrap().passed.iter().rfind(|x| x.taken).unwrap().at;
        at(&mut s, x41 + 300.0);
        assert!(s.nav().freeway_here().is_empty() && s.nav().exits_ahead(10).is_empty());
    }
}

mod toronto {
    use super::*;

    fn north_america() -> Option<&'static Files> {
        static F: OnceLock<Option<Files>> = OnceLock::new();
        F.get_or_init(|| load("north-america")).as_ref()
    }

    /// On the Gardiner eastbound west of Bathurst, to Front Street West.
    const GARDINER: [f64; 2] = [-79.4118, 43.6374];
    const FRONT: [f64; 2] = [-79.3985, 43.6415];

    /// Metres right of the route's line `at` is, by its nearest stretch
    /// between `lo` and `hi` metres along.
    fn beside(route: &annaiki_route::plan::Route, at: [f64; 2], lo: f64, hi: f64) -> f64 {
        let k = 111_320.0 * at[1].to_radians().cos();
        let local = |p: [i32; 2]| [(p[0] as f64 * 1e-7 - at[0]) * k, (p[1] as f64 * 1e-7 - at[1]) * 110_574.0];
        let mut best = (f64::INFINITY, 0.0);
        for (i, w) in route.line.windows(2).enumerate() {
            if route.along[i + 1] < lo || route.along[i] > hi {
                continue;
            }
            let (a, b) = (local(w[0]), local(w[1]));
            let ab = [b[0] - a[0], b[1] - a[1]];
            let len2 = ab[0] * ab[0] + ab[1] * ab[1];
            if len2 < 1e-6 {
                continue;
            }
            let t = (-(a[0] * ab[0] + a[1] * ab[1]) / len2).clamp(0.0, 1.0);
            let d = (a[0] + ab[0] * t).hypot(a[1] + ab[1] * t);
            if d < best.0 {
                // The stretch's side of the car, by its cross product.
                best = (d, (a[0] * ab[1] - a[1] * ab[0]).signum() * d);
            }
        }
        best.1
    }

    /// Off the Gardiner at Spadina (exit 153), up Spadina Avenue and left
    /// at Front Street West, as in a report of the drive crossing several
    /// lanes just short of the turn and swinging wide out of it.
    /// The car is in the turn's lane well before it and keeps there, takes
    /// the turn without running wide of its lane out, and pulls, brakes and
    /// changes its acceleration as drivers do in town.
    #[test]
    fn up_spadina_and_left_at_front() {
        let Some(f) = north_america() else { return };
        let mut s = sim(f, GARDINER, false);
        assert!(s.nav_mut().plan(GARDINER, Some(80.0), FRONT));
        let planned = s.nav_mut().route.as_ref().unwrap();
        let turn = planned.steps.iter().find(|st| st.name.contains("Front")).map(|st| st.at).expect("the turn onto Front Street");
        let line = planned.route.clone();
        s.opts.dt = 1.0 / 60.0;
        s.app.drive_from(0.0);
        let mut trace = Vec::new();
        while !s.app.drive.as_ref().unwrap().parked() && s.t < 900.0 {
            s.frame();
            trace.push(s.moment().unwrap());
        }
        let actual = |x: &annaiki_itest::Moment| -beside(&line, x.at, x.along - 30.0, x.along + 30.0);
        // Its lane for the turn, a while before it.
        let approach: Vec<&annaiki_itest::Moment> = trace.iter().filter(|x| (turn - 50.0..turn - 20.0).contains(&x.along)).collect();
        assert!(approach.windows(2).all(|w| w[0].offset == w[1].offset), "changing lanes in the 50 m before the turn");
        let off = approach.iter().map(|x| (actual(x) - x.offset).abs()).fold(0.0, f64::max);
        assert!(off < 0.5, "{off:.2} m off its lane for the turn");
        // Out of the turn, in its lane, not swinging past it.
        let after: Vec<&annaiki_itest::Moment> = trace.iter().filter(|x| (turn + 20.0..turn + 90.0).contains(&x.along)).collect();
        let wide = after.iter().map(|x| (actual(x) - x.offset).abs()).fold(0.0, f64::max);
        assert!(wide < 0.8, "{wide:.2} m off its lane out of the turn");
        let w = annaiki_itest::worst(&trace);
        assert!(w.pull.0 < 4.6 && w.acceleration.0 < 2.3 && w.braking.0 < 3.0 && w.jerk.0 < 4.0, "{w:?}");
    }
}
