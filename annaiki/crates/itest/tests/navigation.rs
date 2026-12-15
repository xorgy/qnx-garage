//! Trips as the driver makes them: started from search, driven, left and
//! rejoined, broken by stops, ended.

use annaiki::nav::Destination;
use annaiki::ui::shell::{Id, Page};
use annaiki::ui::duration;
use annaiki_format::conventions::Distances;
use annaiki_itest::*;
use annaiki_route::file::CLASS_MOTORWAY;

/// A town of blocks 400 m across and 150 m down. First Street (top) and
/// Avenue D (right) are faster than the rest; a road off on its own below.
///
/// ```text
/// a-------b-------c-------d
/// |       |       |       |
/// e-------f-------g-------h
/// |       |       |       |
/// i-------j-------k-------l
///
/// x-------y
/// ```
fn town() -> Map {
    let mut m = Map::grid(
        50.0,
        "
        a-------b-------c-------d
        |       |       |       |
        |       |       |       |
        e-------f-------g-------h
        |       |       |       |
        |       |       |       |
        i-------j-------k-------l





        x-------y
        ",
    );
    m.way("abcd", &[("highway", "tertiary"), ("name", "First Street")]);
    m.way("efgh", &[("highway", "residential"), ("name", "Second Street")]);
    m.way("ijkl", &[("highway", "residential"), ("name", "Third Street")]);
    m.way("aei", &[("highway", "residential"), ("name", "Avenue A")]);
    m.way("bfj", &[("highway", "residential"), ("name", "Avenue B")]);
    m.way("cgk", &[("highway", "residential"), ("name", "Avenue C")]);
    m.way("dhl", &[("highway", "tertiary"), ("name", "Avenue D")]);
    m.way("xy", &[("highway", "residential"), ("name", "Lonely Lane")]);
    let at = m.offset(m.between('h', 'l', 0.5), 15.0, 0.0);
    m.point(at, &[("amenity", "cafe"), ("name", "Bean There")]);
    let at = m.offset(m.between('b', 'c', 0.5), 0.0, 15.0);
    m.point(at, &[("amenity", "fuel"), ("name", "Pump N Go")]);
    let at = m.offset(m.between('c', 'd', 0.3), 0.0, -15.0);
    m.point(at, &[("shop", "bakery"), ("name", "Donut Hole")]);
    let at = m.offset(m.between('i', 'j', 0.5), 0.0, -15.0);
    m.point(at, &[("shop", "bakery"), ("name", "Far Bakery")]);
    let at = m.offset(m.between('x', 'y', 0.5), 0.0, 15.0);
    m.point(at, &[("amenity", "restaurant"), ("name", "Lonely Diner")]);
    m
}

/// Frames of a tenth of a second: trips are long.
fn sim(f: &Fixture, at: [f64; 2]) -> Sim {
    Sim::with(f, Options { at, dt: 0.1, ..Default::default() })
}

/// A sim with the car at `a`, heading east on First Street.
fn at_a(f: &Fixture) -> Sim {
    let mut s = sim(f, f.map.ll('a'));
    s.fix(f.map.ll('a'), 90.0);
    s.run(0.5);
    s
}

/// Search from the pill (or the trip bar while navigating) and show the
/// card of the result named `name`.
fn find(s: &mut Sim, text: &str, name: &str) {
    if s.shell().navigating() {
        s.click(Id::TripSearch);
    } else {
        s.click(Id::Pill);
    }
    s.settle();
    s.type_keys(text);
    s.settle();
    let i = s.shell().hits().iter().position(|h| h.name == name).unwrap_or_else(|| {
        panic!("no {name:?} for {text:?}: {:?}", s.shell().hits().iter().map(|h| &h.name).collect::<Vec<_>>())
    });
    s.click(Id::Result(i));
    s.settle();
    assert_eq!(s.shell().page(), Page::Place);
    assert_eq!(s.shell().place().unwrap().name, name);
}

/// Search and press the card's main action: Go, or Add stop.
fn go(s: &mut Sim, text: &str, name: &str) {
    find(s, text, name);
    s.click(Id::Go);
    s.settle();
}

fn leg_names(s: &Sim) -> Vec<String> {
    let n = s.nav();
    n.route.iter().chain(n.legs.iter()).map(|p| p.name.clone()).collect()
}

fn progress(s: &Sim) -> f64 {
    s.nav().route.as_ref().unwrap().progress
}

/// The route's first and last points, degrees.
fn ends(s: &Sim) -> ([f64; 2], [f64; 2]) {
    let line = &s.nav().route.as_ref().unwrap().route.line;
    (degrees(line[0]), degrees(*line.last().unwrap()))
}

/// What the trip bar says is left: time, then distance.
fn left_text(s: &Sim) -> String {
    let t = s.trip().unwrap();
    format!("{} · {}", duration(t.seconds), Distances::Imperial.text(t.meters))
}

mod start {
    use super::*;

    /// Go from a place's card with a GPS fix.
    /// A trip to the place, from the car, with the view following it close
    /// in and tilted to look ahead.
    #[test]
    fn with_fix_follows_close_in() {
        let f = Fixture::build(&town());
        let mut s = at_a(&f);
        go(&mut s, "bean", "Bean There");
        assert_eq!(leg_names(&s), ["Bean There"]);
        assert!(s.app.following, "following the car");
        assert!(s.app.camera.zoom >= 16.0 && s.app.camera.pitch >= 0.85, "zoom {} pitch {}", s.app.camera.zoom, s.app.camera.pitch);
        let (from, to) = ends(&s);
        assert!(meters(from, f.map.ll('a')) < 20.0, "from the car: {from:?}");
        assert!(meters(to, f.map.between('h', 'l', 0.5)) < 20.0, "to the café's road: {to:?}");
        assert!(s.off_follow(f.map.ll('a')) < 1.0, "the view on the car");
    }

    /// Go without a GPS fix.
    /// The trip is planned from the middle of the view, and the view
    /// stops tilting and frames the whole route, not following anything.
    #[test]
    fn without_fix_frames_the_route() {
        let f = Fixture::build(&town());
        let mut s = sim(&f, f.map.ll('a'));
        s.app.camera.pitch = 0.6;
        go(&mut s, "bean", "Bean There");
        s.run(2.0);
        assert_eq!(leg_names(&s), ["Bean There"]);
        assert!(!s.app.following);
        assert_eq!(s.app.camera.pitch, 0.0);
        let [w, h] = s.viewport();
        for &c in &s.nav().route.as_ref().unwrap().route.line {
            let p = s.on_screen(degrees(c)).expect("in front");
            assert!(p[0] > 0.0 && p[0] < w && p[1] > 0.0 && p[1] < h, "{c:?} at {p:?} is off screen");
        }
    }

    /// Go without a fix, after the card has moved the map to the place.
    /// The view's centre stands in for the car: the trip starts where the
    /// view was before search moved it, not beside the place.
    #[test]
    fn without_fix_starts_where_the_view_was() {
        let f = Fixture::build(&town());
        let mut s = sim(&f, f.map.ll('a'));
        go(&mut s, "bean", "Bean There");
        let (from, _) = ends(&s);
        assert!(meters(from, f.map.ll('a')) < 50.0, "from {from:?}, {:.0} m from where the view was", meters(from, f.map.ll('a')));
    }

    /// The trip bar once a trip's under way.
    /// The search pill gives way to the trip bar: arrival time, what's
    /// left, and the destination's name.
    #[test]
    fn trip_bar_replaces_the_pill() {
        let f = Fixture::build(&town());
        let mut s = at_a(&f);
        assert!(s.sees("Search places and addresses"));
        go(&mut s, "bean", "Bean There");
        assert!(!s.sees("Search places and addresses"));
        assert!(s.showing(Id::TripEnd) && s.showing(Id::TripSearch));
        assert!(s.sees("arrival"));
        assert!(s.sees(&left_text(&s)), "{:?} in {:?}", left_text(&s), s.lines());
        assert!(s.sees("Bean There"));
    }

    /// Enter on a place's card.
    /// It goes as Go does, and the field's text is cleared for next time.
    #[test]
    fn enter_on_the_card_goes() {
        let f = Fixture::build(&town());
        let mut s = at_a(&f);
        find(&mut s, "pump", "Pump N Go");
        s.key(keys::ENTER);
        s.settle();
        assert_eq!(leg_names(&s), ["Pump N Go"]);
        assert!(!s.shell().is_open());
        assert_eq!(s.shell().query(), "");
    }
}

mod progress {
    use super::*;

    /// Driving along the route.
    /// Progress follows the car, metre for metre.
    #[test]
    fn follows_the_car() {
        let f = Fixture::build(&town());
        let mut s = at_a(&f);
        go(&mut s, "bean", "Bean There");
        let driven = s.drive(300.0, 12.0);
        assert!((driven - 300.0).abs() < 1.0);
        assert!((progress(&s) - 300.0).abs() < 15.0, "progress {}", progress(&s));
    }

    /// What's left as the trip goes on.
    /// Distance and time left both fall as the car drives, by about what
    /// it drove; the trip bar shows them.
    #[test]
    fn what_is_left_falls() {
        let f = Fixture::build(&town());
        let mut s = at_a(&f);
        go(&mut s, "bean", "Bean There");
        let before = s.trip().unwrap();
        s.drive(500.0, 12.0);
        let after = s.trip().unwrap();
        assert!((before.meters - after.meters - 500.0).abs() < 20.0, "{} → {}", before.meters, after.meters);
        assert!(after.seconds < before.seconds - 20.0, "{} → {}", before.seconds, after.seconds);
        assert!(s.sees(&left_text(&s)), "{:?} in {:?}", left_text(&s), s.lines());
    }

    /// The trip's time and distance with stops.
    /// They're the leg being driven's share left plus every leg after it,
    /// whole, and the time it takes to fill up at the pump.
    #[test]
    fn trip_sums_its_legs() {
        let f = Fixture::build(&town());
        let mut s = at_a(&f);
        go(&mut s, "bean", "Bean There");
        go(&mut s, "pump", "Pump N Go");
        s.drive(200.0, 12.0);
        let n = s.nav();
        let (p, t) = (n.route.as_ref().unwrap(), n.trip().unwrap());
        let filling: f64 = t.waypoints.iter().filter_map(|w| w.refuel).map(|r| r.0).sum();
        assert!(filling > 0.0);
        let seconds = p.seconds_left() + n.legs.iter().map(|l| l.route.seconds).sum::<f64>() + filling;
        let meters = p.meters_left() + n.legs.iter().map(|l| l.route.meters).sum::<f64>();
        assert!((t.seconds - seconds).abs() < 1e-6 && (t.meters - meters).abs() < 1e-6);
        assert_eq!(t.destination, "Bean There");
        assert_eq!(t.stops, ["Pump N Go"]);
    }

    /// Eastbound in its lane, 4 m north of the road's line, where the
    /// route's last stretch comes back 6 m north of that line, nearer.
    /// Progress stays with the car, not on the stretch further on.
    #[test]
    fn not_onto_a_later_stretch_passing_nearer() {
        let mut m = Map::grid(25.0, "d           c\n\n\na           b");
        let (a, b) = (m.ll('a'), m.ll('b'));
        let (e, f) = (m.offset(a, 0.0, 6.0), m.offset(b, -50.0, 6.0));
        m.node('e', e).node('f', f);
        m.way("ab", &[("highway", "residential")]);
        m.way("bc", &[("highway", "residential")]);
        for w in ["cd", "de", "ef"] {
            m.way(w, &[("highway", "residential"), ("oneway", "yes")]);
        }
        let f = Fixture::build(&m);
        let mut n = f.nav();
        assert!(n.plan(m.between('a', 'b', 0.05), Some(90.0), m.between('e', 'f', 0.9)));
        let now = std::time::Instant::now();
        for i in 1..=20 {
            let t = 0.05 + 0.02 * i as f64;
            n.follow(m.offset(m.between('a', 'b', t), 0.0, 4.0), 90.0, true, now);
            let along = meters(m.between('a', 'b', 0.05), m.between('a', 'b', t));
            let progress = n.route.as_ref().expect("still on its route").progress;
            assert!((progress - along).abs() < 10.0, "progress {progress:.0} with the car {along:.0} m on");
        }
    }

    /// Turning round at the end of a side street 20 m long, with no left
    /// turn onto Main Street from the south nor U-turn on it: right, into
    /// the street, round, and back west.
    /// Partway round, facing west 19 m from Main Street, progress stays
    /// at the street's end, not past the turn back onto the road.
    #[test]
    fn turning_round_in_a_side_street() {
        let mut m = Map::grid(25.0, "w-----a---j------------b\n\n\n      x");
        let s = m.offset(m.ll('j'), 0.0, 20.0);
        m.node('s', s);
        let west = m.way("wa", &[("highway", "primary"), ("name", "Main Street")]);
        let east = m.way("ajb", &[("highway", "primary"), ("name", "Main Street")]);
        m.way("js", &[("highway", "residential"), ("name", "Side Street")]);
        m.restriction("no_u_turn", east, 'j', east);
        let south = m.way("xa", &[("highway", "residential"), ("name", "South Street")]);
        m.restriction("no_left_turn", south, 'a', west);
        let f = Fixture::build(&m);
        let mut n = f.nav();
        assert!(n.plan(m.between('x', 'a', 0.2), Some(0.0), m.between('w', 'a', 0.5)));
        let steps: Vec<_> = n.route.as_ref().unwrap().steps.iter().map(|s| format!("{:?} @{:.0}", s.kind, s.at)).collect();
        assert!(steps.iter().any(|s| s.starts_with("UTurn")), "{steps:?}");
        let now = std::time::Instant::now();
        let mut follow = |at, heading| {
            n.follow(at, heading, true, now);
            let p = n.route.as_ref().expect("still on its route");
            let (step, _) = n.next_step().expect("a step");
            (p.progress, format!("{:?}", step.kind))
        };
        let path = [('x', 'a', 0.0), ('a', 'j', 90.0), ('j', 's', 0.0)];
        for (from, to, heading) in path {
            for t in [0.3, 0.6, 0.9] {
                follow(m.between(from, to, t), heading);
            }
        }
        let (progress, step) = follow(m.offset(s, -3.0, -1.0), 270.0);
        let round = n.route.as_ref().unwrap().steps.iter().find(|s| matches!(s.kind, annaiki_route::guidance::Kind::UTurn)).unwrap().at;
        assert!((progress - round).abs() < 5.0 && !step.starts_with("Arrive"), "{step} at {progress:.0} in {steps:?}");
    }

    /// Panning the map without a fix.
    /// Where the view is isn't where the car is: the trip's progress stays.
    #[test]
    #[ignore = "bug: without a fix the view's centre stands in for the car, so panning along the route moves its progress"]
    fn panning_without_a_fix_keeps_progress() {
        let f = Fixture::build(&town());
        let mut s = sim(&f, f.map.ll('a'));
        assert!(s.nav_mut().plan(f.map.ll('a'), Some(90.0), f.map.between('h', 'l', 0.5)));
        s.run(1.0);
        let at = progress(&s);
        // Looking east along First Street, on the route.
        s.app.camera.set_heading(90f64.to_radians());
        s.app.camera.set_lon_lat(f.map.between('a', 'b', 0.8));
        s.run(1.0);
        assert_eq!(progress(&s), at);
    }
}

mod arrival {
    use super::*;

    /// Reaching the destination.
    /// Within 40 m of the end the trip bar says Arriving, names the place
    /// and offers Done.
    #[test]
    fn arriving_and_done() {
        let f = Fixture::build(&town());
        let mut s = at_a(&f);
        go(&mut s, "bean", "Bean There");
        s.drive_to_end(12.0);
        s.run(0.5);
        let p = s.nav().route.as_ref().unwrap();
        assert!(p.arrived() && p.meters_left() < 40.0, "{} m left", p.meters_left());
        assert!(s.trip().unwrap().arriving);
        assert!(s.sees("Arriving") && s.sees("Done"), "{:?}", s.lines());
        assert!(s.lines().iter().any(|l| l.contains("Bean There")));
        assert!(!s.showing(Id::TripContinue));
    }

    /// Done pressed on arrival.
    /// The trip ends and the search pill comes back.
    #[test]
    fn done_ends_the_trip() {
        let f = Fixture::build(&town());
        let mut s = at_a(&f);
        go(&mut s, "bean", "Bean There");
        s.drive_to_end(12.0);
        s.run(0.5);
        s.click(Id::TripEnd);
        s.settle();
        assert!(s.nav().route.is_none() && s.trip().is_none());
        assert!(s.sees("Search places and addresses"));
    }

    /// Short of the end.
    /// 100 m out the trip isn't arriving yet: the bar still gives what's
    /// left.
    #[test]
    fn not_arriving_short_of_it() {
        let f = Fixture::build(&town());
        let mut s = at_a(&f);
        go(&mut s, "bean", "Bean There");
        let total = s.nav().route.as_ref().unwrap().route.meters;
        s.drive(total - 100.0, 12.0);
        assert!(!s.trip().unwrap().arriving);
        assert!(!s.sees("Arriving"));
        assert!(s.sees("arrival"));
    }

    /// The guidance card at the destination.
    /// It's gone once arriving; before that, the next step's card shows.
    #[test]
    fn no_guidance_card_on_arrival() {
        let Some(f) = Fixture::build_with_tiles(&town()) else { return };
        let mut s = at_a(&f);
        go(&mut s, "bean", "Bean There");
        s.run(0.5);
        assert!(s.guidance_bottom > 0.0, "a card for the turn ahead");
        s.drive_to_end(12.0);
        s.run(0.5);
        assert_eq!(s.guidance_bottom, 0.0);
        assert_eq!(s.guidance_parts, (0, 0));
    }
}

mod off_route {
    use super::*;

    /// Down Avenue B instead of on along First Street: 300 m off the route.
    fn wrong_turn(f: &Fixture) -> Vec<[f64; 2]> {
        vec![f.map.ll('b'), f.map.ll('f'), f.map.ll('j')]
    }

    /// Driving off the route and staying off.
    /// After 3 s more than 60 m off, the trip is replanned from where the
    /// car is, to the same place, under the same name.
    #[test]
    fn replans_from_the_car() {
        let f = Fixture::build(&town());
        let mut s = at_a(&f);
        go(&mut s, "bean", "Bean There");
        let target = s.nav().route.as_ref().unwrap().target.unwrap();
        let destination = s.nav().route.as_ref().unwrap().destination;
        s.drive_path(&[f.map.ll('a'), f.map.ll('b')], 12.0);
        s.drive_path(&wrong_turn(&f), 12.0);
        let (from, to) = ends(&s);
        let car = s.gps.unwrap().0;
        assert!(meters(from, [f.map.ll('b')[0], from[1]]) < 10.0, "from Avenue B, where the car went: {from:?}");
        assert!(from[1] < f.map.ll('b')[1] - 60.0 / 110_574.0, "past where it left the route: {from:?}");
        assert!(meters(to, f.map.between('h', 'l', 0.5)) < 20.0);
        let p = s.nav().route.as_ref().unwrap();
        assert_eq!(p.name, "Bean There");
        assert_eq!(p.destination, destination);
        let t = p.target.unwrap();
        assert_eq!((t.edge, t.side), (target.edge, target.side), "the same road and side");
        assert!((p.progress - meters(from, car)).abs() < 20.0, "followed on the new route from its start");
    }

    /// Off the route for less than 3 s.
    /// The route stays as it was until the 3 s are up, then it's replanned.
    #[test]
    fn waits_three_seconds() {
        let f = Fixture::build(&town());
        let mut s = at_a(&f);
        go(&mut s, "bean", "Bean There");
        s.drive_path(&[f.map.ll('a'), f.map.ll('b')], 12.0);
        let before = s.nav().route.as_ref().unwrap().route.segments.clone();
        // Parked 100 m down Avenue B, well off the route.
        let off = f.map.offset(f.map.ll('b'), 0.0, -100.0);
        s.fix(off, 180.0);
        s.run(2.5);
        assert_eq!(s.nav().route.as_ref().unwrap().route.segments, before, "kept for 2.5 s");
        s.run(1.0);
        assert_ne!(s.nav().route.as_ref().unwrap().route.segments, before, "replanned by 3.5 s");
    }

    /// A fix that jumps off the route for a second, as in a city's canyons.
    /// The route and its progress are kept.
    #[test]
    fn noise_is_ignored() {
        let f = Fixture::build(&town());
        let mut s = at_a(&f);
        go(&mut s, "bean", "Bean There");
        s.drive(200.0, 12.0);
        let before = s.nav().route.as_ref().unwrap().route.segments.clone();
        let (at, h) = s.gps.unwrap();
        for k in 0..10 {
            let jump = if k % 2 == 0 { 90.0 } else { -90.0 };
            s.fix(f.map.offset(at, 0.0, jump), h);
            s.frame();
        }
        s.fix(at, h);
        s.run(5.0);
        assert_eq!(s.nav().route.as_ref().unwrap().route.segments, before);
        assert!((progress(&s) - 200.0).abs() < 20.0);
        s.drive(100.0, 12.0);
        assert!((progress(&s) - 300.0).abs() < 20.0, "and carries on");
    }

    /// The view panned far off the route with no fix.
    /// Without a real position nothing is replanned.
    #[test]
    fn not_without_a_fix() {
        let f = Fixture::build(&town());
        let mut s = sim(&f, f.map.ll('a'));
        go(&mut s, "bean", "Bean There");
        s.run(2.0);
        let before = s.nav().route.as_ref().unwrap().route.segments.clone();
        s.app.camera.set_lon_lat(f.map.ll('x'));
        s.run(5.0);
        assert_eq!(s.nav().route.as_ref().unwrap().route.segments, before);
    }

    /// Off the route with stops still ahead.
    /// The leg being driven is replanned; the legs after it stay as they
    /// were.
    #[test]
    fn keeps_the_legs_after() {
        let f = Fixture::build(&town());
        let mut s = at_a(&f);
        go(&mut s, "bean", "Bean There");
        go(&mut s, "donut", "Donut Hole");
        let later = s.nav().legs[0].route.segments.clone();
        s.drive_path(&[f.map.ll('a'), f.map.ll('b')], 12.0);
        s.drive_path(&wrong_turn(&f), 12.0);
        assert_eq!(leg_names(&s), ["Donut Hole", "Bean There"]);
        assert_eq!(s.nav().legs[0].route.segments, later);
        assert!(meters(ends(&s).0, s.gps.unwrap().0) < 60.0);
    }
}

mod stops {
    use super::*;

    /// A stop added part-way through a trip.
    /// The trip splits into two legs, the stop first; the destination stays
    /// last, and the trip bar names the stop.
    #[test]
    fn mid_route() {
        let f = Fixture::build(&town());
        let mut s = at_a(&f);
        go(&mut s, "bean", "Bean There");
        s.drive(150.0, 12.0);
        go(&mut s, "pump", "Pump N Go");
        assert_eq!(leg_names(&s), ["Pump N Go", "Bean There"]);
        let n = s.nav();
        let (to_stop, on) = (n.route.as_ref().unwrap(), &n.legs[0]);
        assert!(meters(degrees(to_stop.route.line[0]), s.gps.unwrap().0) < 30.0, "from the car");
        let stop = f.map.between('b', 'c', 0.5);
        assert!(meters(degrees(*to_stop.route.line.last().unwrap()), stop) < 20.0);
        assert!(meters(degrees(on.route.line[0]), stop) < 20.0, "on from the stop");
        assert!(meters(degrees(*on.route.line.last().unwrap()), f.map.between('h', 'l', 0.5)) < 20.0);
        let t = s.trip().unwrap();
        assert_eq!(t.stops, ["Pump N Go"]);
        assert_eq!(t.destination, "Bean There");
        assert!(s.sees("Via Pump N Go"), "{:?}", s.lines());
    }

    /// The toast when a stop is added.
    /// It names the stop and the time it adds, which is what the trip's
    /// time grew by.
    #[test]
    fn toast_gives_the_time_added() {
        let f = Fixture::build(&town());
        let mut s = at_a(&f);
        go(&mut s, "bean", "Bean There");
        s.drive(100.0, 12.0);
        find(&mut s, "far bakery", "Far Bakery");
        let before = s.trip().unwrap().seconds;
        s.click(Id::Go);
        let after = s.trip().unwrap().seconds;
        let toast = s.shell().toast_text().expect("a toast").to_owned();
        assert_eq!(toast, format!("Stop added: Far Bakery · +{}", duration(after - before)));
        assert!(after > before + 30.0, "a detour south: {before} → {after}");
    }

    /// A second stop, found along the way to the first.
    /// It goes before the first: second stop, first stop, destination.
    #[test]
    fn second_stop() {
        let f = Fixture::build(&town());
        let mut s = at_a(&f);
        go(&mut s, "bean", "Bean There");
        go(&mut s, "donut", "Donut Hole");
        go(&mut s, "pump", "Pump N Go");
        assert_eq!(leg_names(&s), ["Pump N Go", "Donut Hole", "Bean There"]);
        let t = s.trip().unwrap();
        assert_eq!(t.stops, ["Pump N Go", "Donut Hole"]);
        let n = s.nav();
        let joined = n.route.iter().chain(n.legs.iter()).collect::<Vec<_>>();
        for w in joined.windows(2) {
            let (a, b) = (degrees(*w[0].route.line.last().unwrap()), degrees(w[1].route.line[0]));
            assert!(meters(a, b) < 20.0, "each leg starts where the one before ends");
        }
    }

    /// Search while navigating.
    /// It looks along the route, ranks by the time a stop adds, and the
    /// card's main action is Add stop, with Go here instead below it.
    #[test]
    fn search_is_along_the_route() {
        let f = Fixture::build(&town());
        let mut s = at_a(&f);
        go(&mut s, "bean", "Bean There");
        find(&mut s, "pump", "Pump N Go");
        assert_eq!(s.shell().context(), annaiki::ui::shell::Context::Route);
        assert!(s.shell().place().unwrap().detour.is_some(), "with the time it adds");
        assert!(s.lines().iter().any(|l| l.starts_with("Add stop")), "{:?}", s.lines());
        assert!(s.sees("Go here instead"));
        assert!(s.showing(Id::Secondary));
    }
}

mod continue_trip {
    use super::*;

    /// A trip with a stop at Pump N Go, driven to the stop.
    fn at_stop(f: &Fixture) -> Sim {
        let mut s = at_a(f);
        go(&mut s, "bean", "Bean There");
        go(&mut s, "pump", "Pump N Go");
        s.drive_to_end(12.0);
        s.run(0.5);
        s
    }

    /// Arriving at a stop.
    /// The trip bar says Arriving at the stop and offers Continue, not
    /// Done.
    #[test]
    fn offers_continue() {
        let f = Fixture::build(&town());
        let s = at_stop(&f);
        let t = s.trip().unwrap();
        assert!(t.arriving);
        assert_eq!(t.arriving_at, "Pump N Go");
        assert!(s.sees("Arriving") && s.sees("Continue"), "{:?}", s.lines());
        assert!(s.showing(Id::TripContinue));
        assert!(!s.sees("Done"));
    }

    /// Continue pressed at the stop.
    /// The next leg is planned from where the car is, to the destination;
    /// no stops are left.
    #[test]
    fn continue_goes_on() {
        let f = Fixture::build(&town());
        let mut s = at_stop(&f);
        s.click(Id::TripContinue);
        s.settle();
        assert_eq!(leg_names(&s), ["Bean There"]);
        let (from, to) = ends(&s);
        assert!(meters(from, s.gps.unwrap().0) < 40.0);
        assert!(meters(to, f.map.between('h', 'l', 0.5)) < 20.0);
        let t = s.trip().unwrap();
        assert!(!t.arriving && t.stops.is_empty());
        assert!(s.sees("arrival"));
    }

    /// Driving on from a stop without pressing anything.
    /// Once the car is 150 m from the stop the trip continues by itself;
    /// not before.
    #[test]
    fn continues_by_itself() {
        let f = Fixture::build(&town());
        let mut s = at_stop(&f);
        let here = s.gps.unwrap().0;
        let stop = f.map.between('b', 'c', 0.5);
        let ahead = f.map.ll('c');
        // 100 m on: still at the stop.
        let t = 100.0 / meters(here, ahead);
        let near = [here[0] + (ahead[0] - here[0]) * t, here[1] + (ahead[1] - here[1]) * t];
        s.drive_path(&[here, near], 10.0);
        assert!(meters(near, stop) < 150.0);
        assert_eq!(leg_names(&s), ["Pump N Go", "Bean There"]);
        s.drive_path(&[near, ahead], 10.0);
        s.run(0.5);
        assert_eq!(leg_names(&s), ["Bean There"]);
        let from = meters(ends(&s).0, stop);
        assert!((150.0..175.0).contains(&from), "from where the car was on leaving: {from} m from the stop");
    }
}

mod go_instead {
    use super::*;

    /// Go here instead, from a card while navigating.
    /// The whole trip is replaced: one leg, to the new place.
    #[test]
    fn replaces_the_trip() {
        let f = Fixture::build(&town());
        let mut s = at_a(&f);
        go(&mut s, "bean", "Bean There");
        find(&mut s, "pump", "Pump N Go");
        s.click(Id::Secondary);
        s.settle();
        assert_eq!(leg_names(&s), ["Pump N Go"]);
        assert!(s.trip().unwrap().stops.is_empty());
    }

    /// Go here instead with stops on the way.
    /// They're dropped with the rest of the trip.
    #[test]
    fn drops_the_stops() {
        let f = Fixture::build(&town());
        let mut s = at_a(&f);
        go(&mut s, "bean", "Bean There");
        go(&mut s, "donut", "Donut Hole");
        find(&mut s, "pump", "Pump N Go");
        s.click(Id::Secondary);
        s.settle();
        assert_eq!(leg_names(&s), ["Pump N Go"]);
        assert!(s.nav().legs.is_empty());
    }

    /// The trip bar after going somewhere else instead.
    /// It names the new place, not a stop.
    #[test]
    fn trip_bar_names_the_new_place() {
        let f = Fixture::build(&town());
        let mut s = at_a(&f);
        go(&mut s, "bean", "Bean There");
        find(&mut s, "far bakery", "Far Bakery");
        s.click(Id::Secondary);
        s.settle();
        assert!(s.sees("Far Bakery"));
        assert!(!s.lines().iter().any(|l| l.contains("Via ") || l.contains("Bean There")), "{:?}", s.lines());
    }
}

mod end {
    use super::*;

    /// End pressed on the trip bar mid-trip.
    /// The route and every leg go; the pill comes back.
    #[test]
    fn mid_trip() {
        let f = Fixture::build(&town());
        let mut s = at_a(&f);
        go(&mut s, "bean", "Bean There");
        go(&mut s, "pump", "Pump N Go");
        s.drive(100.0, 12.0);
        s.click(Id::TripEnd);
        s.settle();
        assert!(s.nav().route.is_none() && s.nav().legs.is_empty());
        assert!(s.sees("Search places and addresses"));
        assert!(!s.showing(Id::TripEnd));
    }

    /// Driving on after ending a trip.
    /// Nothing is replanned: there's no trip to keep to.
    #[test]
    fn nothing_after() {
        let f = Fixture::build(&town());
        let mut s = at_a(&f);
        go(&mut s, "bean", "Bean There");
        s.click(Id::TripEnd);
        s.settle();
        s.drive_path(&[f.map.ll('a'), f.map.ll('e'), f.map.ll('i')], 12.0);
        s.run(4.0);
        assert!(s.nav().route.is_none());
    }

    /// Search after ending a trip.
    /// It's a browsing search again: nearby, and its card says Go.
    #[test]
    fn search_browses_again() {
        let f = Fixture::build(&town());
        let mut s = at_a(&f);
        go(&mut s, "bean", "Bean There");
        s.click(Id::TripEnd);
        s.settle();
        find(&mut s, "pump", "Pump N Go");
        assert_eq!(s.shell().context(), annaiki::ui::shell::Context::Nearby);
        assert!(!s.sees("Add stop") && !s.sees("Go here instead"));
        assert!(s.lines().iter().any(|l| l.starts_with("Go")));
    }
}

mod keys_for_trips {
    use super::*;

    /// Point the mouse at a place on the map.
    fn point_at(s: &mut Sim, ll: [f64; 2]) {
        let p = s.on_screen(ll).expect("on screen");
        s.send(annaiki::input::Input::PointerMove { x: p[0] as f64, y: p[1] as f64 });
        s.frame();
    }

    /// G with the mouse over a road.
    /// A route from the car to the road under the pointer, named for the
    /// road.
    #[test]
    fn g_routes_to_the_pointer() {
        let f = Fixture::build(&town());
        let mut s = at_a(&f);
        s.app.camera.zoom = 14.5;
        s.frame();
        let to = f.map.between('k', 'l', 0.5);
        point_at(&mut s, to);
        s.key(keys::G);
        s.frame();
        let (from, end) = ends(&s);
        assert!(meters(from, f.map.ll('a')) < 20.0);
        assert!(meters(end, to) < 25.0, "{end:?}");
        assert_eq!(leg_names(&s), ["Third Street"]);
        assert!(!s.shell().is_open(), "G isn't typed into search");
    }

    /// D with a route planned, then D again.
    /// The route is driven from its start, pulling away from a standstill,
    /// the view on the car close in; the second D stops it where it got to.
    #[test]
    fn d_drives_the_route() {
        let f = Fixture::build(&town());
        let mut s = sim(&f, f.map.ll('a'));
        go(&mut s, "bean", "Bean There");
        s.key(keys::D);
        assert!(s.app.driving());
        assert!(s.app.camera.zoom >= 16.0 && s.app.camera.pitch >= 0.85);
        s.run(2.0);
        // Gathering speed as a car does: a few metres in the first seconds.
        let (moved, speed) = (s.app.drive.as_ref().unwrap().along, s.app.drive.as_ref().unwrap().speed);
        assert!(moved > 2.0 && moved < 9.0, "progress {moved}");
        assert!(speed > 3.0 && speed < 6.5, "speed {speed}");
        let (at, _) = s.app.car(None).unwrap();
        assert!(s.off_follow(at) < 1.0, "the view on the car");
        s.key(keys::D);
        assert!(!s.app.driving());
        let stopped = progress(&s);
        s.run(1.0);
        assert_eq!(progress(&s), stopped);
        assert!(!s.shell().is_open());
    }

    /// Go from a card with no fix, which shows the whole route, then D at
    /// once, then the view tilted by hand.
    /// The drive's view takes over from showing the route: close in and
    /// tilted, and the tilt set by hand stays.
    #[test]
    fn d_right_after_go_follows_and_keeps_its_tilt() {
        let f = Fixture::build(&town());
        let mut s = sim(&f, f.map.ll('a'));
        find(&mut s, "bean", "Bean There");
        s.click(Id::Go);
        s.frame();
        s.key(keys::D);
        s.run(2.0);
        assert!(s.app.iface.flying_to().is_none());
        assert!(s.app.camera.zoom >= 16.0 && s.app.camera.pitch >= 0.85, "zoom {} pitch {}", s.app.camera.zoom, s.app.camera.pitch);
        s.app.camera.pitch = 0.3;
        s.run(3.0);
        assert_eq!(s.app.camera.pitch, 0.3);
    }

    /// D with no route.
    /// Nothing to drive: nothing happens.
    #[test]
    fn d_without_a_route() {
        let f = Fixture::build(&town());
        let mut s = sim(&f, f.map.ll('a'));
        let c = s.app.camera;
        s.key(keys::D);
        s.run(1.0);
        assert!(!s.app.driving());
        assert_eq!(s.app.camera.center, c.center);
        assert!(!s.shell().is_open());
    }

    /// F pressed, the car moving, then F again.
    /// Following keeps the view on the car, close in; the second F leaves
    /// the view where it is while the car drives on.
    #[test]
    fn f_follows_and_stops() {
        let f = Fixture::build(&town());
        let mut s = sim(&f, f.map.ll('k'));
        s.fix(f.map.ll('a'), 90.0);
        s.key(keys::F);
        assert!(s.app.following);
        s.drive_path(&[f.map.ll('a'), f.map.between('a', 'b', 0.5)], 12.0);
        assert!(s.off_follow(s.gps.unwrap().0) < 1.0);
        assert!(s.app.camera.zoom >= 16.0);
        s.key(keys::F);
        assert!(!s.app.following);
        let held = s.view_center();
        s.drive_path(&[f.map.between('a', 'b', 0.5), f.map.ll('b')], 12.0);
        assert!(meters(s.view_center(), held) < 0.5);
    }
}

mod first_fix {
    use super::*;

    /// A route asked for before there's a fix.
    /// Nothing is planned until the first fix; then the route starts there.
    #[test]
    fn planned_from_the_first_fix() {
        let f = Fixture::build(&town());
        let mut s = sim(&f, f.map.ll('k'));
        s.app.pending_to = Some(Destination::At(f.map.between('h', 'l', 0.5)));
        s.run(1.0);
        assert!(s.nav().route.is_none());
        s.fix(f.map.ll('a'), 90.0);
        s.frame();
        let (from, to) = ends(&s);
        assert!(meters(from, f.map.ll('a')) < 20.0);
        assert!(meters(to, f.map.between('h', 'l', 0.5)) < 20.0);
        assert!(s.app.pending_to.is_none());
    }

    /// A destination given as words.
    /// The best match near the car is gone to, under its own name.
    #[test]
    fn words() {
        let f = Fixture::build(&town());
        let mut s = sim(&f, f.map.ll('a'));
        s.app.pending_to = Some(Destination::Find("Pump N Go".into()));
        s.fix(f.map.ll('a'), 90.0);
        s.frame();
        assert_eq!(leg_names(&s), ["Pump N Go"]);
        assert!(meters(ends(&s).1, f.map.between('b', 'c', 0.5)) < 20.0);
    }

    /// Words that find nothing.
    /// No route, and whatever trip there was is kept.
    #[test]
    fn words_finding_nothing() {
        let f = Fixture::build(&town());
        let mut s = at_a(&f);
        go(&mut s, "bean", "Bean There");
        let n = s.nav_mut();
        assert!(!n.plan_to(f.map.ll('a'), Some(90.0), &Destination::Find("zzyzx".into())));
        assert_eq!(leg_names(&s), ["Bean There"]);
    }

    /// A destination as "lon,lat".
    /// Read as a position, not words.
    #[test]
    fn position_as_text() {
        let to = Map::ORIGIN;
        match Destination::parse(&format!("{},{}", to[0], to[1])) {
            Destination::At(ll) => assert_eq!(ll, to),
            d => panic!("{d:?}"),
        }
        assert!(matches!(Destination::parse("Pump N Go"), Destination::Find(_)));
        assert!(matches!(Destination::parse("500 E Michigan Ave, Lansing"), Destination::Find(_)));
    }
}

mod no_route {
    use super::*;

    /// Go to a place on a road not joined to the car's.
    /// No trip, and the toast says so.
    #[test]
    fn toast() {
        let f = Fixture::build(&town());
        let mut s = at_a(&f);
        go(&mut s, "lonely", "Lonely Diner");
        assert!(s.nav().route.is_none());
        assert_eq!(s.shell().toast_text(), Some("No route found there"));
        assert!(s.sees("No route found there"));
    }

    /// The same while a trip is under way, as Go here instead.
    /// The trip being driven is kept.
    #[test]
    fn keeps_the_trip() {
        let f = Fixture::build(&town());
        let mut s = at_a(&f);
        go(&mut s, "bean", "Bean There");
        let before = s.nav().route.as_ref().unwrap().route.segments.clone();
        // Along the route finds nothing there; nearby does.
        s.click(Id::TripSearch);
        s.type_keys("lonely");
        s.settle();
        assert!(s.shell().hits().is_empty());
        s.key(keys::TAB);
        s.settle();
        let i = s.shell().hits().iter().position(|h| h.name == "Lonely Diner").expect("found nearby");
        s.click(Id::Result(i));
        s.settle();
        s.click(Id::Secondary);
        s.settle();
        assert_eq!(s.nav().route.as_ref().unwrap().route.segments, before);
        assert_eq!(s.shell().toast_text(), Some("No route found there"));
    }

    /// The same as a stop.
    /// The trip is kept as it was, and the toast says the stop can't be
    /// routed.
    #[test]
    fn as_a_stop() {
        let f = Fixture::build(&town());
        let mut s = at_a(&f);
        go(&mut s, "bean", "Bean There");
        let n = s.nav_mut();
        let h = n.search_now("lonely", annaiki::nav::Where::Car { at: f.map.ll('a'), heading: Some(90.0) }).into_iter().next().expect("found");
        assert!(!n.add_stop(f.map.ll('a'), Some(90.0), &h));
        assert_eq!(leg_names(&s), ["Bean There"]);
    }

    /// The toast's life.
    /// It shows for 3 s, then goes.
    #[test]
    fn toast_goes() {
        let f = Fixture::build(&town());
        let mut s = at_a(&f);
        find(&mut s, "lonely", "Lonely Diner");
        s.click(Id::Go);
        s.run(2.5);
        assert!(s.shell().toast_text().is_some());
        s.run(2.0);
        assert!(s.shell().toast_text().is_none());
        assert!(!s.sees("No route found there"));
    }
}

mod follow_pause {
    use super::*;

    /// Following, with a trip.
    fn following(f: &Fixture) -> Sim {
        let mut s = at_a(f);
        go(&mut s, "bean", "Bean There");
        assert!(s.app.following);
        s
    }

    /// A stop's card shown while following.
    /// Following pauses so the map can show the place.
    #[test]
    fn showing_a_stop_pauses() {
        let f = Fixture::build(&town());
        let mut s = following(&f);
        find(&mut s, "far bakery", "Far Bakery");
        assert!(!s.app.following);
        assert!(s.app.iface.follow_paused());
        let p = s.on_screen(f.map.between('i', 'j', 0.5)).unwrap();
        let [w, h] = s.viewport();
        assert!(p[0] > 0.0 && p[0] < w && p[1] > 0.0 && p[1] < h, "the place on screen: {p:?}");
    }

    /// The sheet put away after looking.
    /// Following resumes, and the view goes back to the car.
    #[test]
    fn putting_it_away_resumes() {
        let f = Fixture::build(&town());
        let mut s = following(&f);
        find(&mut s, "far bakery", "Far Bakery");
        // Back to the results, the field cleared, then closed.
        s.key(keys::ESC);
        s.key(keys::ESC);
        assert!(s.shell().is_open() && !s.app.following);
        s.key(keys::ESC);
        s.settle();
        assert!(!s.shell().is_open());
        assert!(s.app.following);
        assert!(s.off_follow(s.gps.unwrap().0) < 1.0);
    }

    /// A stop added from the card while following.
    /// The trip carries on followed, the view back on the car.
    #[test]
    fn adding_the_stop_resumes() {
        let f = Fixture::build(&town());
        let mut s = following(&f);
        go(&mut s, "pump", "Pump N Go");
        assert!(s.app.following);
        assert!(!s.app.iface.follow_paused());
        assert!(s.off_follow(s.gps.unwrap().0) < 1.0);
    }
}

mod preferences {
    use super::*;

    /// Two ways from s to t: a motorway (tolled) across the top, a
    /// residential detour below.
    ///
    /// ```text
    /// s--m---------n--t
    /// |               |
    /// p------q--------r
    /// ```
    fn two_ways(toll: bool) -> Map {
        let mut m = Map::grid(
            100.0,
            "
            s--m---------n--t
            |               |
            |               |
            p------q--------r
            ",
        );
        m.way("sm", &[("highway", "primary"), ("name", "West Road")]);
        let mut fast = vec![("highway", "motorway"), ("ref", "I 9"), ("oneway", "yes")];
        if toll {
            fast = vec![("highway", "primary"), ("name", "Toll Road"), ("toll", "yes")];
        }
        m.way("mn", &fast);
        m.way("nt", &[("highway", "primary"), ("name", "East Road")]);
        m.way("sp", &[("highway", "residential"), ("name", "Low Lane")]);
        m.way("pqr", &[("highway", "residential"), ("name", "Low Street")]);
        m.way("rt", &[("highway", "residential"), ("name", "High Lane")]);
        let at = m.offset(m.ll('t'), 15.0, 0.0);
        m.point(at, &[("amenity", "cafe"), ("name", "End Cafe")]);
        m
    }

    fn uses(s: &Sim, f: impl Fn(&annaiki_route::file::Edge) -> bool) -> bool {
        let n = s.nav();
        n.route.as_ref().unwrap().route.segments.iter().any(|&seg| f(n.g.edge_of(seg)))
    }

    fn start(f: &Fixture) -> Sim {
        let mut s = sim(f, f.map.ll('s'));
        s.fix(f.map.ll('s'), 90.0);
        s.run(0.5);
        s
    }

    /// No preferences.
    /// The fastest way is the motorway.
    #[test]
    fn default_takes_the_motorway() {
        let f = Fixture::build(&two_ways(false));
        let mut s = start(&f);
        go(&mut s, "end cafe", "End Cafe");
        assert!(uses(&s, |e| e.class == CLASS_MOTORWAY));
    }

    /// Avoiding highways, set before searching.
    /// The trip from the card keeps off the motorway.
    #[test]
    fn avoid_highways() {
        let f = Fixture::build(&two_ways(false));
        let mut s = start(&f);
        s.nav_mut().prefs.avoid_highways = true;
        go(&mut s, "end cafe", "End Cafe");
        assert!(!uses(&s, |e| e.class == CLASS_MOTORWAY));
        assert!(meters(ends(&s).1, f.map.ll('t')) < 30.0);
    }

    /// Avoiding tolls.
    /// The trip keeps off the toll road; without the preference it takes it.
    #[test]
    fn avoid_tolls() {
        let f = Fixture::build(&two_ways(true));
        let toll = |e: &annaiki_route::file::Edge| e.flags & annaiki_route::file::EDGE_TOLL != 0;
        let mut s = start(&f);
        go(&mut s, "end cafe", "End Cafe");
        assert!(uses(&s, toll));
        let mut s = start(&f);
        s.nav_mut().prefs.avoid_tolls = true;
        go(&mut s, "end cafe", "End Cafe");
        assert!(!uses(&s, toll));
    }

    /// Avoiding highways with a replan.
    /// Driven off the route, the new route keeps the preference.
    #[test]
    fn replans_keep_them() {
        let f = Fixture::build(&two_ways(false));
        let mut s = start(&f);
        s.nav_mut().prefs.avoid_highways = true;
        go(&mut s, "end cafe", "End Cafe");
        // Along the top instead, short of the motorway, and back down.
        s.drive_path(&[f.map.ll('s'), f.map.ll('m')], 12.0);
        s.wait(4.0);
        assert!(!uses(&s, |e| e.class == CLASS_MOTORWAY));
        assert!(meters(ends(&s).0, f.map.ll('m')) < 40.0, "replanned from the car");
    }
}

mod simulated_drive {
    use super::*;

    const MPH: f64 = 0.44704;

    /// A straight half kilometre, a corner, and on down 200 m.
    ///
    /// ```text
    /// a-----------------b
    ///                   |
    ///                   c
    /// ```
    fn corner(tags: &[(&str, &str)]) -> Fixture {
        let mut m = Map::grid(25.0, "a-------------------b\n\n\n\n\n\n\n\n                    c");
        let mut t = vec![("highway", "residential"), ("name", "Bend Road")];
        t.extend_from_slice(tags);
        m.way("abc", &t);
        Fixture::build(&m)
    }

    /// Driven from a standstill at `from` to `to`, a tenth of a second a
    /// frame: each frame's distance along and speed.
    fn driven(f: &Fixture, from: [f64; 2], to: [f64; 2]) -> Vec<(f64, f64)> {
        let mut s = sim(f, from);
        assert!(s.nav_mut().plan(from, Some(90.0), to));
        s.app.drive_from(0.0);
        let mut out = Vec::new();
        for _ in 0..3000 {
            s.frame();
            let d = s.app.drive.as_ref().expect("driving");
            out.push((d.along, d.speed));
            if d.parked() {
                break;
            }
        }
        assert!(s.app.drive.as_ref().unwrap().parked(), "it gets there and stops");
        out
    }

    /// A residential road with no posted limit, round a right-angled
    /// corner.
    /// The car gathers speed to 25 mph and keeps under it, slows to a
    /// walking pace's few times round the corner, and stops at the end.
    #[test]
    fn slows_for_the_corner() {
        let f = corner(&[]);
        let m = &f.map;
        let trace = driven(&f, m.between('a', 'b', 0.02), m.between('b', 'c', 0.9));
        let top = trace.iter().map(|t| t.1).fold(0.0, f64::max);
        assert!(top <= 25.0 * MPH + 0.01 && top > 24.0 * MPH, "top {:.1} mph", top / MPH);
        let corner = trace.iter().filter(|t| (480.0..520.0).contains(&t.0)).map(|t| t.1).fold(f64::INFINITY, f64::min);
        assert!(corner < 13.0 * MPH && corner > 5.0 * MPH, "the corner at {:.1} mph", corner / MPH);
        // Accelerating and braking as a driver does, not jumping, but for
        // coming to rest from a crawl.
        let jumps: Vec<&[(f64, f64)]> = trace.windows(2).filter(|w| (w[1].1 - w[0].1).abs() >= 0.6 && !(w[1].1 == 0.0 && w[0].1 < 1.0)).collect();
        assert!(jumps.is_empty(), "smooth: {jumps:?}");
    }

    /// Parked at the end with the trip not yet ended, a minute on.
    /// The car stays where it stopped, not pulling away to circle the end.
    #[test]
    fn stays_parked() {
        let f = corner(&[]);
        let m = &f.map;
        let (from, to) = (m.between('a', 'b', 0.02), m.between('b', 'c', 0.9));
        let mut s = sim(&f, from);
        assert!(s.nav_mut().plan(from, Some(90.0), to));
        s.app.drive_from(0.0);
        for _ in 0..3000 {
            s.frame();
            if s.app.drive.as_ref().unwrap().parked() {
                break;
            }
        }
        let stopped = s.moment().unwrap().at;
        for _ in 0..600 {
            s.frame();
        }
        let d = s.app.drive.as_ref().expect("still driving");
        assert!(d.parked(), "moving again at {:.1} m/s", d.speed);
        assert!(meters(s.moment().unwrap().at, stopped) < 0.01);
    }

    /// The same road posted at 40 mph.
    /// The car holds 40.
    #[test]
    fn holds_the_posted_limit() {
        let f = corner(&[("maxspeed", "40 mph")]);
        let m = &f.map;
        let trace = driven(&f, m.between('a', 'b', 0.02), m.between('b', 'c', 0.9));
        let top = trace.iter().map(|t| t.1).fold(0.0, f64::max);
        assert!((top - 40.0 * MPH).abs() < 0.3, "top {:.1} mph", top / MPH);
    }

    /// Driven from a standstill at `from` to `to`, 60 frames a second.
    fn moments(f: &Fixture, from: [f64; 2], heading: f64, to: [f64; 2]) -> Vec<Moment> {
        let mut s = Sim::with(f, Options { at: from, dt: 1.0 / 60.0, ..Default::default() });
        assert!(s.nav_mut().plan(from, Some(heading), to));
        s.app.drive_from(0.0);
        let mut out = Vec::new();
        for _ in 0..60 * 600 {
            s.frame();
            out.push(s.moment().expect("driving"));
            if s.app.drive.as_ref().unwrap().parked() {
                break;
            }
        }
        out
    }

    /// The corner driven at 60 frames a second, a right turn from a
    /// standstill to a standstill.
    /// The car keeps to the right lane, 1.5 m right of the line (within the
    /// sway drivers keep their lane with); takes the
    /// corner on a curve inside it, never crossing the line of the road it
    /// turns onto, and is back in its lane 40 m on. It pulls sideways and
    /// brakes no harder than drivers do in town, changes its acceleration
    /// gently, and its receiver's fixes read back stay within 3 m.
    #[test]
    fn turns_the_corner_as_a_car_does() {
        let f = corner(&[]);
        let m = &f.map;
        let trace = moments(&f, m.between('a', 'b', 0.02), 90.0, m.between('b', 'c', 0.9));
        let b = m.ll('b');
        let corner = meters(m.between('a', 'b', 0.02), b);
        let east = |x: &Moment| (x.at[0] - b[0]) * 111_320.0 * b[1].to_radians().cos();
        let north = |x: &Moment| (x.at[1] - b[1]) * 110_574.0;
        for x in trace.iter().filter(|x| (50.0..corner - 30.0).contains(&x.along)) {
            assert!((north(x) + 1.5).abs() < 0.2, "{:.2} m south of the line at {:.0} m", -north(x), x.along);
        }
        let close = trace.iter().map(|x| meters(x.at, b)).fold(f64::INFINITY, f64::min);
        assert!((2.5..7.0).contains(&close), "{close:.2} m from the corner");
        let after: Vec<&Moment> = trace.iter().filter(|x| x.along > corner && north(x) < -3.0).collect();
        let wide = after.iter().map(|x| east(x)).fold(f64::NEG_INFINITY, f64::max);
        assert!(wide < 0.0, "{wide:.2} m over the line");
        for x in after.iter().filter(|x| x.along > corner + 40.0) {
            assert!((east(x) + 1.5).abs() < 0.2, "{:.2} m west of the line at {:.0} m", -east(x), x.along);
        }
        let w = worst(&trace);
        assert!(w.pull.0 < 4.6 && w.acceleration.0 < 2.3 && w.braking.0 < 2.5 && w.jerk.0 < 3.0 && w.fix.0 < 3.0, "{w:?}");
    }

    /// A freeway of three lanes east, with a ramp off it to the right at
    /// `b`, 10° out at first and curving away to a road at `t`; and a
    /// ramp on from `u` joining it at `c`.
    ///
    /// ```text
    /// a--------------b----------------c------------------d
    ///                  r s        v
    ///                     t     u
    /// ```
    fn freeway() -> Fixture {
        let mut m = Map::grid(100.0, "a---------------b---------------c-------------------d");
        let b = m.ll('b');
        let c = m.ll('c');
        m.node('r', m.offset(b, 150.0, -26.0));
        m.node('s', m.offset(b, 280.0, -80.0));
        m.node('t', m.offset(b, 340.0, -200.0));
        m.node('w', m.offset(b, 340.0, -600.0));
        m.node('u', m.offset(c, -340.0, -200.0));
        m.node('v', m.offset(c, -150.0, -26.0));
        m.node('x', m.offset(c, -340.0, -600.0));
        let motorway = [("highway", "motorway"), ("oneway", "yes"), ("lanes", "3"), ("maxspeed", "70 mph"), ("ref", "I 96")];
        m.way("abcd", &motorway);
        m.tag('b', &[("highway", "motorway_junction"), ("ref", "148")]);
        m.way("brst", &[("highway", "motorway_link"), ("oneway", "yes"), ("lanes", "1")]);
        m.way("wt", &[("highway", "primary"), ("name", "Exit Road")]);
        m.way("xuvc", &[("highway", "motorway_link"), ("oneway", "yes"), ("lanes", "1")]);
        Fixture::build(&m)
    }

    /// Metres south of the freeway's line (right of it, going east).
    fn south(m: &Map, at: [f64; 2]) -> f64 {
        (m.ll('a')[1] - at[1]) * 110_574.0
    }

    /// How far `at` is from the line through the named nodes, m.
    fn off_line(m: &Map, names: &str, at: [f64; 2]) -> f64 {
        let k = 111_320.0 * at[1].to_radians().cos();
        let local = |p: [f64; 2]| [(p[0] - at[0]) * k, (p[1] - at[1]) * 110_574.0];
        let pts: Vec<[f64; 2]> = names.chars().map(|c| local(m.ll(c))).collect();
        pts.windows(2)
            .map(|w| {
                let (a, b) = (w[0], w[1]);
                let ab = [b[0] - a[0], b[1] - a[1]];
                let t = (-(a[0] * ab[0] + a[1] * ab[1]) / (ab[0] * ab[0] + ab[1] * ab[1])).clamp(0.0, 1.0);
                (a[0] + ab[0] * t).hypot(a[1] + ab[1] * t)
            })
            .fold(f64::INFINITY, f64::min)
    }

    /// The freeway driven from `a` off at exit 148, 60 frames a second.
    /// The car cruises in the middle lane; moves over to the right one, in
    /// one change of a few seconds, ahead of the exit; keeps to that lane
    /// until it eases off toward the ramp a second or so short of it, never
    /// closer to the freeway's line than its lane; then keeps to the ramp. It
    /// pulls sideways, brakes and changes its acceleration gently.
    #[test]
    fn takes_the_exit_from_its_lane() {
        let f = freeway();
        let m = &f.map;
        let from = m.between('a', 'b', 0.05);
        let trace = moments(&f, from, 90.0, m.ll('t'));
        let at_b = meters(from, m.ll('b'));
        let near = |lo: f64, hi: f64| trace.iter().filter(move |x| (at_b + lo..at_b + hi).contains(&x.along));
        assert!(near(-1000.0, -700.0).all(|x| south(m, x.at).abs() < 0.15), "in the middle lane");
        // From leaving the middle lane to being in the right one.
        let left = near(-700.0, 0.0).find(|x| south(m, x.at) > 0.2).expect("moves over").t;
        let took = near(-700.0, 0.0).find(|x| x.t > left && south(m, x.at) > 3.4).expect("moved over").t - left;
        assert!((2.5..6.0).contains(&took), "moving over took {took:.1} s");
        assert!(near(-300.0, -50.0).all(|x| (south(m, x.at) - 3.7).abs() < 0.3), "in the right lane");
        let inside = near(-300.0, 40.0).map(|x| south(m, x.at)).fold(f64::INFINITY, f64::min);
        assert!(inside > 3.4, "{inside:.2} m from the freeway's line");
        let ramp = near(60.0, 250.0).map(|x| off_line(m, "brst", x.at)).fold(0.0, f64::max);
        // Its bend, drawn as a corner, taken round.
        assert!(ramp < 3.0, "{ramp:.2} m off the ramp's line");
        let w = worst(&trace);
        assert!(w.pull.0 < 3.0 && w.braking.0 < 3.0 && w.jerk.0 < 3.0 && w.fix.0 < 3.0, "{w:?}");
    }

    /// On from the ramp at `x` to the freeway's end, 60 frames a second.
    /// The car keeps to the ramp until it has brought it into the right
    /// lane, easing into it past the merge, never further in; keeps to that
    /// lane a while (easing toward the next a moment before moving over, as
    /// drivers do), then moves over to the middle one.
    #[test]
    fn merges_into_the_right_lane() {
        let f = freeway();
        let m = &f.map;
        let trace = moments(&f, m.ll('x'), 0.0, m.ll('d'));
        // (Its exit two kilometres on: far enough not to keep to the right
        // lane for it.)
        let c = m.ll('c');
        let east = |x: &Moment| (x.at[0] - c[0]) * 111_320.0 * c[1].to_radians().cos();
        let joining: Vec<&Moment> = trace.iter().filter(|x| (-60.0..60.0).contains(&east(x))).collect();
        let inside = joining.iter().map(|x| south(m, x.at)).fold(f64::INFINITY, f64::min);
        assert!(inside > 3.2, "{inside:.2} m from the freeway's line");
        let ramp = trace.iter().filter(|x| east(x) < -60.0 && south(m, x.at) < 100.0).map(|x| off_line(m, "xuvc", x.at)).fold(0.0, f64::max);
        assert!(ramp < 3.0, "{ramp:.2} m off the ramp's line");
        assert!(trace.iter().filter(|x| (30.0..70.0).contains(&east(x))).all(|x| (south(m, x.at) - 3.7).abs() < 0.4), "kept to the right lane");
        assert!(trace.iter().filter(|x| (250.0..450.0).contains(&east(x))).all(|x| south(m, x.at).abs() < 0.3), "over in the middle lane");
        let w = worst(&trace);
        assert!(w.pull.0 < 3.0 && w.braking.0 < 3.0 && w.jerk.0 < 4.0 && w.fix.0 < 3.0, "{w:?}");
    }

    /// A primary road 3 km east, its middle kilometre in a tunnel, driven
    /// at 55 mph, its receiver's sentences written to a file.
    /// Out of the tunnel it reports satellite fixes; in it, dead-reckoned
    /// ones (RMC mode E, GGA quality 6, no satellites), drifting from the
    /// car by metres, not tens, and drawn back in after.
    #[test]
    fn dead_reckons_through_a_tunnel() {
        let mut m = Map::grid(500.0, "a-b-c-d");
        m.way("ab", &[("highway", "primary"), ("maxspeed", "55 mph")]);
        m.way("bc", &[("highway", "primary"), ("maxspeed", "55 mph"), ("tunnel", "yes"), ("layer", "-1")]);
        m.way("cd", &[("highway", "primary"), ("maxspeed", "55 mph")]);
        let f = Fixture::build(&m);
        let log = std::env::temp_dir().join(format!("annaiki-tunnel-{}.nmea", std::process::id()));
        let mut s = Sim::with(&f, Options { at: m.ll('a'), dt: 1.0 / 30.0, ..Default::default() });
        assert!(s.nav_mut().plan(m.ll('a'), Some(90.0), m.ll('d')));
        s.app.nmea.push(annaiki::nmea::Feed::write(&log));
        s.app.drive_from(0.0);
        let (b, c) = (1000.0, 2000.0);
        let (mut dark, mut after) = (0.0f64, 0.0f64);
        while !s.app.drive.as_ref().unwrap().parked() && s.t < 600.0 {
            s.frame();
            let x = s.moment().unwrap();
            let off = x.shown.map_or(0.0, |p| meters(p.0, x.at));
            if (b..c).contains(&x.along) {
                dark = dark.max(off);
            } else if x.along > c + 600.0 {
                after = after.max(off);
            }
        }
        std::thread::sleep(std::time::Duration::from_millis(200));
        let text = std::fs::read_to_string(&log).unwrap();
        let _ = std::fs::remove_file(&log);
        let rmc: Vec<&str> = text.lines().filter(|l| l.starts_with("$GNRMC")).collect();
        let estimated = rmc.iter().filter(|l| l.split('*').next().unwrap().ends_with(",E")).count();
        // About 40 s in the tunnel, ten solutions a second.
        assert!((300..500).contains(&estimated), "{estimated} of {} dead reckoned", rmc.len());
        assert!(text.lines().any(|l| l.starts_with("$GNGGA") && l.contains(",6,00,")));
        assert!((1.0..15.0).contains(&dark), "{dark:.1} m off in the tunnel");
        assert!(after < 3.5, "{after:.1} m off after");
    }

    /// A stop sign before a side road.
    ///
    /// ```text
    /// a---------------s-b---------------c
    ///                   |
    ///                   d
    /// ```
    /// The car comes to a stop at the junction, waits, and goes on.
    #[test]
    fn stops_at_a_stop_sign() {
        let mut m = Map::grid(25.0, "a---------------s-b---------------c\n\n\n\n                  d");
        m.way("asbc", &[("highway", "residential"), ("name", "Main Street")]);
        m.way("bd", &[("highway", "residential"), ("name", "Side Street")]);
        m.tag('s', &[("highway", "stop"), ("direction", "forward")]);
        let f = Fixture::build(&m);
        let trace = driven(&f, m.between('a', 's', 0.02), m.between('b', 'c', 0.9));
        let stopped: Vec<f64> = trace.iter().filter(|t| t.1 == 0.0).map(|t| t.0).collect();
        let at_b = stopped.iter().filter(|&&a| (430.0..452.0).contains(&a)).count();
        assert!(at_b >= 10, "stopped a second or more at the junction: {stopped:?}");
        assert!(trace.iter().any(|t| t.0 > 600.0 && t.1 > 20.0 * MPH), "on again");
    }

    /// Drives along a road drawn straight but wandering, node by node,
    /// half a metre either side: a residential street, slowly, and a
    /// freeway with a 4° kink, at 70 mph. Each frame's car heading and
    /// view heading, degrees, from the moment the car's under way.
    fn headings(highway: &str, kink: bool) -> Vec<(f64, f64, f64)> {
        let names = "abcdefghijklmnopqrstuvwxyz";
        let mut m = Map::grid(20.0, names);
        for (i, c) in names.chars().enumerate() {
            m.nudge(c, 0.0, if i % 2 == 0 { 0.5 } else { -0.5 });
            if kink && i > 13 {
                m.nudge(c, 0.0, -((i - 13) as f64) * 20.0 * 4f64.to_radians().tan());
            }
        }
        let tags: &[(&str, &str)] = if highway == "motorway" { &[("highway", "motorway"), ("maxspeed", "70 mph")] } else { &[("highway", highway)] };
        m.way(names, tags);
        let f = Fixture::build(&m);
        let (from, to) = (m.between('a', 'b', 0.1), m.between('y', 'z', 0.9));
        let mut s = sim(&f, from);
        assert!(s.nav_mut().plan(from, Some(90.0), to));
        s.app.drive_from(0.0);
        if highway == "motorway" {
            s.app.cruise();
        }
        let mut out = Vec::new();
        while !s.app.drive.as_ref().unwrap().parked() && out.len() < 2000 {
            s.frame();
            let d = s.app.drive.as_ref().unwrap();
            out.push((d.along, d.heading(), s.app.camera.heading().to_degrees().rem_euclid(360.0)));
        }
        out
    }

    /// A residential street drawn wandering, driven slowly.
    /// The car and the view keep to the road's way within a degree; the
    /// view barely moves frame to frame.
    #[test]
    fn steady_on_a_wandering_street() {
        let trace = headings("residential", false);
        let steady: Vec<&(f64, f64, f64)> = trace.iter().filter(|t| t.0 > 40.0 && t.0 < 440.0).collect();
        let off = |h: f64| ((h - 90.0 + 540.0).rem_euclid(360.0) - 180.0).abs();
        let (car, view) = steady.iter().fold((0.0f64, 0.0f64), |a, t| (a.0.max(off(t.1)), a.1.max(off(t.2))));
        assert!(car < 1.0 && view < 0.6, "car within {car:.2}°, view {view:.2}°");
        let step = steady.windows(2).map(|w| off(w[1].2 - w[0].2 + 90.0)).fold(0.0, f64::max);
        assert!(step < 0.1, "the view turns {step:.3}° in a frame");
    }

    /// A freeway with a 4° kink in its drawing, at 70 mph.
    /// The view turns through it gently, never faster than 6° a second.
    #[test]
    fn eases_through_a_freeway_kink() {
        let trace = headings("motorway", true);
        let rate = trace.windows(2).map(|w| ((w[1].2 - w[0].2 + 540.0).rem_euclid(360.0) - 180.0).abs() / 0.1).fold(0.0, f64::max);
        assert!(rate < 6.0, "the view turns at up to {rate:.1}°/s");
        let last = trace.last().unwrap();
        assert!((((last.2 - (90.0 + 4.0)) + 540.0).rem_euclid(360.0) - 180.0).abs() < 2.5, "it comes round: {last:?}");
    }

    /// Going somewhere else instead, a few seconds into driving to Bean
    /// There.
    /// The card shows the route there from the car over the trip faded;
    /// once chosen, the car carries on from where it is, at its speed.
    #[test]
    fn go_instead_carries_on_from_the_car() {
        let f = Fixture::build(&town());
        let mut s = sim(&f, f.map.ll('a'));
        go(&mut s, "bean", "Bean There");
        s.key(keys::D);
        s.run(6.0);
        find(&mut s, "pump", "Pump N Go");
        let line = s.app.iface.proposed().expect("the route to it").to_vec();
        let car = s.app.car(None).unwrap().0;
        assert!(meters(line[0], car) < 30.0, "from the car: {} m", meters(line[0], car));
        assert!(!s.app.following, "the map shows the way there");
        let (before, speed) = (s.app.car(None).unwrap().0, s.app.drive.as_ref().unwrap().speed);
        s.click(Id::Secondary);
        let after = s.app.car(None).unwrap().0;
        assert!(s.app.driving());
        assert_eq!(leg_names(&s), ["Pump N Go"]);
        assert!(meters(before, after) < speed * 0.3 + 1.0, "no jump: {} m", meters(before, after));
        assert!((s.app.drive.as_ref().unwrap().speed - speed).abs() < 1.0);
        assert!(s.app.iface.proposed().is_none());
    }

    /// D held long enough to repeat, as when the frame it starts the drive
    /// in runs long: the drive starts, and only a second press stops it.
    #[test]
    fn held_d_starts_once() {
        let f = Fixture::build(&town());
        let mut s = sim(&f, f.map.ll('a'));
        go(&mut s, "bean", "Bean There");
        s.send(annaiki::input::Input::Key { key: keys::D, pressed: true });
        s.frame();
        for _ in 0..3 {
            s.send(annaiki::input::Input::Key { key: keys::D, pressed: true });
            s.frame();
        }
        s.send(annaiki::input::Input::Key { key: keys::D, pressed: false });
        s.frame();
        assert!(s.app.driving(), "repeats don't stop it");
        s.key(keys::D);
        assert!(!s.app.driving(), "pressed again, it stops");
    }
}
