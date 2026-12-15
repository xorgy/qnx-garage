//! Routing: the car profile, turns and restrictions, preferences, snapping
//! and the overlay, through the routing file the toolchain builds.

use annaiki_itest::fixture::Fixture;
use annaiki_itest::map::{Map, e7, meters};
use annaiki_itest::pbf::Kind;
use annaiki_route::file::*;
use annaiki_route::metric::{Metric, Objective, PRECOMPUTED, Preferences};
use annaiki_route::overlay::{self, Weights};
use annaiki_route::plan::{self, Route, Snap};
use annaiki_route::query::{Query, dijkstra};

struct Net {
    f: Fixture,
    g: &'static Routing<'static>,
}

fn net(m: &Map) -> Net {
    let f = Fixture::build(m);
    let g = f.routing();
    Net { f, g }
}

const FASTEST: Preferences = PRECOMPUTED[0];

fn prefs(objective: Objective) -> Preferences {
    Preferences { objective, ..FASTEST }
}

impl Net {
    fn weights(&self, p: Preferences) -> Weights<'static> {
        match annaiki_route::metric::precomputed(p) {
            Some(k) => Weights::precomputed(self.g, k).expect("precomputed weights"),
            None => overlay::customize(self.g, &Metric::new(self.g, p)),
        }
    }

    fn snap(&self, ll: [f64; 2], heading: Option<f64>) -> Snap {
        plan::snap(self.g, e7(ll), heading).expect("a road nearby")
    }

    /// A destination on its road.
    fn to(&self, ll: [f64; 2]) -> Snap {
        plan::snap_destination(self.g, e7(ll)).expect("a road nearby")
    }

    fn route_with(&self, p: Preferences, from: [f64; 2], heading: Option<f64>, to: [f64; 2]) -> Option<Route> {
        let (a, b) = (self.snap(from, heading), self.to(to));
        plan::plan(self.g, &self.weights(p), p, a, heading, b, &mut Query::default())
    }

    fn route(&self, from: [f64; 2], heading: Option<f64>, to: [f64; 2]) -> Option<Route> {
        self.route_with(FASTEST, from, heading, to)
    }

    fn name(&self, s: u32) -> &str {
        self.g.str(self.g.ways[self.g.edge_of(s).way as usize].name)
    }

    /// The roads a route drives, by name, each once per stretch.
    fn roads(&self, r: &Route) -> Vec<String> {
        let mut out: Vec<String> = Vec::new();
        for &s in &r.segments {
            let n = self.name(s).to_owned();
            if out.last() != Some(&n) {
                out.push(n);
            }
        }
        out
    }

    /// The first edge of the way named `name`.
    fn edge(&self, name: &str) -> &'static Edge {
        let g = self.g;
        g.edges.iter().find(|e| g.str(g.ways[e.way as usize].name) == name).unwrap_or_else(|| panic!("no road {name}"))
    }

    fn edge_index(&self, name: &str) -> u32 {
        let g = self.g;
        g.edges.iter().position(|e| g.str(g.ways[e.way as usize].name) == name).unwrap_or_else(|| panic!("no road {name}")) as u32
    }

    /// The vertex at a position.
    fn vertex(&self, ll: [f64; 2]) -> u32 {
        let at = e7(ll);
        let d = |v: &Vertex| plan::meters(v.coord, at);
        (0..self.g.vertices.len()).min_by(|&a, &b| d(&self.g.vertices[a]).total_cmp(&d(&self.g.vertices[b]))).unwrap() as u32
    }
}

fn road(m: &mut Map, path: &str, highway: &str) -> i64 {
    m.way(path, &[("highway", highway), ("name", path)])
}

fn has_pair(roads: &[String], a: &str, b: &str) -> bool {
    roads.windows(2).any(|w| w[0] == a && w[1] == b)
}

const STREETS: [&str; 12] = ["ab", "bc", "de", "ef", "gh", "hi", "ad", "dg", "be", "eh", "cf", "fi"];

/// A 2 by 2 block of residential streets, each stretch its own way named
/// by its ends ("de", "be").
fn block() -> Map {
    block_ids().0
}

/// The block, and its streets' way ids by name.
fn block_ids() -> (Map, std::collections::HashMap<&'static str, i64>) {
    let mut m = Map::grid(
        50.0,
        "
        a-----b-----c
        |     |     |
        |     |     |
        |     |     |
        |     |     |
        |     |     |
        d-----e-----f
        |     |     |
        |     |     |
        |     |     |
        |     |     |
        |     |     |
        g-----h-----i
        ",
    );
    let ids = STREETS.iter().map(|&p| (p, road(&mut m, p, "residential"))).collect();
    (m, ids)
}

/// From just west of e, driving east.
fn west_of_e(m: &Map) -> ([f64; 2], Option<f64>) {
    (m.between('d', 'e', 0.8), Some(90.0))
}

/// Two ways from s to t: straight along "abc", or round by "ad", "de",
/// "ec", longer.
fn bypass(through: &[(&str, &str)], detour: Option<&str>) -> (Map, [f64; 2], [f64; 2]) {
    let mut m = Map::grid(
        50.0,
        "
        s--a-----b-----c--t
           |           |
           d-----------e
        ",
    );
    road(&mut m, "sa", "residential");
    road(&mut m, "ct", "residential");
    let mut tags = vec![("name", "abc")];
    tags.extend_from_slice(through);
    m.way("abc", &tags);
    if let Some(h) = detour {
        road(&mut m, "ad", h);
        road(&mut m, "de", h);
        road(&mut m, "ec", h);
    }
    let (from, to) = (m.between('s', 'a', 0.5), m.between('c', 't', 0.5));
    (m, from, to)
}

fn close(a: f64, b: f64, tol: f64) -> bool {
    (a - b).abs() <= tol
}

mod geometry {
    use super::*;

    /// A trip along one straight road, past a side road.
    /// The route is the road between the two points, its length theirs.
    #[test]
    fn along_one_road() {
        let mut m = Map::grid(100.0, "a---b---c\n    |\n    d");
        road(&mut m, "abc", "primary");
        road(&mut m, "bd", "residential");
        let n = net(&m);
        let r = n.route(m.ll('a'), Some(90.0), m.ll('c')).unwrap();
        assert_eq!(n.roads(&r), ["abc"]);
        assert!(close(r.meters, 800.0, 2.0), "{} m", r.meters);
        assert!(close(r.meters, meters(m.ll('a'), m.ll('c')), 2.0));
    }

    /// Two ways round a block to the opposite corner's street.
    /// The route takes the shorter side.
    #[test]
    fn shorter_side_of_a_block() {
        let mut m = Map::grid(
            50.0,
            "
            a-----------b
            |           |
            c-----------d--e
            ",
        );
        road(&mut m, "ab", "residential");
        road(&mut m, "bd", "residential");
        road(&mut m, "ac", "residential");
        road(&mut m, "cd", "residential");
        road(&mut m, "de", "residential");
        let n = net(&m);
        // From the top of "ac", by a and b: 50 + 600 + 100; by c: 50 + 600.
        let r = n.route(m.between('a', 'c', 0.5), None, m.between('d', 'e', 0.5)).unwrap();
        assert_eq!(n.roads(&r), ["ac", "cd", "de"]);
    }

    /// A route's line, distances and times, start to end.
    /// The line runs from one point to the other; distances along it add
    /// up; segment ends rise to its length; time is length over speed.
    #[test]
    fn line_and_distances_agree() {
        let m = block();
        let n = net(&m);
        let (from, to) = (m.between('a', 'b', 0.25), m.between('h', 'i', 0.75));
        let r = n.route(from, Some(90.0), to).unwrap();
        assert!(plan::meters(r.line[0], e7(from)) < 1.0, "starts at the start");
        assert!(plan::meters(*r.line.last().unwrap(), e7(to)) < 1.0, "ends at the end");
        assert_eq!(r.line.len(), r.along.len());
        for i in 1..r.line.len() {
            let d = plan::meters(r.line[i - 1], r.line[i]);
            assert!(close(r.along[i] - r.along[i - 1], d, 1e-6));
        }
        assert!(r.segment_end.windows(2).all(|w| w[0] <= w[1]));
        assert!(close(*r.segment_end.last().unwrap(), r.meters, 1e-6));
        assert!(close(r.meters, 225.0 + 600.0 + 225.0, 3.0), "{} m", r.meters);
        // 25 km/h, and a turn or two.
        let driving = r.meters / (25.0 / 3.6);
        assert!(r.seconds >= driving && r.seconds < driving + 20.0, "{} s for {} m", r.seconds, r.meters);
        let (end, _) = r.at(r.meters);
        assert!(plan::meters(end, e7(to)) < 1.0);
    }

    /// Both ends between the same two junctions, the destination ahead.
    /// One segment, from point to point.
    #[test]
    fn both_on_one_edge() {
        let mut m = Map::grid(100.0, "a-------b");
        road(&mut m, "ab", "residential");
        let n = net(&m);
        let r = n.route(m.between('a', 'b', 0.2), Some(90.0), m.between('a', 'b', 0.7)).unwrap();
        assert_eq!(r.segments.len(), 1);
        assert!(close(r.meters, 400.0, 1.0), "{} m", r.meters);
        assert!(close(r.seconds, 400.0 / (25.0 / 3.6), 0.5), "{} s", r.seconds);
    }
}

mod objectives {
    use super::*;

    /// A short slow street, or a longer way round on a fast road.
    fn two_ways() -> (Map, [f64; 2], [f64; 2]) {
        let mut m = Map::grid(
            50.0,
            "
            c-------------------d
            |                   |
            |                   |
            |                   |
            s--a-------------------b--t
            ",
        );
        road(&mut m, "sa", "residential");
        road(&mut m, "bt", "residential");
        road(&mut m, "ab", "residential");
        road(&mut m, "ac", "primary");
        road(&mut m, "cd", "primary");
        road(&mut m, "db", "primary");
        let (from, to) = (m.between('s', 'a', 0.5), m.between('b', 't', 0.5));
        (m, from, to)
    }

    /// Fastest, given a 1 km residential street or 1.4 km of primary road.
    /// The primary road: about 80 s against 144.
    #[test]
    fn fastest_takes_the_faster_longer_road() {
        let (m, from, to) = two_ways();
        let n = net(&m);
        let r = n.route_with(prefs(Objective::Fastest), from, Some(90.0), to).unwrap();
        assert_eq!(n.roads(&r), ["sa", "ac", "cd", "db", "bt"]);
    }

    /// Shortest, given the same choice.
    /// The residential street, 400 m shorter.
    #[test]
    fn shortest_takes_the_shorter_slower_road() {
        let (m, from, to) = two_ways();
        let n = net(&m);
        let r = n.route_with(prefs(Objective::Shortest), from, Some(90.0), to).unwrap();
        assert_eq!(n.roads(&r), ["sa", "ab", "bt"]);
        let fast = n.route_with(prefs(Objective::Fastest), from, Some(90.0), to).unwrap();
        assert!(r.meters < fast.meters - 300.0 && r.seconds > fast.seconds);
    }

    /// A slightly quicker road with stop signs all along it, or a longer
    /// one without.
    /// Fastest takes the stops; economical, counting the fuel each stop
    /// throws away, the road without.
    #[test]
    fn economical_spares_the_stops() {
        let mut m = Map::grid(
            50.0,
            "
            c-------------------------d
            |                         |
            |                         |
            |                         |
            s--a--1--2--3--4--5--6--7--8--b--t
            ",
        );
        road(&mut m, "sa", "secondary");
        road(&mut m, "bt", "secondary");
        m.way("a12345678b", &[("highway", "secondary"), ("name", "stops")]);
        for c in ['1', '2', '3', '4', '5', '6', '7', '8'] {
            m.tag(c, &[("highway", "stop")]);
        }
        road(&mut m, "ac", "secondary");
        road(&mut m, "cd", "secondary");
        road(&mut m, "db", "secondary");
        let n = net(&m);
        let (from, to) = (m.between('s', 'a', 0.5), m.between('b', 't', 0.5));
        let fast = n.route_with(prefs(Objective::Fastest), from, Some(90.0), to).unwrap();
        let eco = n.route_with(prefs(Objective::Economical), from, Some(90.0), to).unwrap();
        assert_eq!(n.roads(&fast), ["sa", "stops", "bt"]);
        assert_eq!(n.roads(&eco), ["sa", "ac", "cd", "db", "bt"]);
        assert!(eco.seconds > fast.seconds);
    }

    /// The only road there is.
    /// Every objective takes it, at the same length.
    #[test]
    fn one_road_whatever_the_objective() {
        let mut m = Map::grid(100.0, "a---b---c");
        road(&mut m, "abc", "tertiary");
        let n = net(&m);
        let lengths: Vec<f64> = [Objective::Fastest, Objective::Shortest, Objective::Economical]
            .into_iter()
            .map(|o| n.route_with(prefs(o), m.ll('a'), Some(90.0), m.ll('c')).unwrap().meters)
            .collect();
        assert!(lengths.iter().all(|&l| close(l, lengths[0], 0.01)), "{lengths:?}");
    }
}

mod speeds {
    use super::*;

    fn roads(defs: &[(&str, &[(&str, &str)])]) -> Net {
        let mut m = Map::grid(100.0, "a-b-c-d-e-f-g-h-i-j-k-l-m-n");
        let nodes: Vec<char> = "abcdefghijklmn".chars().collect();
        for (i, (name, tags)) in defs.iter().enumerate() {
            let path: String = [nodes[i], nodes[i + 1]].iter().collect();
            let mut t = vec![("name", *name)];
            t.extend_from_slice(tags);
            m.way(&path, &t);
        }
        net(&m)
    }

    /// Roads with no posted limit.
    /// Each class's default speed, both ways (a motorway one way only).
    #[test]
    fn class_defaults() {
        let n = roads(&[
            ("p", &[("highway", "primary")]),
            ("r", &[("highway", "residential")]),
            ("mw", &[("highway", "motorway")]),
            ("aisle", &[("highway", "service"), ("service", "parking_aisle")]),
            ("live", &[("highway", "living_street")]),
        ]);
        assert_eq!(n.edge("p").speed, [65, 65]);
        assert_eq!(n.edge("r").speed, [25, 25]);
        assert_eq!(n.edge("mw").speed, [100, 0]);
        assert_eq!(n.edge("aisle").speed, [8, 8]);
        assert_eq!(n.edge("live").speed, [10, 10]);
    }

    /// Posted limits, in km/h and in mph, and per direction.
    /// A limit is driven at 80% (90% on freeways); an advisory speed
    /// caps it.
    #[test]
    fn posted_limits() {
        let n = roads(&[
            ("kmh", &[("highway", "primary"), ("maxspeed", "50")]),
            ("mph", &[("highway", "primary"), ("maxspeed", "30 mph")]),
            ("mw", &[("highway", "motorway"), ("maxspeed", "120")]),
            ("dir", &[("highway", "secondary"), ("maxspeed:forward", "60"), ("maxspeed:backward", "40")]),
            ("adv", &[("highway", "primary"), ("maxspeed", "100"), ("maxspeed:advisory", "50")]),
        ]);
        assert_eq!(n.edge("kmh").speed, [40, 40]);
        assert_eq!(n.edge("mph").speed, [39, 39]);
        assert_eq!(n.edge("mw").speed, [108, 0]);
        assert_eq!(n.edge("dir").speed, [48, 32]);
        assert_eq!(n.edge("adv").speed, [50, 50]);
    }

    /// Rough surfaces.
    /// Gravel caps a primary road at 40 km/h and marks it unpaved; paving
    /// stones cap it without marking it.
    #[test]
    fn surface_caps() {
        let n = roads(&[
            ("gravel", &[("highway", "primary"), ("surface", "gravel")]),
            ("setts", &[("highway", "primary"), ("surface", "paving_stones")]),
            ("asphalt", &[("highway", "primary"), ("surface", "asphalt")]),
        ]);
        assert_eq!(n.edge("gravel").speed, [40, 40]);
        assert_ne!(n.edge("gravel").flags & EDGE_UNPAVED, 0);
        assert_eq!(n.edge("setts").speed, [40, 40]);
        assert_eq!(n.edge("setts").flags & EDGE_UNPAVED, 0);
        assert_eq!(n.edge("asphalt").speed, [65, 65]);
    }

    /// A route over roads of known speeds.
    /// Its time is each stretch's length over its speed.
    #[test]
    fn route_time_from_speeds() {
        let mut m = Map::grid(100.0, "a---b---c");
        m.way("ab", &[("highway", "primary"), ("maxspeed", "50"), ("name", "ab")]);
        road(&mut m, "bc", "residential");
        let n = net(&m);
        let r = n.route(m.ll('a'), Some(90.0), m.ll('c')).unwrap();
        // b joins two roads only: no turn there.
        let expected = 400.0 / (40.0 / 3.6) + 400.0 / (25.0 / 3.6);
        assert!(close(r.seconds, expected, 0.5), "{} s, expected {expected}", r.seconds);
    }
}

mod oneways {
    use super::*;

    /// A square of streets, "ab" one way as tagged.
    fn square(tags: &[(&str, &str)]) -> (Map, Net) {
        let mut m = Map::grid(
            50.0,
            "
            a-----b
            |     |
            |     |
            c-----d
            ",
        );
        let mut t = vec![("name", "ab")];
        t.extend_from_slice(tags);
        m.way("ab", &t);
        road(&mut m, "bd", "residential");
        road(&mut m, "dc", "residential");
        road(&mut m, "ca", "residential");
        let n = net(&m);
        (m, n)
    }

    /// From "ca" to "bd" by "ab" eastward, and back westward.
    fn there_and_back(m: &Map, n: &Net) -> (Vec<String>, Vec<String>) {
        let (west, east) = (m.between('c', 'a', 0.5), m.between('b', 'd', 0.5));
        let there = n.route(west, Some(0.0), east).unwrap();
        let back = n.route(east, Some(0.0), west).unwrap();
        (n.roads(&there), n.roads(&back))
    }

    /// `oneway=yes`.
    /// Along its way the street is driven; against it, the route goes round
    /// the block.
    #[test]
    fn oneway_yes() {
        let (m, n) = square(&[("highway", "residential"), ("oneway", "yes")]);
        assert_eq!(n.edge("ab").speed, [25, 0]);
        let (there, back) = there_and_back(&m, &n);
        assert_eq!(there, ["ca", "ab", "bd"]);
        assert_eq!(back, ["bd", "dc", "ca"]);
    }

    /// `oneway=-1`: one way, against the way's drawing.
    /// From b to a is driven directly; from a to b goes round.
    #[test]
    fn oneway_reverse() {
        let (m, n) = square(&[("highway", "residential"), ("oneway", "-1")]);
        assert_eq!(n.edge("ab").speed, [0, 25]);
        let (there, back) = there_and_back(&m, &n);
        assert_eq!(there, ["ca", "dc", "bd"]);
        assert_eq!(back, ["bd", "ab", "ca"]);
    }

    /// A motorway, untagged for direction, and one tagged `oneway=no`.
    /// The first is one way; the second both.
    #[test]
    fn motorway_implied() {
        let (m, n) = square(&[("highway", "motorway")]);
        assert_eq!(n.edge("ab").speed, [100, 0]);
        let (there, back) = there_and_back(&m, &n);
        assert_eq!(there, ["ca", "ab", "bd"]);
        assert_eq!(back, ["bd", "dc", "ca"]);
        let (_, n) = square(&[("highway", "motorway"), ("oneway", "no")]);
        assert_eq!(n.edge("ab").speed, [100, 100]);
    }

    /// A destination behind the car on a one-way street, between the same
    /// two junctions.
    /// The route goes round the block to it.
    #[test]
    fn behind_on_a_one_way_street() {
        let (m, n) = square(&[("highway", "residential"), ("oneway", "yes")]);
        let r = n.route(m.between('a', 'b', 0.8), Some(90.0), m.between('a', 'b', 0.2)).unwrap();
        assert!(r.meters > 600.0, "{} m: round the block", r.meters);
    }

    /// A roundabout entered from the south, drawn 1→2→3→4.
    /// Driven only that way: a quarter round to the west, three quarters
    /// to the east.
    #[test]
    fn roundabout_implied() {
        let mut m = Map::grid(
            20.0,
            "
                  n
                  |
                  1
            w---4   2---e
                  3
                  |
                  s
            ",
        );
        m.way("12341", &[("highway", "primary"), ("junction", "roundabout"), ("name", "ring")]);
        road(&mut m, "n1", "primary");
        road(&mut m, "e2", "primary");
        road(&mut m, "s3", "primary");
        road(&mut m, "w4", "primary");
        let n = net(&m);
        let ring = n.edge("ring");
        assert_eq!(ring.speed[1], 0, "one way");
        assert_ne!(ring.flags & EDGE_ROUNDABOUT, 0);
        let to_w = n.route(m.between('s', '3', 0.3), Some(0.0), m.between('4', 'w', 0.5)).unwrap();
        let to_e = n.route(m.between('s', '3', 0.3), Some(0.0), m.between('2', 'e', 0.5)).unwrap();
        let ring_m = |r: &Route| -> f64 {
            r.segments.iter().filter(|&&s| n.name(s) == "ring").map(|&s| n.g.edge_of(s).length as f64).sum()
        };
        assert!(ring_m(&to_e) > 2.5 * ring_m(&to_w), "to e {} m round, to w {}", ring_m(&to_e), ring_m(&to_w));
    }
}

mod restrictions {
    use super::*;

    /// The roads from west of e to just north of e.
    fn west_to_north(m: &Map, n: &Net) -> Route {
        let (from, h) = west_of_e(m);
        n.route(from, h, m.between('e', 'b', 0.2)).unwrap()
    }

    fn restricted(kind: &str, from: &str, to: &str) -> (Map, Net) {
        with_tags(&[("restriction", kind)], from, to)
    }

    /// The block with a restriction at e tagged so, from one street to
    /// another.
    fn with_tags(tags: &[(&str, &str)], from: &str, to: &str) -> (Map, Net) {
        let (mut m, ids) = block_ids();
        let mut t = vec![("type", "restriction")];
        t.extend_from_slice(tags);
        m.relation(&[(Kind::Way, ids[from], "from"), (Kind::Node, m.node_id('e'), "via"), (Kind::Way, ids[to], "to")], &t);
        let n = net(&m);
        (m, n)
    }

    /// The block with nothing restricted.
    /// West of e to north of e turns left at e.
    #[test]
    fn unrestricted_turns_directly() {
        let m = block();
        let n = net(&m);
        assert_eq!(n.roads(&west_to_north(&m, &n)), ["de", "be"]);
    }

    /// `no_left_turn` from "de" onto "be" at e.
    /// The route gets there another way.
    #[test]
    fn no_left_turn() {
        let (m, n) = restricted("no_left_turn", "de", "be");
        let r = west_to_north(&m, &n);
        assert!(!has_pair(&n.roads(&r), "de", "be"), "{:?}", n.roads(&r));
        assert!(r.meters > 400.0);
    }

    /// `no_right_turn` from "de" onto "eh".
    /// The right at e is not taken; the left onto "be" still is.
    #[test]
    fn no_right_turn() {
        let (m, n) = restricted("no_right_turn", "de", "eh");
        let (from, h) = west_of_e(&m);
        let r = n.route(from, h, m.between('e', 'h', 0.2)).unwrap();
        assert!(!has_pair(&n.roads(&r), "de", "eh"), "{:?}", n.roads(&r));
        assert_eq!(n.roads(&west_to_north(&m, &n)), ["de", "be"]);
    }

    /// `no_straight_on` from "de" onto "ef".
    /// The route doesn't cross e straight.
    #[test]
    fn no_straight_on() {
        let (m, n) = restricted("no_straight_on", "de", "ef");
        let (from, h) = west_of_e(&m);
        let r = n.route(from, h, m.between('e', 'f', 0.2)).unwrap();
        assert!(!has_pair(&n.roads(&r), "de", "ef"), "{:?}", n.roads(&r));
    }

    /// `only_straight_on` from "de" onto "ef".
    /// Every other way out of e from "de" is closed: north is reached
    /// another way, straight on still directly.
    #[test]
    fn only_straight_on() {
        let (m, n) = restricted("only_straight_on", "de", "ef");
        assert!(!has_pair(&n.roads(&west_to_north(&m, &n)), "de", "be"));
        let (from, h) = west_of_e(&m);
        let r = n.route(from, h, m.between('e', 'f', 0.2)).unwrap();
        assert_eq!(n.roads(&r), ["de", "ef"]);
    }

    /// `only_right_turn` from "de" onto "eh".
    /// Straight on from "de" is closed.
    #[test]
    fn only_right_turn() {
        let (m, n) = restricted("only_right_turn", "de", "eh");
        let (from, h) = west_of_e(&m);
        let r = n.route(from, h, m.between('e', 'f', 0.2)).unwrap();
        assert!(!has_pair(&n.roads(&r), "de", "ef"), "{:?}", n.roads(&r));
        let r = n.route(from, h, m.between('e', 'h', 0.2)).unwrap();
        assert_eq!(n.roads(&r), ["de", "eh"]);
    }

    /// `no_u_turn` on "de" at e, for a car driving east on it that's to
    /// drive west on it.
    /// Unrestricted it turns back at e; restricted, somewhere else.
    #[test]
    fn no_u_turn() {
        let back_at = |m: &Map, n: &Net| {
            let de = 2 * n.edge_index("de");
            let p = dijkstra(n.g, &Metric::new(n.g, FASTEST), &[(de, 0)], &[(de ^ 1, 0)]).expect("a way back");
            let e = n.vertex(m.ll('e'));
            p.segments.windows(2).any(|s| n.g.original(s[1]) == n.g.original(s[0]) ^ 1 && n.g.ends(s[0]).1 == e)
        };
        let m = block();
        assert!(back_at(&m, &net(&m)));
        let (m, n) = restricted("no_u_turn", "de", "de");
        assert!(!back_at(&m, &n));
    }

    /// `except=motorcar`, `except=bicycle` and `restriction:motorcar`.
    /// The first doesn't bind a car; the others do.
    #[test]
    fn except_and_motorcar() {
        let (m, n) = with_tags(&[("restriction", "no_left_turn"), ("except", "motorcar")], "de", "be");
        assert_eq!(n.roads(&west_to_north(&m, &n)), ["de", "be"], "except motorcar");
        let (m, n) = with_tags(&[("restriction", "no_left_turn"), ("except", "bicycle")], "de", "be");
        assert!(!has_pair(&n.roads(&west_to_north(&m, &n)), "de", "be"), "except bicycle");
        let (m, n) = with_tags(&[("restriction:motorcar", "no_left_turn")], "de", "be");
        assert!(!has_pair(&n.roads(&west_to_north(&m, &n)), "de", "be"), "restriction:motorcar");
    }
}

mod via_way {
    use super::*;

    fn banned() -> (Map, Net) {
        let (mut m, ids) = block_ids();
        m.restriction_via_way("no_u_turn", ids["de"], ids["be"], ids["ab"]);
        let n = net(&m);
        (m, n)
    }

    /// From "de" along "be" onto "ab", unrestricted.
    /// The three in a row: the shortest way.
    #[test]
    fn unrestricted_sequence() {
        let m = block();
        let n = net(&m);
        let (from, h) = west_of_e(&m);
        let r = n.route(from, h, m.between('a', 'b', 0.2)).unwrap();
        assert_eq!(n.roads(&r), ["de", "be", "ab"]);
    }

    /// The same sequence banned over the via way "be".
    /// The route never drives "de", "be", "ab" in a row.
    #[test]
    fn sequence_banned() {
        let (m, n) = banned();
        let (from, h) = west_of_e(&m);
        let r = n.route(from, h, m.between('a', 'b', 0.2)).unwrap();
        let roads = n.roads(&r);
        assert!(!roads.windows(3).any(|w| w == ["de", "be", "ab"]), "{roads:?}");
    }

    /// Each part of the banned sequence on its own.
    /// "de" onto "be" and "be" onto "ab" are still driven directly.
    #[test]
    fn parts_still_drivable() {
        let (m, n) = banned();
        let (from, h) = west_of_e(&m);
        let r = n.route(from, h, m.between('e', 'b', 0.5)).unwrap();
        assert_eq!(n.roads(&r), ["de", "be"]);
        let r = n.route(m.between('e', 'b', 0.5), Some(0.0), m.between('a', 'b', 0.2)).unwrap();
        assert_eq!(n.roads(&r), ["be", "ab"]);
    }
}

mod barriers {
    use super::*;

    /// "axb" through a node x, or round by c and d.
    fn gated(tags: &[(&str, &str)]) -> (Map, Net) {
        let mut m = Map::grid(
            50.0,
            "
            s--a-----x-----b--t
               |           |
               c-----------d
            ",
        );
        road(&mut m, "sa", "residential");
        road(&mut m, "bt", "residential");
        m.way("axb", &[("highway", "residential"), ("name", "axb")]);
        if !tags.is_empty() {
            m.tag('x', tags);
        }
        road(&mut m, "ac", "residential");
        road(&mut m, "cd", "residential");
        road(&mut m, "db", "residential");
        let n = net(&m);
        (m, n)
    }

    fn across(m: &Map, n: &Net) -> Route {
        n.route(m.between('s', 'a', 0.5), Some(90.0), m.between('b', 't', 0.5)).unwrap()
    }

    /// A bollard across the street.
    /// The route goes round by c and d.
    #[test]
    fn bollard_blocks() {
        let (m, n) = gated(&[("barrier", "bollard")]);
        let r = across(&m, &n);
        assert!(n.roads(&r).contains(&"cd".to_owned()), "{:?}", n.roads(&r));
    }

    /// A gate, untagged for access, and one with `access=no`.
    /// The first is driven through, 5 s slower; the second is not.
    #[test]
    fn gates() {
        let (m, open) = gated(&[]);
        let plain = across(&m, &open);
        let (m, n) = gated(&[("barrier", "gate")]);
        let gate = across(&m, &n);
        assert_eq!(n.roads(&gate), ["sa", "axb", "bt"]);
        assert!(close(gate.seconds - plain.seconds, 5.0, 0.01), "{} s", gate.seconds - plain.seconds);
        let (m, n) = gated(&[("barrier", "gate"), ("access", "no")]);
        assert!(n.roads(&across(&m, &n)).contains(&"cd".to_owned()));
    }

    /// Kerbs and height restrictors, which a car passes.
    /// No detour and no delay.
    #[test]
    fn open_structures() {
        let (m, open) = gated(&[]);
        let plain = across(&m, &open);
        for b in ["kerb", "height_restrictor"] {
            let (m, n) = gated(&[("barrier", b)]);
            let r = across(&m, &n);
            assert_eq!(n.roads(&r), ["sa", "axb", "bt"], "{b}");
            assert!(close(r.seconds, plain.seconds, 0.01), "{b}");
        }
    }

    /// A bollard with the destination just past it.
    /// The way round is still found, the street reached from b's side.
    #[test]
    fn destination_past_a_bollard() {
        let (m, n) = gated(&[("barrier", "bollard")]);
        let r = n.route(m.between('a', 'x', 0.9), Some(90.0), m.between('x', 'b', 0.1)).unwrap();
        assert!(r.meters > 600.0, "{} m", r.meters);
        assert_eq!(n.roads(&r).last().map(String::as_str), Some("axb"));
    }
}

mod uturns {
    use super::*;

    fn turns_back(n: &Net, s: u32) -> bool {
        n.g.turns_from(s).any(|t| t == s ^ 1)
    }

    /// Where turning back is allowed: a dead end, an ordinary junction.
    /// Both allow it; a bend where two ways meet, and a trunk road's
    /// junction, don't.
    #[test]
    fn where_allowed() {
        let mut m = Map::grid(
            50.0,
            "
            a-----b-----c-----d
                  |
                  e
            ",
        );
        road(&mut m, "ab", "residential");
        road(&mut m, "bc", "residential");
        road(&mut m, "be", "residential");
        road(&mut m, "cd", "residential");
        let n = net(&m);
        let ab = 2 * n.edge_index("ab");
        let bc = 2 * n.edge_index("bc");
        assert!(turns_back(&n, ab ^ 1), "at the dead end a");
        assert!(turns_back(&n, ab), "at the junction b");
        assert!(!turns_back(&n, bc), "at c, where two ways only meet");

        let mut m = Map::grid(50.0, "a-----b-----c\n      |\n      e");
        road(&mut m, "ab", "trunk");
        road(&mut m, "bc", "trunk");
        road(&mut m, "be", "residential");
        let n = net(&m);
        assert!(!turns_back(&n, 2 * n.edge_index("ab")), "at a trunk road's junction");
    }

    /// Driving towards a dead end, to be driving away from it.
    /// The way back turns round at the dead end.
    #[test]
    fn at_a_dead_end() {
        let mut m = Map::grid(50.0, "a-----b-----c");
        road(&mut m, "ab", "residential");
        road(&mut m, "bc", "residential");
        let n = net(&m);
        let ab = 2 * n.edge_index("ab");
        let p = dijkstra(n.g, &Metric::new(n.g, FASTEST), &[(ab ^ 1, 0)], &[(ab, 0)]).unwrap();
        assert_eq!(p.segments, [ab ^ 1, ab]);
    }

    /// Driving along a trunk road towards a junction, to be driving back.
    /// Not at the junction: it turns back at a dead end beyond it.
    #[test]
    fn not_on_a_trunk_road() {
        let mut m = Map::grid(50.0, "a-----b-----c\n      |\n      e");
        road(&mut m, "ab", "trunk");
        road(&mut m, "bc", "trunk");
        road(&mut m, "be", "residential");
        let n = net(&m);
        let ab = 2 * n.edge_index("ab");
        let p = dijkstra(n.g, &Metric::new(n.g, FASTEST), &[(ab, 0)], &[(ab ^ 1, 0)]).unwrap();
        let names: Vec<&str> = p.segments.iter().map(|&s| n.name(s)).collect();
        assert!(names.len() >= 4, "{names:?}");
        assert!(!p.segments.windows(2).any(|w| w == [ab, ab ^ 1]));
    }

    /// Starting facing away from the destination.
    /// Turning round costs what a U-turn does: 30 s more than facing it.
    #[test]
    fn facing_away_at_the_start() {
        let mut m = Map::grid(100.0, "a---b---c");
        road(&mut m, "ab", "residential");
        road(&mut m, "bc", "residential");
        let n = net(&m);
        let (from, to) = (m.between('a', 'b', 0.5), m.between('b', 'c', 0.5));
        let toward = n.route(from, Some(90.0), to).unwrap();
        let away = n.route(from, Some(270.0), to).unwrap();
        assert_eq!(away.cost - toward.cost, (UTURN_SECONDS * 10.0) as i64);
    }
}

mod access {
    use super::*;

    /// `access=private` on the straight way.
    /// Through traffic goes round.
    #[test]
    fn private_avoided_for_through_traffic() {
        let (m, from, to) = bypass(&[("highway", "residential"), ("access", "private")], Some("residential"));
        let n = net(&m);
        let r = n.route(from, Some(90.0), to).unwrap();
        assert!(!n.roads(&r).contains(&"abc".to_owned()), "{:?}", n.roads(&r));
        assert_ne!(n.edge("abc").flags & EDGE_PRIVATE, 0);
    }

    /// A destination on a private road, and a start on one.
    /// Both are routed: in, and out; the time shown is the drive's alone.
    #[test]
    fn private_at_the_ends() {
        let (m, from, _) = bypass(&[("highway", "residential"), ("access", "private")], Some("residential"));
        let n = net(&m);
        let on = m.between('a', 'b', 0.5);
        let r = n.route(from, Some(90.0), on).unwrap();
        assert_eq!(n.roads(&r).last().map(String::as_str), Some("abc"));
        assert!(r.seconds < 60.0, "{} s", r.seconds);
        let out = n.route(on, Some(270.0), from).unwrap();
        assert_eq!(n.roads(&out).first().map(String::as_str), Some("abc"));
    }

    /// `access=destination`: local traffic only.
    /// Through traffic takes a way round costing up to two minutes more;
    /// a destination on it is driven to.
    #[test]
    fn destination_only() {
        let (m, from, to) = bypass(&[("highway", "residential"), ("access", "destination")], Some("residential"));
        let n = net(&m);
        let r = n.route(from, Some(90.0), to).unwrap();
        assert!(!n.roads(&r).contains(&"abc".to_owned()), "{:?}", n.roads(&r));
        let r = n.route(from, Some(90.0), m.between('a', 'b', 0.5)).unwrap();
        assert_eq!(n.roads(&r).last().map(String::as_str), Some("abc"));
    }

    /// `access=no`, `motor_vehicle=no`, and `access=no` with
    /// `motorcar=yes`.
    /// The first two aren't roads for a car at all; the third is.
    #[test]
    fn closed_and_reopened() {
        for tags in [&[("highway", "residential"), ("access", "no")][..], &[("highway", "residential"), ("motor_vehicle", "no")]] {
            let (m, from, to) = bypass(tags, Some("residential"));
            let n = net(&m);
            assert!(n.g.edges.iter().all(|e| n.g.str(n.g.ways[e.way as usize].name) != "abc"), "{tags:?}");
            let r = n.route(from, Some(90.0), to).unwrap();
            assert!(n.roads(&r).contains(&"de".to_owned()));
        }
        let (m, from, to) = bypass(&[("highway", "residential"), ("access", "no"), ("motorcar", "yes")], Some("residential"));
        let n = net(&m);
        assert_eq!(n.roads(&n.route(from, Some(90.0), to).unwrap()), ["sa", "abc", "ct"]);
    }
}

mod avoid {
    use super::*;

    fn with(p: impl Fn(&mut Preferences)) -> Preferences {
        let mut x = FASTEST;
        p(&mut x);
        x
    }

    /// Each kind of road to avoid, with a way round and without one.
    /// Avoided when there's a way round; still taken when there isn't.
    fn check(through: &[(&str, &str)], detour: &str, p: Preferences) {
        let (m, from, to) = bypass(through, Some(detour));
        let n = net(&m);
        let plain = n.route(from, Some(90.0), to).unwrap();
        assert!(n.roads(&plain).contains(&"abc".to_owned()), "{through:?}: not avoiding, the straight way {:?}", n.roads(&plain));
        let r = n.route_with(p, from, Some(90.0), to).unwrap();
        assert!(!n.roads(&r).contains(&"abc".to_owned()), "{through:?}: avoided {:?}", n.roads(&r));
        let (m, from, to) = bypass(through, None);
        let n = net(&m);
        let r = n.route_with(p, from, Some(90.0), to).expect("still a route");
        assert!(n.roads(&r).contains(&"abc".to_owned()));
    }

    /// Avoiding highways, a motorway between the streets.
    /// The primary road round instead, unless there's none.
    #[test]
    fn highways() {
        check(&[("highway", "motorway")], "primary", with(|p| p.avoid_highways = true));
    }

    /// Avoiding tolls, a tolled road, and a road with a toll booth.
    /// Each avoided where it can be.
    #[test]
    fn tolls() {
        check(&[("highway", "primary"), ("toll", "yes")], "residential", with(|p| p.avoid_tolls = true));
        let (m, from, to) = bypass(&[("highway", "primary")], Some("residential"));
        let mut m = m;
        m.tag('b', &[("barrier", "toll_booth")]);
        let n = net(&m);
        assert!(n.roads(&n.route(from, Some(90.0), to).unwrap()).contains(&"abc".to_owned()));
        let r = n.route_with(with(|p| p.avoid_tolls = true), from, Some(90.0), to).unwrap();
        assert!(!n.roads(&r).contains(&"abc".to_owned()), "{:?}", n.roads(&r));
    }

    /// Avoiding ferries, a car ferry between the streets.
    /// The road round instead, unless there's none.
    #[test]
    fn ferries() {
        let (m, from, to) = bypass(&[("route", "ferry"), ("motor_vehicle", "yes"), ("duration", "0:05")], Some("primary"));
        let n = net(&m);
        let r = n.route_with(with(|p| p.avoid_ferries = true), from, Some(90.0), to).unwrap();
        assert!(!n.roads(&r).contains(&"abc".to_owned()));
        let (m, from, to) = bypass(&[("route", "ferry"), ("motor_vehicle", "yes"), ("duration", "0:05")], None);
        let n = net(&m);
        let r = n.route_with(with(|p| p.avoid_ferries = true), from, Some(90.0), to).unwrap();
        assert!(n.roads(&r).contains(&"abc".to_owned()));
    }

    /// Avoiding unpaved roads, a gravel road between the streets.
    /// The paved road round, unless there's none.
    #[test]
    fn unpaved() {
        check(&[("highway", "primary"), ("surface", "gravel")], "residential", with(|p| p.avoid_unpaved = true));
    }
}

mod ferries {
    use super::*;

    /// A 6.5 km ferry between two roads.
    fn crossing(tags: &[(&str, &str)]) -> (Map, Net) {
        let mut m = Map::grid(500.0, "a-x------------y-b");
        road(&mut m, "ax", "residential");
        road(&mut m, "yb", "residential");
        let mut t = vec![("name", "ferry")];
        t.extend_from_slice(tags);
        m.way("xy", &t);
        let n = net(&m);
        (m, n)
    }

    /// A ferry tagged with its crossing time.
    /// The crossing takes that long, plus a quarter of an hour boarding.
    #[test]
    fn duration_and_boarding() {
        let (m, n) = crossing(&[("route", "ferry"), ("motor_vehicle", "yes"), ("duration", "0:30")]);
        // 6.5 km in half an hour.
        assert_eq!(n.edge("ferry").speed, [13, 13]);
        let r = n.route(m.between('a', 'x', 0.5), Some(90.0), m.between('y', 'b', 0.5)).unwrap();
        assert_eq!(n.roads(&r), ["ax", "ferry", "yb"]);
        // Half of each 1 km road either side.
        let roads = 1000.0 / (25.0 / 3.6);
        assert!(close(r.seconds, 1800.0 + 900.0 + roads, 5.0), "{} s", r.seconds);
    }

    /// A ferry without a crossing time.
    /// It's taken at 15 km/h.
    #[test]
    fn default_speed() {
        let (_, n) = crossing(&[("route", "ferry"), ("motorcar", "yes")]);
        assert_eq!(n.edge("ferry").speed, [15, 15]);
        assert_eq!(n.edge("ferry").class, CLASS_FERRY);
    }

    /// A ferry for foot passengers only.
    /// Not a car's way: the far shore can't be reached.
    #[test]
    fn foot_ferry() {
        let (m, n) = crossing(&[("route", "ferry"), ("foot", "yes")]);
        assert!(n.route(m.between('a', 'x', 0.5), Some(90.0), m.between('y', 'b', 0.5)).is_none());
    }
}

mod delays {
    use super::*;

    /// "axyb" between two stub streets.
    fn street(tags: &[(char, &[(&str, &str)])]) -> (Map, Net) {
        let mut m = Map::grid(50.0, "s--a-----x-----y-----b--t");
        road(&mut m, "sa", "residential");
        road(&mut m, "axyb", "residential");
        road(&mut m, "bt", "residential");
        for (c, t) in tags {
            m.tag(*c, t);
        }
        let n = net(&m);
        (m, n)
    }

    /// Seconds from one stub to the other, east or west.
    fn seconds(m: &Map, n: &Net, east: bool) -> f64 {
        let (w, e) = (m.between('s', 'a', 0.5), m.between('b', 't', 0.5));
        let r = if east { n.route(w, Some(90.0), e) } else { n.route(e, Some(270.0), w) };
        r.unwrap().seconds
    }

    /// Signals, a stop sign and a give-way sign along a street.
    /// 8, 5 and 2 s more: signals and stops counted where they stand,
    /// give way at the junction it's at.
    #[test]
    fn each_adds_its_delay() {
        let (m, n) = street(&[]);
        let plain = seconds(&m, &n, true);
        let (m, n) = street(&[('x', &[("highway", "traffic_signals")])]);
        assert!(close(seconds(&m, &n, true) - plain, 8.0, 0.01));
        let (m, n) = street(&[('x', &[("highway", "stop")])]);
        assert!(close(seconds(&m, &n, true) - plain, 5.0, 0.01));
        let mut m = Map::grid(50.0, "a-----x-----b\n      |\n      c");
        road(&mut m, "axb", "residential");
        road(&mut m, "xc", "residential");
        let n = net(&m);
        let plain = n.route(m.between('a', 'x', 0.5), Some(90.0), m.between('x', 'b', 0.5)).unwrap().seconds;
        m.tag('x', &[("highway", "give_way")]);
        let n = net(&m);
        let r = n.route(m.between('a', 'x', 0.5), Some(90.0), m.between('x', 'b', 0.5)).unwrap();
        assert!(close(r.seconds - plain, 2.0, 0.01), "{} s", r.seconds - plain);
    }

    /// Signals facing one way along the street.
    /// Driving that way waits; driving back doesn't.
    #[test]
    fn signals_one_way() {
        let (m, n) = street(&[]);
        let (plain_e, plain_w) = (seconds(&m, &n, true), seconds(&m, &n, false));
        let (m, n) = street(&[('x', &[("highway", "traffic_signals"), ("traffic_signals:direction", "forward")])]);
        assert!(close(seconds(&m, &n, true) - plain_e, 8.0, 0.01));
        assert!(close(seconds(&m, &n, false), plain_w, 0.01));
    }

    /// Two ways between the same streets, one 200 m shorter with five sets
    /// of signals.
    /// The route takes the other.
    #[test]
    fn route_spares_the_signals() {
        let mut m = Map::grid(
            50.0,
            "
            s--a--1--2--3--4--5--b--t
               |           |
               c-----------d
            ",
        );
        road(&mut m, "sa", "residential");
        road(&mut m, "bt", "residential");
        m.way("a12345b", &[("highway", "residential"), ("name", "signals")]);
        for c in ['1', '2', '3', '4', '5'] {
            m.tag(c, &[("highway", "traffic_signals")]);
        }
        road(&mut m, "ac", "residential");
        road(&mut m, "cd", "residential");
        road(&mut m, "db", "residential");
        let n = net(&m);
        let r = n.route(m.between('s', 'a', 0.5), Some(90.0), m.between('b', 't', 0.5)).unwrap();
        assert!(!n.roads(&r).contains(&"signals".to_owned()), "{:?}", n.roads(&r));
    }
}

mod snapping {
    use super::*;

    fn one_road() -> (Map, Net) {
        let mut m = Map::grid(100.0, "a-------b");
        road(&mut m, "ab", "primary");
        let n = net(&m);
        (m, n)
    }

    /// A point 200 m north of the middle of a road.
    /// It's put on the road at its foot, 200 m off, on its left.
    #[test]
    fn nearest_road() {
        let (m, n) = one_road();
        let mid = m.between('a', 'b', 0.5);
        let s = n.snap(m.offset(mid, 0.0, 200.0), None);
        assert!(close(s.distance, 200.0, 1.0), "{} m", s.distance);
        assert!(plan::meters(s.point, e7(mid)) < 1.0);
        assert!(close(s.fraction, 0.5, 0.01));
        assert_eq!(s.side, -1);
        assert_eq!(n.snap(m.offset(mid, 0.0, -50.0), None).side, 1);
    }

    /// A point 3 km from any road.
    /// Nothing to put it on: no route there.
    #[test]
    fn nothing_within_reach() {
        let (m, n) = one_road();
        let far = m.offset(m.between('a', 'b', 0.5), 0.0, 3000.0);
        assert!(plan::snap(n.g, e7(far), None).is_none());
        let mut nav = n.f.nav();
        assert!(!nav.plan(m.ll('a'), Some(90.0), far));
        assert!(nav.route.is_none());
    }

    /// Two one-way carriageways 20 m apart, a car between them heading
    /// east, nearer the westbound one.
    /// It's put on the eastbound one, which it's driving.
    #[test]
    fn heading_picks_the_carriageway() {
        let mut m = Map::grid(
            20.0,
            "
            a-----------b
            c-----------d
            ",
        );
        m.way("ab", &[("highway", "primary"), ("oneway", "yes"), ("name", "east")]);
        m.way("dc", &[("highway", "primary"), ("oneway", "yes"), ("name", "west")]);
        let n = net(&m);
        let at = m.offset(m.between('a', 'b', 0.5), 0.0, -12.0);
        assert_eq!(n.name(2 * n.snap(at, None).edge), "west", "without a heading, the nearer");
        assert_eq!(n.name(2 * n.snap(at, Some(90.0)).edge), "east");
        assert_eq!(n.name(2 * n.snap(at, Some(270.0)).edge), "west");
    }

    /// A place 22 m past the end of a driveway mapped one way out onto a
    /// town's street 60 m off (its garage ramp missing), beside a stub of
    /// road joined to nothing.
    /// As a destination it's put on the street, and reached; a car leaving
    /// from there starts on the driveway.
    #[test]
    fn past_a_road_nothing_reaches() {
        // Enough streets for a network a road can be cut off from.
        const N: usize = 17;
        let mut m = Map::grid(100.0, "");
        let ids: Vec<Vec<i64>> = (0..N).map(|r| (0..N).map(|c| m.node_at(m.cell_at(c as f64, r as f64))).collect()).collect();
        for i in 0..N {
            let column: Vec<i64> = ids.iter().map(|row| row[i]).collect();
            m.way_ids(&ids[i], &[("highway", "residential"), ("name", "main")]);
            m.way_ids(&column, &[("highway", "residential"), ("name", "cross")]);
        }
        let x = m.cell_at((N / 2) as f64, (N - 1) as f64);
        let y = m.node_at(m.offset(x, 0.0, -60.0));
        m.way_ids(&[y, ids[N - 1][N / 2]], &[("highway", "service"), ("oneway", "yes"), ("name", "drive")]);
        let (p, q) = (m.node_at(m.offset(x, -40.0, -85.0)), m.node_at(m.offset(x, 40.0, -85.0)));
        m.way_ids(&[p, q], &[("highway", "service"), ("name", "stub")]);
        let n = net(&m);
        let place = m.offset(x, 20.0, -70.0);
        let to = n.to(place);
        assert_eq!(n.name(2 * to.edge), "main");
        assert!(close(to.distance, 70.0, 1.0), "{} m", to.distance);
        let start = m.cell_at(0.5, 0.0);
        let from = n.snap(start, Some(90.0));
        assert!(plan::plan(n.g, &n.weights(FASTEST), FASTEST, from, Some(90.0), to, &mut Query::default()).is_some());
        assert!(n.f.nav().plan(start, Some(90.0), place));
        assert_eq!(n.name(2 * n.snap(place, None).edge), "drive");
    }
}

mod arrival_side {
    use super::*;

    /// The cost of arriving at a point north of a road from the west,
    /// minus that of arriving at the same spot from its south side.
    fn across_cost(tags: &[(&str, &str)]) -> (i64, i8) {
        let mut m = Map::grid(100.0, "a---x---b\n    |\n    y");
        let mut t = vec![("name", "axb")];
        t.extend_from_slice(tags);
        m.way("axb", &t);
        road(&mut m, "xy", "residential");
        let n = net(&m);
        let w = n.weights(FASTEST);
        let from = n.snap(m.between('a', 'x', 0.2), Some(90.0));
        let mid = m.between('x', 'b', 0.5);
        let north = n.to(m.offset(mid, 0.0, 30.0));
        let south = n.to(m.offset(mid, 0.0, -30.0));
        let a = plan::plan(n.g, &w, FASTEST, from, Some(90.0), north, &mut Query::default()).unwrap();
        let b = plan::plan(n.g, &w, FASTEST, from, Some(90.0), south, &mut Query::default()).unwrap();
        assert_eq!(b.arrive_side, 1, "south of an eastbound car is its right");
        (a.cost - b.cost, a.arrive_side)
    }

    /// A place across a busy two-way road.
    /// 30 s counted against crossing to it; it's said to be on the left.
    #[test]
    fn busy_road() {
        let (extra, side) = across_cost(&[("highway", "primary")]);
        assert_eq!(extra, plan::ACROSS_BUSY_SECONDS * 10);
        assert_eq!(side, -1);
    }

    /// A place across a quiet street.
    /// 5 s counted against it.
    #[test]
    fn quiet_street() {
        let (extra, _) = across_cost(&[("highway", "residential")]);
        assert_eq!(extra, plan::ACROSS_QUIET_SECONDS * 10);
    }

    /// A place across a one-way road.
    /// Nothing counted: both sides are at the kerb.
    #[test]
    fn one_way_road() {
        let (extra, _) = across_cost(&[("highway", "primary"), ("oneway", "yes")]);
        assert_eq!(extra, 0);
    }
}

mod left_hand {
    use super::*;

    const UK: [f64; 2] = [-1.50, 52.50];

    /// A T junction, entered from the stem, at `origin`.
    fn tee(origin: [f64; 2]) -> (Map, Net) {
        let mut m = Map::grid_at(
            origin,
            50.0,
            "
            a-----b-----c
                  |
                  d
            ",
        );
        road(&mut m, "ab", "residential");
        road(&mut m, "bc", "residential");
        road(&mut m, "bd", "residential");
        let n = net(&m);
        (m, n)
    }

    /// Seconds turning left out of the stem, minus turning right.
    fn left_minus_right(m: &Map, n: &Net) -> f64 {
        let from = m.between('d', 'b', 0.2);
        let l = n.route(from, Some(0.0), m.between('b', 'a', 0.5)).unwrap().seconds;
        let r = n.route(from, Some(0.0), m.between('b', 'c', 0.5)).unwrap().seconds;
        l - r
    }

    /// Junctions in Britain and in Michigan.
    /// Britain's are marked as keeping left; Michigan's aren't.
    #[test]
    fn marked_where_traffic_keeps_left() {
        let (m, n) = tee(UK);
        assert_ne!(n.g.vertices[n.vertex(m.ll('b')) as usize].flags & VERTEX_LEFT_HAND, 0);
        let (m, n) = tee(Map::ORIGIN);
        assert_eq!(n.g.vertices[n.vertex(m.ll('b')) as usize].flags & VERTEX_LEFT_HAND, 0);
    }

    /// Turning left and right at the same T junction.
    /// Crossing oncoming traffic takes longer: left in Michigan, right in
    /// Britain, by the same 1.25 s.
    #[test]
    fn crossing_traffic_costs_more() {
        let (m, n) = tee(Map::ORIGIN);
        let us = left_minus_right(&m, &n);
        let (m, n) = tee(UK);
        let uk = left_minus_right(&m, &n);
        assert!(close(us, 1.25, 0.05), "{us}");
        assert!(close(uk, -1.25, 0.05), "{uk}");
    }

    /// A diamond: two mirror-image ways from s to t, one by two lefts and
    /// one by two rights.
    /// Michigan's route takes the rights; Britain's the lefts.
    #[test]
    fn route_choice_flips() {
        let roads_of = |origin: [f64; 2]| {
            let mut m = Map::grid_at(
                origin,
                50.0,
                "
                      t
                      |
                w-----y-----e
                |           |
                |           |
                l-----x-----r
                      |
                      s
                ",
            );
            for p in ["sx", "xl", "lw", "wy", "xr", "re", "ey", "yt"] {
                road(&mut m, p, "residential");
            }
            let n = net(&m);
            let r = n.route(m.between('s', 'x', 0.5), Some(0.0), m.between('y', 't', 0.5)).unwrap();
            n.roads(&r)
        };
        assert!(roads_of(Map::ORIGIN).contains(&"xr".to_owned()), "two rights in Michigan");
        assert!(roads_of(UK).contains(&"xl".to_owned()), "two lefts in Britain");
    }

    /// A place across a busy road in Britain, on the car's left.
    /// Nothing counted against it: the left is the near side there.
    #[test]
    fn near_side_is_left() {
        let mut m = Map::grid_at(UK, 100.0, "a---x---b\n    |\n    y");
        road(&mut m, "axb", "primary");
        road(&mut m, "xy", "residential");
        let n = net(&m);
        let w = n.weights(FASTEST);
        let from = n.snap(m.between('a', 'x', 0.2), Some(90.0));
        let mid = m.between('x', 'b', 0.5);
        let left = plan::plan(n.g, &w, FASTEST, from, Some(90.0), n.to(m.offset(mid, 0.0, 30.0)), &mut Query::default()).unwrap();
        let right = plan::plan(n.g, &w, FASTEST, from, Some(90.0), n.to(m.offset(mid, 0.0, -30.0)), &mut Query::default()).unwrap();
        assert_eq!(right.cost - left.cost, plan::ACROSS_BUSY_SECONDS * 10);
    }
}

mod turn_costs {
    use super::*;

    /// Straight on, right and left through the block's middle junction.
    /// Straight costs next to nothing; right about 3.75 s; left 5 s.
    #[test]
    fn by_angle_and_side() {
        let m = block();
        let n = net(&m);
        let (from, h) = west_of_e(&m);
        let secs = |to: char| n.route(from, h, m.between('e', to, 0.2)).unwrap().seconds;
        let driving = 120.0 / (25.0 / 3.6);
        let (s, r, l) = (secs('f') - driving, secs('h') - driving, secs('b') - driving);
        assert!(s.abs() < 0.1, "straight {s}");
        assert!(close(r, 3.75, 0.1), "right {r}");
        assert!(close(l, 5.0, 0.1), "left {l}");
    }

    /// A right-angled bend where two ways meet and nothing else does.
    /// No turn cost: it's one road.
    #[test]
    fn bends_are_free() {
        let mut m = Map::grid(
            50.0,
            "
            a-----b
                  |
                  c
            ",
        );
        road(&mut m, "ab", "residential");
        road(&mut m, "bc", "residential");
        let n = net(&m);
        let r = n.route(m.ll('a'), Some(90.0), m.ll('c')).unwrap();
        assert!(close(r.seconds, r.meters / (25.0 / 3.6), 0.05), "{} s for {} m", r.seconds, r.meters);
    }

    /// A sharp turn back against a gentler one, each the way to a road
    /// that leaves a junction at its own angle.
    /// The sharper the turn, the longer it takes.
    #[test]
    fn sharper_takes_longer() {
        let mut m = Map::grid(
            50.0,
            "
                        n
                        |
            a-----------x-----b
                    /   |
                   s    c
            ",
        );
        road(&mut m, "ax", "residential");
        road(&mut m, "xb", "residential");
        road(&mut m, "xn", "residential");
        road(&mut m, "xs", "residential");
        road(&mut m, "xc", "residential");
        let n = net(&m);
        let from = m.between('a', 'x', 0.8);
        let turn = |to: char| {
            let r = n.route(from, Some(90.0), m.between('x', to, 0.5)).unwrap();
            r.seconds - r.meters / (25.0 / 3.6)
        };
        let (right, sharp_right) = (turn('c'), turn('s'));
        assert!(sharp_right > right + 1.0, "sharp {sharp_right}, square {right}");
        assert!(turn('n') > right, "a left crosses traffic");
    }
}

mod overlay_matches_plain_search {
    use super::*;
    use std::sync::LazyLock;

    /// A 24 by 24 grid of mixed roads 100 m apart, some one way, some
    /// missing, a few turns restricted: big enough for the overlay's cells.
    static GRID: LazyLock<Net> = LazyLock::new(|| {
        let mut m = Map::grid(100.0, "o");
        let n = 24;
        let mut rng = 0x9E37_79B9_7F4A_7C15u64;
        let mut next = move || {
            rng ^= rng << 13;
            rng ^= rng >> 7;
            rng ^= rng << 17;
            rng
        };
        let ids: Vec<Vec<i64>> = (0..n).map(|r| (0..n).map(|c| m.node_at(m.cell_at(c as f64, r as f64 + 1.0))).collect()).collect();
        let kinds = ["primary", "secondary", "tertiary", "residential", "residential", "unclassified"];
        let mut horizontal = Vec::new();
        for r in 0..n {
            for c in 0..n {
                for (dr, dc) in [(0, 1), (1, 0)] {
                    let (r2, c2) = (r + dr, c + dc);
                    if r2 >= n || c2 >= n || next() % 10 == 0 {
                        continue;
                    }
                    let kind = kinds[(next() % kinds.len() as u64) as usize];
                    let mut tags = vec![("highway", kind)];
                    match next() % 8 {
                        0 => tags.push(("oneway", "yes")),
                        1 => tags.push(("oneway", "-1")),
                        2 => tags.push(("maxspeed", "40")),
                        _ => {}
                    }
                    let w = m.way_ids(&[ids[r][c], ids[r2][c2]], &tags);
                    if dc == 1 {
                        horizontal.push((r, c, w));
                    }
                }
            }
        }
        // Straight on banned eastbound at some junctions.
        for &(r, c, w) in horizontal.iter().filter(|_| next() % 12 == 0) {
            if let Some(&(_, _, to)) = horizontal.iter().find(|h| h.0 == r && h.1 == c + 1) {
                m.relation(
                    &[(Kind::Way, w, "from"), (Kind::Node, ids[r][c + 1], "via"), (Kind::Way, to, "to")],
                    &[("type", "restriction"), ("restriction", "no_straight_on")],
                );
            }
        }
        net(&m)
    });

    /// Random queries, overlay and plain search alike.
    /// The same cost each time; the overlay's path drives only turns that
    /// exist and costs what it says.
    fn compare(p: Preferences, queries: usize) {
        let n = &*GRID;
        let g = n.g;
        assert!(!g.levels.is_empty(), "the grid has overlay levels");
        let metric = Metric::new(g, p);
        let w = n.weights(p);
        let mut q = Query::default();
        let mut rng = 0x2545_F491_4F6C_DD1Du64;
        let mut next = move || {
            rng ^= rng << 13;
            rng ^= rng >> 7;
            rng ^= rng << 17;
            rng
        };
        let (mut done, mut found) = (0, 0);
        while done < queries {
            let (s, t) = ((next() % g.segments() as u64) as u32, (next() % g.segments() as u64) as u32);
            if !g.drivable(s) || !g.drivable(t) || g.is_copy(s) || g.is_copy(t) {
                continue;
            }
            done += 1;
            let src = [(s, metric.segment(s) as i64 / 2)];
            let dst = [(t, -(metric.segment(t) as i64 / 2))];
            let a = q.run(g, &metric, &w, &src, &dst);
            let b = dijkstra(g, &metric, &src, &dst);
            assert_eq!(a.as_ref().map(|p| p.cost), b.as_ref().map(|p| p.cost), "{s} → {t}");
            if let Some(a) = a {
                found += 1;
                let mut total = src[0].1 + dst[0].1;
                for p in a.segments.windows(2) {
                    assert!(g.turns_from(p[0]).any(|x| x == p[1]), "no turn {} → {}", p[0], p[1]);
                    total += (metric.turn(p[0], p[1]) + metric.segment(p[1])) as i64;
                }
                assert_eq!(total, a.cost, "path cost");
            }
        }
        assert!(found > queries / 2, "{found} of {queries} found");
    }

    /// The fastest metric, precomputed in the file.
    /// Overlay and plain search agree on 300 queries.
    #[test]
    fn fastest() {
        compare(FASTEST, 300);
    }

    /// Avoiding highways, precomputed.
    /// They agree.
    #[test]
    fn avoiding_highways() {
        compare(PRECOMPUTED[1], 200);
    }

    /// Shortest and economical, customized when asked for.
    /// They agree.
    #[test]
    fn customized() {
        compare(prefs(Objective::Shortest), 150);
        compare(prefs(Objective::Economical), 150);
    }
}

mod unreachable {
    use super::*;

    /// Two roads that don't meet.
    /// No route between them, and the trip is left unplanned.
    #[test]
    fn island() {
        let mut m = Map::grid(100.0, "a---b   c---d");
        road(&mut m, "ab", "residential");
        road(&mut m, "cd", "residential");
        let n = net(&m);
        assert!(n.route(m.between('a', 'b', 0.5), Some(90.0), m.between('c', 'd', 0.5)).is_none());
        let mut nav = n.f.nav();
        assert!(!nav.plan(m.between('a', 'b', 0.5), Some(90.0), m.between('c', 'd', 0.5)));
        assert!(nav.route.is_none());
    }

    /// A one-way road the only link.
    /// Along it there's a route; back, none.
    #[test]
    fn one_way_trap() {
        let mut m = Map::grid(100.0, "a---b---c---d");
        road(&mut m, "ab", "residential");
        m.way("bc", &[("highway", "residential"), ("oneway", "yes"), ("name", "bc")]);
        road(&mut m, "cd", "residential");
        let n = net(&m);
        let (west, east) = (m.between('a', 'b', 0.5), m.between('c', 'd', 0.5));
        assert!(n.route(west, Some(90.0), east).is_some());
        assert!(n.route(east, Some(270.0), west).is_none());
    }

    /// A closed road the only link.
    /// No route across it.
    #[test]
    fn closed_link() {
        let mut m = Map::grid(100.0, "a---b---c---d");
        road(&mut m, "ab", "residential");
        m.way("bc", &[("highway", "residential"), ("access", "no"), ("name", "bc")]);
        road(&mut m, "cd", "residential");
        let n = net(&m);
        assert!(n.route(m.between('a', 'b', 0.5), Some(90.0), m.between('c', 'd', 0.5)).is_none());
    }
}
