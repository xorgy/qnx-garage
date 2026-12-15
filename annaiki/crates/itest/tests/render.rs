//! Frames rendered on the GPU and read back: the map's colours where its
//! features are, the route line, labels, the interface over the map at
//! each scale, pitched views, and the driving panels. Skipped without a
//! Vulkan device or the tile build's assets.

use annaiki::headless::{self, Headless, Shot};
use annaiki::style::{Look, Rgba, ThemeMode};
use annaiki::ui::Palette;
use annaiki::ui::shell::Id;
use annaiki_format::class::{FillClass, LineClass};
use annaiki_itest::*;
use std::sync::{LazyLock, Mutex, MutexGuard};

/// One test on the GPU at a time.
static GPU: Mutex<()> = Mutex::new(());

fn gpu() -> Option<MutexGuard<'static, ()>> {
    static AVAILABLE: LazyLock<bool> = LazyLock::new(headless::available);
    if !*AVAILABLE {
        eprintln!("skipped: no Vulkan device");
        return None;
    }
    Some(GPU.lock().unwrap_or_else(|e| e.into_inner()))
}

/// A town: Main Street (primary) a–c, Oak Street (residential) b–d, a
/// pond, a plain building, a bakery mapped as a building, a café as a
/// point.
struct Town {
    fix: Fixture,
    pond: [f64; 2],
    building: [f64; 2],
    bakery: [f64; 2],
    cafe: [f64; 2],
}

static TOWN: LazyLock<Option<Town>> = LazyLock::new(|| {
    let mut m = Map::grid(
        50.0,
        "
        a-------------b-------------c
                      |
                      |
                      |
                      |
                      |
                      d
        ",
    );
    m.way("abc", &[("highway", "primary"), ("name", "Main Street")]);
    m.way("bd", &[("highway", "residential"), ("name", "Oak Street")]);
    let pond = m.offset(m.ll('a'), 250.0, -300.0);
    m.area(pond, 200.0, 160.0, &[("natural", "water"), ("name", "Mill Pond")]);
    let building = m.offset(m.ll('c'), -250.0, -250.0);
    m.area(building, 60.0, 40.0, &[("building", "yes")]);
    let bakery = m.offset(m.ll('c'), -120.0, -260.0);
    m.area(bakery, 40.0, 30.0, &[("building", "yes"), ("shop", "bakery"), ("name", "Crumb Bakery")]);
    let cafe = m.offset(m.ll('b'), 150.0, 30.0);
    m.point(cafe, &[("amenity", "cafe"), ("name", "Bean There")]);
    let fix = Fixture::build_with_tiles(&m)?;
    Some(Town { fix, pond, building, bakery, cafe })
});

fn town() -> Option<&'static Town> {
    let t = TOWN.as_ref();
    if t.is_none() {
        eprintln!("skipped: no tile build assets");
    }
    t
}

/// A freeway, I 96 both ways, with exit 10 to Grand River Avenue.
static FREEWAY: LazyLock<Option<Fixture>> = LazyLock::new(|| {
    let mut m = Map::grid(
        300.0,
        "
                    p---x---q
                       /
        a---b-------c-------d
        e---f-------g-------h
        ",
    );
    m.way("abcd", &[("highway", "motorway"), ("oneway", "yes"), ("ref", "I 96")]);
    m.way("hgfe", &[("highway", "motorway"), ("oneway", "yes"), ("ref", "I 96")]);
    m.tag('b', &[("highway", "motorway_junction"), ("ref", "10")]);
    m.way("bx", &[("highway", "motorway_link"), ("oneway", "yes"), ("destination", "Grand River Avenue")]);
    m.way("pxq", &[("highway", "primary"), ("name", "Grand River Avenue")]);
    Fixture::build_with_tiles(&m)
});

/// A lake far wider than any view of it.
static LAKE: LazyLock<Option<Fixture>> = LazyLock::new(|| {
    let mut m = Map::grid(100.0, "a-b");
    m.way("ab", &[("highway", "residential"), ("name", "Shore Drive")]);
    let c = m.offset(m.ll('a'), 0.0, -12_000.0);
    m.area(c, 30_000.0, 20_000.0, &[("natural", "water"), ("name", "Big Lake")]);
    Fixture::build_with_tiles(&m)
});

fn sim_at(fix: &Fixture, at: [f64; 2], zoom: f64, ratio: f64) -> Sim {
    Sim::with(fix, Options { at, zoom, window_ratio: ratio, ..Default::default() })
}

fn midpoint(a: [f64; 2], b: [f64; 2]) -> [f64; 2] {
    [(a[0] + b[0]) * 0.5, (a[1] + b[1]) * 0.5]
}

/// The scene as `sim` has it, rendered.
fn shoot(fix: &Fixture, sim: &mut Sim) -> Shot {
    let v = sim.app.camera.viewport;
    let mut h = Headless::new(fix.akt.as_ref().unwrap(), [v[0] as u32, v[1] as u32]);
    h.render(&mut sim.app, sim.gps, 0)
}

/// The buffer pixel a map position falls on.
fn px(sim: &Sim, ll: [f64; 2]) -> (u32, u32) {
    let s = sim.on_screen(ll).expect("in front of the camera");
    let r = sim.app.camera.pixel_ratio as f32;
    let v = sim.app.camera.viewport;
    let (x, y) = (s[0] * r, s[1] * r);
    assert!(x >= 0.0 && y >= 0.0 && x < v[0] as f32 && y < v[1] as f32, "{ll:?} is off screen at {x},{y}");
    (x.round() as u32, y.round() as u32)
}

fn hex(c: Rgba) -> [u8; 3] {
    [(c[0] * 255.0).round() as u8, (c[1] * 255.0).round() as u8, (c[2] * 255.0).round() as u8]
}

fn rgb(h: u32) -> [u8; 3] {
    [(h >> 16) as u8, (h >> 8) as u8, h as u8]
}

fn near(a: [u8; 3], b: [u8; 3], tol: i32) -> bool {
    (0..3).all(|i| (a[i] as i32 - b[i] as i32).abs() <= tol)
}

fn assert_color(shot: &Shot, (x, y): (u32, u32), want: [u8; 3], what: &str) {
    let got = shot.rgb(x, y);
    assert!(near(got, want, 3), "{what} at {x},{y}: {got:02x?}, wanted {want:02x?}");
}

const WATER: u32 = 0xa8d4e8;
const ROUTE: [u8; 3] = [56, 133, 245];
const SURFACE: [u8; 3] = [255, 255, 255];
const GUIDE_GREEN: [u8; 3] = [0x00, 0x6F, 0x51];

/// Pixels of a colour within a rectangle (buffer px).
fn count(shot: &Shot, r: [u32; 4], want: [u8; 3]) -> usize {
    let mut n = 0;
    for y in r[1]..r[3].min(shot.height) {
        for x in r[0]..r[2].min(shot.width) {
            n += near(shot.rgb(x, y), want, 6) as usize;
        }
    }
    n
}

/// Web Mercator, as label anchors are kept.
fn mercator(ll: [f64; 2]) -> [f64; 2] {
    let lat = ll[1].to_radians();
    [(ll[0] + 180.0) / 360.0, 0.5 - (lat.tan() + 1.0 / lat.cos()).ln() / (2.0 * std::f64::consts::PI)]
}

/// Metres per Mercator unit near `ll`.
fn mercator_meters(ll: [f64; 2]) -> f64 {
    40_075_016.0 * ll[1].to_radians().cos()
}

/// Put map position `ll` at a point on screen (logical px), the view
/// unturned.
fn put(sim: &mut Sim, ll: [f64; 2], at: [f32; 2]) {
    let c = &mut sim.app.camera;
    let (m, world, r) = (mercator(ll), c.world_px(), c.pixel_ratio);
    let off = [(at[0] as f64 * r - c.viewport[0] * 0.5) / world, (at[1] as f64 * r - c.viewport[1] * 0.5) / world];
    c.center = [m[0] - off[0], m[1] - off[1]];
}

mod fills {
    use super::*;

    /// A pond at zoom 16.
    /// Its middle is drawn in the water colour.
    #[test]
    fn water() {
        let (Some(_g), Some(t)) = (gpu(), town()) else { return };
        let mut sim = sim_at(&t.fix, t.fix.map.offset(t.fix.map.ll('b'), 0.0, -150.0), 16.0, 1.0);
        let shot = shoot(&t.fix, &mut sim);
        assert_color(&shot, px(&sim, t.pond), rgb(WATER), "pond");
    }

    /// Buildings at zoom 16, where buildings are fully faded in.
    /// Drawn in the building colour.
    #[test]
    fn building() {
        let (Some(_g), Some(t)) = (gpu(), town()) else { return };
        let mut sim = sim_at(&t.fix, midpoint(t.building, t.bakery), 16.0, 1.0);
        let shot = shoot(&t.fix, &mut sim);
        assert_color(&shot, px(&sim, t.building), hex(Look::DAY.fill_color(FillClass::Building)), "building");
        // Its label sits in its middle.
        let clear = t.fix.map.offset(t.bakery, -14.0, -10.0);
        assert_color(&shot, px(&sim, clear), hex(Look::DAY.fill_color(FillClass::Building)), "bakery's building");
    }

    /// A building at zoom 14.5, half way through fading in.
    /// It's drawn half way from the residential colour to its own.
    #[test]
    fn building_fading_in() {
        let (Some(_g), Some(t)) = (gpu(), town()) else { return };
        let mut sim = sim_at(&t.fix, t.building, 14.5, 1.0);
        let shot = shoot(&t.fix, &mut sim);
        assert_color(&shot, px(&sim, t.building), hex(Look::DAY.fill_color_at(FillClass::Building, 14.5)), "building at 14.5");
    }

    /// Ground with nothing mapped on it, in an archive without coastline.
    /// It shows the land colour, not the sea's.
    #[test]
    fn bare_ground() {
        let (Some(_g), Some(t)) = (gpu(), town()) else { return };
        let mut sim = sim_at(&t.fix, t.fix.map.offset(t.fix.map.ll('b'), 0.0, -150.0), 16.0, 1.0);
        let shot = shoot(&t.fix, &mut sim);
        let empty = t.fix.map.offset(t.fix.map.ll('b'), -150.0, -150.0);
        assert_color(&shot, px(&sim, empty), hex(Look::DAY.ground()), "bare ground");
    }

    /// The same ground and pond with the night theme chosen.
    /// They're drawn in the night style's colors.
    #[test]
    fn at_night() {
        let (Some(_g), Some(t)) = (gpu(), town()) else { return };
        let mut sim = sim_at(&t.fix, t.fix.map.offset(t.fix.map.ll('b'), 0.0, -150.0), 16.0, 1.0);
        sim.app.theme_mode = ThemeMode::Night;
        let shot = shoot(&t.fix, &mut sim);
        let empty = t.fix.map.offset(t.fix.map.ll('b'), -150.0, -150.0);
        assert_color(&shot, px(&sim, empty), hex(Look::NIGHT.ground()), "bare ground");
        assert_color(&shot, px(&sim, t.pond), hex(Look::NIGHT.fill_color(FillClass::Water)), "pond");
    }

    /// Main Street (primary) and Oak Street (residential) at zoom 16.
    /// Each road's middle is drawn in its class's stroke colour.
    #[test]
    fn roads() {
        let (Some(_g), Some(t)) = (gpu(), town()) else { return };
        let m = &t.fix.map;
        let mut sim = sim_at(&t.fix, m.offset(m.ll('b'), 0.0, -150.0), 16.0, 1.0);
        let shot = shoot(&t.fix, &mut sim);
        assert_color(&shot, px(&sim, m.between('a', 'b', 0.3)), hex(Look::DAY.line_style(LineClass::Primary).color), "Main Street");
        assert_color(&shot, px(&sim, m.between('b', 'd', 0.6)), hex(Look::DAY.line_style(LineClass::Minor).color), "Oak Street");
    }
}

mod route_line {
    use super::*;

    /// A trip from a to c along Main Street at zoom 15, the view south of
    /// it.
    fn planned(t: &Town) -> Sim {
        let m = &t.fix.map;
        let mut sim = sim_at(&t.fix, m.offset(m.ll('b'), 0.0, -150.0), 15.0, 1.0);
        assert!(sim.nav_mut().plan(m.ll('a'), Some(90.0), m.ll('c')));
        sim.frame();
        sim
    }

    /// A route planned along Main Street.
    /// The route's colour is drawn all along it, but where the street's
    /// name lies over it.
    #[test]
    fn along_the_route() {
        let (Some(_g), Some(t)) = (gpu(), town()) else { return };
        let m = &t.fix.map;
        let mut sim = planned(t);
        let shot = shoot(&t.fix, &mut sim);
        // Where Main Street's name is laid over the route, the name shows.
        let named = |p: (u32, u32)| shot.anchors.iter().any(|a| (a.2[0] - p.0 as f32).hypot(a.2[1] - p.1 as f32) < 80.0);
        let mut drawn = 0;
        for k in 1..20 {
            let p = px(&sim, m.between('a', 'c', k as f64 / 20.0));
            if near(shot.rgb(p.0, p.1), ROUTE, 3) {
                drawn += 1;
            } else {
                assert!(named(p), "no route at {p:?}: {:02x?}", shot.rgb(p.0, p.1));
            }
        }
        assert!(drawn >= 15, "route drawn at {drawn} of 19 points");
    }

    /// A route along Main Street, Oak Street off it.
    /// Oak Street keeps its own colour; no route colour is drawn there.
    #[test]
    fn not_elsewhere() {
        let (Some(_g), Some(t)) = (gpu(), town()) else { return };
        let m = &t.fix.map;
        let mut sim = planned(t);
        let shot = shoot(&t.fix, &mut sim);
        for k in [0.3, 0.6, 0.9] {
            assert_color(&shot, px(&sim, m.between('b', 'd', k)), hex(Look::DAY.line_style(LineClass::Minor).color), "Oak Street");
        }
        let (x, y) = px(&sim, m.between('b', 'd', 0.6));
        assert_eq!(count(&shot, [x - 20, y - 20, x + 20, y + 20], ROUTE), 0, "route colour on Oak Street");
    }

    /// No route planned.
    /// Main Street is drawn in its own colour, and no route colour shows on it.
    #[test]
    fn none_without_a_route() {
        let (Some(_g), Some(t)) = (gpu(), town()) else { return };
        let m = &t.fix.map;
        let mut sim = sim_at(&t.fix, m.offset(m.ll('b'), 0.0, -150.0), 15.0, 1.0);
        let shot = shoot(&t.fix, &mut sim);
        assert_color(&shot, px(&sim, m.between('a', 'b', 0.5)), hex(Look::DAY.line_style(LineClass::Primary).color), "Main Street");
        let (x0, y) = px(&sim, m.ll('a'));
        let (x1, _) = px(&sim, m.ll('c'));
        assert_eq!(count(&shot, [x0, y - 6, x1, y + 6], ROUTE), 0);
    }

    /// The car half way along the route.
    /// What's behind it isn't drawn as route any more; what's ahead is.
    #[test]
    fn only_what_is_left() {
        let (Some(_g), Some(t)) = (gpu(), town()) else { return };
        let m = &t.fix.map;
        let mut sim = planned(t);
        sim.fix(m.ll('a'), 90.0);
        sim.drive(700.0, 15.0);
        sim.app.following = false;
        put(&mut sim, m.ll('b'), [640.0, 500.0]);
        let shot = shoot(&t.fix, &mut sim);
        assert_color(&shot, px(&sim, m.between('a', 'b', 0.4)), hex(Look::DAY.line_style(LineClass::Primary).color), "behind");
        assert_color(&shot, px(&sim, m.between('b', 'c', 0.6)), ROUTE, "ahead");
    }
}

mod labels {
    use super::*;

    fn view(t: &Town) -> Sim {
        let m = &t.fix.map;
        sim_at(&t.fix, m.offset(m.ll('b'), 0.0, -150.0), 16.0, 1.0)
    }

    /// Main Street in view at zoom 16.
    /// Its name is placed, anchored on the street.
    #[test]
    fn street_name() {
        let (Some(_g), Some(t)) = (gpu(), town()) else { return };
        let m = &t.fix.map;
        let mut sim = view(t);
        let shot = shoot(&t.fix, &mut sim);
        let (y, k) = (mercator(m.ll('a'))[1], mercator_meters(m.ll('a')));
        let (x0, x1) = (mercator(m.ll('a'))[0], mercator(m.ll('c'))[0]);
        let on_main = shot.anchors.iter().filter(|a| ((a.1[1] - y) * k).abs() < 3.0 && a.1[0] > x0 && a.1[0] < x1).count();
        assert!(on_main >= 1, "no label on Main Street: {:?}", shot.anchors);
    }

    /// Point labels placed within `d` px of a map position.
    fn points_near(sim: &Sim, shot: &Shot, ll: [f64; 2], d: f32) -> usize {
        let (x, y) = px(sim, ll);
        shot.points.iter().filter(|p| (p[0] - x as f32).hypot(p[1] - y as f32) <= d).count()
    }

    /// A café mapped as a point.
    /// Its label is placed once, anchored at the point.
    #[test]
    fn business_on_a_point() {
        let (Some(_g), Some(t)) = (gpu(), town()) else { return };
        let mut sim = sim_at(&t.fix, midpoint(t.cafe, t.bakery), 16.0, 1.0);
        let shot = shoot(&t.fix, &mut sim);
        assert_eq!(points_near(&sim, &shot, t.cafe, 1.5), 1, "Bean There: {:?}", shot.points);
    }

    /// A bakery mapped as a 40 × 30 m building.
    /// Its label is placed once, anchored inside the building (about 23 ×
    /// 17 px here), not at a corner.
    #[test]
    fn business_on_a_building() {
        let (Some(_g), Some(t)) = (gpu(), town()) else { return };
        let mut sim = sim_at(&t.fix, midpoint(t.cafe, t.bakery), 16.0, 1.0);
        let shot = shoot(&t.fix, &mut sim);
        assert_eq!(points_near(&sim, &shot, t.bakery, 6.0), 1, "Crumb Bakery at {:?}: {:?}", px(&sim, t.bakery), shot.points);
    }

    /// Every label placed in a view.
    /// None is placed twice at one spot, and each lies on screen.
    #[test]
    fn placed_once_and_on_screen() {
        let (Some(_g), Some(t)) = (gpu(), town()) else { return };
        let mut sim = view(t);
        let shot = shoot(&t.fix, &mut sim);
        assert!(shot.placed as usize >= 3, "{} placed", shot.placed);
        for (i, a) in shot.anchors.iter().enumerate() {
            assert!(a.2[0] >= 0.0 && a.2[1] >= 0.0 && a.2[0] <= shot.width as f32 && a.2[1] <= shot.height as f32, "off screen: {a:?}");
            for b in &shot.anchors[i + 1..] {
                let d = (a.2[0] - b.2[0]).hypot(a.2[1] - b.2[1]);
                assert!(d > 2.0, "two labels at one spot: {a:?} {b:?}");
            }
        }
    }

    /// Two renders of one view, the second after `change`.
    fn stable(t: &Town, change: impl FnOnce(&mut Sim)) -> (Shot, Shot, Sim) {
        let mut sim = view(t);
        let v = sim.app.camera.viewport;
        let mut h = Headless::new(t.fix.akt.as_ref().unwrap(), [v[0] as u32, v[1] as u32]);
        let a = h.render(&mut sim.app, None, 0);
        change(&mut sim);
        let b = h.render(&mut sim.app, None, 0);
        (a, b, sim)
    }

    /// For each anchor in `b`, the one in `a` with its hash nearest it on
    /// the map: how far apart (metres).
    type Anchor = (u32, [f64; 2], [f32; 2]);

    fn matched(a: &Shot, b: &Shot, k: f64) -> Vec<(Anchor, Anchor, f64)> {
        b.anchors
            .iter()
            .filter_map(|y| {
                a.anchors
                    .iter()
                    .filter(|x| x.0 == y.0)
                    .map(|x| (*x, *y, ((x.1[0] - y.1[0]) * k).hypot((x.1[1] - y.1[1]) * k)))
                    .min_by(|p, q| p.2.total_cmp(&q.2))
            })
            .collect()
    }

    /// The view panned 150 px right and 80 px down.
    /// Labels in both views keep their anchors on the map and move on
    /// screen exactly as the map does.
    #[test]
    fn anchors_stay_when_panning() {
        let (Some(_g), Some(t)) = (gpu(), town()) else { return };
        let (dx, dy) = (150.0, 80.0);
        let (a, b, sim) = stable(t, |s| {
            let c = &mut s.app.camera;
            let k = c.pixel_ratio / c.world_px();
            c.center = [c.center[0] - dx * k, c.center[1] - dy * k];
        });
        let pairs = matched(&a, &b, mercator_meters(sim.view_center()));
        assert!(pairs.len() >= 2, "too few labels in both: {pairs:?}");
        for (x, y, d) in pairs {
            assert!(d < 0.5, "anchor moved {d:.2} m on the map: {x:?} → {y:?}");
            let moved = [y.2[0] - x.2[0], y.2[1] - x.2[1]];
            assert!((moved[0] - dx as f32).abs() < 1.0 && (moved[1] - dy as f32).abs() < 1.0, "moved {moved:?} on screen");
        }
    }

    /// The view turned 30°.
    /// Labels in both views keep their anchors on the map.
    #[test]
    fn anchors_stay_when_turning() {
        let (Some(_g), Some(t)) = (gpu(), town()) else { return };
        let (a, b, sim) = stable(t, |s| s.app.camera.bearing = 30f64.to_radians());
        let pairs = matched(&a, &b, mercator_meters(sim.view_center()));
        assert!(pairs.len() >= 2, "too few labels in both: {pairs:?}");
        for (x, y, d) in pairs {
            assert!(d < 0.5, "anchor moved {d:.2} m on the map: {x:?} → {y:?}");
        }
    }

    /// The view zoomed in half a level, within one data zoom.
    /// Every street label anchored before, and still in view, keeps its
    /// anchor; zooming in only adds anchors between them.
    #[test]
    fn anchors_stay_when_zooming() {
        let (Some(_g), Some(t)) = (gpu(), town()) else { return };
        let (a, b, sim) = stable(t, |s| s.app.camera.zoom += 0.5);
        let k = mercator_meters(sim.view_center());
        let (w, h) = (b.width as f32, b.height as f32);
        let mut kept = 0;
        for x in &a.anchors {
            // Where it would lie now; skipped if near the edge.
            let c = &sim.app.camera;
            let world = c.world_px();
            let s = c.project([(x.1[0] - c.center[0]) * world, (x.1[1] - c.center[1]) * world]);
            if s[0] < 150.0 || s[1] < 50.0 || s[0] > (w - 150.0) as f64 || s[1] > (h - 50.0) as f64 {
                continue;
            }
            let d = b.anchors.iter().filter(|y| y.0 == x.0).map(|y| ((x.1[0] - y.1[0]) * k).hypot((x.1[1] - y.1[1]) * k)).fold(f64::MAX, f64::min);
            assert!(d < 0.5, "anchor {x:?} gone: nearest {d:.1} m; now {:?}", b.anchors);
            kept += 1;
        }
        assert!(kept >= 1, "no anchor stayed in view");
        assert!(b.anchors.len() >= a.anchors.len());
    }
}

mod overlay {
    use super::*;

    /// The pond put where the open sheet is.
    fn pond_under_sheet(t: &Town, open: bool) -> (Sim, Shot) {
        let mut sim = sim_at(&t.fix, t.pond, 16.0, 1.0);
        if open {
            sim.key(keys::SLASH);
            sim.settle();
        }
        put(&mut sim, t.pond, [200.0, 400.0]);
        let shot = shoot(&t.fix, &mut sim);
        (sim, shot)
    }

    /// The search sheet open over the pond.
    /// Where the sheet is, its surface is drawn and the pond doesn't show.
    #[test]
    fn sheet_hides_the_map() {
        let (Some(_g), Some(t)) = (gpu(), town()) else { return };
        let (sim, shot) = pond_under_sheet(t, true);
        let sheet = sim.shell().sheet_rect.expect("sheet open");
        assert!(sheet[0] < 150.0 && sheet[2] > 250.0, "sheet {sheet:?} misses the pond");
        let area = [150, 360, 250, 440];
        assert_eq!(count(&shot, area, rgb(WATER)), 0, "pond shows through the sheet");
        assert!(count(&shot, area, SURFACE) > 100 * 80 / 2, "sheet not drawn there");
    }

    /// The same view with the sheet closed.
    /// The pond shows where the sheet would be.
    #[test]
    fn closed_sheet_shows_the_map() {
        let (Some(_g), Some(t)) = (gpu(), town()) else { return };
        let (sim, shot) = pond_under_sheet(t, false);
        assert!(sim.shell().sheet_rect.is_none());
        assert_color(&shot, (200, 400), rgb(WATER), "pond");
    }

    /// Search results on the map.
    /// Each result in view gets a pin of one colour at its place, unlike
    /// the map under it.
    #[test]
    fn result_pins() {
        let (Some(_g), Some(t)) = (gpu(), town()) else { return };
        let mut sim = sim_at(&t.fix, t.cafe, 16.0, 1.0);
        sim.key(keys::SLASH);
        sim.type_keys("bean");
        sim.settle();
        assert!(sim.showing(Id::Pin(0)), "no pin: {:?}", sim.lines());
        let shot = shoot(&t.fix, &mut sim);
        let (x, y) = px(&sim, t.cafe);
        let ring: Vec<[u8; 3]> = [(8, 8), (-8, 8), (8, -8), (-8, -8)].iter().map(|&(dx, dy)| shot.rgb((x as i32 + dx) as u32, (y as i32 + dy) as u32)).collect();
        assert!(ring.iter().all(|c| near(*c, ring[0], 4)), "pin's ring isn't one colour: {ring:02x?}");
        assert!(!near(ring[0], hex(Look::DAY.ground()), 10) && !near(ring[0], SURFACE, 10), "pin looks like the map: {:02x?}", ring[0]);
    }

    /// The map turned to `heading` degrees up the screen: the red pixels of
    /// the compass button, their mean offset from its middle (logical px).
    fn compass_north(t: &Town, heading: f64) -> [f32; 2] {
        let mut sim = sim_at(&t.fix, t.pond, 16.0, 1.0);
        sim.app.camera.set_heading(heading.to_radians());
        sim.frame();
        let r = sim.shell().region(Id::North).expect("compass shown");
        let shot = shoot(&t.fix, &mut sim);
        let c = [(r[0] + r[2]) * 0.5, (r[1] + r[3]) * 0.5];
        let (mut sum, mut n) = ([0.0f32; 2], 0.0f32);
        for y in r[1] as u32..r[3] as u32 {
            for x in r[0] as u32..r[2] as u32 {
                let p = shot.rgb(x, y);
                if p[0] > 180 && p[1] < 110 && p[2] < 110 {
                    sum = [sum[0] + x as f32 - c[0], sum[1] + y as f32 - c[1]];
                    n += 1.0;
                }
            }
        }
        assert!(n > 20.0, "no red needle");
        [sum[0] / n, sum[1] / n]
    }

    /// Heading west.
    /// The compass needle's north half points right, where north is.
    #[test]
    fn compass_heading_west() {
        let (Some(_g), Some(t)) = (gpu(), town()) else { return };
        let [x, y] = compass_north(t, 270.0);
        assert!(x > 4.0 && y.abs() < 2.0, "north half at {x},{y}");
    }

    /// Heading north-east.
    /// The north half points up and left.
    #[test]
    fn compass_heading_north_east() {
        let (Some(_g), Some(t)) = (gpu(), town()) else { return };
        let [x, y] = compass_north(t, 45.0);
        assert!(x < -2.0 && y < -2.0 && (x - y).abs() < 2.0, "north half at {x},{y}");
    }

    /// Heading south.
    /// The north half points down.
    #[test]
    fn compass_heading_south() {
        let (Some(_g), Some(t)) = (gpu(), town()) else { return };
        let [x, y] = compass_north(t, 180.0);
        assert!(y > 4.0 && x.abs() < 2.0, "north half at {x},{y}");
    }

    /// The search field, closed, at the top left.
    /// It's drawn as a light pill over the map.
    #[test]
    fn pill() {
        let (Some(_g), Some(t)) = (gpu(), town()) else { return };
        let mut sim = sim_at(&t.fix, t.pond, 16.0, 1.0);
        put(&mut sim, t.pond, [120.0, 60.0]);
        sim.frame();
        let r = sim.shell().region(Id::Pill).expect("pill");
        let shot = shoot(&t.fix, &mut sim);
        // Inside its rounded ends.
        let radius = (r[3] - r[1]) * 0.5;
        let area = [(r[0] + radius) as u32, r[1] as u32 + 2, (r[2] - radius) as u32, r[3] as u32 - 2];
        assert_eq!(count(&shot, area, rgb(WATER)), 0, "pond shows through the pill");
        let n = ((area[2] - area[0]) * (area[3] - area[1])) as usize;
        assert!(count(&shot, area, SURFACE) * 2 > n, "pill not drawn");
    }

    /// The same field with the night theme chosen.
    /// It's drawn in the night palette's surface, as the map is in night's.
    #[test]
    fn pill_at_night() {
        let (Some(_g), Some(t)) = (gpu(), town()) else { return };
        let mut sim = sim_at(&t.fix, t.pond, 16.0, 1.0);
        sim.app.theme_mode = ThemeMode::Night;
        put(&mut sim, t.pond, [120.0, 60.0]);
        sim.frame();
        let r = sim.shell().region(Id::Pill).expect("pill");
        let shot = shoot(&t.fix, &mut sim);
        let radius = (r[3] - r[1]) * 0.5;
        let area = [(r[0] + radius) as u32, r[1] as u32 + 2, (r[2] - radius) as u32, r[3] as u32 - 2];
        let s = Palette::at(Look::NIGHT).surface;
        let n = ((area[2] - area[0]) * (area[3] - area[1])) as usize;
        assert!(count(&shot, area, [(s >> 24) as u8, (s >> 16) as u8, (s >> 8) as u8]) * 2 > n, "pill not drawn at night");
        assert_eq!(count(&shot, area, SURFACE), 0, "day's surface at night");
    }
}

mod scale {
    use super::*;

    fn dark(c: [u8; 3]) -> bool {
        (c[0] as u32 + c[1] as u32 + c[2] as u32) < 3 * 110
    }

    /// The interface in the same state at 1 and 2 buffer px per logical px.
    fn both(t: &Town, setup: impl Fn(&mut Sim)) -> [(Sim, Shot); 2] {
        [1.0, 2.0].map(|s| {
            let mut sim = sim_at(&t.fix, t.pond, 16.0, s);
            setup(&mut sim);
            let shot = shoot(&t.fix, &mut sim);
            (sim, shot)
        })
    }

    /// Of the dark (text) pixels inside `r` (logical px) at scale 1, the
    /// share with dark pixels at the same place at scale 2.
    fn text_kept(one: &Shot, two: &Shot, r: [f32; 4]) -> (usize, f64) {
        let (mut n, mut kept) = (0, 0);
        for y in r[1] as u32..r[3] as u32 {
            for x in r[0] as u32..r[2] as u32 {
                if !dark(one.rgb(x, y)) {
                    continue;
                }
                n += 1;
                kept += (0..3).any(|dy| (0..3).any(|dx| dark(two.rgb(2 * x + dx, 2 * y + dy)))) as usize;
            }
        }
        (n, kept as f64 / n.max(1) as f64)
    }

    /// The search sheet open, kinds of place showing, at scale 2.
    /// Its text is all drawn, at twice the size: every text pixel at scale
    /// 1 has its counterpart at scale 2, across the whole card.
    #[test]
    fn sheet_content_fills_the_card() {
        let (Some(_g), Some(t)) = (gpu(), town()) else { return };
        let [(one_sim, one), (two_sim, two)] = both(t, |s| {
            s.key(keys::SLASH);
            s.settle();
        });
        let sheet = one_sim.shell().sheet_rect.unwrap();
        assert_eq!(Some(sheet), two_sim.shell().sheet_rect, "the sheet's logical size differs");
        let (n, kept) = text_kept(&one, &two, sheet);
        assert!(n > 200, "no text in the sheet");
        assert!(kept > 0.95, "{:.0}% of the text kept at scale 2", kept * 100.0);
    }

    /// Search results listed, at scale 2.
    /// The rows' text is drawn throughout the card at twice the size,
    /// including its right and lower parts.
    #[test]
    fn results_fill_the_card() {
        let (Some(_g), Some(t)) = (gpu(), town()) else { return };
        let [(one_sim, one), (_, two)] = both(t, |s| {
            s.key(keys::SLASH);
            s.type_keys("bean");
            s.settle();
            put(s, t.pond, [700.0, 400.0]);
        });
        let sheet = one_sim.shell().sheet_rect.unwrap();
        let (n, kept) = text_kept(&one, &two, sheet);
        assert!(n > 100, "no text in the sheet");
        assert!(kept > 0.95, "{:.0}% of the text kept at scale 2", kept * 100.0);
        // Beyond the sheet's logical right edge, in buffer px: only drawn
        // if the content scaled with it.
        let right = [sheet[2] as u32 + 4, (sheet[1] * 2.0) as u32, (sheet[2] * 2.0) as u32 - 4, (sheet[3] * 2.0) as u32];
        let text = (right[1]..right[3]).flat_map(|y| (right[0]..right[2]).map(move |x| (x, y))).filter(|&(x, y)| dark(two.rgb(x, y))).count();
        assert!(text > 50, "nothing drawn in the card's right half at scale 2");
    }

    /// The closed search pill at scale 2.
    /// It covers twice the buffer pixels across and down, in the same
    /// colours.
    #[test]
    fn pill_doubles() {
        let (Some(_g), Some(t)) = (gpu(), town()) else { return };
        let [(one_sim, one), (two_sim, two)] = both(t, |s| s.frame());
        let r = one_sim.shell().region(Id::Pill).unwrap();
        assert_eq!(Some(r), two_sim.shell().region(Id::Pill));
        // Just inside the pill's right end, mid height, clear of its text.
        let (x, y) = (r[2] - 6.0, (r[1] + r[3]) * 0.5);
        let a = one.rgb(x as u32, y as u32);
        let b = two.rgb((x * 2.0) as u32, (y * 2.0) as u32);
        assert!(near(a, b, 4), "pill {a:02x?} at scale 1, {b:02x?} at scale 2");
        assert!(near(b, SURFACE, 12), "pill not drawn at scale 2: {b:02x?}");
        let outside = two.rgb(((r[2] + 30.0) * 2.0) as u32, (y * 2.0) as u32);
        assert!(!near(outside, SURFACE, 12), "pill drawn past its end at scale 2");
    }
}

mod pitch {
    use super::*;

    /// A view over the lake, pitched and turned.
    /// Every pixel of the lower half is water: no tile is missing.
    fn no_holes(pitch: f64, bearing: f64, zoom: f64) {
        let Some(_g) = gpu() else { return };
        let Some(fix) = LAKE.as_ref() else {
            eprintln!("skipped: no tile build assets");
            return;
        };
        let at = fix.map.offset(fix.map.ll('a'), 0.0, -8_000.0);
        let mut sim = sim_at(fix, at, zoom, 1.0);
        sim.app.camera.pitch = pitch;
        sim.app.camera.bearing = bearing.to_radians();
        let shot = shoot(fix, &mut sim);
        let (w, h) = (shot.width, shot.height);
        let mut holes = Vec::new();
        for y in (h / 2..h).step_by(7) {
            for x in (0..w).step_by(7) {
                let c = shot.rgb(x, y);
                if !near(c, rgb(WATER), 3) {
                    holes.push((x, y, c));
                }
            }
        }
        // The interface's own corners (the pill) aside.
        holes.retain(|&(x, y, _)| !sim.shell().region(Id::Pill).is_some_and(|r| (x as f32) >= r[0] - 30.0 && (x as f32) <= r[2] + 30.0 && (y as f32) <= r[3] + 30.0));
        assert!(holes.is_empty(), "{} holes, first {:02x?}", holes.len(), &holes[..holes.len().min(5)]);
    }

    /// Tilted 35°.
    #[test]
    fn moderate() {
        no_holes(0.6, 0.0, 14.0);
    }

    /// Tilted all the way.
    #[test]
    fn steepest() {
        no_holes(annaiki::camera::MAX_PITCH, 0.0, 14.0);
    }

    /// Tilted all the way, turned 45°, zoomed out to coarser tiles.
    #[test]
    fn steepest_turned() {
        no_holes(annaiki::camera::MAX_PITCH, 45.0, 12.5);
    }
}

mod panels {
    use super::*;

    fn freeway() -> Option<&'static Fixture> {
        let f = FREEWAY.as_ref();
        if f.is_none() {
            eprintln!("skipped: no tile build assets");
        }
        f
    }

    /// Guide green pixels in the top left, where the guidance card is.
    fn card_green(shot: &Shot) -> usize {
        count(shot, [0, 0, 440, 260], GUIDE_GREEN)
    }

    fn list_green(shot: &Shot, rect: [f32; 4]) -> usize {
        count(shot, [rect[0] as u32, rect[1] as u32, rect[2] as u32, rect[3] as u32], GUIDE_GREEN)
    }

    /// Driving east on I 96 towards exit 10, a route taking it.
    /// The guidance card and the exit list are both drawn in guide green.
    #[test]
    fn driving_to_an_exit() {
        let (Some(_g), Some(f)) = (gpu(), freeway()) else { return };
        let m = &f.map;
        let mut sim = sim_at(f, m.ll('a'), 16.0, 1.0);
        assert!(sim.nav_mut().plan(m.ll('a'), Some(90.0), m.ll('q')));
        sim.fix(m.offset(m.ll('a'), 100.0, 0.0), 90.0);
        sim.app.following = true;
        sim.run(0.5);
        assert!(sim.guidance_parts.1 > 0 && sim.exit_rect.is_some(), "panels {:?} {:?}", sim.guidance_parts, sim.exit_rect);
        let rect = sim.exit_rect.unwrap();
        let shot = shoot(f, &mut sim);
        assert!(card_green(&shot) > 2000, "guidance card: {} green px", card_green(&shot));
        assert!(list_green(&shot, rect) > 2000, "exit list: {} green px", list_green(&shot, rect));
    }

    /// On I 96 with no route.
    /// The exit list is drawn; there's no guidance card.
    #[test]
    fn freeway_without_a_route() {
        let (Some(_g), Some(f)) = (gpu(), freeway()) else { return };
        let m = &f.map;
        let mut sim = sim_at(f, m.ll('a'), 16.0, 1.0);
        sim.fix(m.offset(m.ll('a'), 100.0, 0.0), 90.0);
        sim.app.following = true;
        sim.run(0.5);
        assert_eq!(sim.guidance_parts, (0, 0));
        let rect = sim.exit_rect.expect("exit list");
        let shot = shoot(f, &mut sim);
        assert!(list_green(&shot, rect) > 2000, "exit list: {} green px", list_green(&shot, rect));
        assert_eq!(card_green(&shot), 0, "a guidance card with no route");
    }

    /// On Grand River Avenue, off the freeway, with no route.
    /// Neither panel is drawn: no guide green anywhere.
    #[test]
    fn off_the_freeway() {
        let (Some(_g), Some(f)) = (gpu(), freeway()) else { return };
        let m = &f.map;
        let mut sim = sim_at(f, m.between('x', 'q', 0.5), 16.0, 1.0);
        sim.fix(m.between('x', 'q', 0.5), 90.0);
        sim.app.following = true;
        sim.run(0.5);
        assert!(sim.exit_rect.is_none() && sim.guidance_parts == (0, 0));
        let shot = shoot(f, &mut sim);
        assert_eq!(count(&shot, [0, 0, shot.width, shot.height], GUIDE_GREEN), 0);
    }
}

mod roundabout {
    use super::*;

    /// A four-way roundabout, two lanes in from the south (left;through,
    /// through;right).
    static RING: LazyLock<Option<Fixture>> = LazyLock::new(|| {
        let mut m = Map::grid(
            30.0,
            "
                n

                b

            w a   c e

                d



                s
            ",
        );
        m.way("dcbad", &[("highway", "tertiary"), ("junction", "roundabout")]);
        m.way("sd", &[("highway", "tertiary"), ("name", "South Road"), ("turn:lanes:forward", "left;through|through;right")]);
        m.way("ce", &[("highway", "tertiary"), ("name", "East Road")]);
        m.way("bn", &[("highway", "tertiary"), ("name", "North Road")]);
        m.way("aw", &[("highway", "tertiary"), ("name", "West Road")]);
        Fixture::build_with_tiles(&m)
    });

    /// Driving north 40 m short of the roundabout, routed out to `arm`.
    fn approach(f: &Fixture, arm: char) -> (Sim, Shot) {
        let m = &f.map;
        let at = m.offset(m.ll('d'), 0.0, -40.0);
        let mut sim = sim_at(f, at, 17.0, 1.0);
        let to = m.between(if arm == 'e' { 'c' } else { 'a' }, arm, 0.6);
        assert!(sim.nav_mut().plan(at, Some(0.0), to));
        sim.fix(at, 0.0);
        sim.run(0.5);
        let shot = shoot(f, &mut sim);
        if let Some(dir) = std::env::var_os("ANNAIKI_RENDER_DUMP") {
            let mut ppm = format!("P6\n{} {}\n255\n", shot.width, shot.height).into_bytes();
            ppm.extend(shot.rgba.chunks(4).flat_map(|p| [p[0], p[1], p[2]]));
            std::fs::write(std::path::Path::new(&dir).join(format!("roundabout-{arm}.ppm")), ppm).unwrap();
        }
        (sim, shot)
    }

    /// White pixels in a rectangle of the card (logical px at ratio 1).
    fn white(shot: &Shot, r: [u32; 4]) -> usize {
        count(shot, r, [255, 255, 255])
    }

    /// The middle of each arrowhead of the card's sign, px, and whether
    /// it's the exit taken.
    fn heads(sim: &Sim) -> Vec<((u32, u32), bool)> {
        let d = &sim.diagrams[0];
        let (all, taken) = annaiki::ui::diagram::shapes(&d.sign);
        let k = (d.rect[2] - d.rect[0]) / 24.0;
        all.heads
            .iter()
            .map(|h| {
                let c = [(h[0][0] + h[1][0] + h[2][0]) / 3.0, (h[0][1] + h[1][1] + h[2][1]) / 3.0];
                (((d.rect[0] + c[0] * k).round() as u32, (d.rect[1] + c[1] * k).round() as u32), taken.heads.contains(h))
            })
            .collect()
    }

    /// The card's sign: the taken exit's head white, every other one
    /// translucent white over the sign's green.
    fn lit_as_taken(sim: &Sim, shot: &Shot) {
        let h = heads(sim);
        assert_eq!(h.iter().filter(|h| h.1).count(), 1);
        for ((x, y), taken) in h {
            let p = shot.rgb(x, y);
            if taken {
                assert!(near(p, [255, 255, 255], 6), "taken head at {x},{y}: {p:02x?}");
            } else {
                assert!(!near(p, [255, 255, 255], 40) && p[0] > 60, "other head at {x},{y}: {p:02x?}");
            }
        }
    }

    /// Routed out by the first exit, to the right.
    /// The card's sign lights the right-hand exit's arrow; the others are
    /// translucent.
    #[test]
    fn first_exit_lit() {
        let (Some(_g), Some(f)) = (gpu(), RING.as_ref()) else { return };
        let (sim, shot) = approach(f, 'e');
        lit_as_taken(&sim, &shot);
        let h = heads(&sim).into_iter().find(|h| h.1).unwrap().0;
        assert!(h.0 as f32 > (sim.diagrams[0].rect[0] + sim.diagrams[0].rect[2]) * 0.5, "lit head on the right");
    }

    /// Routed round to the left, the third exit.
    /// The left-hand exit's arrow lit, the others translucent.
    #[test]
    fn third_exit_lit() {
        let (Some(_g), Some(f)) = (gpu(), RING.as_ref()) else { return };
        let (sim, shot) = approach(f, 'w');
        lit_as_taken(&sim, &shot);
        let h = heads(&sim).into_iter().find(|h| h.1).unwrap().0;
        assert!((h.0 as f32) < (sim.diagrams[0].rect[0] + sim.diagrams[0].rect[2]) * 0.5, "lit head on the left");
    }

    /// Within the lanes' distance of the roundabout.
    /// A sign a lane: the left lane's, which goes round to the left, lit;
    /// the right lane's all faded.
    #[test]
    fn lanes_round_the_island() {
        let (Some(_g), Some(f)) = (gpu(), RING.as_ref()) else { return };
        let (sim, shot) = approach(f, 'w');
        assert!(sim.nav().next_step().unwrap().0.lanes.iter().map(|l| l.taken).eq([annaiki_route::guidance::LANE_LEFT, 0]));
        // The panel under the card: two lanes across its width.
        let y0 = 14 + 78 + 4;
        let panel = [14, y0, 14 + 340, y0 + 84];
        let mid = (panel[0] + panel[2]) / 2;
        let (l, r) = (white(&shot, [panel[0], panel[1], mid, panel[3]]), white(&shot, [mid, panel[1], panel[2], panel[3]]));
        assert!(l > 100 && r < l / 4, "left lane {l}, right lane {r}");
    }
}

mod ramp_leads {
    use super::*;

    /// A freeway eastbound, 200 m between letters: two lanes, then three
    /// from b to exit 4 at g, two after; an entrance at k, three lanes from
    /// it to l, then two; an exit at o with two lanes before and after.
    static FREEWAY: LazyLock<Option<Fixture>> = LazyLock::new(|| {
        let mut m = Map::grid(
            25.0,
            "
            a-------b-------g-------h-------k-------l-------n-------o-------q
                              i       j                               p
            ",
        );
        let freeway = |lanes: &'static str| [("highway", "motorway"), ("oneway", "yes"), ("lanes", lanes)];
        m.way("ab", &freeway("2"));
        m.way("bg", &freeway("3"));
        m.tag('g', &[("highway", "motorway_junction"), ("ref", "4")]);
        m.way("gh", &freeway("2"));
        m.way("gi", &[("highway", "motorway_link"), ("lanes", "1")]);
        m.way("jk", &[("highway", "motorway_link"), ("lanes", "1")]);
        m.way("hk", &freeway("2"));
        m.way("kl", &freeway("3"));
        m.way("ln", &freeway("2"));
        m.way("no", &freeway("2"));
        m.way("oq", &freeway("2"));
        m.way("op", &[("highway", "motorway_link"), ("lanes", "1")]);
        Fixture::build_with_tiles(&m)
    });

    /// The freeway's top and bottom edges (buffer rows) through `at`, seen
    /// from above it at zoom 18.
    fn edges(f: &Fixture, at: [f64; 2]) -> (i32, i32) {
        let mut sim = sim_at(f, at, 18.0, 1.0);
        sim.frame();
        let shot = shoot(f, &mut sim);
        let (x, y) = px(&sim, at);
        let st = Look::DAY.line_style(LineClass::Motorway);
        let road = |y: u32| [st.color, st.casing.unwrap()].iter().any(|&c| near(shot.rgb(x, y), hex(c), 12));
        let rows: Vec<u32> = (y.saturating_sub(80)..y + 80).filter(|&y| road(y)).collect();
        (*rows.first().expect("road in the column") as i32, *rows.last().unwrap() as i32)
    }

    /// The road's half width at zoom 18, px.
    const HALF: f64 = 18.0;

    fn moved(f: &Fixture, at: [f64; 2], plain: (i32, i32)) -> (i32, i32) {
        let e = edges(f, at);
        (e.0 - plain.0, e.1 - plain.1)
    }

    /// Along the lane that opens for exit 4, a tenth, nine tenths and all
    /// but 4 m of the way to the junction.
    /// The road's outer (right) edge widens that share of its half width
    /// out, to put the ramp's middle on the edge at the junction; its inner
    /// edge stays put.
    #[test]
    fn lane_opens_toward_the_exit() {
        let (Some(_g), Some(f)) = (gpu(), FREEWAY.as_ref()) else { return };
        let m = &f.map;
        let plain = edges(f, m.between('a', 'b', 0.5));
        for t in [0.1, 0.9, 0.98] {
            let (top, bottom) = moved(f, m.between('b', 'g', t), plain);
            assert!(top.abs() <= 2, "inner edge moved {top} at {t}");
            assert!((bottom as f64 - t * HALF).abs() <= 3.0, "outer edge out {bottom} at {t}, not {}", t * HALF);
        }
    }

    /// Past the entrance at k, a tenth and nine tenths of the way to where
    /// its lane ends.
    /// The outer edge out by what's left of the lane: nine tenths of the
    /// half width, then a tenth.
    #[test]
    fn lane_closes_after_the_entrance() {
        let (Some(_g), Some(f)) = (gpu(), FREEWAY.as_ref()) else { return };
        let m = &f.map;
        let plain = edges(f, m.between('a', 'b', 0.5));
        for (t, share) in [(0.1, 0.9), (0.9, 0.1)] {
            let (top, bottom) = moved(f, m.between('k', 'l', t), plain);
            assert!(top.abs() <= 2, "inner edge moved {top} at {t}");
            assert!((bottom as f64 - share * HALF).abs() <= 3.0, "outer edge out {bottom} at {t}, not {}", share * HALF);
        }
    }

    /// Before exit o, whose road keeps its two lanes.
    /// Drawn as any road: no lane opens.
    #[test]
    fn no_lane_no_lead() {
        let (Some(_g), Some(f)) = (gpu(), FREEWAY.as_ref()) else { return };
        let m = &f.map;
        let plain = edges(f, m.between('a', 'b', 0.5));
        assert_eq!(moved(f, m.between('n', 'o', 0.9), plain), (0, 0));
    }
}

mod ownship {
    use super::*;

    /// The marker's blue, as a box (buffer px) about where the followed
    /// view puts the car, with the view tilted `pitch` radians.
    fn marker(t: &Town, pitch: f64) -> [u32; 4] {
        let m = &t.fix.map;
        let mut sim = sim_at(&t.fix, m.ll('a'), 16.0, 1.0);
        sim.fix(m.between('a', 'b', 0.5), 90.0);
        sim.app.following = true;
        sim.run(0.5);
        sim.app.camera.pitch = pitch;
        sim.frame();
        let shot = shoot(&t.fix, &mut sim);
        let (cx, cy) = (shot.width / 2, (shot.height as f64 / 2.0 + sim.app.follow_below()) as u32);
        let mut b = [u32::MAX, u32::MAX, 0, 0];
        for y in cy - 40..cy + 40 {
            for x in cx - 40..cx + 40 {
                if near(shot.rgb(x, y), ROUTE, 10) {
                    b = [b[0].min(x), b[1].min(y), b[2].max(x), b[3].max(y)];
                }
            }
        }
        assert!(b[0] <= b[2], "no marker about {cx},{cy}");
        b
    }

    /// The car followed heading east, the view flat, then tilted.
    /// The marker sits a third of the way up the view's circle, and
    /// tilted, it lies down with the map: shorter for its width (and a
    /// little larger, nearer the camera than the view's middle).
    #[test]
    fn lies_on_the_map() {
        let (Some(_g), Some(t)) = (gpu(), town()) else { return };
        let flat = marker(t, 0.0);
        let tilted = marker(t, 0.9);
        let (w0, h0) = (flat[2] - flat[0], flat[3] - flat[1]);
        let (w1, h1) = (tilted[2] - tilted[0], tilted[3] - tilted[1]);
        assert!((24..=36).contains(&h0), "flat, {w0}×{h0} px");
        let (r0, r1) = (h0 as f64 / w0 as f64, h1 as f64 / w1 as f64);
        assert!(r1 < r0 * 0.75, "laid down: {w0}×{h0} then {w1}×{h1}");
    }
}
