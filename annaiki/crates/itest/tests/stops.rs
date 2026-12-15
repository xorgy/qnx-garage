//! Stops at the areas in the exit list: where a stop at each is, and a
//! trip by one.

use annaiki_format::exits::*;
use annaiki_itest::fixture::Fixture;
use annaiki_itest::map::Map;

/// I 94 east, a ramp off at c to an aisle p–s and back on at g, 100 m
/// south of it. `area`, if given, is a rest area's tags, mapped about the
/// aisle and centered on q; with `car_lot`, a car lot by r. Either way a
/// larger truck lot by q.
fn rest_area(area: Option<&[(&str, &str)]>, car_lot: bool) -> Map {
    let mut m = Map::grid(
        100.0,
        "
        a b c d e f g h
             p q r s
        ",
    );
    freeway(&mut m);
    m.way("cp", &[("highway", "motorway_link")]);
    m.way("pqrs", &[("highway", "service"), ("oneway", "yes")]);
    m.way("sg", &[("highway", "motorway_link")]);
    let (q, r) = (m.ll('q'), m.ll('r'));
    if let Some(t) = area {
        m.area(q, 900.0, 150.0, t);
    }
    m.area(m.offset(q, 0.0, -30.0), 120.0, 40.0, &[("amenity", "parking"), ("name", "truck parking"), ("hgv", "designated")]);
    if car_lot {
        m.area(m.offset(r, 0.0, -30.0), 60.0, 30.0, &[("amenity", "parking"), ("name", "car parking")]);
    }
    m
}

/// I 94 along a–h, on 2 km either side so it's long enough to list.
fn freeway(m: &mut Map) {
    m.node('W', m.offset(m.ll('a'), -2000.0, 0.0));
    m.node('E', m.offset(m.ll('h'), 2000.0, 0.0));
    m.way("WabcdefghE", &[("highway", "motorway"), ("ref", "I 94")]);
}

const GRAYLING: &[(&str, &str)] = &[("highway", "rest_area"), ("name", "Grayling Rest Area")];

/// The routing file's one exit and where a stop at it is.
fn exit_stop(f: &Fixture) -> (u8, [f64; 2]) {
    let g = f.routing();
    assert_eq!(g.exits.len(), 1, "one exit");
    let s = g.exit_stops[0];
    assert_ne!(s, NO_STOP, "a stop");
    (g.exits[0].kind, [s[0] as f64 * 1e-7, s[1] as f64 * 1e-7])
}

fn meters(a: [f64; 2], b: [f64; 2]) -> f64 {
    let lat = a[1].to_radians();
    ((b[0] - a[0]) * 111_320.0 * lat.cos()).hypot((b[1] - a[1]) * 110_574.0)
}

/// A rest area with a car lot and a larger truck lot.
/// The stop is on the aisle by the car lot, not the truck lot.
#[test]
fn at_the_car_lot() {
    let m = rest_area(Some(GRAYLING), true);
    let f = Fixture::build(&m);
    let (kind, stop) = exit_stop(&f);
    assert_eq!(kind, EXIT_REST_AREA);
    assert!(meters(stop, m.ll('r')) < 1.0, "{stop:?}");
}

/// The same with only the truck lot.
/// The stop is on the aisle by the area's middle.
#[test]
fn at_the_middle_without_a_car_lot() {
    let m = rest_area(Some(GRAYLING), false);
    let f = Fixture::build(&m);
    let (_, stop) = exit_stop(&f);
    assert!(meters(stop, m.ll('q')) < 1.0, "{stop:?}");
}

/// Nothing mapped but the ramps and the aisle.
/// A parking area, its stop on the aisle, away from the freeway.
#[test]
fn parking_area_on_its_aisle() {
    let m = rest_area(None, false);
    let f = Fixture::build(&m);
    let (kind, stop) = exit_stop(&f);
    assert_eq!(kind, EXIT_PARKING_AREA);
    assert!(meters(stop, m.ll('q')) < 1.0 || meters(stop, m.ll('r')) < 1.0, "{stop:?}");
}

/// On a trip along I 94, the rest area ahead added as a stop from its
/// row in the exit list.
/// The trip goes off by the rest area's ramp to the stop, then on.
#[test]
fn stop_from_the_list() {
    let m = rest_area(Some(GRAYLING), true);
    let f = Fixture::build(&m);
    let mut n = f.nav();
    let from = m.between('a', 'b', 0.5);
    assert!(n.plan(from, Some(90.0), m.ll('h')), "no route");
    let row = n.exits_ahead(10).into_iter().find(|r| r.kind == EXIT_REST_AREA).expect("the rest area listed");
    let place = row.stop_place().expect("a stop there");
    assert_eq!(place.name, "Grayling Rest Area");
    assert!(n.add_stop(from, Some(90.0), &place), "no route by the stop");
    let leg = n.route.as_ref().unwrap();
    let line: Vec<[f64; 2]> = leg.route.line.iter().map(|c| [c[0] as f64 * 1e-7, c[1] as f64 * 1e-7]).collect();
    assert!(line.iter().any(|&p| meters(p, m.ll('p')) < 1.0), "by the ramp");
    assert!(meters(*line.last().unwrap(), m.ll('r')) < 5.0, "to the stop: {:?}", line.last());
    assert_eq!(n.trip().unwrap().stops, ["Grayling Rest Area"]);
}

/// An ordinary exit, to a road.
/// No stop at it.
#[test]
fn none_at_an_interchange() {
    let mut m = Map::grid(100.0, "a b c d e f g h\n     p");
    freeway(&mut m);
    m.tag('c', &[("highway", "motorway_junction"), ("ref", "97")]);
    m.way("cp", &[("highway", "motorway_link")]);
    m.node('X', m.offset(m.ll('p'), -300.0, 0.0));
    m.node('Y', m.offset(m.ll('p'), 300.0, 0.0));
    m.way("XpY", &[("highway", "primary"), ("name", "Ford Road")]);
    let f = Fixture::build(&m);
    let g = f.routing();
    assert_eq!(g.exits.len(), 1);
    assert_eq!(g.exit_stops.len(), 1);
    assert!(g.exit_stops.iter().all(|&s| s == NO_STOP));
}
