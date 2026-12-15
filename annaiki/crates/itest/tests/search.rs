//! Search: addresses, streets, places and localities, read from what's
//! typed and ranked by where the search is.

use annaiki::nav::{Nav, Where};
use annaiki_itest::pbf::Kind;
use annaiki_itest::{Fixture, Map, e7};
use annaiki_route::file::Routing;
use annaiki_route::metric::{Metric, Preferences};
use annaiki_route::overlay::{self, Weights};
use annaiki_route::plan::{self, Route};
use annaiki_search::category::CATEGORIES;
use annaiki_search::file::SearchFile;
use annaiki_search::query::{Around, Hit, Number, Request, Searcher, What};
use std::sync::{Arc, LazyLock};

struct Data {
    f: Fixture,
    g: &'static Routing<'static>,
    s: &'static SearchFile<'static>,
    w: Weights<'static>,
}

impl Data {
    fn new(m: &Map) -> Self {
        let f = Fixture::build(m);
        let (g, s) = (f.routing(), f.search());
        let w = Weights::precomputed(g, 0).unwrap_or_else(|| overlay::customize(g, &Metric::new(g, Preferences::default())));
        Data { f, g, s, w }
    }

    fn find(&self, text: &str, around: Around) -> Vec<Hit> {
        Searcher::new(self.s, self.g).search(&Request { text, around, limit: 12, prefs: Preferences::default(), weights: Some(&self.w) }).0
    }

    /// Nowhere in particular: by the words alone.
    fn words(&self, text: &str) -> Vec<Hit> {
        self.find(text, Around::View(None))
    }

    fn car(&self, text: &str, at: [f64; 2], heading: Option<f64>) -> Vec<Hit> {
        self.find(text, Around::Car { at: e7(at), heading })
    }

    fn road_of(&self, h: &Hit) -> &str {
        let a = h.access.unwrap_or_else(|| panic!("{} has no road position", h.name));
        self.g.str(self.g.ways[self.g.edges[a.edge as usize].way as usize].name)
    }
}

fn names(hits: &[Hit]) -> Vec<&str> {
    hits.iter().map(|h| h.name.as_str()).collect()
}

fn first<'h>(hits: &'h [Hit], query: &str) -> &'h Hit {
    hits.first().unwrap_or_else(|| panic!("nothing found for {query:?}"))
}

fn position(hits: &[Hit], name: &str) -> usize {
    hits.iter().position(|h| h.name == name).unwrap_or_else(|| panic!("{name} not in {:?}", names(hits)))
}

/// Metres between two points in 1e-7 degrees.
fn apart(a: [i32; 2], b: [i32; 2]) -> f64 {
    plan::meters(a, b)
}

/// Which side of its road a point is, from the road's own geometry: 1
/// right, -1 left of the edge driven forward, as the search file keeps it.
fn side_of(g: &Routing, edge: u32, p: [i32; 2]) -> i8 {
    let pts = g.edge_points(edge);
    let (mut best, mut side) = (f64::MAX, 0);
    for w in pts.windows(2) {
        let ab = plan::offset(w[0], w[1]);
        let ap = plan::offset(w[0], p);
        let len2 = ab[0] * ab[0] + ab[1] * ab[1];
        let t = ((ap[0] * ab[0] + ap[1] * ab[1]) / len2).clamp(0.0, 1.0);
        let d = (ap[0] - ab[0] * t).hypot(ap[1] - ab[1] * t);
        if d < best {
            best = d;
            side = if ab[0] * ap[1] - ab[1] * ap[0] > 0.0 { -1 } else { 1 };
        }
    }
    side
}

/// A point `t` of the way from one named node to another, moved metres
/// east and north.
fn by(m: &Map, a: char, b: char, t: f64, east: f64, north: f64) -> [f64; 2] {
    m.offset(m.between(a, b, t), east, north)
}

fn address(m: &mut Map, at: [f64; 2], number: &str, street: &str, extra: &[(&str, &str)]) -> i64 {
    let mut t = vec![("addr:housenumber", number), ("addr:street", street)];
    t.extend_from_slice(extra);
    m.point(at, &t)
}

/// A boundary relation around a rectangle `w` by `h` metres.
fn boundary(m: &mut Map, center: [f64; 2], w: f64, h: f64, level: &str, name: &str) {
    let ring = m.area(center, w, h, &[]);
    m.relation(&[(Kind::Way, ring, "outer")], &[("type", "boundary"), ("boundary", "administrative"), ("admin_level", level), ("name", name)]);
}

const TESTVILLE: &[(&str, &str)] = &[("addr:city", "Testville"), ("addr:postcode", "48800")];

/// A small town with its streets, addresses and places, in a county in
/// Michigan; Bath Charter Township to its east; Lansing and East Lansing to
/// its south.
static TOWN: LazyLock<(Data, Map)> = LazyLock::new(|| {
    let mut m = Map::grid(
        100.0,
        "
        a-----b-----c-----d
        |     |     |     |
        e-----f-----g-----h
        |     |     |     |
        i-----j-----k-----l
        |     |
        m-----n
        ",
    );
    m.way("abcd", &[("highway", "secondary"), ("name", "Main Street")]);
    m.way("efg", &[("highway", "residential"), ("name", "West Walker Street")]);
    m.way("gh", &[("highway", "residential"), ("name", "East Walker Street")]);
    m.way("mn", &[("highway", "residential"), ("name", "Walker Road")]);
    m.way("ijkl", &[("highway", "primary"), ("name", "Grand River Avenue")]);
    m.way("aeim", &[("highway", "residential"), ("name", "North First Avenue")]);
    m.way("bfjn", &[("highway", "residential"), ("name", "7 Mile Road")]);
    m.way("cgk", &[("highway", "residential"), ("name", "Saint Clair Street")]);
    m.way("dhl", &[("highway", "residential"), ("name", "O'Brien Drive")]);

    // Addresses.
    let at = by(&m, 'a', 'b', 0.3, 0.0, 15.0);
    address(&mut m, at, "120", "Main Street", TESTVILLE);
    let at = by(&m, 'a', 'b', 0.6, 0.0, 15.0);
    address(&mut m, at, "140", "Main Street", TESTVILLE);
    let at = by(&m, 'i', 'j', 0.2, 0.0, 15.0);
    address(&mut m, at, "12B", "Grand River Avenue", TESTVILLE);
    let at = by(&m, 'j', 'k', 0.5, 0.0, 15.0);
    address(&mut m, at, "500", "Grand River Avenue", TESTVILLE);
    let at = by(&m, 'c', 'g', 0.5, 15.0, 0.0);
    address(&mut m, at, "71-21", "Saint Clair Street", TESTVILLE);
    let at = by(&m, 'b', 'f', 0.5, 15.0, 0.0);
    address(&mut m, at, "N123W4567", "7 Mile Road", TESTVILLE);
    let at = by(&m, 'd', 'h', 0.5, -15.0, 0.0);
    address(&mut m, at, "123 1/2", "O'Brien Drive", TESTVILLE);
    // An interpolation line on North First Avenue, 100 to 200 by twos.
    let (x, y) = (by(&m, 'a', 'e', 0.1, 15.0, 0.0), by(&m, 'e', 'i', 0.5, 15.0, 0.0));
    m.node('X', x).tag('X', &[("addr:housenumber", "100"), ("addr:street", "North First Avenue")]);
    m.node('Y', y).tag('Y', &[("addr:housenumber", "200"), ("addr:street", "North First Avenue")]);
    m.way("XY", &[("addr:interpolation", "even")]);
    // Another on O'Brien Drive, across East Walker Street's end: 310 falls
    // at the corner.
    let (p, q) = (by(&m, 'd', 'h', 0.8, -15.0, 0.0), by(&m, 'h', 'l', 0.2, -15.0, 0.0));
    m.node('P', p).tag('P', &[("addr:housenumber", "300"), ("addr:street", "O'Brien Drive")]);
    m.node('Q', q).tag('Q', &[("addr:housenumber", "320"), ("addr:street", "O'Brien Drive")]);
    m.way("PQ", &[("addr:interpolation", "even")]);

    // Places.
    let at = by(&m, 'a', 'b', 0.8, 0.0, 20.0);
    m.point(at, &[("amenity", "fuel"), ("name", "Speedway"), ("brand", "Speedway")]);
    let at = by(&m, 'i', 'j', 0.7, 0.0, -20.0);
    m.point(at, &[("amenity", "fuel"), ("brand", "Shell")]);
    let at = by(&m, 'c', 'd', 0.5, 0.0, 20.0);
    m.point(at, &[("amenity", "cafe"), ("name", "Bean There"), ("alt_name", "The Bean Counter"), ("opening_hours", "Mo-Su 06:00-18:00")]);
    let at = by(&m, 'e', 'f', 0.5, 0.0, 20.0);
    m.point(at, &[("shop", "convenience"), ("name", "Corner Mart")]);
    let at = by(&m, 'k', 'l', 0.5, 0.0, -20.0);
    m.point(at, &[("amenity", "charging_station")]);
    let at = by(&m, 'g', 'h', 0.5, 0.0, -20.0);
    m.point(at, &[("amenity", "fast_food"), ("name", "McDonald's")]);
    let at = by(&m, 'c', 'g', 0.3, -20.0, 0.0);
    m.point(at, &[("amenity", "place_of_worship"), ("name", "St. Mary's Church")]);
    let at = by(&m, 'a', 'b', 0.1, 0.0, -20.0);
    m.point(at, &[("amenity", "parking"), ("name", "Town Lot")]);
    // Businesses as a building, a bare outline and a multipolygon.
    let at = by(&m, 'j', 'k', 0.3, 0.0, 30.0);
    m.area(at, 20.0, 20.0, &[("building", "yes"), ("shop", "bakery"), ("name", "Crumb Bakery")]);
    let at = by(&m, 'b', 'c', 0.5, 0.0, -30.0);
    m.area(at, 20.0, 20.0, &[("shop", "florist"), ("name", "Petal Pushers")]);
    let at = by(&m, 'f', 'g', 0.5, 0.0, -40.0);
    let ring = m.area(at, 30.0, 20.0, &[]);
    m.relation(&[(Kind::Way, ring, "outer")], &[("type", "multipolygon"), ("amenity", "restaurant"), ("name", "Big Table")]);
    // What isn't a place to go to.
    let line = [by(&m, 'k', 'l', 0.1, 0.0, 60.0), by(&m, 'k', 'l', 0.5, 0.0, 90.0), by(&m, 'k', 'l', 0.9, 0.0, 60.0)];
    m.way_at(&line, &[("leisure", "track"), ("name", "Speed Loop")]);
    let at = by(&m, 'a', 'b', 0.5, 0.0, -10.0);
    m.point(at, &[("public_transport", "platform"), ("name", "Main Street Platform")]);
    let at = by(&m, 'c', 'd', 0.2, 0.0, -20.0);
    m.point(at, &[("amenity", "parking"), ("access", "private"), ("name", "Staff Parking")]);

    // Localities.
    let middle = m.between('a', 'l', 0.5);
    boundary(&mut m, middle, 2500.0, 1500.0, "8", "Testville");
    m.point(m.between('f', 'g', 0.5), &[("place", "town"), ("name", "Testville"), ("population", "4000")]);
    let (county, state) = (m.offset(middle, 3000.0, -5000.0), m.offset(middle, 0.0, -10000.0));
    boundary(&mut m, county, 20000.0, 20000.0, "6", "Clinton County");
    boundary(&mut m, state, 60000.0, 60000.0, "4", "Michigan");

    // Bath Charter Township, east; its addresses' town is DeWitt.
    let bath = m.offset(middle, 6000.0, 0.0);
    boundary(&mut m, bath, 3000.0, 3000.0, "7", "Bath Charter Township");
    m.way_at(&[m.offset(bath, -1000.0, 0.0), m.offset(bath, 1000.0, 0.0)], &[("highway", "tertiary"), ("name", "Webster Road")]);
    let at = m.offset(bath, 0.0, 15.0);
    address(&mut m, at, "13751", "Webster Road", &[("addr:city", "DeWitt"), ("addr:postcode", "48820")]);
    m.way_at(&[m.offset(bath, -1000.0, 800.0), m.offset(bath, 1000.0, 800.0)], &[("highway", "residential"), ("name", "Herbison Road")]);
    let at = m.offset(bath, 200.0, 815.0);
    address(&mut m, at, "2100", "Herbison Road", &[("addr:city", "DeWitt")]);

    // Lansing and East Lansing, south, 6 km apart.
    let lansing = m.offset(middle, 0.0, -20000.0);
    let east = m.offset(lansing, 6000.0, 0.0);
    m.point(lansing, &[("place", "city"), ("name", "Lansing"), ("population", "112000")]);
    m.point(east, &[("place", "city"), ("name", "East Lansing"), ("population", "47000")]);
    m.way_at(&[m.offset(lansing, -500.0, 100.0), m.offset(lansing, 500.0, 100.0)], &[("highway", "residential"), ("name", "Grand Avenue")]);
    m.way_at(&[m.offset(east, -500.0, 100.0), m.offset(east, 500.0, 100.0)], &[("highway", "residential"), ("name", "Abbot Road")]);
    (Data::new(&m), m)
});

fn town() -> &'static Data {
    &TOWN.0
}

fn tmap() -> &'static Map {
    &TOWN.1
}

/// Ottawa, Ontario: a Canadian postcode, French street types, accents.
static OTTAWA: LazyLock<Data> = LazyLock::new(|| {
    let mut m = Map::grid_at(
        [-75.70, 45.43],
        100.0,
        "
        a-----b-----c
        |
        d-----e
        ",
    );
    m.way("abc", &[("highway", "secondary"), ("name", "Sussex Drive")]);
    m.way("ad", &[("highway", "residential"), ("name", "Chemin du Lac")]);
    m.way("de", &[("highway", "secondary"), ("name", "Boulevard Saint-Laurent")]);
    let at = by(&m, 'a', 'b', 0.5, 0.0, 15.0);
    address(&mut m, at, "24", "Sussex Drive", &[("addr:city", "Ottawa"), ("addr:postcode", "K1M 1M4")]);
    let at = by(&m, 'a', 'd', 0.5, 15.0, 0.0);
    address(&mut m, at, "8", "Chemin du Lac", &[("addr:city", "Ottawa"), ("addr:postcode", "K1M 2A1")]);
    let at = by(&m, 'd', 'e', 0.5, 0.0, 20.0);
    m.point(at, &[("amenity", "cafe"), ("name", "Café Rouge")]);
    let at = by(&m, 'b', 'c', 0.5, 0.0, 20.0);
    m.point(at, &[("amenity", "cafe"), ("name", "Tim Hortons"), ("brand", "Tim Hortons")]);
    let at = by(&m, 'b', 'c', 0.2, 0.0, -20.0);
    m.point(at, &[("shop", "bakery"), ("name", "Pâtisserie Ste-Anne")]);
    let middle = m.between('a', 'e', 0.5);
    m.point(middle, &[("place", "city"), ("name", "Ottawa"), ("population", "1000000")]);
    boundary(&mut m, middle, 40000.0, 40000.0, "4", "Ontario");
    Data::new(&m)
});

/// A straight 8 km primary road west to east, a side road 3 km south from
/// 3 km along it, and apart, a quiet residential lane: places beside them
/// for ranking near the car and along a route.
static ROAD: LazyLock<(Data, Map)> = LazyLock::new(|| {
    let line = format!("a{}c{}b", "-".repeat(29), "-".repeat(49));
    let mut m = Map::grid(100.0, &line);
    m.way("acb", &[("highway", "primary"), ("name", "Long Road")]);
    let d = m.offset(m.ll('c'), 0.0, -3000.0);
    m.node('d', d);
    m.way("cd", &[("highway", "residential"), ("name", "Side Road")]);
    let at = |m: &Map, col: f64, north: f64| m.offset(m.cell_at(col, 0.0), 0.0, north);
    // Along the way.
    let p = at(&m, 10.0, -15.0);
    m.point(p, &[("amenity", "fuel"), ("name", "Early Gas")]);
    let p = at(&m, 50.0, 15.0);
    m.point(p, &[("amenity", "fuel"), ("name", "Late Gas")]);
    let p = m.offset(d, 15.0, 0.0);
    m.point(p, &[("amenity", "fuel"), ("name", "Far Gas")]);
    // Either side of a car at 4 km, heading east.
    let p = at(&m, 37.0, 15.0);
    m.point(p, &[("amenity", "cafe"), ("name", "Back Beans")]);
    let p = at(&m, 47.0, -15.0);
    m.point(p, &[("amenity", "cafe"), ("name", "Front Beans")]);
    // Ahead of a car at 6 km: across the road, and a little further on the
    // near side.
    let p = at(&m, 70.0, 15.0);
    m.point(p, &[("shop", "tea"), ("name", "Tea Left")]);
    let p = at(&m, 70.8, -15.0);
    m.point(p, &[("shop", "tea"), ("name", "Tea Right")]);
    // The same on a quiet lane 3 km south.
    let q0 = m.offset(m.cell_at(60.0, 0.0), 0.0, -3000.0);
    let q1 = m.offset(q0, 2500.0, 0.0);
    m.way_at(&[q0, q1], &[("highway", "residential"), ("name", "Quiet Lane")]);
    let p = m.offset(q0, 1000.0, 15.0);
    m.point(p, &[("shop", "tea"), ("name", "Tea Left")]);
    let p = m.offset(q0, 1080.0, -15.0);
    m.point(p, &[("shop", "tea"), ("name", "Tea Right")]);
    (Data::new(&m), m)
});

fn road() -> &'static Data {
    &ROAD.0
}

fn rmap() -> &'static Map {
    &ROAD.1
}

/// A point on Long Road, `km` from its west end.
fn on_road(km: f64) -> [f64; 2] {
    rmap().cell_at(km * 10.0, 0.0)
}

/// The Quiet Lane's west end.
fn lane_start() -> [f64; 2] {
    let m = rmap();
    m.offset(m.cell_at(60.0, 0.0), 0.0, -3000.0)
}

/// The route along Long Road from its west end to its east end.
fn long_route() -> Route {
    let d = road();
    let (a, b) = (rmap().e7('a'), rmap().e7('b'));
    let from = plan::snap(d.g, a, Some(90.0)).unwrap();
    let to = plan::snap_destination(d.g, b).unwrap();
    plan::plan(d.g, &d.w, Preferences::default(), from, Some(90.0), to, &mut Default::default()).expect("route along Long Road")
}

mod addresses {
    use super::*;

    /// A full address with its town.
    /// That address comes first, exactly as numbered, on its own street.
    #[test]
    fn with_town() {
        let d = town();
        let q = "120 Main Street, Testville";
        let hits = d.words(q);
        let h = first(&hits, q);
        assert_eq!((h.what, h.name.as_str(), h.number), (What::Address, "120 Main Street", Some(Number::Exact)));
        assert_eq!(d.road_of(h), "Main Street");
        assert!(h.town.starts_with("Testville"), "town {:?}", h.town);
    }

    /// An address with its town, state and ZIP code.
    /// The same address is found, the extra parts read as where it is.
    #[test]
    fn with_state_and_zip() {
        let d = town();
        for q in ["120 Main Street, Testville, MI 48800", "120 Main Street, Testville, Michigan", "120 Main St 48800"] {
            let hits = d.words(q);
            let h = first(&hits, q);
            assert_eq!((h.name.as_str(), h.number), ("120 Main Street", Some(Number::Exact)), "{q}");
        }
    }

    /// A number between two that exist, and one near the only one known.
    /// It's placed between its neighbours on its side of the street; one
    /// far from any is the street itself.
    #[test]
    fn estimated_and_missing() {
        let d = town();
        let hits = d.words("130 Main Street, Testville");
        let h = first(&hits, "130 Main Street");
        assert_eq!(h.number, Some(Number::Estimated));
        let (a, b) = (e7(by(tmap(), 'a', 'b', 0.3, 0.0, 15.0)), e7(by(tmap(), 'a', 'b', 0.6, 0.0, 15.0)));
        assert!(apart(h.point, a) > 50.0 && apart(h.point, b) > 50.0 && apart(h.point, a) + apart(h.point, b) < apart(a, b) + 5.0, "between 120 and 140");
        let hits = d.words("990 Main Street, Testville");
        let h = first(&hits, "990 Main Street");
        assert_eq!((h.what, h.number), (What::Street, Some(Number::Missing)));
        assert_eq!(h.name, "Main Street");
    }
}

mod abbreviations {
    use super::*;

    /// Street types and directions abbreviated as USPS does.
    /// "N 1st Ave" finds North First Avenue, as does every mix of spellings.
    #[test]
    fn types_and_directions() {
        let d = town();
        for q in ["N 1st Ave", "North First Avenue", "n first ave", "N. 1st Av"] {
            let hits = d.words(q);
            assert_eq!(first(&hits, q).name, "North First Avenue", "{q}");
        }
    }

    /// Ordinals as words or numbers.
    /// "First" and "1st" are the same word both ways round.
    #[test]
    fn ordinals() {
        let d = town();
        let a = d.words("1st Ave");
        let b = d.words("First Avenue");
        assert_eq!(first(&a, "1st Ave").name, "North First Avenue");
        assert_eq!(first(&b, "First Avenue").name, "North First Avenue");
        assert!((a[0].score - b[0].score).abs() < 1e-9, "the same match either way");
    }

    /// "St" for Saint and for Street at once.
    /// "St Clair St" finds Saint Clair Street; "St Marys" finds St. Mary's
    /// Church.
    #[test]
    fn saint_and_street() {
        let d = town();
        let hits = d.words("St Clair St");
        assert_eq!(first(&hits, "St Clair St").name, "Saint Clair Street");
        let hits = d.words("saint marys church");
        assert_eq!(first(&hits, "saint marys church").name, "St. Mary's Church");
    }
}

mod lowercase {
    use super::*;

    /// An address typed in lowercase with no commas.
    /// The town is still read off the end and the address found exactly.
    #[test]
    fn no_commas() {
        let d = town();
        let q = "120 main st testville";
        let hits = d.words(q);
        let h = first(&hits, q);
        assert_eq!((h.name.as_str(), h.number), ("120 Main Street", Some(Number::Exact)));
    }

    /// The same with the state's code on the end.
    /// The state is read as one too, not as part of the town.
    #[test]
    fn no_commas_with_state() {
        let d = town();
        let q = "140 main street testville mi";
        let hits = d.words(q);
        assert_eq!(first(&hits, q).name, "140 Main Street");
    }

    /// A place typed all in capitals.
    /// Case doesn't matter.
    #[test]
    fn capitals() {
        let d = town();
        let hits = d.words("CORNER MART");
        assert_eq!(first(&hits, "CORNER MART").name, "Corner Mart");
    }
}

mod misspellings {
    use super::*;

    /// A long word with a letter wrong or two swapped, beside a right one.
    /// Still found: "Grand Rvier Ave", "Main Steret", "Cornr Mart".
    #[test]
    fn within_tolerance() {
        let d = town();
        assert_eq!(first(&d.words("Grand Rvier Ave"), "Grand Rvier").name, "Grand River Avenue");
        assert_eq!(first(&d.words("Main Steret"), "Main Steret").name, "Main Street");
        assert_eq!(first(&d.words("Cornr Mart"), "Cornr Mart").name, "Corner Mart");
    }

    /// A query of one word, misspelt.
    /// Found: "Speedwy" is Speedway.
    #[test]
    fn lone_word() {
        let d = town();
        assert_eq!(first(&d.words("Speedwy"), "Speedwy").name, "Speedway");
    }

    /// Misspellings beyond what a word's length allows.
    /// Not matched: four letters allow none, five to eight one.
    #[test]
    fn beyond_tolerance() {
        let d = town();
        assert!(!names(&d.words("Mian Street")).contains(&"Main Street"), "four letters, a swap");
        assert!(!names(&d.words("Spxxdway")).contains(&"Speedway"), "eight letters, two wrong");
    }

    /// A town's name misspelt.
    /// The address in it is found all the same.
    #[test]
    fn town_misspelt() {
        let d = town();
        let q = "120 Main Street, Testvile";
        assert_eq!(first(&d.words(q), q).name, "120 Main Street");
    }

    /// A misspelt match ranks below the right spelling.
    /// "Cornr Mart" finds Corner Mart with a lower score than "Corner Mart".
    #[test]
    fn costs_score() {
        let d = town();
        let right = d.words("Corner Mart");
        let wrong = d.words("Cornr Mart");
        assert_eq!(first(&wrong, "Cornr Mart").name, "Corner Mart");
        assert!(wrong[0].score < right[0].score);
    }
}

mod house_numbers {
    use super::*;

    /// A number with a letter after it.
    /// "12B" is exact; "12" alone is close, the same building.
    #[test]
    fn with_letter() {
        let d = town();
        let h = d.words("12B Grand River Ave");
        assert_eq!(h[0].number, Some(Number::Exact));
        assert!(h[0].name.eq_ignore_ascii_case("12B Grand River Avenue"), "{}", h[0].name);
        let h = d.words("12 Grand River Ave");
        assert_eq!(h[0].number, Some(Number::Close));
        assert!(apart(h[0].point, e7(by(tmap(), 'i', 'j', 0.2, 0.0, 15.0))) < 1.0);
    }

    /// A number with a letter, typed in lowercase.
    /// Named as it's tagged: "12B", not as typed.
    #[test]
    fn written_as_tagged() {
        let d = town();
        let h = d.words("12b grand river ave");
        assert_eq!(h[0].name, "12B Grand River Avenue");
    }

    /// A hyphenated number, as in Queens.
    /// Found exactly.
    #[test]
    fn hyphenated() {
        let d = town();
        let h = d.words("71-21 Saint Clair St");
        assert_eq!((h[0].name.as_str(), h[0].number), ("71-21 Saint Clair Street", Some(Number::Exact)));
    }

    /// A Wisconsin grid number.
    /// Found exactly, its letters and all.
    #[test]
    fn grid() {
        let d = town();
        let h = d.words("N123W4567 7 Mile Rd");
        assert_eq!((h[0].what, h[0].number), (What::Address, Some(Number::Exact)), "{:?}", names(&h));
        assert!(apart(h[0].point, e7(by(tmap(), 'b', 'f', 0.5, 15.0, 0.0))) < 1.0);
    }

    /// A number with a half.
    /// "123 1/2" is one number, found exactly.
    #[test]
    fn fraction() {
        let d = town();
        let h = d.words("123 1/2 O'Brien Dr");
        assert_eq!((h[0].name.as_str(), h[0].number), ("123 1/2 O'Brien Drive", Some(Number::Exact)));
    }
}

mod units {
    use super::*;

    /// An apartment after the street.
    /// The building's address is found; the unit doesn't get in the way.
    #[test]
    fn apartment() {
        let d = town();
        let h = d.words("500 Grand River Ave Apt 4, Testville");
        assert_eq!((h[0].name.as_str(), h[0].number), ("500 Grand River Avenue", Some(Number::Exact)));
    }

    /// A unit given with "#".
    /// The same.
    #[test]
    fn hash() {
        let d = town();
        let h = d.words("500 Grand River Ave #4");
        assert_eq!((h[0].name.as_str(), h[0].number), ("500 Grand River Avenue", Some(Number::Exact)));
    }

    /// A suite with a letter.
    /// The same.
    #[test]
    fn suite() {
        let d = town();
        let h = d.words("500 Grand River Avenue Suite B");
        assert_eq!((h[0].name.as_str(), h[0].number), ("500 Grand River Avenue", Some(Number::Exact)));
    }
}

mod postcodes {
    use super::*;

    /// A ZIP code alone.
    /// The postcode itself, in its state.
    #[test]
    fn zip_alone() {
        let d = town();
        let h = d.words("48800");
        assert_eq!((h[0].what, h[0].name.as_str(), h[0].detail.as_str()), (What::Postcode, "48800", "MI"));
    }

    /// A ZIP+4 after an address.
    /// The extra four digits are part of the code, not the street.
    #[test]
    fn zip_plus_four() {
        let d = town();
        let h = d.words("120 Main St 48800-1234");
        assert_eq!((h[0].name.as_str(), h[0].number), ("120 Main Street", Some(Number::Exact)));
    }

    /// A Canadian postcode without its space, in either case.
    /// The postcode, in Ontario.
    #[test]
    fn canadian() {
        let d = &*OTTAWA;
        for q in ["k1m1m4", "K1M1M4"] {
            let h = d.words(q);
            assert_eq!((h[0].what, h[0].name.as_str(), h[0].detail.as_str()), (What::Postcode, "K1M1M4", "ON"), "{q}");
        }
    }

    /// A Canadian postcode with its space, alone.
    /// The postcode, not a house "K1M" on a street "1M4".
    #[test]
    fn canadian_with_space() {
        let d = &*OTTAWA;
        let h = d.words("K1M 1M4");
        assert_eq!((h[0].what, h[0].name.as_str()), (What::Postcode, "K1M1M4"));
    }

    /// An address with its Canadian postcode.
    /// Found exactly.
    #[test]
    fn canadian_address() {
        let d = &*OTTAWA;
        let h = d.words("24 Sussex Drive K1M 1M4");
        assert_eq!((h[0].name.as_str(), h[0].number), ("24 Sussex Drive", Some(Number::Exact)));
    }

    /// An address with a postcode it doesn't have.
    /// Still found, ranked below the same with its own.
    #[test]
    fn wrong_zip() {
        let d = town();
        let right = d.words("120 Main St 48800");
        let wrong = d.words("120 Main St 48820");
        assert_eq!(first(&wrong, "48820").name, "120 Main Street");
        assert!(wrong[0].score < right[0].score);
    }
}

mod states {
    use super::*;

    /// A state's code or name at the end.
    /// Either finds the address.
    #[test]
    fn code_or_name() {
        let d = town();
        for q in ["120 Main St, Testville, MI", "120 Main St, Testville, Michigan"] {
            assert_eq!(first(&d.words(q), q).name, "120 Main Street", "{q}");
        }
    }

    /// The wrong state.
    /// The town isn't in it, so the address isn't found there.
    #[test]
    fn wrong_state() {
        let d = town();
        let h = d.words("120 Main St, Testville, OH");
        assert!(!names(&h).contains(&"120 Main Street"), "{:?}", names(&h));
    }

    /// A province at the end of a Canadian address.
    /// Found.
    #[test]
    fn province() {
        let d = &*OTTAWA;
        for q in ["24 Sussex Dr, Ottawa, ON", "24 Sussex Dr, Ottawa, Ontario"] {
            assert_eq!(first(&d.words(q), q).name, "24 Sussex Drive", "{q}");
        }
    }
}

mod number_as_name {
    use super::*;

    /// A street whose name starts with a number ("7 Mile Rd").
    /// No house 7 on it, so the number is read as part of the name: the
    /// street.
    #[test]
    fn seven_mile() {
        let d = town();
        let h = d.words("7 Mile Rd");
        assert_eq!((h[0].what, h[0].name.as_str(), h[0].number), (What::Street, "7 Mile Road", None));
    }

    /// The same with its town.
    /// The street.
    #[test]
    fn seven_mile_in_town() {
        let d = town();
        let h = d.words("7 Mile Road, Testville");
        assert_eq!((h[0].what, h[0].name.as_str()), (What::Street, "7 Mile Road"));
    }

    /// "1st Ave", a number that's an ordinal.
    /// The street, not a house 1.
    #[test]
    fn ordinal() {
        let d = town();
        let h = d.words("1st Ave");
        assert_eq!((h[0].what, h[0].name.as_str()), (What::Street, "North First Avenue"));
    }
}

mod interpolation {
    use super::*;

    /// A number on an interpolation line between two numbered ends.
    /// Placed along the line in proportion: 150 half way from 100 to 200.
    #[test]
    fn halfway() {
        let d = town();
        let h = d.words("150 N 1st Ave");
        assert_eq!((h[0].name.as_str(), h[0].number), ("150 North First Avenue", Some(Number::Interpolated)));
        let (a, b) = (tmap().e7('X'), tmap().e7('Y'));
        assert!((apart(h[0].point, a) - apart(h[0].point, b)).abs() < 5.0, "half way");
        assert_eq!(d.road_of(&h[0]), "North First Avenue");
    }

    /// A number placed at a corner, nearer the cross street than its own.
    /// Still on its own street.
    #[test]
    fn own_street_at_corner() {
        let d = town();
        let h = d.words("310 O'Brien Dr");
        assert_eq!(h[0].number, Some(Number::Interpolated));
        assert_eq!(d.road_of(&h[0]), "O'Brien Drive");
    }

    /// Near an end.
    /// 110 is a tenth of the way from 100.
    #[test]
    fn near_end() {
        let d = town();
        let h = d.words("110 N 1st Ave");
        assert_eq!(h[0].number, Some(Number::Interpolated));
        let (a, b) = (tmap().e7('X'), tmap().e7('Y'));
        let t = apart(h[0].point, a) / apart(a, b);
        assert!((t - 0.1).abs() < 0.02, "{t}");
    }

    /// An odd number on an even line.
    /// Not on the line.
    #[test]
    fn wrong_parity() {
        let d = town();
        let h = d.words("151 N 1st Ave");
        assert_ne!(h[0].number, Some(Number::Interpolated));
    }

    /// The ends themselves.
    /// Exact, at their own nodes.
    #[test]
    fn ends() {
        let d = town();
        let h = d.words("200 N 1st Ave");
        assert_eq!(h[0].number, Some(Number::Exact));
        assert!(apart(h[0].point, tmap().e7('Y')) < 1.0);
    }
}

mod localities {
    use super::*;

    /// A town's name alone.
    /// The town: one, its boundary and place node merged, at the node.
    #[test]
    fn town_by_name() {
        let d = town();
        let h = d.words("Testville");
        let towns: Vec<&Hit> = h.iter().filter(|h| h.what == What::Locality && h.name == "Testville").collect();
        assert_eq!(towns.len(), 1, "{:?}", names(&h));
        assert_eq!(towns[0].detail, "town, MI");
        assert!(apart(towns[0].point, e7(tmap().between('f', 'g', 0.5))) < 1.0, "at the place node");
    }

    /// A township by its short name.
    /// "Bath" finds Bath Charter Township.
    #[test]
    fn township_short_name() {
        let d = town();
        let h = d.words("Bath");
        assert_eq!((h[0].what, h[0].name.as_str()), (What::Locality, "Bath Charter Township"));
        assert_eq!(h[0].detail, "township, MI");
    }

    /// "Lansing", with East Lansing near it.
    /// Lansing only: a name matches whole.
    #[test]
    fn whole_names_only() {
        let d = town();
        let h = d.words("Lansing");
        let locs: Vec<&str> = h.iter().filter(|h| h.what == What::Locality).map(|h| h.name.as_str()).collect();
        assert_eq!(locs, ["Lansing"]);
        let h = d.words("East Lansing");
        assert_eq!((h[0].what, h[0].name.as_str()), (What::Locality, "East Lansing"));
    }

    /// A street named with the town it's in, and with a town it isn't.
    /// Its own town ranks it higher.
    #[test]
    fn street_in_town() {
        let d = town();
        let own = d.words("Abbot Rd, East Lansing");
        let other = d.words("Abbot Rd, Lansing");
        assert_eq!(first(&own, "Abbot Rd, East Lansing").name, "Abbot Road");
        let o = other.iter().find(|h| h.name == "Abbot Road").map_or(0.0, |h| h.score);
        assert!(own[0].score > o, "{} vs {o}", own[0].score);
    }

    /// A town only addresses name (addr:city), with no boundary or place.
    /// A postal town: found by name, and the streets' town.
    #[test]
    fn postal_town() {
        let d = town();
        let h = d.words("DeWitt");
        assert_eq!((h[0].what, h[0].name.as_str()), (What::Locality, "DeWitt"));
        assert!(h[0].detail.starts_with("postal town"), "{}", h[0].detail);
        let q = "Herbison Rd, DeWitt";
        let h = d.words(q);
        assert_eq!(first(&h, q).name, "Herbison Road");
        assert!(h[0].town.starts_with("DeWitt"), "{}", h[0].town);
    }

    /// An address in a township, by the town on its envelope.
    /// Found exactly.
    #[test]
    fn address_by_postal_town() {
        let d = town();
        let q = "13751 Webster Rd, DeWitt";
        let h = d.words(q);
        assert_eq!((h[0].name.as_str(), h[0].number), ("13751 Webster Road", Some(Number::Exact)));
    }
}

mod streets {
    use super::*;

    /// A street's name.
    /// The street, with its town and state, on its own road.
    #[test]
    fn by_name() {
        let d = town();
        let h = d.words("Grand River Avenue");
        assert_eq!((h[0].what, h[0].name.as_str()), (What::Street, "Grand River Avenue"));
        assert_eq!(h[0].detail, "Testville, MI");
        assert_eq!(d.road_of(&h[0]), "Grand River Avenue");
    }

    /// A street made of several ways in one town.
    /// Listed once.
    #[test]
    fn once() {
        let d = town();
        let h = d.words("Main Street");
        assert_eq!(h.iter().filter(|h| h.name == "Main Street").count(), 1, "{:?}", names(&h));
    }

    /// A word of a street that isn't in any.
    /// Nothing.
    #[test]
    fn nothing() {
        let d = town();
        assert!(d.words("Zanzibar Street").is_empty());
    }
}

mod places {
    use super::*;

    /// A place by its name.
    /// The place, with its kind and town.
    #[test]
    fn by_name() {
        let d = town();
        let h = d.words("Corner Mart");
        assert_eq!((h[0].what, h[0].name.as_str()), (What::Place, "Corner Mart"));
        assert_eq!(CATEGORIES[h[0].category as usize].key, "convenience");
        assert_eq!(h[0].town, "Testville, MI");
    }

    /// A place mapped only by its brand.
    /// Found by the brand, named by it.
    #[test]
    fn by_brand() {
        let d = town();
        let h = d.words("Shell");
        assert_eq!((h[0].name.as_str(), CATEGORIES[h[0].category as usize].key), ("Shell", "fuel"));
    }

    /// A place by its other name.
    /// Found, under its own name.
    #[test]
    fn by_alt_name() {
        let d = town();
        let h = d.words("Bean Counter");
        assert_eq!(first(&h, "Bean Counter").name, "Bean There");
    }

    /// A place's opening hours and address.
    /// Carried with it for its card.
    #[test]
    fn carries_hours() {
        let d = town();
        let h = d.words("Bean There");
        assert_eq!(h[0].hours, "Mo-Su 06:00-18:00");
    }
}

mod categories {
    use super::*;

    /// "gas".
    /// Every gas station, named or only branded; nothing else.
    #[test]
    fn gas() {
        let d = town();
        let h = d.words("gas");
        let mut n = names(&h);
        n.sort();
        assert_eq!(n, ["Shell", "Speedway"]);
    }

    /// "coffee", "party store", "ev charging".
    /// The cafe, the convenience store, and the charger without a name.
    #[test]
    fn what_people_call_them() {
        let d = town();
        assert_eq!(names(&d.words("coffee")), ["Bean There"]);
        assert_eq!(names(&d.words("party store")), ["Corner Mart"]);
        let h = d.words("ev charging");
        assert_eq!(h.len(), 1);
        assert_eq!(CATEGORIES[h[0].category as usize].key, "charging");
    }

    /// "food".
    /// Restaurants and fast food both.
    #[test]
    fn food() {
        let d = town();
        let h = d.words("food");
        let mut n = names(&h);
        n.sort();
        assert_eq!(n, ["Big Table", "McDonald's"]);
    }

    /// What isn't a destination: a bus platform, private parking, a track
    /// drawn as a line.
    /// Never found; a public lot is.
    #[test]
    fn not_destinations() {
        let d = town();
        assert!(!names(&d.words("Main Street Platform")).contains(&"Main Street Platform"));
        assert!(!names(&d.words("Staff Parking")).contains(&"Staff Parking"));
        assert!(!names(&d.words("Speed Loop")).contains(&"Speed Loop"));
        assert!(names(&d.words("parking")).contains(&"Town Lot"));
    }
}

mod mapped_as_areas {
    use super::*;

    /// A business tagged on its building.
    /// Found like a point, near the building's middle, on the road beside it.
    #[test]
    fn building() {
        let d = town();
        let h = d.words("Crumb Bakery");
        assert_eq!((h[0].what, h[0].name.as_str()), (What::Place, "Crumb Bakery"));
        assert!(apart(h[0].point, e7(by(tmap(), 'j', 'k', 0.3, 0.0, 30.0))) < 2.0);
        assert_eq!(d.road_of(&h[0]), "Grand River Avenue");
    }

    /// A business on a bare outline, no building.
    /// Found.
    #[test]
    fn outline() {
        let d = town();
        let h = d.words("Petal Pushers");
        assert_eq!((h[0].what, h[0].name.as_str()), (What::Place, "Petal Pushers"));
        assert_eq!(d.road_of(&h[0]), "Main Street");
    }

    /// A business as a multipolygon.
    /// Found at its outer ring, and by its kind.
    #[test]
    fn multipolygon() {
        let d = town();
        let h = d.words("Big Table");
        assert_eq!((h[0].what, h[0].name.as_str()), (What::Place, "Big Table"));
        assert!(apart(h[0].point, e7(by(tmap(), 'f', 'g', 0.5, 0.0, -40.0))) < 2.0);
        assert!(names(&d.words("restaurant")).contains(&"Big Table"));
    }
}

mod typing {
    use super::*;

    /// A street type being typed ("aven").
    /// Matches Avenue, which the index holds as "ave".
    #[test]
    fn abbreviation_being_typed() {
        let d = town();
        assert_eq!(first(&d.words("grand river aven"), "aven").name, "Grand River Avenue");
    }

    /// A name cut short while typing.
    /// Matches by its start: "speedw", "corner m".
    #[test]
    fn name_being_typed() {
        let d = town();
        assert_eq!(first(&d.words("speedw"), "speedw").name, "Speedway");
        assert_eq!(first(&d.words("corner m"), "corner m").name, "Corner Mart");
    }

    /// A one-letter start with a space typed after it.
    /// No longer a prefix: "corner m " doesn't find Corner Mart.
    #[test]
    fn finished_word() {
        let d = town();
        assert!(!names(&d.words("corner m ")).contains(&"Corner Mart"));
        assert!(names(&d.words("corner m")).contains(&"Corner Mart"));
    }
}

mod street_types {
    use super::*;

    /// A street type left out.
    /// The street, at a small cost to the match.
    #[test]
    fn left_out() {
        let d = town();
        let h = d.words("Grand River");
        assert_eq!(h[0].name, "Grand River Avenue");
        let full = d.words("Grand River Avenue");
        assert!(h[0].score < full[0].score && h[0].score > 0.9);
    }

    /// "Walker St" with Walker Streets and a Walker Road.
    /// The streets first: a different type costs more than none.
    #[test]
    fn different_type() {
        let d = town();
        let h = d.words("walker st");
        let road = position(&h, "Walker Road");
        assert!(position(&h, "East Walker Street") < road && position(&h, "West Walker Street") < road, "{:?}", names(&h));
        let h = d.words("walker rd");
        assert_eq!(h[0].name, "Walker Road");
    }

    /// "E Walker St".
    /// East Walker Street first, then Walker Road; West Walker Street
    /// last: East isn't West.
    #[test]
    fn east_isnt_west() {
        let d = town();
        let h = d.words("e walker st");
        assert_eq!(h[0].name, "East Walker Street");
        assert!(position(&h, "Walker Road") < position(&h, "West Walker Street"), "{:?}", names(&h));
    }
}

mod near_car {
    use super::*;

    /// A car heading east between two cafes, the nearer behind it.
    /// The one ahead first: the one behind pays a U-turn.
    #[test]
    fn behind_pays_uturn() {
        let d = road();
        let h = d.car("coffee", on_road(4.0), Some(90.0));
        assert_eq!(names(&h)[..2], ["Front Beans", "Back Beans"]);
        assert!(h[0].seconds.unwrap() < h[1].seconds.unwrap());
    }

    /// The same car heading west.
    /// The one behind it before is now ahead, and first.
    #[test]
    fn heading_west() {
        let d = road();
        let h = d.car("coffee", on_road(4.0), Some(270.0));
        assert_eq!(names(&h)[..2], ["Back Beans", "Front Beans"]);
    }

    /// The car with no heading known.
    /// The nearer first.
    #[test]
    fn no_heading() {
        let d = road();
        let h = d.car("coffee", on_road(4.0), None);
        assert_eq!(names(&h)[..2], ["Back Beans", "Front Beans"]);
    }

    /// Two shops on a busy road, the nearer across it.
    /// The near side's wins the close call.
    #[test]
    fn near_side_busy_road() {
        let d = road();
        let h = d.car("tea", on_road(6.0), Some(90.0));
        let busy: Vec<&Hit> = h.iter().filter(|h| d.road_of(h) == "Long Road").collect();
        assert_eq!(busy.iter().map(|h| h.name.as_str()).collect::<Vec<_>>(), ["Tea Right", "Tea Left"]);
    }

    /// The same on a quiet lane.
    /// Crossing it costs little: the nearer, across it, wins.
    #[test]
    fn quiet_road_crosses() {
        let d = road();
        let h = d.car("tea", lane_start(), Some(90.0));
        let quiet: Vec<&Hit> = h.iter().filter(|h| d.road_of(h) == "Quiet Lane").collect();
        assert_eq!(quiet.iter().map(|h| h.name.as_str()).collect::<Vec<_>>(), ["Tea Left", "Tea Right"]);
    }

    /// A car on a one-way street, a café behind it on the same stretch.
    /// The café is timed by going round the block: longer than the block,
    /// not zero and not missing.
    #[test]
    fn behind_on_a_one_way_street() {
        let mut m = Map::grid(
            100.0,
            "
            a-----b
            |     |
            d-----c
            ",
        );
        m.way("ab", &[("highway", "residential"), ("name", "First Street"), ("oneway", "yes")]);
        m.way("bcda", &[("highway", "residential"), ("name", "Loop Road"), ("oneway", "yes")]);
        let cafe = m.offset(m.between('a', 'b', 0.2), 0.0, 12.0);
        m.point(cafe, &[("amenity", "cafe"), ("name", "Corner Cup")]);
        let d = Data::new(&m);
        let h = d.car("coffee", m.between('a', 'b', 0.8), Some(90.0));
        let s = h.iter().find(|h| h.name == "Corner Cup").and_then(|h| h.seconds).expect("Corner Cup timed");
        // Round the 600 × 300 m block: well over a minute at town speeds.
        assert!(s > 60.0, "{s} s");
    }

    /// Drive times from the car.
    /// Each result has one, growing with distance down the road.
    #[test]
    fn drive_times() {
        let d = road();
        let h = d.car("gas", on_road(0.0), Some(90.0));
        let t = |n: &str| h.iter().find(|h| h.name == n).and_then(|h| h.seconds).unwrap_or_else(|| panic!("{n} untimed"));
        assert!(t("Early Gas") < t("Late Gas"));
        // 5 km at Long Road's speed: a few minutes, not an hour.
        assert!(t("Late Gas") > 120.0 && t("Late Gas") < 600.0, "{}", t("Late Gas"));
    }

    /// Through the viewer's search, from a car in town.
    /// The nearest gas station first.
    #[test]
    fn through_nav() {
        let mut nav: Nav = town().f.nav();
        let car = tmap().ll('a');
        let h = nav.search_now("gas", Where::Car { at: car, heading: Some(90.0) });
        assert_eq!(names(&h), ["Speedway", "Shell"]);
    }
}

mod along_route {
    use super::*;

    fn along(detour: f64) -> Vec<Hit> {
        let d = road();
        let r = long_route();
        d.find("gas", Around::Route { route: &r, progress: 0.0, horizon: 3600.0, detour })
    }

    /// Gas along an 8 km drive, with one 3 km down a side road.
    /// Those beside the road, in the order passed; the far one is too far
    /// out of the way.
    #[test]
    fn in_order_passed() {
        let h = along(300.0);
        assert_eq!(names(&h), ["Early Gas", "Late Gas"]);
        assert!(h[0].ahead.unwrap() < h[1].ahead.unwrap());
    }

    /// The detour allowed widened.
    /// The far one comes in, between the others as it's passed.
    #[test]
    fn wider_detour() {
        let h = along(1800.0);
        assert_eq!(names(&h), ["Early Gas", "Far Gas", "Late Gas"]);
    }

    /// What a stop adds.
    /// Little for one beside the road; for one down the side road, the
    /// drive there and back.
    #[test]
    fn detour_times() {
        let h = along(1800.0);
        let det = |n: &str| h.iter().find(|h| h.name == n).and_then(|h| h.detour).unwrap();
        assert!(det("Early Gas") < 60.0, "{}", det("Early Gas"));
        assert!(det("Far Gas") > 300.0, "{}", det("Far Gas"));
    }

    /// A place 5 km along a straight road with no junctions between.
    /// It's 5 km ahead.
    #[test]
    fn ahead_distance() {
        let h = along(1800.0);
        let ahead = h.iter().find(|h| h.name == "Late Gas").unwrap().ahead.unwrap();
        assert!((ahead - 5000.0).abs() < 100.0, "{ahead}");
    }

    /// A short detour allowed.
    /// Only the one on the near side: crossing the busy road for the other
    /// counts against it.
    #[test]
    fn crossing_counts() {
        assert_eq!(names(&along(20.0)), ["Early Gas"]);
    }

    /// Through the viewer's search, 2 km along, past the first station.
    /// The one passed isn't along the way ahead.
    #[test]
    fn through_nav() {
        let mut nav: Nav = road().f.nav();
        assert!(nav.plan(rmap().ll('a'), Some(90.0), rmap().ll('b')));
        let (route, _) = nav.route_arc().unwrap();
        let h = nav.search_now("gas", Where::Route { route: Arc::clone(&route), progress: 2000.0 });
        assert_eq!(names(&h).first(), Some(&"Late Gas"), "{:?}", names(&h));
    }
}

mod near_point {
    use super::*;

    /// A point on the map at the road's east end, the car at its west.
    /// By distance from the point, not the car.
    #[test]
    fn by_distance() {
        let d = road();
        let h = d.find("gas", Around::Point { at: e7(on_road(6.0)), car: None });
        assert_eq!(names(&h)[0], "Late Gas");
        assert!(h.windows(2).all(|w| w[0].meters <= w[1].meters + 1e-6), "nearest first");
    }

    /// The same with the car known.
    /// Drive times from the car come with them.
    #[test]
    fn with_car_times() {
        let d = road();
        let h = d.find("gas", Around::Point { at: e7(on_road(6.0)), car: Some((e7(on_road(0.0)), Some(90.0))) });
        assert_eq!(names(&h)[0], "Late Gas");
        assert!(h.iter().filter(|h| h.name != "Far Gas").all(|h| h.seconds.is_some()));
    }

    /// The view's middle.
    /// The same order as a point there.
    #[test]
    fn view() {
        let d = road();
        let a = d.find("gas", Around::View(Some(e7(on_road(0.5)))));
        let b = d.find("gas", Around::Point { at: e7(on_road(0.5)), car: None });
        assert_eq!(names(&a), names(&b));
        assert_eq!(names(&a)[0], "Early Gas");
    }
}

mod road_access {
    use super::*;

    /// Addresses, streets and places.
    /// Every one carries the road to drive to; an address its own street.
    #[test]
    fn every_result() {
        let d = town();
        for q in ["120 Main St", "Main Street", "Speedway", "Crumb Bakery", "gas", "food", "150 N 1st Ave"] {
            for h in d.words(q).iter().filter(|h| !matches!(h.what, What::Locality | What::Postcode)) {
                assert!(h.access.is_some(), "{q}: {} has no road", h.name);
            }
        }
        assert_eq!(d.road_of(&d.words("71-21 Saint Clair St")[0]), "Saint Clair Street");
    }

    /// A place is put on a road a car can stop on, not the nearest.
    /// Speedway beside Main Street is on Main Street.
    #[test]
    fn nearest_road() {
        let d = town();
        assert_eq!(d.road_of(&d.words("Speedway")[0]), "Main Street");
        assert_eq!(d.road_of(&d.words("Shell")[0]), "Grand River Avenue");
    }

    /// Places on either side of a road.
    /// Each keeps the side it's on, as the road's geometry has it.
    #[test]
    fn sides() {
        let d = road();
        for q in ["Front Beans", "Back Beans", "Early Gas", "Late Gas"] {
            let h = &d.words(q)[0];
            let a = h.access.unwrap();
            assert_ne!(a.side, 0, "{q}");
            assert_eq!(a.side, side_of(d.g, a.edge, h.point), "{q}");
        }
        let (n, s) = (d.words("Back Beans")[0].access.unwrap(), d.words("Front Beans")[0].access.unwrap());
        assert_eq!(n.side, -s.side, "north and south are opposite sides");
    }
}

mod arrival_side {
    use super::*;

    fn arrive(name: &str, from: [f64; 2]) -> i8 {
        let d = road();
        let h = d.words(name).into_iter().find(|h| d.road_of(h) == "Long Road").unwrap();
        let mut nav = d.f.nav();
        assert!(nav.go_to(from, Some(90.0), &h));
        nav.route.unwrap().route.arrive_side
    }

    /// A place on the right, driving east to it.
    /// The route arrives with it on the right.
    #[test]
    fn right() {
        assert_eq!(arrive("Front Beans", on_road(1.0)), 1);
    }

    /// A place across the road, the road going on to a dead end.
    /// Turning round there costs more than crossing: it arrives on the
    /// left.
    #[test]
    fn left() {
        assert_eq!(arrive("Back Beans", on_road(1.0)), -1);
    }

    /// The tea shop on the near side, driving east.
    /// On the right.
    #[test]
    fn near_side() {
        assert_eq!(arrive("Tea Right", on_road(1.0)), 1);
    }

    /// The same, the car already on the tea shop's stretch of road.
    /// Straight on 2 km to it, arriving with it on the right.
    #[test]
    fn ahead_on_own_road() {
        let d = road();
        let h = d.words("Tea Right").into_iter().find(|h| d.road_of(h) == "Long Road").unwrap();
        let mut nav = d.f.nav();
        assert!(nav.go_to(on_road(5.0), Some(90.0), &h));
        let r = &nav.route.as_ref().unwrap().route;
        assert!((r.meters - 2080.0).abs() < 50.0, "{} m", r.meters);
        assert_eq!(r.arrive_side, 1);
    }
}

mod folding {
    use super::*;

    /// Accents typed or not.
    /// "cafe rouge" finds Café Rouge; "patisserie" Pâtisserie Ste-Anne.
    #[test]
    fn accents() {
        let d = &*OTTAWA;
        assert_eq!(first(&d.words("cafe rouge"), "cafe rouge").name, "Café Rouge");
        assert_eq!(first(&d.words("Café Rouge"), "Café Rouge").name, "Café Rouge");
        assert_eq!(first(&d.words("patisserie ste anne"), "patisserie").name, "Pâtisserie Ste-Anne");
    }

    /// Apostrophes typed or not.
    /// "mcdonalds" and "McDonald's" both find McDonald's; "obrien dr"
    /// O'Brien Drive.
    #[test]
    fn apostrophes() {
        let d = town();
        for q in ["mcdonalds", "McDonald's", "MCDONALDS"] {
            assert_eq!(first(&d.words(q), q).name, "McDonald's", "{q}");
        }
        assert_eq!(first(&d.words("obrien dr"), "obrien dr").name, "O'Brien Drive");
    }

    /// French street types.
    /// "ch du lac" finds Chemin du Lac; "boul st laurent" Boulevard
    /// Saint-Laurent.
    #[test]
    fn french_types() {
        let d = &*OTTAWA;
        assert_eq!(first(&d.words("ch du lac"), "ch du lac").name, "Chemin du Lac");
        assert_eq!(first(&d.words("boul st laurent"), "boul").name, "Boulevard Saint-Laurent");
        assert_eq!(first(&d.words("8 chemin du lac, ottawa"), "8 chemin").name, "8 Chemin du Lac");
    }
}

mod plus_codes {
    use super::*;

    /// A point 15 m north of Main Street in Testville, and its code.
    fn spot() -> ([f64; 2], String) {
        let at = by(tmap(), 'b', 'c', 0.5, 0.0, 15.0);
        (at, pluscode::encode(at[1], at[0], 11).unwrap())
    }

    /// Its full code, nowhere in particular.
    /// The point, on Main Street, called by its code.
    #[test]
    fn full() {
        let (at, code) = spot();
        let h = town().words(&code);
        let h = first(&h, &code);
        assert_eq!((h.what, h.name.as_str(), h.detail.as_str()), (What::Code, code.as_str(), "Main Street"));
        assert!(apart(h.point, e7(at)) < 5.0, "{} m off", apart(h.point, e7(at)));
    }

    /// Its short code with the town after it, in lower case, and alone
    /// with the car in town.
    /// The same point each time.
    #[test]
    fn short() {
        let (at, code) = spot();
        let short = code[4..].to_lowercase();
        for h in [town().words(&format!("{short} Testville")), town().words(&format!("{short}, Testville, MI")), town().car(&short, tmap().ll('a'), None)] {
            let h = first(&h, &short);
            assert_eq!((h.what, h.name.as_str()), (What::Code, code.as_str()));
            assert!(apart(h.point, e7(at)) < 5.0);
        }
    }

    /// A code far off Long Road, searched along it.
    /// Still the point: a code is where it names, not a stop on the way.
    #[test]
    fn along_a_route() {
        let d = road();
        let far = lane_start();
        let code = pluscode::encode(far[1], far[0], 10).unwrap();
        let r = long_route();
        let h = d.find(&code, Around::Route { route: &r, progress: 0.0, horizon: 3600.0, detour: 60.0 });
        assert_eq!(first(&h, &code).what, What::Code);
    }
}


/// The names voice input leans toward: nearest first, places' and
/// streets', each once.
mod spoken_names {
    use super::*;

    #[test]
    fn nearest_first() {
        let at = e7(rmap().cell_at(42.0, 0.0));
        let names = road().s.names_near(&[at], 64);
        let at_ = |n: &str| names.iter().position(|m| m == n).unwrap_or_else(|| panic!("{n} not in {names:?}"));
        assert!(at_("Back Beans") < at_("Late Gas"), "{names:?}");
        // Once, though two shops have it.
        assert_eq!(names.iter().filter(|n| *n == "Tea Left").count(), 1);
        let few = road().s.names_near(&[at], 3);
        assert_eq!(few.len(), 3);
        assert!(few.contains(&"Back Beans".to_owned()) && few.contains(&"Front Beans".to_owned()), "{few:?}");
    }

    /// A point further along brings in what's near it too.
    #[test]
    fn along_the_way() {
        let (start, d) = (e7(rmap().cell_at(5.0, 0.0)), e7(rmap().ll('d')));
        assert!(!road().s.names_near(&[start], 3).contains(&"Far Gas".to_owned()));
        assert!(road().s.names_near(&[start, d], 3).contains(&"Far Gas".to_owned()));
    }
}
