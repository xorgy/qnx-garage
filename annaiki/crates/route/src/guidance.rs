//! Guidance: what a route tells the driver to do, where, and how far ahead.
//!
//! A step is a decision point: a vertex where the route could go another
//! way and its way isn't the obvious one (the road it's on, carrying on
//! about straight while the others turn off). Steps say what to do (turn,
//! keep to a side at a fork, leave a freeway, take a roundabout's nth exit),
//! what the road taken is called and signed as, and which lanes lead there.
//!
//! How far ahead a step is shown follows the MUTCD's placement of the signs
//! that announce it (11th edition):
//! - A freeway exit or split: Interchange Advance guide signs at ½ mile and
//!   1 mile, and at 2 miles where spacing permits (§2E.23 ¶03), so from 2
//!   miles out, or the step before it if that's nearer.
//! - Elsewhere: Advance Intersection Lane Control signs go "at an adequate
//!   distance in advance of the intersection ... at the beginning of the turn
//!   lane so that road users can select the appropriate lane" (§2B.30 ¶04);
//!   adequate is taken as Table 2C-3's Condition A, the distance for "speed
//!   reduction and lane changing in heavy traffic" at the road's speed, or
//!   the start of the lanes if they begin further back.
//!
//! Distances are given as those signs give them (§2E.23 ¶07–08): beyond
//! 1,000 feet to the nearest quarter mile, in fractions; within it to the
//! nearest 100 feet. Where signs are metric, to the nearest half kilometre,
//! or 100 metres within one.

use crate::file::*;
use crate::plan::{Route, bearing};
use annaiki_format::exits::*;
use annaiki_format::signs::{Route as Shield, decode_routes};

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Direction {
    Straight,
    SlightLeft,
    Left,
    SharpLeft,
    SlightRight,
    Right,
    SharpRight,
    UTurn,
}

impl Direction {
    pub fn of(angle: f64) -> Self {
        let a = angle.abs();
        let right = angle > 0.0;
        match a {
            _ if a < 20.0 => Direction::Straight,
            _ if a < 60.0 => if right { Direction::SlightRight } else { Direction::SlightLeft },
            _ if a < 120.0 => if right { Direction::Right } else { Direction::Left },
            _ if a < 170.0 => if right { Direction::SharpRight } else { Direction::SharpLeft },
            _ => Direction::UTurn,
        }
    }

    pub fn words(self) -> &'static str {
        match self {
            Direction::Straight => "straight",
            Direction::SlightLeft => "slight left",
            Direction::Left => "left",
            Direction::SharpLeft => "sharp left",
            Direction::SlightRight => "slight right",
            Direction::Right => "right",
            Direction::SharpRight => "sharp right",
            Direction::UTurn => "U-turn",
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Kind {
    Depart,
    Turn(Direction),
    /// Straight on where another road also goes about straight.
    Continue,
    /// A fork: keep to a side (true: left).
    Keep(bool),
    /// Off a freeway by a ramp to a side (true: left).
    Exit(bool),
    /// Into a roundabout, out by its nth exit.
    Roundabout(u8),
    UTurn,
    Ferry,
    /// At the destination, on a side if known (true: left).
    Arrive(Option<bool>),
}

/// Lane indications, as `turn:lanes` gives them.
/// The farthest a turnaround's way round goes before it's back (m).
const TURNAROUND: f64 = 300.0;

pub const LANE_THROUGH: u16 = 1;
pub const LANE_SLIGHT_LEFT: u16 = 2;
pub const LANE_LEFT: u16 = 4;
pub const LANE_SHARP_LEFT: u16 = 8;
pub const LANE_SLIGHT_RIGHT: u16 = 16;
pub const LANE_RIGHT: u16 = 32;
pub const LANE_SHARP_RIGHT: u16 = 64;
pub const LANE_REVERSE: u16 = 128;
pub const LANE_MERGE_LEFT: u16 = 256;
pub const LANE_MERGE_RIGHT: u16 = 512;

/// One lane's arrows, in `turn:lanes` order left to right, and which of
/// them lead the route's way (none if the lane doesn't).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Lane {
    pub arrows: u16,
    pub taken: u16,
    /// Reserved for others (buses, carpools): taken only where no other
    /// lane leads there.
    pub reserved: bool,
}

impl Lane {
    /// Whether the lane leads the route's way.
    pub fn valid(&self) -> bool {
        self.taken != 0
    }
}

/// `turn:lanes` values, a lane each: "left|through;right|" → [LEFT,
/// THROUGH | RIGHT, 0].
pub fn parse_lanes(value: &str) -> Vec<u16> {
    if value.is_empty() {
        return Vec::new();
    }
    value.split('|').map(|lane| lane.split(';').map(lane_value).fold(0, |a, b| a | b)).collect()
}

/// One indication, with the misspellings and synonyms mapped in quantity.
fn lane_value(v: &str) -> u16 {
    match v.trim().to_ascii_lowercase().as_str() {
        "through" | "straight" | "thru" | "throught" | "though" | "throug" | "thorugh" | "throgh" => LANE_THROUGH,
        // Turning at the junction after: straight on through this one.
        "next_left" | "next_right" => LANE_THROUGH,
        "slight_left" | "silght_left" => LANE_SLIGHT_LEFT,
        "left" | "lef" | "leff" | "lleft" => LANE_LEFT,
        "sharp_left" => LANE_SHARP_LEFT,
        "slight_right" | "silght_right" => LANE_SLIGHT_RIGHT,
        "right" | "rigth" | "rght" => LANE_RIGHT,
        "sharp_right" => LANE_SHARP_RIGHT,
        "reverse" | "reverese" | "u_turn" | "uturn" => LANE_REVERSE,
        "merge_to_left" | "merge_left" => LANE_MERGE_LEFT,
        "merge_to_right" | "merge_right" => LANE_MERGE_RIGHT,
        _ => 0,
    }
}

/// Where each indication points, degrees; an unmarked lane is taken to go
/// straight on, and so is one merging.
fn canonical(bit: u16, left_hand: bool) -> f64 {
    match bit {
        LANE_SLIGHT_LEFT => -45.0,
        LANE_LEFT => -90.0,
        LANE_SHARP_LEFT => -135.0,
        LANE_SLIGHT_RIGHT => 45.0,
        LANE_RIGHT => 90.0,
        LANE_SHARP_RIGHT => 135.0,
        LANE_REVERSE if left_hand => 180.0,
        LANE_REVERSE => -180.0,
        _ => 0.0,
    }
}

/// Which of each lane's indications lead to option `chosen` of `options`
/// (turn angles at the junction, any order): each indication is matched to
/// an option, in order left to right, least far from where it points. An
/// unmarked or merging lane that goes the route's way straight on comes
/// back as through, with its merge.
pub fn lane_moves(lanes: &[u16], options: &[f64], chosen: usize, left_hand: bool) -> Vec<u16> {
    const BITS: [u16; 8] = [
        LANE_REVERSE,
        LANE_SHARP_LEFT,
        LANE_LEFT,
        LANE_SLIGHT_LEFT,
        LANE_THROUGH,
        LANE_SLIGHT_RIGHT,
        LANE_RIGHT,
        LANE_SHARP_RIGHT,
    ];
    let of = |l: u16| if l & !(LANE_MERGE_LEFT | LANE_MERGE_RIGHT) == 0 { LANE_THROUGH } else { l };
    let used: u16 = lanes.iter().fold(0, |a, &l| a | of(l));
    let mut kinds: Vec<u16> = BITS.iter().copied().filter(|b| used & b != 0).collect();
    kinds.sort_by(|a, b| canonical(*a, left_hand).total_cmp(&canonical(*b, left_hand)));
    let mut order: Vec<usize> = (0..options.len()).collect();
    order.sort_by(|&a, &b| options[a].total_cmp(&options[b]));
    // Monotone matching: kinds left to right onto options left to right,
    // several kinds to one option allowed, least total angular error.
    let (k, o) = (kinds.len(), order.len());
    if k == 0 || o == 0 {
        return vec![0; lanes.len()];
    }
    let cost = |i: usize, j: usize| (canonical(kinds[i], left_hand) - options[order[j]]).abs();
    let mut best = vec![vec![f64::INFINITY; o]; k];
    let mut from = vec![vec![0usize; o]; k];
    for (j, b) in best[0].iter_mut().enumerate() {
        *b = cost(0, j);
    }
    for i in 1..k {
        for j in 0..o {
            let (m, at) = (0..=j).map(|p| (best[i - 1][p], p)).fold((f64::INFINITY, 0), |a, b| if b.0 < a.0 { b } else { a });
            best[i][j] = m + cost(i, j);
            from[i][j] = at;
        }
    }
    let mut j = (0..o).min_by(|&a, &b| best[k - 1][a].total_cmp(&best[k - 1][b])).unwrap();
    let mut target = vec![0usize; k];
    for i in (0..k).rev() {
        target[i] = order[j];
        j = from[i][j];
    }
    lanes
        .iter()
        .map(|&raw| {
            let l = of(raw);
            let mut taken = 0;
            for (&kind, &t) in kinds.iter().zip(&target) {
                if l & kind != 0 && t == chosen {
                    taken |= if kind == LANE_THROUGH && raw & LANE_THROUGH == 0 {
                        LANE_THROUGH | raw & (LANE_MERGE_LEFT | LANE_MERGE_RIGHT)
                    } else {
                        kind
                    };
                }
            }
            taken
        })
        .collect()
}

/// Lit lanes' marked arrows may point at most this far from the way they
/// lead; further, the marks are taken to be for another junction.
const FIT: f64 = 75.0;

/// The lanes for option `chosen` of `options`: each lane's arrows and the
/// one leading there ([`lane_moves`], one a lane). A turn no lane is
/// marked for is taken from the outside lane on its side where it's the
/// outermost way on, as unmarked; any other leaves the lanes unknown
/// (none), as do marks that don't [`FIT`] the way they'd lead (unless
/// `fit` is off, as round a roundabout). Lanes `reserved` (a bit each) are
/// taken only where no other is.
pub fn lane_guide(raw: &[u16], reserved: u16, options: &[f64], chosen: usize, left_hand: bool, fit: bool) -> Vec<Lane> {
    let moves = lane_moves(raw, options, chosen, left_hand);
    let want = options[chosen];
    let merges = LANE_MERGE_LEFT | LANE_MERGE_RIGHT;
    let mut lanes: Vec<Lane> = raw
        .iter()
        .zip(moves)
        .enumerate()
        .map(|(i, (&arrows, taken))| {
            // Of a lane's arrows that lead there, the one pointing most nearly so.
            let mut bits = (0..16).map(|b| 1u16 << b).filter(|b| taken & b != 0 && b & merges == 0);
            let best = bits.clone().min_by(|&a, &b| (canonical(a, left_hand) - want).abs().total_cmp(&(canonical(b, left_hand) - want).abs()));
            let taken = if bits.nth(1).is_some() { best.unwrap() | taken & merges } else { taken };
            Lane { arrows, taken, reserved: i < 16 && reserved & 1 << i != 0 }
        })
        .collect();
    let misfit = lanes.iter().any(|l| {
        let marked = l.taken & l.arrows & !(merges | LANE_REVERSE);
        marked != 0 && (canonical(marked, left_hand) - want).abs() > FIT
    });
    if fit && misfit {
        return Vec::new();
    }
    if lanes.iter().any(Lane::valid) {
        keep_off_reserved(&mut lanes);
        return lanes;
    }
    let bit = |a: f64| match a.abs() {
        x if x < 60.0 => if a < 0.0 { LANE_SLIGHT_LEFT } else { LANE_SLIGHT_RIGHT },
        x if x < 120.0 => if a < 0.0 { LANE_LEFT } else { LANE_RIGHT },
        x if x < 160.0 => if a < 0.0 { LANE_SHARP_LEFT } else { LANE_SHARP_RIGHT },
        _ => LANE_REVERSE,
    };
    let outer = |right: bool| options.iter().all(|&o| if right { o <= want } else { o >= want });
    let lane = match () {
        _ if want > 20.0 && outer(true) => lanes.last_mut(),
        _ if want < -20.0 && outer(false) => lanes.first_mut(),
        _ => return Vec::new(),
    };
    if let Some(l) = lane {
        l.arrows |= bit(want);
        l.taken = bit(want);
    }
    lanes
}

/// Reserved lanes unlit where another lane leads the same way.
fn keep_off_reserved(lanes: &mut [Lane]) {
    if lanes.iter().any(|l| l.valid() && !l.reserved) {
        for l in lanes.iter_mut().filter(|l| l.reserved) {
            l.taken = 0;
        }
    }
}

/// A sign's text, compared: letters and digits, any case.
fn sign_key(s: &str) -> String {
    s.chars().filter(|c| c.is_alphanumeric()).flat_map(char::to_lowercase).collect()
}

/// Whether a lane's sign and a road's name for itself agree: the same
/// words, or the same route number ("I 75" and a route 75).
fn signs_agree(lane: &str, road: &str) -> bool {
    if lane == road {
        return true;
    }
    let number = |s: &str| s.trim_start_matches(|c: char| c.is_alphabetic()).to_owned();
    let n = number(lane);
    !n.is_empty() && n.starts_with(|c: char| c.is_ascii_digit()) && n == number(road)
}

/// The ways each lane leads, a bit an option, by what it's signed to
/// (`lanes`, a list of signs each) against what each option is signed as
/// or called (`roads`): those it shares the most signs with, several where
/// they tie, as a lane under both arrows of a split. 0 where unsigned.
pub fn signed_lanes(lanes: &[Vec<String>], roads: &[Vec<String>]) -> Vec<u32> {
    let keys = |v: &[String]| -> Vec<String> { v.iter().map(|s| sign_key(s)).filter(|s| !s.is_empty()).collect() };
    let roads: Vec<Vec<String>> = roads.iter().take(32).map(|r| keys(r)).collect();
    lanes
        .iter()
        .map(|l| {
            let lane = keys(l);
            let scores: Vec<usize> = roads.iter().map(|road| lane.iter().filter(|l| road.iter().any(|r| signs_agree(l, r))).count()).collect();
            let best = scores.iter().copied().max().unwrap_or(0);
            if best == 0 { 0 } else { scores.iter().enumerate().filter(|(_, s)| **s == best).fold(0, |m, (i, _)| m | 1 << i) }
        })
        .collect()
}

/// The arrow for a way on `angle` degrees.
fn arrow_toward(angle: f64) -> u16 {
    let left = angle < 0.0;
    match angle.abs() {
        a if a < 15.0 => LANE_THROUGH,
        a if a < 60.0 => if left { LANE_SLIGHT_LEFT } else { LANE_SLIGHT_RIGHT },
        a if a < 120.0 => if left { LANE_LEFT } else { LANE_RIGHT },
        a if a < 160.0 => if left { LANE_SHARP_LEFT } else { LANE_SHARP_RIGHT },
        _ => LANE_REVERSE,
    }
}

/// The arrow for option `o` of `options`: about straight on with another
/// near it, as a fork's branches are, slight to its side of it.
fn fork_arrow(options: &[f64], o: usize) -> u16 {
    let a = options[o];
    let arrow = arrow_toward(a);
    match options.iter().enumerate().find(|&(k, b)| k != o && (b - a).abs() < 35.0) {
        Some((_, &b)) if arrow == LANE_THROUGH => if a < b { LANE_SLIGHT_LEFT } else { LANE_SLIGHT_RIGHT },
        _ => arrow,
    }
}

/// `lanes` ([`lane_guide`]'s) narrowed to those signed to option `chosen`
/// of `options` (`signed`, from [`signed_lanes`]), where any marked lane
/// is, a lane signed for none of them left as marked; where no lane is
/// marked, or the marks gave none, the signed lanes alone, each with
/// arrows for the ways it's signed to.
pub fn with_signed(lanes: Vec<Lane>, raw: &[u16], reserved: u16, signed: &[u32], options: &[f64], chosen: usize) -> Vec<Lane> {
    let leads = |i: usize| signed[i] & 1 << chosen != 0;
    if signed.len() != raw.len() || chosen >= 32 || !(0..raw.len()).any(leads) {
        return lanes;
    }
    let marked = raw.iter().any(|&l| l & !(LANE_MERGE_LEFT | LANE_MERGE_RIGHT) != 0);
    if marked && !lanes.is_empty() {
        let mut lanes = lanes;
        if lanes.iter().enumerate().any(|(i, l)| l.valid() && leads(i)) {
            // A lane signed for none of the ways (`none`, as one merging
            // into its neighbor) is as its marks say.
            for (i, l) in lanes.iter_mut().enumerate() {
                if !leads(i) && signed[i] != 0 {
                    l.taken = 0;
                }
            }
        }
        return lanes;
    }
    let want = fork_arrow(options, chosen);
    let mut lanes: Vec<Lane> = raw
        .iter()
        .enumerate()
        .map(|(i, &marks)| {
            let ways = (0..options.len().min(32)).filter(|&o| signed[i] & 1 << o != 0).fold(0, |a, o| a | fork_arrow(options, o));
            let arrows = if marks & !(LANE_MERGE_LEFT | LANE_MERGE_RIGHT) == 0 { marks | ways } else { marks };
            let taken = if !leads(i) { 0 } else if arrows & want != 0 { want } else { arrows & !(LANE_MERGE_LEFT | LANE_MERGE_RIGHT) };
            Lane { arrows, taken, reserved: i < 16 && reserved & 1 << i != 0 }
        })
        .collect();
    keep_off_reserved(&mut lanes);
    lanes
}

/// Table 2C-3, Condition A: advance placement distance, feet, by posted or
/// 85th-percentile speed, mph.
const CONDITION_A: [(f64, f64); 14] = [
    (20.0, 225.0),
    (25.0, 325.0),
    (30.0, 460.0),
    (35.0, 565.0),
    (40.0, 670.0),
    (45.0, 775.0),
    (50.0, 885.0),
    (55.0, 990.0),
    (60.0, 1100.0),
    (65.0, 1200.0),
    (70.0, 1250.0),
    (75.0, 1350.0),
    (80.0, 1475.0),
    (85.0, 1600.0),
];

/// Condition A's distance, metres, at a speed in km/h.
pub fn condition_a(kmh: f64) -> f64 {
    let mph = kmh / 1.609_344;
    let i = CONDITION_A.partition_point(|p| p.0 <= mph);
    let ft = if i == 0 {
        CONDITION_A[0].1
    } else if i == CONDITION_A.len() {
        CONDITION_A[i - 1].1
    } else {
        let (a, b) = (CONDITION_A[i - 1], CONDITION_A[i]);
        a.1 + (b.1 - a.1) * (mph - a.0) / (b.0 - a.0)
    };
    ft * 0.3048
}

/// The two miles of a freeway's farthest advance guide sign.
pub const FREEWAY_ADVANCE: f64 = 2.0 * 1609.344;

/// A distance as an advance guide sign gives it, in miles or kilometres.
pub fn sign_distance(meters: f64, metric: bool) -> String {
    use annaiki_format::conventions::Distances;
    if metric { Distances::Metric } else { Distances::Imperial }.sign(meters)
}

#[derive(Clone, Debug)]
pub struct Step {
    pub kind: Kind,
    /// Metres along the route.
    pub at: f64,
    /// Index into the route's segments of the one it's at the end of.
    pub index: usize,
    pub vertex: u32,
    /// The road taken: its name, its routes, the places it's signed to,
    /// and the street its signs name it, where they do.
    pub name: String,
    pub routes: Vec<Shield>,
    pub destination: String,
    pub street: String,
    /// Routes the road taken is signed "TO".
    pub to_routes: Vec<Shield>,
    /// The exit's number, for one off a freeway.
    pub exit: String,
    pub lanes: Vec<Lane>,
    /// Metres before `at` the step is announced from.
    pub advance: f64,
    /// Metres along where it's been made: `at`, but for a roundabout (its
    /// exit) and a turnaround (where it's back on its road).
    pub until: f64,
    /// On a freeway: signed as a freeway's exits and splits are.
    pub freeway: bool,
    /// The heading the step leaves on.
    pub bearing: f64,
    /// The turn it makes, degrees, positive right: through a roundabout,
    /// from the heading going in to the heading coming out.
    pub turn: f64,
    /// At a roundabout, its exits.
    pub roundabout: Option<Roundabout>,
}

/// A roundabout's exits as its diagram shows them, the way in at the
/// bottom.
#[derive(Clone, Debug, PartialEq)]
pub struct Roundabout {
    /// Each exit's direction from the middle, degrees clockwise from the
    /// top, in the order they're passed.
    pub exits: Vec<f64>,
    /// The one the route leaves by.
    pub taken: usize,
    /// Round clockwise, as where traffic keeps left.
    pub clockwise: bool,
    /// Which exits each lane in has arrows for, left to right, a bit an
    /// exit: when `turn:lanes` says for every exit but the way back.
    pub lanes: Option<Vec<u32>>,
}

/// Which of a roundabout's exits (by their [`Roundabout::turns`]) each lane
/// has arrows for, a bit an exit; none unless every exit but the way back
/// has a lane. The way back, unmarked, is the inside lane's.
pub fn roundabout_lanes(raw: &[u16], turns: &[f64], left_hand: bool) -> Option<Vec<u32>> {
    if raw.len() < 2 || turns.len() > 32 {
        return None;
    }
    let mut out = vec![0u32; raw.len()];
    for e in 0..turns.len() {
        for (l, m) in lane_moves(raw, turns, e, left_hand).iter().enumerate() {
            if *m != 0 {
                out[l] |= 1 << e;
            }
        }
    }
    for (e, t) in turns.iter().enumerate() {
        if out.iter().all(|m| m & 1 << e == 0) {
            if t.abs() < 150.0 {
                return None;
            }
            let inside = if left_hand { raw.len() - 1 } else { 0 };
            out[inside] |= 1 << e;
        }
    }
    Some(out)
}

impl Roundabout {
    /// Each exit as a turn from the way in, degrees, positive right: going
    /// round, those passed later are further round.
    pub fn turns(&self) -> Vec<f64> {
        self.exits
            .iter()
            .map(|&a| match self.clockwise {
                false if a >= 180.0 => a - 360.0,
                true if a > 180.0 => a - 360.0,
                _ => a,
            })
            .collect()
    }
}

/// The lanes approaching a junction.
#[derive(Default)]
struct Approach {
    raw: Vec<u16>,
    reserved: u16,
    /// Each lane's signs, where they're signed.
    destinations: Vec<Legends>,
    /// Metres before the junction the lanes begin, and lane changes are
    /// barred from (0 where they aren't).
    start: f64,
    no_change: f64,
    /// Lanes on the road before them, 0 where not known.
    before: u8,
    /// Which is a centre turn lane, shared with the other way.
    centre: Option<usize>,
}

/// How far back across splits with no other road a junction's lanes are
/// looked for, metres.
const PLAIN_REACH: f64 = 1000.0;

/// A freeway exit passed along the route.
#[derive(Clone, Copy, Debug)]
pub struct Passed {
    /// Metres along the route.
    pub at: f64,
    /// Index into the file's exits.
    pub exit: usize,
    /// The route leaves by it.
    pub taken: bool,
}

/// A route as it's said where `region` is (an ISO 3166 code): a state
/// route by the state's own name for it where that's settled ("M-21" in
/// Michigan), else as [`route_name`] says it.
pub fn route_name_in(r: &Shield, region: &str) -> String {
    use annaiki_format::signs::SHIELD_STATE;
    let prefix = match region {
        "US-MI" => "M-",
        "US-KS" => "K-",
        _ => "",
    };
    if r.kind == SHIELD_STATE && !prefix.is_empty() {
        let generic = route_name(r);
        return generic.replacen("Route ", prefix, 1);
    }
    route_name(r)
}

/// Whether two destinations name the same place, street types and a
/// leading direction abbreviated or not: "N Territorial Rd" and "North
/// Territorial Road".
pub fn same_place(a: &str, b: &str) -> bool {
    let words = |s: &str| -> Vec<String> {
        let ws: Vec<String> = s.split(|c: char| !c.is_alphanumeric()).filter(|w| !w.is_empty()).map(str::to_lowercase).collect();
        let n = ws.len();
        ws.into_iter()
            .enumerate()
            .map(|(i, w)| {
                let full = match w.as_str() {
                    "rd" if i == n - 1 => "road",
                    "st" if i == n - 1 && i > 0 => "street",
                    "ave" | "av" if i == n - 1 => "avenue",
                    "blvd" if i == n - 1 => "boulevard",
                    "dr" if i == n - 1 => "drive",
                    "hwy" if i == n - 1 => "highway",
                    "pkwy" if i == n - 1 => "parkway",
                    "ln" if i == n - 1 => "lane",
                    "ct" if i == n - 1 => "court",
                    "n" if i == 0 && n > 2 => "north",
                    "s" if i == 0 && n > 2 => "south",
                    "e" if i == 0 && n > 2 => "east",
                    "w" if i == 0 && n > 2 => "west",
                    _ => return w,
                };
                full.to_owned()
            })
            .collect()
    };
    words(a) == words(b)
}

/// Whether a destination says only the routes ("US 127 South", "I 69
/// South / M 14"), as a ramp signed by `destination:ref` alone has it:
/// each part a network, one of the routes' numbers, and maybe a direction.
pub fn restates_routes(destination: &str, routes: &[Shield]) -> bool {
    let route = |part: &str| {
        let mut words: Vec<String> = part.split([' ', '-']).filter(|w| !w.is_empty()).map(str::to_lowercase).collect();
        if words.last().is_some_and(|w| matches!(w.as_str(), "north" | "south" | "east" | "west" | "n" | "s" | "e" | "w")) {
            words.pop();
        }
        // A number among its network's letters, before it or after ("407
        // ETR"); a toll road's letter its own ("MEX 57D", the route 57's).
        let same = |r: &Shield, w: &str| r.number.eq_ignore_ascii_case(w) || (r.kind == annaiki_format::signs::SHIELD_MX_FEDERAL_TOLL && w.eq_ignore_ascii_case(&format!("{}d", r.number)));
        let Some(at) = words.iter().position(|w| routes.iter().any(|r| same(r, w))) else { return false };
        words.remove(at);
        words.iter().all(|w| w.len() <= 6 && w.chars().all(|c| c.is_ascii_alphabetic()))
    };
    !routes.is_empty() && destination.split(" / ").all(route)
}

/// The directions a destination that restates `routes` gives them, each
/// route its own part's ("AK 1 South": AK 1 south), where it has none.
pub fn take_directions(destination: &str, routes: &mut [Shield]) {
    if !restates_routes(destination, routes) {
        return;
    }
    for part in destination.split(" / ") {
        let words: Vec<String> = part.split([' ', '-']).filter(|w| !w.is_empty()).map(str::to_lowercase).collect();
        let direction = match words.last().map(String::as_str) {
            Some("north" | "n") => b'N',
            Some("south" | "s") => b'S',
            Some("east" | "e") => b'E',
            Some("west" | "w") => b'W',
            _ => continue,
        };
        let mut mentioned = routes.iter_mut().filter(|r| r.direction == 0 && words.iter().any(|w| r.number.eq_ignore_ascii_case(w)));
        if let Some(r) = mentioned.next() {
            r.direction = direction;
        }
    }
}

/// A route as it's said: "I-96", "US 127", "Route 21".
pub fn route_name(r: &Shield) -> String {
    use annaiki_format::signs::*;
    let direction = match r.direction {
        b'N' => " North",
        b'S' => " South",
        b'E' => " East",
        b'W' => " West",
        _ => "",
    };
    let n = &r.number;
    let name = match r.kind {
        SHIELD_INTERSTATE => format!("I-{n}"),
        SHIELD_BUSINESS_LOOP => format!("Business Loop I-{n}"),
        SHIELD_BUSINESS_SPUR => format!("Business Spur I-{n}"),
        SHIELD_US => format!("US {n}"),
        SHIELD_MI_TRUNKLINE => format!("M-{n}"),
        SHIELD_US_BUSINESS => format!("Business US {n}"),
        SHIELD_COUNTY => format!("County Road {n}"),
        SHIELD_TRANS_CANADA => format!("Trans-Canada {n}"),
        SHIELD_ON_KINGS | SHIELD_ON_SECONDARY | SHIELD_ON_TERTIARY | SHIELD_ON_TOLL => format!("Highway {n}"),
        SHIELD_ON_QEW => "QEW".to_owned(),
        SHIELD_ON_ETR => format!("{n} ETR"),
        SHIELD_ON_MUNICIPAL => ontario_municipal_name(&r.county, n),
        // Mexico's, as its refs and its people say them: MEX 15, MEX 57D
        // (its toll road), QRO 40.
        SHIELD_MX_FEDERAL => format!("MEX {n}"),
        SHIELD_MX_FEDERAL_TOLL => format!("MEX {n}D"),
        SHIELD_MX_STATE if !r.county.is_empty() => format!("{} {n}", r.county),
        _ => format!("Route {n}"),
    };
    format!("{name}{direction}")
}

/// An Ontario municipal road as it's said, by its jurisdiction's status:
/// "Regional Road 7", "County Road 21", "Ottawa Road 174".
fn ontario_municipal_name(county: &str, n: &str) -> String {
    let (name, status) = county.split_once('\t').unwrap_or((county, ""));
    let titled: String = name
        .split(' ')
        .map(|w| {
            let mut c = w.chars();
            c.next().map_or(String::new(), |f| f.to_string() + &c.as_str().to_lowercase())
        })
        .collect::<Vec<_>>()
        .join(" ");
    match status {
        "REGION" => format!("Regional Road {n}"),
        "COUNTY" | "UNITED COUNTIES" => format!("County Road {n}"),
        "DISTRICT" => format!("District Road {n}"),
        "HIGHWAY" if !titled.is_empty() => format!("{titled} Highway {n}"),
        _ if !titled.is_empty() => format!("{titled} Road {n}"),
        _ => format!("Road {n}"),
    }
}

/// Guidance over a routing file.
pub struct Guide<'g, 'a> {
    g: &'g Routing<'a>,
}

/// How far short of where a route leaves the freeway the exit it leaves
/// by may be numbered, metres.
const TAKEN_SHORT: f64 = 600.0;

fn mainline(e: &Edge) -> bool {
    e.flags & EDGE_LIMITED_ACCESS != 0 && e.flags & EDGE_LINK == 0
}

impl<'g, 'a> Guide<'g, 'a> {
    pub fn new(g: &'g Routing<'a>) -> Self {
        Guide { g }
    }

    fn exits_at(&self, v: u32) -> impl Iterator<Item = usize> + '_ {
        self.g.exits_at(v)
    }

    pub fn exit_string(&self, offset: u32) -> &'a str {
        string(self.g.exit_strings, offset)
    }

    /// The exit at `v` on a freeway heading `bearing`: its corridor runs
    /// that way. Where routes run together, the exit as the route the
    /// driver keeps to has it: the one carrying on past `v` by `after`,
    /// or leaving by it, the one driven before (`before`).
    fn exit_heading(&self, v: u32, bearing: f64, before: u32, after: u32) -> Option<usize> {
        let corridor_of = |i: usize| {
            let k = self.g.corridors.partition_point(|c| c.exits[1] <= i as u32);
            self.g.corridors.get(k).filter(|c| (c.exits[0]..c.exits[1]).contains(&(i as u32)))
        };
        let candidates: Vec<usize> = self
            .exits_at(v)
            .filter(|&i| {
                corridor_of(i).is_none_or(|c| {
                    let cardinal = match c.direction {
                        b'N' => 0.0,
                        b'E' => 90.0,
                        b'S' => 180.0,
                        _ => 270.0,
                    };
                    let d = (cardinal - bearing).rem_euclid(360.0);
                    d.min(360.0 - d) < 90.0
                }) && self.g.exits[i].kind != u8::MAX
            })
            .collect();
        let kept = if mainline(self.g.edge_of(after)) { after } else { before };
        let (e, _) = self.g.segment_edge(kept);
        let routes = decode_routes(self.g.str(self.g.ways[self.g.edges[e as usize].way as usize].routes));
        candidates
            .iter()
            .copied()
            .find(|&i| corridor_of(i).is_some_and(|c| routes.iter().any(|r| r.kind == c.kind && r.number == self.exit_string(c.number))))
            .or(candidates.first().copied())
    }

    /// The freeway exits along a route, and whether it takes each: the one
    /// at the vertex the route leaves the freeway by, or else the last
    /// before it, as where an exit's numbered node is short of its ramp.
    pub fn exits(&self, r: &Route) -> Vec<Passed> {
        let mut out: Vec<Passed> = Vec::new();
        for i in 0..r.segments.len().saturating_sub(1) {
            let (a, b) = (r.segments[i], r.segments[i + 1]);
            if !mainline(self.g.edge_of(a)) {
                continue;
            }
            let (_, v) = self.g.ends(a);
            let at = r.segment_end[i];
            let leaves = !mainline(self.g.edge_of(b));
            let heading = r.at((at - 30.0).max(0.0)).1;
            match self.exit_heading(v, heading, a, b) {
                Some(e) => out.push(Passed { at, exit: e, taken: leaves }),
                None if leaves => {
                    if let Some(x) = out.last_mut().filter(|x| !x.taken && at - x.at < TAKEN_SHORT) {
                        x.taken = true;
                    }
                }
                None => {}
            }
        }
        out
    }

    /// The roundabout entered after segment `i` and left by segment `out`:
    /// round its ring from the way in, every exit's direction from its
    /// middle.
    fn roundabout(&self, r: &Route, i: usize, out: usize) -> Option<Roundabout> {
        let g = self.g;
        let entry = *r.segments.get(i + 1)?;
        let leave = *r.segments.get(out)?;
        let (v, _) = g.ends(entry);
        let on_ring = |s: u32| g.edge_of(s).flags & EDGE_ROUNDABOUT != 0;
        let mut ring = vec![entry];
        while g.ends(*ring.last().unwrap()).1 != v && ring.len() < 64 {
            let Some(t) = g.turns_from(*ring.last().unwrap()).find(|&t| on_ring(t)) else { break };
            ring.push(t);
        }
        let points: Vec<[i32; 2]> = ring.iter().flat_map(|&s| crate::plan::segment_points(g, s)).collect();
        let n = points.len() as f64;
        let mid = [
            (points.iter().map(|p| p[0] as f64).sum::<f64>() / n).round() as i32,
            (points.iter().map(|p| p[1] as f64).sum::<f64>() / n).round() as i32,
        ];
        // Each leg's way from the middle: where its road is a little
        // beyond the ring, as legs flare in to meet it.
        let reach = points.iter().map(|&p| crate::plan::meters(mid, p)).fold(0.0, f64::max) + 30.0;
        let out_to = |pts: &[[i32; 2]]| pts.iter().find(|&&p| crate::plan::meters(mid, p) >= reach).or(pts.last()).copied();
        let mut back = crate::plan::segment_points(g, r.segments[i]);
        back.reverse();
        let way_in = bearing(mid, out_to(&back)?);
        let mut exits = Vec::new();
        let mut taken = None;
        for (k, &s) in ring.iter().enumerate() {
            for t in g.turns_from(s).filter(|&t| !on_ring(t)) {
                if g.original(t) == g.original(leave) && k + i + 2 == out {
                    taken = Some(exits.len());
                }
                exits.push((bearing(mid, out_to(&crate::plan::segment_points(g, t))?) - way_in + 180.0).rem_euclid(360.0));
            }
        }
        Some(Roundabout { exits, taken: taken?, clockwise: g.vertices[v as usize].flags & VERTEX_LEFT_HAND != 0, lanes: None })
    }

    /// The other ways on from where `a` ends: (segment, turn angle).
    fn options(&self, a: u32) -> Vec<(u32, f64)> {
        self.g
            .turns_from(a)
            .filter(|&t| self.g.original(t) != self.g.original(a) ^ 1)
            .map(|t| (t, self.g.turn_angle(a, t)))
            .collect()
    }

    /// The road on from segment `s`: its name, routes, the places it's
    /// signed to, and the street it's signed as.
    fn label(&self, s: u32) -> (String, Vec<Shield>, String, String) {
        let (e, back) = self.g.segment_edge(s);
        let w = &self.g.ways[self.g.edges[e as usize].way as usize];
        let d = back as usize;
        // Each destination apart, as ';' separates them (and '/' where
        // they're written as one), once: a sign's "Trowbridge Rd" and
        // `destination:street`'s "Trowbridge Road" are one.
        let apart = |v: &str| {
            let mut out: Vec<&str> = Vec::new();
            for part in v.split([';', '/']).map(str::trim).filter(|v| !v.is_empty()) {
                if !out.iter().any(|o| same_place(o, part)) {
                    out.push(part);
                }
            }
            out.join(" / ")
        };
        let signs = Legends::decode(self.g.str(w.destination[d]));
        let street = apart(&signs.streets.join(";"));
        let mut dest = apart(&signs.toward().join(";"));
        let dref = self.g.str(w.destination_ref[d]);
        // Its routes as its destination, where it gives no place: those it
        // names, not bare numbers of no network ("MEX 40;22;210").
        if !dref.is_empty() && dest.is_empty() && street.is_empty() {
            let named: Vec<&str> = dref.split(';').map(str::trim).filter(|r| r.chars().any(|c| c.is_alphabetic())).collect();
            dest = apart(&named.join(";"));
        }
        let mut routes: Vec<Shield> = decode_routes(self.g.str(w.routes)).into_iter().filter(|r| !r.number.is_empty()).collect();
        // A ramp is signed for the routes it leads to.
        if routes.is_empty() && self.g.edges[e as usize].flags & EDGE_LINK != 0 {
            routes = annaiki_format::signs::routes_in(dref, self.place(self.g.edges[e as usize].from));
        }
        (self.g.str(w.name).to_owned(), routes, dest, street)
    }

    /// The place vertex `v` is signed by, as its ISO 3166 code.
    fn place(&self, v: u32) -> &str {
        match self.g.region(v) {
            "" => annaiki_format::conventions::country_at(self.g.vertices[v as usize].coord),
            p => p,
        }
    }

    /// Routes signed "TO" on the road on from segment `s`.
    fn signed_to(&self, s: u32) -> Vec<Shield> {
        let (e, back) = self.g.segment_edge(s);
        let w = &self.g.ways[self.g.edges[e as usize].way as usize];
        decode_routes(self.g.str(w.destination_to[back as usize])).into_iter().filter(|r| !r.number.is_empty()).collect()
    }

    /// What the road on from segment `s` is called and signed as, sign by
    /// sign, for matching to lanes' signs.
    fn signs(&self, s: u32) -> Vec<String> {
        let (e, back) = self.g.segment_edge(s);
        let w = &self.g.ways[self.g.edges[e as usize].way as usize];
        let d = back as usize;
        let mut out: Vec<String> = Legends::decode(self.g.str(w.destination[d])).all().map(str::to_owned).collect();
        out.extend(self.g.str(w.destination_ref[d]).split(';').map(|v| v.trim().to_owned()));
        out.push(self.g.str(w.name).to_owned());
        out.extend(decode_routes(self.g.str(w.routes)).into_iter().chain(self.signed_to(s)).map(|r| r.number));
        out.retain(|v| !v.is_empty());
        out
    }

    fn way_of(&self, s: u32) -> (&'a WayInfo, usize, &'a Edge) {
        let (e, back) = self.g.segment_edge(s);
        let edge = &self.g.edges[e as usize];
        (&self.g.ways[edge.way as usize], back as usize, edge)
    }

    /// The lanes approaching the end of segment `i` of the route: those
    /// tagged on the road there, for the junction it ends at; else on the
    /// road before it, back across a short stretch (as across a divided
    /// road's median) or across splits with no other road, the lanes the
    /// same. `leaving`: the route turns off the road there onto a one-way
    /// road forking from it, as a slip lane, where a road's lanes count as
    /// for that junction too. Along a road with a centre turn lane, that
    /// lane and the others unmarked.
    fn approach_lanes(&self, r: &Route, i: usize, leaving: bool) -> Approach {
        let g = self.g;
        let at = r.segment_end[i];
        let begins = |j: usize| if j == 0 { 0.0 } else { r.segment_end[j - 1] };
        let mut j = i;
        let mut passed: Vec<u8> = Vec::new();
        let found = loop {
            let (w, d, edge) = self.way_of(r.segments[j]);
            let tag = g.str(w.turn_lanes[d]);
            let on = if d == 1 { EDGE_WAY_BEFORE } else { EDGE_WAY_ON };
            let ends = edge.flags & on == 0;
            if !tag.is_empty() {
                if ends || (j == i && leaving) {
                    break Some((j, parse_lanes(tag)));
                }
                if j == i && w.flags[d] & WAY_CENTRE_LANE != 0 {
                    // The centre lane, turned from anywhere along it.
                    let lanes = parse_lanes(tag);
                    let left_hand = g.vertices[g.ends(r.segments[i]).1 as usize].flags & VERTEX_LEFT_HAND != 0;
                    let centre = if left_hand { lanes.len() - 1 } else { 0 };
                    break Some((j, lanes.iter().enumerate().map(|(k, &l)| if k == centre { l } else { 0 }).collect()));
                }
                break None;
            }
            if j == 0 {
                break None;
            }
            let back = at - begins(j);
            let plain = g.vertices[g.ends(r.segments[j]).0 as usize].roads == 2;
            if back > 60.0 && !(plain && back <= PLAIN_REACH) {
                break None;
            }
            passed.push(w.lanes[d]);
            j -= 1;
        };
        let Some((j, raw)) = found else { return self.added_for_exit(r, i).unwrap_or_default() };
        if passed.iter().any(|&n| n != 0 && n as usize != raw.len()) {
            return Approach::default();
        }
        let (w, d, _) = self.way_of(r.segments[j]);
        let destinations: Vec<Legends> = if g.str(w.destination_lanes[d]).is_empty() {
            Vec::new()
        } else {
            g.str(w.destination_lanes[d]).split('|').map(Legends::decode).collect()
        };
        // Back to where this road's lanes begin: as far as the route stays
        // on roads tagged the same.
        let tag = w.turn_lanes[d];
        let mut k = j;
        while k > 0 {
            let (pw, pd, _) = self.way_of(r.segments[k - 1]);
            if pw.turn_lanes[pd] != tag {
                break;
            }
            k -= 1;
        }
        let before = if k == 0 { 0 } else { self.way_of(r.segments[k - 1]).0.lanes[self.way_of(r.segments[k - 1]).1] };
        // And to where lane changes are barred from.
        let mut c = i + 1;
        while c > 0 {
            let (cw, cd, _) = self.way_of(r.segments[c - 1]);
            if cw.flags[cd] & WAY_NO_CHANGE == 0 {
                break;
            }
            c -= 1;
        }
        let left_hand = g.vertices[g.ends(r.segments[i]).1 as usize].flags & VERTEX_LEFT_HAND != 0;
        let centre = (w.flags[d] & WAY_CENTRE_LANE != 0 && !raw.is_empty()).then(|| if left_hand { raw.len() - 1 } else { 0 });
        Approach {
            raw,
            reserved: w.reserved[d],
            destinations,
            start: at - begins(k),
            no_change: if c == i + 1 { 0.0 } else { at - begins(c) },
            before,
            centre,
        }
    }

    /// A freeway's lanes before an exit, where none are marked: by their
    /// count, where a lane is added before the exit and as many leave by
    /// the ramp as the freeway loses past it, the outer lanes the ramp's.
    fn added_for_exit(&self, r: &Route, i: usize) -> Option<Approach> {
        let g = self.g;
        let a = r.segments[i];
        let (w, d, edge) = self.way_of(a);
        let mainline = |e: &Edge| e.flags & EDGE_LIMITED_ACCESS != 0 && e.flags & EDGE_LINK == 0;
        let n = w.lanes[d];
        if !mainline(edge) || n < 2 {
            return None;
        }
        let outs: Vec<u32> = g.turns_from(a).filter(|&t| g.drivable(t) && g.original(t) != g.original(a) ^ 1).collect();
        let [x, y] = outs[..] else { return None };
        let (on, ramp) = if mainline(g.edge_of(x)) && g.edge_of(y).flags & EDGE_LINK != 0 { (x, y) } else { (y, x) };
        if !mainline(g.edge_of(on)) || g.edge_of(ramp).flags & EDGE_LINK == 0 {
            return None;
        }
        let lanes = |s: u32| self.way_of(s).0.lanes[self.way_of(s).1];
        let (m, k) = (lanes(on), lanes(ramp).max(1));
        if m == 0 || n != m + k {
            return None;
        }
        // Back to where the lane's added.
        let begins = |j: usize| if j == 0 { 0.0 } else { r.segment_end[j - 1] };
        let mut j = i;
        while j > 0 && lanes(r.segments[j - 1]) == n && g.str(self.way_of(r.segments[j - 1]).0.turn_lanes[self.way_of(r.segments[j - 1]).1]).is_empty() {
            j -= 1;
        }
        let before = if j == 0 { 0 } else { lanes(r.segments[j - 1]) };
        if before == 0 || before >= n {
            return None;
        }
        let right = g.turn_angle(a, ramp) > g.turn_angle(a, on);
        let toward = if right { LANE_SLIGHT_RIGHT } else { LANE_SLIGHT_LEFT };
        // Marked as the freeway's and the ramp's: a ramp leaving nearly
        // straight is no turn to take from an unmarked outer lane.
        let raw: Vec<u16> = (0..n as usize)
            .map(|l| if (right && l >= (n - k) as usize) || (!right && l < k as usize) { toward } else { LANE_THROUGH })
            .collect();
        Some(Approach { raw, reserved: 0, destinations: Vec::new(), start: r.segment_end[i] - begins(j), no_change: 0.0, before, centre: None })
    }

    /// The lanes for option `chosen` of `options` (turn angles) at vertex
    /// `v`, by their marks and, where each option's `signs` are given, by
    /// what each lane is signed to. None where fewer than two lanes are
    /// known.
    fn lanes_for(&self, a: &Approach, v: u32, options: &[f64], chosen: usize, signs: &[Vec<String>], fit: bool) -> Option<Vec<Lane>> {
        if a.raw.len() < 2 {
            return None;
        }
        let left_hand = self.g.vertices[v as usize].flags & VERTEX_LEFT_HAND != 0;
        let lanes = lane_guide(&a.raw, a.reserved, options, chosen, left_hand, fit);
        if a.destinations.len() != a.raw.len() || signs.len() != options.len() {
            return Some(lanes);
        }
        let destinations: Vec<Vec<String>> = a.destinations.iter().map(|l| l.all().map(str::to_owned).collect()).collect();
        Some(with_signed(lanes, &a.raw, a.reserved, &signed_lanes(&destinations, signs), options, chosen))
    }

    /// Whether staying on the freeway past the end of segment `i` (onto
    /// `b`, of `options`) leaves a lane that went on before to the ramp
    /// alone: an exit only lane, not one added for the exit.
    fn exit_only(&self, r: &Route, i: usize, options: &[(u32, f64)], b: u32) -> bool {
        let a = self.approach_lanes(r, i, false);
        if (a.before as usize) < a.raw.len() {
            return false;
        }
        let v = self.g.ends(r.segments[i]).1;
        let angles: Vec<f64> = options.iter().map(|o| o.1).collect();
        let signs: Vec<Vec<String>> = options.iter().map(|o| self.signs(o.0)).collect();
        let chosen = options.iter().position(|o| o.0 == b).unwrap_or(0);
        self.lanes_for(&a, v, &angles, chosen, &signs, true)
            .is_some_and(|l| l.iter().any(Lane::valid) && l.iter().any(|l| !l.valid() && !l.reserved))
    }

    /// Whether `b` forks off the road `a` is on, which goes on past it,
    /// as a one-way road (a slip lane, a ramp).
    fn slip_off(&self, a: u32, b: u32) -> bool {
        let (_, d, ea) = self.way_of(a);
        let (_, bd, eb) = self.way_of(b);
        let on = if d == 1 { EDGE_WAY_BEFORE } else { EDGE_WAY_ON };
        ea.flags & on != 0 && eb.way != ea.way && eb.speed[1 - bd] == 0 && eb.class != CLASS_SERVICE
    }

    pub fn steps(&self, r: &Route) -> Vec<Step> {
        let g = self.g;
        let n = r.segments.len();
        let mut steps = Vec::new();
        // Steps that only keep off an exit only lane.
        let mut exit_only: Vec<usize> = Vec::new();
        let (name, routes, destination, street) = self.label(r.segments[0]);
        steps.push(Step {
            kind: Kind::Depart,
            at: 0.0,
            index: 0,
            vertex: g.ends(r.segments[0]).0,
            name,
            routes,
            destination,
            street,
            to_routes: Vec::new(),
            exit: String::new(),
            lanes: Vec::new(),
            roundabout: None,
            advance: 0.0,
            until: 0.0,
            freeway: false,
            bearing: start_bearing(r),
            turn: 0.0,
        });
        if r.turn_round {
            let first = &steps[0];
            steps.push(Step { kind: Kind::UTurn, turn: 180.0, ..first.clone() });
        }
        let mut i = 0;
        while i + 1 < n {
            let (a, b) = (r.segments[i], r.segments[i + 1]);
            let (ea, eb) = (g.edge_of(a), g.edge_of(b));
            let (_, v) = g.ends(a);
            let options = self.options(a);
            let angle = g.turn_angle(a, b);
            let uturn = g.original(b) == g.original(a) ^ 1;
            let mut skip_to = i + 1;
            let kind = if uturn {
                Some(Kind::UTurn)
            } else if eb.flags & EDGE_ROUNDABOUT != 0 && ea.flags & EDGE_ROUNDABOUT == 0 {
                // Round to where it leaves, counting the exits passed.
                let mut exits = 0u8;
                let mut j = i + 1;
                while j + 1 < n && g.edge_of(r.segments[j]).flags & EDGE_ROUNDABOUT != 0 {
                    let s = r.segments[j];
                    let off = self.options(s).iter().filter(|(t, _)| g.edge_of(*t).flags & EDGE_ROUNDABOUT == 0).count();
                    if off > 0 {
                        exits = exits.saturating_add(1);
                    }
                    j += 1;
                }
                skip_to = j;
                Some(Kind::Roundabout(exits.max(1)))
            } else if eb.class == CLASS_FERRY && ea.class != CLASS_FERRY {
                Some(Kind::Ferry)
            } else if options.len() <= 1 {
                None
            } else if mainline(ea) && mainline(eb) && options.iter().all(|(t, _)| *t == b || !mainline(g.edge_of(*t))) {
                // Staying on the freeway past its ramps: a step only where a
                // lane that went on before leaves by the ramp, exit only.
                let ramp = options.iter().filter(|(t, _)| *t != b).map(|o| o.1).next().unwrap_or(0.0);
                let keep = self.exit_only(r, i, &options, b).then_some(Kind::Keep(ramp > angle));
                if keep.is_some() {
                    exit_only.push(steps.len());
                }
                keep
            } else if mainline(ea) && eb.flags & EDGE_LINK != 0 {
                // Off the freeway: to the side of the road carrying on.
                let main = options.iter().filter(|(t, _)| mainline(g.edge_of(*t))).map(|o| o.1).next().unwrap_or(0.0);
                Some(Kind::Exit(angle < main))
            } else {
                let near: Vec<&(u32, f64)> =
                    options.iter().filter(|(t, a)| a.abs() < 35.0 && g.edge_of(*t).class != CLASS_SERVICE).collect();
                // Straight on along its road past slip lanes leaving it: no
                // fork to tell of.
                let past_slips = angle.abs() < 35.0
                    && eb.flags & EDGE_LINK == 0
                    && self.label(a).0 == self.label(b).0
                    && near.iter().any(|(t, _)| *t != b)
                    && near.iter().all(|(t, o)| *t == b || (g.edge_of(*t).flags & EDGE_LINK != 0 && o.abs() > angle.abs()));
                if past_slips {
                    None
                } else if angle.abs() < 35.0 && near.len() >= 2 {
                    let left = near.iter().all(|o| o.1 >= angle - 0.5);
                    let right = near.iter().all(|o| o.1 <= angle + 0.5);
                    Some(if left { Kind::Keep(true) } else if right { Kind::Keep(false) } else { Kind::Continue })
                } else {
                    // The obvious way: about straight, the others turning off
                    // (or only driveways and lots).
                    let others = options.iter().filter(|(t, _)| *t != b && (g.edge_of(*t).class != CLASS_SERVICE || eb.class == CLASS_SERVICE));
                    let obvious = angle.abs() < 40.0 && others.clone().all(|o| o.1.abs() > angle.abs() + 25.0);
                    (!obvious).then(|| Kind::Turn(Direction::of(angle)))
                }
            };
            // Forks in quick succession onto the same road, as across a toll
            // or border plaza's booths, are the step before's to make, and
            // it lasts until they're passed; a fork onto another road (a ramp
            // just after a turn) is its own.
            let folded = kind.is_some_and(|k| {
                let Some(prev) = steps.last().filter(|_| steps.len() > 1) else { return false };
                if !matches!(k, Kind::Keep(_) | Kind::Continue) || r.segment_end[i] - prev.at > 60.0 {
                    return false;
                }
                let (name, routes, ..) = self.label(b);
                name == prev.name && routes == prev.routes
            });
            let kind = if folded {
                if let Some(prev) = steps.last_mut() {
                    prev.until = prev.until.max(r.segment_end[i]);
                }
                None
            } else {
                kind
            };
            if let Some(kind) = kind {
                let at = r.segment_end[i];
                let freeway = mainline(ea) && matches!(kind, Kind::Exit(_) | Kind::Keep(_) | Kind::Continue);
                let (mut name, mut routes, mut destination, mut street) = self.label(b);
                // A ramp's street is where it leads, one of its destinations.
                if eb.flags & EDGE_LINK != 0 && !street.is_empty() {
                    destination = [destination, std::mem::take(&mut street)].into_iter().filter(|d| !d.is_empty()).collect::<Vec<_>>().join(" / ");
                }
                let mut exit = String::new();
                // An exit's details belong to a fork only where it leaves the
                // road it's on: by a ramp, or onto other routes.
                let same_routes = {
                    let (_, ra, ..) = self.label(a);
                    !routes.is_empty() && routes.iter().any(|x| ra.iter().any(|y| y.kind == x.kind && y.number == x.number))
                };
                let leaves = matches!(kind, Kind::Exit(_)) || (matches!(kind, Kind::Keep(_)) && (eb.flags & EDGE_LINK != 0 || !same_routes));
                if let Some(e) = self.exit_heading(v, r.at((at - 30.0).max(0.0)).1, a, b).filter(|_| leaves) {
                    // What the exit's signs say: its number, the routes it
                    // reaches and where they go.
                    let ex = &g.exits[e];
                    exit = self.exit_string(ex.number).to_owned();
                    if destination.is_empty() {
                        destination = self.exit_string(ex.text).to_owned();
                    }
                    // A ramp's own ref is unreliable; a freeway's isn't.
                    let reached: Vec<Shield> = decode_routes(self.exit_string(ex.routes)).into_iter().filter(|r| !r.number.is_empty()).collect();
                    if !reached.is_empty() && (eb.flags & EDGE_LINK != 0 || routes.is_empty()) {
                        routes = reached;
                    }
                }
                if matches!(kind, Kind::Roundabout(_)) {
                    (name, routes, destination, street) = self.label(r.segments[skip_to.min(n - 1)]);
                }
                // An unsigned ramp: named for the road it leads to.
                if eb.flags & EDGE_LINK != 0 && name.is_empty() && routes.is_empty() && destination.is_empty()
                    && let Some(&s) = r.segments[i + 1..].iter().find(|&&s| g.edge_of(s).flags & EDGE_LINK == 0) {
                        let (n2, r2, ..) = self.label(s);
                        (name, routes) = (n2, r2);
                    }
                let mut roundabout = if matches!(kind, Kind::Roundabout(_)) { self.roundabout(r, i, skip_to) } else { None };
                let onto = r.segments[skip_to.min(n - 1)];
                // An exit number the ramp's signs give: a split ramp's own
                // (12A of exit 12).
                let jref = g.str(self.way_of(b).0.junction_ref);
                if !jref.is_empty() && eb.flags & EDGE_LINK != 0 && matches!(kind, Kind::Exit(_) | Kind::Keep(_)) && (exit.is_empty() || jref.starts_with(exit.as_str())) {
                    exit = jref.to_owned();
                }
                let leaving = roundabout.is_none() && self.slip_off(a, b);
                let mut approach = self.approach_lanes(r, i, leaving);
                // A centre turn lane is no lane of a junction with no turn
                // to its side: past it, as across a ramp's end, it's left out.
                if let Some(c) = approach.centre {
                    let left_hand = g.vertices[v as usize].flags & VERTEX_LEFT_HAND != 0;
                    if !options.iter().any(|o| if left_hand { o.1 > 20.0 } else { o.1 < -20.0 }) {
                        approach.raw.remove(c);
                        if approach.destinations.len() > c {
                            approach.destinations.remove(c);
                        }
                        if c < 15 {
                            let low = approach.reserved & ((1u16 << c) - 1);
                            approach.reserved = low | (approach.reserved >> (c + 1)) << c;
                        }
                        approach.centre = None;
                    }
                }
                let lanes = match &mut roundabout {
                    Some(rb) => self.lanes_for(&approach, v, &rb.turns(), rb.taken, &[], false).inspect(|_| {
                        rb.lanes = roundabout_lanes(&approach.raw, &rb.turns(), g.vertices[v as usize].flags & VERTEX_LEFT_HAND != 0);
                    }),
                    None => {
                        let angles: Vec<f64> = options.iter().map(|o| o.1).collect();
                        let signs: Vec<Vec<String>> = options.iter().map(|o| self.signs(o.0)).collect();
                        let chosen = options.iter().position(|o| o.0 == b).unwrap_or(0);
                        self.lanes_for(&approach, v, &angles, chosen, &signs, true)
                    }
                }
                .unwrap_or_default();
                // Lanes for a slip lane forking from a road that goes on
                // are only its if they lead off from its side.
                let lanes = if leaving && !lanes.is_empty() {
                    let outer = if angle > 0.0 { lanes.last() } else { lanes.first() };
                    if outer.is_some_and(Lane::valid) { lanes } else { Vec::new() }
                } else {
                    lanes
                };
                // What the lanes taken are signed for, where the road on says
                // nothing (a ramp's end, its lanes each a way), each kind of
                // legend as signs give it: the places it's toward, the street
                // it is, its routes with their directions.
                if approach.destinations.len() == lanes.len() {
                    let taken: Vec<&Legends> = lanes.iter().zip(&approach.destinations).filter(|(l, _)| l.valid()).map(|(_, d)| d).collect();
                    let agreed = |kind: fn(&Legends) -> &Vec<String>| -> Option<String> {
                        let first = kind(taken.first()?);
                        (!first.is_empty() && taken.iter().all(|d| kind(d) == first)).then(|| first.join(" / "))
                    };
                    if destination.is_empty()
                        && let Some(places) = agreed(|l| &l.places)
                    {
                        destination = places;
                    }
                    if street.is_empty()
                        && let Some(signed) = agreed(|l| &l.streets)
                    {
                        street = signed;
                    }
                    if let Some(refs) = agreed(|l| &l.refs) {
                        if routes.is_empty() {
                            routes = annaiki_format::signs::routes_in(&refs.replace(" / ", ";"), self.place(v));
                        }
                        take_directions(&refs, &mut routes);
                    }
                }
                take_directions(&destination, &mut routes);
                let (e, back) = g.segment_edge(a);
                let reach = condition_a(g.edges[e as usize].speed[back as usize] as f64 / 0.8);
                // In lane before lane changes are barred.
                let barred = if approach.no_change > 0.0 { approach.no_change + reach } else { 0.0 };
                let advance = if freeway { FREEWAY_ADVANCE } else { reach.max(approach.start) }.max(barred);
                steps.push(Step {
                    kind,
                    at,
                    index: i,
                    vertex: v,
                    name,
                    routes,
                    destination,
                    street,
                    to_routes: self.signed_to(onto),
                    exit,
                    lanes,
                    advance,
                    until: if matches!(kind, Kind::Roundabout(_)) { r.segment_end[skip_to - 1] } else { at },
                    freeway,
                    bearing: r.at(at + 20.0).1,
                    turn: if matches!(kind, Kind::Roundabout(_)) {
                        turn_degrees(g.headings[a as usize][1], g.headings[r.segments[skip_to.min(n - 1)] as usize][0])
                    } else {
                        angle
                    },
                    roundabout,
                });
            }
            i = skip_to;
        }
        let last = *r.segments.last().unwrap();
        let (name, routes, destination, street) = self.label(last);
        steps.push(Step {
            kind: Kind::Arrive(match r.arrive_side {
                1 => Some(false),
                -1 => Some(true),
                _ => None,
            }),
            at: r.meters,
            index: n - 1,
            vertex: g.ends(last).1,
            name,
            routes,
            destination,
            street,
            to_routes: Vec::new(),
            exit: String::new(),
            lanes: Vec::new(),
            roundabout: None,
            advance: 0.0,
            until: r.meters,
            freeway: false,
            bearing: 0.0,
            turn: 0.0,
        });
        // An exit only lane is kept off anyway where the next freeway step,
        // announced by then, leaves to the other side.
        for &k in exit_only.iter().rev() {
            let (Kind::Keep(left), Some(next)) = (steps[k].kind, steps.get(k + 1)) else { continue };
            let away = match next.kind {
                Kind::Exit(l) | Kind::Keep(l) => l == left,
                _ => false,
            };
            if away && next.freeway && next.at - next.advance <= steps[k].at {
                steps.remove(k);
            }
        }
        self.turnarounds(r, &mut steps);
        for k in 1..steps.len() {
            let gap = steps[k].at - steps[k - 1].at;
            steps[k].advance = steps[k].advance.min(gap).max(0.0);
        }
        self.set_up_next(&mut steps);
        steps
    }

    /// A turnaround by way of a crossover, as through a divided road's
    /// median (Michigan's "Michigan left") or between frontage roads: the
    /// steps into it and round it, back onto the road it left going the
    /// other way, become one U-turn, made where the road's left and lasting
    /// until it's back on it.
    fn turnarounds(&self, r: &Route, steps: &mut Vec<Step>) {
        let around = |k: &Kind| matches!(k, Kind::Turn(_) | Kind::Keep(_) | Kind::Continue);
        let mut k = 1;
        while k + 1 < steps.len() {
            let first = &steps[k];
            if !around(&first.kind) || first.freeway {
                k += 1;
                continue;
            }
            let (name, routes, ..) = self.label(r.segments[first.index]);
            let (from, heading) = r.at((first.at - 15.0).max(0.0));
            let same = |s: usize| {
                let (n, rs, ..) = self.label(r.segments[s]);
                (!name.is_empty() && n == name) || (!routes.is_empty() && rs == routes)
            };
            let back = |d: f64| ((r.at(d.min(r.meters)).1 - heading + 540.0).rem_euclid(360.0) - 180.0).abs() > 160.0;
            let mut end = None;
            let mut d = first.at + 10.0;
            while d < (first.at + TURNAROUND).min(r.meters - 20.0) {
                if steps.iter().any(|s| s.at > first.at && s.at <= d && !around(&s.kind)) {
                    break;
                }
                if back(d) && back(d + 20.0) && same(r.segment_at(d + 1.0)) && crate::plan::meters(from, r.at(d).0) < 120.0 {
                    end = Some(d);
                    break;
                }
                d += 5.0;
            }
            let Some(end) = end else {
                k += 1;
                continue;
            };
            let inside = steps[k + 1..].iter().take_while(|s| s.at <= end).count();
            let turned: f64 = steps[k..=k + inside].iter().map(|s| s.turn).sum();
            let (name, routes, destination, street) = self.label(r.segments[r.segment_at(end + 1.0)]);
            let u = &mut steps[k];
            *u = Step { kind: Kind::UTurn, turn: 180f64.copysign(turned), until: end, name, routes, destination, street, ..u.clone() };
            steps.drain(k + 1..=k + inside);
            k += 1;
        }
    }

    /// Where another step follows close behind, a step's lanes narrowed to
    /// those on that step's side, as many as it has lanes for.
    fn set_up_next(&self, steps: &mut [Step]) {
        for k in 1..steps.len().saturating_sub(1) {
            let (a, b) = steps.split_at_mut(k + 1);
            let (this, next) = (&mut a[k], &b[0]);
            let gap = next.at - this.at;
            let close = if matches!(next.kind, Kind::Arrive(_)) { 150.0 } else { (next.advance + 1.0).min(300.0) };
            if gap > close {
                continue;
            }
            let right = match next.kind {
                Kind::Turn(_) if next.turn.abs() >= 20.0 => next.turn > 0.0,
                Kind::Keep(left) | Kind::Exit(left) => !left,
                Kind::Arrive(Some(left)) => !left,
                Kind::UTurn => self.g.vertices[next.vertex as usize].flags & VERTEX_LEFT_HAND != 0,
                _ => continue,
            };
            let valid: Vec<usize> = (0..this.lanes.len()).filter(|&i| this.lanes[i].valid()).collect();
            let keep = next.lanes.iter().filter(|l| l.valid()).count().max(1);
            if valid.len() <= keep {
                continue;
            }
            let dropped = if right { &valid[..valid.len() - keep] } else { &valid[keep..] };
            for &i in dropped {
                this.lanes[i].taken = 0;
            }
        }
    }

    /// One line of instruction for a step, its road as signed, by name or
    /// else by its route.
    pub fn describe(&self, s: &Step) -> String {
        let onto = if !s.street.is_empty() {
            s.street.clone()
        } else if !s.name.is_empty() {
            s.name.clone()
        } else if let Some(r) = s.routes.first() {
            route_name_in(r, self.g.region(s.vertex))
        } else {
            String::new()
        };
        let toward_places = if s.destination.is_empty() { String::new() } else { format!(" toward {}", s.destination) };
        // Onto a route, not also toward it.
        let toward = if !onto.is_empty() && restates_routes(&s.destination, &s.routes) { String::new() } else { toward_places.clone() };
        // An exit's toward the street it's signed for, where it names no place.
        let toward_all = if s.destination.is_empty() && !s.street.is_empty() { format!(" toward {}", s.street) } else { toward_places };
        let onto_words = if onto.is_empty() { String::new() } else { format!(" onto {onto}") };
        let side = |left: bool| if left { "left" } else { "right" };
        match s.kind {
            Kind::Depart => {
                let way = ["north", "northeast", "east", "southeast", "south", "southwest", "west", "northwest"][((s.bearing + 22.5).rem_euclid(360.0) / 45.0) as usize % 8];
                if onto.is_empty() { format!("Head {way}") } else { format!("Head {way} on {onto}") }
            }
            Kind::Turn(d) => format!("Turn {}{onto_words}{toward}", d.words()),
            Kind::Continue => format!("Continue straight{onto_words}{toward}"),
            Kind::Keep(l) => format!("Keep {}{onto_words}{toward}", side(l)),
            Kind::Exit(l) => {
                let number = if s.exit.is_empty() { String::new() } else { format!(" {}", s.exit) };
                format!("Take exit{number} on the {}{toward_all}", side(l))
            }
            Kind::Roundabout(n) => format!("At the roundabout, take exit {n}{onto_words}"),
            Kind::UTurn => "Make a U-turn".to_owned(),
            Kind::Ferry => format!("Take the ferry{onto_words}"),
            Kind::Arrive(None) => "Arrive at your destination".to_owned(),
            Kind::Arrive(Some(l)) => format!("Arrive at your destination, on the {}", side(l)),
        }
    }
}

/// Each name, destination and exit's text the routing file gives in the
/// Latin alphabet, and that: destinations as guidance gives them, each
/// apart.
pub fn latin_names<'a>(g: &Routing<'a>) -> std::collections::HashMap<String, &'a str> {
    let mut m = std::collections::HashMap::new();
    let apart = |v: &str| v.split([';', '/']).map(str::trim).filter(|v| !v.is_empty()).collect::<Vec<_>>().join(" / ");
    // Ways and exits looked at only where they have such a text.
    for (l, w) in g.way_latin.iter().zip(0..).filter(|(l, _)| **l != [0; 3]).filter_map(|(l, i)| Some((l, g.ways.get(i)?))) {
        if l[0] != 0 {
            m.insert(g.str(w.name).to_owned(), g.str(l[0]));
        }
        for d in 0..2 {
            if l[1 + d] != 0 {
                let signs = Legends::decode(g.str(w.destination[d]));
                m.entry(apart(&signs.toward().join(";"))).or_insert(g.str(l[1 + d]));
            }
        }
    }
    for (&l, e) in g.exit_latin.iter().zip(0..).filter(|(l, _)| **l != 0).filter_map(|(l, i)| Some((l, g.exits.get(i)?))) {
        m.insert(string(g.exit_strings, e.text).to_owned(), string(g.exit_strings, l));
    }
    m
}

/// Lanes as text, for logs: arrows, the route's in brackets, reserved
/// lanes marked ◇.
pub fn lanes_text(lanes: &[Lane]) -> String {
    lanes
        .iter()
        .map(|l| {
            let mut s = String::new();
            for (bit, c) in [
                (LANE_SHARP_LEFT, "↙"),
                (LANE_LEFT, "←"),
                (LANE_SLIGHT_LEFT, "↖"),
                (LANE_THROUGH, "↑"),
                (LANE_SLIGHT_RIGHT, "↗"),
                (LANE_RIGHT, "→"),
                (LANE_SHARP_RIGHT, "↘"),
                (LANE_REVERSE, "↶"),
            ] {
                if l.arrows & bit != 0 {
                    s.push_str(c);
                }
            }
            if s.is_empty() {
                s.push('·');
            }
            if l.reserved {
                s.insert(0, '◇');
            }
            if l.valid() { format!("[{s}]") } else { s }
        })
        .collect::<Vec<_>>()
        .join(" ")
}

/// Heading at a route's start, for logs.
pub fn start_bearing(r: &Route) -> f64 {
    if r.line.len() >= 2 { bearing(r.line[0], r.line[1]) } else { 0.0 }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn lanes_parse() {
        assert_eq!(parse_lanes("left|through;right|"), vec![LANE_LEFT, LANE_THROUGH | LANE_RIGHT, 0]);
        assert_eq!(parse_lanes(""), Vec::<u16>::new());
    }

    #[test]
    fn lanes_match() {
        // left | through | through;right at a crossroads: turning left uses
        // the first lane, going straight the middle two, right the last.
        let lanes = parse_lanes("left|through|through;right");
        let options = [-90.0, 2.0, 88.0];
        assert_eq!(lane_moves(&lanes, &options, 0, false), vec![LANE_LEFT, 0, 0]);
        assert_eq!(lane_moves(&lanes, &options, 1, false), vec![0, LANE_THROUGH, LANE_THROUGH]);
        // The shared lane leads right by its right arrow only.
        assert_eq!(lane_moves(&lanes, &options, 2, false), vec![0, 0, LANE_RIGHT]);
        // A freeway exit: none|none|slight_right, the ramp at 30°.
        let lanes = parse_lanes("none|none|slight_right");
        assert_eq!(lane_moves(&lanes, &[0.0, 30.0], 1, false), vec![0, 0, LANE_SLIGHT_RIGHT]);
        assert_eq!(lane_moves(&lanes, &[0.0, 30.0], 0, false), vec![LANE_THROUGH, LANE_THROUGH, 0]);
    }

    /// I-96 west's collector after US 23's exit 60B: `none|merge_to_left|
    /// slight_right`, signed `Lansing|none|Spencer Road;Brighton`, at its
    /// fork for Lansing (left) and Spencer Road.
    /// The lane merging into Lansing's leads there too: signed for neither
    /// way, it's as its marks say.
    #[test]
    fn a_merging_lane_signed_none() {
        let raw = parse_lanes("none|merge_to_left|slight_right");
        let options = [-4.0, 9.0];
        let signs = |v: &[&str]| v.iter().map(|s| s.to_string()).collect::<Vec<_>>();
        let lanes_signed = [signs(&["Lansing"]), signs(&["none"]), signs(&["Spencer Road", "Brighton"])];
        let roads = [signs(&["Lansing", "I 96 West"]), signs(&["Spencer Road", "Brighton"])];
        let signed = signed_lanes(&lanes_signed, &roads);
        let lanes = with_signed(lane_guide(&raw, 0, &options, 0, false, true), &raw, 0, &signed, &options, 0);
        assert_eq!(lanes.iter().map(Lane::valid).collect::<Vec<_>>(), [true, true, false]);
        let lanes = with_signed(lane_guide(&raw, 0, &options, 1, false, true), &raw, 0, &signed, &options, 1);
        assert_eq!(lanes.iter().map(Lane::valid).collect::<Vec<_>>(), [false, false, true]);
    }

    /// A place as a sign abbreviates it and as OSM spells it out.
    #[test]
    fn places_abbreviated_or_not() {
        assert!(same_place("Trowbridge Rd", "Trowbridge Road"));
        assert!(same_place("N Territorial Rd", "North Territorial Road"));
        assert!(same_place("Kalamazoo St", "kalamazoo street"));
        assert!(!same_place("St Johns", "Johns Street"));
        assert!(!same_place("Lansing", "East Lansing"));
    }

    /// A junction's lanes signed only by route and direction: the
    /// direction on the route's marker.
    #[test]
    fn directions_from_a_restated_destination() {
        use annaiki_format::signs::*;
        let r = |kind, n: &str| Shield { kind, number: n.into(), county: String::new(), direction: 0 };
        let mut ak1 = [r(SHIELD_STATE, "1")];
        take_directions("AK 1 South", &mut ak1);
        assert_eq!(ak1[0].direction, b'S');
        let mut both = [r(SHIELD_INTERSTATE, "69"), r(SHIELD_STATE, "21")];
        take_directions("I 69 South / M 21", &mut both);
        assert_eq!((both[0].direction, both[1].direction), (b'S', 0));
        let mut us = [r(SHIELD_US, "127")];
        take_directions("US 127 South / Lansing", &mut us);
        assert_eq!(us[0].direction, 0);
    }

    /// A ramp's `destination:ref` as its destination, and real places.
    #[test]
    fn destinations_that_restate_routes() {
        use annaiki_format::signs::{SHIELD_INTERSTATE, SHIELD_STATE, SHIELD_US};
        let r = |kind, n: &str| Shield { kind, number: n.into(), county: String::new(), direction: 0 };
        let us127 = [r(SHIELD_US, "127")];
        assert!(restates_routes("US 127 South", &us127));
        assert!(restates_routes("I 69 South / M 21", &[r(SHIELD_INTERSTATE, "69"), r(SHIELD_STATE, "21")]));
        assert!(restates_routes("M-21", &[r(SHIELD_STATE, "21")]));
        assert!(!restates_routes("Lansing", &us127));
        assert!(!restates_routes("US 127 South / Lansing", &us127));
        assert!(!restates_routes("US 27", &us127));
        assert!(!restates_routes("US 127", &[]));
        assert!(restates_routes("407 ETR East", &[r(annaiki_format::signs::SHIELD_ON_ETR, "407")]));
    }

    #[test]
    fn state_routes_said() {
        use annaiki_format::signs::{SHIELD_STATE, SHIELD_US};
        let m21 = Shield { kind: SHIELD_STATE, number: "21".into(), county: String::new(), direction: b'W' };
        assert_eq!(route_name_in(&m21, "US-MI"), "M-21 West");
        assert_eq!(route_name_in(&m21, "US-OH"), "Route 21 West");
        let us = Shield { kind: SHIELD_US, number: "127".into(), county: String::new(), direction: 0 };
        assert_eq!(route_name_in(&us, "US-MI"), "US 127");
        let business = Shield { kind: annaiki_format::signs::SHIELD_US_BUSINESS, direction: b'N', ..us.clone() };
        assert_eq!(route_name_in(&business, "US-MI"), "Business US 127 North");
    }

    #[test]
    fn distances() {
        assert_eq!(sign_distance(1609.344 * 2.0, false), "2 MILES");
        assert_eq!(sign_distance(1609.344 * 0.5, false), "½ MILE");
        assert_eq!(sign_distance(1609.344 * 1.27, false), "1 ¼ MILES");
        assert_eq!(sign_distance(250.0, false), "800 FT");
        assert_eq!(sign_distance(1600.0, true), "1.5 km");
        assert_eq!(sign_distance(430.0, true), "400 m");
        // Condition A: 990 ft at 55 mph.
        assert!((condition_a(55.0 * 1.609_344) - 990.0 * 0.3048).abs() < 0.5);
    }
}
