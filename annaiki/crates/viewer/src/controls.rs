//! Pointer, touch and key input → camera changes, and the map's key
//! commands.

use crate::camera::{self, Camera};
use crate::input::Input;

/// As far out as the view goes: a continent across a screen.
pub const MIN_ZOOM: f64 = 1.0;

/// Pointer and touch gestures → camera changes.
#[derive(Default)]
pub struct Controls {
    pub pointer: [f64; 2],
    pub panning: bool,
    pub rotating: bool,
    pub keys: std::collections::HashSet<u32>,
    pub touches: Vec<(i32, [f64; 2])>,
    /// What two fingers on the screen are doing, once it's clear.
    pub two: TwoFingers,
    pub target_zoom: Option<f64>,
    pub zoom_anchor: Option<[f64; 2]>,
    pub quit: bool,
    /// Where `G` was pressed: route there.
    pub destination: Option<[f64; 2]>,
    /// `D` was pressed: drive the route from its start, or stop driving.
    pub drive: bool,
    /// `F` was pressed: follow the vehicle, or stop.
    pub follow: bool,
    /// `N` was pressed: the next theme mode.
    pub theme: bool,
}

pub const KEY_ESC: u32 = 1;
pub const KEY_MINUS: u32 = 12;
pub const KEY_EQUAL: u32 = 13;
pub const KEY_Q: u32 = 16;
pub const KEY_W: u32 = 17;
pub const KEY_E: u32 = 18;
pub const KEY_D: u32 = 32;
pub const KEY_F: u32 = 33;
pub const KEY_G: u32 = 34;
pub const KEY_N: u32 = 49;
pub const KEY_R: u32 = 19;
pub const KEY_S: u32 = 31;
pub const KEY_UP: u32 = 103;
pub const KEY_LEFT: u32 = 105;
pub const KEY_RIGHT: u32 = 106;
pub const KEY_DOWN: u32 = 108;
pub const BTN_LEFT: u32 = 0x110;
pub const BTN_RIGHT: u32 = 0x111;
pub const BTN_MIDDLE: u32 = 0x112;

/// Move the camera so the map point under `from` ends up under `to`.
fn drag(camera: &mut Camera, from: [f64; 2], to: [f64; 2]) {
    if let (Some(a), Some(b)) = (camera.unproject(from[0], from[1]), camera.unproject(to[0], to[1])) {
        let world = camera.world_px();
        camera.center[0] += (a[0] - b[0]) / world;
        camera.center[1] += (a[1] - b[1]) / world;
    }
}

/// Turn the view by `angle` radians (clockwise) keeping the map point under
/// `anchor` fixed on screen.
fn rotate_about(camera: &mut Camera, angle: f64, anchor: [f64; 2]) {
    let before = camera.unproject(anchor[0], anchor[1]);
    camera.bearing += angle;
    if let (Some(b), Some(a)) = (before, camera.unproject(anchor[0], anchor[1])) {
        let world = camera.world_px();
        camera.center[0] += (b[0] - a[0]) / world;
        camera.center[1] += (b[1] - a[1]) / world;
    }
}

/// A two-finger touch, decided by how the fingers first move: together and
/// up or down, it tilts the view (as Maps does); otherwise it pans, pinches
/// and turns at once, about the point between them.
#[derive(Clone, Copy, Debug, Default)]
pub enum TwoFingers {
    #[default]
    Idle,
    /// Where the two fingers started, waiting to see what they do.
    Deciding([[f64; 2]; 2]),
    Transform,
    Tilt,
}

/// Fingers move this far (logical px) before a two-finger gesture is told.
const DECIDE_PX: f64 = 10.0;

/// Zoom by `dz` keeping the map point under `anchor` fixed on screen.
fn zoom_about(camera: &mut Camera, dz: f64, anchor: [f64; 2]) {
    let before = camera.unproject(anchor[0], anchor[1]);
    let world = camera.world_px();
    camera.zoom = (camera.zoom + dz).clamp(MIN_ZOOM, 20.0);
    if let (Some(b), Some(a)) = (before, camera.unproject(anchor[0], anchor[1])) {
        let world2 = camera.world_px();
        camera.center[0] += b[0] / world - a[0] / world2;
        camera.center[1] += b[1] / world - a[1] / world2;
    }
}

impl Controls {
    /// A finger came or went: the first two start a gesture afresh.
    fn restart_two(&mut self) {
        self.two = if self.touches.len() >= 2 { TwoFingers::Deciding([self.touches[0].1, self.touches[1].1]) } else { TwoFingers::Idle };
    }

    /// Finger `i` of two moved, `from` → `to`, the other at `other`.
    fn two_fingers(&mut self, camera: &mut Camera, i: usize, from: [f64; 2], to: [f64; 2], other: [f64; 2], r: f64) {
        let dist = |a: [f64; 2], b: [f64; 2]| (a[0] - b[0]).hypot(a[1] - b[1]);
        if let TwoFingers::Deciding(start) = self.two {
            // Each finger's way since the start.
            let (a, b) = ([to[0] - start[i][0], to[1] - start[i][1]], [other[0] - start[1 - i][0], other[1] - start[1 - i][1]]);
            let moved = a[0].hypot(a[1]).max(b[0].hypot(b[1]));
            if moved < DECIDE_PX * r {
                return;
            }
            let vertical = |d: [f64; 2]| d[1].abs() > 2.0 * d[0].abs() && d[1].abs() > 0.4 * DECIDE_PX * r;
            let spread = (dist(to, other) / dist(start[0], start[1]).max(1.0) - 1.0).abs();
            self.two = if vertical(a) && vertical(b) && a[1].signum() == b[1].signum() && spread < 0.15 {
                TwoFingers::Tilt
            } else {
                TwoFingers::Transform
            };
            // Catch up on the movement so far, as though the fingers had
            // just moved from where they started, so the map stays under
            // them.
            let (from, other_from) = (start[i], start[1 - i]);
            self.apply_two(camera, from, other_from, to, other, r);
            return;
        }
        self.apply_two(camera, from, other, to, other, r);
    }

    /// Move the view as fingers did from (`a0`, `b0`) to (`a1`, `b1`).
    fn apply_two(&mut self, camera: &mut Camera, a0: [f64; 2], b0: [f64; 2], a1: [f64; 2], b1: [f64; 2], r: f64) {
        let mid = |a: [f64; 2], b: [f64; 2]| [(a[0] + b[0]) * 0.5, (a[1] + b[1]) * 0.5];
        let dist = |a: [f64; 2], b: [f64; 2]| (a[0] - b[0]).hypot(a[1] - b[1]);
        let angle = |a: [f64; 2], b: [f64; 2]| (b[1] - a[1]).atan2(b[0] - a[0]);
        match self.two {
            TwoFingers::Tilt => {
                let dy = (mid(a1, b1)[1] - mid(a0, b0)[1]) / r;
                camera.pitch = (camera.pitch - dy * 0.006).clamp(0.0, camera::MAX_PITCH);
            }
            TwoFingers::Transform => {
                let (m0, m1) = (mid(a0, b0), mid(a1, b1));
                drag(camera, m0, m1);
                if dist(a0, b0) > 1.0 {
                    zoom_about(camera, (dist(a1, b1) / dist(a0, b0)).log2(), m1);
                }
                // Clockwise on screen (y down) is clockwise for the map.
                let mut turn = angle(b1, a1) - angle(b0, a0);
                if turn > std::f64::consts::PI {
                    turn -= std::f64::consts::TAU;
                } else if turn < -std::f64::consts::PI {
                    turn += std::f64::consts::TAU;
                }
                rotate_about(camera, turn, m1);
            }
            _ => {}
        }
    }

    /// Apply input events; returns whether the view changed.
    pub fn apply(&mut self, input: &[Input], camera: &mut Camera, buffer_ratio: f64) -> bool {
        let mut changed = false;
        // Input is in surface units; the camera works in buffer pixels,
        // `buffer_ratio` of them to a surface unit. (Its own pixel ratio
        // also carries --scale, which sizes content, not the buffer.)
        let r = buffer_ratio;
        for (k, &e) in input.iter().enumerate() {
            let e = match e {
                Input::PointerMove { x, y } => Input::PointerMove { x: x * r, y: y * r },
                Input::TouchDown { id, x, y } => Input::TouchDown { id, x: x * r, y: y * r },
                Input::TouchMove { id, x, y } => Input::TouchMove { id, x: x * r, y: y * r },
                e => e,
            };
            match e {
                Input::PointerMove { x, y } => {
                    let to = [x, y];
                    if self.panning {
                        drag(camera, self.pointer, to);
                        changed = true;
                    } else if self.rotating {
                        camera.bearing -= (to[0] - self.pointer[0]) / r * 0.005;
                        camera.pitch = (camera.pitch - (to[1] - self.pointer[1]) / r * 0.004).clamp(0.0, camera::MAX_PITCH);
                        changed = true;
                    }
                    self.pointer = to;
                }
                Input::Button { button, pressed } => match button {
                    BTN_LEFT => self.panning = pressed,
                    BTN_RIGHT | BTN_MIDDLE => self.rotating = pressed,
                    _ => {}
                },
                Input::Scroll { dy } => {
                    let target = self.target_zoom.unwrap_or(camera.zoom) - dy * 0.5;
                    self.target_zoom = Some(target.clamp(MIN_ZOOM, 20.0));
                    self.zoom_anchor = Some(self.pointer);
                    changed = true;
                }
                Input::Key { key, pressed } => {
                    if pressed {
                        // Not held already: toggles flip once a press, not
                        // with each repeat.
                        let fresh = self.keys.insert(key);
                        match key {
                            KEY_ESC => self.quit = true,
                            KEY_D if fresh => {
                                self.drive = true;
                                changed = true;
                            }
                            KEY_F if fresh => {
                                self.follow = true;
                                changed = true;
                            }
                            KEY_N if fresh => {
                                self.theme = true;
                                changed = true;
                            }
                            KEY_G => {
                                if let Some(p) = camera.unproject(self.pointer[0], self.pointer[1]) {
                                    let world = camera.world_px();
                                    let mut c = *camera;
                                    c.center = [camera.center[0] + p[0] / world, camera.center[1] + p[1] / world];
                                    self.destination = Some(c.lon_lat());
                                    changed = true;
                                }
                            }
                            KEY_R => {
                                camera.bearing = 0.0;
                                camera.pitch = 0.0;
                                changed = true;
                            }
                            KEY_EQUAL | KEY_MINUS => {
                                let dz = if key == KEY_EQUAL { 1.0 } else { -1.0 };
                                self.target_zoom = Some((self.target_zoom.unwrap_or(camera.zoom) + dz).clamp(MIN_ZOOM, 20.0));
                                self.zoom_anchor = None;
                                changed = true;
                            }
                            _ => {}
                        }
                    } else {
                        self.keys.remove(&key);
                    }
                }
                Input::Pan { dx, dy } => {
                    let p = self.pointer;
                    drag(camera, p, [p[0] + dx * r, p[1] + dy * r]);
                    changed = true;
                }
                Input::Tilt { dx, dy } => {
                    // Pushing up tips the view towards the horizon; across, it
                    // turns the way the fingers go.
                    camera.pitch = (camera.pitch - dy * 0.004).clamp(0.0, camera::MAX_PITCH);
                    rotate_about(camera, dx * 0.005, [camera.viewport[0] * 0.5, camera.viewport[1] * 0.5]);
                    changed = true;
                }
                Input::Pinch { scale, rotation } => {
                    if scale > 0.0 && scale != 1.0 {
                        self.target_zoom = None;
                        zoom_about(camera, scale.log2(), self.pointer);
                    }
                    if rotation != 0.0 {
                        rotate_about(camera, rotation, self.pointer);
                    }
                    changed = true;
                }
                Input::TouchDown { id, x, y } => {
                    self.touches.push((id, [x, y]));
                    self.restart_two();
                }
                Input::TouchUp { id } => {
                    self.touches.retain(|t| t.0 != id);
                    self.restart_two();
                }
                Input::TouchCancel => {
                    self.touches.clear();
                    self.two = TwoFingers::Idle;
                }
                Input::Modifiers { .. } => {}
                Input::TouchMove { id, x, y } => {
                    let to = [x, y];
                    let Some(i) = self.touches.iter().position(|t| t.0 == id) else { continue };
                    if self.touches.len() == 1 {
                        drag(camera, self.touches[0].1, to);
                    } else if i < 2 {
                        let j = 1 - i;
                        let other_id = self.touches[j].0;
                        // Undecided, a gesture waits for the other finger's
                        // move in the same report.
                        let other_moves = input[k + 1..].iter().any(|e| matches!(e, Input::TouchMove { id, .. } if *id == other_id));
                        if !(matches!(self.two, TwoFingers::Deciding(_)) && other_moves) {
                            let (from, other) = (self.touches[i].1, self.touches[j].1);
                            self.two_fingers(camera, i, from, to, other, r);
                        }
                    }
                    self.touches[i].1 = to;
                    changed = true;
                }
            }
        }
        changed
    }

    /// Continuous motion from held keys and zoom easing, over `dt` seconds.
    /// Returns whether anything is still moving.
    pub fn animate(&mut self, camera: &mut Camera, dt: f64) -> bool {
        let mut moving = false;
        let pan = 600.0 * camera.pixel_ratio * dt;
        let world = camera.world_px();
        let (s, c) = camera.bearing.sin_cos();
        let mut step = |dx: f64, dy: f64| {
            // Screen directions → map directions.
            camera.center[0] += (c * dx + s * dy) / world;
            camera.center[1] += (-s * dx + c * dy) / world;
            moving = true;
        };
        if self.keys.contains(&KEY_LEFT) {
            step(-pan, 0.0);
        }
        if self.keys.contains(&KEY_RIGHT) {
            step(pan, 0.0);
        }
        if self.keys.contains(&KEY_UP) {
            step(0.0, -pan);
        }
        if self.keys.contains(&KEY_DOWN) {
            step(0.0, pan);
        }
        if self.keys.contains(&KEY_Q) {
            camera.bearing += 1.5 * dt;
            moving = true;
        }
        if self.keys.contains(&KEY_E) {
            camera.bearing -= 1.5 * dt;
            moving = true;
        }
        if self.keys.contains(&KEY_W) {
            camera.pitch = (camera.pitch + 1.0 * dt).min(camera::MAX_PITCH);
            moving = true;
        }
        if self.keys.contains(&KEY_S) {
            camera.pitch = (camera.pitch - 1.0 * dt).max(0.0);
            moving = true;
        }
        if let Some(target) = self.target_zoom {
            let remaining = target - camera.zoom;
            let dz = if remaining.abs() < 1e-3 { remaining } else { remaining * (1.0 - (-dt / 0.09).exp()) };
            let anchor = self.zoom_anchor.unwrap_or([camera.viewport[0] * 0.5, camera.viewport[1] * 0.5]);
            zoom_about(camera, dz, anchor);
            if remaining.abs() < 1e-3 {
                self.target_zoom = None;
            }
            moving = true;
        }
        moving
    }
}

#[cfg(test)]
mod gestures {
    use super::*;

    fn camera() -> Camera {
        Camera::from_lon_lat(-84.55, 42.73, 15.0, [1000.0, 800.0])
    }

    /// The map point under a screen point.
    fn under(c: &Camera, p: [f64; 2]) -> [f64; 2] {
        let m = c.unproject(p[0], p[1]).unwrap();
        let w = c.world_px();
        [c.center[0] + m[0] / w, c.center[1] + m[1] / w]
    }

    fn close(a: [f64; 2], b: [f64; 2]) -> bool {
        (a[0] - b[0]).abs() < 1e-9 && (a[1] - b[1]).abs() < 1e-9
    }

    /// Two fingers down at `a` and `b`, then moved in `steps` to `a2`, `b2`.
    fn two(c: &mut Camera, a: [f64; 2], b: [f64; 2], a2: [f64; 2], b2: [f64; 2], steps: usize) -> Controls {
        let mut ctl = Controls::default();
        ctl.apply(&[Input::TouchDown { id: 1, x: a[0], y: a[1] }, Input::TouchDown { id: 2, x: b[0], y: b[1] }], c, 1.0);
        for k in 1..=steps {
            let t = k as f64 / steps as f64;
            let lerp = |p: [f64; 2], q: [f64; 2]| [p[0] + (q[0] - p[0]) * t, p[1] + (q[1] - p[1]) * t];
            let (pa, pb) = (lerp(a, a2), lerp(b, b2));
            ctl.apply(&[Input::TouchMove { id: 1, x: pa[0], y: pa[1] }, Input::TouchMove { id: 2, x: pb[0], y: pb[1] }], c, 1.0);
        }
        ctl
    }

    /// A clockwise twist turns the map clockwise with the fingers, about the
    /// point between them.
    #[test]
    fn twist() {
        let mut c = camera();
        let (a, b) = ([400.0, 400.0], [600.0, 400.0]);
        let middle = under(&c, [500.0, 400.0]);
        // A quarter turn clockwise on screen (y down): a → top, b → bottom.
        let ctl = two(&mut c, a, b, [500.0, 300.0], [500.0, 500.0], 40);
        assert!(matches!(ctl.two, TwoFingers::Transform));
        assert!(c.bearing > 1.3 && c.bearing < 1.7, "bearing {}", c.bearing);
        assert!(close(under(&c, [500.0, 400.0]), middle), "the middle stays put");
    }

    /// Spreading the fingers zooms in about their middle; the map under
    /// each finger follows it.
    #[test]
    fn pinch() {
        let mut c = camera();
        let z = c.zoom;
        let (left, right) = (under(&c, [400.0, 400.0]), under(&c, [600.0, 400.0]));
        two(&mut c, [400.0, 400.0], [600.0, 400.0], [300.0, 400.0], [700.0, 400.0], 20);
        assert!((c.zoom - z - 1.0).abs() < 1e-6, "twice as far apart: a level in ({})", c.zoom - z);
        assert!(close(under(&c, [300.0, 400.0]), left) && close(under(&c, [700.0, 400.0]), right), "each finger keeps its point");
    }

    /// Both fingers pushed up together tilt the view; a pan doesn't.
    #[test]
    fn tilt() {
        let mut c = camera();
        let ctl = two(&mut c, [450.0, 500.0], [550.0, 500.0], [450.0, 380.0], [550.0, 380.0], 20);
        assert!(matches!(ctl.two, TwoFingers::Tilt));
        assert!(c.pitch > 0.3, "pitch {}", c.pitch);
        let mut c = camera();
        let ctl = two(&mut c, [450.0, 500.0], [550.0, 500.0], [570.0, 520.0], [670.0, 520.0], 20);
        assert!(matches!(ctl.two, TwoFingers::Transform));
        assert_eq!(c.pitch, 0.0);
    }

    /// A touchpad's scroll moves the content with the fingers; its pinch
    /// zooms at the pointer, and its twist turns about it.
    #[test]
    fn touchpad() {
        let mut c = camera();
        let mut ctl = Controls::default();
        let p = [300.0, 200.0];
        ctl.apply(&[Input::PointerMove { x: p[0], y: p[1] }], &mut c, 1.0);
        let before = under(&c, p);
        ctl.apply(&[Input::Pan { dx: 50.0, dy: -20.0 }], &mut c, 1.0);
        assert!(close(under(&c, [p[0] + 50.0, p[1] - 20.0]), before), "the content moved with the fingers");
        let z = c.zoom;
        let at = under(&c, p);
        ctl.apply(&[Input::Pinch { scale: 2.0, rotation: 0.3 }], &mut c, 1.0);
        assert!((c.zoom - z - 1.0).abs() < 1e-9);
        assert!((c.bearing - 0.3).abs() < 1e-9);
        assert!(close(under(&c, p), at), "about the pointer");
        // A lost touch is forgotten.
        ctl.apply(&[Input::TouchDown { id: 7, x: 1.0, y: 1.0 }, Input::TouchCancel], &mut c, 1.0);
        assert!(ctl.touches.is_empty());
    }
}
