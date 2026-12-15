//! Signs keep to their regions. A shield's kind carries its country's
//! rules, so nothing tagged outside Japan makes one of Japan's, nor
//! anything tagged in Japan another country's: not a way's ref, a route
//! relation's network, a ramp's destination:ref, nor an exit's.

use annaiki::nav::Nav;
use annaiki_format::conventions::SignSystem;
use annaiki_format::signs::*;
use annaiki_itest::pbf::Kind as Member;
use annaiki_itest::*;
use annaiki_route::guidance::{Kind, Step};

/// Cherokee, Iowa, whose county roads are lettered C44, E16.
const CHEROKEE: [f64; 2] = [-95.55, 42.75];
/// Shinjuku, Tokyo.
const TOKYO: [f64; 2] = [139.69, 35.70];

/// Michigan's middle, whose county roads aren't lettered so.
const MICHIGAN: [f64; 2] = [-84.40, 43.10];

/// A freeway a–f with exit 44 at d, its ramp signed for `signed`, down to
/// a road x–y with ref `county` in a relation of `network`; and apart, a
/// road p–q with ref `lettered`, in a relation mistagged as Japan's; all
/// within the outline of `place` (ISO 3166-2).
#[allow(clippy::too_many_arguments)]
fn interchange(at: [f64; 2], place: &str, freeway: &str, signed: &str, county: &str, network: &str, lettered: &str) -> Fixture {
    let mut m = Map::grid_at(
        at,
        500.0,
        "
        a b c d e f
               x   y
        p q
        ",
    );
    m.way("abcdef", &[("highway", "motorway"), ("ref", freeway), ("oneway", "yes")]);
    m.tag('d', &[("highway", "motorway_junction"), ("ref", "44")]);
    m.way("dx", &[("highway", "motorway_link"), ("oneway", "yes"), ("destination:ref", signed), ("destination", "Cherokee")]);
    let c = m.way("xy", &[("highway", "secondary"), ("ref", county), ("name", "C Ave")]);
    m.relation(&[(Member::Way, c, "")], &[("type", "route"), ("route", "road"), ("network", network), ("ref", county)]);
    let e = m.way("pq", &[("highway", "secondary"), ("ref", lettered), ("name", "D Ave")]);
    m.relation(&[(Member::Way, e, "")], &[("type", "route"), ("route", "road"), ("network", "JP:national"), ("ref", "59")]);
    let ring = m.area(m.offset(m.origin, 2750.0, -500.0), 8000.0, 4000.0, &[]);
    m.relation(&[(Member::Way, ring, "outer")], &[("type", "boundary"), ("boundary", "administrative"), ("admin_level", "4"), ("ISO3166-2", place)]);
    Fixture::build(&m)
}

fn exit_step(n: &Nav) -> Step {
    n.route.as_ref().unwrap().steps.iter().find(|s| matches!(s.kind, Kind::Exit(_))).cloned().expect("an exit step")
}

fn kinds(routes: &[Route]) -> Vec<(u8, String)> {
    routes.iter().map(|r| (r.kind, r.number.clone())).collect()
}

/// Every route the routing file gives a way, its ramps' signed routes,
/// and its exits' routes, each with the country they're in.
fn all_routes(f: &Fixture) -> Vec<Route> {
    let g = f.routing();
    let mut out: Vec<Route> = g.ways.iter().flat_map(|w| decode_routes(g.str(w.routes))).collect();
    out.extend(g.exits.iter().flat_map(|e| decode_routes(annaiki_format::exits::string(g.exit_strings, e.routes))));
    out
}

/// Iowa's lettered county roads, a ramp signed for one, and a relation
/// mistagged with Japan's network.
/// No route anywhere is Japan's: the lettered roads are Iowa's county
/// roads, the ramp is signed for US 59 and C44, and the list is the
/// MUTCD's.
#[test]
fn iowa_county_roads_are_not_japanese_expressways() {
    let f = interchange(CHEROKEE, "US-IA", "US 20", "C44;US 59", "C44", "US:IA:Cherokee", "E16");
    let routes = all_routes(&f);
    assert!(!routes.is_empty());
    for r in &routes {
        assert!(signed_in(r.kind, "US"), "{} {} in Iowa", r.kind as char, r.number);
    }
    let g = f.routing();
    let d_ave = g.ways.iter().find(|w| g.str(w.name) == "D Ave").expect("D Ave");
    assert_eq!(kinds(&decode_routes(g.str(d_ave.routes))), [(SHIELD_COUNTY, "E16".to_owned())]);
    let m = &f.map;
    let mut n = f.nav();
    assert!(n.plan(m.between('a', 'b', 0.5), Some(90.0), m.ll('y')), "no route");
    assert_eq!(kinds(&exit_step(&n).routes), [(SHIELD_US, "59".to_owned()), (SHIELD_COUNTY, "C44".to_owned())]);
    assert_eq!(n.conventions_here().signs, SignSystem::Mutcd);
    for row in n.exits_ahead(10) {
        assert_eq!(row.conventions.signs, SignSystem::Mutcd);
        assert!(row.routes.iter().all(|r| signed_in(r.kind, "US")), "{:?}", row.routes);
    }
}

/// The same refs in Michigan.
/// A bare letter and number is no route there; the ramp is signed for US 59.
#[test]
fn iowas_county_roads_stay_in_iowa() {
    let f = interchange(MICHIGAN, "US-MI", "I 96", "C44;US 59", "C44", "US:MI:CR", "E16");
    let g = f.routing();
    let d_ave = g.ways.iter().find(|w| g.str(w.name) == "D Ave").expect("D Ave");
    assert!(decode_routes(g.str(d_ave.routes)).is_empty());
    let m = &f.map;
    let mut n = f.nav();
    assert!(n.plan(m.between('a', 'b', 0.5), Some(90.0), m.ll('y')), "no route");
    assert_eq!(kinds(&exit_step(&n).routes), [(SHIELD_US, "59".to_owned())]);
}

/// The same in Japan: a ramp signed for E16, a road with C44 its ref.
/// The ramp's E16 is an expressway number; nothing is another country's.
#[test]
fn japans_expressway_numbers_stay_japanese() {
    let f = interchange(TOKYO, "JP-13", "E20", "E16;US 59", "C44", "US:IA:Cherokee", "E16");
    for r in all_routes(&f) {
        assert!(signed_in(r.kind, "JP"), "{} {} in Tokyo", r.kind as char, r.number);
    }
    let m = &f.map;
    let mut n = f.nav();
    assert!(n.plan(m.between('a', 'b', 0.5), Some(90.0), m.ll('y')), "no route");
    assert_eq!(kinds(&exit_step(&n).routes), [(SHIELD_JP_EXPRESSWAY, "E16".to_owned())]);
}

/// A trunkline in its Michigan network's relation down to a ramp signed for
/// "M 21" by its ref, within `place`'s outline.
fn trunkline(place: &str) -> Fixture {
    let mut m = Map::grid_at(
        MICHIGAN,
        500.0,
        "
        a b c d e f
               x   y
        ",
    );
    m.way("abcdef", &[("highway", "motorway"), ("ref", "US 127"), ("oneway", "yes")]);
    m.tag('d', &[("highway", "motorway_junction"), ("ref", "96")]);
    m.way("dx", &[("highway", "motorway_link"), ("oneway", "yes"), ("destination:ref", "M 21"), ("destination", "St Johns")]);
    let r = m.way("xy", &[("highway", "primary"), ("name", "State Street")]);
    m.relation(&[(Member::Way, r, "")], &[("type", "route"), ("route", "road"), ("network", "US:MI"), ("ref", "21")]);
    let ring = m.area(m.offset(m.origin, 2750.0, -500.0), 8000.0, 4000.0, &[]);
    m.relation(&[(Member::Way, ring, "outer")], &[("type", "boundary"), ("boundary", "administrative"), ("admin_level", "4"), ("ISO3166-2", place)]);
    Fixture::build(&m)
}

/// A Michigan trunkline in Michigan.
/// Its road and its exit are on Michigan's diamond, said "M-21".
#[test]
fn michigans_trunklines_are_on_its_diamond() {
    let f = trunkline("US-MI");
    let g = f.routing();
    let state = g.ways.iter().find(|w| g.str(w.name) == "State Street").expect("State Street");
    assert_eq!(kinds(&decode_routes(g.str(state.routes))), [(SHIELD_MI_TRUNKLINE, "21".to_owned())]);
    let m = &f.map;
    let mut n = f.nav();
    assert!(n.plan(m.between('a', 'b', 0.5), Some(90.0), m.ll('y')), "no route");
    let exit = exit_step(&n);
    assert_eq!(kinds(&exit.routes), [(SHIELD_MI_TRUNKLINE, "21".to_owned())]);
    assert_eq!(annaiki_route::guidance::route_name(&exit.routes[0]), "M-21");
}

/// The same within Ohio's outline: its network mistagged, its ref a
/// lookalike.
/// Neither is on Michigan's diamond.
#[test]
fn michigans_diamond_stays_in_michigan() {
    let f = trunkline("US-OH");
    for r in all_routes(&f) {
        assert_ne!(r.kind, SHIELD_MI_TRUNKLINE, "{} in Ohio", r.number);
    }
    let m = &f.map;
    let mut n = f.nav();
    assert!(n.plan(m.between('a', 'b', 0.5), Some(90.0), m.ll('y')), "no route");
    assert_eq!(kinds(&exit_step(&n).routes), [(SHIELD_STATE, "21".to_owned())]);
}

/// Fukuoka, in northern Kyushu, level with Korea's south coast: its
/// expressway by its number, a trunk in a national route's relation, with
/// no boundary about them.
/// Both are Japan's, as Japan's own roads.
#[test]
fn northern_kyushu_is_japan() {
    let mut m = Map::grid_at([130.40, 33.59], 500.0, "a b c d");
    m.way("ab", &[("highway", "motorway"), ("ref", "E3"), ("name", "九州自動車道"), ("oneway", "yes")]);
    let t = m.way("cd", &[("highway", "trunk"), ("name", "国道3号")]);
    m.relation(&[(Member::Way, t, "")], &[("type", "route"), ("route", "road"), ("network", "JP:national"), ("ref", "3")]);
    let f = Fixture::build(&m);
    let g = f.routing();
    let routes = |name: &str| {
        let w = g.ways.iter().find(|w| g.str(w.name) == name).expect(name);
        kinds(&decode_routes(g.str(w.routes)))
    };
    assert_eq!(routes("九州自動車道"), [(SHIELD_JP_EXPRESSWAY, "E3".to_owned())]);
    assert_eq!(routes("国道3号"), [(SHIELD_JP_NATIONAL, "3".to_owned())]);
}

/// A business route by its relation (`US:US:Business`) and by a way's ref
/// ("US 127 BUS"), with a street up to it, inside `place`'s outline.
fn business(at: [f64; 2], place: &str) -> Fixture {
    let mut m = Map::grid_at(
        at,
        500.0,
        "
        a b c d
          e
        ",
    );
    let clinton = m.way("ab", &[("highway", "primary"), ("name", "Clinton Avenue")]);
    m.relation(&[(Member::Way, clinton, "")], &[("type", "route"), ("route", "road"), ("network", "US:US:Business"), ("ref", "127")]);
    m.way("bcd", &[("highway", "primary"), ("ref", "US 127 BUS")]);
    m.way("eb", &[("highway", "residential"), ("name", "Walker Street")]);
    let ring = m.area(m.offset(m.origin, 750.0, -250.0), 4000.0, 3000.0, &[]);
    m.relation(&[(Member::Way, ring, "outer")], &[("type", "boundary"), ("boundary", "administrative"), ("admin_level", "4"), ("ISO3166-2", place)]);
    Fixture::build(&m)
}

/// In Michigan, by relation and by ref, and a turn onto it.
/// Both are Business US 127, on its own marker, and said so.
#[test]
fn business_routes_by_their_plaque() {
    let f = business(MICHIGAN, "US-MI");
    let g = f.routing();
    let ways: Vec<Vec<(u8, String)>> = g.ways.iter().map(|w| kinds(&decode_routes(g.str(w.routes)))).filter(|r| !r.is_empty()).collect();
    assert_eq!(ways.len(), 2, "{ways:?}");
    assert!(ways.iter().all(|r| r == &[(SHIELD_US_BUSINESS, "127".to_owned())]), "{ways:?}");
    let m = &f.map;
    let mut n = f.nav();
    assert!(n.plan(m.between('e', 'b', 0.2), Some(0.0), m.between('c', 'd', 0.5)), "no route");
    let turn = n.route.as_ref().unwrap().steps.iter().find(|s| matches!(s.kind, Kind::Turn(_))).cloned().expect("a turn");
    assert_eq!(annaiki_route::guidance::route_name_in(&turn.routes[0], "US-MI"), "Business US 127");
}

/// The same in Tokyo.
/// No business route, nor any route: its network and ref are the US's.
#[test]
fn business_routes_stay_american() {
    let f = business(TOKYO, "JP-13");
    let g = f.routing();
    assert!(g.ways.iter().all(|w| decode_routes(g.str(w.routes)).is_empty()));
}

/// Near Guelph: Highway 401 in its King's Highway relation, exit 295 down
/// to a road in Wellington's county road relation, its ramp signed for "RR
/// 7"; and apart, a tertiary road. All within `place`'s outline.
fn ontario(place: &str) -> Fixture {
    let mut m = Map::grid_at(
        [-80.25, 43.55],
        500.0,
        "
        a b c d e f
               x   y
        p q
        ",
    );
    let f = m.way("abcdef", &[("highway", "motorway"), ("ref", "401"), ("oneway", "yes")]);
    m.relation(&[(Member::Way, f, "")], &[("type", "route"), ("route", "road"), ("network", "CA:ON:primary"), ("ref", "401")]);
    m.tag('d', &[("highway", "motorway_junction"), ("ref", "295")]);
    m.way("dx", &[("highway", "motorway_link"), ("oneway", "yes"), ("destination:ref", "RR 7"), ("destination", "Guelph")]);
    let c = m.way("xy", &[("highway", "secondary"), ("ref", "7"), ("name", "Wellington Road 7")]);
    m.relation(&[(Member::Way, c, "")], &[("type", "route"), ("route", "road"), ("network", "CA:ON:Wellington"), ("ref", "7")]);
    let t = m.way("pq", &[("highway", "secondary"), ("ref", "802"), ("name", "Highway 802")]);
    m.relation(&[(Member::Way, t, "")], &[("type", "route"), ("route", "road"), ("network", "CA:ON:tertiary"), ("ref", "802")]);
    let ring = m.area(m.offset(m.origin, 2750.0, -500.0), 8000.0, 4000.0, &[]);
    m.relation(&[(Member::Way, ring, "outer")], &[("type", "boundary"), ("boundary", "administrative"), ("admin_level", "4"), ("ISO3166-2", place)]);
    Fixture::build(&m)
}

/// Regina, on the Trans-Canada.
const REGINA: [f64; 2] = [-104.62, 50.45];

/// A road in Saskatchewan's highway network and the Trans-Canada's, and one
/// in its 900 series, within `place`'s outline.
fn saskatchewan(place: &str) -> Fixture {
    let mut m = Map::grid_at(REGINA, 500.0, "a b c\nd e f");
    let tch = m.way("abc", &[("highway", "trunk"), ("name", "Victoria Avenue")]);
    m.relation(&[(Member::Way, tch, "")], &[("type", "route"), ("route", "road"), ("network", "CA:transcanada"), ("ref", "1")]);
    m.relation(&[(Member::Way, tch, "")], &[("type", "route"), ("route", "road"), ("network", "CA:SK:primary"), ("ref", "1")]);
    let north = m.way("def", &[("highway", "secondary"), ("name", "Northern Road")]);
    m.relation(&[(Member::Way, north, "")], &[("type", "route"), ("route", "road"), ("network", "CA:SK:tertiary"), ("ref", "956")]);
    let ring = m.area(m.offset(m.origin, 500.0, -250.0), 4000.0, 3000.0, &[]);
    m.relation(&[(Member::Way, ring, "outer")], &[("type", "boundary"), ("boundary", "administrative"), ("admin_level", "4"), ("ISO3166-2", place)]);
    Fixture::build(&m)
}

/// Jefferson City, Missouri, among its lettered supplemental routes.
const MISSOURI: [f64; 2] = [-92.17, 38.58];

/// Roads by their refs, "MO D" and "MO 179", and one in a supplemental
/// route's relation, within `place`'s outline.
fn lettered(place: &str) -> Fixture {
    let mut m = Map::grid_at(MISSOURI, 500.0, "a b c d e f");
    m.way("ab", &[("highway", "secondary"), ("ref", "MO D"), ("name", "D Road")]);
    m.way("bc", &[("highway", "primary"), ("ref", "MO 179"), ("name", "Ellis Boulevard")]);
    let ff = m.way("de", &[("highway", "secondary"), ("name", "FF Road")]);
    m.relation(&[(Member::Way, ff, "")], &[("type", "route"), ("route", "road"), ("network", "US:MO:Supplemental"), ("ref", "FF")]);
    let ring = m.area(m.offset(m.origin, 1250.0, 0.0), 6000.0, 3000.0, &[]);
    m.relation(&[(Member::Way, ring, "outer")], &[("type", "boundary"), ("boundary", "administrative"), ("admin_level", "4"), ("ISO3166-2", place)]);
    Fixture::build(&m)
}

/// Ontario's roads in Ontario.
/// The 401 on its crown, said "Highway 401"; the county road and the exit
/// to it on the municipal marker, with Wellington's name and status, said
/// "County Road 7"; the tertiary road on its rectangle.
#[test]
fn ontarios_roads_on_their_markers() {
    let f = ontario("CA-ON");
    let g = f.routing();
    let routes = |name: &str| decode_routes(g.str(g.ways.iter().find(|w| g.str(w.name) == name).expect(name).routes));
    let county = routes("Wellington Road 7");
    assert_eq!(kinds(&county), [(SHIELD_ON_MUNICIPAL, "7".to_owned())]);
    assert_eq!(county[0].county, "WELLINGTON\tCOUNTY");
    assert_eq!(annaiki_route::guidance::route_name(&county[0]), "County Road 7");
    assert_eq!(kinds(&routes("Highway 802")), [(SHIELD_ON_TERTIARY, "802".to_owned())]);
    let m = &f.map;
    let mut n = f.nav();
    assert!(n.plan(m.between('a', 'b', 0.5), Some(90.0), m.ll('y')), "no route");
    assert_eq!(annaiki_route::guidance::route_name(&n.route.as_ref().unwrap().steps[0].routes[0]), "Highway 401");
    assert_eq!(kinds(&exit_step(&n).routes), [(SHIELD_ON_MUNICIPAL, "7".to_owned())]);
}

/// The same within New York's outline, across the St. Lawrence: its
/// networks mistagged, its ramp's ref a lookalike.
/// None of Ontario's markers.
#[test]
fn ontarios_markers_stay_in_canada() {
    let f = ontario("US-NY");
    let ontarian = [SHIELD_ON_KINGS, SHIELD_ON_QEW, SHIELD_ON_TOLL, SHIELD_ON_ETR, SHIELD_ON_SECONDARY, SHIELD_ON_TERTIARY, SHIELD_ON_MUNICIPAL];
    for r in all_routes(&f) {
        assert!(!ontarian.contains(&r.kind), "{} {} in New York", r.kind as char, r.number);
    }
}

fn way_routes(f: &Fixture, name: &str) -> Vec<Route> {
    let g = f.routing();
    let w = g.ways.iter().find(|w| g.str(w.name) == name).unwrap_or_else(|| panic!("{name}"));
    decode_routes(g.str(w.routes))
}

/// Saskatchewan's roads in Saskatchewan.
/// The Trans-Canada on its leaf, the highway on Saskatchewan's provincial
/// marker, the 900 series on its own.
#[test]
fn saskatchewans_routes_on_its_markers() {
    let f = saskatchewan("CA-SK");
    let tch = way_routes(&f, "Victoria Avenue");
    assert_eq!(kinds(&tch), [(SHIELD_TRANS_CANADA, "1".to_owned()), (SHIELD_SK_PRIMARY, "1".to_owned())]);
    assert_eq!(kinds(&way_routes(&f, "Northern Road")), [(SHIELD_SK_SECONDARY, "956".to_owned())]);
}

/// The same networks within North Dakota's outline, mistagged.
/// No Canadian marker there.
#[test]
fn canadian_markers_stay_in_canada() {
    let f = saskatchewan("US-ND");
    for r in all_routes(&f) {
        assert!(!canadian(r.kind), "{} {} in North Dakota", r.kind as char, r.number);
    }
}

/// Monterrey, Nuevo León.
const MONTERREY: [f64; 2] = [-100.31, 25.69];
/// Laredo, Texas, just across the border.
const LAREDO: [f64; 2] = [-99.48, 27.55];

/// A toll freeway a–f by its ref ("MEX 40D"), exit 12 at d, its ramp signed
/// for "MEX 85;NL 1" down to a road x–y in Nuevo León's relation, NL 1;
/// all within the outline of `place`.
fn mexican(at: [f64; 2], place: &str) -> Fixture {
    let mut m = Map::grid_at(
        at,
        500.0,
        "
        a b c d e f
               x   y
        ",
    );
    m.way("abcdef", &[("highway", "motorway"), ("ref", "MEX 40D"), ("oneway", "yes")]);
    m.tag('d', &[("highway", "motorway_junction"), ("ref", "12")]);
    m.way("dx", &[("highway", "motorway_link"), ("oneway", "yes"), ("destination:ref", "MEX 85;NL 1"), ("destination", "Saltillo")]);
    let s = m.way("xy", &[("highway", "primary"), ("name", "Avenida Constitución")]);
    m.relation(&[(Member::Way, s, "")], &[("type", "route"), ("route", "road"), ("network", "MX:NL"), ("ref", "1")]);
    let ring = m.area(m.offset(m.origin, 1250.0, -250.0), 5000.0, 3000.0, &[]);
    m.relation(&[(Member::Way, ring, "outer")], &[("type", "boundary"), ("boundary", "administrative"), ("admin_level", "4"), ("ISO3166-2", place)]);
    Fixture::build(&m)
}

/// In Nuevo León.
/// The freeway on the toll road's shield, the state road on Nuevo León's
/// with its abbreviation, the exit signed for both; Mexico's signs, which
/// give no compass direction.
#[test]
fn mexico_on_its_own_shields() {
    let f = mexican(MONTERREY, "MX-NLE");
    let g = f.routing();
    let state = g.ways.iter().find(|w| g.str(w.name) == "Avenida Constitución").expect("the state road");
    let state: Vec<_> = decode_routes(g.str(state.routes)).into_iter().map(|r| (r.kind, r.number, r.county)).collect();
    assert_eq!(state, [(SHIELD_MX_STATE, "1".to_owned(), "NL".to_owned())]);
    let freeway = g.ways.iter().find(|w| decode_routes(g.str(w.routes)).iter().any(|r| r.kind == SHIELD_MX_FEDERAL_TOLL)).expect("the toll road");
    assert_eq!(kinds(&decode_routes(g.str(freeway.routes))), [(SHIELD_MX_FEDERAL_TOLL, "40".to_owned())]);
    let m = &f.map;
    let mut n = f.nav();
    assert!(n.plan(m.between('a', 'b', 0.5), Some(90.0), m.ll('y')), "no route");
    let exit = exit_step(&n);
    assert_eq!(kinds(&exit.routes), [(SHIELD_MX_FEDERAL, "85".to_owned()), (SHIELD_MX_STATE, "1".to_owned())]);
    assert!(n.step_directions(&exit).iter().all(|&d| d == 0));
    assert_eq!(n.conventions_here().signs, SignSystem::Mexico);
    assert_eq!(annaiki_route::guidance::route_name(&exit.routes[0]), "MEX 85");
}

/// The same tags in Texas.
/// Nothing is on Mexico's shields, and the signs are the MUTCD's.
#[test]
fn mexico_stays_in_mexico() {
    let f = mexican(LAREDO, "US-TX");
    for r in all_routes(&f) {
        assert!(!matches!(r.kind, SHIELD_MX_FEDERAL | SHIELD_MX_FEDERAL_TOLL | SHIELD_MX_STATE), "{} {} in Texas", r.kind as char, r.number);
    }
    let m = &f.map;
    let mut n = f.nav();
    assert!(n.plan(m.between('a', 'b', 0.5), Some(90.0), m.ll('y')), "no route");
    assert_eq!(n.conventions_here().signs, SignSystem::Mutcd);
}

fn regions_of(f: &Fixture, name: &str) -> Vec<(u8, String, String)> {
    let g = f.routing();
    let w = g.ways.iter().find(|w| g.str(w.name) == name).expect(name);
    decode_routes(g.str(w.routes)).into_iter().map(|r| (r.kind, r.number, r.county)).collect()
}

/// In Missouri.
/// Its lettered routes, by ref and by relation, are on its supplemental
/// route sign; its numbered one on its marker.
#[test]
fn missouris_lettered_routes_are_supplemental() {
    let f = lettered("US-MO");
    let supplemental = |n: &str| vec![(SHIELD_STATE, n.to_owned(), "MO:Supplemental".to_owned())];
    assert_eq!(regions_of(&f, "D Road"), supplemental("D"));
    assert_eq!(regions_of(&f, "FF Road"), supplemental("FF"));
    assert_eq!(regions_of(&f, "Ellis Boulevard"), [(SHIELD_STATE, "179".to_owned(), "MO".to_owned())]);
}

/// The same refs in Kansas.
/// A prefix and a letter is no route there; the numbered one is on
/// Kansas's marker.
#[test]
fn missouris_lettered_routes_stay_in_missouri() {
    let f = lettered("US-KS");
    assert!(regions_of(&f, "D Road").is_empty());
    assert_eq!(regions_of(&f, "Ellis Boulevard"), [(SHIELD_STATE, "179".to_owned(), "KS".to_owned())]);
}

/// Each Midwestern state's marker and system markers, against a state
/// with none of its own (Kansas) and the generic marker.
/// Each region draws its own template; Kansas the generic one.
#[test]
fn midwestern_markers_by_region() {
    static TILED: std::sync::LazyLock<Option<Fixture>> = std::sync::LazyLock::new(|| Fixture::build_with_tiles(&Map::grid_at(MISSOURI, 500.0, "a b")));
    let Some(f) = TILED.as_ref() else { return };
    let signs = annaiki::signs::Signs::load(&f.archive().unwrap());
    let layer = |number: &str, county: &str| {
        let mut out = Vec::new();
        signs.shield(&Route { kind: SHIELD_STATE, number: number.into(), county: county.into(), direction: 0 }, [0.0, 0.0], 24.0, &mut out);
        out[0].id
    };
    for number in ["7", "275"] {
        let generic = layer(number, "");
        assert_eq!(layer(number, "KS"), generic, "Kansas {number}");
        assert_eq!(layer(number, "WI:Rustic"), layer(number, "WI"), "a system without its own falls to its state's");
        let mut seen = vec![generic];
        for region in ["ND", "MN", "OH", "NE", "NE:Spur", "NE:Link", "NE:Rec", "SD", "WI", "IN", "IL", "MO", "MO:Supplemental"] {
            let id = layer(number, region);
            assert!(!seen.contains(&id), "{region} {number} shares a template");
            seen.push(id);
        }
    }
}

/// A road in a Tennessee secondary route's relation, within `place`'s
/// outline.
fn tennessee_secondary(at: [f64; 2], place: &str) -> Vec<Route> {
    let mut m = Map::grid_at(at, 500.0, "a b c");
    let w = m.way("abc", &[("highway", "secondary"), ("name", "Old Road")]);
    m.relation(&[(Member::Way, w, "")], &[("type", "route"), ("route", "road"), ("network", "US:TN:secondary"), ("ref", "45")]);
    let ring = m.area(m.offset(m.origin, 500.0, 0.0), 3000.0, 2000.0, &[]);
    m.relation(&[(Member::Way, ring, "outer")], &[("type", "boundary"), ("boundary", "administrative"), ("admin_level", "4"), ("ISO3166-2", place)]);
    let f = Fixture::build(&m);
    let g = f.routing();
    let w = g.ways.iter().find(|w| g.str(w.name) == "Old Road").expect("Old Road");
    decode_routes(g.str(w.routes))
}

/// In Tennessee, and the same relation mapped in Georgia.
/// Tennessee's secondary marker in Tennessee; in Georgia, Georgia's.
#[test]
fn a_states_network_on_its_own_roads() {
    let regions = |routes: Vec<Route>| routes.into_iter().map(|r| (r.kind, r.county)).collect::<Vec<_>>();
    assert_eq!(regions(tennessee_secondary([-86.78, 36.16], "US-TN")), [(SHIELD_STATE, "TN:secondary".to_owned())]);
    assert_eq!(regions(tennessee_secondary([-84.39, 33.75], "US-GA")), [(SHIELD_STATE, "GA".to_owned())]);
}

/// Austin, Texas.
const AUSTIN: [f64; 2] = [-97.74, 30.27];
/// Oklahoma City.
const OKLAHOMA_CITY: [f64; 2] = [-97.52, 35.47];

/// Roads by Texas's prefixes, FM 1960, Loop 12 and PR 100, within the
/// outline of `place`.
fn texan_refs(at: [f64; 2], place: &str, map: impl FnOnce(&Map) -> Option<Fixture>) -> Option<Fixture> {
    let mut m = Map::grid_at(at, 400.0, "a b c\nd e f\ng h i");
    m.way("abc", &[("highway", "secondary"), ("ref", "FM 1960"), ("name", "Cypress Creek Parkway")]);
    m.way("def", &[("highway", "secondary"), ("ref", "Loop 12"), ("name", "Northwest Highway")]);
    m.way("ghi", &[("highway", "secondary"), ("ref", "PR 100"), ("name", "Park Road")]);
    let ring = m.area(m.offset(m.origin, 400.0, -400.0), 3000.0, 3000.0, &[]);
    m.relation(&[(Member::Way, ring, "outer")], &[("type", "boundary"), ("boundary", "administrative"), ("admin_level", "4"), ("ISO3166-2", place)]);
    map(&m)
}

fn regions(f: &Fixture) -> std::collections::BTreeSet<(u8, String, String)> {
    all_routes(f).into_iter().map(|r| (r.kind, r.number, r.county)).collect()
}

/// In Texas.
/// Each on its system's marker: farm to market road, loop, park road.
#[test]
fn texas_systems_by_ref() {
    let f = texan_refs(AUSTIN, "US-TX", |m| Some(Fixture::build(m))).unwrap();
    let route = |n: &str, region: &str| (SHIELD_STATE, n.to_owned(), region.to_owned());
    assert_eq!(regions(&f), [route("100", "TX:Park"), route("12", "TX:Loop"), route("1960", "TX:FM")].into());
}

/// The same in Oklahoma.
/// None on Texas's: FM and PR are Oklahoma's prefixes there, if any.
#[test]
fn texas_systems_stay_in_texas() {
    let f = texan_refs(OKLAHOMA_CITY, "US-OK", |m| Some(Fixture::build(m))).unwrap();
    let r = regions(&f);
    assert!(!r.is_empty() && r.iter().all(|(_, _, region)| region == "OK"), "{r:?}");
}

/// The western states' markers, each region's own: a state's, its
/// systems', and a 1, 2 or 3 digit number's.
/// Texas's loop and farm to market road markers are their own; its
/// recreation road (none drawn) on its state highway's; Oklahoma's not
/// Texas's; Utah (none drawn) on the generic marker; Montana's
/// secondary routes not on its primary routes'; Washington's 1, 2 and 3
/// digit markers apart; and Texas's as long as its numerals.
#[test]
fn western_markers_by_region() {
    let Some(f) = texan_refs(AUSTIN, "US-TX", Fixture::build_with_tiles) else { return eprintln!("skipped: no tile build assets on this machine") };
    let signs = annaiki::signs::Signs::load(&f.archive().unwrap());
    let route = |region: &str, n: &str| Route { kind: SHIELD_STATE, number: n.to_owned(), county: region.to_owned(), direction: 0 };
    let blank = |region: &str, n: &str| {
        let mut out = Vec::new();
        signs.shield(&route(region, n), [0.0, 0.0], 100.0, &mut out);
        out.first().map(|g| g.id)
    };
    assert_ne!(blank("TX:Loop", "12"), blank("TX", "12"));
    assert_ne!(blank("TX:FM", "1960"), blank("TX", "1960"));
    assert_eq!(blank("TX:Rec", "12"), blank("TX", "12"));
    assert_ne!(blank("OK", "12"), blank("TX", "12"));
    assert_eq!(blank("UT", "12"), blank("", "12"));
    assert_ne!(blank("NM", "12"), blank("", "12"));
    assert_ne!(blank("MT:secondary", "12"), blank("MT", "12"));
    let wa = [blank("WA", "5"), blank("WA", "20"), blank("WA", "512")];
    assert!(wa[0] != wa[1] && wa[1] != wa[2], "{wa:?}");
    let width = |region: &str, n: &str| signs.shield_width(&route(region, n), 24.0);
    assert!(width("TX", "35") < width("TX", "357") && width("TX", "357") < width("TX", "1960"));
}

/// On the map at 1x, an Interstate, a US route, a state route (Colorado's,
/// its numerals small in a roomy marker) and a county route (the
/// pentagon, its county's name over its number).
/// Each class's numerals are smaller than the class above's, none smaller
/// than 7 px, and the county's pentagon stands no taller than the
/// Interstate's shield.
#[test]
fn markers_by_class() {
    let Some(f) = texan_refs(AUSTIN, "US-TX", Fixture::build_with_tiles) else { return eprintln!("skipped: no tile build assets on this machine") };
    let signs = annaiki::signs::Signs::load(&f.archive().unwrap());
    let px = 21.0;
    let drawn = |kind: u8, n: &str, county: &str| {
        let route = Route { kind, number: n.to_owned(), county: county.to_owned(), direction: 0 };
        let h = annaiki::labels::marker_height(&signs, signs.template_index(&route), &route, px);
        let tall = signs.shield_height(&route, h);
        (signs.number_cap(&route).unwrap() * tall, tall)
    };
    let classes = [drawn(SHIELD_INTERSTATE, "5", ""), drawn(SHIELD_US, "6", ""), drawn(SHIELD_STATE, "2", "CO"), drawn(SHIELD_COUNTY, "5", "DODGE")];
    assert!(classes.windows(2).all(|w| w[0].0 > w[1].0), "{classes:?}");
    assert!(classes.iter().all(|c| c.0 >= 7.0 - 1e-3), "{classes:?}");
    assert!(classes[3].1 <= classes[0].1, "{classes:?}");
}
