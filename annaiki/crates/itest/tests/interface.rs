//! The interface over the map, driven as a user drives it: keys, clicks,
//! touches, and what it shows back.

use annaiki::ui::shell::{Context, Id, Page};
use annaiki::ui::{duration, hours};
use annaiki_format::conventions::Distances;
use annaiki_itest::pbf::Kind;
use annaiki_itest::*;

const CAFES: [&str; 12] = [
    "Arbor Coffee",
    "Birch Coffee",
    "Cedar Coffee",
    "Dogwood Coffee",
    "Elder Coffee",
    "Fir Coffee",
    "Ginkgo Coffee",
    "Hazel Coffee",
    "Ivy Coffee",
    "Juniper Coffee",
    "Kauri Coffee",
    "Larch Coffee",
];

/// A town of three streets by four avenues, 100 m to a character: twelve
/// cafés, one by each junction, a market, a fuel station, a pharmacy.
fn town_at(origin: [f64; 2], town: bool) -> Map {
    let mut m = Map::grid_at(
        origin,
        100.0,
        "
        a---b---c---d
        |   |   |   |
        e---f---g---h
        |   |   |   |
        i---j---k---l
        ",
    );
    m.way("abcd", &[("highway", "secondary"), ("name", "Main Street")]);
    m.way("efgh", &[("highway", "residential"), ("name", "Oak Street")]);
    m.way("ijkl", &[("highway", "residential"), ("name", "Elm Street")]);
    m.way("aei", &[("highway", "residential"), ("name", "First Avenue")]);
    m.way("bfj", &[("highway", "residential"), ("name", "Second Avenue")]);
    m.way("cgk", &[("highway", "residential"), ("name", "Third Avenue")]);
    m.way("dhl", &[("highway", "residential"), ("name", "Fourth Avenue")]);
    if town {
        m.tag('f', &[("place", "town"), ("name", "Testville")]);
    }
    for (name, node) in CAFES.iter().zip("abcdefghijkl".chars()) {
        let mut t = vec![("amenity", "cafe"), ("name", *name)];
        if *name == "Arbor Coffee" {
            t.extend([("addr:housenumber", "12"), ("addr:street", "Main Street"), ("opening_hours", "24/7")]);
        }
        if *name == "Birch Coffee" {
            t.push(("opening_hours", "Mo-Fr 08:00-17:00"));
        }
        m.point_near(node, 12.0, 15.0, &t);
    }
    m.point_near('g', -30.0, -15.0, &[("shop", "supermarket"), ("name", "Corner Market")]);
    m.point_near('l', -30.0, -15.0, &[("amenity", "fuel"), ("name", "Fuel Stop")]);
    m.point_near('j', -30.0, -15.0, &[("amenity", "pharmacy"), ("name", "Town Pharmacy")]);
    m
}

fn town() -> Map {
    town_at(Map::ORIGIN, true)
}

/// A sim in the middle of the town, nothing open.
fn sim(f: &Fixture) -> Sim {
    Sim::new(f, f.map.ll('f'))
}

/// The search open with `text` typed and its results in.
fn searched(f: &Fixture, text: &str) -> Sim {
    let mut s = sim(f);
    s.type_keys("/");
    s.type_keys(text);
    s.settle();
    s
}

/// Closed and done fading.
fn close(s: &mut Sim) {
    for _ in 0..4 {
        if s.shell().page() == Page::Closed {
            break;
        }
        s.key(keys::ESC);
    }
    s.settle();
}

/// A trip from one corner of the town to the other, being driven.
fn navigating(f: &Fixture) -> Sim {
    let mut s = sim(f);
    let (from, to) = (f.map.ll('a'), f.map.ll('l'));
    assert!(s.nav_mut().plan(from, Some(90.0), to));
    s.settle();
    assert!(s.shell().navigating());
    s
}

fn inside(outer: [f32; 4], inner: [f32; 4]) -> bool {
    inner[0] >= outer[0] - 0.5 && inner[1] >= outer[1] - 0.5 && inner[2] <= outer[2] + 0.5 && inner[3] <= outer[3] + 0.5
}

mod opening {
    use super::*;

    /// `/` pressed with the search closed.
    /// The sheet opens with the field focused and empty: the slash isn't typed into it.
    #[test]
    fn slash_opens_empty() {
        let f = Fixture::build(&town());
        let mut s = sim(&f);
        s.type_keys("/");
        assert_eq!(s.shell().page(), Page::Search);
        assert!(s.shell().focused());
        assert_eq!(s.shell().query(), "");
        s.type_keys("cafe");
        assert_eq!(s.shell().query(), "cafe");
    }

    /// Ctrl+F with the search closed.
    /// The sheet opens, focused.
    #[test]
    fn ctrl_f_opens() {
        let f = Fixture::build(&town());
        let mut s = sim(&f);
        s.ctrl(keys::F);
        assert_eq!(s.shell().page(), Page::Search);
        assert!(s.shell().focused());
        assert_eq!(s.shell().query(), "");
    }

    /// Ctrl+K with the search closed.
    /// The sheet opens, focused.
    #[test]
    fn ctrl_k_opens() {
        let f = Fixture::build(&town());
        let mut s = sim(&f);
        s.ctrl(keys::K);
        assert_eq!(s.shell().page(), Page::Search);
        assert!(s.shell().focused());
    }

    /// The search pill clicked.
    /// The sheet opens, focused, with its placeholder showing.
    #[test]
    fn pill_click_opens() {
        let f = Fixture::build(&town());
        let mut s = sim(&f);
        assert!(s.sees("Search places and addresses"));
        s.click(Id::Pill);
        s.settle();
        assert_eq!(s.shell().page(), Page::Search);
        assert!(s.shell().focused());
        assert!(s.showing(Id::Field));
        assert!(!s.showing(Id::Pill), "the pill becomes the sheet");
    }

    /// The search pill tapped with a finger.
    /// The sheet opens as it does for a click.
    #[test]
    fn pill_tap_opens() {
        let f = Fixture::build(&town());
        let mut s = sim(&f);
        s.tap(Id::Pill);
        s.settle();
        assert_eq!(s.shell().page(), Page::Search);
        assert!(s.showing(Id::Field));
    }
}

mod letters_stay_commands {
    use super::*;

    /// Each of the map's letter commands typed with the search closed.
    /// None opens the search or types into it.
    #[test]
    fn letters_dont_open_search() {
        let f = Fixture::build(&town());
        let mut s = sim(&f);
        for c in ['d', 'f', 'g', 'r', 'q', 'e', 'w', 's', 'x', 'm'] {
            s.type_keys(&c.to_string());
            assert_eq!(s.shell().page(), Page::Closed, "{c} opened the search");
            assert_eq!(s.shell().query(), "", "{c} typed into the search");
        }
    }

    /// F typed with the search closed.
    /// The map takes it: following the vehicle starts, and again stops.
    #[test]
    fn f_toggles_following() {
        let f = Fixture::build(&town());
        let mut s = sim(&f);
        s.type_keys("f");
        assert!(s.app.following);
        s.type_keys("f");
        assert!(!s.app.following);
        assert_eq!(s.shell().page(), Page::Closed);
    }

    /// R typed on a turned, tilted map.
    /// North comes back up and the view goes flat; the search stays closed.
    #[test]
    fn r_resets_north() {
        let f = Fixture::build(&town());
        let mut s = sim(&f);
        s.app.camera.bearing = 1.0;
        s.app.camera.pitch = 0.5;
        s.type_keys("r");
        assert_eq!(s.app.camera.bearing, 0.0);
        assert_eq!(s.app.camera.pitch, 0.0);
        assert_eq!(s.shell().page(), Page::Closed);
    }

    /// D typed with a route planned.
    /// The route's drive starts from its beginning; the search stays closed.
    #[test]
    fn d_drives_route() {
        let f = Fixture::build(&town());
        let mut s = navigating(&f);
        s.type_keys("d");
        assert!(s.app.driving());
        assert_eq!(s.shell().page(), Page::Closed);
        assert_eq!(s.shell().query(), "");
    }

    /// A letter typed after a click on the map took the keyboard from the field.
    /// The letter goes to the map, not into the field.
    #[test]
    fn blurred_field_leaves_letters_to_map() {
        let f = Fixture::build(&town());
        let mut s = searched(&f, "coffee");
        s.click_at([1000.0, 600.0]);
        assert!(!s.shell().focused());
        s.type_keys("f");
        assert_eq!(s.shell().query(), "coffee");
        assert!(s.app.following);
    }
}

mod escape {
    use super::*;

    /// Escape in a field with text in it.
    /// The text is cleared and the sheet stays open.
    #[test]
    fn clears_text_first() {
        let f = Fixture::build(&town());
        let mut s = searched(&f, "coffee");
        s.key(keys::ESC);
        assert_eq!(s.shell().query(), "");
        assert_eq!(s.shell().page(), Page::Search);
        assert!(s.shell().hits().is_empty());
    }

    /// Escape in an empty field.
    /// The sheet closes.
    #[test]
    fn closes_when_empty() {
        let f = Fixture::build(&town());
        let mut s = sim(&f);
        s.type_keys("/");
        s.key(keys::ESC);
        assert_eq!(s.shell().page(), Page::Closed);
        s.settle();
        assert!(s.app.iface.shell.sheet_rect.is_none());
        assert!(s.showing(Id::Pill));
    }

    /// Escape on a place's card, then twice more.
    /// Back to the results first (the text kept), then the text cleared, then closed.
    #[test]
    fn card_back_to_results_then_closed() {
        let f = Fixture::build(&town());
        let mut s = searched(&f, "coffee");
        s.click(Id::Result(0));
        assert_eq!(s.shell().page(), Page::Place);
        s.key(keys::ESC);
        assert_eq!(s.shell().page(), Page::Search);
        assert_eq!(s.shell().query(), "coffee");
        assert!(!s.shell().hits().is_empty());
        s.key(keys::ESC);
        assert_eq!(s.shell().query(), "");
        s.key(keys::ESC);
        assert_eq!(s.shell().page(), Page::Closed);
    }

    /// The card's back button.
    /// Back to the results, as Escape goes.
    #[test]
    fn back_button() {
        let f = Fixture::build(&town());
        let mut s = searched(&f, "coffee");
        s.click(Id::Result(1));
        s.settle();
        s.click(Id::Back);
        assert_eq!(s.shell().page(), Page::Search);
        assert_eq!(s.shell().query(), "coffee");
        s.settle();
        s.click(Id::Back);
        assert_eq!(s.shell().page(), Page::Closed);
    }
}

mod kinds_of_place {
    use super::*;

    /// The search opened before anything's typed, browsing.
    /// The eight kinds of place show, groceries and pharmacies among them.
    #[test]
    fn browse_kinds() {
        let f = Fixture::build(&town());
        let mut s = sim(&f);
        s.type_keys("/");
        s.settle();
        for k in ["Gas", "Charging", "Food", "Coffee", "Groceries", "Parking", "Hotels", "Pharmacy"] {
            assert!(s.sees(k), "{k} missing: {:?}", s.lines());
        }
        assert!(!s.sees("Rest areas"));
        assert!(s.sees("Search places and addresses"));
    }

    /// The search opened from the trip bar while navigating.
    /// The road's kinds show: rest areas and restrooms in place of groceries and pharmacies.
    #[test]
    fn route_kinds() {
        let f = Fixture::build(&town());
        let mut s = navigating(&f);
        s.click(Id::TripSearch);
        s.settle();
        for k in ["Gas", "Charging", "Food", "Coffee", "Rest areas", "Restrooms", "Parking", "Hotels"] {
            assert!(s.sees(k), "{k} missing: {:?}", s.lines());
        }
        assert!(!s.sees("Groceries") && !s.sees("Pharmacy"));
        assert!(s.sees("Search along your route"));
        assert_eq!(s.shell().context(), Context::Route);
    }

    /// The Coffee kind pressed.
    /// It's searched for: the cafés come back, and the keyboard is left to the map.
    #[test]
    fn coffee_kind_searches() {
        let f = Fixture::build(&town());
        let mut s = sim(&f);
        s.type_keys("/");
        s.settle();
        s.click(Id::Category(3));
        s.settle();
        assert_eq!(s.shell().query(), "Coffee");
        assert!(!s.shell().focused());
        let hits = s.shell().hits();
        assert_eq!(hits.len(), 12);
        assert!(hits.iter().all(|h| CAFES.contains(&h.name.as_str())));
    }

    /// The Groceries kind pressed in a town with a supermarket.
    /// The supermarket is found.
    #[test]
    fn groceries_kind_finds_market() {
        let f = Fixture::build(&town());
        let mut s = sim(&f);
        s.type_keys("/");
        s.settle();
        s.click(Id::Category(4));
        s.settle();
        assert!(s.shell().hits().iter().any(|h| h.name == "Corner Market"), "{:?}", s.shell().hits().iter().map(|h| &h.name).collect::<Vec<_>>());
    }

    /// The Pharmacy and Gas kinds pressed.
    /// Each finds its place first.
    #[test]
    fn pharmacy_and_gas_kinds() {
        let f = Fixture::build(&town());
        let mut s = sim(&f);
        s.type_keys("/");
        s.settle();
        s.click(Id::Category(7));
        s.settle();
        assert_eq!(s.shell().hits().first().map(|h| h.name.as_str()), Some("Town Pharmacy"));
        s.click(Id::Clear);
        s.settle();
        s.click(Id::Category(0));
        s.settle();
        assert_eq!(s.shell().hits().first().map(|h| h.name.as_str()), Some("Fuel Stop"));
    }
}

mod results {
    use super::*;

    /// Text typed a key at a time.
    /// Results come back with each key, for what's typed so far.
    #[test]
    fn as_typed() {
        let f = Fixture::build(&town());
        let mut s = sim(&f);
        s.type_keys("/");
        s.type_keys("arb");
        assert_eq!(s.shell().hits().first().map(|h| h.name.as_str()), Some("Arbor Coffee"));
        s.type_keys("or c");
        assert_eq!(s.shell().hits().first().map(|h| h.name.as_str()), Some("Arbor Coffee"));
        assert!(s.sees("Arbor Coffee"));
        assert!(!s.shell().waiting());
    }

    /// Results nearby, the default.
    /// Rows lead with the drive time, the distance under it, and are in order of drive time.
    #[test]
    fn nearby_by_drive_time() {
        let f = Fixture::build(&town());
        let s = searched(&f, "coffee");
        assert_eq!(s.shell().context(), Context::Nearby);
        let hits = s.shell().hits();
        assert_eq!(hits.len(), 12);
        let times: Vec<f64> = hits.iter().map(|h| h.seconds.expect("a drive time")).collect();
        assert!(times.windows(2).all(|w| w[0] <= w[1] + 1e-6), "{times:?}");
        let lines = s.lines();
        for h in &hits[..3] {
            let (t, d) = (duration(h.seconds.unwrap()), Distances::Imperial.text(h.meters));
            assert!(lines.iter().any(|l| l == &t), "{t} missing: {lines:?}");
            assert!(lines.iter().any(|l| l.ends_with(&d) || l.contains(&format!("{d}  "))), "{d} missing: {lines:?}");
        }
    }

    /// Results in the map area.
    /// Rows lead with the distance from the middle of the map, nearest first.
    #[test]
    fn map_area_by_distance() {
        let f = Fixture::build(&town());
        let mut s = searched(&f, "coffee");
        s.key(keys::TAB);
        s.settle();
        assert_eq!(s.shell().context(), Context::MapArea);
        let hits = s.shell().hits();
        assert!(!hits.is_empty());
        assert!(hits.windows(2).all(|w| w[0].meters <= w[1].meters + 1e-6));
        let lines = s.lines();
        let d = Distances::Imperial.text(hits[0].meters);
        assert!(lines.iter().any(|l| l == &d), "{d} missing: {lines:?}");
    }

    /// A search with nothing to find.
    /// "No results" says what was asked, with a hint for the context.
    #[test]
    fn no_results() {
        let f = Fixture::build(&town());
        let s = searched(&f, "zzqx");
        assert!(s.shell().hits().is_empty());
        assert!(s.sees("No results for “zzqx”"), "{:?}", s.lines());
        assert!(s.sees("Check the spelling, or add a town."));
    }

    /// A result's pin on the map clicked.
    /// Its card opens, as clicking its row does.
    #[test]
    fn pin_opens_card() {
        let f = Fixture::build(&town());
        let mut s = searched(&f, "coffee");
        let i = (0..12).find(|&i| s.showing(Id::Pin(i))).expect("a pin on the map");
        let name = s.shell().hits()[i].name.clone();
        s.click(Id::Pin(i));
        assert_eq!(s.shell().page(), Page::Place);
        assert_eq!(s.shell().place().map(|h| h.name.clone()), Some(name));
    }

    /// The clear button in the field.
    /// The text and results go; the field keeps the keyboard.
    #[test]
    fn clear_button() {
        let f = Fixture::build(&town());
        let mut s = searched(&f, "coffee");
        s.click(Id::Clear);
        assert_eq!(s.shell().query(), "");
        assert!(s.shell().hits().is_empty());
        assert!(s.shell().focused());
    }
}

mod keyboard_choosing {
    use super::*;

    /// Down and Up through the results.
    /// The selection moves a row at a time, stopping at either end.
    #[test]
    fn arrows_move_selection() {
        let f = Fixture::build(&town());
        let mut s = searched(&f, "coffee");
        assert_eq!(s.shell().selected(), Some(0));
        for _ in 0..3 {
            s.key(keys::DOWN);
        }
        assert_eq!(s.shell().selected(), Some(3));
        s.key(keys::UP);
        assert_eq!(s.shell().selected(), Some(2));
        for _ in 0..5 {
            s.key(keys::UP);
        }
        assert_eq!(s.shell().selected(), Some(0));
        for _ in 0..20 {
            s.key(keys::DOWN);
        }
        assert_eq!(s.shell().selected(), Some(11));
    }

    /// Enter on a selected result, then Enter on its card.
    /// The card opens for that result; the second Enter goes there.
    #[test]
    fn enter_chooses_then_goes() {
        let f = Fixture::build(&town());
        let mut s = searched(&f, "coffee");
        s.key(keys::DOWN);
        s.key(keys::DOWN);
        let want = s.shell().hits()[2].name.clone();
        s.key(keys::ENTER);
        assert_eq!(s.shell().page(), Page::Place);
        assert_eq!(s.shell().place().unwrap().name, want);
        s.key(keys::ENTER);
        assert_eq!(s.shell().page(), Page::Closed);
        assert_eq!(s.trip().expect("a trip").destination, want);
    }

    /// A result below what the list shows selected by keys.
    /// The list scrolls to it, its row clear of the fade at the foot.
    #[test]
    fn selection_kept_in_view() {
        let f = Fixture::build(&town());
        let mut s = searched(&f, "coffee");
        let (_, content, view) = s.shell().scroll();
        assert!(content > view, "the list must be longer than the sheet");
        let body = s.shell().region(Id::Body).unwrap();
        let i = (0..12).find(|&i| s.shell().region(Id::Result(i)).is_none_or(|r| r[3] > body[3] - 28.0)).unwrap();
        for _ in 0..i {
            s.key(keys::DOWN);
        }
        s.settle();
        let row = s.shell().region(Id::Result(i)).expect("row painted");
        assert!(row[1] >= body[1] && row[3] <= body[3] - 28.0 + 0.5, "row {i} {row:?} body {body:?}");
        let (scroll, content, view) = s.shell().scroll();
        assert!(scroll > 0.0 && scroll < content - view, "short of the end, the fade still shows");
    }

    /// The last result selected by keys.
    /// The list scrolls to its end, the row whole, with no fade left over it.
    #[test]
    fn last_selection_scrolls_to_end() {
        let f = Fixture::build(&town());
        let mut s = searched(&f, "coffee");
        for _ in 0..11 {
            s.key(keys::DOWN);
        }
        s.settle();
        let body = s.shell().region(Id::Body).unwrap();
        let row = s.shell().region(Id::Result(11)).expect("row 11 painted");
        assert!(inside(body, row), "row {row:?} body {body:?}");
        let (scroll, content, view) = s.shell().scroll();
        assert_eq!(scroll, content - view);
    }

    /// The selection brought back to the top after scrolling down.
    /// The list scrolls back so the first row shows whole.
    #[test]
    fn selection_back_to_top() {
        let f = Fixture::build(&town());
        let mut s = searched(&f, "coffee");
        for _ in 0..11 {
            s.key(keys::DOWN);
        }
        s.settle();
        for _ in 0..11 {
            s.key(keys::UP);
        }
        s.settle();
        let body = s.shell().region(Id::Body).unwrap();
        let row = s.shell().region(Id::Result(0)).unwrap();
        assert!(row[1] >= body[1] && inside(body, row), "row {row:?} body {body:?}");
    }

    /// A row in the middle clicked after the list was scrolled.
    /// It's selected and its card opens; back, the list shows it.
    #[test]
    fn clicked_row_kept_in_view() {
        let f = Fixture::build(&town());
        let mut s = searched(&f, "coffee");
        let body = s.shell().region(Id::Body).unwrap();
        s.wheel([(body[0] + body[2]) * 0.5, (body[1] + body[3]) * 0.5], 2.0);
        s.settle();
        let i = (0..12).rev().find(|&i| s.showing(Id::Result(i))).unwrap();
        s.click(Id::Result(i));
        assert_eq!(s.shell().selected(), Some(i));
        s.key(keys::ESC);
        s.settle();
        let row = s.shell().region(Id::Result(i)).expect("still painted");
        assert!(row[3] <= body[3] - 28.0 + 0.5, "row {row:?} body {body:?}");
    }
}

mod contexts {
    use super::*;

    /// Tab while browsing.
    /// Nearby and Map area take turns, each searching again.
    #[test]
    fn tab_browsing() {
        let f = Fixture::build(&town());
        let mut s = searched(&f, "coffee");
        assert_eq!(s.shell().context(), Context::Nearby);
        s.key(keys::TAB);
        assert_eq!(s.shell().context(), Context::MapArea);
        assert!(s.app.iface.search_area().is_some(), "the map area searched in is held");
        s.key(keys::TAB);
        assert_eq!(s.shell().context(), Context::Nearby);
        assert!(s.sees("Nearby") && s.sees("Map area"));
    }

    /// Tab while navigating.
    /// Along route and Nearby take turns, Along route first.
    #[test]
    fn tab_navigating() {
        let f = Fixture::build(&town());
        let mut s = navigating(&f);
        s.click(Id::TripSearch);
        s.type_keys("coffee");
        s.settle();
        assert_eq!(s.shell().context(), Context::Route);
        assert!(s.sees("Along route"));
        s.key(keys::TAB);
        assert_eq!(s.shell().context(), Context::Nearby);
        s.key(keys::TAB);
        assert_eq!(s.shell().context(), Context::Route);
    }

    /// The context switch clicked.
    /// The context clicked is the one searched in.
    #[test]
    fn click_context() {
        let f = Fixture::build(&town());
        let mut s = searched(&f, "coffee");
        s.click(Id::Context(1));
        s.settle();
        assert_eq!(s.shell().context(), Context::MapArea);
        s.click(Id::Context(0));
        s.settle();
        assert_eq!(s.shell().context(), Context::Nearby);
        assert!(s.shell().hits()[0].seconds.is_some());
    }

    /// Along the route, results.
    /// Rows lead with the time a stop adds and say how far ahead it is.
    #[test]
    fn route_rows_show_detour() {
        let f = Fixture::build(&town());
        let mut s = navigating(&f);
        s.click(Id::TripSearch);
        s.type_keys("coffee");
        s.settle();
        let hits = s.shell().hits();
        assert!(!hits.is_empty());
        let h = &hits[0];
        assert!(h.detour.is_some() && h.ahead.is_some());
        let ahead = format!("{} ahead", Distances::Imperial.text(h.ahead.unwrap()));
        assert!(s.lines().iter().any(|l| l.ends_with(&ahead) || l.contains(&format!("{ahead}  "))), "{ahead} missing: {:?}", s.lines());
        assert!(s.lines().iter().any(|l| l.starts_with('+') && l.ends_with("min")));
    }
}

mod map_area {
    use super::*;

    fn in_map_area(f: &Fixture) -> Sim {
        let mut s = searched(f, "coffee");
        s.click(Id::Context(1));
        s.settle();
        s
    }

    /// Results in the map area framed on the map.
    /// The area searched stays where it was, though the map moved to show them.
    #[test]
    fn held_while_framing() {
        let f = Fixture::build(&town());
        let mut s = sim(&f);
        s.app.camera.zoom = 13.0;
        s.type_keys("/");
        s.type_keys("coffee");
        s.click(Id::Context(1));
        let area = s.app.iface.search_area().unwrap();
        let before = s.app.camera.center;
        s.settle();
        assert_ne!(s.app.camera.center, before, "the map framed what was found");
        assert_eq!(s.app.iface.search_area(), Some(area));
        assert!(!s.app.iface.area_moved());
        s.type_keys(" ");
        s.settle();
        assert_eq!(s.app.iface.search_area(), Some(area), "searching again keeps the area");
        assert!(!s.showing(Id::SearchHere));
    }

    /// The map dragged by hand off the area searched.
    /// "Search this area" shows; nothing's searched until it's pressed.
    #[test]
    fn hand_pan_offers_search_here() {
        let f = Fixture::build(&town());
        let mut s = in_map_area(&f);
        let area = s.app.iface.search_area().unwrap();
        s.drag([900.0, 400.0], [700.0, 300.0], 8);
        s.settle();
        assert!(s.app.iface.area_moved());
        assert!(s.showing(Id::SearchHere));
        assert!(s.sees("Search this area"));
        assert_eq!(s.app.iface.search_area(), Some(area));
    }

    /// "Search this area" pressed.
    /// The search runs where the map is now, and the button goes.
    #[test]
    fn search_here_searches_where_map_is() {
        let f = Fixture::build(&town());
        let mut s = in_map_area(&f);
        let area = s.app.iface.search_area().unwrap();
        s.drag([900.0, 400.0], [500.0, 200.0], 8);
        s.settle();
        s.click(Id::SearchHere);
        let now = s.app.iface.search_area().unwrap();
        assert!(meters(area, now) > 100.0, "the area moved with the map: {}", meters(area, now));
        s.settle();
        assert!(!s.app.iface.area_moved());
        assert!(!s.showing(Id::SearchHere));
        assert!(!s.shell().hits().is_empty());
    }

    /// The sheet closed after a map area search.
    /// The area's let go; the next search starts from where the map is.
    #[test]
    fn released_on_close() {
        let f = Fixture::build(&town());
        let mut s = in_map_area(&f);
        s.drag([900.0, 400.0], [700.0, 300.0], 8);
        close(&mut s);
        assert_eq!(s.app.iface.search_area(), None);
        assert!(!s.app.iface.area_moved());
        assert!(!s.showing(Id::SearchHere));
    }

    /// The map panned while searching nearby.
    /// No "Search this area": nearby follows the car, not the map.
    #[test]
    fn not_offered_nearby() {
        let f = Fixture::build(&town());
        let mut s = searched(&f, "coffee");
        s.drag([900.0, 400.0], [700.0, 300.0], 8);
        s.settle();
        assert!(!s.showing(Id::SearchHere));
        assert_eq!(s.app.iface.search_area(), None);
    }
}

mod place_card {
    use super::*;

    fn card(f: &Fixture, name: &str) -> Sim {
        let mut s = searched(f, name);
        let i = s.shell().hits().iter().position(|h| h.name == name).expect("found");
        s.click(Id::Result(i));
        s.settle();
        s
    }

    /// A café's card, with its address and hours.
    /// Kind and town, the address, the drive time and distance, open 24 hours, and Go with the time.
    #[test]
    fn says_what_and_where() {
        let f = Fixture::build(&town());
        let s = card(&f, "Arbor Coffee");
        let h = s.shell().place().unwrap().clone();
        let lines = s.lines();
        let (t, d) = (duration(h.seconds.unwrap()), Distances::Imperial.text(h.meters));
        // The chips' line goes on with how full the car gets there.
        for want in ["Arbor Coffee".to_owned(), "Café · Testville".into(), "12 Main Street".into(), format!("{t}  {d}"), "Open 24 hours".into(), format!("Go · {t}"), "Enter to go".into()] {
            assert!(lines.iter().any(|l| l == &want || l.starts_with(&format!("{want}  "))), "{want:?} missing: {lines:?}");
        }
    }

    /// A café with weekday hours.
    /// The card reads them for now, as the hours reader does, and gives them as written.
    #[test]
    fn hours_read_for_now() {
        let f = Fixture::build(&town());
        let s = card(&f, "Birch Coffee");
        let (said, _) = hours::describe("Mo-Fr 08:00-17:00", true).unwrap();
        assert!(s.sees(&said), "{said:?} missing: {:?}", s.lines());
        assert!(s.sees("Mo-Fr 08:00-17:00"));
    }

    /// A place with no town around it.
    /// The card's kind line names the kind once, not twice.
    #[test]
    fn kind_not_repeated_without_town() {
        let f = Fixture::build(&town_at(Map::ORIGIN, false));
        let s = card(&f, "Cedar Coffee");
        let lines = s.lines();
        assert!(lines.contains(&"Café".to_owned()), "{lines:?}");
        assert!(!lines.iter().any(|l| l.contains("Café · Café")), "{lines:?}");
    }

    /// Go on a card while browsing.
    /// The trip there starts: the sheet closes and the trip bar names the place.
    #[test]
    fn go_starts_trip() {
        let f = Fixture::build(&town());
        let mut s = card(&f, "Corner Market");
        s.fix(f.map.ll('a'), 90.0);
        s.click(Id::Go);
        s.settle();
        assert_eq!(s.shell().page(), Page::Closed);
        assert_eq!(s.trip().unwrap().destination, "Corner Market");
        assert!(s.sees("Corner Market"));
        assert!(s.sees("arrival"));
        assert!(s.showing(Id::TripEnd) && s.showing(Id::TripSearch));
    }

    /// Go on a card with no GPS fix, after the map framed the place.
    /// The trip starts from where the view was before the framing, not from the place itself.
    #[test]
    fn go_without_fix_starts_from_view() {
        let f = Fixture::build(&town());
        let mut s = sim(&f);
        s.app.camera.set_lon_lat(f.map.ll('a'));
        s.type_keys("/");
        s.type_keys("fuel stop");
        s.settle();
        s.click(Id::Result(0));
        s.settle();
        s.click(Id::Go);
        let trip = s.trip().expect("a trip");
        assert!(trip.meters > 1000.0, "{} m", trip.meters);
        assert!(!trip.arriving);
    }

    /// A card while navigating.
    /// Its main action is Add stop with the time it adds, and Go here instead below.
    #[test]
    fn navigating_card_offers_stop() {
        let f = Fixture::build(&town());
        let mut s = navigating(&f);
        s.click(Id::TripSearch);
        s.type_keys("coffee");
        s.settle();
        s.click(Id::Result(0));
        s.settle();
        assert!(s.lines().iter().any(|l| l.starts_with("Add stop")), "{:?}", s.lines());
        assert!(s.sees("Go here instead"));
        assert!(s.showing(Id::Secondary));
        assert!(!s.sees("Enter to go"));
    }
}

mod opening_hours {
    use super::*;

    /// Weekday hours, at times either side of them.
    /// Open until the close; closed until the next opening, over the weekend too.
    #[test]
    fn weekday_hours() {
        let w = hours::parse("Mo-Fr 08:00-17:00; Sa 09:00-14:00; Su off").unwrap();
        assert_eq!(hours::state(&w, 2, 12 * 60), (true, Some(5 * 60)));
        assert_eq!(hours::state(&w, 4, 18 * 60), (false, Some(15 * 60)));
        assert_eq!(hours::state(&w, 6, 12 * 60), (false, Some(20 * 60)));
    }

    /// Hours past midnight.
    /// Open in the small hours from the evening before, closed in the afternoon.
    #[test]
    fn past_midnight() {
        let w = hours::parse("Fr-Sa 20:00-03:00").unwrap();
        assert_eq!(hours::state(&w, 5, 2 * 60), (true, Some(60)));
        assert_eq!(hours::state(&w, 6, 2 * 60), (true, Some(60)));
        assert_eq!(hours::state(&w, 6, 14 * 60), (false, Some(5 * 24 * 60 + 6 * 60)));
    }

    /// Round the clock, and forms not read.
    /// 24/7 is open with no change to tell; holidays and months aren't guessed at.
    #[test]
    fn always_and_unread() {
        assert_eq!(hours::describe("24/7", true), Some(("Open 24 hours".into(), true)));
        assert!(hours::parse("Mo-Fr 08:00-17:00; PH off").is_none());
        assert!(hours::parse("Jan-Mar 10:00-12:00").is_none());
        assert_eq!(hours::describe("Mo-Su off", true), None);
    }

    /// Hours read on a twelve- and a 24-hour clock.
    /// The same times, written the two ways.
    #[test]
    fn clocks() {
        let (a, open_a) = hours::describe("Mo-Su 00:00-23:59", true).unwrap();
        let (b, open_b) = hours::describe("Mo-Su 00:00-23:59", false).unwrap();
        assert!(open_a && open_b);
        assert!(a.ends_with("11:59 PM"), "{a}");
        assert!(b.ends_with("23:59"), "{b}");
    }
}

mod recents {
    use super::*;

    fn go_to(s: &mut Sim, name: &str) {
        s.type_keys("/");
        s.app.iface.shell.script(&format!("type={name}"));
        s.settle();
        let i = s.shell().hits().iter().position(|h| h.name == name).unwrap_or_else(|| panic!("{name} not found"));
        s.click(Id::Result(i));
        s.settle();
        s.click(Id::Go);
        s.settle();
        s.nav_mut().end();
        s.settle();
    }

    /// A place gone to.
    /// It's remembered first among recent places, and shown before anything's typed.
    #[test]
    fn remembered_after_go() {
        let f = Fixture::build(&town());
        let mut s = sim(&f);
        go_to(&mut s, "Fuel Stop");
        go_to(&mut s, "Town Pharmacy");
        let names: Vec<&str> = s.shell().recent_places().iter().map(|h| h.name.as_str()).collect();
        assert_eq!(names, ["Town Pharmacy", "Fuel Stop"]);
        s.type_keys("/");
        s.settle();
        assert!(s.sees("Recent"));
        assert!(s.sees("Town Pharmacy") && s.sees("Fuel Stop"));
    }

    /// The same place gone to twice.
    /// It's remembered once.
    #[test]
    fn deduplicated() {
        let f = Fixture::build(&town());
        let mut s = sim(&f);
        go_to(&mut s, "Corner Market");
        go_to(&mut s, "Fuel Stop");
        go_to(&mut s, "Corner Market");
        let names: Vec<&str> = s.shell().recent_places().iter().map(|h| h.name.as_str()).collect();
        assert_eq!(names, ["Corner Market", "Fuel Stop"]);
    }

    /// Thirteen places gone to.
    /// The twelve latest are kept; at most eight show before typing.
    #[test]
    fn at_most_twelve() {
        let f = Fixture::build(&town());
        let mut s = sim(&f);
        for name in CAFES.iter().chain(["Corner Market"].iter()) {
            go_to(&mut s, name);
        }
        let names: Vec<&str> = s.shell().recent_places().iter().map(|h| h.name.as_str()).collect();
        assert_eq!(names.len(), 12);
        assert_eq!(names[0], "Corner Market");
        assert!(!names.contains(&"Arbor Coffee"), "the oldest went");
        s.type_keys("/");
        s.settle();
        let shown = (0..12).filter(|&i| s.showing(Id::Recent(i))).count();
        assert!(shown <= 8 && shown > 0, "{shown} shown");
    }

    /// The viewer started again with the same state directory.
    /// Recent places come back, in order.
    #[test]
    fn kept_between_runs() {
        let f = Fixture::build(&town());
        let state = f.dir.join("state-kept");
        let at = Options { at: f.map.ll('f'), ..Default::default() };
        {
            let mut s = Sim::with_state(&f, at, state.clone());
            go_to(&mut s, "Fuel Stop");
            go_to(&mut s, "Arbor Coffee");
        }
        assert!(state.join("recent.tsv").exists());
        let mut s = Sim::with_state(&f, at, state);
        let names: Vec<&str> = s.shell().recent_places().iter().map(|h| h.name.as_str()).collect();
        assert_eq!(names, ["Arbor Coffee", "Fuel Stop"]);
        let h = s.shell().recent_places()[0].clone();
        assert!(h.access.is_some(), "kept with its road position");
        s.type_keys("/");
        s.settle();
        assert!(s.sees("Arbor Coffee"));
    }

    /// A recent place pressed.
    /// Its card opens and Go plans there.
    #[test]
    fn recent_opens_card() {
        let f = Fixture::build(&town());
        let mut s = sim(&f);
        go_to(&mut s, "Town Pharmacy");
        s.type_keys("/");
        s.settle();
        s.click(Id::Recent(0));
        s.settle();
        assert_eq!(s.shell().page(), Page::Place);
        assert_eq!(s.shell().place().unwrap().name, "Town Pharmacy");
        s.click(Id::Go);
        assert_eq!(s.trip().unwrap().destination, "Town Pharmacy");
    }
}

mod map_buttons {
    use super::*;

    /// The map turned.
    /// A compass shows; pressing it brings north up and the view flat.
    #[test]
    fn north_button() {
        let f = Fixture::build(&town());
        let mut s = sim(&f);
        assert!(!s.showing(Id::North));
        s.app.camera.bearing = 0.8;
        s.app.camera.pitch = 0.4;
        s.frame();
        assert!(s.showing(Id::North));
        s.click(Id::North);
        s.frame();
        assert_eq!((s.app.camera.bearing, s.app.camera.pitch), (0.0, 0.0));
        assert!(!s.showing(Id::North));
    }

    /// A fix but the view not following.
    /// The follow button shows; pressing it follows the car, close in, and the button goes.
    #[test]
    fn follow_button() {
        let f = Fixture::build(&town());
        let mut s = sim(&f);
        assert!(!s.showing(Id::Follow), "nothing to follow");
        let car = f.map.ll('k');
        s.fix(car, 90.0);
        s.frame();
        assert!(s.showing(Id::Follow));
        s.click(Id::Follow);
        s.frame();
        assert!(s.app.following);
        assert!(s.app.camera.zoom >= 16.0);
        assert!(s.off_follow(car) < 1.0);
        assert!(!s.showing(Id::Follow));
    }

    /// Following, the map dragged away, then follow pressed.
    /// The view goes back to the car.
    #[test]
    fn follow_after_pan() {
        let f = Fixture::build(&town());
        let mut s = sim(&f);
        let car = f.map.ll('k');
        s.fix(car, 0.0);
        s.type_keys("f");
        s.frame();
        assert!(s.off_follow(car) < 1.0);
        s.type_keys("f");
        s.drag([800.0, 400.0], [500.0, 300.0], 6);
        assert!(s.off_follow(car) > 30.0);
        s.click(Id::Follow);
        s.frame();
        assert!(s.off_follow(car) < 1.0);
    }

    /// A stop shown on the map while following.
    /// Following pauses for it and resumes once the search is put away.
    #[test]
    fn showing_pauses_following() {
        let f = Fixture::build(&town());
        let mut s = sim(&f);
        s.fix(f.map.ll('f'), 0.0);
        s.type_keys("f");
        assert!(s.app.following);
        s.type_keys("/");
        s.type_keys("coffee");
        s.settle();
        assert!(!s.app.following);
        assert!(s.app.iface.follow_paused());
        close(&mut s);
        assert!(s.app.following);
    }
}

mod toasts {
    use super::*;

    /// A message shown.
    /// It shows for three seconds, then goes.
    #[test]
    fn expires() {
        let f = Fixture::build(&town());
        let mut s = sim(&f);
        s.app.iface.shell.script("toast=Stop added");
        s.frame();
        assert!(s.sees("Stop added"));
        s.run(2.5);
        assert_eq!(s.shell().toast_text(), Some("Stop added"));
        s.run(0.7);
        assert_eq!(s.shell().toast_text(), None);
        assert!(!s.sees("Stop added"));
    }

    /// A message, then another before it goes.
    /// The newer one replaces it and gets its own three seconds.
    #[test]
    fn replaced() {
        let f = Fixture::build(&town());
        let mut s = sim(&f);
        s.app.iface.shell.script("toast=First");
        s.run(2.0);
        s.app.iface.shell.script("toast=Second");
        s.run(2.0);
        assert_eq!(s.shell().toast_text(), Some("Second"));
        assert!(!s.sees("First"));
        s.run(1.2);
        assert_eq!(s.shell().toast_text(), None);
    }

    /// Going to a place no road reaches.
    /// The trip isn't started, and a message says why.
    #[test]
    fn no_route_toast() {
        let mut m = town();
        m.node('x', m.offset(m.ll('l'), 500.0, -300.0));
        m.node('y', m.offset(m.ll('l'), 700.0, -300.0));
        m.way("xy", &[("highway", "residential"), ("name", "Island Road")]);
        m.point_near('y', 5.0, 10.0, &[("amenity", "cafe"), ("name", "Island Coffee")]);
        let f = Fixture::build(&m);
        let mut s = searched(&f, "island coffee");
        s.fix(f.map.ll('f'), 90.0);
        let i = s.shell().hits().iter().position(|h| h.name == "Island Coffee").expect("found");
        s.click(Id::Result(i));
        s.settle();
        s.click(Id::Go);
        s.frame();
        assert!(s.trip().is_none());
        assert_eq!(s.shell().toast_text(), Some("No route found there"));
    }
}

mod list_scrolling {
    use super::*;

    fn body_middle(s: &Sim) -> [f32; 2] {
        let b = s.shell().region(Id::Body).unwrap();
        [(b[0] + b[2]) * 0.5, (b[1] + b[3]) * 0.5]
    }

    /// The wheel over the results.
    /// The list scrolls, and stops at either end.
    #[test]
    fn wheel() {
        let f = Fixture::build(&town());
        let mut s = searched(&f, "coffee");
        let p = body_middle(&s);
        let zoom = s.app.camera.zoom;
        s.wheel(p, 1.0);
        assert_eq!(s.shell().scroll().0, 56.0);
        s.wheel(p, 40.0);
        let (scroll, content, view) = s.shell().scroll();
        assert_eq!(scroll, content - view);
        s.wheel(p, -80.0);
        assert_eq!(s.shell().scroll().0, 0.0);
        assert_eq!(s.app.camera.zoom, zoom, "the map didn't zoom");
    }

    /// The list dragged up with the mouse from a row.
    /// It scrolls with the pointer, and the row isn't chosen.
    #[test]
    fn mouse_drag() {
        let f = Fixture::build(&town());
        let mut s = searched(&f, "coffee");
        let a = s.center_of(Id::Result(3));
        let center = s.app.camera.center;
        s.drag(a, [a[0], a[1] - 120.0], 10);
        let scroll = s.shell().scroll().0;
        assert!((scroll - 120.0).abs() < 1.0, "scroll {scroll}");
        assert_eq!(s.shell().page(), Page::Search);
        assert_eq!(s.app.camera.center, center, "the map didn't pan");
    }

    /// The list flicked up with a finger, then pushed far down.
    /// It scrolls with the finger without choosing, and never past its ends.
    #[test]
    fn touch_drag() {
        let f = Fixture::build(&town());
        let mut s = searched(&f, "coffee");
        let a = s.center_of(Id::Result(3));
        s.send(annaiki::input::Input::TouchDown { id: 4, x: a[0] as f64, y: a[1] as f64 });
        s.frame();
        for k in 1..=10 {
            s.send(annaiki::input::Input::TouchMove { id: 4, x: a[0] as f64, y: (a[1] - 10.0 * k as f32) as f64 });
            s.frame();
        }
        s.send(annaiki::input::Input::TouchUp { id: 4 });
        s.frame();
        assert!(s.shell().scroll().0 >= 100.0, "scroll {}", s.shell().scroll().0);
        assert_eq!(s.shell().page(), Page::Search);
        s.run(2.0);
        let (scroll, content, view) = s.shell().scroll();
        assert!(scroll <= content - view);
        let a = s.center_of(Id::Body);
        s.send(annaiki::input::Input::TouchDown { id: 5, x: a[0] as f64, y: a[1] as f64 });
        s.send(annaiki::input::Input::TouchMove { id: 5, x: a[0] as f64, y: a[1] as f64 + 2000.0 });
        s.send(annaiki::input::Input::TouchUp { id: 5 });
        s.run(1.0);
        assert_eq!(s.shell().scroll().0, 0.0);
    }

    /// A new search after scrolling.
    /// Its results start at the top.
    #[test]
    fn new_results_from_top() {
        let f = Fixture::build(&town());
        let mut s = searched(&f, "coffee");
        s.wheel(body_middle(&s), 3.0);
        assert!(s.shell().scroll().0 > 0.0);
        s.key(keys::TAB);
        s.settle();
        assert_eq!(s.shell().scroll().0, 0.0);
    }
}

mod units {
    use super::*;

    /// A boundary of `state` around the town.
    fn in_state(origin: [f64; 2], state: &str) -> Map {
        let mut m = town_at(origin, true);
        let center = m.ll('f');
        let ring = m.area(center, 6000.0, 6000.0, &[]);
        m.relation(&[(Kind::Way, ring, "outer")], &[("type", "boundary"), ("boundary", "administrative"), ("admin_level", "4"), ("name", state)]);
        m
    }

    /// Results in Michigan.
    /// Distances in miles and feet.
    #[test]
    fn miles_in_us() {
        let f = Fixture::build(&in_state(Map::ORIGIN, "Michigan"));
        let s = searched(&f, "coffee");
        let lines = s.lines().join("\n");
        assert!(lines.contains(" mi") || lines.contains(" ft"), "{lines}");
        assert!(!lines.contains(" km") && !lines.contains(" m\n"), "{lines}");
    }

    /// Results in Ontario.
    /// Distances in kilometres and metres.
    #[test]
    fn kilometres_in_canada() {
        let f = Fixture::build(&in_state([-80.50, 43.45], "Ontario"));
        let s = searched(&f, "coffee");
        let h = &s.shell().hits()[0];
        let d = Distances::Metric.text(h.meters);
        assert!(s.lines().iter().any(|l| l.ends_with(&d) || l.contains(&format!("{d}  "))), "{d} missing: {:?}", s.lines());
        assert!(!s.lines().iter().any(|l| l.contains(" mi ") || l.contains(" ft ") || l.ends_with(" mi") || l.ends_with(" ft")));
    }

    /// The trip bar in Ontario and in Michigan.
    /// What's left is given in the country's units.
    #[test]
    fn trip_bar_units() {
        for (origin, state, unit) in [([-80.50, 43.45], "Ontario", " km"), (Map::ORIGIN, "Michigan", " mi")] {
            let f = Fixture::build(&in_state(origin, state));
            let s = navigating(&f);
            let left = s.lines().into_iter().find(|l| l.contains(" min · ")).expect("what's left");
            // Before how full the car gets there.
            let left = left.split("  ·").next().unwrap().to_owned();
            assert!(left.ends_with(unit) || (unit == " km" && left.ends_with(" m")) || (unit == " mi" && left.ends_with(" ft")), "{state}: {left}");
        }
    }

    /// A map with no state boundary around it.
    /// Miles, the default.
    #[test]
    fn default_miles() {
        let f = Fixture::build(&town());
        let s = searched(&f, "coffee");
        let d = Distances::Imperial.text(s.shell().hits()[0].meters);
        assert!(s.lines().iter().any(|l| l.ends_with(&d) || l.contains(&format!("{d}  "))));
    }
}

mod hit_testing {
    use super::*;

    /// Clicks and a drag on the sheet.
    /// The map underneath doesn't move.
    #[test]
    fn interface_takes_its_input() {
        let f = Fixture::build(&town());
        let mut s = sim(&f);
        s.type_keys("/");
        s.settle();
        let (center, zoom) = (s.app.camera.center, s.app.camera.zoom);
        let sheet = s.shell().region(Id::Sheet).unwrap();
        let mid = [(sheet[0] + sheet[2]) * 0.5, sheet[3] - 40.0];
        s.click_at(mid);
        s.drag(mid, [mid[0] + 300.0, mid[1] - 200.0], 8);
        s.wheel(mid, -3.0);
        s.run(0.5);
        assert_eq!(s.app.camera.center, center);
        assert_eq!(s.app.camera.zoom, zoom);
    }

    /// The pill clicked with the sheet closed.
    /// It opens the search; the map doesn't pan.
    #[test]
    fn pill_click_not_a_pan() {
        let f = Fixture::build(&town());
        let mut s = sim(&f);
        let center = s.app.camera.center;
        let p = s.center_of(Id::Pill);
        s.drag(p, [p[0] + 50.0, p[1] + 30.0], 4);
        assert_eq!(s.app.camera.center, center);
    }

    /// A click on the map beside the open sheet.
    /// The interface doesn't take it: the field lets go of the keyboard, nothing's chosen, and a drag there pans the map.
    #[test]
    fn map_clicks_reach_map() {
        let f = Fixture::build(&town());
        let mut s = searched(&f, "coffee");
        let (page, selected) = (s.shell().page(), s.shell().selected());
        let empty = [1200.0, 760.0];
        s.click_at(empty);
        assert_eq!(s.shell().page(), page);
        assert_eq!(s.shell().selected(), selected);
        assert!(!s.shell().focused());
        let center = s.app.camera.center;
        s.drag(empty, [1100.0, 700.0], 4);
        assert_ne!(s.app.camera.center, center);
    }
}

mod scaled {
    use super::*;

    fn scaled(f: &Fixture, window_ratio: f64, scale: f64) -> Sim {
        Sim::with(f, Options { at: f.map.ll('f'), window_ratio, scale, ..Default::default() })
    }

    /// The whole flow at content scale 2.
    /// The pill, a result and Go each answer a click where they're drawn, and the sheet fits the scaled viewport.
    #[test]
    fn scale_two_flow() {
        let f = Fixture::build(&town());
        let mut s = scaled(&f, 1.0, 2.0);
        assert_eq!(s.viewport(), [640.0, 400.0]);
        s.click(Id::Pill);
        s.type_keys("coffee");
        s.settle();
        let sheet = s.shell().region(Id::Sheet).unwrap();
        assert!(inside([0.0, 0.0, 640.0, 400.0], sheet), "{sheet:?}");
        s.click(Id::Result(0));
        s.settle();
        assert_eq!(s.shell().page(), Page::Place);
        s.click(Id::Go);
        assert!(s.trip().is_some());
    }

    /// The interface on a HiDPI window (two buffer px to one).
    /// Regions lie in the window's own units and clicks land on them.
    #[test]
    fn hidpi_flow() {
        let f = Fixture::build(&town());
        let mut s = scaled(&f, 2.0, 1.0);
        assert_eq!(s.viewport(), [1280.0, 800.0]);
        let pill = s.shell().region(Id::Pill).unwrap();
        assert_eq!(pill[0], 16.0);
        s.click(Id::Pill);
        s.type_keys("arbor");
        s.settle();
        s.click(Id::Result(0));
        assert_eq!(s.shell().place().unwrap().name, "Arbor Coffee");
    }

    /// The map dragged at scale 2 and on a HiDPI window.
    /// The place under the pointer stays under it.
    #[test]
    fn drag_keeps_point_scaled() {
        let f = Fixture::build(&town());
        for (ratio, scale) in [(1.0, 2.0), (2.0, 1.0), (2.0, 1.5)] {
            let mut s = scaled(&f, ratio, scale);
            let ll = f.map.ll('g');
            let a = s.on_screen(ll).unwrap();
            let b = [a[0] + 60.0, a[1] + 40.0];
            s.drag(a, b, 6);
            let now = s.on_screen(ll).unwrap();
            assert!((now[0] - b[0]).abs() < 0.5 && (now[1] - b[1]).abs() < 0.5, "ratio {ratio} scale {scale}: {now:?} vs {b:?}");
        }
    }

    /// Results' rows and text at scale 2.
    /// The same text is drawn as at scale 1, rows inside the sheet.
    #[test]
    fn same_text_at_scale_two() {
        let f = Fixture::build(&town());
        let one = searched(&f, "arbor");
        let mut two = scaled(&f, 1.0, 2.0);
        two.type_keys("/");
        two.type_keys("arbor");
        two.settle();
        assert!(two.sees("Arbor Coffee"));
        let row = two.shell().region(Id::Result(0)).unwrap();
        assert!(inside(two.shell().region(Id::Sheet).unwrap(), row));
        assert!(one.lines().iter().filter(|l| l.contains("Arbor")).count() <= two.lines().iter().filter(|l| l.contains("Arbor")).count());
    }
}
