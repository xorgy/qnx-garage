//! Freeway exit listings: for each limited-access route and direction, its
//! carriageway as a line, and the exits along it in order.
//!
//! Sections: `corridor` ([`Corridor`]), `cpoints` ([`CorridorPoint`]),
//! `exits` ([`Exit`]) and `exitstr` (NUL-terminated strings that the `u32`
//! string fields index; 0 is the empty string). Beside `exits`, one entry
//! an exit: `exitlat` (its text in the Latin alphabet, a string offset) and
//! `exitstop` (where a stop at the area it serves is, `[i32; 2]`, or
//! [`NO_STOP`]); either may be missing.

use bytemuck::{Pod, Zeroable};

/// An exit to local roads.
pub const EXIT_INTERCHANGE: u8 = 0;
/// A junction with another freeway.
pub const EXIT_JUNCTION: u8 = 1;
pub const EXIT_REST_AREA: u8 = 2;
/// Services: fuel and food (`highway=services`).
pub const EXIT_SERVICES: u8 = 3;
/// A parking or rest area found by its ramps alone: it leaves the freeway
/// and rejoins it without reaching a public road.
pub const EXIT_PARKING_AREA: u8 = 4;
pub const EXIT_WELCOME_CENTER: u8 = 5;

/// An `exitstop` entry for an exit with no area to stop at.
pub const NO_STOP: [i32; 2] = [0, 0];

#[repr(C)]
#[derive(Clone, Copy, Pod, Zeroable, Debug, Default)]
pub struct Corridor {
    /// Shield kind and number of the route, as in [`crate::signs::Route`].
    pub kind: u8,
    /// Cardinal direction of travel: b'N', b'E', b'S', b'W'.
    pub direction: u8,
    pub _pad: u16,
    pub number: u32,
    pub points: [u32; 2],
    pub exits: [u32; 2],
    /// Metres end to end.
    pub length: f32,
}

#[repr(C)]
#[derive(Clone, Copy, Pod, Zeroable, Debug, Default)]
pub struct CorridorPoint {
    /// WGS84, 1e-7 degrees, lon then lat.
    pub coord: [i32; 2],
    /// Metres from the corridor's start.
    pub along: f32,
}

#[repr(C)]
#[derive(Clone, Copy, Pod, Zeroable, Debug, Default)]
pub struct Exit {
    /// Metres from the corridor's start to where the exit leaves it.
    pub along: f32,
    pub coord: [i32; 2],
    pub kind: u8,
    /// A rest area or the like the exit also serves, as an interchange
    /// with one by its ramps does: its kind (`EXIT_REST_AREA`…), or 0.
    pub area: u8,
    /// Its ramps are closed to cars (`access=no` and the like).
    pub closed: u8,
    pub _pad: u8,
    /// Exit number as signed ("104A"), or 0.
    pub number: u32,
    /// Where it goes, as a guide sign would say it, or the area's name.
    pub text: u32,
    /// Routes reached, encoded as by [`crate::signs::encode_routes`].
    pub routes: u32,
    /// The name of the area it also serves, or 0.
    pub area_name: u32,
}

/// The string at `offset` in an `exitstr` blob.
pub fn string(blob: &[u8], offset: u32) -> &str {
    let rest = blob.get(offset as usize..).unwrap_or(&[]);
    let end = rest.iter().position(|&b| b == 0).unwrap_or(rest.len());
    std::str::from_utf8(&rest[..end]).unwrap_or("")
}
