//! The viewer without its window or GPU: camera, input, interface and
//! navigation, advanced a frame at a time.

use crate::camera::Camera;
use crate::controls::Controls;
use crate::drive::Drive;
use crate::exits::ExitIndex;
use crate::gps::{self, Fix, Track};
use crate::nmea::Feed;
use crate::input::{Input, TextEvent};
use crate::interface::Interface;
use crate::nav::{self, Destination, Nav};
use crate::panel;
use crate::signs::{SignGlyph, Signs};
use crate::speak::Speaker;
use annaiki_route::speech::Announcer;
use crate::style::{Look, Theme, ThemeMode};
use crate::labels::RectInstance;
use crate::ui::diagram::Placed;
use std::time::Instant;

/// Speed of a drive along a corridor (`--drive`), m/s (70 mph).
pub const DRIVE_SPEED: f32 = 31.3;

pub struct App {
    pub camera: Camera,
    pub controls: Controls,
    pub nav: Option<Nav>,
    pub iface: Interface,
    /// The view follows the vehicle.
    pub following: bool,
    /// Driving the route planned (`D`), as a car would: it stands in for
    /// the GPS's vehicle while it goes, its receiver's NMEA read back as a
    /// receiver's would be.
    pub drive: Option<Drive>,
    /// The driven car's latest fix and its age (s), and the car as drawn
    /// from it.
    drive_fix: Option<(Fix, f64)>,
    drive_track: Track,
    /// Where the driven car's sentences go besides (`--nmea-listen`,
    /// `--nmea-out`).
    pub nmea: Vec<Feed>,
    /// The driven car's position comes back from the location service its
    /// sentences feed (gpsd), as the GPS's vehicle, rather than read here.
    pub fix_from_service: bool,
    /// The heading the view following the car eases to, radians.
    view_heading: Option<f64>,
    /// A destination to plan to from the vehicle's first fix.
    pub pending_to: Option<Destination>,
    /// Content scale on top of the window's (`--scale`).
    pub scale: f64,
    /// Freeway corridors and their exits, from the archive.
    pub exits: Option<ExitIndex>,
    /// Following a corridor (`--drive`), this far along it.
    pub corridor: Option<(u32, f32)>,
    /// How the map's theme is chosen (`--theme`, `N`).
    pub theme_mode: ThemeMode,
    /// Whether the system is in dark mode, as last heard.
    pub system_dark: Option<bool>,
    /// How far the map has gone from day toward night, at a steady pace
    /// toward the theme's end (see `look`).
    night: f32,
    /// Which theme's colors text and what sets it off hold to, and how far
    /// they've flipped toward night's, at a steady pace (see `Look::held`).
    side: Theme,
    flip: f32,
    /// The map's and interface's light relative to full (`--brightness`).
    pub brightness: f32,
    /// Spoken guidance: the speaker, the announcer of the leg being
    /// driven (and its id), the vehicle's progress along it last frame
    /// and its speed there (m/s, smoothed), and seconds since what's to be
    /// said was last made ready.
    pub speaker: Option<Speaker>,
    announcer: Option<(u64, Announcer)>,
    spoken_progress: Option<f64>,
    speed: f64,
    forecast_age: f64,
    /// The vehicle's last position metered for energy, its speed then
    /// (m/s, smoothed) and when.
    metered: Option<([f64; 2], f64, Instant)>,
    /// The leg being driven, how full the car was as it began, and how much
    /// it was expected to draw: to say at the end how far off that was.
    leg_energy: Option<(u64, f64, f64)>,
}

/// Seconds between making ready what's to be said, and how many things.
const FORECAST_EVERY: f64 = 2.0;
const FORECAST: usize = 3;

/// Seconds a change of theme takes to fade through.
const THEME_FADE: f32 = 1.2;

/// How far past the fade's middle held colors flip, either way: toward
/// night at 0.6, back toward day at 0.4, so they keep their side at the
/// middle and a fade turned back short of the flip never makes one.
const FLIP_PAST: f32 = 0.1;

/// Seconds a flip takes.
const FLIP: f32 = 0.25;

/// Seconds the followed view takes to turn most of the way to the car's
/// heading, and the turn under which it turns only slowly, radians.
const VIEW_TURN: f64 = 0.5;
const VIEW_DEAD_BAND: f64 = 0.05;

fn ease(t: f32) -> f32 {
    t * t * (3.0 - 2.0 * t)
}

/// Close in and looking ahead, as when driving.
pub fn nav_framing(camera: &mut Camera) {
    camera.zoom = camera.zoom.max(16.0);
    camera.pitch = camera.pitch.max(0.85);
}

/// Put the camera on a corridor `along` metres in, looking ahead.
pub fn drive_camera(camera: &mut Camera, index: &ExitIndex, corridor: u32, along: f32) {
    let (ll, heading) = index.position(corridor, along, 150.0);
    camera.set_lon_lat(ll);
    camera.set_heading(heading);
}

impl App {
    pub fn new(camera: Camera, nav: Option<Nav>, iface: Interface) -> Self {
        App {
            camera,
            controls: Controls::default(),
            nav,
            iface,
            following: false,
            drive: None,
            drive_fix: None,
            drive_track: Track::default(),
            nmea: Vec::new(),
            fix_from_service: false,
            view_heading: None,
            pending_to: None,
            scale: 1.0,
            exits: None,
            corridor: None,
            theme_mode: ThemeMode::Auto,
            system_dark: None,
            night: 0.0,
            side: Theme::Day,
            flip: 0.0,
            brightness: 1.0,
            speaker: None,
            announcer: None,
            spoken_progress: None,
            speed: 0.0,
            forecast_age: FORECAST_EVERY,
            metered: None,
            leg_energy: None,
        }
    }

    /// What's to be said of the route now, said, and what's to be said
    /// soon made ready.
    fn speak(&mut self, dt: f64) {
        let (Some(speaker), Some(n)) = (&self.speaker, &self.nav) else { return };
        let Some(p) = &n.route else {
            self.announcer = None;
            return;
        };
        if self.announcer.as_ref().is_none_or(|a| a.0 != p.id) {
            self.announcer = Some((p.id, Announcer::new(speaker.voices.clone(), n.g, &p.route, &p.steps, n, p.rerouted)));
            self.spoken_progress = None;
            self.forecast_age = FORECAST_EVERY;
        }
        let Some((_, a)) = &mut self.announcer else { return };
        if dt > 0.0 && let Some(last) = self.spoken_progress {
            let v = ((p.progress - last) / dt).max(0.0);
            let k = (dt / 1.0).min(1.0);
            self.speed += (v - self.speed) * k;
        }
        self.spoken_progress = Some(p.progress);
        while let Some(said) = a.poll(&p.steps, n, p.progress, self.speed) {
            speaker.say(&said);
        }
        self.forecast_age += dt;
        if self.forecast_age >= FORECAST_EVERY {
            self.forecast_age = 0.0;
            for said in a.forecast(&p.steps, n, p.progress, FORECAST) {
                speaker.prepare(&said);
            }
        }
    }

    /// The theme the map is drawn in, or fading to.
    pub fn theme(&self) -> Theme {
        self.theme_mode.theme(self.system_dark)
    }

    /// How the map is drawn now: eased in and out along the fade.
    pub fn look(&self) -> Look {
        Look { night: ease(self.night), flip: ease(self.flip), brightness: self.brightness }
    }

    /// Whether the map is fading from one theme to the other.
    pub fn fading(&self) -> bool {
        self.night != self.theme().look().night || self.flip != self.side.look().flip
    }

    /// The system's light or dark mode, as heard now; returns whether the
    /// theme changed. The first answer is where the map starts, not a
    /// change to fade through.
    pub fn hear_system(&mut self, dark: Option<bool>) -> bool {
        let (theme, heard) = (self.theme(), self.system_dark.is_some());
        self.system_dark = dark;
        if !heard && dark.is_some() {
            self.settle_look();
        }
        self.theme() != theme
    }

    /// Go straight to the theme, without fading.
    pub fn settle_look(&mut self) {
        self.night = self.theme().look().night;
        self.side = self.theme();
        self.flip = self.side.look().flip;
        self.iface.look = self.look();
    }

    /// Input in surface units, `buffer_ratio` buffer pixels to one: the
    /// interface's first, then the map's. Returns whether the view changed.
    pub fn input(&mut self, input: &[Input], text: &[TextEvent], buffer_ratio: f64) -> bool {
        let input = self.iface.input(input, text, self.scale);
        self.controls.apply(&input, &mut self.camera, buffer_ratio)
    }

    /// Start driving the route planned from `along` metres, from a
    /// standstill, the view following close in and looking ahead.
    pub fn drive_from(&mut self, along: f64) {
        let Some(n) = &mut self.nav else { return };
        let Some(p) = &mut n.route else { return };
        let along = along.clamp(0.0, p.route.meters);
        p.progress = along;
        self.drive = Some(Drive::new(n.g, &p.route, &p.steps, p.id, along, 0.0));
        self.drive_fix = None;
        self.drive_track = Track::default();
        self.read_fixes(0.0);
        self.following = true;
        self.controls.target_zoom = None;
        nav_framing(&mut self.camera);
        self.view_heading = None;
        self.follow_car(None, 0.0);
    }

    /// Whether the route's being driven.
    pub fn driving(&self) -> bool {
        self.drive.is_some()
    }

    /// The car driven as if it had been under way: at the speed it would
    /// be going where it is (for a still of a drive).
    pub fn cruise(&mut self) {
        if let (Some(d), Some(p)) = (&mut self.drive, self.nav.as_ref().and_then(|n| n.route.as_ref())) {
            d.cruise(&p.route);
            self.drive_track = Track::default();
            self.read_fixes(0.0);
        }
        self.view_heading = None;
        self.follow_car(None, 0.0);
    }

    /// The vehicle as shown and searched from: the one driving the route,
    /// as its receiver reports it, or the GPS's.
    pub fn car(&self, vehicle: Option<([f64; 2], f64)>) -> Option<([f64; 2], f64)> {
        match (&self.drive, self.fix_from_service) {
            (Some(_), false) => self.drive_track.shown(),
            _ => vehicle,
        }
    }

    /// The driven car's sentences sent on, and read back: its latest fix
    /// carried on, and the car drawn from it eased over `dt` seconds.
    fn read_fixes(&mut self, dt: f64) {
        let Some(d) = &mut self.drive else { return };
        if let Some(f) = &mut self.drive_fix {
            f.1 += dt;
        }
        for (age, s) in d.sentences() {
            for feed in &self.nmea {
                feed.send(&s);
            }
            if let Some(fix) = gps::from_nmea(&s, Instant::now()) {
                self.drive_fix = Some((fix, age));
            }
        }
        if let Some((fix, age)) = &self.drive_fix {
            self.drive_track.vehicle(fix, *age, dt);
        }
    }

    /// Where the car shows while followed (buffer px under the screen's
    /// middle): a third of the way up the circle the view inscribes, so
    /// more of the way ahead shows than behind.
    pub fn follow_below(&self) -> f64 {
        self.camera.viewport[0].min(self.camera.viewport[1]) / 6.0
    }

    /// The view on the car, when following it, turned toward the car's
    /// heading over `dt` seconds: wavers of a degree or two are let be,
    /// turns eased into, and none made in no time. Taken up afresh, it
    /// faces the car's way at once.
    fn follow_car(&mut self, vehicle: Option<([f64; 2], f64)>, dt: f64) {
        let car = self.car(vehicle);
        let (true, Some((ll, heading))) = (self.following, car) else {
            self.view_heading = None;
            return;
        };
        let target = heading.to_radians();
        let h = match self.view_heading {
            None => target,
            Some(h) => {
                let off = (target - h + 3.0 * std::f64::consts::PI).rem_euclid(std::f64::consts::TAU) - std::f64::consts::PI;
                let soft = (off.abs() / VIEW_DEAD_BAND).min(1.0);
                h + off * soft * (1.0 - (-dt / VIEW_TURN).exp())
            }
        };
        self.view_heading = Some(h);
        self.camera.set_heading(h);
        self.camera.place(ll, self.follow_below());
    }

    /// The car driven on `dt` seconds. A leg planned anew (a stop added,
    /// another destination, on from a stop) is driven on from where the
    /// car is, at the speed it's going; with the trip ended, so is the
    /// drive.
    fn drive_on(&mut self, dt: f64) {
        let (Some(d), Some(n)) = (&mut self.drive, &mut self.nav) else { return };
        let Some(p) = &mut n.route else {
            self.drive = None;
            return;
        };
        if d.leg != p.id {
            d.replan(n.g, &p.route, &p.steps, p.id);
        }
        let v0 = d.speed;
        d.advance(&p.route, dt);
        // What the car draws, as its battery or tank would be metered.
        n.level -= n.car().step(v0, d.speed, dt);
        self.read_fixes(dt);
    }

    /// The car's energy drawn as a real one's fixes say it moves: its speed
    /// from where it's been, smoothed over a couple of seconds.
    fn meter(&mut self, vehicle: Option<([f64; 2], f64)>, now: Instant) {
        let (Some((at, _)), Some(n), None) = (vehicle, &mut self.nav, &self.drive) else {
            self.metered = None;
            return;
        };
        let Some((was, speed, then)) = self.metered else {
            self.metered = Some((at, 0.0, now));
            return;
        };
        let dt = now.saturating_duration_since(then).as_secs_f64();
        if dt < 0.5 {
            return;
        }
        let e7 = |p: [f64; 2]| [(p[0] * 1e7).round() as i32, (p[1] * 1e7).round() as i32];
        let moved = annaiki_route::plan::meters(e7(was), e7(at)) / dt;
        let next = speed + (moved - speed) * (1.0 - (-dt / 2.0).exp());
        n.level -= n.car().step(speed, next, dt.min(5.0));
        self.metered = Some((at, next, now));
    }

    /// At a leg's end, how much the car drew against what was expected.
    fn tally_energy(&mut self) {
        let Some(n) = &self.nav else { return };
        let Some(p) = &n.route else {
            self.leg_energy = None;
            return;
        };
        match self.leg_energy {
            Some((id, ..)) if id == p.id => {}
            _ => self.leg_energy = Some((p.id, n.level, p.energy_left())),
        }
        if let Some((id, began, expected)) = self.leg_energy
            && id == p.id
            && p.arrived()
            && expected > 0.0
        {
            let v = &n.vehicle;
            let drawn = began - n.level;
            let unit = if v.electric() { "kWh" } else { "L" };
            eprintln!(
                "energy: {} drew {:.2} {unit} (expected {:.2}, {:+.0}%), now {:.0}% full",
                p.name,
                v.quantity(drawn),
                v.quantity(expected),
                (drawn / expected - 1.0) * 100.0,
                n.level / v.capacity * 100.0
            );
            self.leg_energy = Some((id, f64::NAN, 0.0));
        }
    }

    /// Whether there's something for the view to follow.
    pub fn can_follow(&self, vehicle: Option<([f64; 2], f64)>) -> bool {
        vehicle.is_some() || self.drive.is_some() || self.nav.as_ref().is_some_and(|n| n.route.is_some())
    }

    /// Move on `dt` seconds, to `now`: easing and held keys, the drives,
    /// what the interface asked for, and the route followed by `vehicle`
    /// (the GPS's position and heading, degrees).
    pub fn advance(&mut self, dt: f64, vehicle: Option<([f64; 2], f64)>, now: Instant) {
        self.controls.animate(&mut self.camera, dt);
        if let (Some((c, along)), Some(index)) = (&mut self.corridor, &self.exits) {
            *along = (*along + dt as f32 * DRIVE_SPEED) % index.length(*c);
            drive_camera(&mut self.camera, index, *c, *along);
        }
        if std::mem::take(&mut self.controls.drive) && self.drive.take().is_none() {
            self.drive_from(0.0);
        }
        if std::mem::take(&mut self.controls.follow) {
            self.following = !self.following;
            if self.following {
                self.controls.target_zoom = None;
                nav_framing(&mut self.camera);
            }
            eprintln!("{}", if self.following { "following the vehicle" } else { "free view" });
        }
        if std::mem::take(&mut self.controls.theme) {
            self.theme_mode = self.theme_mode.next();
            eprintln!("theme {:?}: {:?}", self.theme_mode, self.theme());
        }
        let toward = |v: f32, to: f32, step: f32| if to > v { (v + step).min(to) } else { (v - step).max(to) };
        self.night = toward(self.night, self.theme().look().night, dt as f32 / THEME_FADE);
        let night = ease(self.night);
        if night >= 0.5 + FLIP_PAST {
            self.side = Theme::Night;
        } else if night <= 0.5 - FLIP_PAST {
            self.side = Theme::Day;
        }
        self.flip = toward(self.flip, self.side.look().flip, dt as f32 / FLIP);
        self.iface.look = self.look();
        // The interface's asks: searches, routes, stops, framing.
        let car = self.car(vehicle);
        self.iface.update(&mut self.nav, &mut self.camera, car, &mut self.following, dt);
        if let Some(n) = &mut self.nav {
            // The car, or without one the view's centre standing in.
            let (at, heading) = car.unwrap_or((self.camera.lon_lat(), self.camera.heading().to_degrees()));
            let fix = vehicle.is_some() && self.drive.is_none();
            let to = if fix { self.pending_to.take() } else { None }.or_else(|| self.controls.destination.take().map(nav::Destination::At));
            if let Some(to) = to {
                n.plan_to(at, Some(heading), &to);
            }
            // Followed by the car's fixes, the driven car's as any.
            n.follow(at, heading, fix || self.drive.is_some(), now);
        }
        self.speak(dt);
        let before = self.camera.heading().to_degrees();
        self.drive_on(dt);
        self.meter(vehicle, now);
        self.tally_energy();
        self.follow_car(vehicle, dt);
        if std::env::var_os("ANNAIKI_TRACE_HEADING").is_some() && let (Some(d), Some(n)) = (&self.drive, &self.nav) {
            let view = self.camera.heading().to_degrees();
            let id = n.route.as_ref().map_or(0, |p| p.id);
            eprintln!("trace dt {:.4} view {:.2} turned {:.2} car {:.2} along {:.1} speed {:.1} leg {} route {} following {}", dt, view, ((view - before + 540.0).rem_euclid(360.0) - 180.0), d.heading(), d.along, d.speed, d.leg, id, self.following);
        }
        self.iface.car = self.car(vehicle);
    }

    /// The next step's card, with its lanes once within its advance
    /// distance: what to draw, in buffer px, and a roundabout's signs for
    /// the interface to draw.
    pub fn guidance_panel(&mut self, signs: &Signs) -> (Vec<SignGlyph>, Vec<RectInstance>, Vec<Placed>) {
        let (mut glyphs, mut rects, mut diagrams) = (Vec::new(), Vec::new(), Vec::new());
        self.iface.lettering[1].clear();
        let Some(n) = &self.nav else { return (glyphs, rects, diagrams) };
        if n.route.as_ref().is_some_and(|p| p.arrived()) {
            return (glyphs, rects, diagrams);
        }
        let Some((step, distance)) = n.next_step() else { return (glyphs, rects, diagrams) };
        let camera = &self.camera;
        let gd = panel::Guidance {
            step,
            directions: n.step_directions(step),
            distance,
            conventions: n.conventions(step.vertex),
            lanes: distance <= step.advance.max(150.0),
            latin: [n.latin(&step.name).unwrap_or(""), n.latin(&step.destination).unwrap_or("")],
        };
        let out = &mut self.iface.lettering[1];
        let system = panel::System { fonts: &mut self.iface.fonts, out };
        panel::guidance(signs, &gd, [camera.viewport[0] as f32, camera.viewport[1] as f32], camera.pixel_ratio as f32, &mut glyphs, &mut rects, &mut diagrams, Some(system));
        (glyphs, rects, diagrams)
    }

    /// The exit column: following the route, while it's on freeways,
    /// through whatever junctions it takes, wherever the view is; without
    /// one, along the freeway where the camera is and which way it faces.
    pub fn exit_panel(&mut self, signs: &Signs) -> (Vec<SignGlyph>, Vec<RectInstance>) {
        let (mut glyphs, mut rects) = (Vec::new(), Vec::new());
        self.iface.stops.clear();
        self.iface.lettering[0].clear();
        let camera = &self.camera;
        let ratio = camera.pixel_ratio as f32;
        let viewport = [camera.viewport[0] as f32, camera.viewport[1] as f32];
        // A few more than fit, for those the list leaves out.
        let capacity = panel::capacity(viewport, ratio) + 4;
        let (road, rows) = match &self.nav {
            Some(n) if n.route.as_ref().is_some_and(|p| !p.arrived()) => (n.freeway_here(), n.exits_ahead(capacity)),
            Some(n) if n.route.is_some() => return (glyphs, rects),
            _ => {
                let Some(index) = &mut self.exits else { return (glyphs, rects) };
                let Some((corridor, along)) = index.locate(camera.lon_lat(), camera.heading()) else { return (glyphs, rects) };
                let place = |at| self.nav.as_ref().and_then(|n| n.conventions_near(at));
                (index.concurrent(corridor, along), index.ahead(corridor, along, capacity, place))
            }
        };
        // The road's name, and its romaji.
        let name = match &self.nav {
            Some(n) if n.route.is_some() => n.freeway_name(),
            _ => road.iter().find(|(r, _)| r.kind == annaiki_format::signs::SHIELD_NAMED).map_or("", |(r, _)| r.number.as_str()),
        };
        let latin = self.nav.as_ref().and_then(|n| n.latin(name)).unwrap_or("");
        let out = &mut self.iface.lettering[0];
        let system = panel::System { fonts: &mut self.iface.fonts, out };
        let stops = panel::exit_panel(signs, &road, &rows, [name, latin], viewport, ratio, &mut glyphs, &mut rects, Some(system));
        // A stop on a trip, else a trip there: both need the routing file.
        if self.nav.is_some() {
            self.iface.stops = stops.into_iter().filter_map(|(i, rect)| Some((rect, rows[i].stop_place()?))).collect();
        }
        (glyphs, rects)
    }
}

/// The rectangle a panel's boxes cover, px.
pub fn bounds(rects: &[RectInstance]) -> Option<[f32; 4]> {
    rects.iter().map(|r| r.rect).reduce(|a, b| [a[0].min(b[0]), a[1].min(b[1]), a[2].max(b[2]), a[3].max(b[3])])
}
