//! The interface's place in the viewer: input to it first, what it asks for
//! done (searches off the main thread, routes, stops, the map framing what
//! was found), and it painted over the map each frame.

use crate::camera::Camera;
use crate::input::{Input, TextEvent, TextField};
use crate::nav::{Finder, Nav, Where};
use crate::ui::font::Fonts;
use crate::ui::paint::Painter;
use crate::ui::render::{UiInstance, UiRenderer};
use crate::ui::shell::{Action, AdviceCard, Context, Page, Shell, Trip, VoiceCmd, Waypoint, World};
use crate::style::Look;
use crate::ui::Palette;
use annaiki_format::conventions::Conventions;
use annaiki_search::query::Hit;
use crate::ui::diagram::Placed;
use crate::voice::Voice;
use std::path::PathBuf;

pub struct Interface {
    pub fonts: Fonts,
    /// The exit list's and the guidance card's lettering in the system's
    /// fonts, each laid out with its card.
    pub lettering: [Vec<crate::panel::Lettering>; 2],
    pub shell: Shell,
    voice: Voice,
    finder: Option<Finder>,
    /// Searches done here and now rather than on the search thread (for
    /// screenshots, where nothing waits for answers).
    pub inline: bool,
    /// Where the camera's easing to: centre and zoom.
    fly: Option<Fly>,
    /// Following was paused to show something; resume once it's put away,
    /// at the zoom and tilt it had.
    resume_follow: bool,
    followed: Option<(f64, f64)>,
    /// The conventions where the map is, and where they were looked up.
    conventions: (Conventions, [i32; 2]),
    /// A paste was asked for: the window's to fetch.
    pub paste: bool,
    /// The map area searched in (Web Mercator), held while the sheet's out
    /// so framing what's found doesn't move it.
    area: Option<[f64; 2]>,
    /// The map's been moved by hand since: offer to search there.
    area_moved: bool,
    /// How the map's drawn, for the interface to match.
    pub look: Look,
    /// The camera as this left it, to tell when something else moved it.
    seen: Option<([f64; 2], f64)>,
    /// Without a fix, the car's stand-in (degrees): the view's centre, moved
    /// only by hand while the sheet's out, so framing what's found doesn't
    /// move it.
    origin: Option<[f64; 2]>,
    /// On a trip, the route a place's card proposes, from the car to it.
    proposal: Option<Proposal>,
    /// The left edge of what covers the map's right (the exit list), as
    /// last laid out, buffer px.
    covered_right: Option<f64>,
    /// The car to show on the map: where (degrees) and its heading.
    pub car: Option<([f64; 2], f64)>,
    /// The areas in the exit list a stop can be made at, as last laid out:
    /// where each is drawn (buffer px), and the place it is.
    pub stops: Vec<([f32; 4], Hit)>,
}

/// The route to a place shown on its card: asked for, then planned.
struct Proposal {
    /// The place, as where it is and what it's called.
    place: ([i32; 2], String),
    pending: Option<std::sync::mpsc::Receiver<Option<annaiki_route::plan::Route>>>,
    route: Option<annaiki_route::plan::Route>,
    /// The line to it from where the car is now, degrees.
    line: Vec<[f64; 2]>,
}

/// Where the camera's easing to: a centre (or, following, wherever the
/// car is), a zoom and a tilt.
#[derive(Clone, Copy, Debug)]
struct Fly {
    center: Option<[f64; 2]>,
    zoom: f64,
    pitch: f64,
}

/// Degrees of a point in Web Mercator.
fn lon_lat(m: [f64; 2]) -> [f64; 2] {
    [m[0] * 360.0 - 180.0, (std::f64::consts::PI * (1.0 - 2.0 * m[1])).sinh().atan().to_degrees()]
}

/// Web Mercator, `0..1`, of a point in 1e-7 degrees.
fn mercator(p: [i32; 2]) -> [f64; 2] {
    let (lon, lat) = (p[0] as f64 * 1e-7, (p[1] as f64 * 1e-7).to_radians());
    [(lon + 180.0) / 360.0, 0.5 - (lat.tan() + 1.0 / lat.cos()).ln() / (2.0 * std::f64::consts::PI)]
}

impl Interface {
    pub fn new(nav: Option<&Nav>) -> Self {
        Self::with_state(nav, crate::ui::state_dir())
    }

    /// With what's remembered (recent places) kept in `state`, or nowhere.
    pub fn with_state(nav: Option<&Nav>, state: Option<PathBuf>) -> Self {
        Interface {
            fonts: Fonts::load(),
            lettering: Default::default(),
            shell: Shell::with_state(state),
            voice: Voice::new(),
            finder: nav.and_then(|n| n.finder()),
            inline: false,
            fly: None,
            resume_follow: false,
            followed: None,
            conventions: (Conventions::default(), [i32::MIN, 0]),
            paste: false,
            area: None,
            area_moved: false,
            look: Look::DAY,
            seen: None,
            origin: None,
            proposal: None,
            covered_right: None,
            car: None,
            stops: Vec::new(),
        }
    }

    /// Input, the interface's first; what's left is the map's.
    pub fn input(&mut self, input: &[Input], text: &[TextEvent], scale: f64) -> Vec<Input> {
        let s = scale as f32;
        let ui: Vec<Input> = input
            .iter()
            .map(|&e| match e {
                Input::PointerMove { x, y } => Input::PointerMove { x: x / scale, y: y / scale },
                Input::TouchDown { id, x, y } => Input::TouchDown { id, x: x / scale, y: y / scale },
                Input::TouchMove { id, x, y } => Input::TouchMove { id, x: x / scale, y: y / scale },
                e => e,
            })
            .collect();
        let _ = s;
        let taken = self.shell.input(&ui, text);
        // The map's own, in its units. Moving the map stops any framing in
        // progress.
        let mut out = Vec::with_capacity(input.len());
        for (e, taken) in input.iter().zip(taken) {
            if !taken {
                if matches!(e, Input::Button { pressed: true, .. } | Input::TouchDown { .. } | Input::Scroll { .. } | Input::Pan { .. } | Input::Pinch { .. }) {
                    self.fly = None;
                }
                out.push(*e);
            }
        }
        out
    }

    /// The map area searched in (degrees), while it's held.
    pub fn search_area(&self) -> Option<[f64; 2]> {
        self.area.map(lon_lat)
    }

    /// Whether the map's been moved by hand off the area searched in.
    pub fn area_moved(&self) -> bool {
        self.area_moved
    }

    /// Where the camera's easing to (Web Mercator centre, zoom), if it is.
    pub fn flying_to(&self) -> Option<([f64; 2], f64)> {
        self.fly.and_then(|f| Some((f.center?, f.zoom)))
    }

    /// Whether following was paused to show something, to resume once
    /// it's put away.
    pub fn follow_paused(&self) -> bool {
        self.resume_follow
    }

    /// A frame wanted this many seconds from now (the caret's blink), when
    /// nothing else is moving.
    pub fn redraw_in(&self) -> Option<f64> {
        self.shell.blink_in()
    }

    pub fn animating(&self) -> bool {
        self.shell.animating() || self.fly.is_some()
    }

    /// The focused field in the window's units, for input methods.
    pub fn text_field(&self, scale: f64) -> Option<TextField> {
        self.shell.text_field().map(|f| TextField { cursor: f.cursor.map(|v| v * scale as f32), ..f.clone() })
    }

    /// Carry out what the interface asked for; take what searches and the
    /// voice returned. Returns whether anything changed.
    pub fn update(&mut self, nav: &mut Option<Nav>, camera: &mut Camera, vehicle: Option<([f64; 2], f64)>, following: &mut bool, dt: f64) -> bool {
        let mut changed = false;
        // Moved by hand (not by following, not by framing here)?
        let moved = self.seen.is_some_and(|s| s != (camera.center, camera.zoom));
        if self.area.is_some() && !*following && moved {
            self.area_moved = true;
        }
        if moved || self.origin.is_none() {
            self.origin = Some(camera.lon_lat());
        }
        if !self.shell.is_open() {
            self.area = None;
            self.area_moved = false;
        }
        if let Some(f) = &self.finder {
            for (generation, hits) in f.poll() {
                self.shell.results(generation, hits);
                changed = true;
            }
        }
        for e in self.voice.poll() {
            self.shell.voice(e);
            changed = true;
        }
        let here = vehicle.map(|v| v.0).or(self.origin).unwrap_or_else(|| camera.lon_lat());
        let heading = vehicle.map(|v| v.1);
        for action in self.shell.take_actions() {
            changed = true;
            match action {
                Action::Search { generation, text, context } => {
                    let Some(n) = nav.as_mut() else {
                        self.shell.results(generation, Vec::new());
                        continue;
                    };
                    let at = match context {
                        Context::Route => match n.route_arc() {
                            Some((route, progress)) => Where::Route { route, progress },
                            None => Where::Car { at: here, heading },
                        },
                        Context::Nearby => Where::Car { at: here, heading },
                        Context::MapArea => {
                            let at = match self.area {
                                Some(c) => c,
                                None => {
                                    let c = self.view_center(camera);
                                    self.area = Some(c);
                                    self.area_moved = false;
                                    c
                                }
                            };
                            Where::Point { at: lon_lat(at), car: Some((here, heading)) }
                        }
                    };
                    match (&self.finder, self.inline) {
                        (Some(f), false) => n.ask(f, generation, text, at),
                        _ => {
                            let hits = n.search_now(&text, at);
                            self.shell.results(generation, hits);
                        }
                    }
                }
                Action::Show(points) => {
                    if *following {
                        *following = false;
                        self.resume_follow = true;
                        self.followed = Some((camera.zoom, camera.pitch));
                    }
                    self.frame(camera, &points);
                }
                Action::Go(hit) => {
                    let Some(n) = nav.as_mut() else { continue };
                    if n.go_to(here, heading, &hit) {
                        self.after_planning(n, camera, vehicle, following);
                    } else {
                        self.shell.toast("No route found there");
                    }
                }
                Action::AddStop(hit) => {
                    let Some(n) = nav.as_mut() else { continue };
                    let before = n.trip().map_or(0.0, |t| t.seconds);
                    if n.add_stop(here, heading, &hit) {
                        let after = n.trip().map_or(0.0, |t| t.seconds);
                        self.shell.toast(&format!("Stop added: {} · +{}", hit.name, crate::ui::duration((after - before).max(0.0))));
                        self.after_planning(n, camera, vehicle, following);
                    } else {
                        self.shell.toast("Couldn't route by there");
                    }
                }
                Action::Continue => {
                    if let Some(n) = nav.as_mut() {
                        n.continue_trip(here, heading);
                    }
                }
                Action::EndTrip => {
                    if let Some(n) = nav.as_mut() {
                        n.end();
                    }
                }
                Action::Follow => {
                    *following = true;
                    self.fly = None;
                    crate::nav_framing(camera);
                }
                Action::North => {
                    camera.bearing = 0.0;
                    camera.pitch = 0.0;
                }
                Action::Voice(VoiceCmd::Start) => {
                    let names = nav.as_ref().map(|n| n.names_around(here));
                    self.voice.start("Navigate to an address, a place, or a kind of place nearby.".into(), move || names.map_or_else(Vec::new, |f| f()));
                }
                Action::Voice(VoiceCmd::Stop) => self.voice.finish(),
                Action::Voice(VoiceCmd::Cancel) => self.voice.cancel(),
                Action::Paste => self.paste = true,
                Action::SearchHere => self.area = None,
                Action::MoveStop { from, to } => {
                    let Some(n) = nav.as_mut() else { continue };
                    let mut stops = n.stops();
                    if from < stops.len() && to < stops.len() {
                        let s = stops.remove(from);
                        stops.insert(to, s);
                        if !n.arrange(here, heading, &stops) {
                            self.shell.toast("Couldn't route in that order");
                        }
                    }
                }
                Action::RemoveStop(i) => {
                    let Some(n) = nav.as_mut() else { continue };
                    let mut stops = n.stops();
                    if i < stops.len() {
                        let gone = stops.remove(i);
                        if n.arrange(here, heading, &stops) {
                            self.shell.toast(&format!("Removed {}", gone.name));
                        } else {
                            self.shell.toast("Couldn't route without it");
                        }
                    }
                }
                Action::TakeAdvice => {
                    let Some(n) = nav.as_mut() else { continue };
                    let greener = matches!(n.advice(), Some(crate::advice::Advice::Greener { .. }));
                    let before = n.trip().map_or(0.0, |t| t.seconds);
                    if n.take_advice(here, heading) {
                        let after = n.trip().map_or(0.0, |t| t.seconds);
                        if greener {
                            self.shell.toast("Taking the greener way");
                        } else {
                            self.shell.toast(&format!("Stop added · +{}", crate::ui::duration((after - before).max(0.0))));
                        }
                    } else {
                        self.shell.toast("Couldn't route that way");
                    }
                }
                Action::DismissAdvice => {
                    if let Some(n) = nav.as_mut() {
                        n.dismiss_advice();
                    }
                }
            }
        }
        if let Some(n) = nav.as_mut() {
            n.advise();
        }
        self.propose(nav, camera, here, heading);
        // Put away: back to following, if it was.
        if self.resume_follow && self.shell.sheet_rect.is_none() {
            self.resume_follow = false;
            *following = true;
            // Back in close and tilted as it was, the car followed meanwhile.
            self.fly = self.followed.take().map(|(zoom, pitch)| Fly { center: None, zoom, pitch });
        }
        // Following, the car is where the view is: framing somewhere else
        // is over.
        if *following && self.fly.is_some_and(|f| f.center.is_some()) {
            self.fly = None;
        }
        if let Some(f) = self.fly {
            let k = 1.0 - (-dt / 0.16).exp();
            let world = camera.world_px();
            let mut done = (f.zoom - camera.zoom).abs() < 0.005 && (f.pitch - camera.pitch).abs() < 0.002;
            if let Some(center) = f.center {
                camera.center[0] += (center[0] - camera.center[0]) * k;
                camera.center[1] += (center[1] - camera.center[1]) * k;
                done &= ((center[0] - camera.center[0]) * world).abs() < 0.5 && ((center[1] - camera.center[1]) * world).abs() < 0.5;
            }
            camera.zoom += (f.zoom - camera.zoom) * k;
            camera.pitch += (f.pitch - camera.pitch) * k;
            if done {
                if let Some(c) = f.center {
                    camera.center = c;
                }
                camera.zoom = f.zoom;
                camera.pitch = f.pitch;
                self.fly = None;
            }
            changed = true;
        }
        if !self.shell.is_open() {
            self.origin = None;
        }
        self.seen = Some((camera.center, camera.zoom));
        changed
    }

    /// The route a place's card proposes, while it shows on a trip
    /// (degrees, from the car).
    pub fn proposed(&self) -> Option<&[[f64; 2]]> {
        self.proposal.as_ref().map(|p| p.line.as_slice()).filter(|l| l.len() > 1)
    }

    /// On a trip, with a place's card up: the route there from the car,
    /// planned, and once it is, the map showing all of it.
    fn propose(&mut self, nav: &mut Option<Nav>, camera: &Camera, here: [f64; 2], heading: Option<f64>) {
        let shown = (self.shell.page() == Page::Place && self.shell.navigating()).then(|| self.shell.place()).flatten();
        let Some(h) = shown else {
            self.proposal = None;
            return;
        };
        let place = (h.point, h.name.clone());
        if self.proposal.as_ref().is_none_or(|p| p.place != place) {
            let pending = nav.as_mut().and_then(|n| n.propose(here, heading, h, self.inline));
            self.proposal = Some(Proposal { place, pending, route: None, line: Vec::new() });
        }
        let Some(p) = &mut self.proposal else { return };
        let car = [(here[0] * 1e7).round() as i32, (here[1] * 1e7).round() as i32];
        // From the car as it drives on while the card's up.
        if let Some(route) = &p.route {
            let along = crate::drive::locate(route, car);
            let i = route.along.partition_point(|&a| a <= along);
            p.line = std::iter::once(route.at(along).0).chain(route.line[i..].iter().copied()).map(crate::nav::degrees).collect();
        }
        let Some(Ok(route)) = p.pending.as_ref().map(|r| r.try_recv()) else { return };
        p.pending = None;
        let Some(route) = route else { return };
        p.line = route.line.iter().map(|&c| crate::nav::degrees(c)).collect();
        // All of it, the car and the place too, in the part the sheet leaves.
        let step = (route.line.len() / 64).max(1);
        let mut points: Vec<[i32; 2]> = route.line.iter().step_by(step).copied().collect();
        points.extend(route.line.last().copied());
        points.push(car);
        p.route = Some(route);
        self.frame(camera, &points);
    }

    /// A trip just planned: follow the car, or show the whole route.
    fn after_planning(&mut self, n: &Nav, camera: &mut Camera, vehicle: Option<([f64; 2], f64)>, following: &mut bool) {
        self.resume_follow = false;
        if vehicle.is_some() {
            *following = true;
            self.fly = None;
            crate::nav_framing(camera);
        } else if let Some(p) = &n.route {
            let line = &p.route.line;
            let step = (line.len() / 64).max(1);
            let mut pts: Vec<[i32; 2]> = line.iter().step_by(step).copied().collect();
            if let Some(&last) = line.last() {
                pts.push(last);
            }
            camera.pitch = 0.0;
            self.frame(camera, &pts);
        }
    }

    /// The middle of what the sheet leaves of the map, Web Mercator.
    fn view_center(&self, camera: &Camera) -> [f64; 2] {
        self.target(camera, &[]).0.unwrap_or(camera.center)
    }

    /// Ease the camera to show `points` in the part of the map the sheet
    /// leaves open.
    fn frame(&mut self, camera: &Camera, points: &[[i32; 2]]) {
        let (center, zoom) = self.target(camera, points);
        if let Some(c) = center {
            // Flat, so what's framed is all in view as the frame has it.
            let pitch = if points.is_empty() { camera.pitch } else { 0.0 };
            self.fly = Some(Fly { center: Some(c), zoom, pitch });
        }
    }

    /// Where the camera would show `points` (or, for none, where the free
    /// area's middle is): its centre and zoom.
    fn target(&self, camera: &Camera, points: &[[i32; 2]]) -> (Option<[f64; 2]>, f64) {
        let r = camera.pixel_ratio;
        let [vw, vh] = camera.viewport;
        let left = self.shell.sheet_rect.map_or(16.0, |s| s[2] as f64 + 16.0) * r;
        let right = self.covered_right.map_or(vw, |x| x.min(vw));
        let (fx0, fx1, fy0, fy1) = (left, (right - 16.0 * r).min(vw - 16.0 * r - 64.0 * r), 16.0 * r + 40.0 * r, vh - 16.0 * r - 40.0 * r);
        let (fw, fh) = ((fx1 - fx0).max(100.0), (fy1 - fy0).max(100.0));
        let world0 = camera.world_px() / camera.zoom.exp2();
        let (center, zoom) = if points.is_empty() {
            let world = camera.world_px();
            let (s, c) = camera.bearing.sin_cos();
            let (dx, dy) = ((fx0 + fx1) * 0.5 - vw * 0.5, (fy0 + fy1) * 0.5 - vh * 0.5);
            return (Some([camera.center[0] + (c * dx + s * dy) / world, camera.center[1] + (-s * dx + c * dy) / world]), camera.zoom);
        } else {
            // Bounds as the screen has them, the map turned.
            let (s, c) = camera.bearing.sin_cos();
            let m: Vec<[f64; 2]> = points.iter().map(|&p| mercator(p)).map(|p| [c * p[0] - s * p[1], s * p[0] + c * p[1]]).collect();
            let lo = m.iter().fold([f64::MAX; 2], |a, p| [a[0].min(p[0]), a[1].min(p[1])]);
            let hi = m.iter().fold([f64::MIN; 2], |a, p| [a[0].max(p[0]), a[1].max(p[1])]);
            let (bw, bh) = ((hi[0] - lo[0]).max(1e-9), (hi[1] - lo[1]).max(1e-9));
            let fit = (fw * 0.85 / (bw * world0)).min(fh * 0.85 / (bh * world0)).log2();
            let zoom = if points.len() == 1 { camera.zoom.clamp(14.5, 17.0) } else { fit.clamp(3.0, 16.5) };
            let (u, v) = ((lo[0] + hi[0]) * 0.5, (lo[1] + hi[1]) * 0.5);
            ([c * u + s * v, -s * u + c * v], zoom)
        };
        // The free area's middle, not the screen's, over the points.
        let world = world0 * zoom.exp2();
        let (s, c) = camera.bearing.sin_cos();
        let (dx, dy) = ((fx0 + fx1) * 0.5 - vw * 0.5, (fy0 + fy1) * 0.5 - vh * 0.5);
        (Some([center[0] - (c * dx + s * dy) / world, center[1] - (-s * dx + c * dy) / world]), zoom)
    }

    /// Paint the interface into `renderer` for this frame's slot.
    #[allow(clippy::too_many_arguments)]
    pub fn paint(
        &mut self,
        renderer: &mut UiRenderer,
        slot: usize,
        camera: &Camera,
        nav: Option<&Nav>,
        following: bool,
        can_follow: bool,
        guidance_bottom: f32,
        occluded: &[[f32; 4]],
        diagrams: &[Placed],
        time: f64,
        dt: f32,
    ) {
        let out = self.layout(camera, nav, following, can_follow, guidance_bottom, occluded, diagrams, time, dt, None);
        renderer.set(slot, &out, &mut self.fonts.atlas);
        self.fonts.end_frame();
    }

    /// Lay the interface out for a frame: what to draw, in buffer px, the
    /// guidance's `diagrams` under it. With `texts`, also each piece of text
    /// drawn and where (logical px).
    #[allow(clippy::too_many_arguments)]
    pub fn layout(
        &mut self,
        camera: &Camera,
        nav: Option<&Nav>,
        following: bool,
        can_follow: bool,
        guidance_bottom: f32,
        occluded: &[[f32; 4]],
        diagrams: &[Placed],
        time: f64,
        dt: f32,
        texts: Option<&mut Vec<(String, [f32; 3])>>,
    ) -> Vec<UiInstance> {
        let r = camera.pixel_ratio;
        // The conventions where the map is: its nearest road's, or the
        // country's of its nearest town.
        let c = mercator_to_e7(camera.lon_lat());
        let moved = |i: usize| (c[i] as i64 - self.conventions.1[i] as i64).abs() > 200_000;
        if moved(0) || moved(1) {
            if let Some(found) = nav.and_then(|n| n.conventions_near(c)) {
                self.conventions.0 = found;
            }
            self.conventions.1 = c;
        }
        self.covered_right = occluded.iter().filter(|o| o[0] as f64 > camera.viewport[0] * 0.5).map(|o| o[0] as f64).reduce(f64::min);
        let trip = nav.and_then(|n| n.trip()).map(|t| Trip {
            seconds: t.seconds,
            meters: t.meters,
            destination: t.destination,
            stops: t.stops,
            arriving: t.arriving,
            arriving_at: t.arriving_at,
            waypoints: t.waypoints.into_iter().map(|w| Waypoint { name: w.name, seconds: w.seconds, meters: w.meters, level: w.level, refuel: w.refuel.map(|r| r.0) }).collect(),
        });
        let tank = nav.map(|n| {
            let v = &n.vehicle;
            crate::ui::Tank { electric: v.electric(), capacity: v.capacity, level: n.level, reserve: v.reserve, unit: if v.electric() { 3.6e6 } else { v.fuel_energy } }
        });
        let advice = nav.and_then(|n| Some(advice_card(n.advice()?, tank.as_ref()?, &self.conventions.0)));
        let cam = *camera;
        let project = move |p: [i32; 2]| -> Option<[f32; 2]> {
            let m = mercator(p);
            let world = cam.world_px();
            let s = cam.project([(m[0] - cam.center[0]) * world, (m[1] - cam.center[1]) * world]);
            (s[0].is_finite() && s[1].is_finite()).then(|| [(s[0] / r) as f32, (s[1] / r) as f32])
        };
        let world = World {
            viewport: [(camera.viewport[0] / r) as f32, (camera.viewport[1] / r) as f32],
            trip,
            guidance_bottom: guidance_bottom / r as f32,
            bearing: camera.bearing,
            following,
            can_follow,
            conventions: self.conventions.0,
            project: &project,
            searchable: nav.is_some_and(|n| n.search.is_some()),
            area_moved: self.area_moved,
            time,
            occluded: occluded.iter().map(|o| o.map(|v| v / r as f32)).collect(),
            tank,
            advice,
        };
        let mut p = Painter::new(&mut self.fonts, [camera.viewport[0] as f32, camera.viewport[1] as f32], r as f32);
        p.texts = texts.is_some().then(Vec::new);
        p.pal = Palette::at(self.look);
        if let Some((ll, heading)) = self.car {
            let (fill, rim) = (p.pal.accent, p.pal.on_accent);
            crate::ui::ownship::paint(&mut p, camera, ll, heading, fill, rim);
        }
        for d in diagrams {
            p.diagram(d.rect.map(|v| v / r as f32), &d.sign);
        }
        let light = p.pal.sign_light;
        for l in self.lettering.iter().flatten() {
            let run = p.shape(&l.text, l.size / r as f32, crate::ui::font::Weight::Bold);
            p.run(&run, l.pen[0] / r as f32, l.pen[1] / r as f32, crate::ui::paint::lit(crate::ui::paint::rgba(l.color), light));
        }
        self.shell.set_stops(self.stops.iter().map(|(rect, h)| (rect.map(|v| v / r as f32), h.clone())).collect());
        self.shell.paint(&mut p, &world, dt);
        if let (Some(out), Some(drawn)) = (texts, p.texts.take()) {
            *out = drawn;
        }
        std::mem::take(&mut p.out)
    }
}

/// What advice's card says.
fn advice_card(a: &crate::advice::Advice, tank: &crate::ui::Tank, c: &Conventions) -> AdviceCard {
    use crate::advice::{Advice, Why};
    use crate::ui::duration;
    let gallons = c.distances == annaiki_format::conventions::Distances::Imperial;
    match a {
        Advice::Greener { saves, share, slower, .. } => {
            let time = if *slower > 30.0 {
                format!("{} longer", duration(*slower))
            } else if *slower < -30.0 {
                format!("{} sooner", duration(-slower))
            } else {
                "about as quick".to_owned()
            };
            AdviceCard {
                icon: crate::ui::icons::Icon::Leaf,
                color: 0x2E9E5BFF,
                title: "A greener way".into(),
                detail: format!("Uses {} less ({:.0}%), {time}.", tank.quantity_text(*saves, gallons), share * 100.0),
                action: "Take it",
                place: None,
            }
        }
        Advice::Refuel { hit, why, arrive, adds, .. } => {
            let key = if tank.electric { "charging" } else { "fuel" };
            let (verb, with) = if tank.electric { ("Charge", " with charging") } else { ("Fill up", "") };
            let reason = match why {
                Why::Low(to) => format!("Otherwise you'd fall under {:.0}% before {to}.", tank.reserve * 100.0),
                Why::Long => "A break on a long drive.".to_owned(),
            };
            AdviceCard {
                icon: tank.icon(),
                color: crate::ui::category_look(key).2,
                title: format!("{verb} at {}", hit.name),
                detail: format!("{reason}\nArrive with {}; adds {}{with}.", tank.share_text(*arrive), duration(*adds)),
                action: "Add stop",
                place: Some(hit.clone()),
            }
        }
    }
}

fn mercator_to_e7(ll: [f64; 2]) -> [i32; 2] {
    [(ll[0] * 1e7) as i32, (ll[1] * 1e7) as i32]
}

