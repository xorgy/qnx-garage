//! The guidance card and the exit list in each country's own sign idiom:
//! a freeway's exit, signed for a road numbered as the country numbers
//! them, in each market's jurisdiction. Each takes the country's
//! conventions and its markers, and the card the colours of the
//! country's freeway signs. With ANNAIKI_SHOTS set to a directory, each
//! approach is rendered there (as PPM) for review.

use annaiki::panel::style::style;
use annaiki_format::conventions::{self, SignSystem};
use annaiki_format::signs::*;
use annaiki_itest::pbf::Kind as Member;
use annaiki_itest::*;

/// A market: where, its jurisdiction's code, the freeway's ref (and a
/// network its relation gives it, where its refs are bare), the exit's
/// number, the ramp's destination and its ref, and the class the freeway's
/// route takes.
#[derive(Clone, Copy)]
struct Market {
    at: [f64; 2],
    place: &'static str,
    freeway: &'static str,
    network: &'static str,
    exit: &'static str,
    to: &'static str,
    to_ref: &'static str,
    class: &'static str,
    signs: SignSystem,
}

const MARKETS: &[Market] = &[
    Market { at: [-0.45, 51.55], place: "GB-ENG", freeway: "M25", network: "", exit: "16", to: "Uxbridge", to_ref: "A40", class: "GB:M", signs: SignSystem::Britain },
    Market { at: [2.40, 48.70], place: "FR-IDF", freeway: "A 6", network: "", exit: "6", to: "Évry", to_ref: "N 104", class: "FR:A", signs: SignSystem::France },
    Market { at: [8.60, 50.20], place: "DE-HE", freeway: "A 5", network: "", exit: "19", to: "Frankfurt-Nord", to_ref: "B 3", class: "DE:A", signs: SignSystem::Germany },
    Market { at: [9.20, 45.40], place: "IT-25", freeway: "A1", network: "", exit: "", to: "Milano", to_ref: "SS9", class: "IT:A", signs: SignSystem::Italy },
    Market { at: [-3.85, 40.48], place: "ES-MD", freeway: "A-6", network: "", exit: "18", to: "Las Rozas", to_ref: "M-505", class: "ES:blue", signs: SignSystem::Spain },
    Market { at: [4.85, 52.35], place: "NL-NH", freeway: "A10", network: "", exit: "S106", to: "Centrum", to_ref: "S106", class: "NL:A", signs: SignSystem::Netherlands },
    Market { at: [4.40, 50.80], place: "BE-VBR", freeway: "R0", network: "", exit: "20", to: "Zaventem", to_ref: "N21", class: "BE:R", signs: SignSystem::Belgium },
    Market { at: [20.90, 52.15], place: "PL-14", freeway: "A2", network: "", exit: "", to: "Warszawa", to_ref: "7", class: "PL:A", signs: SignSystem::Poland },
    Market { at: [14.55, 50.00], place: "CZ-10", freeway: "D1", network: "", exit: "6", to: "Průhonice", to_ref: "3", class: "CZ:D", signs: SignSystem::Czechia },
    Market { at: [32.80, 39.90], place: "TR-06", freeway: "O-4", network: "", exit: "", to: "Ankara", to_ref: "D-200", class: "TR:O", signs: SignSystem::Turkey },
    Market { at: [118.90, 32.00], place: "CN-JS", freeway: "G2", network: "", exit: "212", to: "南京", to_ref: "G312", class: "CN:G", signs: SignSystem::China },
    Market { at: [114.18, 22.33], place: "CN-HK", freeway: "1", network: "HK", exit: "3", to: "Kowloon", to_ref: "", class: "HK:R", signs: SignSystem::HongKong },
    Market { at: [121.50, 25.00], place: "TW-NWT", freeway: "1", network: "TW:freeway", exit: "40", to: "台北", to_ref: "", class: "TW:F", signs: SignSystem::Taiwan },
    Market { at: [127.05, 37.45], place: "KR-11", freeway: "1", network: "KR:expressway", exit: "5", to: "서울", to_ref: "", class: "KR:E", signs: SignSystem::Korea },
    Market { at: [151.00, -33.80], place: "AU-NSW", freeway: "M4", network: "", exit: "", to: "Parramatta", to_ref: "A28", class: "AU:M", signs: SignSystem::Australia },
    Market { at: [174.75, -36.90], place: "NZ-AUK", freeway: "SH 1", network: "", exit: "429", to: "Newmarket", to_ref: "SH 16", class: "NZ:SH", signs: SignSystem::NewZealand },
    Market { at: [28.10, -26.10], place: "ZA-GP", freeway: "N1", network: "", exit: "112", to: "Midrand", to_ref: "R101", class: "ZA:N", signs: SignSystem::SouthAfrica },
    Market { at: [101.60, 3.10], place: "MY-10", freeway: "E1", network: "", exit: "112", to: "Shah Alam", to_ref: "2", class: "MY:E", signs: SignSystem::Malaysia },
    Market { at: [121.05, 14.50], place: "PH-00", freeway: "E2", network: "", exit: "12", to: "Makati", to_ref: "1", class: "PH:E", signs: SignSystem::Philippines },
    Market { at: [106.85, -6.25], place: "ID-JK", freeway: "", network: "", exit: "8", to: "Cawang", to_ref: "", class: "", signs: SignSystem::Indonesia },
    Market { at: [73.10, 18.90], place: "IN-MH", freeway: "NE-4", network: "", exit: "4", to: "Pune", to_ref: "NH48", class: "IN:NE", signs: SignSystem::India },
    Market { at: [73.00, 33.60], place: "PK-IS", freeway: "M-2", network: "", exit: "22", to: "Lahore", to_ref: "N-5", class: "PK:M", signs: SignSystem::Pakistan },
    Market { at: [100.70, 13.75], place: "TH-10", freeway: "7", network: "TH:motorway", exit: "", to: "Bangkok", to_ref: "3", class: "TH:M", signs: SignSystem::Thailand },
    Market { at: [105.85, 20.95], place: "VN-HN", freeway: "CT.01", network: "", exit: "", to: "Hà Nội", to_ref: "QL.1A", class: "VN:CT", signs: SignSystem::Vietnam },
    Market { at: [-46.55, -23.45], place: "BR-SP", freeway: "BR-116", network: "", exit: "230", to: "Guarulhos", to_ref: "SP-070", class: "BR:F", signs: SignSystem::Brazil },
    Market { at: [-58.60, -34.50], place: "AR-B", freeway: "RN9", network: "", exit: "", to: "Rosario", to_ref: "RP 8", class: "AR:RN", signs: SignSystem::Argentina },
    Market { at: [46.60, 24.75], place: "SA-01", freeway: "40", network: "", exit: "12", to: "Riyadh", to_ref: "505", class: "SA:1", signs: SignSystem::Saudi },
    Market { at: [55.30, 25.15], place: "AE-DU", freeway: "E11", network: "", exit: "32", to: "Abu Dhabi", to_ref: "E311", class: "AE:E", signs: SignSystem::Emirates },
    Market { at: [37.40, 55.60], place: "RU-MOS", freeway: "М-11", network: "", exit: "", to: "Москва", to_ref: "А-108", class: "RU:G", signs: SignSystem::Russia },
    Market { at: [27.40, 53.85], place: "BY-MI", freeway: "М1", network: "", exit: "", to: "Мінск", to_ref: "Р23", class: "BY:M", signs: SignSystem::Belarus },
    Market { at: [30.35, 50.40], place: "UA-32", freeway: "М-06", network: "", exit: "", to: "Київ", to_ref: "Р-04", class: "UA:M", signs: SignSystem::Ukraine },
    Market { at: [28.85, 47.00], place: "MD-CU", freeway: "M2", network: "", exit: "", to: "Chișinău", to_ref: "R1", class: "MD:M", signs: SignSystem::Moldova },
    Market { at: [71.40, 51.10], place: "KZ-AKM", freeway: "KАZ04", network: "", exit: "", to: "Астана", to_ref: "KZ05-09", class: "KZ:G", signs: SignSystem::Kazakhstan },
    Market { at: [44.80, 41.70], place: "GE-TB", freeway: "ს 1", network: "", exit: "", to: "თბილისი", to_ref: "შ 32", class: "GE:SG", signs: SignSystem::Georgia },
    Market { at: [49.85, 40.40], place: "AZ-BA", freeway: "M2", network: "", exit: "", to: "Bakı", to_ref: "R 28", class: "AZ:M", signs: SignSystem::Azerbaijan },
    Market { at: [106.90, 47.90], place: "MN-1", freeway: "A0501", network: "", exit: "", to: "Улаанбаатар", to_ref: "A14", class: "MN:T", signs: SignSystem::Mongolia },
    Market { at: [125.75, 39.00], place: "KP-01", freeway: "", network: "", exit: "", to: "평양", to_ref: "", class: "", signs: SignSystem::NorthKorea },
    Market { at: [10.80, 59.90], place: "NO-03", freeway: "E 6", network: "", exit: "25", to: "Oslo", to_ref: "4", class: "NO:E", signs: SignSystem::Norway },
    Market { at: [24.90, 60.25], place: "FI-18", freeway: "E 18", network: "", exit: "27", to: "Helsinki", to_ref: "101", class: "FI:E", signs: SignSystem::Finland },
    Market { at: [24.70, 59.40], place: "EE-37", freeway: "1", network: "", exit: "", to: "Tallinn", to_ref: "11", class: "EE:P", signs: SignSystem::Estonia },
    Market { at: [24.10, 56.90], place: "LV-RIX", freeway: "A7", network: "", exit: "19", to: "Ķekava", to_ref: "P89", class: "LV:A", signs: SignSystem::Latvia },
    Market { at: [25.20, 54.70], place: "LT-VL", freeway: "A1", network: "", exit: "", to: "Vilnius", to_ref: "103", class: "LT:A", signs: SignSystem::Lithuania },
    Market { at: [17.20, 48.15], place: "SK-BL", freeway: "D1", network: "", exit: "27", to: "Senec", to_ref: "61", class: "SK:D", signs: SignSystem::Slovakia },
    Market { at: [19.00, 47.45], place: "HU-BU", freeway: "M1", network: "", exit: "16", to: "Budapest", to_ref: "1", class: "HU:M", signs: SignSystem::Hungary },
    Market { at: [26.00, 44.45], place: "RO-B", freeway: "A1", network: "", exit: "", to: "București", to_ref: "DN7", class: "RO:A", signs: SignSystem::Romania },
];

/// A freeway a–f with the exit at c, its ramp down to a road x–y signed
/// for the market's destination; within the market's jurisdiction.
fn interchange(m: &Market) -> Option<Fixture> {
    let mut map = Map::grid_at(
        m.at,
        500.0,
        "
        a b c d e f
               x   y
        ",
    );
    let mut freeway = vec![("highway", "motorway"), ("oneway", "yes"), ("lanes", "3")];
    if !m.freeway.is_empty() {
        freeway.push(("ref", m.freeway));
    }
    let w = map.way("abcdef", &freeway);
    if !m.network.is_empty() {
        map.relation(&[(Member::Way, w, "")], &[("type", "route"), ("route", "road"), ("network", m.network), ("ref", m.freeway)]);
    }
    let mut junction = vec![("highway", "motorway_junction"), ("name", m.to)];
    if !m.exit.is_empty() {
        junction.push(("ref", m.exit));
    }
    map.tag('c', &junction);
    let mut ramp = vec![("highway", "motorway_link"), ("oneway", "yes"), ("destination", m.to)];
    if !m.to_ref.is_empty() {
        ramp.push(("destination:ref", m.to_ref));
    }
    map.way("cx", &ramp);
    let mut road = vec![("highway", "trunk"), ("name", m.to)];
    if !m.to_ref.is_empty() {
        road.push(("ref", m.to_ref));
    }
    map.way("xy", &road);
    let ring = map.area(map.offset(map.origin, 1200.0, -300.0), 9000.0, 4000.0, &[]);
    map.relation(&[(Member::Way, ring, "outer")], &[("type", "boundary"), ("boundary", "administrative"), ("admin_level", "4"), ("ISO3166-2", m.place)]);
    Fixture::build_with_tiles(&map)
}

/// Each market's freeway, approaching its exit.
/// Its route is on the country's own marker, the place has its
/// conventions, and the guidance card is the colour of its freeway signs.
#[test]
fn each_market_in_its_own_idiom() {
    let shots = std::env::var_os("ANNAIKI_SHOTS").map(std::path::PathBuf::from);
    for m in MARKETS {
        assert_eq!(conventions::of(m.place).signs, m.signs, "{}", m.place);
        let Some(f) = interchange(m) else {
            eprintln!("skipped: no tile build assets");
            return;
        };
        let g = f.routing();
        if !m.class.is_empty() {
            let routes: Vec<Route> = g.ways.iter().flat_map(|w| decode_routes(g.str(w.routes))).collect();
            assert!(routes.iter().any(|r| r.kind == SHIELD_COUNTRY && marker_region(r) == m.class), "{}: {routes:?}", m.place);
        }
        let map = &f.map;
        let mut sim = Sim::with(&f, Options { at: map.ll('b'), zoom: 15.0, size: [900.0, 600.0], ..Default::default() });
        assert!(sim.nav_mut().plan(map.ll('a'), Some(90.0), map.ll('y')), "{}: no route", m.place);
        sim.fix(map.offset(map.ll('a'), 120.0, 0.0), 90.0);
        sim.app.following = true;
        sim.run(0.5);
        let (_, rects, _) = sim.app.guidance_panel(sim.signs.as_ref().expect("signs"));
        let expect = style(m.signs).freeway.field;
        assert!(rects.iter().any(|r| r.color == expect), "{}: card colours {:x?}, not {expect:x}", m.place, rects.iter().map(|r| r.color).collect::<Vec<_>>());
        if let Some(dir) = &shots
            && let Some(shot) = render(&f, &mut sim)
        {
            let mut ppm = format!("P6\n{} {}\n255\n", shot.width, shot.height).into_bytes();
            ppm.extend(shot.rgba.chunks(4).flat_map(|p| [p[0], p[1], p[2]]));
            std::fs::write(dir.join(format!("{}.ppm", m.place)), ppm).expect("write shot");
        }
    }
}

/// Destinations in scripts the sign faces lack, on the cards: set from the
/// system's fonts, each run within its card, the card's Latin beside it.
#[test]
fn own_scripts_lettered() {
    let shots = std::env::var_os("ANNAIKI_SHOTS").map(std::path::PathBuf::from);
    let at = |place: &str| MARKETS.iter().find(|m| m.place == place).unwrap();
    let markets = [
        Market { to: "กรุงเทพมหานคร", ..*at("TH-10") },
        Market { to: "الرياض", ..*at("SA-01") },
        Market { to: "पुणे", ..*at("IN-MH") },
        Market { to: "لاہور", ..*at("PK-IS") },
        Market { to: "Abu Dhabi / أبو ظبي", ..*at("AE-DU") },
        Market { at: [104.90, 11.55], place: "KH-12", freeway: "", network: "", exit: "", to: "ភ្នំពេញ", to_ref: "", class: "", signs: SignSystem::Mutcd },
    ];
    for m in &markets {
        let Some(f) = interchange(m) else {
            eprintln!("skipped: no tile build assets");
            return;
        };
        let map = &f.map;
        let mut sim = Sim::with(&f, Options { at: map.ll('b'), zoom: 15.0, size: [900.0, 600.0], ..Default::default() });
        assert!(sim.nav_mut().plan(map.ll('a'), Some(90.0), map.ll('y')), "{}: no route", m.place);
        sim.fix(map.offset(map.ll('a'), 120.0, 0.0), 90.0);
        sim.app.following = true;
        sim.run(0.5);
        let own = |t: &str| t.chars().filter(|c| !c.is_ascii() && !c.is_whitespace()).collect::<String>();
        for (card, (_, rects)) in [("exit list", sim.app.exit_panel(sim.signs.as_ref().unwrap())), ("guidance card", { let (g, r, _) = sim.app.guidance_panel(sim.signs.as_ref().unwrap()); (g, r) })] {
            // A road no country's routes number has no exit list.
            if rects.is_empty() && m.class.is_empty() {
                continue;
            }
            let i = if card == "exit list" { 0 } else { 1 };
            let lettering = sim.app.iface.lettering[i].clone();
            let set: String = lettering.iter().map(|l| own(&l.text)).collect();
            assert!(!set.is_empty() && set.chars().all(|c| m.to.contains(c)), "{} {card}: {lettering:?}", m.place);
            let bounds = annaiki::app::bounds(&rects).expect("a card");
            for l in &lettering {
                let w = sim.app.iface.fonts.shape(&l.text, l.size, annaiki::ui::font::Weight::Bold, false).width;
                assert!(l.pen[0] >= bounds[0] && l.pen[0] + w <= bounds[2] + 0.5 && l.pen[1] > bounds[1] && l.pen[1] < bounds[3], "{} {card}: {l:?} ({w} wide) outside {bounds:?}", m.place);
            }
        }
        if let Some(dir) = &shots
            && let Some(shot) = render(&f, &mut sim)
        {
            let mut ppm = format!("P6\n{} {}\n255\n", shot.width, shot.height).into_bytes();
            ppm.extend(shot.rgba.chunks(4).flat_map(|p| [p[0], p[1], p[2]]));
            std::fs::write(dir.join(format!("script-{}.ppm", m.place)), ppm).expect("write shot");
        }
    }
}

fn render(f: &Fixture, sim: &mut Sim) -> Option<annaiki::headless::Shot> {
    if !annaiki::headless::available() {
        return None;
    }
    let v = sim.app.camera.viewport;
    let mut h = annaiki::headless::Headless::new(f.akt.as_ref()?, [v[0] as u32, v[1] as u32]);
    Some(h.render(&mut sim.app, sim.gps, 0))
}

/// Cyrillic and Georgian destinations on the cards (Moscow, Kyiv,
/// Astana, Tbilisi).
/// They're lettered in the signs' own faces, none of them left to the
/// system's fonts.
#[test]
fn cyrillic_and_georgian_in_sign_faces() {
    let at = |place: &str| MARKETS.iter().find(|m| m.place == place).unwrap();
    for m in ["RU-MOS", "UA-32", "KZ-AKM", "GE-TB"].map(at) {
        let Some(f) = interchange(m) else {
            eprintln!("skipped: no tile build assets");
            return;
        };
        let map = &f.map;
        let mut sim = Sim::with(&f, Options { at: map.ll('b'), zoom: 15.0, size: [900.0, 600.0], ..Default::default() });
        assert!(sim.nav_mut().plan(map.ll('a'), Some(90.0), map.ll('y')), "{}: no route", m.place);
        sim.fix(map.offset(map.ll('a'), 120.0, 0.0), 90.0);
        sim.app.following = true;
        sim.run(0.5);
        let signs = sim.signs.as_ref().unwrap();
        assert!(m.to.chars().all(|c| signs.letters(SERIES_D, c) || signs.letters(FACE_CONDENSED, c)), "{}: {} not in the faces", m.place, m.to);
        for (card, (glyphs, _)) in [("exit list", sim.app.exit_panel(sim.signs.as_ref().unwrap())), ("guidance card", { let (g, r, _) = sim.app.guidance_panel(sim.signs.as_ref().unwrap()); (g, r) })] {
            let i = if card == "exit list" { 0 } else { 1 };
            assert!(sim.app.iface.lettering[i].iter().all(|l| !l.text.chars().any(|c| m.to.contains(c) && !c.is_ascii())), "{} {card}: {:?}", m.place, sim.app.iface.lettering[i]);
            assert!(!glyphs.is_empty(), "{} {card}: nothing lettered", m.place);
        }
    }
}

/// "M1" in Britain, Australia and South Africa (Johannesburg's metro
/// route), and "N1" in France, South Africa and the Philippines.
/// Each is its own country's marker, and none another's.
#[test]
fn lookalikes_keep_to_their_countries() {
    let class = |r: &str, place: &str| routes_in(r, place).into_iter().map(|r| marker_region(&r).to_owned()).collect::<Vec<_>>();
    assert_eq!(class("M1", "GB-ENG"), ["GB:M"]);
    assert_eq!(class("M1", "AU-NSW"), ["AU:M"]);
    assert_eq!(class("M1", "ZA-GP"), ["ZA:M"]);
    assert_eq!(class("N 1", "FR-IDF"), ["FR:N"]);
    assert_eq!(class("N1", "ZA-WC"), ["ZA:N"]);
    assert_eq!(class("E1", "MY-10"), ["MY:E"]);
    assert_eq!(class("E1", "PH-00"), ["PH:E"]);
    assert_eq!(class("E 45", "IT-21"), ["IT:E"]);
    assert!(class("M1", "US-MI").iter().all(|c| c.is_empty()));
    for (r, place) in [("M1", "US"), ("A 6", "CA-ON")] {
        assert!(routes_in(r, place).iter().all(|r| r.kind != SHIELD_COUNTRY), "{r} in {place}");
    }
    // Cyrillic "М" roads either side of Russia's borders, and Latin "M"s.
    assert_eq!(class("М-11", "RU-TVE"), ["RU:B"]);
    assert_eq!(class("М-06", "UA-32"), ["UA:M"]);
    assert_eq!(class("М1", "BY-MI"), ["BY:M"]);
    assert_eq!(class("M1", "MD-CU"), ["MD:M"]);
    assert_eq!(class("M1", "AZ-BA"), ["AZ:M"]);
    assert_eq!(class("M1", "HU-BU"), ["HU:M"]);
    assert!(class("М-06", "HU-BU").iter().all(|c| c.is_empty()) && class("ს 1", "AM-ER").iter().all(|c| c.is_empty()));
    let gb = Route { kind: SHIELD_COUNTRY, number: "M1".into(), county: "GB:M".into(), direction: 0 };
    assert!(route_signed_in(&gb, "GB") && !route_signed_in(&gb, "AU") && !route_signed_in(&gb, "US"));
}
