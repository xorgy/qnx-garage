//! The toolchain from PBF to the routing and search files: what ingest
//! keeps, what the routing file says of each road and junction, what the
//! search file indexes, and that a build is reproducible.

use annaiki_itest::pbf::Kind;
use annaiki_itest::*;
use annaiki_route::file::*;
use annaiki_tilegen::ingest::{self, Bbox};
use annaiki_tilegen::region::Region;
use annaiki_tilegen::rosm::Rosm;
use std::path::Path;

fn leak(path: &Path) -> &'static [u8] {
    let file = std::fs::File::open(path).unwrap();
    Box::leak(Box::new(unsafe { memmap2::Mmap::map(&file) }.unwrap()))
}

fn rosm(path: &Path) -> Rosm<'static> {
    Rosm::new(leak(path)).expect("rosm")
}

fn way_tags(r: &Rosm, id: i64) -> Option<Vec<(String, String)>> {
    let w = r.ways.iter().find(|w| w.id == id)?;
    Some(r.tag_slice(w.tags).iter().map(|(k, v)| (k.to_owned(), v.to_owned())).collect())
}

fn node_tags(r: &Rosm, id: i64) -> Option<Vec<(String, String)>> {
    let n = r.nodes.iter().find(|n| n.id == id)?;
    Some(r.tag_slice(n.tags).iter().map(|(k, v)| (k.to_owned(), v.to_owned())).collect())
}

fn has(tags: &[(String, String)], k: &str) -> bool {
    tags.iter().any(|t| t.0 == k)
}

/// The node ids a road kept, if it kept any.
fn refs_of(r: &Rosm, id: i64) -> Option<Vec<i64>> {
    (0..r.ref_ways.len()).find(|&i| r.ways[r.ref_ways[i].way as usize].id == id).map(|i| r.ref_way_ids(i).to_vec())
}

/// The edges of the road called `name`.
fn edges<'a>(g: &'a Routing, name: &str) -> Vec<&'a Edge> {
    g.edges.iter().filter(|e| g.str(g.ways[e.way as usize].name) == name).collect()
}

fn edge<'a>(g: &'a Routing, name: &str) -> &'a Edge {
    let e = edges(g, name);
    assert_eq!(e.len(), 1, "{name}: {} edges", e.len());
    e[0]
}

/// The vertex at a map node, if it's one.
fn vertex(g: &Routing, m: &Map, n: char) -> Option<Vertex> {
    let c = m.e7(n);
    g.vertices.iter().find(|v| v.coord == c).copied()
}

/// One road from a to b, tagged, the rest of the map empty.
fn one_road(t: &[(&str, &str)]) -> (Map, Fixture) {
    let mut m = Map::grid(100.0, "a-----b");
    m.way("ab", t);
    let f = Fixture::build(&m);
    (m, f)
}

mod ingest_tags {
    use super::*;

    /// A road with tags the map reads and tags it doesn't.
    /// Its name, class, limit, lanes and destinations stay; import ids,
    /// notes and sources go.
    #[test]
    fn road_keeps_what_navigation_reads() {
        let mut m = Map::grid(100.0, "a---b");
        let w = m.way(
            "ab",
            &[
                ("highway", "primary"),
                ("name", "Main Street"),
                ("maxspeed", "45 mph"),
                ("turn:lanes", "left|through"),
                ("destination:ref", "US 127"),
                ("tiger:cfcc", "A41"),
                ("source", "survey"),
                ("note", "check this"),
            ],
        );
        let f = Fixture::build(&m);
        let t = way_tags(&rosm(&f.rosm), w).expect("road kept");
        for k in ["highway", "name", "maxspeed", "turn:lanes", "destination:ref"] {
            assert!(has(&t, k), "{k} dropped: {t:?}");
        }
        for k in ["tiger:cfcc", "source", "note"] {
            assert!(!has(&t, k), "{k} kept: {t:?}");
        }
    }

    /// A place with its address, hours and contact details.
    /// What search shows (name, kind, brand, address, hours) stays; the
    /// phone number and website go.
    #[test]
    fn place_keeps_what_search_reads() {
        let mut m = Map::grid(100.0, "a---b");
        m.way("ab", &[("highway", "residential")]);
        let p = m.point_near(
            'a',
            20.0,
            20.0,
            &[
                ("amenity", "cafe"),
                ("name", "Bean There"),
                ("brand", "Bean"),
                ("opening_hours", "Mo-Fr 07:00-17:00"),
                ("addr:housenumber", "12"),
                ("addr:street", "Main Street"),
                ("phone", "+1 555 0100"),
                ("website", "https://example.com"),
            ],
        );
        let f = Fixture::build(&m);
        let t = node_tags(&rosm(&f.rosm), p).expect("place kept");
        for k in ["amenity", "name", "brand", "opening_hours", "addr:housenumber", "addr:street"] {
            assert!(has(&t, k), "{k} dropped: {t:?}");
        }
        assert!(!has(&t, "phone") && !has(&t, "website"), "{t:?}");
    }

    /// A node tagged only with what nothing reads.
    /// It isn't written at all; a node with one kept tag is.
    #[test]
    fn node_with_nothing_kept_goes() {
        let mut m = Map::grid(100.0, "a---b");
        m.way("ab", &[("highway", "residential")]);
        let junk = m.point_near('a', 30.0, 0.0, &[("source", "survey"), ("fixme", "position")]);
        let kept = m.point_near('b', 30.0, 0.0, &[("highway", "stop")]);
        let f = Fixture::build(&m);
        let r = rosm(&f.rosm);
        assert!(node_tags(&r, junk).is_none());
        assert_eq!(node_tags(&r, kept).unwrap(), vec![("highway".to_owned(), "stop".to_owned())]);
    }
}

mod node_ids {
    use super::*;

    /// A road through four nodes.
    /// Its OSM node ids are kept in order, so junctions and restrictions
    /// find their nodes.
    #[test]
    fn roads_keep_their_node_ids() {
        let mut m = Map::grid(100.0, "a--b--c--d");
        let w = m.way("abcd", &[("highway", "residential")]);
        let f = Fixture::build(&m);
        assert_eq!(refs_of(&rosm(&f.rosm), w).unwrap(), "abcd".chars().map(|c| m.node_id(c)).collect::<Vec<_>>());
    }

    /// A car ferry across water.
    /// Its node ids are kept like a road's.
    #[test]
    fn ferries_keep_their_node_ids() {
        let mut m = Map::grid(100.0, "a--b");
        let w = m.way("ab", &[("route", "ferry"), ("motor_vehicle", "yes")]);
        let f = Fixture::build(&m);
        assert_eq!(refs_of(&rosm(&f.rosm), w).unwrap(), vec![m.node_id('a'), m.node_id('b')]);
    }

    /// A building, a river and a railway.
    /// They keep their coordinates but not their node ids.
    #[test]
    fn other_ways_drop_node_ids() {
        let mut m = Map::grid(100.0, "a--b--c\nd--e--f\ng--h");
        m.way("gh", &[("highway", "residential")]);
        let river = m.way("abc", &[("waterway", "river"), ("name", "Grand River")]);
        let rail = m.way("def", &[("railway", "rail")]);
        let building = m.area(m.ll('e'), 20.0, 20.0, &[("building", "yes")]);
        let f = Fixture::build(&m);
        let r = rosm(&f.rosm);
        for w in [river, rail, building] {
            assert!(way_tags(&r, w).is_some(), "way {w} kept");
            assert!(refs_of(&r, w).is_none(), "way {w} has node ids");
        }
        let river = r.ways.iter().find(|w| w.id == river).unwrap();
        assert_eq!(r.way_coords(river).len(), 3);
    }
}

mod untagged_ways {
    use super::*;

    /// A way with no tags that nothing refers to.
    /// It isn't kept.
    #[test]
    fn untagged_way_alone_goes() {
        let mut m = Map::grid(100.0, "a--b\nc--d");
        m.way("ab", &[("highway", "residential")]);
        let bare = m.way("cd", &[]);
        let f = Fixture::build(&m);
        assert!(!rosm(&f.rosm).ways.iter().any(|w| w.id == bare));
    }

    /// An untagged way that's the outer ring of a lake multipolygon.
    /// It's kept, as the relation's member.
    #[test]
    fn untagged_member_is_kept() {
        let mut m = Map::grid(100.0, "a--b");
        m.way("ab", &[("highway", "residential")]);
        let c = m.ll('a');
        let ring = m.area(m.offset(c, 0.0, 300.0), 200.0, 200.0, &[]);
        m.relation(&[(Kind::Way, ring, "outer")], &[("type", "multipolygon"), ("natural", "water"), ("name", "Mill Pond")]);
        let f = Fixture::build(&m);
        let r = rosm(&f.rosm);
        let wi = r.ways.iter().position(|w| w.id == ring).expect("member kept");
        let rel = &r.relations[0];
        assert!(r.members[rel.members[0] as usize..rel.members[1] as usize].iter().any(|mm| mm.way as usize == wi));
    }

    /// A way tagged only with what nothing reads, in no relation.
    /// It goes like an untagged one.
    #[test]
    fn way_with_only_dropped_tags_goes() {
        let mut m = Map::grid(100.0, "a--b\nc--d");
        m.way("ab", &[("highway", "residential")]);
        let w = m.way("cd", &[("source", "bing"), ("note", "unknown")]);
        let f = Fixture::build(&m);
        assert!(!rosm(&f.rosm).ways.iter().any(|x| x.id == w));
    }
}

mod relations {
    use super::*;

    fn kept_types(f: &Fixture) -> Vec<String> {
        let r = rosm(&f.rosm);
        let mut t: Vec<String> = r.relations.iter().map(|x| r.tag_slice(x.tags).get("type").unwrap_or("").to_owned()).collect();
        t.sort();
        t
    }

    /// A multipolygon, an administrative boundary and a road route over the
    /// same roads.
    /// All three are kept, with their members.
    #[test]
    fn areas_boundaries_and_routes_kept() {
        let mut m = Map::grid(100.0, "a----b\n|    |\nd----c");
        let w = m.way("abcda", &[("highway", "residential")]);
        m.relation(&[(Kind::Way, w, "outer")], &[("type", "multipolygon"), ("landuse", "residential")]);
        m.relation(&[(Kind::Way, w, "outer")], &[("type", "boundary"), ("boundary", "administrative"), ("admin_level", "8"), ("name", "Testville")]);
        m.relation(&[(Kind::Way, w, "")], &[("type", "route"), ("route", "road"), ("network", "US:US"), ("ref", "127")]);
        let f = Fixture::build(&m);
        assert_eq!(kept_types(&f), ["boundary", "multipolygon", "route"]);
        let r = rosm(&f.rosm);
        for rel in r.relations {
            assert_eq!(rel.members[1] - rel.members[0], 1);
        }
    }

    /// A turn restriction from one road to another at a node.
    /// It's kept with its via node, for routing.
    #[test]
    fn restrictions_kept_with_via_node() {
        let mut m = Map::grid(100.0, "a--b--c\n   |\n   d");
        let ab = m.way("ab", &[("highway", "residential")]);
        let bc = m.way("bc", &[("highway", "residential")]);
        m.way("bd", &[("highway", "residential")]);
        m.restriction("no_left_turn", ab, 'b', bc);
        let f = Fixture::build(&m);
        let r = rosm(&f.rosm);
        assert_eq!(kept_types(&f), ["restriction"]);
        let via = r.relation_nodes(0);
        assert_eq!(via.len(), 1);
        assert_eq!(via[0].id, m.node_id('b'));
        assert_eq!(r.str(via[0].role), "via");
    }

    /// Bus routes, sites and public transport routes.
    /// None of them is kept: nothing reads them.
    #[test]
    fn other_relations_dropped() {
        let mut m = Map::grid(100.0, "a--b");
        let w = m.way("ab", &[("highway", "primary")]);
        m.relation(&[(Kind::Way, w, "")], &[("type", "route"), ("route", "bus"), ("ref", "4")]);
        m.relation(&[(Kind::Way, w, "")], &[("type", "site"), ("name", "Campus")]);
        m.relation(&[(Kind::Way, w, "")], &[("type", "route_master"), ("route_master", "bus")]);
        let f = Fixture::build(&m);
        assert!(kept_types(&f).is_empty());
    }
}

mod bbox_subset {
    use super::*;

    /// Ingest cut to a box around `lo`..`hi` (degrees).
    fn subset(f: &Fixture, lo: [f64; 2], hi: [f64; 2]) -> Rosm<'static> {
        let out = f.dir.join(format!("subset-{}-{}.rosm", lo[0], lo[1]));
        let bbox = Bbox::parse(&format!("{},{},{},{}", lo[0], lo[1], hi[0], hi[1])).unwrap();
        ingest::ingest(&f.dir.join("map.osm.pbf"), &out, Some(&Region::rect(bbox, 0.01)));
        rosm(&out)
    }

    /// Roads 10 km apart, a box around one.
    /// The one in the box is kept; the one beyond its margin isn't.
    #[test]
    fn ways_outside_the_box_go() {
        let mut m = Map::grid(1000.0, "a-b--------c-d");
        let near = m.way("ab", &[("highway", "primary"), ("name", "Near Road")]);
        let far = m.way("cd", &[("highway", "primary"), ("name", "Far Road")]);
        let f = Fixture::build(&m);
        let (a, b) = (m.ll('a'), m.ll('b'));
        let r = subset(&f, [a[0] - 0.001, a[1] - 0.001], [b[0] + 0.001, b[1] + 0.001]);
        assert!(r.ways.iter().any(|w| w.id == near));
        assert!(!r.ways.iter().any(|w| w.id == far));
        assert_eq!(r.bbox.map(|b| b[0]), Some(e7([a[0] - 0.001, 0.0])[0]));
    }

    /// A road crossing the box's edge.
    /// It's kept, with its points within the margin.
    #[test]
    fn ways_touching_the_box_stay() {
        let mut m = Map::grid(500.0, "a-b-c");
        let w = m.way("abc", &[("highway", "primary")]);
        let f = Fixture::build(&m);
        let (a, b) = (m.ll('a'), m.ll('b'));
        let r = subset(&f, [a[0] - 0.001, a[1] - 0.001], [(a[0] + b[0]) / 2.0, a[1] + 0.001]);
        let kept = r.ways.iter().find(|x| x.id == w).expect("crossing road kept");
        assert!(r.way_coords(kept).len() >= 2);
    }

    /// A lake whose shore passes through the box, the rest of its outline
    /// far outside it.
    /// All its member ways come with it, so its ring closes.
    #[test]
    fn multipolygons_reaching_the_box_are_completed() {
        let mut m = Map::grid(100.0, "a-b");
        m.way("ab", &[("highway", "residential")]);
        let c = m.ll('a');
        // Two halves of a 20 km lake, its south shore starting at `a`.
        let [sw, s1, se, ne, nw] = [(0.0, 0.0), (100.0, 0.0), (20_000.0, 0.0), (20_000.0, 20_000.0), (0.0, 20_000.0)].map(|(e, n)| m.offset(c, e, n));
        let south = m.way_at(&[sw, s1, se, ne], &[]);
        let north = m.way_at(&[ne, nw, sw], &[]);
        m.relation(&[(Kind::Way, south, "outer"), (Kind::Way, north, "outer")], &[("type", "multipolygon"), ("natural", "water"), ("name", "Big Lake")]);
        let f = Fixture::build(&m);
        let r = subset(&f, [c[0] - 0.001, c[1] - 0.001], [c[0] + 0.001, c[1] + 0.001]);
        for (w, n) in [(south, 4), (north, 3)] {
            let way = r.ways.iter().find(|x| x.id == w).unwrap_or_else(|| panic!("member {w} missing"));
            assert_eq!(r.way_coords(way).len(), n, "member {w} whole");
        }
    }
}

mod polygon_region {
    use super::*;

    /// Roads in each arm of an L-shaped region, and one in its notch.
    ///
    /// ```text
    /// +-----+
    /// | a-b |
    /// |     +-----+
    /// | c-d   e-f |      g-h in the notch above e-f
    /// +-----------+
    /// ```
    /// Those in the region are kept, the one in the notch isn't, and the
    /// ROSM records no box: it's an extract, not a subset.
    #[test]
    fn cut_to_a_polygon() {
        let mut m = Map::grid(1000.0, "a-b\n\n\n\nc-d-------e-f\n");
        let (a, f_) = (m.ll('a'), m.ll('f'));
        let g = m.offset(m.ll('e'), 0.0, 4000.0);
        let h = m.offset(m.ll('f'), 0.0, 4000.0);
        let notch = m.way_at(&[g, h], &[("highway", "primary"), ("name", "Notch Road")]);
        let top = m.way("ab", &[("highway", "primary"), ("name", "Top Road")]);
        let bottom = m.way("ef", &[("highway", "primary"), ("name", "Far Road")]);
        let fix = Fixture::build(&m);
        // The L, a little outside the roads.
        let (x0, x1, xm) = (a[0] - 0.01, f_[0] + 0.01, (m.ll('d')[0] + m.ll('e')[0]) / 2.0);
        let (y0, y1, ym) = (f_[1] - 0.01, a[1] + 0.01, (a[1] + f_[1]) / 2.0);
        let poly = format!("l\n1\n {x0} {y0}\n {x1} {y0}\n {x1} {ym}\n {xm} {ym}\n {xm} {y1}\n {x0} {y1}\nEND\nEND\n");
        let out = fix.dir.join("poly.rosm");
        ingest::ingest(&fix.dir.join("map.osm.pbf"), &out, Some(&Region::poly(&poly, 0.001).unwrap()));
        let r = rosm(&out);
        assert!(r.ways.iter().any(|w| w.id == top) && r.ways.iter().any(|w| w.id == bottom));
        assert!(!r.ways.iter().any(|w| w.id == notch));
        assert!(r.bbox.is_none());
    }
}

mod routing_vertices {
    use super::*;

    /// A bent road through five nodes with nothing joining it.
    /// Only its two ends are vertices, joined by one edge along all of it.
    #[test]
    fn only_ends_and_junctions_are_vertices() {
        let mut m = Map::grid(100.0, "a--b--c\n      |\n      d--e");
        m.way("abcde", &[("highway", "residential"), ("name", "Bent Road")]);
        let f = Fixture::build(&m);
        let g = f.routing();
        assert_eq!(g.vertices.len(), 2);
        let e = edge(g, "Bent Road");
        assert!((e.length - 1100.0).abs() < 2.0, "length {}", e.length);
        assert!(vertex(g, &m, 'a').is_some() && vertex(g, &m, 'e').is_some() && vertex(g, &m, 'c').is_none());
    }

    /// A T junction: a road ending on another's middle.
    /// Four vertices (three ends and the junction) and three edges.
    #[test]
    fn junction_splits_roads() {
        let mut m = Map::grid(100.0, "a--b--c\n   |\n   d");
        m.way("abc", &[("highway", "primary"), ("name", "Main Street")]);
        m.way("bd", &[("highway", "residential"), ("name", "Oak Street")]);
        let f = Fixture::build(&m);
        let g = f.routing();
        assert_eq!(g.vertices.len(), 4);
        assert_eq!(edges(g, "Main Street").len(), 2);
        assert_eq!(edges(g, "Oak Street").len(), 1);
        let b = vertex(g, &m, 'b').expect("junction");
        assert_eq!(b.roads, 3);
    }

    /// Bollards in a road's middle, and an open gate in another's.
    /// The bollards are a closed barrier vertex splitting the road; the gate
    /// isn't a vertex but slows the edge it's on.
    #[test]
    fn closed_barriers_are_vertices() {
        let mut m = Map::grid(100.0, "a--b--c\nd--e--f");
        m.way("abc", &[("highway", "residential"), ("name", "Bollard Lane")]);
        m.way("def", &[("highway", "residential"), ("name", "Gate Lane")]);
        m.tag('b', &[("barrier", "bollard")]);
        m.tag('e', &[("barrier", "gate")]);
        let f = Fixture::build(&m);
        let g = f.routing();
        let b = vertex(g, &m, 'b').expect("bollards are a vertex");
        assert_ne!(b.flags & VERTEX_BARRIER, 0);
        assert_eq!(edges(g, "Bollard Lane").len(), 2);
        assert!(vertex(g, &m, 'e').is_none());
        assert_eq!(edge(g, "Gate Lane").stops, [1, 1]);
    }

    /// Signals, a stop sign and a mini roundabout at junctions.
    /// Each junction's vertex carries its flag.
    #[test]
    fn junction_controls_flag_vertices() {
        let mut m = Map::grid(100.0, "a--b--c--d--e\n   |  |  |\n   f  g  h");
        m.way("abcde", &[("highway", "primary")]);
        m.way("bf", &[("highway", "residential")]);
        m.way("cg", &[("highway", "residential")]);
        m.way("dh", &[("highway", "residential")]);
        m.tag('b', &[("highway", "traffic_signals")]);
        m.tag('c', &[("highway", "stop")]);
        m.tag('d', &[("highway", "mini_roundabout")]);
        let f = Fixture::build(&m);
        let g = f.routing();
        assert_ne!(vertex(g, &m, 'b').unwrap().flags & VERTEX_SIGNALS, 0);
        assert_ne!(vertex(g, &m, 'c').unwrap().flags & VERTEX_STOP, 0);
        assert_ne!(vertex(g, &m, 'd').unwrap().flags & VERTEX_MINI_ROUNDABOUT, 0);
        assert_eq!(vertex(g, &m, 'f').unwrap().flags & (VERTEX_SIGNALS | VERTEX_STOP), 0);
    }

    /// The same road in Michigan and in England.
    /// Only England's vertices say traffic keeps left.
    #[test]
    fn left_hand_traffic_by_place() {
        for (origin, left) in [(Map::ORIGIN, false), ([-1.5, 52.5], true), ([139.7, 35.6], true)] {
            let mut m = Map::grid_at(origin, 100.0, "a--b");
            m.way("ab", &[("highway", "residential")]);
            let f = Fixture::build(&m);
            let g = f.routing();
            assert!(g.vertices.iter().all(|v| (v.flags & VERTEX_LEFT_HAND != 0) == left), "{origin:?}");
        }
    }
}

mod edge_class_speed {
    use super::*;

    /// Roads of each class with no posted limit.
    /// Each takes its class and the class's default speed both ways.
    #[test]
    fn class_defaults() {
        for (highway, class, kmh) in [
            ("primary", CLASS_PRIMARY, 65),
            ("secondary", CLASS_SECONDARY, 55),
            ("tertiary", CLASS_TERTIARY, 45),
            ("residential", CLASS_RESIDENTIAL, 25),
            ("living_street", CLASS_LIVING_STREET, 10),
            ("unclassified", CLASS_UNCLASSIFIED, 35),
        ] {
            let (_, f) = one_road(&[("highway", highway), ("name", "R")]);
            let e = *edge(f.routing(), "R");
            assert_eq!((e.class, e.speed), (class, [kmh, kmh]), "{highway}");
        }
    }

    /// Posted limits in mph and km/h, on a street and a motorway.
    /// A street's is driven at 80% of it, a motorway's at 90%.
    #[test]
    fn posted_limits_discounted() {
        let (_, f) = one_road(&[("highway", "residential"), ("name", "R"), ("maxspeed", "30 mph")]);
        assert_eq!(edge(f.routing(), "R").speed, [39, 39]);
        let (_, f) = one_road(&[("highway", "primary"), ("name", "R"), ("maxspeed", "50")]);
        assert_eq!(edge(f.routing(), "R").speed, [40, 40]);
        let (_, f) = one_road(&[("highway", "motorway"), ("name", "R"), ("maxspeed", "70 mph")]);
        assert_eq!(edge(f.routing(), "R").speed, [101, 0]);
    }

    /// A limit each way, an advisory speed and a gravel surface.
    /// Each way keeps its own limit; the advisory and the surface cap them.
    #[test]
    fn directional_limits_advisories_and_surfaces() {
        let (_, f) = one_road(&[("highway", "primary"), ("name", "R"), ("maxspeed:forward", "50"), ("maxspeed:backward", "100")]);
        assert_eq!(edge(f.routing(), "R").speed, [40, 80]);
        let (_, f) = one_road(&[("highway", "primary"), ("name", "R"), ("maxspeed", "100"), ("maxspeed:advisory", "40")]);
        assert_eq!(edge(f.routing(), "R").speed, [40, 40]);
        let (_, f) = one_road(&[("highway", "primary"), ("name", "R"), ("surface", "gravel")]);
        let e = edge(f.routing(), "R");
        assert_eq!(e.speed, [40, 40]);
        assert_ne!(e.flags & EDGE_UNPAVED, 0);
    }

    /// Parking aisles, driveways and alleys.
    /// They're service roads at walking pace, alleys a little faster.
    #[test]
    fn service_roads_slow() {
        for (service, kmh) in [("parking_aisle", 8), ("driveway", 8), ("alley", 12)] {
            let (_, f) = one_road(&[("highway", "service"), ("service", service), ("name", "R")]);
            let e = *edge(f.routing(), "R");
            assert_eq!((e.class, e.speed), (CLASS_SERVICE, [kmh, kmh]), "{service}");
        }
    }
}

mod edge_direction {
    use super::*;

    fn speed(t: &[(&str, &str)]) -> [u8; 2] {
        let mut t = t.to_vec();
        t.push(("name", "R"));
        let (_, f) = one_road(&t);
        edge(f.routing(), "R").speed
    }

    /// One-way streets either way, and one that says it isn't.
    /// The way it can't be driven has no speed.
    #[test]
    fn oneway_tags() {
        assert_eq!(speed(&[("highway", "residential"), ("oneway", "yes")]), [25, 0]);
        assert_eq!(speed(&[("highway", "residential"), ("oneway", "-1")]), [0, 25]);
        assert_eq!(speed(&[("highway", "residential"), ("oneway", "no")]), [25, 25]);
    }

    /// Motorways, their ramps and roundabouts, untagged.
    /// They're one way along their drawing.
    #[test]
    fn implied_oneway() {
        assert_eq!(speed(&[("highway", "motorway")])[1], 0);
        assert_eq!(speed(&[("highway", "motorway_link")])[1], 0);
        assert_eq!(speed(&[("highway", "residential"), ("junction", "roundabout")])[1], 0);
    }

    /// A reversible road and one closed to cars.
    /// Neither is in the routing file.
    #[test]
    fn undrivable_roads_left_out() {
        for t in [
            &[("highway", "primary"), ("oneway", "reversible"), ("name", "R")][..],
            &[("highway", "residential"), ("access", "no"), ("name", "R")],
            &[("highway", "residential"), ("motor_vehicle", "no"), ("name", "R")],
            &[("highway", "track"), ("name", "R")],
            &[("highway", "footway"), ("name", "R")],
        ] {
            let mut m = Map::grid(100.0, "a--b\nc--d");
            m.way("ab", t);
            m.way("cd", &[("highway", "residential"), ("name", "Other")]);
            let f = Fixture::build(&m);
            assert!(edges(f.routing(), "R").is_empty(), "{t:?}");
        }
    }
}

mod edge_flags {
    use super::*;

    fn flags(t: &[(&str, &str)]) -> u16 {
        let mut t = t.to_vec();
        t.push(("name", "R"));
        let (_, f) = one_road(&t);
        edge(f.routing(), "R").flags
    }

    /// A motorway, its ramp, and a trunk signed as an expressway.
    /// All are limited access; the ramp is also a link.
    #[test]
    fn limited_access_and_ramps() {
        assert_eq!(flags(&[("highway", "motorway")]) & (EDGE_LIMITED_ACCESS | EDGE_LINK), EDGE_LIMITED_ACCESS);
        assert_eq!(flags(&[("highway", "motorway_link")]) & (EDGE_LIMITED_ACCESS | EDGE_LINK), EDGE_LIMITED_ACCESS | EDGE_LINK);
        assert_ne!(flags(&[("highway", "trunk"), ("expressway", "yes")]) & EDGE_LIMITED_ACCESS, 0);
        assert_eq!(flags(&[("highway", "trunk")]) & EDGE_LIMITED_ACCESS, 0);
    }

    /// A roundabout, a toll road, a bridge and a tunnel.
    /// Each carries its flag and no other of these.
    #[test]
    fn structure_and_toll_flags() {
        let all = EDGE_ROUNDABOUT | EDGE_TOLL | EDGE_BRIDGE | EDGE_TUNNEL;
        assert_eq!(flags(&[("highway", "primary"), ("junction", "roundabout")]) & all, EDGE_ROUNDABOUT);
        assert_eq!(flags(&[("highway", "primary"), ("toll", "yes")]) & all, EDGE_TOLL);
        assert_eq!(flags(&[("highway", "primary"), ("bridge", "yes")]) & all, EDGE_BRIDGE);
        assert_eq!(flags(&[("highway", "primary"), ("tunnel", "yes")]) & all, EDGE_TUNNEL);
        assert_eq!(flags(&[("highway", "primary"), ("bridge", "no")]) & all, 0);
    }

    /// Private roads, residents only, and local traffic only.
    /// Private and residents' roads are private; destination is its own.
    #[test]
    fn access_flags() {
        assert_ne!(flags(&[("highway", "residential"), ("access", "private")]) & EDGE_PRIVATE, 0);
        assert_ne!(flags(&[("highway", "residential"), ("motor_vehicle", "residents")]) & EDGE_PRIVATE, 0);
        let d = flags(&[("highway", "residential"), ("access", "destination")]);
        assert_eq!(d & (EDGE_DESTINATION | EDGE_PRIVATE), EDGE_DESTINATION);
        // The most specific tag wins.
        assert_eq!(flags(&[("highway", "residential"), ("access", "no"), ("motorcar", "yes")]) & (EDGE_PRIVATE | EDGE_DESTINATION), 0);
    }

    /// A toll booth on a road, and a car ferry with a crossing time.
    /// The road becomes a toll road; the ferry is driven at the speed its
    /// crossing time gives.
    #[test]
    fn toll_booths_and_ferries() {
        let mut m = Map::grid(100.0, "a--b--c");
        m.way("abc", &[("highway", "primary"), ("name", "R")]);
        m.tag('b', &[("barrier", "toll_booth")]);
        let f = Fixture::build(&m);
        assert_ne!(edge(f.routing(), "R").flags & EDGE_TOLL, 0);

        let mut m = Map::grid(1000.0, "a--b--c");
        m.way("ab", &[("highway", "primary")]);
        m.way("bc", &[("route", "ferry"), ("motor_vehicle", "yes"), ("duration", "0:30"), ("name", "Lake Ferry")]);
        let f = Fixture::build(&m);
        let e = edge(f.routing(), "Lake Ferry");
        assert_eq!(e.class, CLASS_FERRY);
        // 3 km in half an hour.
        assert_eq!(e.speed, [6, 6]);
    }
}

mod signals_and_stops {
    use super::*;

    /// Two signals along a road between junctions.
    /// The edge counts both, each way.
    #[test]
    fn signals_counted_both_ways() {
        let mut m = Map::grid(100.0, "a--b--c--d");
        m.way("abcd", &[("highway", "primary"), ("name", "R")]);
        m.tag('b', &[("highway", "traffic_signals")]);
        m.tag('c', &[("highway", "traffic_signals")]);
        let f = Fixture::build(&m);
        assert_eq!(edge(f.routing(), "R").signals, [2, 2]);
    }

    /// A signal facing one way along a road.
    /// Only that way counts it.
    #[test]
    fn directional_signal_counted_one_way() {
        let mut m = Map::grid(100.0, "a--b--c");
        m.way("abc", &[("highway", "primary"), ("name", "R")]);
        m.tag('b', &[("highway", "traffic_signals"), ("traffic_signals:direction", "backward")]);
        let f = Fixture::build(&m);
        let e = edge(f.routing(), "R");
        // Edges may be stored either way round.
        let fwd = f.routing().vertices[e.from as usize].coord == m.e7('a');
        assert_eq!(e.signals, if fwd { [0, 1] } else { [1, 0] });
    }

    /// A stop sign and a give-way sign along a road.
    /// Both count as stops, not signals.
    #[test]
    fn signs_counted_as_stops() {
        let mut m = Map::grid(100.0, "a--b--c--d");
        m.way("abcd", &[("highway", "residential"), ("name", "R")]);
        m.tag('b', &[("highway", "stop")]);
        m.tag('c', &[("highway", "give_way")]);
        let f = Fixture::build(&m);
        let e = edge(f.routing(), "R");
        assert_eq!((e.signals, e.stops), ([0, 0], [2, 2]));
    }
}

mod way_info {
    use super::*;
    use annaiki_format::signs::{SHIELD_INTERSTATE, SHIELD_STATE, SHIELD_US, decode_routes};

    fn info<'a>(g: &'a Routing, name: &str) -> &'a WayInfo {
        &g.ways[edges(g, name)[0].way as usize]
    }

    /// Roads with routes from a relation and from their own refs.
    /// Each carries its routes, the relation's kind as its network says.
    #[test]
    fn routes_from_relations_and_refs() {
        let mut m = Map::grid(100.0, "a--b\nc--d\ne--f");
        let us = m.way("ab", &[("highway", "primary"), ("name", "Clinton Avenue")]);
        m.relation(&[(Kind::Way, us, "")], &[("type", "route"), ("route", "road"), ("network", "US:US"), ("ref", "127")]);
        m.way("cd", &[("highway", "motorway"), ("name", "Freeway"), ("ref", "I 96")]);
        m.way("ef", &[("highway", "secondary"), ("name", "State Road"), ("ref", "M 21")]);
        let f = Fixture::build(&m);
        let g = f.routing();
        let routes = |n: &str| decode_routes(g.str(info(g, n).routes)).into_iter().map(|r| (r.kind, r.number)).collect::<Vec<_>>();
        assert_eq!(routes("Clinton Avenue"), [(SHIELD_US, "127".to_owned())]);
        assert_eq!(routes("Freeway"), [(SHIELD_INTERSTATE, "96".to_owned())]);
        assert_eq!(routes("State Road"), [(SHIELD_STATE, "21".to_owned())]);
    }

    /// A ramp signed for destinations.
    /// Its way info says where it goes and which routes, as signed.
    #[test]
    fn destinations_as_signed() {
        let mut m = Map::grid(100.0, "a--b");
        m.way("ab", &[("highway", "motorway_link"), ("name", "Ramp"), ("destination", "Lansing;Grand Rapids"), ("destination:ref", "I 96")]);
        let f = Fixture::build(&m);
        let g = f.routing();
        let i = info(g, "Ramp");
        assert_eq!(g.str(i.destination[0]), "Lansing;Grand Rapids");
        assert_eq!(g.str(i.destination_ref[0]), "I 96");
        assert_eq!(g.str(i.destination[1]), "");
    }

    /// Turn lanes and lane counts, each way on a two-way road and plainly
    /// on a one-way one.
    /// Each direction keeps its own; a one-way road's plain tags are for
    /// the way it goes.
    #[test]
    fn lanes_each_way() {
        let mut m = Map::grid(100.0, "a--b\nc--d");
        m.way("ab", &[("highway", "primary"), ("name", "Two Way"), ("turn:lanes:forward", "left|through"), ("turn:lanes:backward", "through|right"), ("lanes:forward", "2"), ("lanes:backward", "2")]);
        m.way("cd", &[("highway", "primary"), ("name", "One Way"), ("oneway", "yes"), ("turn:lanes", "left|left|through"), ("lanes", "3")]);
        let f = Fixture::build(&m);
        let g = f.routing();
        let two = info(g, "Two Way");
        assert_eq!([g.str(two.turn_lanes[0]), g.str(two.turn_lanes[1])], ["left|through", "through|right"]);
        assert_eq!(two.lanes, [2, 2]);
        let one = info(g, "One Way");
        assert_eq!([g.str(one.turn_lanes[0]), g.str(one.turn_lanes[1])], ["left|left|through", ""]);
        assert_eq!(one.lanes[0], 3);
    }
}

mod search_contents {
    use super::*;

    fn town() -> (Map, Fixture) {
        let mut m = Map::grid(100.0, "a----b----c\n     |\n     d");
        m.way("abc", &[("highway", "primary"), ("name", "Main Street")]);
        m.way("bd", &[("highway", "residential"), ("name", "Oak Street")]);
        m.point_near('a', 0.0, 20.0, &[("place", "town"), ("name", "Testville"), ("population", "5000")]);
        m.point_near('b', 15.0, 15.0, &[("amenity", "cafe"), ("name", "Bean There"), ("addr:housenumber", "12"), ("addr:street", "Main Street"), ("addr:postcode", "48879")]);
        m.point_near('c', 10.0, 15.0, &[("amenity", "fuel"), ("name", "Speedy Gas"), ("brand", "Speedway")]);
        m.point_near('d', 15.0, 0.0, &[("addr:housenumber", "300"), ("addr:street", "Oak Street"), ("addr:city", "Testville"), ("addr:postcode", "48879")]);
        let f = Fixture::build(&m);
        (m, f)
    }

    /// A search file built against its routing file.
    /// It says it matches that file, and a file for another map doesn't.
    #[test]
    fn built_against_its_routing_file() {
        let (_, f) = town();
        let s = f.search();
        assert!(s.matches(f.routing()));
        assert!(!s.shards.is_empty());
        let (_, other) = one_road(&[("highway", "primary")]);
        assert!(!s.matches(other.routing()));
    }

    /// Street names, place names and brands.
    /// Each word is in the dictionary in its folded, abbreviated form, and
    /// a word the map hasn't isn't.
    #[test]
    fn words_indexed() {
        let (_, f) = town();
        let s = f.search();
        for w in ["main", "st", "oak", "bean", "there", "speedy", "speedway"] {
            assert!(s.term(w).is_some(), "{w} missing");
        }
        assert!(s.term("street").is_none(), "street types are kept abbreviated");
        assert!(s.term("pizza").is_none());
    }

    /// Named places, streets and addresses in the shards.
    /// Places go in with road access and their brand; each street has
    /// its addresses' numbers.
    #[test]
    fn shards_hold_places_streets_and_addresses() {
        let (_, f) = town();
        let s = f.search();
        let mut pois = Vec::new();
        let mut streets = Vec::new();
        for i in 0..s.shards.len() as u32 {
            pois.extend(s.pois(i).iter().cloned());
            streets.extend(s.streets(i).iter().cloned());
        }
        let names: Vec<&str> = pois.iter().map(|p| p.name.as_str()).collect();
        assert!(names.contains(&"Bean There") && names.contains(&"Speedy Gas"), "{names:?}");
        assert!(pois.iter().all(|p| p.access.is_some()));
        let gas = pois.iter().find(|p| p.name == "Speedy Gas").unwrap();
        assert_eq!(gas.brand, "Speedway");
        let oak = streets.iter().find(|st| st.name == "Oak Street").expect("Oak Street");
        assert_eq!((oak.low, oak.high), (300, 300));
        assert!(streets.iter().any(|st| st.name == "Main Street"));
    }

    /// A town node and the postcode its addresses give.
    /// Both are in the file and find their shards.
    #[test]
    fn localities_and_postcodes() {
        let (_, f) = town();
        let s = f.search();
        let names: Vec<&str> = (0..s.localities.len() as u32).map(|i| s.locality_name(i)).collect();
        assert!(names.contains(&"Testville"), "{names:?}");
        let (_, shards) = s.postcode("48879").expect("postcode");
        assert!(!shards.is_empty());
        assert!(s.postcode("90210").is_none());
    }
}

mod reproducible {
    use super::*;

    fn town() -> Map {
        let mut m = Map::grid(100.0, "a----b----c\n|    |\nd----e");
        m.way("abc", &[("highway", "primary"), ("name", "Main Street"), ("ref", "M 21")]);
        m.way("be", &[("highway", "residential"), ("name", "Oak Street")]);
        m.way("ade", &[("highway", "residential"), ("name", "Elm Street"), ("oneway", "yes")]);
        m.tag('b', &[("highway", "traffic_signals")]);
        m.point_near('c', 10.0, 10.0, &[("amenity", "cafe"), ("name", "Bean There")]);
        m.area(m.ll('d'), 60.0, 60.0, &[("building", "yes"), ("addr:housenumber", "5"), ("addr:street", "Elm Street")]);
        m
    }

    fn bytes(p: &Path) -> Vec<u8> {
        std::fs::read(p).unwrap()
    }

    /// The same map ingested twice.
    /// The resolved OSM files are byte for byte the same.
    #[test]
    fn ingest_is_deterministic() {
        let (a, b) = (Fixture::build(&town()), Fixture::build(&town()));
        assert!(bytes(&a.rosm) == bytes(&b.rosm));
    }

    /// The same map's routing file built twice.
    /// Byte for byte the same, precomputed weights and all.
    #[test]
    fn routing_file_is_deterministic() {
        let (a, b) = (Fixture::build(&town()), Fixture::build(&town()));
        assert!(bytes(&a.akr) == bytes(&b.akr));
    }

    /// The same map's search file built twice.
    /// Byte for byte the same.
    #[test]
    fn search_file_is_deterministic() {
        let (a, b) = (Fixture::build(&town()), Fixture::build(&town()));
        assert!(bytes(&a.aks) == bytes(&b.aks));
    }
}
