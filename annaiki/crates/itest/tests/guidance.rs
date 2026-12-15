//! Guidance: the steps a route gives, how far ahead each is announced, the
//! lanes for it, and the freeway exits listed along the way or ahead of the
//! car on a freeway.

use annaiki::exits::ExitIndex;
use annaiki::nav::Nav;
use annaiki_format::exits::*;
use annaiki_format::signs::{Route as Shield, SHIELD_INTERSTATE, SHIELD_ON_KINGS, SHIELD_STATE, SHIELD_US, metric};
use annaiki_itest::fixture::Fixture;
use annaiki_itest::map::Map;
use annaiki_itest::pbf::Kind as Member;
use annaiki_itest::sim::Sim;
use annaiki_route::guidance::*;
use std::sync::LazyLock;

fn plan(f: &Fixture, from: [f64; 2], heading: Option<f64>, to: [f64; 2]) -> Nav {
    let mut n = f.nav();
    assert!(n.plan(from, heading, to), "no route");
    n
}

fn steps(n: &Nav) -> Vec<Step> {
    n.route.as_ref().unwrap().steps.clone()
}

fn kinds(n: &Nav) -> Vec<Kind> {
    steps(n).iter().map(|s| s.kind).collect()
}

fn describe(f: &Fixture, s: &Step) -> String {
    Guide::new(f.routing()).describe(s)
}

fn shields(s: &Step) -> Vec<String> {
    s.routes.iter().map(|r| format!("{}{}", r.kind as char, r.number)).collect()
}

fn feet(ft: f64) -> f64 {
    ft * 0.3048
}

const MILE: f64 = 1609.344;

/// Eight arms 200 m (and 283 m on the diagonals) from a junction, each a
/// residential street of its own.
static STAR: LazyLock<Fixture> = LazyLock::new(|| {
    let mut m = Map::grid(
        50.0,
        "
        p   n   q



        w   c   e



        r   s   t
        ",
    );
    for (arm, name) in [('n', "North"), ('q', "Northeast"), ('e', "East"), ('t', "Southeast"), ('s', "South"), ('r', "Southwest"), ('w', "West"), ('p', "Northwest")] {
        m.way(&format!("c{arm}"), &[("highway", "residential"), ("name", &format!("{name} Street"))]);
    }
    Fixture::build(&m)
});

/// From the south arm, heading north, to the middle of `arm`.
fn star_to(arm: char) -> Nav {
    let m = &STAR.map;
    plan(&STAR, m.between('s', 'c', 0.3), Some(0.0), m.between('c', arm, 0.6))
}

/// A road splitting about 22° each way, with a middle branch when `three`.
fn fork(three: bool) -> Fixture {
    let mut m = Map::grid(
        40.0,
        "
        l   n   r









            c




            s
        ",
    );
    m.way("sc", &[("highway", "secondary"), ("name", "Trunk Road")]);
    m.way("cl", &[("highway", "secondary"), ("name", "Left Road")]);
    m.way("cr", &[("highway", "secondary"), ("name", "Right Road")]);
    if three {
        m.way("cn", &[("highway", "secondary"), ("name", "Middle Road")]);
    }
    Fixture::build(&m)
}

static FORK2: LazyLock<Fixture> = LazyLock::new(|| fork(false));
static FORK3: LazyLock<Fixture> = LazyLock::new(|| fork(true));

fn fork_to(f: &Fixture, arm: char) -> Nav {
    plan(f, f.map.between('s', 'c', 0.3), Some(0.0), f.map.between('c', arm, 0.6))
}

/// An eastbound Interstate, 1 km between nodes, with three exits: a left
/// one at c signed by route only, 104A at e to Main Street (M 43), and 106
/// at g whose junction carries the destinations.
static FREEWAY: LazyLock<Fixture> = LazyLock::new(|| {
    let mut m = Map::grid(
        500.0,
        "
             k   j
        a b c d e f g h
             y   x w v
                     u
        ",
    );
    m.way("abcdefgh", &[("highway", "motorway"), ("ref", "I 96")]);
    m.way("ck", &[("highway", "motorway_link"), ("destination:ref", "M 21")]);
    m.way("kj", &[("highway", "residential"), ("name", "Lake Road")]);
    m.tag('e', &[("highway", "motorway_junction"), ("ref", "104A")]);
    m.way("ex", &[("highway", "motorway_link"), ("destination", "Lansing;Grand Ledge")]);
    m.way("yxw", &[("highway", "primary"), ("ref", "M 43"), ("name", "Main Street")]);
    m.tag('g', &[("highway", "motorway_junction"), ("ref", "106"), ("exit_to", "Second Street;Downtown")]);
    m.way("gv", &[("highway", "motorway_link")]);
    m.way("vu", &[("highway", "residential"), ("name", "Second Street")]);
    Fixture::build(&m)
});

fn freeway_to(to: [f64; 2]) -> Nav {
    let m = &FREEWAY.map;
    plan(&FREEWAY, m.between('a', 'b', 0.5), Some(90.0), to)
}

/// The step that leaves the freeway.
fn exit_step(n: &Nav) -> Step {
    steps(n).into_iter().find(|s| matches!(s.kind, Kind::Exit(_))).expect("an exit step")
}

/// I 96 east, with I 69 south off it at exit 101 and exit 70 off I 69 to
/// Saginaw Highway.
static INTERCHANGE: LazyLock<Fixture> = LazyLock::new(|| {
    let mut m = Map::grid(
        500.0,
        "
        a b c d e f g h
               k

               l

               m
             y
               n
             z
               o
        ",
    );
    m.way("abcdefgh", &[("highway", "motorway"), ("ref", "I 96")]);
    m.tag('d', &[("highway", "motorway_junction"), ("ref", "101")]);
    m.way("dk", &[("highway", "motorway_link"), ("destination:ref", "I 69 South")]);
    m.way("klmno", &[("highway", "motorway"), ("ref", "I 69")]);
    m.tag('m', &[("highway", "motorway_junction"), ("ref", "70")]);
    m.way("my", &[("highway", "motorway_link")]);
    m.way("yz", &[("highway", "primary"), ("name", "Saginaw Highway")]);
    Fixture::build(&m)
});

/// A two-way street with side streets at b and c, so b–c is a stretch of
/// its own; places to arrive at are beside b–c.
fn arrival_map(origin: [f64; 2]) -> Map {
    let mut m = Map::grid_at(
        origin,
        100.0,
        "
            d       f
        a   b   c   e
        ",
    );
    m.way("abce", &[("highway", "residential"), ("name", "Elm Street")]);
    m.way("bd", &[("highway", "residential"), ("name", "Side Street")]);
    m.way("cf", &[("highway", "residential"), ("name", "Far Street")]);
    m
}

static ARRIVAL: LazyLock<Fixture> = LazyLock::new(|| Fixture::build(&arrival_map(Map::ORIGIN)));

/// Great Britain: traffic keeps left.
const UK: [f64; 2] = [-1.50, 52.50];

/// A roundabout with four arms; `clockwise` as it's driven where traffic
/// keeps left.
fn roundabout(origin: [f64; 2], clockwise: bool) -> Fixture {
    let mut m = Map::grid_at(
        origin,
        30.0,
        "
            n

            b

        w a   c e

            d

            s
        ",
    );
    m.way(if clockwise { "dabcd" } else { "dcbad" }, &[("highway", "tertiary"), ("junction", "roundabout")]);
    m.way("sd", &[("highway", "tertiary"), ("name", "South Road"), ("turn:lanes:forward", "left;through|through;right")]);
    m.way("ce", &[("highway", "tertiary"), ("name", "East Road")]);
    m.way("bn", &[("highway", "tertiary"), ("name", "North Road")]);
    m.way("aw", &[("highway", "tertiary"), ("name", "West Road")]);
    Fixture::build(&m)
}

static ROUNDABOUT: LazyLock<Fixture> = LazyLock::new(|| roundabout(Map::ORIGIN, false));
static ROUNDABOUT_UK: LazyLock<Fixture> = LazyLock::new(|| roundabout(UK, true));

/// From the south arm into the roundabout, out to the middle of an arm.
fn round_to(f: &Fixture, arm: char) -> Nav {
    let m = &f.map;
    let at = match arm {
        'e' => m.between('c', 'e', 0.6),
        'n' => m.between('b', 'n', 0.6),
        _ => m.between('a', 'w', 0.6),
    };
    plan(f, m.between('s', 'd', 0.3), Some(0.0), at)
}

/// I 94 east with exits that serve areas, as tile archive and routing file:
/// a mapped rest area at b, a parking area found by its ramps alone at d,
/// exit 112 to Ford Road at f, and at h an interchange with US 26 by a
/// rest area. US 12 runs with I 94 all the way; I 96 runs alongside 30 m
/// north.
fn areas_map() -> Map {
    let mut m = Map::grid(
        500.0,
        "
        a b c d e f g h i j
           p   q   r   s
                         t
        ",
    );
    let i94 = m.way("abcdefghij", &[("highway", "motorway")]);
    m.relation(&[(Member::Way, i94, "")], &[("type", "route"), ("route", "road"), ("network", "US:I"), ("ref", "94")]);
    m.relation(&[(Member::Way, i94, "")], &[("type", "route"), ("route", "road"), ("network", "US:US"), ("ref", "12")]);
    m.way("bp", &[("highway", "motorway_link")]);
    m.way("pc", &[("highway", "motorway_link")]);
    let p = m.ll('p');
    m.area(p, 300.0, 300.0, &[("highway", "rest_area"), ("name", "Grayling Rest Area")]);
    m.way("dq", &[("highway", "motorway_link")]);
    m.way("qe", &[("highway", "motorway_link")]);
    m.tag('f', &[("highway", "motorway_junction"), ("ref", "112")]);
    m.way("fr", &[("highway", "motorway_link")]);
    let r = m.ll('r');
    m.node('F', m.offset(r, -400.0, 0.0));
    m.node('G', m.offset(r, 400.0, 0.0));
    m.way("FrG", &[("highway", "primary"), ("name", "Ford Road")]);
    m.way("hs", &[("highway", "motorway_link")]);
    m.way("st", &[("highway", "residential"), ("name", "Dwyer Road"), ("ref", "US 26")]);
    let s = m.ll('s');
    m.area(s, 300.0, 300.0, &[("highway", "rest_area"), ("name", "Dwyer Junction Rest Area")]);
    let (a, j) = (m.ll('a'), m.ll('j'));
    m.way_at(&[m.offset(a, 0.0, 30.0), m.offset(j, 0.0, 30.0)], &[("highway", "motorway"), ("ref", "I 96")]);
    m
}

static AREAS: LazyLock<Option<Fixture>> = LazyLock::new(|| Fixture::build_with_tiles(&areas_map()));

/// The tile fixture, or None (said) where this machine can't build tiles.
fn areas() -> Option<&'static Fixture> {
    let f = AREAS.as_ref();
    if f.is_none() {
        eprintln!("skipped: no tile assets");
    }
    f
}

fn exit_index(f: &Fixture) -> ExitIndex {
    ExitIndex::load(&f.archive().unwrap())
}

/// The corridor named like "I94 E".
fn corridor(ix: &ExitIndex, name: &str) -> u32 {
    ix.find(name).unwrap_or_else(|| panic!("no corridor {name}"))
}

/// Exits listed on a routing file's corridor named like "I94 E": kind,
/// text, number.
fn listed(f: &Fixture, name: &str) -> Vec<(u8, String, String, u8, String)> {
    let g = f.routing();
    let s = |o: u32| string(g.exit_strings, o).to_owned();
    let c = g
        .corridors
        .iter()
        .find(|c| format!("{}{} {}", c.kind as char, s(c.number), c.direction as char) == name)
        .unwrap_or_else(|| panic!("no corridor {name}"));
    g.exits[c.exits[0] as usize..c.exits[1] as usize].iter().map(|e| (e.kind, s(e.text), s(e.number), e.area, s(e.area_name))).collect()
}

mod direction {
    use super::*;

    /// Angles either side of each band's edge.
    /// Under 20° is straight on, then slight to 60°, a turn to 120°, sharp
    /// to 170°, and a U-turn beyond.
    #[test]
    fn bands() {
        for (a, d) in [
            (0.0, Direction::Straight),
            (19.9, Direction::Straight),
            (20.0, Direction::SlightRight),
            (59.9, Direction::SlightRight),
            (60.0, Direction::Right),
            (119.9, Direction::Right),
            (120.0, Direction::SharpRight),
            (169.9, Direction::SharpRight),
            (170.0, Direction::UTurn),
            (180.0, Direction::UTurn),
        ] {
            assert_eq!(Direction::of(a), d, "{a}°");
        }
    }

    /// Negative angles, to the left.
    /// Each band mirrors its right-hand one.
    #[test]
    fn left_mirrors_right() {
        for (a, d) in [(-19.9, Direction::Straight), (-20.0, Direction::SlightLeft), (-60.0, Direction::Left), (-120.0, Direction::SharpLeft), (-175.0, Direction::UTurn)] {
            assert_eq!(Direction::of(a), d, "{a}°");
        }
    }

    /// Each direction in words.
    /// The words an instruction uses.
    #[test]
    fn words() {
        let all = [
            (Direction::Straight, "straight"),
            (Direction::SlightLeft, "slight left"),
            (Direction::Left, "left"),
            (Direction::SharpLeft, "sharp left"),
            (Direction::SlightRight, "slight right"),
            (Direction::Right, "right"),
            (Direction::SharpRight, "sharp right"),
            (Direction::UTurn, "U-turn"),
        ];
        for (d, w) in all {
            assert_eq!(d.words(), w);
        }
    }
}

/// Which way a route is signed, where the trip runs across its number's
/// way: I-496, an east–west number, runs north a while with US 127.
mod signed_directions {
    use super::*;

    /// I-496 from a north with US 127 to c, then west alone to w; exit 9 at
    /// b off the stretch north.
    /// Driven north there, I-496 is signed West, as its corridor runs,
    /// though the road heads a little east of north; US 127 North.
    #[test]
    fn by_the_corridor_driven() {
        let mut m = Map::grid_at(
            [-84.50, 42.68],
            1000.0,
            "
            w   v   c   n
                    x
                    b   e
                    a
            ",
        );
        let ab = m.way("abxc", &[("highway", "motorway"), ("oneway", "yes"), ("ref", "I 496;US 127")]);
        let cw = m.way("cvw", &[("highway", "motorway"), ("oneway", "yes"), ("ref", "I 496")]);
        let cn = m.way("cn", &[("highway", "motorway"), ("oneway", "yes"), ("ref", "US 127")]);
        m.relation(&[(Member::Way, ab, ""), (Member::Way, cw, "")], &[("type", "route"), ("route", "road"), ("network", "US:I"), ("ref", "496")]);
        m.relation(&[(Member::Way, ab, ""), (Member::Way, cn, "")], &[("type", "route"), ("route", "road"), ("network", "US:US"), ("ref", "127")]);
        m.tag('b', &[("highway", "motorway_junction"), ("ref", "9")]);
        m.way("be", &[("highway", "motorway_link"), ("oneway", "yes"), ("destination", "Trowbridge Road")]);
        m.way("ex", &[("highway", "motorway_link"), ("oneway", "yes")]);
        let f = Fixture::build(&m);
        let mut n = f.nav();
        assert!(n.plan(m.between('a', 'b', 0.2), Some(0.0), m.between('v', 'w', 0.5)), "no route");
        let along = 1000.0;
        let i496 = Shield { kind: SHIELD_INTERSTATE, number: "496".into(), county: String::new(), direction: 0 };
        let us127 = Shield { kind: SHIELD_US, number: "127".into(), county: String::new(), direction: 0 };
        assert_eq!(n.signed_direction(&i496, 3.0, along) as char, 'W');
        assert_eq!(n.signed_direction(&us127, 3.0, along) as char, 'N');
    }

    /// Onto a ramp up to US 127 north, from a road crossing beneath.
    /// The ramp's step is signed for US 127 North, the freeway's way where
    /// the ramp joins it, as the trailblazer at its foot says.
    #[test]
    fn a_ramp_by_the_freeway_it_joins() {
        let mut m = Map::grid_at(
            [-84.52, 42.95],
            500.0,
            "
                      n
                      c
            r   s   t b   u
                      a
            ",
        );
        let us = m.way("abcn", &[("highway", "motorway"), ("oneway", "yes"), ("ref", "US 127")]);
        m.relation(&[(Member::Way, us, "")], &[("type", "route"), ("route", "road"), ("network", "US:US"), ("ref", "127")]);
        m.way("rstu", &[("highway", "secondary"), ("name", "State Road")]);
        m.way("tb", &[("highway", "motorway_link"), ("oneway", "yes")]);
        let f = Fixture::build(&m);
        let mut n = f.nav();
        assert!(n.plan(m.between('r', 's', 0.2), Some(90.0), m.between('c', 'n', 0.5)), "no route");
        let steps = n.route.as_ref().unwrap().steps.clone();
        let onto = steps.iter().find(|s| s.routes.iter().any(|r| r.number == "127") && !matches!(s.kind, Kind::Arrive(_))).expect("a step onto the ramp");
        assert_eq!(n.step_directions(onto), [b'N'], "{:?}", onto.kind);
    }
}

/// A road with a centre turn lane (`lanes:both_ways`, `turn:lanes:both_ways
/// =left`), its own lanes `||right`, and a ramp off to the right at c.
mod centre_lane {
    use super::*;

    fn lanes_at(with_left: bool) -> Vec<Lane> {
        let mut m = Map::grid(
            200.0,
            "
                    n
            a   b   c   d
                    s
            ",
        );
        m.way("abc", &[("highway", "primary"), ("ref", "M 21"), ("lanes", "6"), ("lanes:forward", "3"), ("lanes:backward", "2"), ("lanes:both_ways", "1"),
            ("turn:lanes:both_ways", "left"), ("turn:lanes:forward", "||right")]);
        m.way("cd", &[("highway", "primary"), ("ref", "M 21")]);
        m.way("cs", &[("highway", "motorway_link"), ("oneway", "yes")]);
        if with_left {
            m.way("cn", &[("highway", "residential"), ("name", "North Street")]);
        }
        let f = Fixture::build(&m);
        let n = plan(&f, m.between('a', 'b', 0.2), Some(90.0), m.between('c', 's', 0.8));
        steps(&n).into_iter().find(|s| matches!(s.kind, Kind::Turn(_))).expect("a turn").lanes
    }

    /// No turn left there: the centre lane is no lane of this junction.
    /// Three lanes, the right one lit.
    #[test]
    fn left_out_with_no_left_turn() {
        let lanes = lanes_at(false);
        assert_eq!(lanes.iter().map(Lane::valid).collect::<Vec<_>>(), [false, false, true], "{}", lanes_text(&lanes));
    }

    /// A street off to the left: the centre lane is the one for it.
    /// Four lanes, the centre lane first.
    #[test]
    fn kept_with_a_left_turn() {
        let lanes = lanes_at(true);
        assert_eq!(lanes.len(), 4, "{}", lanes_text(&lanes));
        assert!(lanes[0].arrows & LANE_LEFT != 0);
    }
}

/// A ramp's end, its lanes signed each a way (`destination:lanes`), onto a
/// road that says nothing of where it goes.
mod ramp_end_signs {
    use super::*;

    fn turn_to(end: char) -> Step {
        let mut m = Map::grid(
            200.0,
            "
            w   t   e
                r
                s
            ",
        );
        m.way("sr", &[("highway", "motorway_link"), ("oneway", "yes")]);
        m.way("rt", &[("highway", "motorway_link"), ("oneway", "yes"), ("lanes", "2"), ("turn:lanes", "left|right"), ("destination:lanes", "St Johns|Ovid;Owosso")]);
        m.way("wte", &[("highway", "primary"), ("ref", "M 21")]);
        let f = Fixture::build(&m);
        let n = plan(&f, m.between('s', 'r', 0.2), Some(0.0), m.between('t', end, 0.8));
        steps(&n).into_iter().find(|s| matches!(s.kind, Kind::Turn(_))).expect("a turn")
    }

    /// Left and right off the ramp's end.
    /// Each toward what its lane is signed for.
    #[test]
    fn each_way_toward_its_lane() {
        assert_eq!(turn_to('w').destination, "St Johns");
        assert_eq!(turn_to('e').destination, "Ovid / Owosso");
    }
}

/// A junction's lanes signed by kind of legend, as guide signs set each
/// apart: a route and its direction, a street, places.
mod lane_legends {
    use super::*;

    /// From `from` to `to` across t: n's stem signed by route and street,
    /// the route's approaches by place.
    fn turn(from: char, to: char) -> Step {
        let mut m = Map::grid(
            200.0,
            "
                n
            w   t   e
            ",
        );
        m.way("nt", &[("highway", "secondary"), ("name", "Lake Street"), ("lanes", "3"), ("lanes:forward", "2"), ("lanes:backward", "1"),
            ("turn:lanes:forward", "left|right"), ("destination:ref:lanes:forward", "AK 1 North|AK 1 South"),
            ("destination:street:lanes:forward", "Sterling Highway|Sterling Highway")]);
        m.way("wt", &[("highway", "primary"), ("ref", "AK 1"), ("name", "Homer Bypass Road"), ("lanes", "3"), ("lanes:forward", "2"), ("lanes:backward", "1"),
            ("turn:lanes:forward", "left|"), ("destination:lanes:forward", "Business District|Homer Spit")]);
        m.way("te", &[("highway", "primary"), ("ref", "AK 1"), ("name", "Lake Street")]);
        let f = Fixture::build(&m);
        let n = plan(&f, m.between(from, 't', 0.2), None, m.between('t', to, 0.8));
        steps(&n).into_iter().find(|s| matches!(s.kind, Kind::Turn(_))).expect("a turn")
    }

    /// Off the stem each way: AK 1 North and South, on Sterling Highway.
    /// The direction on the route's marker, the street for the road.
    #[test]
    fn route_direction_and_street() {
        for (to, direction) in [('e', b'N'), ('w', b'S')] {
            let s = turn('n', to);
            assert_eq!((s.street.as_str(), s.destination.as_str()), ("Sterling Highway", ""));
            assert_eq!(s.routes.iter().map(|r| r.direction).collect::<Vec<_>>(), [direction], "toward {to}");
        }
    }

    /// Left off AK 1 onto the stem: toward the place its lane is signed
    /// for, on the road by its own name.
    #[test]
    fn places_apart_from_the_road() {
        let s = turn('w', 'n');
        assert_eq!((s.name.as_str(), s.street.as_str(), s.destination.as_str()), ("Lake Street", "", "Business District"));
    }
}

/// A freeway's lanes before an exit, by count alone.
mod lanes_by_count {
    use super::*;

    /// Two lanes, then `here` lanes from b to the exit at c, two on and a
    /// one-lane ramp; none marked.
    fn exit_lanes(back: usize, here: &str) -> Vec<Lane> {
        let mut m = Map::grid(
            300.0,
            "
            a b c d
                  e
            ",
        );
        m.way("ab", &[("highway", "motorway"), ("oneway", "yes"), ("ref", "I 96"), ("lanes", if back == 2 { "2" } else { "3" })]);
        m.way("bc", &[("highway", "motorway"), ("oneway", "yes"), ("ref", "I 96"), ("lanes", here)]);
        m.way("cd", &[("highway", "motorway"), ("oneway", "yes"), ("ref", "I 96"), ("lanes", "2")]);
        m.tag('c', &[("highway", "motorway_junction"), ("ref", "86")]);
        m.way("ce", &[("highway", "motorway_link"), ("oneway", "yes"), ("lanes", "1"), ("destination", "Round Lake Road")]);
        let f = Fixture::build(&m);
        exit_step(&plan(&f, m.between('a', 'b', 0.2), Some(90.0), m.ll('e'))).lanes
    }

    /// A lane added before the exit, the freeway losing it past.
    /// Its outer lane is the exit's.
    #[test]
    fn an_added_lane_exits() {
        let lanes = exit_lanes(2, "3");
        assert_eq!(lanes.iter().map(Lane::valid).collect::<Vec<_>>(), [false, false, true], "{}", lanes_text(&lanes));
    }

    /// Three lanes all along, two past the exit: maybe an exit only lane,
    /// maybe a count mapped wrong; and the same count all through.
    /// Nothing said of lanes either way.
    #[test]
    fn otherwise_none() {
        assert!(exit_lanes(3, "3").is_empty());
        assert!(exit_lanes(2, "2").is_empty());
    }
}

mod turns {
    use super::*;

    /// Right and left at a crossroads.
    /// A step at the junction, 140 m in, turning 90° onto the road taken.
    #[test]
    fn right_angles() {
        let n = star_to('e');
        let s = &steps(&n)[1];
        assert_eq!(s.kind, Kind::Turn(Direction::Right));
        assert!((s.at - 140.0).abs() < 1.0, "at {}", s.at);
        assert!((s.turn - 90.0).abs() < 1.0);
        assert_eq!(s.name, "East Street");
        assert_eq!(describe(&STAR, s), "Turn right onto East Street");
        let s = &steps(&star_to('w'))[1];
        assert_eq!(s.kind, Kind::Turn(Direction::Left));
        assert!((s.turn + 90.0).abs() < 1.0);
        assert_eq!(describe(&STAR, s), "Turn left onto West Street");
    }

    /// Onto the diagonals ahead, 45° off.
    /// Slight right and slight left.
    #[test]
    fn slight() {
        let s = &steps(&star_to('q'))[1];
        assert_eq!(s.kind, Kind::Turn(Direction::SlightRight));
        assert_eq!(describe(&STAR, s), "Turn slight right onto Northeast Street");
        let s = &steps(&star_to('p'))[1];
        assert_eq!(s.kind, Kind::Turn(Direction::SlightLeft));
        assert!((s.turn + 45.0).abs() < 1.0);
    }

    /// Onto the diagonals behind, 135° round.
    /// Sharp right and sharp left.
    #[test]
    fn sharp() {
        let s = &steps(&star_to('t'))[1];
        assert_eq!(s.kind, Kind::Turn(Direction::SharpRight));
        assert!((s.turn - 135.0).abs() < 1.0);
        let s = &steps(&star_to('r'))[1];
        assert_eq!(s.kind, Kind::Turn(Direction::SharpLeft));
        assert_eq!(describe(&STAR, s), "Turn sharp left onto Southwest Street");
    }

    /// Straight across a junction the other roads turn off from.
    /// No step: depart, then arrive.
    #[test]
    fn straight_on_is_no_step() {
        assert_eq!(kinds(&star_to('n')), vec![Kind::Depart, Kind::Arrive(None)]);
    }

    /// The first step.
    /// It names the road and the way it heads.
    #[test]
    fn depart() {
        let s = &steps(&star_to('e'))[0];
        assert_eq!(s.kind, Kind::Depart);
        assert_eq!(s.at, 0.0);
        assert_eq!(describe(&STAR, s), "Head north on South Street");
    }

    /// A turn's step and the route's line.
    /// The step leaves on the heading of the road taken, and the route
    /// arrives the arm's length on.
    #[test]
    fn bearing_and_length() {
        let n = star_to('e');
        let s = &steps(&n)[1];
        assert!((s.bearing - 90.0).abs() < 2.0, "bearing {}", s.bearing);
        let last = steps(&n).last().unwrap().at;
        assert!((last - (140.0 + 120.0)).abs() < 1.0, "arrive at {last}");
    }
}

mod forks {
    use super::*;

    /// A road splitting in two, taking the left branch.
    /// Keep left, onto the branch's name.
    #[test]
    fn keep_left() {
        let s = &steps(&fork_to(&FORK2, 'l'))[1];
        assert_eq!(s.kind, Kind::Keep(true));
        assert!((s.at - 140.0).abs() < 1.0);
        assert_eq!(describe(&FORK2, s), "Keep left onto Left Road");
    }

    /// The same split, taking the right branch.
    /// Keep right.
    #[test]
    fn keep_right() {
        let s = &steps(&fork_to(&FORK2, 'r'))[1];
        assert_eq!(s.kind, Kind::Keep(false));
        assert_eq!(describe(&FORK2, s), "Keep right onto Right Road");
    }

    /// A three-way split, taking the middle branch.
    /// Continue straight, onto its name.
    #[test]
    fn middle_continues() {
        let s = &steps(&fork_to(&FORK3, 'n'))[1];
        assert_eq!(s.kind, Kind::Continue);
        assert_eq!(describe(&FORK3, s), "Continue straight onto Middle Road");
    }

    /// The outer branches of a three-way split.
    /// Keep left and keep right, as with two.
    #[test]
    fn outer_branches_of_three() {
        assert_eq!(steps(&fork_to(&FORK3, 'l'))[1].kind, Kind::Keep(true));
        assert_eq!(steps(&fork_to(&FORK3, 'r'))[1].kind, Kind::Keep(false));
    }

    /// Main Road straight on past a slip lane leaving it at b, a shallow
    /// way off to the right; and the slip lane taken.
    /// Straight on, no step; onto the slip lane, keep right.
    #[test]
    fn past_a_slip_lane() {
        let mut m = Map::grid(
            25.0,
            "
            a         b         c
                                  x
            ",
        );
        m.way("abc", &[("highway", "primary"), ("name", "Main Road"), ("oneway", "yes")]);
        m.way("bx", &[("highway", "primary_link"), ("oneway", "yes")]);
        let f = Fixture::build(&m);
        let n = plan(&f, m.between('a', 'b', 0.2), Some(90.0), m.between('b', 'c', 0.8));
        assert_eq!(kinds(&n).len(), 2, "{:?}", kinds(&n));
        let n = plan(&f, m.between('a', 'b', 0.2), Some(90.0), m.between('b', 'x', 0.8));
        assert!(kinds(&n).iter().any(|k| matches!(k, Kind::Keep(false) | Kind::Turn(_))), "{:?}", kinds(&n));
    }

    /// An unnamed road splitting at b into two bearing right, 25° and 35°
    /// off, no slip lane among them; the shallower taken.
    /// A step there.
    #[test]
    fn bearing_right_of_two() {
        let mut m = Map::grid(
            10.0,
            "
            a         b






                                x    y
            ",
        );
        m.way("ab", &[("highway", "primary"), ("oneway", "yes")]);
        m.way("by", &[("highway", "primary")]);
        m.way("bx", &[("highway", "primary")]);
        let f = Fixture::build(&m);
        let n = plan(&f, m.between('a', 'b', 0.2), Some(90.0), m.between('b', 'y', 0.8));
        assert_eq!(kinds(&n).len(), 3, "{:?}", kinds(&n));
    }
}

mod freeway_exits {
    use super::*;

    /// Off the freeway by a ramp to the right at a numbered junction.
    /// Exit on the right with the junction's number, the ramp's
    /// destinations, and the route it reaches.
    #[test]
    fn numbered_exit_right() {
        let m = &FREEWAY.map;
        let s = exit_step(&freeway_to(m.between('x', 'w', 0.5)));
        assert_eq!(s.kind, Kind::Exit(false));
        assert_eq!(s.exit, "104A");
        assert_eq!(s.destination, "Lansing / Grand Ledge");
        assert_eq!(shields(&s), vec!["T43"]);
        assert!(s.freeway);
        assert!((s.at - 3500.0).abs() < 2.0, "at {}", s.at);
        assert_eq!(describe(&FREEWAY, &s), "Take exit 104A on the right toward Lansing / Grand Ledge");
    }

    /// A ramp leaving to the left, signed by `destination:ref` alone, at no
    /// junction node.
    /// Exit on the left, no number, toward the route signed.
    #[test]
    fn unnumbered_exit_left() {
        let m = &FREEWAY.map;
        let s = exit_step(&freeway_to(m.between('k', 'j', 0.5)));
        assert_eq!(s.kind, Kind::Exit(true));
        assert_eq!(s.exit, "");
        assert_eq!(s.destination, "M 21");
        assert_eq!(shields(&s), vec!["T21"]);
        assert_eq!(describe(&FREEWAY, &s), "Take exit on the left toward M 21");
    }

    /// An untagged ramp from a junction whose node carries `exit_to`.
    /// The junction's destinations, joined as signs list them.
    #[test]
    fn exit_to_on_junction() {
        let m = &FREEWAY.map;
        let s = exit_step(&freeway_to(m.between('v', 'u', 0.5)));
        assert_eq!(s.kind, Kind::Exit(false));
        assert_eq!(s.exit, "106");
        assert_eq!(s.destination, "Second Street / Downtown");
        assert_eq!(describe(&FREEWAY, &s), "Take exit 106 on the right toward Second Street / Downtown");
    }

    /// Along the freeway past every ramp.
    /// No steps between departing and arriving.
    #[test]
    fn past_the_ramps_no_step() {
        let m = &FREEWAY.map;
        let n = freeway_to(m.between('g', 'h', 0.5));
        assert_eq!(kinds(&n), vec![Kind::Depart, Kind::Arrive(None)]);
        assert_eq!(shields(&steps(&n)[0]), vec!["I96"]);
        assert_eq!(describe(&FREEWAY, &steps(&n)[0]), "Head east on I-96");
    }

    /// Down the ramp to where it meets the road.
    /// A turn onto it after the exit, announced at the ramp's speed.
    #[test]
    fn turn_after_ramp() {
        let m = &FREEWAY.map;
        let s = &steps(&freeway_to(m.between('x', 'w', 0.5)))[2];
        assert_eq!(s.kind, Kind::Turn(Direction::SlightLeft));
        assert_eq!(s.name, "Main Street");
        assert!(!s.freeway);
        // motorway_link: 50 km/h, its limit taken as 62.5 km/h.
        assert!((s.advance - condition_a(62.5)).abs() < 0.5, "advance {}", s.advance);
    }

    /// Off one freeway onto another, then off that.
    /// The junction is an exit toward the other freeway's route; the next
    /// exit leaves on its side.
    #[test]
    fn freeway_to_freeway() {
        let m = &INTERCHANGE.map;
        let n = plan(&INTERCHANGE, m.between('a', 'b', 0.5), Some(90.0), m.between('y', 'z', 0.5));
        let ss = steps(&n);
        assert_eq!(ss[1].kind, Kind::Exit(false));
        assert_eq!(ss[1].exit, "101");
        assert_eq!(ss[1].destination, "I 69 South");
        assert_eq!(shields(&ss[1]), vec!["I69"]);
        assert_eq!(ss[2].kind, Kind::Exit(false));
        assert_eq!(ss[2].exit, "70");
    }
}

mod roundabouts {
    use super::*;

    /// Into the roundabout and out by the first road.
    /// Exit 1, named for the road out.
    #[test]
    fn first_exit() {
        let s = &steps(&round_to(&ROUNDABOUT, 'e'))[1];
        assert_eq!(s.kind, Kind::Roundabout(1));
        assert_eq!(s.name, "East Road");
        assert!((s.turn - 90.0).abs() < 1.0);
        assert_eq!(describe(&ROUNDABOUT, s), "At the roundabout, take exit 1 onto East Road");
    }

    /// Out by the road straight across.
    /// Exit 2, and one step for the whole roundabout.
    #[test]
    fn second_exit() {
        let n = round_to(&ROUNDABOUT, 'n');
        assert_eq!(kinds(&n), vec![Kind::Depart, Kind::Roundabout(2), Kind::Arrive(None)]);
        let s = &steps(&n)[1];
        assert!(s.turn.abs() < 1.0, "turn {}", s.turn);
        assert_eq!(describe(&ROUNDABOUT, s), "At the roundabout, take exit 2 onto North Road");
    }

    /// Out by the third road, round to the left.
    /// Exit 3, a left turn through it.
    #[test]
    fn third_exit() {
        let s = &steps(&round_to(&ROUNDABOUT, 'w'))[1];
        assert_eq!(s.kind, Kind::Roundabout(3));
        assert_eq!(s.name, "West Road");
        assert!((s.turn + 90.0).abs() < 1.0);
    }

    fn diagram(f: &Fixture, arm: char) -> Roundabout {
        steps(&round_to(f, arm))[1].roundabout.clone().expect("a diagram")
    }

    fn near(got: &[f64], want: &[f64]) -> bool {
        got.len() == want.len() && got.iter().zip(want).all(|(a, b)| (a - b).abs() < 3.0)
    }

    /// The roundabout's diagram, entered from the south.
    /// Its exits in the order passed going round anticlockwise: east to
    /// the right, north across, west to the left, south back behind.
    #[test]
    fn diagram_exits() {
        let rb = diagram(&ROUNDABOUT, 'e');
        assert!(near(&rb.exits, &[90.0, 0.0, 270.0, 180.0]), "{:?}", rb.exits);
        assert!(near(&rb.turns(), &[90.0, 0.0, -90.0, -180.0]), "{:?}", rb.turns());
        assert!(!rb.clockwise);
    }

    /// Out by each road in turn.
    /// The exit taken is the one the route leaves by.
    #[test]
    fn diagram_taken() {
        for (arm, taken) in [('e', 0), ('n', 1), ('w', 2)] {
            assert_eq!(diagram(&ROUNDABOUT, arm).taken, taken, "to {arm}");
        }
    }

    /// The same roundabout where traffic keeps left.
    /// Round clockwise: west passed first, then north, east, and south.
    #[test]
    fn diagram_clockwise() {
        let rb = diagram(&ROUNDABOUT_UK, 'e');
        assert!(rb.clockwise);
        assert!(near(&rb.exits, &[270.0, 0.0, 90.0, 180.0]), "{:?}", rb.exits);
        assert!(near(&rb.turns(), &[-90.0, 0.0, 90.0, 180.0]), "{:?}", rb.turns());
        assert_eq!(rb.taken, 2);
    }

    fn lanes_to(arm: char) -> Vec<u16> {
        steps(&round_to(&ROUNDABOUT, arm))[1].lanes.iter().map(|l| l.taken).collect()
    }

    /// Two lanes in, left;through and through;right, to the first exit.
    /// The right lane, by its right arrow.
    #[test]
    fn lanes_first_exit() {
        assert_eq!(lanes_to('e'), vec![0, LANE_RIGHT]);
    }

    /// The same, straight across.
    /// Both lanes, by their through arrows.
    #[test]
    fn lanes_straight_across() {
        assert_eq!(lanes_to('n'), vec![LANE_THROUGH, LANE_THROUGH]);
    }

    /// The same, round to the left.
    /// The left lane, by its left arrow.
    #[test]
    fn lanes_round_to_the_left() {
        assert_eq!(lanes_to('w'), vec![LANE_LEFT, 0]);
    }

    /// Back the way it came, no lane marked for it.
    /// The left lane, a U-turn arrow added.
    #[test]
    fn lanes_back_round() {
        let lanes = lane_guide(&parse_lanes("left;through|through;right"), 0, &[90.0, 0.0, -90.0, -180.0], 3, false, false);
        assert_eq!(lanes.iter().map(|l| (l.arrows, l.taken)).collect::<Vec<_>>(), vec![(LANE_LEFT | LANE_THROUGH | LANE_REVERSE, LANE_REVERSE), (LANE_THROUGH | LANE_RIGHT, 0)]);
    }

    /// Two lanes in, left;through and through;right, at four exits.
    /// Every exit has a lane: the left lane's are across, left and back
    /// round; the right lane's right and across.
    #[test]
    fn lanes_by_exit() {
        assert_eq!(diagram(&ROUNDABOUT, 'e').lanes, Some(vec![0b1110, 0b0011]));
    }

    /// Lanes tagged through only.
    /// Not every exit has a lane: none said.
    #[test]
    fn lanes_incomplete() {
        assert_eq!(roundabout_lanes(&parse_lanes("through|through"), &[90.0, 0.0, -90.0, -180.0], false), None);
    }

    /// Three kinds of arrow for five exits, as at Cheyenne's roundabout.
    /// Two exits have no lane: none said.
    #[test]
    fn lanes_too_few_for_the_exits() {
        assert_eq!(roundabout_lanes(&parse_lanes("left;through|through;right"), &[101.0, 33.0, -23.0, -75.0, -173.0], false), None);
    }

    /// A roundabout driven clockwise, where traffic keeps left.
    /// Exits count the way it's driven: west first, east third.
    #[test]
    fn clockwise() {
        let s = &steps(&round_to(&ROUNDABOUT_UK, 'w'))[1];
        assert_eq!(s.kind, Kind::Roundabout(1));
        assert_eq!(s.name, "West Road");
        assert_eq!(steps(&round_to(&ROUNDABOUT_UK, 'n'))[1].kind, Kind::Roundabout(2));
        assert_eq!(steps(&round_to(&ROUNDABOUT_UK, 'e'))[1].kind, Kind::Roundabout(3));
    }
}

mod uturns {
    use super::*;

    /// A divided road, Main Road, its carriageways 40 m apart: one-way east
    /// along the south, west along the north, a crossover p–q through the
    /// median between them (Michigan's "Michigan left"), and a side street
    /// off the north carriageway at s.
    fn divided(crossover: &str) -> Fixture {
        let mut m = Map::grid(
            20.0,
            "
                        s
            w           q           e

            W           p           E
            ",
        );
        m.way("eqw", &[("highway", "primary"), ("name", "Main Road"), ("oneway", "yes")]);
        m.way("WpE", &[("highway", "primary"), ("name", "Main Road"), ("oneway", "yes")]);
        let mut tags = vec![("highway", "primary"), ("oneway", "yes")];
        if !crossover.is_empty() {
            tags.push(("name", crossover));
        }
        m.way("pq", &tags);
        m.way("qs", &[("highway", "residential"), ("name", "Side Street")]);
        Fixture::build(&m)
    }

    /// East along the south carriageway, to a place west along the north:
    /// round by the crossover, named for its road or not.
    /// One U-turn, made at the crossover and lasting until the car's back
    /// on Main Road, going the other way.
    #[test]
    fn through_a_crossover() {
        for name in ["", "Main Road"] {
            let f = divided(name);
            let m = &f.map;
            let n = plan(&f, m.between('W', 'p', 0.3), Some(90.0), m.between('q', 'w', 0.7));
            let k = kinds(&n);
            assert!(k.len() == 3 && k[0] == Kind::Depart && k[1] == Kind::UTurn && matches!(k[2], Kind::Arrive(_)), "crossover {name:?}: {k:?}");
            let u = &steps(&n)[1];
            assert!(u.until > u.at + 30.0 && u.name == "Main Road", "{u:?}");
            assert!(u.turn < 0.0, "round to the left");
        }
    }

    /// The same crossover onto the side street: a turn round onto another
    /// road.
    /// The turns it is, no U-turn.
    #[test]
    fn crossover_onto_another_road() {
        let f = divided("");
        let m = &f.map;
        let n = plan(&f, m.between('W', 'p', 0.3), Some(90.0), m.between('q', 's', 0.8));
        assert!(!kinds(&n).contains(&Kind::UTurn), "{:?}", kinds(&n));
    }

    /// A one-way street, its way on only straight into a dead end, and a
    /// side street back at the junction.
    fn forced(dead_end: bool) -> Fixture {
        let mut m = Map::grid(
            100.0,
            "
                d       f
            a   b       c   e
                        g
            ",
        );
        let ab = m.way("ab", &[("highway", "residential"), ("name", "One Way"), ("oneway", "yes")]);
        let bc = m.way(if dead_end { "bc" } else { "bce" }, &[("highway", "tertiary"), ("name", "Long Road")]);
        m.way("bd", &[("highway", "residential"), ("name", "Side Street")]);
        if !dead_end {
            m.way("fcg", &[("highway", "residential"), ("name", "Cross Street")]);
        }
        m.restriction("only_straight_on", ab, 'b', bc);
        Fixture::build(&m)
    }

    /// Made to carry on into a dead end, the destination back the way it
    /// came.
    /// A U-turn step at the dead end.
    #[test]
    fn at_dead_end() {
        let f = forced(true);
        let m = &f.map;
        let n = plan(&f, m.between('a', 'b', 0.3), Some(90.0), m.between('b', 'd', 0.5));
        let ss = steps(&n);
        assert_eq!(ss[1].kind, Kind::UTurn);
        // 280 m to b, 800 m on to c.
        assert!((ss[1].at - 1080.0).abs() < 2.0, "at {}", ss[1].at);
        assert!((ss[1].turn.abs() - 180.0).abs() < 1.0);
        assert_eq!(describe(&f, &ss[1]), "Make a U-turn");
    }

    /// The same at a crossroads rather than a dead end.
    /// The U-turn is made across the junction.
    #[test]
    fn across_junction() {
        let f = forced(false);
        let m = &f.map;
        let n = plan(&f, m.between('a', 'b', 0.3), Some(90.0), m.between('b', 'd', 0.5));
        let s = steps(&n).into_iter().find(|s| s.kind == Kind::UTurn).expect("a U-turn");
        assert!((s.at - 1080.0).abs() < 2.0, "at {}", s.at);
    }

    /// A destination behind the car on another stretch of a two-way road.
    /// The route turns round first and heads back; nothing else to do.
    #[test]
    fn behind_turns_round_first() {
        let m = &ARRIVAL.map;
        let n = plan(&ARRIVAL, m.between('b', 'c', 0.3), Some(90.0), m.between('a', 'b', 0.5));
        assert_eq!(kinds(&n), vec![Kind::Depart, Kind::UTurn, Kind::Arrive(None)]);
        assert_eq!(describe(&ARRIVAL, &steps(&n)[0]), "Head west on Elm Street");
        let len = n.route.as_ref().unwrap().route.meters;
        assert!((len - 320.0).abs() < 2.0, "{len} m");
    }

    /// Facing away from the destination at the start.
    /// The first instruction says to turn round.
    #[test]
    fn turning_round_at_start_is_announced() {
        let m = &ARRIVAL.map;
        let n = plan(&ARRIVAL, m.between('b', 'c', 0.3), Some(90.0), m.between('a', 'b', 0.5));
        assert!(kinds(&n).contains(&Kind::UTurn), "{:?}", kinds(&n));
    }

    /// The same trip started in the viewer.
    /// The card's next step is the U-turn, until the car's under way.
    #[test]
    fn turning_round_at_start_is_next() {
        let m = &ARRIVAL.map;
        let mut nav = ARRIVAL.nav();
        assert!(nav.plan(m.between('b', 'c', 0.3), Some(90.0), m.between('a', 'b', 0.5)));
        let (step, distance) = nav.next_step().expect("a next step");
        assert_eq!((step.kind, distance), (Kind::UTurn, 0.0));
        nav.route.as_mut().unwrap().progress = 20.0;
        assert_ne!(nav.next_step().map(|s| s.0.kind), Some(Kind::UTurn));
    }
}

mod lanes {
    use super::*;

    /// Crossroads with a one-way approach whose lanes are tagged.
    static CROSS: LazyLock<Fixture> = LazyLock::new(|| {
        let mut m = Map::grid(
            50.0,
            "
                n

            w   c   e


                k

                s
            ",
        );
        m.way("skc", &[("highway", "secondary"), ("oneway", "yes"), ("name", "South Avenue"), ("turn:lanes", "left|through|through;right")]);
        m.way("cn", &[("highway", "secondary"), ("name", "North Avenue")]);
        m.way("cw", &[("highway", "secondary"), ("name", "West Avenue")]);
        m.way("ce", &[("highway", "secondary"), ("name", "East Avenue")]);
        Fixture::build(&m)
    });

    fn cross_to(arm: char) -> Step {
        let m = &CROSS.map;
        steps(&plan(&CROSS, m.between('s', 'k', 0.2), Some(0.0), m.between('c', arm, 0.6)))[1].clone()
    }

    /// `turn:lanes` values, with several arrows to a lane, unmarked lanes
    /// and the rarer kinds.
    /// A lane each, arrows as bits; unknown values and "none" are no arrow.
    #[test]
    fn parse() {
        assert_eq!(parse_lanes("left|through;right|"), vec![LANE_LEFT, LANE_THROUGH | LANE_RIGHT, 0]);
        assert_eq!(parse_lanes("none|none|slight_right"), vec![0, 0, LANE_SLIGHT_RIGHT]);
        assert_eq!(parse_lanes("reverse;left|sharp_right|merge_to_left"), vec![LANE_REVERSE | LANE_LEFT, LANE_SHARP_RIGHT, LANE_MERGE_LEFT]);
        assert_eq!(parse_lanes("bogus| through "), vec![0, LANE_THROUGH]);
        assert!(parse_lanes("").is_empty());
    }

    /// Turning left from a left|through|through;right approach.
    /// Only the left lane leads there.
    #[test]
    fn left_turn_lane() {
        let s = cross_to('w');
        assert_eq!(s.kind, Kind::Turn(Direction::Left));
        let taken: Vec<u16> = s.lanes.iter().map(|l| l.taken).collect();
        assert_eq!(taken, vec![LANE_LEFT, 0, 0]);
        assert_eq!(s.lanes.iter().map(|l| l.arrows).collect::<Vec<_>>(), vec![LANE_LEFT, LANE_THROUGH, LANE_THROUGH | LANE_RIGHT]);
        assert_eq!(lanes_text(&s.lanes), "[←] ↑ ↑→");
    }

    /// Turning right from the same approach.
    /// The shared lane leads there by its right arrow only.
    #[test]
    fn shared_lane_right() {
        let s = cross_to('e');
        let taken: Vec<u16> = s.lanes.iter().map(|l| l.taken).collect();
        assert_eq!(taken, vec![0, 0, LANE_RIGHT]);
        assert!(!s.lanes[0].valid() && s.lanes[2].valid());
    }

    /// Lanes tagged on the road before a short last stretch (40 m) that
    /// has none.
    /// The step takes the road before's lanes.
    #[test]
    fn from_road_before_when_short() {
        let s = before(40.0);
        assert_eq!(s.lanes.iter().map(|l| l.taken).collect::<Vec<_>>(), vec![LANE_LEFT, 0]);
    }

    /// The same with the last stretch 100 m long.
    /// No lanes: the tagged ones end too far back to say.
    #[test]
    fn not_from_road_before_when_long() {
        assert!(before(100.0).lanes.is_empty());
    }

    /// One-way approach tagged left|through, then `gap` metres untagged
    /// past a driveway junction, then a left turn.
    fn before(gap: f64) -> Step {
        let mut m = Map::grid(
            10.0,
            "
            w    c
            ",
        );
        let c = m.ll('c');
        m.node('k', m.offset(c, 0.0, -gap));
        m.node('s', m.offset(c, 0.0, -gap - 300.0));
        m.node('d', m.offset(c, 30.0, -gap));
        m.way("sk", &[("highway", "secondary"), ("oneway", "yes"), ("name", "South Avenue"), ("turn:lanes", "left|through")]);
        m.way("kc", &[("highway", "secondary"), ("oneway", "yes"), ("name", "South Avenue")]);
        m.way("kd", &[("highway", "service")]);
        m.node('n', m.offset(c, 0.0, 200.0));
        m.way("cn", &[("highway", "secondary"), ("name", "North Avenue")]);
        m.way("cw", &[("highway", "secondary"), ("name", "West Avenue")]);
        let f = Fixture::build(&m);
        let n = plan(&f, m.between('s', 'k', 0.1), Some(0.0), m.between('c', 'w', 0.5));
        let s = steps(&n).into_iter().find(|s| matches!(s.kind, Kind::Turn(_))).expect("a turn");
        assert_eq!(s.kind, Kind::Turn(Direction::Left));
        s
    }

    /// A U-turn lane where traffic keeps right: on the left, turning left
    /// about.
    /// It leads to the U-turn on the left, not to one on the right.
    #[test]
    fn reverse_right_hand() {
        let lanes = parse_lanes("reverse|through");
        assert_eq!(lane_moves(&lanes, &[-178.0, 0.0], 0, false), vec![LANE_REVERSE, 0]);
        assert_eq!(lane_moves(&parse_lanes("through|reverse"), &[0.0, 178.0], 1, false), vec![0, 0]);
    }

    /// A U-turn lane where traffic keeps left: on the right, turning right
    /// about.
    /// It leads to the U-turn on the right.
    #[test]
    fn reverse_left_hand() {
        let lanes = parse_lanes("through|reverse");
        assert_eq!(lane_moves(&lanes, &[0.0, 178.0], 1, true), vec![0, LANE_REVERSE]);
        assert_eq!(lane_moves(&lanes, &[0.0, 178.0], 0, true), vec![LANE_THROUGH, 0]);
    }

    /// A one-way approach tagged left|through|through, its way going on
    /// past a side street to the crossroads its lanes are for.
    static MIDWAY: LazyLock<Fixture> = LazyLock::new(|| {
        let mut m = Map::grid(
            25.0,
            "
                n
            w   c   e

            a   k   b

                s
            ",
        );
        m.way("skc", &[("highway", "secondary"), ("oneway", "yes"), ("name", "South Avenue"), ("turn:lanes", "left|through|through")]);
        m.way("cn", &[("highway", "secondary"), ("name", "North Avenue")]);
        m.way("wce", &[("highway", "secondary"), ("name", "Cross Street")]);
        m.way("akb", &[("highway", "residential"), ("name", "Side Street")]);
        Fixture::build(&m)
    });

    /// Turning right at the side street the tagged way passes.
    /// No lanes: they're for the crossroads further on.
    #[test]
    fn not_at_a_junction_the_way_passes() {
        let m = &MIDWAY.map;
        let n = plan(&MIDWAY, m.between('s', 'k', 0.2), Some(0.0), m.between('k', 'b', 0.6));
        let s = steps(&n)[1].clone();
        assert_eq!((s.kind, s.lanes.len()), (Kind::Turn(Direction::Right), 0));
    }

    /// Turning left at the crossroads where the tagged way ends.
    /// Its lanes, the left one leading.
    #[test]
    fn at_the_junction_the_way_ends() {
        let m = &MIDWAY.map;
        let n = plan(&MIDWAY, m.between('s', 'k', 0.2), Some(0.0), m.between('c', 'w', 0.6));
        let s = steps(&n).into_iter().find(|s| matches!(s.kind, Kind::Turn(_))).unwrap();
        assert_eq!(s.lanes.iter().map(|l| l.taken).collect::<Vec<_>>(), vec![LANE_LEFT, 0, 0]);
    }

    /// Turning right from a left|through|through approach at crossroads,
    /// the right turn unmarked.
    /// The right lane leads there, its right arrow added.
    #[test]
    fn unmarked_right_from_the_right_lane() {
        let mut m = Map::grid(
            50.0,
            "
                n
            w   c   e

                s
            ",
        );
        m.way("sc", &[("highway", "secondary"), ("oneway", "yes"), ("turn:lanes", "left|through|through")]);
        m.way("cn", &[("highway", "secondary")]);
        m.way("wce", &[("highway", "secondary"), ("name", "Cross Street")]);
        let f = Fixture::build(&m);
        let n = plan(&f, m.between('s', 'c', 0.2), Some(0.0), m.between('c', 'e', 0.6));
        let s = steps(&n)[1].clone();
        assert_eq!(s.lanes.iter().map(|l| l.arrows).collect::<Vec<_>>(), vec![LANE_LEFT, LANE_THROUGH, LANE_THROUGH | LANE_RIGHT]);
        assert_eq!(s.lanes.iter().map(|l| l.taken).collect::<Vec<_>>(), vec![0, 0, LANE_RIGHT]);
    }

    /// Straight on where no lane is marked for it, between a left and a
    /// right lane.
    /// No lanes shown rather than none lit.
    #[test]
    fn unmarked_middle_way_shows_none() {
        assert!(lane_guide(&parse_lanes("left|right"), 0, &[-90.0, 0.0, 90.0], 1, false, true).is_empty());
    }

    /// A through;right lane where the junction has no road to the right.
    /// Only its through arrow leads the route's way.
    #[test]
    fn one_arrow_lit_a_lane() {
        let lanes = lane_guide(&parse_lanes("left|through;right"), 0, &[-90.0, 0.0], 1, false, true);
        assert_eq!(lanes.iter().map(|l| l.taken).collect::<Vec<_>>(), vec![0, LANE_THROUGH]);
    }

    /// Two right-turn lanes, then 80 m on a turn to `then`: y (left) or x
    /// (right).
    fn right_then(then: char) -> Step {
        let mut m = Map::grid(
            10.0,
            "
                    n       y

                w   c       d       e

                            x
                    k


                    s
            ",
        );
        m.way("skc", &[("highway", "secondary"), ("oneway", "yes"), ("name", "South Avenue"), ("turn:lanes", "left|right|right")]);
        m.way("cn", &[("highway", "secondary"), ("name", "North Avenue")]);
        m.way("wc", &[("highway", "secondary"), ("name", "West Avenue")]);
        m.way("cde", &[("highway", "secondary"), ("name", "East Avenue")]);
        m.way("ydx", &[("highway", "residential"), ("name", "Short Street")]);
        let f = Fixture::build(&m);
        let n = plan(&f, m.between('s', 'k', 0.2), Some(0.0), m.between('d', then, 0.7));
        let s = steps(&n)[1].clone();
        assert_eq!(s.kind, Kind::Turn(Direction::Right));
        s
    }

    /// Turning right with a left turn 80 m after.
    /// Only the inner right-turn lane leads: it's the one for the left.
    #[test]
    fn set_up_for_a_left_after() {
        assert_eq!(right_then('y').lanes.iter().map(|l| l.taken).collect::<Vec<_>>(), vec![0, LANE_RIGHT, 0]);
    }

    /// Turning right with another right 80 m after.
    /// Only the outer right-turn lane leads.
    #[test]
    fn set_up_for_a_right_after() {
        assert_eq!(right_then('x').lanes.iter().map(|l| l.taken).collect::<Vec<_>>(), vec![0, 0, LANE_RIGHT]);
    }

    /// A freeway's unmarked lanes and its exit lane.
    /// Unmarked lanes go straight on; merging ones keep their merge.
    #[test]
    fn unmarked_and_merging() {
        let lanes = parse_lanes("none|merge_to_left|slight_right");
        assert_eq!(lane_moves(&lanes, &[0.0, 30.0], 0, false), vec![LANE_THROUGH, LANE_THROUGH | LANE_MERGE_LEFT, 0]);
        assert_eq!(lane_moves(&lanes, &[0.0, 30.0], 1, false), vec![0, 0, LANE_SLIGHT_RIGHT]);
    }
}

mod announcement {
    use super::*;

    /// MUTCD Table 2C-3, Condition A, at the speeds it lists, between
    /// them, and beyond either end.
    /// The table's feet; linear between rows; the end rows outside them.
    #[test]
    fn condition_a_table() {
        let mph = |m: f64| condition_a(m * 1.609_344);
        for (m, ft) in [(20.0, 225.0), (30.0, 460.0), (45.0, 775.0), (55.0, 990.0), (70.0, 1250.0), (85.0, 1600.0)] {
            assert!((mph(m) - feet(ft)).abs() < 0.01, "{m} mph");
        }
        assert!((mph(32.5) - feet(512.5)).abs() < 0.01);
        assert!((mph(10.0) - feet(225.0)).abs() < 0.01);
        assert!((mph(100.0) - feet(1600.0)).abs() < 0.01);
    }

    /// A turn off a long road with a posted limit, the step before far
    /// back.
    /// Announced at Condition A for the posted speed.
    fn posted(limit: &str) -> f64 {
        let mut m = Map::grid(
            100.0,
            "
                    n
            s       c
                    e
            ",
        );
        m.way("sc", &[("highway", "secondary"), ("name", "Long Road"), ("maxspeed", limit)]);
        m.way("nce", &[("highway", "secondary"), ("name", "Cross Road")]);
        let f = Fixture::build(&m);
        let n = plan(&f, m.between('s', 'c', 0.05), Some(90.0), m.between('c', 'n', 0.5));
        let s = &steps(&n)[1];
        assert_eq!(s.kind, Kind::Turn(Direction::Left));
        s.advance
    }

    /// A left turn off roads posted 35 and 55 mph.
    /// About 565 ft and 990 ft ahead, as Condition A gives.
    #[test]
    fn by_posted_speed() {
        let a = posted("35 mph");
        assert!((a - feet(565.0)).abs() < 1.5, "35 mph: {a} m");
        let a = posted("55 mph");
        assert!((a - feet(990.0)).abs() < 2.0, "55 mph: {a} m");
    }

    /// A residential street with no posted limit.
    /// Its class's speed, taken as the limit: Condition A's floor.
    #[test]
    fn by_class_speed() {
        let s = &steps(&star_to('e'))[1];
        assert!((s.advance - feet(225.0)).abs() < 0.5, "advance {}", s.advance);
    }

    /// Turn lanes that begin 500 m before the junction, the road behind
    /// them untagged.
    /// Announced where the lanes begin, beyond Condition A.
    #[test]
    fn from_where_lanes_begin() {
        let mut m = Map::grid(
            100.0,
            "
                      n
            s   k     c
                d     e
            ",
        );
        m.way("sk", &[("highway", "secondary"), ("oneway", "yes"), ("name", "Long Road")]);
        m.way("kc", &[("highway", "secondary"), ("oneway", "yes"), ("name", "Long Road"), ("turn:lanes", "left|through")]);
        m.way("kd", &[("highway", "residential"), ("name", "Side Street")]);
        m.way("ce", &[("highway", "secondary"), ("name", "Cross Road")]);
        m.way("cn", &[("highway", "secondary"), ("name", "Cross Road")]);
        let f = Fixture::build(&m);
        let n = plan(&f, m.between('s', 'k', 0.1), Some(90.0), m.between('c', 'n', 0.5));
        let s = steps(&n).into_iter().find(|s| matches!(s.kind, Kind::Turn(_))).unwrap();
        let lanes_len = annaiki_itest::meters(m.ll('k'), m.ll('c'));
        assert!(lanes_len > condition_a(68.75) + 100.0);
        assert!((s.advance - lanes_len).abs() < 2.0, "advance {} lanes {lanes_len}", s.advance);
    }

    /// A freeway exit 3.5 km ahead.
    /// Announced from 2 miles out, as the first advance guide sign.
    #[test]
    fn freeway_two_miles() {
        let m = &FREEWAY.map;
        let s = exit_step(&freeway_to(m.between('x', 'w', 0.5)));
        assert!((s.advance - FREEWAY_ADVANCE).abs() < 1e-6);
        assert!((FREEWAY_ADVANCE - 2.0 * MILE).abs() < 1e-6);
    }

    /// A freeway exit 2.5 km from the start.
    /// Announced from the start, not before it.
    #[test]
    fn capped_at_step_before() {
        let m = &FREEWAY.map;
        let n = plan(&FREEWAY, m.between('d', 'e', 0.5), Some(90.0), m.between('v', 'u', 0.5));
        let s = exit_step(&n);
        assert_eq!(s.exit, "106");
        assert!((s.advance - s.at).abs() < 1e-6, "advance {} at {}", s.advance, s.at);
        assert!(s.advance < FREEWAY_ADVANCE);
    }
}

mod sign_distances {
    use super::*;

    /// Beyond 1,000 ft in miles.
    /// To the nearest quarter, with fractions, "MILE" for one or less.
    #[test]
    fn miles() {
        assert_eq!(sign_distance(2.0 * MILE, false), "2 MILES");
        assert_eq!(sign_distance(MILE, false), "1 MILE");
        assert_eq!(sign_distance(0.75 * MILE, false), "¾ MILE");
        assert_eq!(sign_distance(0.26 * MILE, false), "¼ MILE");
        assert_eq!(sign_distance(1.6 * MILE, false), "1 ½ MILES");
        assert_eq!(sign_distance(10.9 * MILE, false), "11 MILES");
    }

    /// Within 1,000 ft.
    /// To the nearest 100 ft, never under 100.
    #[test]
    fn feet_close_in() {
        assert_eq!(sign_distance(feet(1000.0), false), "1000 FT");
        assert_eq!(sign_distance(feet(449.0), false), "400 FT");
        assert_eq!(sign_distance(feet(451.0), false), "500 FT");
        assert_eq!(sign_distance(5.0, false), "100 FT");
    }

    /// Where signs are metric.
    /// Half kilometres from 1 km, 100 m within it, never under 100 m.
    #[test]
    fn metric_signs() {
        assert_eq!(sign_distance(1000.0, true), "1 km");
        assert_eq!(sign_distance(2240.0, true), "2 km");
        assert_eq!(sign_distance(2260.0, true), "2.5 km");
        assert_eq!(sign_distance(999.0, true), "1000 m");
        assert_eq!(sign_distance(649.0, true), "600 m");
        assert_eq!(sign_distance(20.0, true), "100 m");
    }
}

mod describe_text {
    use super::*;

    fn step(kind: Kind, name: &str, destination: &str) -> Step {
        Step {
            kind,
            at: 0.0,
            index: 0,
            vertex: 0,
            name: name.to_owned(),
            routes: Vec::new(),
            destination: destination.to_owned(),
            street: String::new(),
            to_routes: Vec::new(),
            exit: String::new(),
            lanes: Vec::new(),
            advance: 0.0,
            until: 0.0,
            freeway: false,
            bearing: 0.0,
            turn: 0.0,
            roundabout: None,
        }
    }

    fn text(s: &Step) -> String {
        describe(&STAR, s)
    }

    /// Departing at each compass point, named and not.
    /// The nearest of eight headings, with the road if it has a name.
    #[test]
    fn depart_headings() {
        let mut s = step(Kind::Depart, "Elm Street", "");
        for (b, w) in [(0.0, "north"), (44.0, "northeast"), (91.0, "east"), (135.0, "southeast"), (181.0, "south"), (224.0, "southwest"), (269.0, "west"), (316.0, "northwest"), (359.0, "north")] {
            s.bearing = b;
            assert_eq!(text(&s), format!("Head {w} on Elm Street"));
        }
        let mut s = step(Kind::Depart, "", "");
        s.bearing = 90.0;
        assert_eq!(text(&s), "Head east");
    }

    /// Turns and keeps to an unnamed road with a route, and toward a
    /// destination.
    /// "onto" the route as it's said; "toward" the destination.
    #[test]
    fn onto_and_toward() {
        let mut s = step(Kind::Turn(Direction::Right), "", "Flint");
        s.routes = vec![Shield { kind: SHIELD_US, number: "23".into(), county: String::new(), direction: 0 }];
        assert_eq!(text(&s), "Turn right onto US 23 toward Flint");
        assert_eq!(text(&step(Kind::Keep(true), "", "")), "Keep left");
        assert_eq!(text(&step(Kind::Continue, "Main Street", "")), "Continue straight onto Main Street");
    }

    /// The other kinds of step.
    /// Each in its own words.
    #[test]
    fn other_kinds() {
        assert_eq!(text(&step(Kind::Roundabout(4), "Ring Road", "")), "At the roundabout, take exit 4 onto Ring Road");
        assert_eq!(text(&step(Kind::UTurn, "Elm Street", "")), "Make a U-turn");
        assert_eq!(text(&step(Kind::Ferry, "Island Ferry", "")), "Take the ferry onto Island Ferry");
        assert_eq!(text(&step(Kind::Arrive(None), "", "")), "Arrive at your destination");
        assert_eq!(text(&step(Kind::Arrive(Some(false)), "", "")), "Arrive at your destination, on the right");
        let mut s = step(Kind::Exit(true), "", "Detroit");
        s.exit = "12B".into();
        assert_eq!(text(&s), "Take exit 12B on the left toward Detroit");
    }
}

mod arrival_side {
    use super::*;

    /// How a route from `start` on a stretch (a–b, or b–c), heading
    /// `heading`, arrives at a place `north` metres off b–c.
    fn arrive(f: &Fixture, start: (char, char, f64), heading: f64, north: f64) -> Kind {
        let m = &f.map;
        let to = m.offset(m.between('b', 'c', 0.6), 0.0, north);
        *kinds(&plan(f, m.between(start.0, start.1, start.2), Some(heading), to)).last().unwrap()
    }

    /// A place 20 m north of a street driven east.
    /// It's on the left.
    #[test]
    fn left_driving_east() {
        assert_eq!(arrive(&ARRIVAL, ('a', 'b', 0.4), 90.0, 20.0), Kind::Arrive(Some(true)));
        let m = &ARRIVAL.map;
        let n = plan(&ARRIVAL, m.between('a', 'b', 0.4), Some(90.0), m.offset(m.between('b', 'c', 0.6), 0.0, 20.0));
        assert_eq!(describe(&ARRIVAL, steps(&n).last().unwrap()), "Arrive at your destination, on the left");
    }

    /// A place 20 m south of the same street driven east.
    /// It's on the right.
    #[test]
    fn right_driving_east() {
        assert_eq!(arrive(&ARRIVAL, ('a', 'b', 0.4), 90.0, -20.0), Kind::Arrive(Some(false)));
    }

    /// The place north of the street, driven west from beyond c.
    /// It's on the right.
    #[test]
    fn right_driving_west() {
        assert_eq!(arrive(&ARRIVAL, ('c', 'e', 0.5), 270.0, 20.0), Kind::Arrive(Some(false)));
    }

    /// A place on the road itself.
    /// No side.
    #[test]
    fn on_the_road() {
        assert_eq!(arrive(&ARRIVAL, ('a', 'b', 0.4), 90.0, 0.0), Kind::Arrive(None));
    }

    /// A destination ahead on the same stretch of road as the car.
    /// The route runs there, its length the distance between them.
    #[test]
    fn ahead_on_same_stretch() {
        let mut m = Map::grid(100.0, "a---b---c");
        m.way("abc", &[("highway", "residential"), ("name", "Long Lane")]);
        let f = Fixture::build(&m);
        let n = plan(&f, m.between('a', 'c', 0.1), Some(90.0), m.offset(m.between('a', 'c', 0.5), 0.0, 20.0));
        let len = n.route.as_ref().unwrap().route.meters;
        assert!((len - 320.0).abs() < 5.0, "{len} m");
    }
}

mod units {
    use super::*;

    fn freeway_at(origin: [f64; 2], route: &[(&str, &str)], way_ref: Option<&str>) -> Nav {
        let mut m = Map::grid_at(origin, 500.0, "a b c d e f g h");
        let mut tags = vec![("highway", "motorway")];
        if let Some(r) = way_ref {
            tags.push(("ref", r));
        }
        let w = m.way("abcdefgh", &tags);
        if !route.is_empty() {
            let mut t = vec![("type", "route"), ("route", "road")];
            t.extend_from_slice(route);
            m.relation(&[(Member::Way, w, "")], &t);
        }
        let f = Fixture::build(&m);
        plan(&f, m.between('a', 'b', 0.5), Some(90.0), m.between('g', 'h', 0.5))
    }

    /// On Ontario's Highway 401.
    /// Distances in kilometres.
    #[test]
    fn ontario_kings_highway() {
        let n = freeway_at([-79.60, 43.70], &[("network", "CA:ON:primary"), ("ref", "401")], None);
        assert!(n.conventions_here().distances.metric());
        assert_eq!(steps(&n)[0].routes[0].kind, SHIELD_ON_KINGS);
    }

    /// On the Trans-Canada and on a Québec autoroute signed by its ref.
    /// Distances in kilometres.
    #[test]
    fn trans_canada_and_quebec() {
        assert!(freeway_at([-75.70, 45.40], &[("network", "CA:transcanada"), ("ref", "17")], None).conventions_here().distances.metric());
        assert!(freeway_at([-73.60, 45.50], &[], Some("A 20")).conventions_here().distances.metric());
    }

    /// On an Interstate, and on a freeway with no route at all.
    /// Distances in miles.
    #[test]
    fn us_and_unsigned() {
        let n = freeway_at(Map::ORIGIN, &[], Some("I 96"));
        assert!(!n.conventions_here().distances.metric());
        assert_eq!(steps(&n)[0].routes[0].kind, SHIELD_INTERSTATE);
        assert!(!freeway_at(Map::ORIGIN, &[], None).conventions_here().distances.metric());
    }
}

mod left_hand {
    use super::*;

    /// A junction in Great Britain and one in Michigan.
    /// Only the British one keeps left.
    #[test]
    fn by_country() {
        let n = round_to(&ROUNDABOUT_UK, 'n');
        assert!(n.left_hand(steps(&n)[1].vertex));
        let n = round_to(&ROUNDABOUT, 'n');
        assert!(!n.left_hand(steps(&n)[1].vertex));
    }

    /// A place north of an eastbound street in Great Britain.
    /// On the left, the near side there.
    #[test]
    fn arrival_side() {
        let f = Fixture::build(&arrival_map(UK));
        let m = &f.map;
        let n = plan(&f, m.between('a', 'b', 0.4), Some(90.0), m.offset(m.between('b', 'c', 0.6), 0.0, 20.0));
        assert_eq!(*kinds(&n).last().unwrap(), Kind::Arrive(Some(true)));
    }

    /// A left turn across a British crossroads.
    /// A plain left turn, as where traffic keeps right.
    #[test]
    fn turns_read_the_same() {
        let mut m = Map::grid_at(
            UK,
            50.0,
            "
                n
            w   c   e

                s
            ",
        );
        m.way("sc", &[("highway", "residential"), ("name", "South Lane")]);
        m.way("cn", &[("highway", "residential"), ("name", "North Lane")]);
        m.way("cw", &[("highway", "residential"), ("name", "West Lane")]);
        m.way("ce", &[("highway", "residential"), ("name", "East Lane")]);
        let f = Fixture::build(&m);
        let n = plan(&f, m.between('s', 'c', 0.3), Some(0.0), m.between('c', 'w', 0.5));
        assert_eq!(steps(&n)[1].kind, Kind::Turn(Direction::Left));
        assert!(n.left_hand(steps(&n)[1].vertex));
    }
}

mod exits_along_route {
    use super::*;

    /// Along the freeway past all three exits.
    /// Each passed in order, at its distance, none taken.
    #[test]
    fn passed_in_order() {
        let m = &FREEWAY.map;
        let n = freeway_to(m.between('g', 'h', 0.5));
        let p = n.route.as_ref().unwrap();
        let at: Vec<f64> = p.passed.iter().map(|x| x.at).collect();
        assert_eq!(at.len(), 3, "{:?}", p.passed);
        for (a, want) in at.iter().zip([1500.0, 3500.0, 5500.0]) {
            assert!((a - want).abs() < 2.0, "{at:?}");
        }
        assert!(p.passed.iter().all(|x| !x.taken));
    }

    /// Leaving by exit 104A.
    /// The exits up to it are listed, it last and outlined as taken; none
    /// after it.
    #[test]
    fn ahead_stops_at_exit_taken() {
        let m = &FREEWAY.map;
        let n = freeway_to(m.between('x', 'w', 0.5));
        let rows = n.exits_ahead(10);
        let names: Vec<(&str, bool)> = rows.iter().map(|r| (r.number.as_str(), r.taken)).collect();
        assert_eq!(names, vec![("", false), ("104A", true)]);
        assert_eq!(rows[1].text, "Lansing / Grand Ledge");
        assert!((rows[1].distance - 3500.0).abs() < 2.0);
        assert_eq!(rows[1].routes.iter().map(|r| (r.kind, r.number.as_str())).collect::<Vec<_>>(), vec![(SHIELD_STATE, "43")]);
    }

    /// The car past the first exit, part way along.
    /// Exits behind drop off; distances count from the car.
    #[test]
    fn ahead_from_progress() {
        let m = &FREEWAY.map;
        let mut n = freeway_to(m.between('v', 'u', 0.5));
        n.route.as_mut().unwrap().progress = 2000.0;
        let rows = n.exits_ahead(10);
        assert_eq!(rows.iter().map(|r| r.number.as_str()).collect::<Vec<_>>(), vec!["104A", "106"]);
        assert!((rows[0].distance - 1500.0).abs() < 2.0);
        assert!(rows[1].taken);
        assert_eq!(n.exits_ahead(1).len(), 1);
    }

    /// Off I 96 onto I 69 and off that.
    /// The junction listed as such, and the list goes on along I 69 to the
    /// exit leaving the freeways.
    #[test]
    fn through_junctions() {
        let m = &INTERCHANGE.map;
        let n = plan(&INTERCHANGE, m.between('a', 'b', 0.5), Some(90.0), m.between('y', 'z', 0.5));
        let rows = n.exits_ahead(10);
        let got: Vec<(u8, &str, bool)> = rows.iter().map(|r| (r.kind, r.number.as_str(), r.taken)).collect();
        assert_eq!(got, vec![(EXIT_JUNCTION, "101", true), (EXIT_INTERCHANGE, "70", true)]);
        assert_eq!(rows[0].routes.first().map(|r| (r.kind, r.number.as_str(), r.direction)), Some((SHIELD_INTERSTATE, "69", b'S')));
    }
}

mod exit_extraction {
    use super::*;

    /// A ramp through a rest area mapped as an area, back onto the
    /// freeway.
    /// A rest area row with the area's name.
    #[test]
    fn mapped_rest_area() {
        let Some(f) = areas() else { return };
        let rows = listed(f, "I94 E");
        assert_eq!(rows[0].0, EXIT_REST_AREA);
        assert_eq!(rows[0].1, "Grayling Rest Area");
    }

    /// A ramp off and back on with nothing mapped or signed.
    /// A parking area, found by its ramps alone.
    #[test]
    fn parking_area_by_ramps() {
        let Some(f) = areas() else { return };
        let rows = listed(f, "I94 E");
        assert_eq!((rows[1].0, rows[1].1.as_str()), (EXIT_PARKING_AREA, "Parking Area"));
    }

    /// An exit to a public road that also serves a rest area.
    /// An interchange row for the road, the area on it besides.
    #[test]
    fn interchange_with_area() {
        let Some(f) = areas() else { return };
        let row = listed(f, "I94 E").into_iter().find(|r| r.1 == "Dwyer Road").expect("Dwyer Road");
        assert_eq!(row.0, EXIT_INTERCHANGE);
        assert_eq!(row.3, EXIT_REST_AREA);
        assert_eq!(row.4, "Dwyer Junction Rest Area");
    }

    /// Exit 145 with its only ramp closed (`access=no`), and exit 150
    /// open.
    /// Exit 145 is kept, with where its ramp is signed for, and marked
    /// closed; exit 150 isn't.
    #[test]
    fn closed_exit_kept_as_closed() {
        let mut m = Map::grid(500.0, "a b c d e f g h
     q     r");
        m.way("abcdefgh", &[("highway", "motorway"), ("ref", "I 96")]);
        m.tag('c', &[("highway", "motorway_junction"), ("ref", "145")]);
        m.way("cq", &[("highway", "motorway_link"), ("access", "no"), ("destination", "Grand River Avenue;Brighton")]);
        m.tag('f', &[("highway", "motorway_junction"), ("ref", "150")]);
        m.way("fr", &[("highway", "motorway_link")]);
        m.way("qr", &[("highway", "primary"), ("name", "Grand River Avenue")]);
        let f = Fixture::build(&m);
        let g = f.routing();
        let s = |o: u32| string(g.exit_strings, o).to_owned();
        let c = &g.corridors[0];
        let rows: Vec<(String, String, u8)> = g.exits[c.exits[0] as usize..c.exits[1] as usize].iter().map(|e| (s(e.number), s(e.text), e.closed)).collect();
        assert!(rows.contains(&("145".into(), "Grand River Avenue / Brighton".into(), 1)), "{rows:?}");
        assert!(rows.iter().any(|r| r.0 == "150" && r.2 == 0), "{rows:?}");
    }

    /// A ramp off and back on, signed "Clare Rest Area", nothing mapped.
    /// A rest area row named as signed.
    #[test]
    fn rest_area_by_signs() {
        let mut m = Map::grid(500.0, "a b c d e f g h\n       q");
        m.way("abcdefgh", &[("highway", "motorway"), ("ref", "I 94")]);
        m.way("dq", &[("highway", "motorway_link"), ("destination", "Clare Rest Area")]);
        m.way("qe", &[("highway", "motorway_link")]);
        let f = Fixture::build(&m);
        let rows = listed(&f, "I94 E");
        assert_eq!((rows[0].0, rows[0].1.as_str()), (EXIT_REST_AREA, "Clare Rest Area"));
    }

    /// The same ramp at a numbered junction.
    /// Listed with its number, as the rest area signed.
    #[test]
    fn rest_area_by_signs_at_a_junction() {
        let mut m = Map::grid(500.0, "a b c d e f g h\n       q");
        m.way("abcdefgh", &[("highway", "motorway"), ("ref", "I 94")]);
        m.tag('d', &[("highway", "motorway_junction"), ("ref", "97")]);
        m.way("dq", &[("highway", "motorway_link"), ("destination", "Clare Rest Area")]);
        m.way("qe", &[("highway", "motorway_link")]);
        let f = Fixture::build(&m);
        let rows = listed(&f, "I94 E");
        assert_eq!((rows[0].0, rows[0].1.as_str(), rows[0].2.as_str()), (EXIT_REST_AREA, "Clare Rest Area", "97"), "{rows:?}");
    }

    /// Ramps signed only for weigh stations or police.
    /// Not listed: they aren't for cars.
    #[test]
    fn not_for_cars() {
        let mut m = Map::grid(500.0, "a b c d e f g h\n   p   q   r");
        m.way("abcdefgh", &[("highway", "motorway"), ("ref", "I 94")]);
        m.way("bp", &[("highway", "motorway_link"), ("destination", "Weigh Station")]);
        m.way("pc", &[("highway", "motorway_link")]);
        m.way("dq", &[("highway", "motorway_link"), ("destination", "Police")]);
        m.way("qe", &[("highway", "motorway_link")]);
        m.way("fr", &[("highway", "motorway_link")]);
        m.way("rg", &[("highway", "motorway_link")]);
        let f = Fixture::build(&m);
        let rows = listed(&f, "I94 E");
        assert_eq!(rows.len(), 1, "{rows:?}");
        assert_eq!(rows[0].0, EXIT_PARKING_AREA);
    }

    /// Freeways under 3 km, and Interstates by their number's parity.
    /// No corridor for a short one; even numbers run east or west, odd
    /// north or south.
    #[test]
    fn corridors() {
        let mut m = Map::grid(500.0, "a b c\n\ne f g h i j");
        m.way("abc", &[("highway", "motorway"), ("ref", "I 94")]);
        m.way("efghij", &[("highway", "motorway"), ("ref", "I 75")]);
        let f = Fixture::build(&m);
        let g = f.routing();
        let names: Vec<String> =
            g.corridors.iter().map(|c| format!("{}{} {}", c.kind as char, string(g.exit_strings, c.number), c.direction as char)).collect();
        assert_eq!(names, vec!["I75 S"]);
    }

    /// A tollway with no number, only a name, and an exit.
    /// A corridor by its name, the exit on it.
    #[test]
    fn named_freeway() {
        let mut m = Map::grid(500.0, "a b c d e f g h\n     q     r");
        m.way("abcdefgh", &[("highway", "motorway"), ("oneway", "yes"), ("name", "Dallas North Tollway")]);
        m.tag('c', &[("highway", "motorway_junction"), ("ref", "12")]);
        m.way("cq", &[("highway", "motorway_link"), ("oneway", "yes")]);
        m.way("qr", &[("highway", "primary"), ("name", "Belt Line Road")]);
        let f = Fixture::build(&m);
        let g = f.routing();
        let c = &g.corridors[0];
        assert_eq!((c.kind, string(g.exit_strings, c.number)), (annaiki_format::signs::SHIELD_NAMED, "Dallas North Tollway"));
        let e = &g.exits[c.exits[0] as usize];
        assert_eq!((string(g.exit_strings, e.number), string(g.exit_strings, e.text)), ("12", "Belt Line Road"));
    }
}

mod exit_list {
    use super::*;

    /// A ramp signed by `destination:ref` alone, a route and two bare
    /// numbers, as some of Mexico's are ("MEX 40;22;210").
    /// Toward the route; the numbers, of no network, aren't said.
    #[test]
    fn bare_numbers_in_a_ramps_refs() {
        let mut m = Map::grid_at([-84.55, 43.0], 500.0, "a b c d e f\n      g");
        m.way("abcdef", &[("highway", "motorway"), ("oneway", "yes"), ("ref", "I 96")]);
        m.tag('d', &[("highway", "motorway_junction"), ("ref", "12")]);
        m.way("dg", &[("highway", "motorway_link"), ("oneway", "yes"), ("destination:ref", "M 21;22;210")]);
        let f = Fixture::build(&m);
        let s = exit_step(&plan(&f, m.between('a', 'b', 0.3), Some(90.0), m.ll('g')));
        assert_eq!(s.destination, "M 21");
    }

    /// A state's freeway, TX 288, its exit list's header, within Texas.
    /// Its route carries its state, for Texas's marker.
    #[test]
    fn state_freeway_header_by_its_state() {
        let mut m = Map::grid_at([-95.38, 29.70], 500.0, "a b c d f g h i\n    e");
        let w = m.way("abcdfghi", &[("highway", "motorway"), ("oneway", "yes")]);
        m.relation(&[(Member::Way, w, "")], &[("type", "route"), ("route", "road"), ("network", "US:TX"), ("ref", "288")]);
        m.tag('c', &[("highway", "motorway_junction"), ("ref", "2")]);
        m.way("ce", &[("highway", "motorway_link"), ("oneway", "yes"), ("destination", "Bellaire")]);
        let ring = m.area(m.offset(m.origin, 1750.0, -300.0), 6000.0, 3000.0, &[]);
        m.relation(&[(Member::Way, ring, "outer")], &[("type", "boundary"), ("boundary", "administrative"), ("admin_level", "4"), ("ISO3166-2", "US-TX")]);
        let Some(f) = Fixture::build_with_tiles(&m) else { return };
        let mut ix = exit_index(&f);
        let (c, _) = ix.locate(m.between('a', 'b', 0.5), std::f64::consts::FRAC_PI_2).expect("on TX 288");
        let (route, _) = ix.corridor_route(c);
        assert_eq!((route.kind, route.number.as_str(), route.county.as_str()), (SHIELD_STATE, "288", "TX"));
    }

    /// On I 94 eastbound, 500 m in.
    /// Located on its corridor, 500 m along.
    #[test]
    fn locate() {
        let Some(f) = areas() else { return };
        let mut ix = exit_index(f);
        let m = &f.map;
        let (c, along) = ix.locate(m.between('a', 'b', 0.5), std::f64::consts::FRAC_PI_2).expect("on I 94");
        let (route, dir) = ix.corridor_route(c);
        assert_eq!((route.kind, route.number.as_str(), dir), (SHIELD_INTERSTATE, "94", b'E'));
        assert!((along - 500.0).abs() < 5.0, "along {along}");
    }

    /// Heading west on the eastbound carriageway, and 200 m off it.
    /// Not located.
    #[test]
    fn not_located() {
        let Some(f) = areas() else { return };
        let mut ix = exit_index(f);
        let m = &f.map;
        assert!(ix.locate(m.between('a', 'b', 0.5), -std::f64::consts::FRAC_PI_2).is_none());
        let mut ix = exit_index(f);
        assert!(ix.locate(m.offset(m.between('a', 'b', 0.5), 0.0, -200.0), std::f64::consts::FRAC_PI_2).is_none());
    }

    /// Between two carriageways 30 m apart, nearer the other one.
    /// The one already matched is kept; a fresh match takes the nearer.
    #[test]
    fn sticky() {
        let Some(f) = areas() else { return };
        let m = &f.map;
        let east = std::f64::consts::FRAC_PI_2;
        let between = m.offset(m.between('b', 'c', 0.5), 0.0, 18.0);
        let mut ix = exit_index(f);
        let i94 = ix.locate(m.between('a', 'b', 0.5), east).unwrap().0;
        assert_eq!(ix.corridor_route(i94).0.number, "94");
        assert_eq!(ix.locate(between, east).unwrap().0, i94);
        let mut fresh = exit_index(f);
        let c = fresh.locate(between, east).unwrap().0;
        assert_eq!(fresh.corridor_route(c).0.number, "96");
    }

    /// The exits ahead on I 94 from 500 m in.
    /// Nearest first, with their distances and kinds; at most as many as
    /// asked.
    #[test]
    fn ahead() {
        let Some(f) = areas() else { return };
        let ix = exit_index(f);
        let c = corridor(&ix, "I94 E");
        let rows = ix.ahead(c, 500.0, 10, |_| None);
        let got: Vec<(u8, f32)> = rows.iter().map(|r| (r.kind, r.distance)).collect();
        assert_eq!(got.len(), 4, "{got:?}");
        assert_eq!(got[0].0, EXIT_REST_AREA);
        assert!((got[0].1 - 500.0).abs() < 2.0);
        assert_eq!(got[1].0, EXIT_PARKING_AREA);
        assert_eq!((rows[2].number.as_str(), rows[2].kind), ("112", EXIT_INTERCHANGE));
        assert!(rows.windows(2).all(|w| w[0].distance < w[1].distance));
        assert_eq!(ix.ahead(c, 500.0, 2, |_| None).len(), 2);
        // Just past one, it's still listed (at 0 m); well past, it's gone.
        assert_eq!(ix.ahead(c, 1010.0, 10, |_| None)[0].distance, 0.0);
        assert_eq!(ix.ahead(c, 1100.0, 10, |_| None).len(), 3);
    }

    /// US 12 runs on I 94's carriageway.
    /// Both routes for the road, the Interstate first.
    #[test]
    fn concurrent() {
        let Some(f) = areas() else { return };
        let mut ix = exit_index(f);
        let m = &f.map;
        let (c, along) = ix.locate(m.between('a', 'b', 0.5), std::f64::consts::FRAC_PI_2).unwrap();
        let road: Vec<(u8, String, u8)> = ix.concurrent(c, along).into_iter().map(|(r, d)| (r.kind, r.number, d)).collect();
        assert_eq!(road, vec![(SHIELD_INTERSTATE, "94".to_owned(), b'E'), (SHIELD_US, "12".to_owned(), b'E')]);
    }

    /// The interchange at h, on US 26 by a rest area.
    /// The row has its route, and the area on a chip.
    #[test]
    fn area_chip() {
        let Some(f) = areas() else { return };
        let ix = exit_index(f);
        let c = corridor(&ix, "I94 E");
        let row = ix.ahead(c, 0.0, 10, |_| None).into_iter().find(|r| r.text == "Dwyer Road").expect("Dwyer Road");
        assert_eq!(row.kind, EXIT_INTERCHANGE);
        assert_eq!(row.routes.iter().map(|r| (r.kind, r.number.as_str())).collect::<Vec<_>>(), vec![(SHIELD_US, "26")]);
        assert_eq!((row.area, row.area_name.as_str()), (EXIT_REST_AREA, "Dwyer Junction Rest Area"));
    }

    /// Ontario's 401 as a corridor.
    /// Its route's kind is metric: the list is in kilometres.
    #[test]
    fn canadian_corridor_metric() {
        let mut m = Map::grid_at([-79.60, 43.70], 500.0, "a b c d e f g h\n         x w");
        let w = m.way("abcdefgh", &[("highway", "motorway")]);
        m.relation(&[(Member::Way, w, "")], &[("type", "route"), ("route", "road"), ("network", "CA:ON:primary"), ("ref", "401")]);
        m.tag('e', &[("highway", "motorway_junction"), ("ref", "365")]);
        m.way("ex", &[("highway", "motorway_link")]);
        m.way("xw", &[("highway", "primary"), ("name", "Hurontario Street")]);
        let f = Fixture::build(&m);
        let g = f.routing();
        let c = &g.corridors[0];
        assert_eq!((c.kind, string(g.exit_strings, c.number), c.direction), (SHIELD_ON_KINGS, "401", b'E'));
        assert!(metric(c.kind));
        assert_eq!(listed(&f, "O401 E")[0].2, "365");
    }
}

mod panels {
    use super::*;

    /// The car following its fix at `at`, heading `heading` degrees.
    fn following(f: &Fixture, at: [f64; 2], heading: f64) -> Sim {
        let mut sim = Sim::new(f, at);
        sim.app.following = true;
        sim.fix(at, heading);
        sim.run(0.2);
        sim
    }

    /// Driving east on I 94 with no route.
    /// The exit list shows, down the right of the screen.
    #[test]
    fn exit_list_on_freeway() {
        let Some(f) = areas() else { return };
        let sim = following(f, f.map.between('a', 'b', 0.5), 90.0);
        let r = sim.exit_rect.expect("an exit list");
        assert!(sim.exit_parts.1 >= 2, "{:?}", sim.exit_parts);
        let w = sim.app.camera.viewport[0] as f32;
        assert!(r[2] <= w && r[2] > w - 20.0 && r[0] > w * 0.5, "{r:?}");
        assert_eq!(sim.guidance_parts, (0, 0));
    }

    /// Off the freeway, and on it the wrong way.
    /// No exit list.
    #[test]
    fn no_exit_list_off_freeway() {
        let Some(f) = areas() else { return };
        let m = &f.map;
        assert!(following(f, m.between('s', 't', 0.9), 135.0).exit_rect.is_none());
        assert!(following(f, m.between('a', 'b', 0.5), 270.0).exit_rect.is_none());
    }

    /// Driving a route off the freeway at Dwyer Road.
    /// The guidance card shows top left; the exit list shows the route's
    /// exits, the last outlined.
    #[test]
    fn guidance_card_while_navigating() {
        let Some(f) = areas() else { return };
        let m = &f.map;
        let from = m.between('a', 'b', 0.5);
        let mut sim = following(f, from, 90.0);
        assert!(sim.nav_mut().plan(from, Some(90.0), m.between('s', 't', 0.6)));
        sim.run(0.2);
        assert!(sim.guidance_parts.1 > 0);
        assert!(sim.guidance_bottom > 0.0);
        assert!(sim.exit_rect.is_some());
        let rows = sim.nav().exits_ahead(10);
        assert!(rows.last().unwrap().taken && rows.last().unwrap().text == "Dwyer Road", "{:?}", rows.iter().map(|r| &r.text).collect::<Vec<_>>());
    }

    /// The route driven to its end.
    /// The guidance card goes on arrival.
    #[test]
    fn card_gone_on_arrival() {
        let Some(f) = areas() else { return };
        let m = &f.map;
        let from = m.between('a', 'b', 0.5);
        let mut sim = following(f, from, 90.0);
        assert!(sim.nav_mut().plan(from, Some(90.0), m.between('g', 'h', 0.2)));
        sim.run(0.1);
        assert!(sim.guidance_parts.1 > 0, "a card for arriving");
        sim.drive_to_end(40.0);
        sim.run(0.2);
        assert!(sim.nav().route.as_ref().unwrap().arrived());
        assert_eq!(sim.guidance_parts, (0, 0));
        assert_eq!(sim.guidance_bottom, 0.0);
    }

    /// Approaching a turn with tagged lanes, from far off and then within
    /// its advance distance.
    /// The lane panel joins the card only once within it.
    #[test]
    fn lanes_within_advance() {
        let mut m = Map::grid(
            100.0,
            "
                      n
            s       k c   e
                    d
            ",
        );
        m.way("sk", &[("highway", "secondary"), ("oneway", "yes"), ("name", "Long Road")]);
        m.way("kc", &[("highway", "secondary"), ("oneway", "yes"), ("name", "Long Road"), ("turn:lanes", "left|through")]);
        m.way("kd", &[("highway", "residential"), ("name", "Side Street")]);
        m.way("cn", &[("highway", "secondary"), ("name", "Cross Road")]);
        m.way("ce", &[("highway", "secondary"), ("name", "Long Road")]);
        let Some(f) = Fixture::build_with_tiles(&m) else { return };
        let from = m.between('s', 'k', 0.05);
        let mut sim = following(&f, from, 90.0);
        assert!(sim.nav_mut().plan(from, Some(90.0), m.between('c', 'n', 0.5)));
        sim.run(0.1);
        let (far, s) = (sim.guidance_parts.1, sim.nav().next_step().map(|(s, d)| (s.advance, d)).unwrap());
        assert!(s.1 > s.0 + 100.0, "starts beyond the advance: {s:?}");
        sim.drive(s.1 - s.0 + 20.0, 15.0);
        let (_, d) = sim.nav().next_step().unwrap();
        assert!(d < s.0, "within the advance: {d} {s:?}");
        assert!(sim.guidance_parts.1 > far, "lane panel: {far} → {}", sim.guidance_parts.1);
    }
}
