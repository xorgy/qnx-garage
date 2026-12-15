//! The map moved by hand: mouse, keys, touch screen and touchpad, through
//! the interface first, as the window delivers them.

use annaiki::camera::MAX_PITCH;
use annaiki::input::Input;
use annaiki::style::{Look, Theme, ThemeMode};
use annaiki::ui::shell::{Id, Page};
use annaiki_itest::*;

fn map() -> Map {
    let mut m = Map::grid(
        100.0,
        "
        a-------b
        |       |
        |   e   |
        |       |
        c-------d
        ",
    );
    m.way("abdca", &[("highway", "residential"), ("name", "Ring Road")]);
    m.point_near('e', 0.0, 0.0, &[("amenity", "cafe"), ("name", "Middle Coffee")]);
    m
}

fn sim() -> (Fixture, Sim) {
    let f = Fixture::build(&map());
    let s = Sim::new(&f, f.map.ll('e'));
    (f, s)
}

/// Whether a map position shows within half a pixel of `p`.
fn under(s: &Sim, ll: [f64; 2], p: [f32; 2]) -> bool {
    let q = s.on_screen(ll).unwrap();
    (q[0] - p[0]).abs() < 0.5 && (q[1] - p[1]).abs() < 0.5
}

fn touch(s: &mut Sim, events: &[Input]) {
    for &e in events {
        s.send(e);
    }
    s.frame();
}

/// Two fingers from `a`, `b` to `a2`, `b2` in `steps` moves, then lifted.
fn two_fingers(s: &mut Sim, a: [f64; 2], b: [f64; 2], a2: [f64; 2], b2: [f64; 2], steps: usize) {
    touch(s, &[Input::TouchDown { id: 1, x: a[0], y: a[1] }, Input::TouchDown { id: 2, x: b[0], y: b[1] }]);
    for k in 1..=steps {
        let t = k as f64 / steps as f64;
        let l = |p: [f64; 2], q: [f64; 2]| [p[0] + (q[0] - p[0]) * t, p[1] + (q[1] - p[1]) * t];
        let (pa, pb) = (l(a, a2), l(b, b2));
        touch(s, &[Input::TouchMove { id: 1, x: pa[0], y: pa[1] }, Input::TouchMove { id: 2, x: pb[0], y: pb[1] }]);
    }
    touch(s, &[Input::TouchUp { id: 1 }, Input::TouchUp { id: 2 }]);
}

mod mouse_drag {
    use super::*;

    /// The map dragged with the left button.
    /// The place under the pointer stays under it all the way.
    #[test]
    fn keeps_point_under_pointer() {
        let (f, mut s) = sim();
        let ll = f.map.ll('a');
        let p = s.on_screen(ll).unwrap();
        for d in [[120.0, 80.0], [-300.0, 40.0], [10.0, -200.0]] {
            let from = s.on_screen(ll).unwrap();
            let to = [from[0] + d[0], from[1] + d[1]];
            s.drag(from, to, 7);
            assert!(under(&s, ll, to), "{d:?}");
        }
        assert!(!under(&s, ll, p));
    }

    /// A drag on a turned, tilted map.
    /// The place under the pointer still stays under it.
    #[test]
    fn turned_and_tilted() {
        let (f, mut s) = sim();
        s.app.camera.bearing = 0.7;
        s.app.camera.pitch = 0.6;
        s.frame();
        let ll = f.map.ll('e');
        let from = s.on_screen(ll).unwrap();
        let to = [from[0] + 90.0, from[1] + 60.0];
        s.drag(from, to, 9);
        assert!(under(&s, ll, to));
    }

    /// The map dragged with the right button.
    /// Across turns it, up tilts it; it doesn't pan.
    #[test]
    fn right_drag_turns_and_tilts() {
        let (_f, mut s) = sim();
        let center = s.app.camera.center;
        s.send(Input::PointerMove { x: 700.0, y: 500.0 });
        s.send(Input::Button { button: keys::BTN_RIGHT, pressed: true });
        s.frame();
        s.send(Input::PointerMove { x: 800.0, y: 400.0 });
        s.send(Input::Button { button: keys::BTN_RIGHT, pressed: false });
        s.frame();
        assert!((s.app.camera.bearing + 0.5).abs() < 1e-9, "{}", s.app.camera.bearing);
        assert!((s.app.camera.pitch - 0.4).abs() < 1e-9, "{}", s.app.camera.pitch);
        assert_eq!(s.app.camera.center, center);
    }
}

mod wheel_zoom {
    use super::*;

    /// The wheel rolled away from the user over a point.
    /// Half a level in a step, eased, the point staying under the pointer.
    #[test]
    fn about_pointer() {
        let (f, mut s) = sim();
        let ll = f.map.ll('b');
        let p = s.on_screen(ll).unwrap();
        let z = s.app.camera.zoom;
        s.wheel(p, -2.0);
        s.run(1.0);
        assert!((s.app.camera.zoom - z - 1.0).abs() < 1e-6, "{}", s.app.camera.zoom);
        assert!(under(&s, ll, p));
    }

    /// The wheel rolled towards the user.
    /// The map zooms out.
    #[test]
    fn out() {
        let (_f, mut s) = sim();
        let z = s.app.camera.zoom;
        s.wheel([700.0, 400.0], 3.0);
        s.run(1.0);
        assert!((s.app.camera.zoom - (z - 1.5)).abs() < 1e-6);
    }

    /// The wheel rolled far either way.
    /// Zoom stops at 20 in and 1 out.
    #[test]
    fn clamped() {
        let (_f, mut s) = sim();
        s.wheel([700.0, 400.0], -100.0);
        s.run(2.0);
        assert_eq!(s.app.camera.zoom, 20.0);
        s.wheel([700.0, 400.0], 200.0);
        s.run(2.0);
        assert_eq!(s.app.camera.zoom, 1.0);
    }
}

mod keys_move {
    use super::*;

    /// Arrow keys held.
    /// The map moves the way they point: right goes east, up goes north.
    #[test]
    fn arrows_pan() {
        let (_f, mut s) = sim();
        let a = s.view_center();
        s.hold(keys::RIGHT, 0.5);
        let b = s.view_center();
        assert!(b[0] > a[0] && (b[1] - a[1]).abs() < 1e-9);
        s.hold(keys::UP, 0.5);
        let c = s.view_center();
        assert!(c[1] > b[1]);
        s.hold(keys::LEFT, 0.5);
        s.hold(keys::DOWN, 0.5);
        assert!(meters(s.view_center(), a) < 1.0);
    }

    /// Up held on a map turned to face east.
    /// The map moves up the screen, which is east.
    #[test]
    fn arrows_follow_bearing() {
        let (_f, mut s) = sim();
        s.app.camera.set_heading(std::f64::consts::FRAC_PI_2);
        let a = s.view_center();
        s.hold(keys::UP, 0.5);
        let b = s.view_center();
        assert!(b[0] - a[0] > 1e-5 && (b[1] - a[1]).abs() < 1e-7, "{a:?} → {b:?}");
    }

    /// `+` and `-` pressed.
    /// A level in or out each, eased about the middle.
    #[test]
    fn plus_minus() {
        let (_f, mut s) = sim();
        let (z, center) = (s.app.camera.zoom, s.app.camera.center);
        s.key(keys::EQUAL);
        s.run(1.0);
        assert!((s.app.camera.zoom - z - 1.0).abs() < 1e-6);
        assert!((s.app.camera.center[0] - center[0]).abs() < 1e-12);
        s.key(keys::MINUS);
        s.key(keys::MINUS);
        s.run(1.0);
        assert!((s.app.camera.zoom - z + 1.0).abs() < 1e-6);
    }

    /// Q and E held.
    /// Q turns the map one way at 1.5 radians a second, E back.
    #[test]
    fn q_e_rotate() {
        let (_f, mut s) = sim();
        s.hold(keys::Q, 1.0);
        let b = s.app.camera.bearing;
        assert!((b - 1.5).abs() < 0.1, "{b}");
        s.hold(keys::E, 1.0);
        assert!(s.app.camera.bearing.abs() < 0.1);
    }

    /// W and S held.
    /// W tilts towards the horizon, S back, neither past its limit.
    #[test]
    fn w_s_tilt() {
        let (_f, mut s) = sim();
        s.hold(keys::W, 0.5);
        assert!((s.app.camera.pitch - 0.5).abs() < 0.07);
        s.hold(keys::W, 2.0);
        assert_eq!(s.app.camera.pitch, MAX_PITCH);
        s.hold(keys::S, 3.0);
        assert_eq!(s.app.camera.pitch, 0.0);
    }

    /// R on a turned, tilted map.
    /// North up and flat at once.
    #[test]
    fn r_north_up() {
        let (_f, mut s) = sim();
        s.hold(keys::Q, 0.4);
        s.hold(keys::W, 0.4);
        s.key(keys::R);
        assert_eq!((s.app.camera.bearing, s.app.camera.pitch), (0.0, 0.0));
    }

    /// Arrow keys while the search field has the keyboard.
    /// They're the field's: the map stays put.
    #[test]
    fn field_keeps_arrows() {
        let (_f, mut s) = sim();
        s.type_keys("/");
        s.type_keys("cof");
        s.settle();
        let framed = s.app.camera.center;
        s.hold(keys::LEFT, 0.3);
        assert_eq!(s.shell().caret().0, 2);
        s.hold(keys::RIGHT, 0.3);
        s.hold(keys::UP, 0.3);
        s.hold(keys::DOWN, 0.3);
        assert_eq!(s.app.camera.center, framed);
    }
}

mod touch_screen {
    use super::*;

    /// One finger dragged.
    /// The map follows it, the place under it staying under it.
    #[test]
    fn one_finger_pan() {
        let (f, mut s) = sim();
        let ll = f.map.ll('d');
        let p = s.on_screen(ll).unwrap();
        touch(&mut s, &[Input::TouchDown { id: 3, x: p[0] as f64, y: p[1] as f64 }]);
        for k in 1..=10 {
            touch(&mut s, &[Input::TouchMove { id: 3, x: p[0] as f64 - 15.0 * k as f64, y: p[1] as f64 - 8.0 * k as f64 }]);
        }
        touch(&mut s, &[Input::TouchUp { id: 3 }]);
        assert!(under(&s, ll, [p[0] - 150.0, p[1] - 80.0]));
    }

    /// Two fingers spread to twice as far apart.
    /// A level in, the places under each finger staying under it.
    #[test]
    fn pinch() {
        let (_f, mut s) = sim();
        let z = s.app.camera.zoom;
        let (a, b) = ([600.0, 400.0], [800.0, 400.0]);
        let la = lonlat_at(&s, a);
        two_fingers(&mut s, a, b, [500.0, 400.0], [900.0, 400.0], 20);
        assert!((s.app.camera.zoom - z - 1.0).abs() < 1e-6, "{}", s.app.camera.zoom);
        assert!(under(&s, la, [500.0, 400.0]));
    }

    /// Two fingers twisted a quarter turn clockwise.
    /// The map turns a quarter with them.
    #[test]
    fn twist() {
        let (_f, mut s) = sim();
        two_fingers(&mut s, [600.0, 400.0], [800.0, 400.0], [700.0, 300.0], [700.0, 500.0], 40);
        let b = s.app.camera.bearing;
        assert!(b > 1.3 && b < 1.7, "{b}");
    }

    /// Two fingers pushed up together.
    /// The view tilts and doesn't pan; pushed far, it stops at its limit.
    #[test]
    fn tilt() {
        let (_f, mut s) = sim();
        let c = s.app.camera.center;
        two_fingers(&mut s, [650.0, 600.0], [750.0, 600.0], [650.0, 480.0], [750.0, 480.0], 20);
        assert!(s.app.camera.pitch > 0.3);
        assert_eq!(s.app.camera.center, c);
        two_fingers(&mut s, [650.0, 700.0], [750.0, 700.0], [650.0, 100.0], [750.0, 100.0], 100);
        assert_eq!(s.app.camera.pitch, MAX_PITCH);
    }

    /// A quick two-finger push up, each finger 15 px a frame.
    /// It tilts, as a slow one does.
    #[test]
    fn quick_tilt() {
        let (_f, mut s) = sim();
        let c = s.app.camera.center;
        two_fingers(&mut s, [650.0, 600.0], [750.0, 600.0], [650.0, 300.0], [750.0, 300.0], 20);
        assert!(s.app.camera.pitch > 1.0, "{}", s.app.camera.pitch);
        assert_eq!(s.app.camera.center, c);
    }

    /// A finger dragged from the search pill.
    /// The pill takes it; the map doesn't pan.
    #[test]
    fn pill_takes_touch() {
        let (_f, mut s) = sim();
        let c = s.app.camera.center;
        let p = s.center_of(Id::Pill);
        touch(&mut s, &[Input::TouchDown { id: 1, x: p[0] as f64, y: p[1] as f64 }]);
        touch(&mut s, &[Input::TouchMove { id: 1, x: p[0] as f64 + 200.0, y: p[1] as f64 + 200.0 }]);
        touch(&mut s, &[Input::TouchUp { id: 1 }]);
        assert_eq!(s.app.camera.center, c);
    }
}

/// The map position under a screen point (logical px), by search over the
/// projection's inverse.
fn lonlat_at(s: &Sim, p: [f64; 2]) -> [f64; 2] {
    let c = &s.app.camera;
    let r = c.pixel_ratio;
    let m = c.unproject(p[0] * r, p[1] * r).unwrap();
    let w = c.world_px();
    let (x, y) = (c.center[0] + m[0] / w, c.center[1] + m[1] / w);
    let lat = (std::f64::consts::PI * (1.0 - 2.0 * y)).sinh().atan().to_degrees();
    [x * 360.0 - 180.0, lat]
}

mod touchpad {
    use super::*;

    /// Two fingers scrolled on a touchpad.
    /// The map moves with them.
    #[test]
    fn pan() {
        let (_f, mut s) = sim();
        let p = [600.0, 300.0];
        s.send(Input::PointerMove { x: p[0], y: p[1] });
        s.frame();
        let ll = lonlat_at(&s, p);
        s.send(Input::Pan { dx: 50.0, dy: -20.0 });
        s.frame();
        assert!(under(&s, ll, [650.0, 280.0]));
    }

    /// A touchpad pinch with a twist.
    /// A level in for twice the spread and the turn added, about the pointer.
    #[test]
    fn pinch_and_turn() {
        let (_f, mut s) = sim();
        let p = [500.0, 500.0];
        s.send(Input::PointerMove { x: p[0], y: p[1] });
        s.frame();
        let ll = lonlat_at(&s, p);
        let z = s.app.camera.zoom;
        s.send(Input::Pinch { scale: 2.0, rotation: 0.3 });
        s.frame();
        assert!((s.app.camera.zoom - z - 1.0).abs() < 1e-9);
        assert!((s.app.camera.bearing - 0.3).abs() < 1e-9);
        assert!(under(&s, ll, [500.0, 500.0]));
    }

    /// Two fingers with Alt held: the tilt gesture.
    /// Up tilts towards the horizon, across turns.
    #[test]
    fn tilt_gesture() {
        let (_f, mut s) = sim();
        s.send(Input::Tilt { dx: 0.0, dy: -100.0 });
        s.frame();
        assert!((s.app.camera.pitch - 0.4).abs() < 1e-9);
        s.send(Input::Tilt { dx: 100.0, dy: 0.0 });
        s.frame();
        assert!((s.app.camera.bearing - 0.5).abs() < 1e-9);
    }

    /// A touchpad scroll over the open sheet.
    /// The sheet's list takes it; the map stays put.
    #[test]
    fn over_sheet_is_the_sheets() {
        let (_f, mut s) = sim();
        s.type_keys("/");
        s.settle();
        let c = s.app.camera.center;
        let body = s.center_of(Id::Body);
        s.send(Input::PointerMove { x: body[0] as f64, y: body[1] as f64 });
        s.send(Input::Pan { dx: 30.0, dy: -40.0 });
        s.send(Input::Pinch { scale: 1.5, rotation: 0.0 });
        s.frame();
        assert_eq!(s.app.camera.center, c);
    }
}

mod escape_quits {
    use super::*;

    /// Escape with nothing open.
    /// The viewer quits.
    #[test]
    fn quits_when_nothing_open() {
        let (_f, mut s) = sim();
        s.key(keys::ESC);
        assert!(s.app.controls.quit);
    }

    /// Escape with the search open, then again once it's closed.
    /// The first closes the search; only the second quits.
    #[test]
    fn closes_search_first() {
        let (_f, mut s) = sim();
        s.type_keys("/");
        s.key(keys::ESC);
        assert_eq!(s.shell().page(), Page::Closed);
        assert!(!s.app.controls.quit);
        s.key(keys::ESC);
        assert!(s.app.controls.quit);
    }

    /// Escape on a place's card.
    /// Back to the results; the viewer stays.
    #[test]
    fn card_goes_back() {
        let (_f, mut s) = sim();
        s.type_keys("/");
        s.type_keys("middle");
        s.settle();
        s.click(Id::Result(0));
        s.key(keys::ESC);
        assert_eq!(s.shell().page(), Page::Search);
        assert!(!s.app.controls.quit);
    }
}

mod theme {
    use super::*;

    /// The system in light mode, then dark, with the theme left on auto.
    /// The map follows it: day, then night; day where it can't tell.
    #[test]
    fn auto_follows_the_system() {
        let (_f, mut s) = sim();
        assert_eq!(s.app.theme_mode, ThemeMode::Auto);
        assert_eq!(s.app.theme(), Theme::Day);
        s.app.system_dark = Some(false);
        assert_eq!(s.app.theme(), Theme::Day);
        s.app.system_dark = Some(true);
        assert_eq!(s.app.theme(), Theme::Night);
    }

    /// N pressed three times, the system in dark mode.
    /// Day, then night, then back to following the system.
    #[test]
    fn n_steps_through_the_modes() {
        let (_f, mut s) = sim();
        s.app.system_dark = Some(true);
        let mut seen = Vec::new();
        for _ in 0..3 {
            s.key(keys::N);
            seen.push((s.app.theme_mode, s.app.theme()));
        }
        assert_eq!(seen, [(ThemeMode::Day, Theme::Day), (ThemeMode::Night, Theme::Night), (ThemeMode::Auto, Theme::Night)]);
    }

    /// N pressed twice to choose night, then 0.6 s and 1.2 s on.
    /// The map fades: part way to night, then wholly night.
    #[test]
    fn a_change_fades() {
        let (_f, mut s) = sim();
        s.key(keys::N);
        s.key(keys::N);
        assert_eq!(s.app.theme(), Theme::Night);
        s.run(0.6);
        let night = s.app.look().night;
        assert!(0.2 < night && night < 0.8, "half way through the fade: {night}");
        s.run(0.6);
        assert_eq!(s.app.look(), Look::NIGHT);
    }

    /// Night chosen, frame by frame through the fade; then day again.
    /// Text keeps day's colors past the middle, flips to night's at 0.6 of
    /// the way in a quarter second, and on the way back keeps night's until
    /// 0.4.
    #[test]
    fn text_flips_past_the_middle() {
        let (_f, mut s) = sim();
        s.key(keys::N);
        s.key(keys::N);
        let mut seen = Vec::new();
        while s.app.fading() {
            s.frame();
            seen.push(s.app.look());
        }
        let first = seen.iter().position(|l| l.flip > 0.0).expect("a flip");
        assert!(seen[..first].iter().all(|l| l.flip == 0.0) && seen[first - 1].night < 0.6 && seen[first].night >= 0.6, "{:?}", &seen[first - 1..=first]);
        let whole = seen.iter().position(|l| l.flip == 1.0).unwrap();
        assert!((whole - first) as f64 * s.opts.dt <= 0.3, "flip took {} frames", whole - first);
        s.key(keys::N);
        let mut back = Vec::new();
        while s.app.fading() {
            s.frame();
            back.push(s.app.look());
        }
        let first = back.iter().position(|l| l.flip < 1.0).expect("a flip back");
        assert!(back[first - 1].night > 0.4 && back[first].night <= 0.4, "{:?}", &back[first - 1..=first]);
    }

    /// Night chosen, then day again a little past the fade's middle.
    /// Text never flips.
    #[test]
    fn a_fade_turned_back_short_keeps_its_side() {
        let (_f, mut s) = sim();
        s.key(keys::N);
        s.key(keys::N);
        assert!(s.until(2.0, |s| s.app.look().night >= 0.55));
        s.key(keys::N);
        while s.app.fading() {
            s.frame();
            assert_eq!(s.app.look().flip, 0.0);
        }
        assert_eq!(s.app.look(), Look::DAY);
    }

    /// The system first heard to be in dark mode, then turning light.
    /// The map starts at night without fading, then fades to day.
    #[test]
    fn the_first_answer_is_not_a_change() {
        let (_f, mut s) = sim();
        assert!(s.app.hear_system(Some(true)));
        assert_eq!(s.app.look(), Look::NIGHT);
        assert!(s.app.hear_system(Some(false)));
        s.frame();
        assert!(s.app.fading());
        s.run(1.2);
        assert_eq!(s.app.look(), Look::DAY);
    }

    /// "n" typed into the search.
    /// It's text, not a theme change.
    #[test]
    fn typing_n_is_text() {
        let (_f, mut s) = sim();
        s.type_keys("/");
        s.type_keys("n");
        s.frame();
        assert_eq!(s.app.theme_mode, ThemeMode::Auto);
    }
}
