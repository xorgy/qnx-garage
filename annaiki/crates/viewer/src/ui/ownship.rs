//! The car on the map: a chevron lying on the ground along its heading,
//! seen as the camera sees it, so tilting the map lays it down with the
//! roads; rimmed white over a soft shadow.

use super::paint::Painter;
use crate::camera::Camera;

/// Its length seen from straight above, logical px.
const LENGTH: f64 = 34.0;

/// The chevron in its lengths, forward then right of the car: the tip, a
/// wing, the notch between the wings, the other wing.
const CHEVRON: [[f64; 2]; 4] = [[0.58, 0.0], [-0.42, 0.37], [-0.16, 0.0], [-0.42, -0.37]];

/// The car at `ll` (degrees) heading `heading` (degrees clockwise from
/// north), filled `fill` and rimmed `rim`.
pub fn paint(p: &mut Painter, camera: &Camera, ll: [f64; 2], heading: f64, fill: u32, rim: u32) {
    let lat = ll[1].to_radians();
    let m = [(ll[0] + 180.0) / 360.0, 0.5 - (lat.tan() + 1.0 / lat.cos()).ln() / (2.0 * std::f64::consts::PI)];
    let world = camera.world_px();
    let c = [(m[0] - camera.center[0]) * world, (m[1] - camera.center[1]) * world];
    let len = LENGTH * camera.pixel_ratio;
    let h = heading.to_radians();
    // Forward and right on the map, y down.
    let (f, r) = ([h.sin(), -h.cos()], [h.cos(), h.sin()]);
    let mut outline = Vec::with_capacity(CHEVRON.len());
    for [a, b] in CHEVRON {
        let q = [c[0] + (f[0] * a + r[0] * b) * len, c[1] + (f[1] * a + r[1] * b) * len];
        // Behind the camera: not shown.
        if camera.w_at(q) <= 1.0 {
            return;
        }
        let s = camera.project(q);
        outline.push([s[0] as f32, s[1] as f32]);
    }
    let k = camera.pixel_ratio as f32;
    let shadow: Vec<[f32; 2]> = outline.iter().map(|q| [q[0], q[1] + 1.5 * k]).collect();
    p.ground(&shadow, 2.5 * k, 3.0 * k, 0x0000_0050);
    p.ground(&outline, 3.0 * k, 0.0, rim);
    p.ground(&outline, 0.8 * k, 0.0, fill);
}
