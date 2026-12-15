//! The viewer's [`App`] run a frame at a time on a simulated clock, with
//! input, GPS fixes and voice injected and the interface's text read back.

use crate::fixture::Fixture;
use crate::keys::{self, key_for};
use crate::map::{heading, meters};
use annaiki::app::{self, App};
use annaiki::camera::Camera;
use annaiki::exits::ExitIndex;
use annaiki::input::{Input, TextEvent};
use annaiki::interface::Interface;
use annaiki::signs::Signs;
use annaiki::ui::shell::{Id, Shell, VoiceEvent};
use std::path::PathBuf;
use std::time::{Duration, Instant};

#[derive(Clone, Copy, Debug)]
pub struct Options {
    /// Where the view starts, degrees.
    pub at: [f64; 2],
    pub zoom: f64,
    /// The window, surface px.
    pub size: [f64; 2],
    /// Buffer px per surface px (a HiDPI output), and the content scale
    /// on top (`--scale`).
    pub window_ratio: f64,
    pub scale: f64,
    /// Searches answered in the frame, not on the search thread.
    pub inline: bool,
    /// Seconds a frame.
    pub dt: f64,
}

impl Default for Options {
    fn default() -> Self {
        Options { at: crate::map::Map::ORIGIN, zoom: 15.0, size: [1280.0, 800.0], window_ratio: 1.0, scale: 1.0, inline: true, dt: 1.0 / 30.0 }
    }
}

pub struct Sim {
    pub app: App,
    /// Simulated seconds since the start.
    pub t: f64,
    start: Instant,
    pub opts: Options,
    /// The GPS fix: position and heading, degrees.
    pub gps: Option<([f64; 2], f64)>,
    input: Vec<Input>,
    text: Vec<TextEvent>,
    /// The interface's text in the last frame: each run, its pen and
    /// width (logical px).
    pub drawn: Vec<(String, [f32; 3])>,
    pub signs: Option<Signs>,
    /// The guidance card's foot (buffer px from the top; 0 for none) and
    /// the exit list's rectangle, as last drawn.
    pub guidance_bottom: f32,
    pub exit_rect: Option<[f32; 4]>,
    /// A roundabout's signs on the guidance card, as last drawn.
    pub diagrams: Vec<annaiki::ui::diagram::Placed>,
    /// How many glyphs and boxes the guidance card and the exit list had.
    pub guidance_parts: (usize, usize),
    pub exit_parts: (usize, usize),
    /// The state directory (recent places).
    pub state: PathBuf,
}

impl Sim {
    pub fn new(fix: &Fixture, at: [f64; 2]) -> Self {
        Self::with(fix, Options { at, ..Default::default() })
    }

    pub fn with(fix: &Fixture, opts: Options) -> Self {
        let state = fix.dir.join(format!("state-{}", std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).unwrap().as_nanos()));
        Self::with_state(fix, opts, state)
    }

    /// With the state directory `state`.
    pub fn with_state(fix: &Fixture, opts: Options, state: PathBuf) -> Self {
        Self::open(&fix.akr, fix.akt.as_deref(), opts, state)
    }

    /// On a routing file, the search file beside it, and optionally a tile
    /// archive.
    pub fn open(akr: &std::path::Path, akt: Option<&std::path::Path>, opts: Options, state: PathBuf) -> Self {
        let mut nav = annaiki::nav::Nav::open(akr).expect("open routing file");
        nav.inline = opts.inline;
        let mut iface = Interface::with_state(Some(&nav), Some(state.clone()));
        iface.inline = opts.inline;
        let ratio = opts.window_ratio * opts.scale;
        let viewport = [opts.size[0] * opts.window_ratio, opts.size[1] * opts.window_ratio];
        let mut camera = Camera::from_lon_lat(opts.at[0], opts.at[1], opts.zoom, viewport);
        camera.pixel_ratio = ratio;
        let mut app = App::new(camera, Some(nav), iface);
        app.scale = opts.scale;
        let archive = akt.map(|p| {
            let file = std::fs::File::open(p).expect("open archive");
            let map: &'static memmap2::Mmap = Box::leak(Box::new(unsafe { memmap2::Mmap::map(&file) }.expect("map archive")));
            annaiki_format::archive::Archive::new(map).expect("tile archive")
        });
        let signs = archive.as_ref().map(Signs::load);
        app.exits = archive.as_ref().map(ExitIndex::load);
        let mut sim = Sim {
            app,
            t: 0.0,
            start: Instant::now(),
            opts,
            gps: None,
            input: Vec::new(),
            text: Vec::new(),
            drawn: Vec::new(),
            signs,
            guidance_bottom: 0.0,
            exit_rect: None,
            guidance_parts: (0, 0),
            diagrams: Vec::new(),
            exit_parts: (0, 0),
            state,
        };
        sim.frame();
        sim
    }

    pub fn now(&self) -> Instant {
        self.start + Duration::from_secs_f64(self.t)
    }

    pub fn shell(&self) -> &Shell {
        &self.app.iface.shell
    }

    pub fn nav(&self) -> &annaiki::nav::Nav {
        self.app.nav.as_ref().unwrap()
    }

    pub fn nav_mut(&mut self) -> &mut annaiki::nav::Nav {
        self.app.nav.as_mut().unwrap()
    }

    /// One frame of `opts.dt`.
    pub fn frame(&mut self) {
        self.step(self.opts.dt);
    }

    /// One frame of `dt` seconds.
    pub fn step(&mut self, dt: f64) {
        let input = std::mem::take(&mut self.input);
        let text = std::mem::take(&mut self.text);
        self.app.input(&input, &text, self.opts.window_ratio);
        self.t += dt;
        let now = self.now();
        self.app.advance(dt, self.gps, now);
        if let Some(signs) = &self.signs {
            let (g, r) = self.app.exit_panel(signs);
            self.exit_parts = (g.len(), r.len());
            self.exit_rect = app::bounds(&r);
            let (g, r, d) = self.app.guidance_panel(signs);
            self.guidance_parts = (g.len(), r.len());
            self.guidance_bottom = r.iter().map(|r| r.rect[3]).fold(0.0, f32::max);
            self.diagrams = d;
        }
        let a = &mut self.app;
        let (following, can_follow) = (a.following, a.can_follow(self.gps));
        let occluded: Vec<[f32; 4]> = self.exit_rect.into_iter().collect();
        let mut drawn = Vec::new();
        a.iface.layout(&a.camera, a.nav.as_ref(), following, can_follow, self.guidance_bottom, &occluded, &self.diagrams, self.t, dt as f32, Some(&mut drawn));
        a.iface.fonts.end_frame();
        self.drawn = drawn;
    }

    /// Frames for `seconds`.
    pub fn run(&mut self, seconds: f64) {
        let n = (seconds / self.opts.dt).ceil().max(1.0) as usize;
        for _ in 0..n {
            self.frame();
        }
    }

    /// Frames until `done` says so, for at most `seconds`; whether it did.
    pub fn until(&mut self, seconds: f64, mut done: impl FnMut(&Sim) -> bool) -> bool {
        let end = self.t + seconds;
        while self.t < end {
            if done(self) {
                return true;
            }
            self.frame();
        }
        done(self)
    }

    /// Long enough for the sheet to ease, searches to come back and the
    /// map to fly to what they found.
    pub fn settle(&mut self) {
        // Searches on the search thread take real time.
        if !self.opts.inline {
            let t = Instant::now();
            while self.shell().waiting() && t.elapsed() < Duration::from_secs(10) {
                self.frame();
                std::thread::sleep(Duration::from_millis(2));
            }
        }
        self.run(1.5);
    }

    // Input, as the window reports it (surface px).

    pub fn send(&mut self, e: Input) {
        self.input.push(e);
    }

    pub fn send_text(&mut self, t: TextEvent) {
        self.text.push(t);
    }

    fn mods(&mut self, ctrl: bool, shift: bool) {
        self.send(Input::Modifiers { ctrl, shift, alt: false, logo: false });
    }

    /// A key pressed and let go, in a frame.
    pub fn key(&mut self, key: u32) {
        self.send(Input::Key { key, pressed: true });
        self.send(Input::Key { key, pressed: false });
        self.frame();
    }

    /// A key with Control held.
    pub fn ctrl(&mut self, key: u32) {
        self.mods(true, false);
        self.send(Input::Key { key, pressed: true });
        self.send(Input::Key { key, pressed: false });
        self.mods(false, false);
        self.frame();
    }

    /// A key held for `seconds`.
    pub fn hold(&mut self, key: u32, seconds: f64) {
        self.send(Input::Key { key, pressed: true });
        self.run(seconds);
        self.send(Input::Key { key, pressed: false });
        self.frame();
    }

    /// Typed on a keyboard, a frame a key: each key's press and the text
    /// it types come together, as from the compositor.
    pub fn type_keys(&mut self, s: &str) {
        for c in s.chars() {
            let (key, shift) = key_for(c).unwrap_or((0, false));
            if shift {
                self.mods(false, true);
            }
            self.send(Input::Key { key, pressed: true });
            self.send_text(TextEvent::Commit(c.to_string()));
            self.send(Input::Key { key, pressed: false });
            if shift {
                self.mods(false, false);
            }
            self.frame();
        }
    }

    /// Text committed whole, as by an input method or an on-screen
    /// keyboard, with no key.
    pub fn commit(&mut self, s: &str) {
        self.send_text(TextEvent::Commit(s.to_owned()));
        self.frame();
    }

    /// An input method's update: delete around the caret, commit, compose.
    pub fn ime(&mut self, delete: (u32, u32), commit: &str, preedit: Option<(&str, Option<(usize, usize)>)>) {
        self.send_text(TextEvent::Ime { delete, commit: commit.to_owned(), preedit: preedit.map(|(p, c)| (p.to_owned(), c)) });
        self.frame();
    }

    /// The clipboard's text arriving for a paste.
    pub fn paste(&mut self, s: &str) {
        self.send_text(TextEvent::Paste(s.to_owned()));
        self.frame();
    }

    /// Surface px of a point in the interface's logical px.
    fn surface(&self, p: [f32; 2]) -> [f64; 2] {
        [p[0] as f64 * self.opts.scale, p[1] as f64 * self.opts.scale]
    }

    /// A click at a point (interface logical px).
    pub fn click_at(&mut self, p: [f32; 2]) {
        let [x, y] = self.surface(p);
        self.send(Input::PointerMove { x, y });
        self.send(Input::Button { button: keys::BTN_LEFT, pressed: true });
        self.send(Input::Button { button: keys::BTN_LEFT, pressed: false });
        self.frame();
    }

    /// Where something that can be pressed is, its middle; panics if it
    /// isn't showing.
    pub fn center_of(&self, id: Id) -> [f32; 2] {
        let r = self.shell().region(id).unwrap_or_else(|| panic!("{id:?} isn't showing; on screen: {:?}", self.lines()));
        [(r[0] + r[2]) * 0.5, (r[1] + r[3]) * 0.5]
    }

    /// Whether something that can be pressed is showing.
    pub fn showing(&self, id: Id) -> bool {
        self.shell().region(id).is_some()
    }

    /// Click on something that can be pressed.
    pub fn click(&mut self, id: Id) {
        let c = self.center_of(id);
        self.click_at(c);
    }

    /// A tap on something that can be pressed.
    pub fn tap(&mut self, id: Id) {
        let [x, y] = self.surface(self.center_of(id));
        self.send(Input::TouchDown { id: 1, x, y });
        self.frame();
        self.send(Input::TouchUp { id: 1 });
        self.frame();
    }

    /// The mouse dragged over the map from `a` to `b` (logical px), in
    /// `steps` frames.
    pub fn drag(&mut self, a: [f32; 2], b: [f32; 2], steps: usize) {
        let (a, b) = (self.surface(a), self.surface(b));
        self.send(Input::PointerMove { x: a[0], y: a[1] });
        self.send(Input::Button { button: keys::BTN_LEFT, pressed: true });
        self.frame();
        for k in 1..=steps {
            let t = k as f64 / steps as f64;
            self.send(Input::PointerMove { x: a[0] + (b[0] - a[0]) * t, y: a[1] + (b[1] - a[1]) * t });
            self.frame();
        }
        self.send(Input::Button { button: keys::BTN_LEFT, pressed: false });
        self.frame();
    }

    /// The mouse wheel at `p`, `dy` steps (positive: towards the user).
    pub fn wheel(&mut self, p: [f32; 2], dy: f64) {
        let [x, y] = self.surface(p);
        self.send(Input::PointerMove { x, y });
        self.send(Input::Scroll { dy });
        self.frame();
    }

    /// A voice event, as the recognizer sends it.
    pub fn voice(&mut self, e: VoiceEvent) {
        self.app.iface.shell.voice(e);
        self.frame();
    }

    /// A spoken phrase, recognized.
    pub fn say(&mut self, said: &str) {
        self.voice(VoiceEvent::Listening);
        self.voice(VoiceEvent::Recognizing);
        self.voice(VoiceEvent::Heard(said.to_owned()));
    }

    // What's on screen.

    /// The interface's text, a line per baseline, top to bottom; runs
    /// that touch are joined, others set apart by two spaces.
    pub fn lines(&self) -> Vec<String> {
        let mut runs: Vec<&(String, [f32; 3])> = self.drawn.iter().collect();
        runs.sort_by(|a, b| a.1[1].total_cmp(&b.1[1]).then(a.1[0].total_cmp(&b.1[0])));
        let mut lines: Vec<(f32, f32, String)> = Vec::new();
        for (text, [x, y, w]) in runs {
            match lines.last_mut() {
                Some((ly, end, line)) if (*ly - y).abs() < 1.0 => {
                    if *x - *end > 1.0 {
                        line.push_str("  ");
                    }
                    line.push_str(text);
                    *end = x + w;
                }
                _ => lines.push((*y, x + w, text.clone())),
            }
        }
        lines.into_iter().map(|l| l.2).collect()
    }

    /// Whether any line on screen has this in it.
    pub fn sees(&self, text: &str) -> bool {
        self.lines().iter().any(|l| l.contains(text))
    }

    /// The trip under way.
    pub fn trip(&self) -> Option<annaiki::nav::TripSummary> {
        self.nav().trip()
    }

    // The vehicle.

    /// A fix at `at` heading `heading` degrees.
    pub fn fix(&mut self, at: [f64; 2], heading: f64) {
        self.gps = Some((at, heading));
    }

    pub fn lose_fix(&mut self) {
        self.gps = None;
    }

    /// Stand still for `seconds`, the fix kept.
    pub fn wait(&mut self, seconds: f64) {
        self.run(seconds);
    }

    /// Drives along the route at `speed` m/s for `meters` or to the leg's
    /// end, a fix a frame; returns the metres driven.
    pub fn drive(&mut self, meters: f64, speed: f64) -> f64 {
        let mut driven = 0.0;
        while driven < meters {
            let Some(p) = self.nav().route.as_ref() else { break };
            if p.arrived() {
                break;
            }
            let step = (speed * self.opts.dt).min(meters - driven);
            let along = p.progress + step;
            let Some((at, h)) = self.nav().position(along, 8.0) else { break };
            self.gps = Some((at, h));
            self.frame();
            driven += step;
        }
        driven
    }

    /// Drive the route to the end of the leg.
    pub fn drive_to_end(&mut self, speed: f64) -> f64 {
        self.drive(f64::INFINITY, speed)
    }

    /// Drives through `path` at `speed` m/s, regardless of the route.
    pub fn drive_path(&mut self, path: &[[f64; 2]], speed: f64) {
        for w in path.windows(2) {
            let (a, b) = (w[0], w[1]);
            let (len, h) = (meters(a, b), heading(a, b));
            let n = (len / (speed * self.opts.dt)).ceil().max(1.0) as usize;
            for k in 1..=n {
                let t = k as f64 / n as f64;
                self.gps = Some(([a[0] + (b[0] - a[0]) * t, a[1] + (b[1] - a[1]) * t], h));
                self.frame();
            }
        }
    }

    /// The camera's centre, degrees.
    /// How far `ll` shows from where the followed view puts the car,
    /// logical px.
    pub fn off_follow(&self, ll: [f64; 2]) -> f32 {
        let Some(p) = self.on_screen(ll) else { return f32::INFINITY };
        let c = &self.app.camera;
        let r = c.pixel_ratio as f32;
        let at = [c.viewport[0] as f32 * 0.5 / r, (c.viewport[1] * 0.5 + self.app.follow_below()) as f32 / r];
        (p[0] - at[0]).hypot(p[1] - at[1])
    }

    pub fn view_center(&self) -> [f64; 2] {
        self.app.camera.lon_lat()
    }

    /// Where a map position shows on screen (logical px), if in front.
    pub fn on_screen(&self, ll: [f64; 2]) -> Option<[f32; 2]> {
        let c = &self.app.camera;
        let lat = ll[1].to_radians();
        let m = [(ll[0] + 180.0) / 360.0, 0.5 - (lat.tan() + 1.0 / lat.cos()).ln() / (2.0 * std::f64::consts::PI)];
        let world = c.world_px();
        let s = c.project([(m[0] - c.center[0]) * world, (m[1] - c.center[1]) * world]);
        let r = c.pixel_ratio;
        (s[0].is_finite() && s[1].is_finite()).then(|| [(s[0] / r) as f32, (s[1] / r) as f32])
    }

    /// The interface's size, logical px.
    pub fn viewport(&self) -> [f32; 2] {
        let c = &self.app.camera;
        [(c.viewport[0] / c.pixel_ratio) as f32, (c.viewport[1] / c.pixel_ratio) as f32]
    }
}

/// A frame of a simulated drive: the car as it is, and as its receiver's
/// sentences, read back, put it.
#[derive(Clone, Copy, Debug)]
pub struct Moment {
    pub t: f64,
    pub along: f64,
    pub speed: f64,
    /// Degrees; and its heading, degrees.
    pub at: [f64; 2],
    pub heading: f64,
    /// 1/m, right positive.
    pub curvature: f64,
    /// Metres right of the route's line it means to be.
    pub offset: f64,
    pub shown: Option<([f64; 2], f64)>,
}

impl Sim {
    /// The car driving the route, as it is now.
    pub fn moment(&self) -> Option<Moment> {
        let d = self.app.drive.as_ref()?;
        let (at, heading) = d.position();
        Some(Moment { t: self.t, along: d.along, speed: d.speed, at, heading, curvature: d.curvature(), offset: d.offset(), shown: self.app.car(None) })
    }
}

/// The most of each of a drive's measures: sideways pull, acceleration
/// and braking (m/s², over tenths of a second), jerk (m/s³), turning
/// (degrees a second), and the fixes read back's distance from the car
/// (m), with where along each was.
#[derive(Clone, Copy, Debug, Default)]
pub struct Worst {
    pub pull: (f64, f64),
    pub acceleration: (f64, f64),
    pub braking: (f64, f64),
    pub jerk: (f64, f64),
    pub turning: (f64, f64),
    pub fix: (f64, f64),
}

/// The most of each measure over `moments`, a frame each (of equal times).
pub fn worst(moments: &[Moment]) -> Worst {
    let mut w = Worst::default();
    let more = |m: &mut (f64, f64), v: f64, at: f64| {
        if v > m.0 {
            *m = (v, at);
        }
    };
    let n = moments.windows(2).find(|p| p[1].t > p[0].t).map_or(1, |p| ((0.1 / (p[1].t - p[0].t)).round() as usize).max(1));
    for m in moments {
        more(&mut w.pull, m.speed * m.speed * m.curvature.abs(), m.along);
        if let Some(s) = m.shown {
            more(&mut w.fix, meters(s.0, m.at), m.along);
        }
    }
    let tenths: Vec<&[Moment]> = moments.windows(n + 1).step_by(n).collect();
    let rate = |p: &[Moment]| (p[n].speed - p[0].speed) / (p[n].t - p[0].t);
    for (i, p) in tenths.iter().enumerate() {
        let (a, dt) = (rate(p), p[n].t - p[0].t);
        if dt <= 0.0 {
            continue;
        }
        more(&mut w.acceleration, a, p[0].along);
        more(&mut w.braking, -a, p[0].along);
        let turned = ((p[n].heading - p[0].heading + 540.0).rem_euclid(360.0) - 180.0).abs() / dt;
        more(&mut w.turning, turned, p[0].along);
        if let Some(q) = tenths.get(i + 1) {
            more(&mut w.jerk, ((rate(q) - a) / dt).abs(), p[0].along);
        }
    }
    w
}
