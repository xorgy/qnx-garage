//! Lane assist: the lanes a step shows, read from OSM as the wiki's Lane
//! assist examples tag them, and from the common lower-quality taggings of
//! the same places.

use annaiki::nav::Nav;
use annaiki_itest::fixture::Fixture;
use annaiki_itest::map::Map;
use annaiki_route::guidance::*;
use std::sync::LazyLock;

fn plan(f: &Fixture, from: [f64; 2], heading: f64, to: [f64; 2]) -> Nav {
    let mut n = f.nav();
    assert!(n.plan(from, Some(heading), to), "no route");
    n
}

fn steps(n: &Nav) -> Vec<Step> {
    n.route.as_ref().unwrap().steps.clone()
}

/// The steps between departing and arriving.
fn turns(n: &Nav) -> Vec<Step> {
    let s = steps(n);
    s[1..s.len() - 1].to_vec()
}

fn taken(s: &Step) -> Vec<u16> {
    s.lanes.iter().map(|l| l.taken).collect()
}

fn arrows(s: &Step) -> Vec<u16> {
    s.lanes.iter().map(|l| l.arrows).collect()
}

/// A motorway exit, 100 m a cell: two lanes, then three to the junction at
/// c with the third for the exit; on, two lanes signed for Apeldoorn, and
/// the ramp for Barneveld (Lane assist/Examples/Motorway exit). With
/// `drop`, three lanes before too: the third an exit only lane. A left
/// exit follows at d.
fn exit(drop: bool) -> Fixture {
    let mut m = Map::grid(
        100.0,
        "
                            l   z
        a     b   c   d           e

                        x   y
        ",
    );
    m.way("de", &[("highway", "motorway"), ("ref", "A 1"), ("lanes", "2")]);
    m.way("dl", &[("highway", "motorway_link"), ("lanes", "1")]);
    m.way("lz", &[("highway", "primary"), ("name", "Dorpsstraat")]);
    let before = if drop { "3" } else { "2" };
    let a = m.ll('a');
    m.node('q', m.offset(a, -3000.0, 0.0));
    m.way("qab", &[("highway", "motorway"), ("ref", "A 1"), ("lanes", before)]);
    m.way("bc", &[("highway", "motorway"), ("ref", "A 1"), ("lanes", "3"), ("turn:lanes", "none|none|slight_right")]);
    m.tag('c', &[("highway", "motorway_junction"), ("ref", "15")]);
    m.way("cd", &[("highway", "motorway"), ("ref", "A 1"), ("lanes", "2"), ("destination", "Apeldoorn;Hengelo"), ("destination:ref", "A 1")]);
    m.way("cx", &[("highway", "motorway_link"), ("lanes", "1"), ("junction:ref", "15"), ("destination", "Barneveld;Ede;Arnhem"), ("destination:ref", "A 30")]);
    m.way("xy", &[("highway", "primary"), ("name", "Stationsweg")]);
    Fixture::build(&m)
}

static EXIT: LazyLock<Fixture> = LazyLock::new(|| exit(false));
static EXIT_ONLY: LazyLock<Fixture> = LazyLock::new(|| exit(true));

mod motorway_exit {
    use super::*;

    /// Taking the exit from the deceleration lane's stretch.
    /// The exit step lights the third lane only, by its slight right arrow.
    #[test]
    fn exit_lane() {
        let m = &EXIT.map;
        let t = turns(&plan(&EXIT, m.between('a', 'b', 0.2), 90.0, m.between('x', 'y', 0.5)));
        assert!(matches!(t[0].kind, Kind::Exit(false)), "{:?}", t[0].kind);
        assert_eq!(t[0].exit, "15");
        assert_eq!(taken(&t[0]), vec![0, 0, LANE_SLIGHT_RIGHT]);
    }

    /// Staying on past an exit whose lane was added for it.
    /// No step: the lanes that went on still go on.
    #[test]
    fn added_lane_no_step() {
        let m = &EXIT.map;
        assert!(turns(&plan(&EXIT, m.between('a', 'b', 0.2), 90.0, m.between('c', 'd', 0.7))).is_empty());
    }

    /// Staying on past an exit taking a lane that went on before (three
    /// lanes, then the third for the exit only).
    /// A step to keep left, lighting the two lanes that go on, signed as
    /// the road on is.
    #[test]
    fn exit_only_lane() {
        let m = &EXIT_ONLY.map;
        let t = turns(&plan(&EXIT_ONLY, m.between('a', 'b', 0.2), 90.0, m.between('c', 'd', 0.7)));
        assert_eq!(t.len(), 1, "{t:?}");
        assert_eq!(t[0].kind, Kind::Keep(true));
        assert!(t[0].freeway);
        assert_eq!(t[0].destination, "Apeldoorn / Hengelo");
        assert_eq!(taken(&t[0]), vec![LANE_THROUGH, LANE_THROUGH, 0]);
    }

    /// Past the same exit only lane to the left exit just after.
    /// No step to keep left: the left exit's, announced by then, says so.
    #[test]
    fn exit_only_lane_under_next_step() {
        let m = &EXIT_ONLY.map;
        let t = turns(&plan(&EXIT_ONLY, m.between('a', 'b', 0.2), 90.0, m.between('l', 'z', 0.5)));
        assert!(matches!(t[0].kind, Kind::Exit(true)), "{:?}", t.iter().map(|s| s.kind).collect::<Vec<_>>());
    }
}

/// Exit 115 (Lane assist/Examples/Motorway Deceleration Lane at Exit): two
/// lanes marked none|through;slight_right, then the deceleration lane's
/// three (placed right of the first) to the junction at d.
static DECELERATION: LazyLock<Fixture> = LazyLock::new(|| {
    let mut m = Map::grid(
        100.0,
        "
        a   b   c   d   e

                          x   y
        ",
    );
    let a = m.ll('a');
    m.node('q', m.offset(a, -3000.0, 0.0));
    m.way("qab", &[("highway", "motorway"), ("ref", "A 9"), ("lanes", "2")]);
    m.way("bc", &[("highway", "motorway"), ("ref", "A 9"), ("lanes", "2"), ("turn:lanes", "none|through;slight_right")]);
    m.way(
        "cd",
        &[("highway", "motorway"), ("ref", "A 9"), ("lanes", "3"), ("turn:lanes", "none|through|slight_right"), ("placement", "right_of:1")],
    );
    m.tag('d', &[("highway", "motorway_junction"), ("ref", "115")]);
    m.way("de", &[("highway", "motorway"), ("ref", "A 9"), ("lanes", "2")]);
    m.way("dx", &[("highway", "motorway_link"), ("lanes", "1"), ("destination", "Mautern"), ("destination:ref", "B113")]);
    m.way("xy", &[("highway", "primary"), ("name", "Hauptstrasse")]);
    Fixture::build(&m)
});

mod deceleration_lane {
    use super::*;

    /// Taking exit 115.
    /// The deceleration lane alone leads off; the step names Mautern.
    #[test]
    fn exit() {
        let m = &DECELERATION.map;
        let t = turns(&plan(&DECELERATION, m.between('a', 'b', 0.2), 90.0, m.between('d', 'x', 0.8)));
        assert_eq!(t[0].exit, "115");
        assert_eq!(t[0].destination, "Mautern");
        assert_eq!(taken(&t[0]), vec![0, 0, LANE_SLIGHT_RIGHT]);
    }

    /// Going on past it.
    /// No step: the deceleration lane was added.
    #[test]
    fn on() {
        let m = &DECELERATION.map;
        assert!(turns(&plan(&DECELERATION, m.between('a', 'b', 0.2), 90.0, m.between('d', 'e', 0.8))).is_empty());
    }
}

/// A parallel carriageway's three lanes (Lane assist/Examples/Motorway No
/// Lane Changing), its left lane barred from changing over the last 400 m
/// before it splits at c: two lanes to the A9, one on as the A1.
static NO_CHANGE: LazyLock<Fixture> = LazyLock::new(|| {
    let mut m = Map::grid(
        100.0,
        "
        a       b   c   d

                            x
        ",
    );
    let lanes = [("highway", "motorway_link"), ("oneway", "yes"), ("ref", "A1"), ("lanes", "3"), ("turn:lanes", "through|slight_right|slight_right")];
    m.way("ab", &lanes);
    let mut barred = lanes.to_vec();
    barred.push(("change:lanes", "no|not_left|yes"));
    m.way("bc", &barred);
    m.way("cx", &[("highway", "motorway_link"), ("oneway", "yes"), ("lanes", "2"), ("destination:ref", "A9"), ("turn:lanes", "slight_right|slight_right")]);
    m.way("cd", &[("highway", "motorway_link"), ("oneway", "yes"), ("ref", "A1"), ("lanes", "1")]);
    Fixture::build(&m)
});

mod no_lane_changing {
    use super::*;

    /// Bearing right for the A9.
    /// The two right lanes, announced before the barred stretch begins.
    #[test]
    fn announced_before_barred_stretch() {
        let m = &NO_CHANGE.map;
        let t = turns(&plan(&NO_CHANGE, m.ll('a'), 90.0, m.between('c', 'x', 0.8)));
        assert_eq!(t[0].kind, Kind::Keep(false));
        assert_eq!(taken(&t[0]), vec![0, LANE_SLIGHT_RIGHT, LANE_SLIGHT_RIGHT]);
        assert!(t[0].advance > 450.0, "advance {}", t[0].advance);
    }
}

/// A motorway's four lanes signed lane by lane (Lane assist/Examples/
/// Destination, sophisticated variant), splitting at b: left for the A1
/// to Salzburg, right for the A7 to Linz; the third lane for both.
static SIGNED: LazyLock<Fixture> = LazyLock::new(|| {
    let mut m = Map::grid(
        100.0,
        "
                                l



        a       b


                                r
        ",
    );
    m.way(
        "ab",
        &[
            ("highway", "motorway"),
            ("lanes", "4"),
            ("destination:lanes", "Salzburg;Graz|Salzburg;Graz;Passau;Ansfelden;Flughafen|Passau;Ansfelden;Flughafen;Praha;Freistadt;Linz|Praha;Freistadt;Linz"),
            ("destination:ref:lanes", "A1|A1|A1;A7|A7"),
        ],
    );
    m.way("bl", &[("highway", "motorway"), ("lanes", "3"), ("ref", "A1"), ("destination", "Salzburg;Graz;Passau;Ansfelden;Flughafen"), ("destination:ref", "A1")]);
    m.way("br", &[("highway", "motorway"), ("lanes", "2"), ("ref", "A7"), ("destination", "Praha;Freistadt;Linz"), ("destination:ref", "A7")]);
    Fixture::build(&m)
});

mod lane_destinations {
    use super::*;

    fn to(arm: char) -> Step {
        let m = &SIGNED.map;
        turns(&plan(&SIGNED, m.between('a', 'b', 0.2), 90.0, m.between('b', arm, 0.8)))[0].clone()
    }

    /// Left for Salzburg, no lane marked.
    /// The three lanes signed for it, the third also showing the way right.
    #[test]
    fn left_branch() {
        let s = to('l');
        assert_eq!(s.kind, Kind::Keep(true));
        assert_eq!(s.lanes.iter().map(Lane::valid).collect::<Vec<_>>(), vec![true, true, true, false]);
        assert_eq!(arrows(&s), vec![LANE_SLIGHT_LEFT, LANE_SLIGHT_LEFT, LANE_SLIGHT_LEFT | LANE_SLIGHT_RIGHT, LANE_SLIGHT_RIGHT]);
        assert_eq!(taken(&s)[2], LANE_SLIGHT_LEFT);
    }

    /// Right for Linz.
    /// The two lanes signed for it.
    #[test]
    fn right_branch() {
        let s = to('r');
        assert_eq!(s.lanes.iter().map(Lane::valid).collect::<Vec<_>>(), vec![false, false, true, true]);
        assert_eq!(taken(&s), vec![0, 0, LANE_SLIGHT_RIGHT, LANE_SLIGHT_RIGHT]);
    }
}

/// Crossroads at c, a one-way approach from the south tagged `tags`.
fn cross(tags: &[(&str, &str)]) -> Fixture {
    let mut m = Map::grid(
        50.0,
        "
            n

        w   c   e


            s
        ",
    );
    let mut t = vec![("highway", "secondary"), ("oneway", "yes"), ("name", "South Avenue")];
    t.extend_from_slice(tags);
    m.way("sc", &t);
    m.way("cn", &[("highway", "secondary"), ("name", "North Avenue")]);
    m.way("cw", &[("highway", "secondary"), ("name", "West Avenue")]);
    m.way("ce", &[("highway", "secondary"), ("name", "East Avenue")]);
    Fixture::build(&m)
}

fn cross_to(f: &Fixture, arm: char) -> Step {
    let m = &f.map;
    steps(&plan(f, m.between('s', 'c', 0.2), 0.0, m.between('c', arm, 0.6)))[1].clone()
}

mod lanes_for_others {
    use super::*;

    /// A bike lane among the marked lanes (Clark Street, Stevens Point:
    /// left;through|through||right, the third designated for bicycles,
    /// three lanes counted).
    /// Three lanes shown, the bike lane left out: right from the right
    /// one, left from the left.
    #[test]
    fn bike_lane_left_out() {
        let f = cross(&[("lanes", "3"), ("turn:lanes", "left;through|through||right"), ("bicycle:lanes", "yes|yes|designated|yes")]);
        assert_eq!(taken(&cross_to(&f, 'e')), vec![0, 0, LANE_RIGHT]);
        assert_eq!(taken(&cross_to(&f, 'w')), vec![LANE_LEFT, 0, 0]);
    }

    /// A bus-only left lane, closed to everything else (Hespeler Road:
    /// access:lanes=no||, bus:lanes=designated|yes|yes). Turning left.
    /// Two lanes shown; the left of them, unmarked, lit for the turn.
    #[test]
    fn bus_only_lane_left_out() {
        let f = cross(&[("lanes", "3"), ("turn:lanes", "left||"), ("access:lanes", "no||"), ("bus:lanes", "designated|yes|yes")]);
        let s = cross_to(&f, 'w');
        assert_eq!(s.lanes.len(), 2);
        assert_eq!(taken(&s), vec![LANE_LEFT, 0]);
    }

    /// A bus lane cars may turn from (bus:lanes=||designated) on a
    /// left|through;right|right approach.
    /// Turning right, the lane beside it is lit, the bus lane shown but
    /// not; where it's the only lane there, it's lit.
    #[test]
    fn bus_lane_reserved() {
        let f = cross(&[("lanes", "3"), ("turn:lanes", "left|through;right|right"), ("bus:lanes", "||designated")]);
        let s = cross_to(&f, 'e');
        assert_eq!(taken(&s), vec![0, LANE_RIGHT, 0]);
        assert!(s.lanes[2].reserved);
        let f = cross(&[("lanes", "3"), ("turn:lanes", "left|through|right"), ("bus:lanes", "||designated")]);
        assert_eq!(taken(&cross_to(&f, 'e')), vec![0, 0, LANE_RIGHT]);
    }

    /// A carpool lane on the left (hov:lanes=designated||) of a
    /// left|left;through|through approach. Turning left.
    /// The carpool lane isn't lit.
    #[test]
    fn carpool_lane_reserved() {
        let f = cross(&[("lanes", "3"), ("turn:lanes", "left|left;through|through"), ("hov:lanes", "designated||")]);
        assert_eq!(taken(&cross_to(&f, 'w')), vec![0, LANE_LEFT, 0]);
    }
}

mod lane_tags {
    use super::*;

    /// Misspellings and synonyms in quantity among `turn:lanes` values.
    /// Read as the value meant.
    #[test]
    fn misspellings() {
        assert_eq!(parse_lanes("straight|Left|merge_left|throught"), vec![LANE_THROUGH, LANE_LEFT, LANE_MERGE_LEFT, LANE_THROUGH]);
        assert_eq!(parse_lanes("next_right|u_turn"), vec![LANE_THROUGH, LANE_REVERSE]);
    }

    /// `turn=left` on a two-lane approach: the same for every lane.
    /// Both lanes lit for the left turn.
    #[test]
    fn turn_for_every_lane() {
        let f = cross(&[("lanes", "2"), ("turn", "left")]);
        assert_eq!(taken(&cross_to(&f, 'w')), vec![LANE_LEFT, LANE_LEFT]);
    }

    /// Marks for another junction: left|through tagged up to a fork with
    /// no left, the route keeping left (straight on).
    /// No lanes: the left arrow can't be for this fork.
    #[test]
    fn marks_that_dont_fit() {
        let mut m = Map::grid(
            50.0,
            "
            n r



            c



            s
            ",
        );
        m.way("sc", &[("highway", "secondary"), ("oneway", "yes"), ("lanes", "2"), ("turn:lanes", "left|through")]);
        m.way("cn", &[("highway", "secondary"), ("name", "North Avenue")]);
        m.way("cr", &[("highway", "secondary"), ("name", "Fork Road")]);
        let f = Fixture::build(&m);
        let t = turns(&plan(&f, m.between('s', 'c', 0.2), 0.0, m.between('c', 'n', 0.8)));
        assert!(matches!(t[0].kind, Kind::Keep(true) | Kind::Continue), "{:?}", t[0].kind);
        assert!(t[0].lanes.is_empty(), "{}", lanes_text(&t[0].lanes));
    }

    /// `turn:lanes` with no direction on a two-way road, approached from
    /// each end (as OSRM reads it).
    /// Both ways have its lanes.
    #[test]
    fn two_way_plain_both_ways() {
        let mut m = Map::grid(
            50.0,
            "
                n             q

            w   c             d   e


                s             t
            ",
        );
        m.way("cd", &[("highway", "tertiary"), ("name", "Mid Street"), ("lanes", "4"), ("turn:lanes", "left|through;right")]);
        for (a, b) in [("cn", "North Avenue"), ("cs", "South Avenue"), ("cw", "West Avenue"), ("dq", "Q Street"), ("dt", "T Street"), ("de", "E Street")] {
            m.way(a, &[("highway", "tertiary"), ("name", b)]);
        }
        let f = Fixture::build(&m);
        // Eastbound at d, turning left (north).
        let east = turns(&plan(&f, m.between('c', 'd', 0.3), 90.0, m.between('d', 'q', 0.6)));
        assert_eq!(taken(&east[0]), vec![LANE_LEFT, 0]);
        // Westbound at c, turning left (south).
        let west = turns(&plan(&f, m.between('c', 'd', 0.7), 270.0, m.between('c', 's', 0.6)));
        assert_eq!(taken(&west[0]), vec![LANE_LEFT, 0]);
    }
}

/// A five-lane road with a centre turn lane (lanes:both_ways=1,
/// turn:lanes:both_ways=left), one way from a to b, past a side street
/// either side at k, the way not split there.
static CENTRE: LazyLock<Fixture> = LazyLock::new(|| {
    let mut m = Map::grid(
        50.0,
        "
                n
        a       k       b
                s
        ",
    );
    m.way(
        "akb",
        &[
            ("highway", "primary"),
            ("name", "Long Road"),
            ("lanes", "5"),
            ("lanes:forward", "2"),
            ("lanes:backward", "2"),
            ("lanes:both_ways", "1"),
            ("turn:lanes:both_ways", "left"),
        ],
    );
    m.way("kn", &[("highway", "residential"), ("name", "North Street")]);
    m.way("ks", &[("highway", "residential"), ("name", "South Street")]);
    Fixture::build(&m)
});

mod centre_turn_lane {
    use super::*;

    /// Eastbound, turning left mid-way along it.
    /// The centre lane, first of three, lit.
    #[test]
    fn left_from_centre() {
        let m = &CENTRE.map;
        let t = turns(&plan(&CENTRE, m.between('a', 'k', 0.2), 90.0, m.between('k', 'n', 0.8)));
        assert_eq!(taken(&t[0]), vec![LANE_LEFT, 0, 0]);
    }

    /// Westbound, turning left the other way.
    /// The centre lane again, first from that side.
    #[test]
    fn left_from_centre_other_way() {
        let m = &CENTRE.map;
        let t = turns(&plan(&CENTRE, m.between('k', 'b', 0.8), 270.0, m.between('k', 's', 0.8)));
        assert_eq!(taken(&t[0]), vec![LANE_LEFT, 0, 0]);
    }

    /// Eastbound, turning right.
    /// The right lane, the centre lane not.
    #[test]
    fn right_not_from_centre() {
        let m = &CENTRE.map;
        let t = turns(&plan(&CENTRE, m.between('a', 'k', 0.2), 90.0, m.between('k', 's', 0.8)));
        assert_eq!(taken(&t[0]), vec![0, 0, LANE_RIGHT]);
    }
}

mod tagged_short {
    use super::*;

    /// One-way approach tagged left|through|through, ending at a split
    /// with no other road `gap` m before the junction; the rest untagged
    /// with `lanes` lanes.
    fn split_short(gap: f64, lanes: &str) -> Step {
        let mut m = Map::grid(
            10.0,
            "
            w    c    e
            ",
        );
        let c = m.ll('c');
        m.node('k', m.offset(c, 0.0, -gap));
        m.node('s', m.offset(c, 0.0, -gap - 300.0));
        m.node('n', m.offset(c, 0.0, 100.0));
        m.way("sk", &[("highway", "secondary"), ("oneway", "yes"), ("lanes", "3"), ("turn:lanes", "left|through|through")]);
        m.way("kc", &[("highway", "secondary"), ("oneway", "yes"), ("lanes", lanes)]);
        m.way("wc", &[("highway", "secondary"), ("name", "West Avenue")]);
        m.way("ce", &[("highway", "secondary"), ("name", "East Avenue")]);
        m.way("cn", &[("highway", "secondary"), ("name", "North Avenue")]);
        let f = Fixture::build(&m);
        steps(&plan(&f, m.offset(c, 0.0, -gap - 250.0), 0.0, m.between('c', 'w', 0.5)))[1].clone()
    }

    /// The untagged rest 300 m long, three lanes.
    /// The lanes come from the tagged road before.
    #[test]
    fn across_plain_split() {
        assert_eq!(taken(&split_short(300.0, "3")), vec![LANE_LEFT, 0, 0]);
    }

    /// The same, the rest two lanes.
    /// No lanes: they changed after the tagged road.
    #[test]
    fn not_when_lanes_change() {
        assert!(split_short(300.0, "2").lanes.is_empty());
    }
}

mod slip_lane {
    use super::*;

    /// A one-way road tagged left|left|none|none to its far junction,
    /// with a slip lane forking right from it at k, the road not split
    /// there.
    fn fixture() -> Fixture {
        let mut m = Map::grid(
            50.0,
            "
                    n
            w       c       e

                        j
                    k

                    s
            ",
        );
        m.way("skc", &[("highway", "primary"), ("oneway", "yes"), ("name", "Annapolis Road"), ("lanes", "4"), ("turn:lanes", "left|left|none|none")]);
        m.way("kje", &[("highway", "primary_link"), ("oneway", "yes")]);
        m.way("wce", &[("highway", "primary"), ("name", "Cross Road")]);
        m.way("cn", &[("highway", "primary"), ("name", "North Road")]);
        Fixture::build(&m)
    }

    /// Taking the slip lane.
    /// Its lanes, the right one lit for it.
    #[test]
    fn slip_lane_lanes() {
        let f = fixture();
        let m = &f.map;
        let t = turns(&plan(&f, m.between('s', 'k', 0.3), 0.0, m.between('j', 'e', 0.9)));
        assert_eq!(t[0].lanes.last().map(Lane::valid), Some(true), "{}", lanes_text(&t[0].lanes));
        assert!(!t[0].lanes[0].valid());
    }

    /// Going on to turn left at the junction.
    /// The two left lanes.
    #[test]
    fn far_junction_lanes() {
        let f = fixture();
        let m = &f.map;
        let t = turns(&plan(&f, m.between('s', 'k', 0.3), 0.0, m.between('w', 'c', 0.3)));
        let last = t.last().unwrap();
        assert_eq!(taken(last), vec![LANE_LEFT, LANE_LEFT, 0, 0]);
    }
}

mod signs {
    use super::*;

    /// A ramp signed by street and "TO" route only (destination:street,
    /// destination:ref:to), off a split exit 12 whose ramps carry 12A and
    /// 12B; a two-way road carrying a plain `destination`.
    fn fixture() -> Fixture {
        let mut m = Map::grid(
            100.0,
            "
            a     c       d

                    j
                      k   b

                      z
            ",
        );
        let a = m.ll('a');
        m.node('q', m.offset(a, -3000.0, 0.0));
        m.way("qacd", &[("highway", "motorway"), ("ref", "I 96")]);
        m.tag('c', &[("highway", "motorway_junction"), ("ref", "12")]);
        m.way("cj", &[("highway", "motorway_link")]);
        m.way("jk", &[("highway", "motorway_link"), ("junction:ref", "12B"), ("destination:street", "Grand River Avenue"), ("destination:ref:to", "I 75")]);
        m.way("jz", &[("highway", "motorway_link"), ("junction:ref", "12A"), ("destination", "Lansing")]);
        m.way("kb", &[("highway", "primary"), ("name", "Grand River Avenue"), ("destination", "Nowhere")]);
        Fixture::build(&m)
    }

    /// Taking 12B.
    /// The exit at c is 12; the ramp's fork names 12B, Grand River Avenue
    /// and "TO" I-75; the two-way road's plain destination isn't read.
    #[test]
    fn split_ramp() {
        let f = fixture();
        let m = &f.map;
        let t = turns(&plan(&f, m.between('a', 'c', 0.3), 90.0, m.between('k', 'b', 0.8)));
        assert_eq!(t[0].exit, "12");
        let fork = t.iter().find(|s| s.exit == "12B").expect("12B");
        assert_eq!(fork.destination, "Grand River Avenue");
        assert_eq!(fork.to_routes.iter().map(|r| r.number.as_str()).collect::<Vec<_>>(), vec!["75"]);
        assert!(t.iter().all(|s| s.destination != "Nowhere"));
    }
}

mod ramp_numbers {
    use super::*;
    use annaiki_format::exits::string;

    /// An exit whose junction node has no number, its ramp tagged
    /// junction:ref=7.
    /// The freeway's exit list numbers it 7.
    #[test]
    fn number_from_ramp() {
        let mut m = Map::grid(
            100.0,
            "
            a     c       d

                      k   b
            ",
        );
        let a = m.ll('a');
        m.node('q', m.offset(a, -3000.0, 0.0));
        m.way("qacd", &[("highway", "motorway"), ("ref", "I 96")]);
        m.tag('c', &[("highway", "motorway_junction")]);
        m.way("ck", &[("highway", "motorway_link"), ("junction:ref", "7")]);
        m.way("kb", &[("highway", "primary"), ("name", "Grand River Avenue")]);
        let f = Fixture::build(&m);
        let g = f.routing();
        let numbers: Vec<&str> = g.exits.iter().map(|e| string(g.exit_strings, e.number)).collect();
        assert_eq!(numbers, vec!["7"]);
    }
}
