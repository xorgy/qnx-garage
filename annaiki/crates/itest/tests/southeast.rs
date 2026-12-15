//! The Southeast's and Puerto Rico's own markers: each state's routes on
//! its marker, each of a state's systems on that system's, and none of
//! them anywhere else.

use std::sync::LazyLock;

use annaiki::signs::Signs;
use annaiki_format::signs::*;
use annaiki_itest::pbf::Kind as Member;
use annaiki_itest::*;

/// San Juan.
const SAN_JUAN: [f64; 2] = [-66.07, 18.41];
/// Winnipeg.
const WINNIPEG: [f64; 2] = [-97.14, 49.90];

/// Roads a–b in a relation of `network`, c–d with `ref` only, within the
/// outline of `place` (ISO 3166-2).
fn roads(at: [f64; 2], place: &str, network: &str, related: &str, bare: &str) -> Map {
    let mut m = Map::grid_at(
        at,
        300.0,
        "
        a b
        c d
        ",
    );
    let w = m.way("ab", &[("highway", "primary"), ("ref", related)]);
    m.relation(&[(Member::Way, w, "")], &[("type", "route"), ("route", "road"), ("network", network), ("ref", related.rsplit(['-', ' ']).next().unwrap())]);
    m.way("cd", &[("highway", "primary"), ("ref", bare)]);
    let ring = m.area(m.offset(m.origin, 150.0, -150.0), 3000.0, 3000.0, &[]);
    m.relation(&[(Member::Way, ring, "outer")], &[("type", "boundary"), ("boundary", "administrative"), ("admin_level", "4"), ("ISO3166-2", place)]);
    m
}

/// Each route the routing file gives a way: kind, number and region.
fn routes(m: &Map) -> Vec<(u8, String, String)> {
    let f = Fixture::build(m);
    let g = f.routing();
    let mut v: Vec<_> = g.ways.iter().flat_map(|w| decode_routes(g.str(w.routes))).map(|r| (r.kind, r.number, r.county)).collect();
    v.sort();
    v.dedup();
    v
}

fn r(kind: u8, number: &str, region: &str) -> (u8, String, String) {
    (kind, number.to_owned(), region.to_owned())
}

/// Puerto Rico's networks by their class, its bare refs as its own ("PR-3"),
/// and Manitoba's "PR" its provincial road still.
#[test]
fn puerto_ricos_networks() {
    assert_eq!(routes(&roads(SAN_JUAN, "US-PR", "US:PR:primary", "PR-52", "PR-3")), [r(SHIELD_STATE, "3", "PR"), r(SHIELD_STATE, "52", "PR:primary")]);
    assert_eq!(routes(&roads(SAN_JUAN, "US-PR", "US:PR:primary_urban", "PR-177", "PR-182")), [r(SHIELD_STATE, "177", "PR:primary_urban"), r(SHIELD_STATE, "182", "PR")]);
    assert_eq!(routes(&roads(WINNIPEG, "CA-MB", "CA:MB:PR", "PR 220", "PR 207")), [r(SHIELD_MB_PR, "207", ""), r(SHIELD_MB_PR, "220", "")]);
}

/// Tennessee's secondary routes, their banner variants too.
#[test]
fn tennessees_systems() {
    let nashville = [-86.78, 36.16];
    assert_eq!(routes(&roads(nashville, "US-TN", "US:TN:secondary:Connector", "SR 45", "SR 155")), [r(SHIELD_STATE, "155", "TN"), r(SHIELD_STATE, "45", "TN:secondary")]);
}

static SIGNS: LazyLock<Option<Signs>> = LazyLock::new(|| {
    let f = Fixture::build_with_tiles(&roads(SAN_JUAN, "US-PR", "US:PR", "PR-1", "PR-2"))?;
    Some(Signs::load(&f.archive()?))
});

/// What sets a template apart: its width and its number's size.
fn drawn(signs: &Signs, number: &str, region: &str) -> (u32, u32) {
    let route = Route { kind: SHIELD_STATE, number: number.to_owned(), county: region.to_owned(), direction: 0 };
    ((signs.shield_width(&route, 100.0) * 10.0) as u32, (signs.number_cap(&route).unwrap_or(0.0) * 1000.0) as u32)
}

/// Each state's routes on its own marker, a system's on the state's where
/// it has none of its own; a state without one, and a system named the
/// same elsewhere, on the generic one.
#[test]
fn states_pick_their_markers() {
    let Some(signs) = SIGNS.as_ref() else { return };
    let generic = |n: &str| drawn(signs, n, "");
    // Alabama's 3-digit one is the generic's size, its numerals too.
    for (st, n) in [("TN", "21"), ("TN", "218"), ("AL", "21"), ("FL", "21"), ("FL", "218"), ("NC", "21"), ("NC", "218"), ("SC", "21"), ("SC", "218")] {
        assert_ne!(drawn(signs, n, st), generic(n), "{st} {n}");
    }
    assert_ne!(drawn(signs, "44", "TN:secondary"), drawn(signs, "44", "TN"));
    assert_eq!(drawn(signs, "44", "TN:primary"), drawn(signs, "44", "TN"));
    for st in ["GA", "KY", "MS", "LA", "AR"] {
        assert_eq!(drawn(signs, "28", st), generic("28"), "{st}");
    }
    assert_eq!(drawn(signs, "44", "GA:secondary"), generic("44"));
}

/// Puerto Rico's classes each on their marker; a route of no known class,
/// and the tertiary's, on the generic M1-5 that M1-6D is.
#[test]
fn puerto_ricos_markers() {
    let Some(signs) = SIGNS.as_ref() else { return };
    let pr = |n: &str, class: &str| drawn(signs, n, class);
    let classes = [pr("22", "PR:primary"), pr("22", "PR:primary_urban"), pr("22", "PR:secondary"), pr("22", "")];
    for (i, a) in classes.iter().enumerate() {
        for b in &classes[i + 1..] {
            assert_ne!(a, b);
        }
    }
    assert_eq!(pr("182", "PR:tertiary"), pr("182", ""));
    assert_eq!(pr("182", "PR"), pr("182", ""));
}
