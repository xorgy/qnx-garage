//! Japan: its conventions taken from the place a thing is in, its routes
//! and their shields, its signs' look, its road names set upright, and
//! searching it in Japanese, in kana and in romaji.

use annaiki::headless::{self, Headless};
use annaiki::panel::japan::{BLUE, GREEN};
use annaiki_format::conventions::{Distances, SignSystem};
use annaiki_format::signs::*;
use annaiki_itest::pbf::Kind as Member;
use annaiki_itest::*;
use annaiki_search::query::{Around, Request, Searcher, What};
use std::sync::LazyLock;

/// Shinjuku, Tokyo.
const TOKYO: [f64; 2] = [139.69, 35.70];

/// Tokyo's boundary (JP-13) about the whole map.
fn in_tokyo(m: &mut Map) {
    let ring = m.area(m.offset(m.origin, 1500.0, -1500.0), 6000.0, 6000.0, &[]);
    m.relation(&[(Member::Way, ring, "outer")], &[("type", "boundary"), ("boundary", "administrative"), ("admin_level", "4"), ("ISO3166-2", "JP-13"), ("name", "東京都")]);
}

/// Streets in Tokyo: 青梅街道 east–west a–c, a trunk known by its bare
/// ref; 明治通り north–south b–d; and 職安通り east–west e–f across it.
fn streets(boundary: bool) -> Map {
    let mut m = Map::grid_at(
        TOKYO,
        60.0,
        "
        a----------b----------c
                   |
                   |
                   |
        e----------g----------f
                   |
                   |
                   |
                   d
        ",
    );
    m.way("abc", &[("highway", "trunk"), ("name", "青梅街道"), ("name:en", "Ome Kaido"), ("ref", "20")]);
    m.way("bgd", &[("highway", "primary"), ("name", "明治通り"), ("name:en", "Meiji-dori Avenue")]);
    m.way("egf", &[("highway", "primary"), ("name", "職安通り"), ("name:en", "Shokuan-dori")]);
    if boundary {
        in_tokyo(&mut m);
    }
    m
}

static STREETS: LazyLock<Fixture> = LazyLock::new(|| Fixture::build(&streets(true)));
static TILED: LazyLock<Option<Fixture>> = LazyLock::new(|| Fixture::build_with_tiles(&streets(true)));

fn plan(f: &Fixture) -> annaiki::nav::Nav {
    let m = &f.map;
    let mut n = f.nav();
    assert!(n.plan(m.ll('a'), Some(90.0), m.ll('d')), "no route");
    n
}

mod conventions {
    use super::*;

    /// A turn inside Tokyo's boundary.
    /// Japan's conventions: kept left, whole kilometres, Japan's signs.
    #[test]
    fn from_the_boundary_about() {
        let n = plan(&STREETS);
        let step = &n.route.as_ref().unwrap().steps[1];
        let c = n.conventions(step.vertex);
        assert_eq!(n.g.region(step.vertex), "JP-13");
        assert_eq!((c.distances, c.signs, c.drives_left, c.twelve_hour), (Distances::MetricWhole, SignSystem::Japan, true, false));
    }

    /// The same streets with no boundary mapped.
    /// Japan's all the same, by the routes its roads carry.
    #[test]
    fn from_its_routes_without_one() {
        let f = Fixture::build(&streets(false));
        let n = plan(&f);
        let step = &n.route.as_ref().unwrap().steps[1];
        assert_eq!(n.g.region(step.vertex), "");
        assert_eq!(n.conventions(step.vertex).signs, SignSystem::Japan);
    }

    /// The same streets in Michigan, nothing to say whose they are.
    /// The US's.
    #[test]
    fn otherwise_the_us() {
        let mut m = Map::grid_at(Map::ORIGIN, 60.0, "a----------b----------c\n           |\n           d");
        m.way("abc", &[("highway", "primary"), ("name", "Main Street")]);
        m.way("bd", &[("highway", "residential"), ("name", "Oak Street")]);
        let n = plan(&Fixture::build(&m));
        let c = n.conventions(n.route.as_ref().unwrap().steps[1].vertex);
        assert_eq!((c.distances, c.signs), (Distances::Imperial, SignSystem::Mutcd));
    }
}

mod routes {
    use super::*;

    /// A trunk with a bare ref in Japan, a motorway with an expressway
    /// number and a national route relation besides.
    /// The trunk a national route; the motorway both its numbers, the
    /// expressway's first.
    #[test]
    fn shields() {
        let mut m = Map::grid_at(TOKYO, 300.0, "a---b---c---d");
        m.way("ab", &[("highway", "trunk"), ("ref", "20"), ("name", "甲州街道")]);
        let e = m.way("bcd", &[("highway", "motorway"), ("ref", "E83"), ("name", "第三京浜道路"), ("oneway", "yes")]);
        m.relation(&[(Member::Way, e, "")], &[("type", "route"), ("route", "road"), ("network", "JP:national"), ("ref", "466")]);
        let f = Fixture::build(&m);
        let mut n = f.nav();
        assert!(n.plan(m.ll('a'), Some(90.0), m.ll('d')));
        let g = f.routing();
        let routes = |way: &str| {
            let w = g.ways.iter().find(|w| g.str(w.name) == way).expect("way");
            decode_routes(g.str(w.routes)).into_iter().map(|r| (r.kind, r.number)).collect::<Vec<_>>()
        };
        assert_eq!(routes("甲州街道"), [(SHIELD_JP_NATIONAL, "20".to_owned())]);
        assert_eq!(routes("第三京浜道路"), [(SHIELD_JP_EXPRESSWAY, "E83".to_owned()), (SHIELD_JP_NATIONAL, "466".to_owned())]);
    }

    /// Urban expressways: one by its own bare ref, in a relation with no
    /// network; one by its network's relation, its ref also a prefectural
    /// road's; and another company's motorway with a bare ref.
    /// The first two on the crest, by their own numbers; the third none.
    #[test]
    fn urban_expressways_on_the_crest() {
        let mut m = Map::grid_at(TOKYO, 300.0, "a---b---c---d");
        let h = m.way("ab", &[("highway", "motorway"), ("ref", "13"), ("name", "阪神高速13号東大阪線"), ("oneway", "yes")]);
        m.relation(&[(Member::Way, h, "")], &[("type", "route"), ("route", "road"), ("operator", "阪神高速道路"), ("ref", "13")]);
        let s = m.way("bc", &[("highway", "motorway"), ("name", "名古屋高速6号清須線"), ("oneway", "yes")]);
        m.relation(&[(Member::Way, s, "")], &[("type", "route"), ("route", "road"), ("network", "名古屋高速道路"), ("ref", "6;455")]);
        m.way("cd", &[("highway", "motorway"), ("ref", "7"), ("name", "南阪奈道路"), ("oneway", "yes")]);
        let f = Fixture::build(&m);
        let g = f.routing();
        let routes = |way: &str| {
            let w = g.ways.iter().find(|w| g.str(w.name) == way).expect("way");
            decode_routes(g.str(w.routes)).into_iter().map(|r| (r.kind, r.number)).collect::<Vec<_>>()
        };
        assert_eq!(routes("阪神高速13号東大阪線"), [(SHIELD_JP_CREST, "13".to_owned())]);
        assert_eq!(routes("名古屋高速6号清須線"), [(SHIELD_JP_CREST, "6".to_owned())]);
        assert_eq!(routes("南阪奈道路"), []);
    }

    /// Japan's routes as their signs give them.
    /// Expressway numbers with a letter after them; never a cardinal
    /// direction.
    #[test]
    fn numbers_and_directions() {
        assert_eq!(jp_expressway_number("E1A").as_deref(), Some("E1A"));
        assert_eq!(jp_expressway_number("C2").as_deref(), Some("C2"));
        assert_eq!(jp_expressway_number("E"), None);
        assert_eq!(jp_expressway_number("EX1"), None);
        let r = Route { kind: SHIELD_JP_NATIONAL, number: "16".into(), ..Default::default() };
        assert_eq!(cardinal(&r, 1.0), 0);
    }
}

mod signs {
    use super::*;

    /// Turning from 青梅街道 onto 明治通り, approaching it.
    /// The card is Japan's guide sign for an ordinary road: blue.
    #[test]
    fn an_ordinary_roads_card_is_blue() {
        let Some(f) = TILED.as_ref() else { return };
        let m = &f.map;
        let mut sim = Sim::with(f, Options { at: m.ll('a'), dt: 0.1, ..Default::default() });
        assert!(sim.nav_mut().plan(m.ll('a'), Some(90.0), m.ll('d')));
        sim.fix(m.offset(m.ll('a'), 100.0, 0.0), 90.0);
        sim.run(0.5);
        let (_, rects, _) = sim.app.guidance_panel(sim.signs.as_ref().expect("signs"));
        assert!(rects.iter().any(|r| r.color == BLUE), "{:?}", rects.iter().map(|r| r.color).collect::<Vec<_>>());
        assert!(!rects.iter().any(|r| r.color == GREEN));
    }

    /// The archive letters Japanese for its signs.
    /// Its rounded and square faces have the names' characters; the
    /// condensed one, romaji.
    #[test]
    fn lettering() {
        let Some(f) = TILED.as_ref() else { return };
        let signs = annaiki::signs::Signs::load(&f.archive().unwrap());
        for c in "明治通り".chars() {
            assert!(signs.has(FACE_JP_ROUNDED, c) && signs.has(FACE_JP_GOTHIC, c), "{c}");
        }
        assert!(signs.has(FACE_CONDENSED, 'M') && !signs.has(FACE_CONDENSED, '明'));
    }
}

mod labels {
    use super::*;

    /// 明治通り running north–south across the view, 職安通り east–west.
    /// The one set upright, as Japanese is down a steep road; the other
    /// along its road.
    #[test]
    fn set_upright_down_a_steep_road() {
        let Some(f) = TILED.as_ref() else { return };
        if !headless::available() {
            return;
        }
        let m = &f.map;
        let mut sim = Sim::with(f, Options { at: m.ll('g'), zoom: 17.0, ..Default::default() });
        sim.run(0.2);
        let v = sim.app.camera.viewport;
        let mut h = Headless::new(f.akt.as_ref().unwrap(), [v[0] as u32, v[1] as u32]);
        let shot = h.render(&mut sim.app, None, 0);
        assert!(shot.upright >= 1, "{} upright of {} placed", shot.upright, shot.placed);
        assert!(shot.upright < shot.anchors.len() as u32, "{} upright of {} line labels", shot.upright, shot.anchors.len());
    }
}

mod search {
    use super::*;

    /// 東京タワー (Tokyo Tower, とうきょうたわー in kana), and a hotel called
    /// IT tower TOKYO nearer.
    static PLACES: LazyLock<Fixture> = LazyLock::new(|| {
        let mut m = streets(true);
        m.point(m.offset(m.ll('c'), 30.0, 20.0), &[("tourism", "attraction"), ("name", "東京タワー"), ("name:en", "Tokyo Tower"), ("name:ja-Hira", "とうきょうたわー")]);
        m.point(m.offset(m.ll('a'), 0.0, 20.0), &[("tourism", "hotel"), ("name", "IT tower TOKYO")]);
        m.point(m.offset(m.ll('b'), 20.0, -20.0), &[("amenity", "cafe"), ("name", "スターバックス"), ("brand", "スターバックス")]);
        // A building addressed as Japan addresses them: no street, its
        // district, block and building numbers.
        m.point(
            m.offset(m.ll('g'), 25.0, 15.0),
            &[("building", "yes"), ("addr:province", "東京都"), ("addr:city", "中央区"), ("addr:neighbourhood", "京橋一丁目"), ("addr:block_number", "7"), ("addr:housenumber", "2")],
        );
        Fixture::build(&m)
    });

    fn first(text: &str) -> String {
        let f = &*PLACES;
        let r = Searcher::new(f.search(), f.routing()).search(&Request { text, around: Around::Point { at: e7(f.map.ll('a')), car: None }, limit: 5, prefs: Default::default(), weights: None }).0;
        r.first().map(|h| h.name.clone()).unwrap_or_default()
    }

    /// Asked for in Japanese, in kana, and in English.
    /// Tokyo Tower each time, ahead of the nearer hotel whose name has the
    /// same English words.
    #[test]
    fn by_name_kana_and_romaji() {
        assert_eq!(first("東京タワー"), "東京タワー");
        assert_eq!(first("とうきょうたわー"), "東京タワー");
        assert_eq!(first("Tokyo Tower"), "東京タワー");
    }

    /// A building at 京橋一丁目7番2号, asked for as its address is written:
    /// in full, with its numbers run together, and with kanji numerals.
    /// Found each way, written as Japan writes it.
    #[test]
    fn addresses() {
        for q in ["東京都中央区京橋1-7-2", "京橋1-7-2", "京橋一丁目7番2号", "京橋1丁目7-2"] {
            assert_eq!(first(q), "京橋1丁目7-2", "{q}");
        }
    }

    /// A point by 明治通り, asked for by its 地号, written as it's written
    /// and run together in full-width figures.
    /// The point, on 明治通り, called by its code.
    #[test]
    fn by_its_code() {
        let f = &*PLACES;
        let at = f.map.offset(f.map.ll('g'), 8.0, -90.0);
        let code = chigou::encode(at[1] as f32, at[0] as f32).expect("in Japan");
        let full: String = code.to_string().chars().filter(|c| *c != ' ').map(|c| if c.is_ascii_digit() { char::from_u32(c as u32 - '0' as u32 + 0xFF10).unwrap() } else { c }).collect();
        for q in [code.to_string(), full] {
            let r = Searcher::new(f.search(), f.routing()).search(&Request { text: &q, around: Around::Point { at: e7(f.map.ll('a')), car: None }, limit: 5, prefs: Default::default(), weights: None }).0;
            let h = r.first().unwrap_or_else(|| panic!("nothing for {q}"));
            assert_eq!((h.what, h.name.as_str(), h.detail.as_str()), (What::Code, code.to_string().as_str(), "明治通り"), "{q}");
            assert!(meters(degrees(h.point), at) < 5.0, "{} m off", meters(degrees(h.point), at));
        }
    }

    /// A café named in katakana, asked for in hiragana, and by its first
    /// kana as they're typed.
    /// Found either way.
    #[test]
    fn kana_alike() {
        assert_eq!(first("すたーばっくす"), "スターバックス");
        assert_eq!(first("スタ"), "スターバックス");
    }
}

mod exits {
    use super::*;

    /// The Tomei (E1) both ways in Tokyo, with exit 3 to 東京 (Tokyo) onto
    /// a national route; a route taking it.
    static TOMEI: LazyLock<Option<Fixture>> = LazyLock::new(|| {
        let mut m = Map::grid_at(
            TOKYO,
            300.0,
            "
                        p---x---q
                           /
            a---b-------c-------d
            e---f-------g-------h
            ",
        );
        m.way("abcd", &[("highway", "motorway"), ("oneway", "yes"), ("ref", "E1"), ("name", "東名高速道路"), ("name:en", "Tomei Expressway")]);
        m.way("hgfe", &[("highway", "motorway"), ("oneway", "yes"), ("ref", "E1"), ("name", "東名高速道路"), ("name:en", "Tomei Expressway")]);
        m.tag('b', &[("highway", "motorway_junction"), ("ref", "3"), ("name", "東京"), ("name:en", "Tokyo")]);
        m.way("bx", &[("highway", "motorway_link"), ("oneway", "yes")]);
        m.way("pxq", &[("highway", "trunk"), ("ref", "246"), ("name", "玉川通り")]);
        in_tokyo(&mut m);
        Fixture::build_with_tiles(&m)
    });

    /// Driving the Tomei to exit 3.
    /// Its row is Japan's, its text in romaji too; the list is drawn in
    /// Japan's green, its number boxed in white.
    #[test]
    fn listed_in_japans_way() {
        let Some(f) = TOMEI.as_ref() else { return };
        let m = &f.map;
        let mut sim = Sim::with(f, Options { at: m.ll('a'), dt: 0.1, ..Default::default() });
        assert!(sim.nav_mut().plan(m.ll('a'), Some(90.0), m.ll('q')));
        sim.fix(m.offset(m.ll('a'), 100.0, 0.0), 90.0);
        sim.run(0.5);
        let rows = sim.nav().exits_ahead(8);
        let row = rows.iter().find(|r| r.number == "3").expect("exit 3");
        assert_eq!((row.text.as_str(), row.text_latin.as_str()), ("東京", "Tokyo"));
        assert_eq!(row.conventions.signs, SignSystem::Japan);
        let (_, rects) = sim.app.exit_panel(sim.signs.as_ref().unwrap());
        assert!(rects.iter().any(|r| r.color == GREEN), "the list in Japan's green");
        assert!(rects.iter().any(|r| r.color == 0xFFFF_FFFF), "its number boxed in white");
    }
}
