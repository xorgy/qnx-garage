//! A simulated drive along the route, as a driver would make it: up to each
//! road's limit, slowing ahead of curves (for their pull, how fast it
//! builds, and how far round them can be seen), turns and lower limits,
//! stopping at stop signs and at the end of the leg, and pulling away
//! again.
//!
//! The car steers along a way planned ahead of it, as a driver picks a
//! line: down the middle of its lane, moving over as it means to, round a
//! junction's corner on a planned turn, the drawing's kinks and jogs
//! smoothed out over a second's going but kept within the lane. It's
//! steered by the way's curve a moment ahead, its drift off it taken out
//! within the turn its steering allows and as fast as the wheel turns, so
//! it settles onto the line rather than swinging about it. Its lane is
//! placed from the road's lanes, which way it goes and the side traffic
//! keeps to; it moves over a lane at a time ahead of a turn, an exit or a
//! fork, to the lanes `turn:lanes` marks for the way where they're known.
//! Off a road at a shallow split (an exit, a carriageway parting) it keeps
//! its lane until the road it takes has come out to meet it; at a merge,
//! it keeps to its ramp until the ramp has brought it to the lane it
//! joins. Its receiver reports it as NMEA ([`crate::receiver`]).

use crate::nmea;
use crate::receiver::{self, Receiver, Truth};
use annaiki_route::file::*;
use annaiki_route::guidance::{Direction, Kind, Step};
use annaiki_route::plan::{self, Route};
use std::collections::VecDeque;

/// Speed limits where none is posted, km/h: Michigan's, 70 mph on
/// freeways, 25 mph in residential streets, 55 mph elsewhere.
fn unposted(class: u8, link: bool) -> f64 {
    let mph = match class {
        CLASS_MOTORWAY if !link => 70.0,
        CLASS_RESIDENTIAL => 25.0,
        CLASS_LIVING_STREET | CLASS_SERVICE => 15.0,
        CLASS_TRACK => 20.0,
        _ => 55.0,
    };
    mph * 1.609_344
}

/// Pulling away, m/s² at a standstill; less as the car gathers speed.
const ACCELERATION: f64 = 2.2;
/// Slowing as a driver plans to, m/s², and the most it will brake; what's
/// ahead is slowed for planning a little less, so a late start is made up
/// short of braking hard.
const BRAKING: f64 = 2.0;
const PLANNED_BRAKING: f64 = 1.6;
const HARD_BRAKING: f64 = 5.0;
/// The slowest a corner is taken, m/s.
const CRAWL: f64 = 2.5;
/// Curvature is measured every `SAMPLE` metres: the widest circle through
/// points `CHORDS` metres either side that keeps within `LEEWAY` metres of
/// the road as drawn, as a car smooths its kinks within its lane, and
/// takes a junction's corner across it.
const SAMPLE: f64 = 5.0;
const CHORDS: [f64; 7] = [10.0, 15.0, 25.0, 40.0, 60.0, 100.0, 150.0];
const LEEWAY: f64 = 2.0;
/// Samples either side a curve's slowest is held over.
const HOLD: usize = 3;
/// How quickly the car closes on the speed it may go, per second: it eases
/// into a cruise, and slows for a small excess as gently as it plans to.
const CLOSING: f64 = 1.5;
/// How fast the car's acceleration changes, m/s³: as a driver presses and
/// eases off the pedals, and the most when braking hard.
const JERK: f64 = 2.5;
const HARD_JERK: f64 = 10.0;

/// The fastest a curve of `radius` metres is taken, m/s: drivers take
/// tighter sideways pulls at low speeds (near 4 m/s² round a corner in
/// town, under 2 at freeway speeds), as design tables for side friction
/// have it.
fn cornering(radius: f64) -> f64 {
    if !radius.is_finite() {
        return f64::INFINITY;
    }
    // v² = (4 - 0.07 v) r, solved for v.
    let b = 0.07 * radius;
    (8.0 * radius / (b + (b * b + 16.0 * radius).sqrt())).max(CRAWL)
}
/// The sideways pull a driver plans a corner with at `v` m/s, m/s²:
/// about 0.3 g turning in town, less as the speed rises.
fn comfort(v: f64) -> f64 {
    (3.3 - 0.06 * v).max(1.5)
}

/// Slower than this at a stop's line, m/s, the car has stopped there.
const STOPPING: f64 = 0.5;
/// Seconds stopped at a stop sign.
const DWELL: f64 = 1.5;

/// The car: a current Toyota Camry (XV80, 2025), as normally fitted. Its
/// motion is worked out at its rear axle's middle, about which it turns;
/// its fixes are its roof fin's antenna's, `ANTENNA` metres ahead of that,
/// as its telematics unit's receiver reports them; its acceleration is
/// felt `SENSOR` metres ahead, at the dead-reckoning module in its dash.
/// (Its wheelbase is 2.825 m.)
const ANTENNA: f64 = 0.3;
const SENSOR: f64 = 2.0;
/// Its width across its body, m.
const CAR_WIDTH: f64 = 1.84;
/// A corner's kerb return, m: about the usual at a junction of town
/// streets (the AASHTO's 15 to 25 ft, Britain's and Japan's 6 to 10 m).
const KERB: f64 = 6.0;
/// The tightest circle its rear axle turns at full lock, m (5.7 m kerb to
/// kerb at the outer front wheel); how fast its steering turns (curvature,
/// 1/m, a second), a wheel turned briskly and as a driver plans a turn;
/// and the most sideways pull its tyres hold, m/s².
const MIN_RADIUS: f64 = 4.4;
const STEER_RATE: f64 = 0.15;
const PLANNED_STEER: f64 = 0.09;
const GRIP: f64 = 7.0;
/// Along the way planned, how far ahead the steering is set (s), and how
/// briskly it closes on the way (s), over no less than `SETTLE_SPAN` m, as
/// damped as `DAMPING` (twice its damping ratio: settling without swinging
/// past, as the wheel winds no faster than it does).
const PREVIEW: f64 = 0.3;
const SETTLE: f64 = 0.8;
const DAMPING: f64 = 2.7;
const SETTLE_SPAN: f64 = 6.0;
/// How far beyond its lane's room the way planned may stray to smooth the
/// drawing, m: as far as a road's drawn off true, about.
const LANE_SLACK: f64 = 0.2;
/// Further off the way planned than this, m, the car makes for it.
const ASTRAY: f64 = 2.0;
/// How fast a curve's pull may build as a driver takes it, m/s³: about
/// what drivers' measured curves keep within.
const LATERAL_JERK: f64 = 1.5;
/// How far across from the driver the sight of the road round a bend is
/// blocked (m): by verges, walls and the like, and on a lane too narrow
/// for two, its hedges; sights longer than `SIGHT` m don't slow it. A
/// driver stops within what it sees after `REACTION` seconds, braking at
/// `STOPPING_BRAKE` m/s².
const CLEAR: f64 = 4.0;
const NARROW_CLEAR: f64 = 2.0;
const SIGHT: f64 = 150.0;
const REACTION: f64 = 1.2;
const STOPPING_BRAKE: f64 = 3.5;
/// The way ahead the car means to take, planned every `PLAN_STEP` m from
/// `PLAN_BACK` m behind it to as far as it looks ahead (and `PLAN_AHEAD`
/// at least); made again every `REPLAN` m, or as its lane changes. The
/// way's held to its first `PLAN_KEPT` m (and `PLAN_KEPT_TIME` seconds'
/// going) as it was planned, so it doesn't jump under the car.
const PLAN_STEP: f64 = 1.0;
const PLAN_BACK: f64 = 10.0;
const PLAN_AHEAD: f64 = 120.0;
const REPLAN: f64 = 25.0;
const PLAN_KEPT: f64 = 6.0;
const PLAN_KEPT_TIME: f64 = 0.6;
/// How far a drawing's kinks and jogs are smoothed over (m): a car's
/// way through them at `v` m/s, gentler the faster it goes.
fn smoothing(v: f64) -> f64 {
    v.clamp(8.0, 40.0)
}
/// The longest step its motion is worked out in, s.
const TICK: f64 = 0.01;
/// Seconds a change of lanes takes (one lane's width, more for wider
/// moves), and the least between one and the next; and, pressed for room
/// ahead of a turn, the quickest of each a driver makes.
const LANE_CHANGE: f64 = 4.0;
const BETWEEN_CHANGES: f64 = 3.0;
const QUICK_CHANGE: f64 = 2.6;
const QUICK_BETWEEN: f64 = 0.8;
/// The slowest a driver goes to find room for its lanes, m/s.
const LANE_CRAWL: f64 = 5.0;
/// Within this of a lane, metres, the car is in it.
const IN_LANE: f64 = 0.05;
/// Junctions where the way on is within this of the way in (degrees) are
/// splits and merges; a lane is kept through one this far at most (m).
const SHALLOW: f64 = 35.0;
const KEPT: f64 = 300.0;
/// A corner is a turn of `SHALLOW` or more within this either side (m),
/// taken slowly enough for a circle of at most `LARGEST` m.
const LEG: f64 = 20.0;
const LARGEST: f64 = 60.0;
/// Where the road ahead is getting ready for a step: lane changes this
/// far before the step (m), and this many seconds a lane to cross more.
const READY: f64 = 80.0;
const READY_FREEWAY: f64 = 300.0;
const READY_PER_LANE: f64 = LANE_CHANGE + BETWEEN_CHANGES;
/// Seconds' going before that a driver keeps from moving away from the
/// lanes a step wants.
const LOOKING: f64 = 20.0;
/// Out of a turn, the car keeps to the lane it's brought to for this far
/// and three seconds' going more, m.
const AFTER_TURN: f64 = 20.0;
/// Turning across the traffic from a centre turn lane, the car moves into
/// it this far before the turn, m.
const CENTRE_TURN: f64 = 60.0;

/// The way a road is laid out, the way the route drives it.
#[derive(Clone, Copy, Debug)]
struct Road {
    /// Lanes the car's way, from the left, a centre turn lane among them.
    lanes: usize,
    oneway: bool,
    centre: bool,
    left_hand: bool,
    width: f64,
    /// For a road too narrow for lanes: where on it cars keep, metres
    /// right of its line.
    narrow: Option<f64>,
    freeway: bool,
    /// A ramp or slip road.
    link: bool,
    tunnel: bool,
    /// Traffic keeps to the slow lane but to overtake, as the country's
    /// rules have it.
    keeps_slow: bool,
    /// Its paved edges as its lanes have it, metres right of its line.
    edges: [f64; 2],
}

/// A country's lane widths, m: on motorways and trunk roads, primary,
/// secondary, tertiary and unclassified roads, and lesser ones; as its
/// design standards set them.
fn widths(country: &str) -> [f64; 5] {
    match country {
        // AASHTO's.
        "" | "US" | "CA" | "MX" | "PR" | "SA" | "AE" | "BR" | "AR" => [3.66, 3.5, 3.4, 3.3, 3.0],
        "DE" | "IT" | "AT" | "CH" => [3.75, 3.5, 3.25, 3.0, 2.75],
        "GB" | "IE" => [3.65, 3.65, 3.3, 3.0, 2.75],
        "JP" => [3.5, 3.25, 3.0, 3.0, 2.75],
        "CN" | "TW" | "HK" | "MO" => [3.75, 3.5, 3.25, 3.0, 3.0],
        "KR" => [3.6, 3.5, 3.25, 3.0, 3.0],
        "AU" | "NZ" | "ZA" => [3.5, 3.5, 3.3, 3.0, 3.0],
        // The rest of Europe's and Asia's, about the norm of each.
        _ => [3.5, 3.5, 3.25, 3.0, 2.75],
    }
}

/// Whether a country's traffic keeps to the slow lane but to overtake:
/// Europe's (the Rechtsfahrgebot and its like), Britain's and the
/// Commonwealth's, Japan's.
fn keeps_slow(country: &str) -> bool {
    matches!(
        country,
        "GB" | "IE" | "DE" | "FR" | "IT" | "ES" | "PT" | "NL" | "BE" | "LU" | "AT" | "CH" | "PL" | "CZ" | "SK" | "HU" | "SI" | "HR" | "RO" | "BG" | "GR"
            | "DK" | "SE" | "NO" | "FI" | "EE" | "LV" | "LT" | "TR" | "AU" | "NZ" | "ZA" | "JP"
    )
}

impl Road {
    fn of(g: &Routing, segment: u32) -> Road {
        let (e, back) = g.segment_edge(segment);
        let edge = &g.edges[e as usize];
        let info = &g.ways[edge.way as usize];
        let (_, v) = g.ends(segment);
        let left_hand = g.vertices[v as usize].flags & VERTEX_LEFT_HAND != 0;
        let oneway = edge.speed[!back as usize] == 0;
        let link = edge.flags & EDGE_LINK != 0;
        let freeway = edge.flags & EDGE_LIMITED_ACCESS != 0 || (edge.class == CLASS_MOTORWAY && !link);
        let country = annaiki_format::conventions::country(g.region(v));
        let w = widths(country);
        let width = match edge.class {
            CLASS_MOTORWAY | CLASS_TRUNK => w[0],
            CLASS_PRIMARY => w[1],
            CLASS_SECONDARY => w[2],
            CLASS_TERTIARY | CLASS_UNCLASSIFIED => w[3],
            _ => w[4],
        };
        let known = info.lanes[back as usize] as usize;
        let lanes = match known {
            0 if oneway && freeway && !link => 2,
            0 => 1,
            n => n,
        };
        let side = if left_hand { -1.0 } else { 1.0 };
        // Too narrow for two: a lesser road's lanes unknown; one lane for
        // both ways; in Britain and Ireland a rural lane's (most of them
        // single track), and in Japan a residential street's (most with no
        // line down the middle), driven down the middle or a little to the
        // side.
        let single = !oneway
            && known == 0
            && (info.flags[back as usize] & WAY_SINGLE_TRACK != 0
                || (edge.class == CLASS_UNCLASSIFIED && matches!(country, "GB" | "IE"))
                || (edge.class == CLASS_RESIDENTIAL && country == "JP"));
        let narrow = if single {
            Some(0.3 * side)
        } else {
            (!oneway && known == 0 && edge.class >= CLASS_LIVING_STREET).then_some(if edge.class == CLASS_TRACK { 0.0 } else { 0.8 * side })
        };
        let centre = !oneway && lanes > 1 && info.flags[back as usize] & WAY_CENTRE_LANE != 0;
        let n = lanes as f64;
        let edges = if oneway {
            [-0.5 * n * width, 0.5 * n * width]
        } else if single {
            [-0.6 * width, 0.6 * width]
        } else if narrow.is_some() {
            [-width, width]
        } else {
            let theirs = match info.lanes[!back as usize] {
                0 => n - centre as u8 as f64,
                m => m as f64,
            };
            let (ours, theirs) = if centre { ((n - 0.5) * width, (theirs + 0.5) * width) } else { (n * width, theirs * width) };
            if left_hand { [-ours, theirs] } else { [-theirs, ours] }
        };
        Road { lanes, oneway, centre, left_hand, width, narrow, freeway, link, tunnel: edge.flags & EDGE_TUNNEL != 0, keeps_slow: keeps_slow(country), edges }
    }

    /// The centre of lane `j` (from the left), metres right of the line.
    fn lane(&self, j: usize) -> f64 {
        if let Some(o) = self.narrow {
            return o;
        }
        let (n, w) = (self.lanes as f64, self.width);
        let j = j.min(self.lanes - 1) as f64;
        match (self.oneway, self.left_hand) {
            (true, _) => (j - (n - 1.0) / 2.0) * w,
            (false, false) => (j + if self.centre { 0.0 } else { 0.5 }) * w,
            (false, true) => -(n - 1.0 - j + if self.centre { 0.0 } else { 0.5 }) * w,
        }
    }

    /// The lanes driven in, from the left: all but a centre turn lane.
    fn driving(&self) -> std::ops::Range<usize> {
        match (self.centre, self.left_hand) {
            (true, false) => 1..self.lanes,
            (true, true) => 0..self.lanes - 1,
            _ => 0..self.lanes,
        }
    }

    /// The centre turn lane.
    fn centre_lane(&self) -> Option<usize> {
        self.centre.then_some(if self.left_hand { self.lanes - 1 } else { 0 })
    }

    /// The driving lane `k` lanes in from the slow side (the right where
    /// traffic keeps right), from the left.
    fn slow_lane(&self, k: usize) -> usize {
        let r = self.driving();
        let k = k.min(r.len() - 1);
        if self.left_hand { r.start + k } else { r.end - 1 - k }
    }
}

/// Which side of the road a step wants the car on.
#[derive(Clone, Copy, Debug, PartialEq)]
enum Side {
    Left,
    Right,
    Slow,
    Fast,
}

/// A step the car gets into lane for.
#[derive(Clone, Debug)]
struct Ready {
    at: f64,
    /// The segment it's at the end of (index into the route's).
    segment: usize,
    side: Option<Side>,
    /// Which lanes lead the route's way, from the left, where known.
    lanes: Vec<bool>,
    /// A turn across the traffic.
    across: bool,
}

impl Ready {
    fn of(step: &Step, left_hand: bool) -> Option<Ready> {
        let side = match step.kind {
            Kind::Turn(Direction::Straight) | Kind::Continue | Kind::Depart | Kind::Ferry => None,
            Kind::Turn(Direction::UTurn) | Kind::UTurn => Some(Side::Fast),
            Kind::Turn(d) => Some(if matches!(d, Direction::SlightLeft | Direction::Left | Direction::SharpLeft) { Side::Left } else { Side::Right }),
            Kind::Keep(left) | Kind::Exit(left) => Some(if left { Side::Left } else { Side::Right }),
            Kind::Roundabout(1) | Kind::Arrive(None) => Some(Side::Slow),
            Kind::Roundabout(_) => Some(Side::Fast),
            Kind::Arrive(Some(left)) => Some(if left { Side::Left } else { Side::Right }),
        };
        let across = matches!(step.kind, Kind::Turn(_)) && side == Some(if left_hand { Side::Right } else { Side::Left });
        let lanes: Vec<bool> = step.lanes.iter().map(|l| l.valid() && !l.reserved).collect();
        let lanes = if lanes.iter().any(|&v| v) { lanes } else { Vec::new() };
        (side.is_some() || !lanes.is_empty()).then_some(Ready { at: step.at, segment: step.index, side, lanes, across })
    }
}

/// How a junction along the route is driven through.
#[derive(Clone, Copy, Debug, PartialEq)]
enum Through {
    /// A turn: the car's lane on the road it takes is its own.
    Turn,
    /// Off the road through, at a shallow angle: the lane is kept until
    /// the road taken meets it.
    Split,
    /// Onto the road through: the ramp is kept until it meets the lane
    /// joined.
    Merge,
    /// Onto the same road drawn otherwise (a road parting into
    /// carriageways, or carriageways drawn as one, as over a bridge): the
    /// car keeps where it is across the line, as nothing says the lanes
    /// moved.
    Redrawn,
    /// Straight on: lanes shift as they change.
    On,
}

/// A junction the route passes.
#[derive(Clone, Debug)]
struct Junction {
    at: f64,
    through: Through,
    /// The road through, as it's driven (e7 degrees): on from a split, or
    /// up to a merge; a straight line on (or back) from the junction where
    /// none goes through. Its bearing at the junction, and the side the
    /// route leaves or joins it on (1 right, -1 left).
    road: Vec<[f64; 2]>,
    bearing: f64,
    side: f64,
    /// The road after (index into the route's segments).
    after: usize,
}

/// A corner's way round (a turn, or a road's sharp bend), as the car
/// drives it, planned: from its lane on the way in to its lane on the way
/// out, the steering wound on along a transition as fast as a driver
/// turns the wheel, held round an arc, and wound off again; as tight as
/// the speed it's taken at calls for and the roads either side leave room
/// for. Its points are the rear axle's path, every `ROUND_STEP` metres.
#[derive(Clone, Debug)]
struct Arc {
    /// Metres along the route it's driven between: where it leaves the
    /// lane in, and where it meets the lane out.
    from: f64,
    to: f64,
    /// The arc's radius (m), and the speed the corner's taken at, m/s.
    radius: f64,
    speed: f64,
    /// The corner it rounds (m along), the room either side, and the lane
    /// it's planned from (m right of the line): what it's planned again
    /// from where the car's got to, short of it in another lane.
    corner: f64,
    room: [f64; 2],
    lane_in: f64,
    /// Its path (e7 degrees), and the curvature (1/m, right positive) at
    /// each point.
    points: Vec<[f64; 2]>,
    curvature: Vec<f64>,
}

/// Metres between a planned corner's points.
const ROUND_STEP: f64 = 0.25;

/// A transition, arc and transition through `sweep` degrees (right
/// positive): its arc of `radius` m, wound on and off over `transition`
/// m; each point's place (m forward and right of where it starts),
/// heading (radians, right of the way in) and curvature.
fn spiral(radius: f64, transition: f64, sweep: f64) -> Vec<([f64; 2], f64, f64)> {
    let k = sweep.signum() / radius;
    let theta = sweep.abs().to_radians();
    // Winding on and off turns it through transition/radius in all; the
    // arc, the rest. Too short for an arc: the transitions shortened to
    // meet.
    let transition = transition.min(theta * radius);
    let arc = theta * radius - transition;
    let total = 2.0 * transition + arc;
    let curvature = |u: f64| {
        if u < transition {
            k * u / transition
        } else if u > transition + arc {
            k * (total - u) / transition
        } else {
            k
        }
    };
    let n = (total / ROUND_STEP).ceil().max(1.0) as usize;
    let du = total / n as f64;
    let (mut x, mut y, mut phi) = (0.0, 0.0, 0.0);
    let mut out = vec![([0.0, 0.0], 0.0, curvature(0.0))];
    for i in 0..n {
        let (u0, u1) = (i as f64 * du, (i + 1) as f64 * du);
        let mid = phi + curvature(u0 + du / 2.0) * du / 2.0;
        x += du * mid.cos();
        y += du * mid.sin();
        phi += (curvature(u0) + 4.0 * curvature(u0 + du / 2.0) + curvature(u1)) / 6.0 * du;
        out.push(([x, y], phi, curvature(u1)));
    }
    out
}

/// How far before the corner of two lines meeting at `sweep` degrees a
/// curve of `radius` and `transition` begins (and after it, ends), m.
fn tangent(radius: f64, transition: f64, sweep: f64) -> f64 {
    let path = spiral(radius, transition, sweep);
    let end = path.last().map_or([0.0, 0.0], |p| p.0);
    end[1].abs() / sweep.abs().to_radians().sin()
}

impl Arc {
    /// The index of its point for `d` metres along the route, where it's
    /// driven.
    fn index(&self, d: f64) -> Option<usize> {
        if !(self.from..=self.to).contains(&d) {
            return None;
        }
        let u = (d - self.from) / (self.to - self.from).max(1e-6);
        Some(((u * (self.points.len() - 1) as f64).round() as usize).min(self.points.len() - 1))
    }

    /// The fastest it's driven at point `i`, m/s: the corner's speed, and
    /// out of it, as its curvature lets the car pick up.
    fn speed_at(&self, i: usize) -> f64 {
        let k = self.curvature[i].abs();
        let mid = self.points.len() / 2;
        if i <= mid || k < 1e-6 {
            if i <= mid { self.speed } else { f64::INFINITY }
        } else {
            self.speed.max((self.speed * self.speed / self.radius / k).sqrt())
        }
    }
}

/// The car's place across the road, metres right of its line, and a move
/// to another being made.
#[derive(Clone, Copy, Debug, Default)]
struct Lateral {
    offset: f64,
    from: f64,
    to: f64,
    /// Seconds into the move, and its length (0 for none).
    t: f64,
    span: f64,
    /// Seconds since the last change of lanes.
    rest: f64,
}

/// A move's progress, smoothly from rest to rest (minimum jerk).
fn smooth(x: f64) -> f64 {
    let x = x.clamp(0.0, 1.0);
    x * x * x * (10.0 - 15.0 * x + 6.0 * x * x)
}

impl Lateral {
    /// The offset `ahead` seconds on, as the move being made goes.
    fn at(&self, ahead: f64) -> f64 {
        if self.span > 0.0 { self.from + (self.to - self.from) * smooth((self.t + ahead) / self.span) } else { self.offset }
    }

    fn set(&mut self, offset: f64) {
        self.offset = offset;
        self.span = 0.0;
    }
}

/// The way the car means to take: points `PLAN_STEP` m apart along the
/// route from `from` m along, metres east and north of `origin` (e7
/// degrees), with the heading (radians, east of north) and curvature
/// (1/m, right positive) at each.
#[derive(Clone, Debug, Default)]
struct Plan {
    from: f64,
    origin: [f64; 2],
    points: Vec<[f64; 2]>,
    headings: Vec<f64>,
    curvature: Vec<f64>,
    /// Where along the car was when it was made, and the lane it was moving
    /// to then (and how far through).
    made: f64,
    lane: (f64, f64, usize),
    kept: bool,
    /// Which points are a planned corner's, taken at its own speed.
    cornering: Vec<bool>,
}

impl Plan {
    /// Its point for `d` m along (fractional index), clamped to it.
    fn index(&self, d: f64) -> f64 {
        ((d - self.from) / PLAN_STEP).clamp(0.0, (self.points.len().max(1) - 1) as f64)
    }

    fn at(&self, i: f64) -> [f64; 2] {
        let (k, u) = (i.floor() as usize, i.fract());
        let a = self.points[k];
        let b = self.points[(k + 1).min(self.points.len() - 1)];
        [a[0] + (b[0] - a[0]) * u, a[1] + (b[1] - a[1]) * u]
    }

    /// Its point nearest `p` (metres from its origin), by fractional index,
    /// searched about `guess`.
    fn nearest(&self, p: [f64; 2], guess: f64) -> f64 {
        let n = self.points.len();
        let lo = (guess - 15.0 / PLAN_STEP).max(0.0) as usize;
        let hi = ((guess + 15.0 / PLAN_STEP) as usize).min(n.saturating_sub(2));
        let mut best = (f64::INFINITY, guess);
        for k in lo..=hi {
            let (a, b) = (self.points[k], self.points[k + 1]);
            let ab = [b[0] - a[0], b[1] - a[1]];
            let len2 = ab[0] * ab[0] + ab[1] * ab[1];
            let t = if len2 > 0.0 { (((p[0] - a[0]) * ab[0] + (p[1] - a[1]) * ab[1]) / len2).clamp(0.0, 1.0) } else { 0.0 };
            let d = (p[0] - a[0] - ab[0] * t).hypot(p[1] - a[1] - ab[1] * t);
            if d < best.0 {
                best = (d, k as f64 + t);
            }
        }
        best.1
    }
}

/// `q` smoothed: the points nearest them, by `weights`, whose second
/// differences, each `lambda` times over, are least (a Whittaker
/// smoother). `lambda` has one for each point but the last two.
fn smoothed(q: &[[f64; 2]], weights: &[f64], lambda: &[f64]) -> Vec<[f64; 2]> {
    let n = q.len();
    if n < 5 {
        return q.to_vec();
    }
    // (W + DᵀΛD) p = W q, D the second differences: symmetric and five
    // bands wide, solved by its LDLᵀ.
    let mut a0: Vec<f64> = weights.to_vec();
    let mut a1 = vec![0.0; n];
    let mut a2 = vec![0.0; n];
    for (r, &l) in lambda.iter().enumerate().take(n - 2) {
        a0[r] += l;
        a0[r + 1] += 4.0 * l;
        a0[r + 2] += l;
        a1[r] -= 2.0 * l;
        a1[r + 1] -= 2.0 * l;
        a2[r] += l;
    }
    // L has ones down its middle, l1 and l2 below.
    let (mut dd, mut l1, mut l2) = (vec![0.0; n], vec![0.0; n], vec![0.0; n]);
    for i in 0..n {
        let mut di = a0[i];
        if i >= 1 {
            di -= l1[i - 1] * l1[i - 1] * dd[i - 1];
        }
        if i >= 2 {
            di -= l2[i - 2] * l2[i - 2] * dd[i - 2];
        }
        dd[i] = di;
        if i + 1 < n {
            let mut x = a1[i];
            if i >= 1 {
                x -= l2[i - 1] * l1[i - 1] * dd[i - 1];
            }
            l1[i] = x / di;
        }
        if i + 2 < n {
            l2[i] = a2[i] / di;
        }
    }
    let mut out = vec![[0.0; 2]; n];
    for c in 0..2 {
        let mut y: Vec<f64> = (0..n).map(|i| weights[i] * q[i][c]).collect();
        for i in 0..n {
            if i >= 1 {
                y[i] -= l1[i - 1] * y[i - 1];
            }
            if i >= 2 {
                y[i] -= l2[i - 2] * y[i - 2];
            }
        }
        for v in y.iter_mut().zip(&dd) {
            *v.0 /= v.1;
        }
        for i in (0..n).rev() {
            if i + 1 < n {
                y[i] -= l1[i] * y[i + 1];
            }
            if i + 2 < n {
                y[i] -= l2[i] * y[i + 2];
            }
        }
        for i in 0..n {
            out[i][c] = y[i];
        }
    }
    out
}

/// The car as it moves: where (e7 degrees, fractional), which way it
/// faces (degrees), and the curvature it's steering (1/m, right positive).
#[derive(Clone, Copy, Debug, Default)]
struct Car {
    at: [f64; 2],
    yaw: f64,
    curvature: f64,
    /// How fast the curvature's changing, 1/m a second.
    rate: f64,
}

/// Metres east and north from `a` to `b` (e7 degrees).
fn delta(a: [f64; 2], b: [f64; 2]) -> [f64; 2] {
    let lat = ((a[1] + b[1]) * 0.5e-7).to_radians();
    [(b[0] - a[0]) * 1e-7 * 111_320.0 * lat.cos(), (b[1] - a[1]) * 1e-7 * 110_574.0]
}

/// `a` moved `d` metres east and north.
fn shift(a: [f64; 2], d: [f64; 2]) -> [f64; 2] {
    let lat = (a[1] * 1e-7).to_radians();
    [a[0] + d[0] / (1e-7 * 111_320.0 * lat.cos()), a[1] + d[1] / (1e-7 * 110_574.0)]
}

/// The point `d` metres along `route`, the line carried on straight
/// beyond either end.
fn point(route: &Route, d: f64) -> [f64; 2] {
    let at = |d: f64| {
        let (p, _) = route.at(d.clamp(0.0, route.meters));
        [p[0] as f64, p[1] as f64]
    };
    let beyond = if d < 0.0 { d } else { (d - route.meters).max(0.0) };
    if beyond == 0.0 || route.meters < 1.0 {
        return at(d);
    }
    let end = if d < 0.0 { 0.0 } else { route.meters };
    let span = route.meters.min(5.0);
    let (a, b) = if d < 0.0 { (at(0.0), at(span)) } else { (at(end - span), at(end)) };
    let v = delta(a, b);
    let k = beyond / v[0].hypot(v[1]).max(1e-9);
    shift(at(end), [v[0] * k, v[1] * k])
}

/// Degrees from `b` to `a`, -180 to 180.
fn turn(a: f64, b: f64) -> f64 {
    (a - b + 540.0).rem_euclid(360.0) - 180.0
}

/// How far right of a line through `p` at `bearing` (degrees) `q` is, m.
fn across(p: [f64; 2], bearing: f64, q: [f64; 2]) -> f64 {
    let d = delta(p, q);
    let (s, c) = bearing.to_radians().sin_cos();
    d[0] * c - d[1] * s
}

/// How far right of `road` (its points as driven) `q` is, m: of its
/// nearest stretch.
fn beside(road: &[[f64; 2]], q: [f64; 2]) -> f64 {
    let mut best = (f64::INFINITY, 0.0);
    for w in road.windows(2) {
        let (ab, aq) = (delta(w[0], w[1]), delta(w[0], q));
        let len2 = ab[0] * ab[0] + ab[1] * ab[1];
        if len2 < 1e-6 {
            continue;
        }
        let t = ((aq[0] * ab[0] + aq[1] * ab[1]) / len2).clamp(0.0, 1.0);
        let off = [aq[0] - ab[0] * t, aq[1] - ab[1] * t];
        let d = off[0].hypot(off[1]);
        if d < best.0 {
            best = (d, (aq[0] * ab[1] - aq[1] * ab[0]) / len2.sqrt());
        }
    }
    best.1
}

/// A segment's points as it's driven (e7 degrees).
fn segment_points(g: &Routing, segment: u32) -> Vec<[f64; 2]> {
    let (e, back) = g.segment_edge(segment);
    let mut p: Vec<[f64; 2]> = g.edge_points(e).iter().map(|p| [p[0] as f64, p[1] as f64]).collect();
    if back {
        p.reverse();
    }
    p
}

fn length(p: &[[f64; 2]]) -> f64 {
    p.windows(2).map(|w| delta(w[0], w[1])).map(|d| d[0].hypot(d[1])).sum()
}

/// The road on from `segment`, for about `meters`: at each junction, the
/// way on most nearly straight.
fn road_on(g: &Routing, segment: u32, meters: f64) -> Vec<[f64; 2]> {
    let (mut out, mut s) = (segment_points(g, segment), segment);
    for _ in 0..32 {
        if length(&out) >= meters {
            break;
        }
        let (_, v) = g.ends(s);
        let next = g.leaving(v).filter(|&o| o / 2 != s / 2).map(|o| (g.turn_angle(s, o).abs(), o)).filter(|a| a.0 < 30.0).min_by(|a, b| a.0.total_cmp(&b.0));
        let Some((_, o)) = next else { break };
        out.extend(segment_points(g, o).into_iter().skip(1));
        s = o;
    }
    out
}

/// The road up to the end of `segment`, from about `meters` back: at
/// each junction, the way in most nearly straight.
fn road_back(g: &Routing, segment: u32, meters: f64) -> Vec<[f64; 2]> {
    let (mut out, mut s) = (segment_points(g, segment), segment);
    for _ in 0..32 {
        if length(&out) >= meters {
            break;
        }
        let (u, _) = g.ends(s);
        let prev = g.reaching(u).filter(|&r| r / 2 != s / 2).map(|r| (g.turn_angle(r, s).abs(), r)).filter(|a| a.0 < 30.0).min_by(|a, b| a.0.total_cmp(&b.0));
        let Some((_, r)) = prev else { break };
        let mut before = segment_points(g, r);
        before.pop();
        before.extend(out);
        out = before;
        s = r;
    }
    out
}

/// A drive along one leg.
#[derive(Clone)]
pub struct Drive {
    /// Metres along the leg, and m/s.
    pub along: f64,
    pub speed: f64,
    /// The leg driven (`Planned::id`).
    pub leg: u64,
    /// Each segment's limit, m/s, to the distance along it ends at.
    limits: Vec<(f64, f64)>,
    /// Each segment's lanes.
    roads: Vec<Road>,
    /// The steps the car gets into lane for, and the junctions passed, in
    /// order along; the next junction not yet reached.
    ready: Vec<Ready>,
    junctions: Vec<Junction>,
    next_junction: usize,
    /// Where the route crosses or meets other roads, metres along.
    crossings: Vec<f64>,
    /// The ways round its corners, in order along.
    arcs: Vec<Arc>,
    /// The way ahead it means to take, and how far right of it the car
    /// is, m.
    plan: Option<Plan>,
    tracking: f64,
    /// Through a split: the junction, and the lane kept from before it.
    kept: Option<(usize, f64)>,
    /// The speed each curve allows, m/s, every `SAMPLE` metres from sample
    /// `first`, worked out as far as the car has looked ahead; of
    /// `samples` along the leg.
    curves: Vec<f64>,
    first: usize,
    samples: usize,
    /// Where to stop, metres along: stop signs, then the leg's end.
    stops: Vec<f64>,
    next_stop: usize,
    /// Seconds still to wait where stopped, and whether braking to stop.
    dwell: f64,
    stopping: bool,
    length: f64,
    /// Acceleration, m/s².
    accel: f64,
    car: Car,
    lateral: Lateral,
    receiver: Receiver,
    /// Seconds since the drive began; UTC then; when the receiver next
    /// solves; and its sentences, each with when it solved and when it's
    /// sent.
    clock: f64,
    utc: f64,
    next_epoch: f64,
    sent: VecDeque<(f64, f64, String)>,
}

/// The radius of the circle through three points, metres; infinite for
/// points in a line.
fn radius(a: [i32; 2], b: [i32; 2], c: [i32; 2]) -> f64 {
    let (u, v) = (plan::offset(b, a), plan::offset(b, c));
    let w = [v[0] - u[0], v[1] - u[1]];
    let cross = (u[0] * v[1] - u[1] * v[0]).abs();
    let lengths = u[0].hypot(u[1]) * v[0].hypot(v[1]) * w[0].hypot(w[1]);
    if cross < 1e-9 {
        // Straight on, or straight back.
        if u[0] * v[0] + u[1] * v[1] > 0.0 { 0.0 } else { f64::INFINITY }
    } else {
        lengths / (2.0 * cross)
    }
}

/// The fastest the road is taken `d` metres along `route`, m/s, for its
/// curve there.
fn bend(route: &Route, d: f64) -> f64 {
    let (p, _) = route.at(d);
    let mut best: Option<f64> = None;
    for chord in CHORDS {
        let (a, _) = route.at((d - chord).max(0.0));
        let (b, _) = route.at((d + chord).min(route.meters));
        if plan::meters(a, p) < 1.0 || plan::meters(p, b) < 1.0 {
            return f64::INFINITY;
        }
        // Turned round there, the way out back along the way in: no circle
        // through them, a crawl.
        if plan::meters(a, b) < 0.25 * chord {
            return CRAWL;
        }
        let r = radius(a, p, b);
        // How far the circle bows from the road between its points.
        let sagitta = chord * chord / (8.0 * r);
        if best.is_none() || sagitta <= LEEWAY {
            best = Some(best.map_or(r, |x: f64| x.max(r)));
        }
    }
    best.map_or(f64::INFINITY, cornering)
}

/// How far along the start of `route` the point nearest `at` is, metres:
/// where a car there carries on along it.
pub fn locate(route: &Route, at: [i32; 2]) -> f64 {
    nearest(route, [at[0] as f64, at[1] as f64], 0.0, 500.0)
}

/// How far along `route` the point nearest `at` is, metres, of those
/// between `lo` and `hi` metres along.
fn nearest(route: &Route, at: [f64; 2], lo: f64, hi: f64) -> f64 {
    nearest_facing(route, at, None, lo, hi)
}

/// As `nearest`, of the stretches running the way `facing` (degrees) if
/// it's given: where a road's driven back along itself, the way the car's
/// going.
fn nearest_facing(route: &Route, at: [f64; 2], facing: Option<f64>, lo: f64, hi: f64) -> f64 {
    let mut best = (f64::INFINITY, lo.max(0.0));
    let first = route.along.partition_point(|&a| a < lo).saturating_sub(1);
    for i in first..route.line.len().saturating_sub(1) {
        if route.along[i] > hi {
            break;
        }
        let (a, b) = (route.line[i], route.line[i + 1]);
        let a = [a[0] as f64, a[1] as f64];
        let ab = delta(a, [b[0] as f64, b[1] as f64]);
        let ap = delta(a, at);
        let len2 = ab[0] * ab[0] + ab[1] * ab[1];
        let t = if len2 > 0.0 { ((ap[0] * ab[0] + ap[1] * ab[1]) / len2).clamp(0.0, 1.0) } else { 0.0 };
        let mut d = (ap[0] - ab[0] * t).hypot(ap[1] - ab[1] * t);
        if facing.is_some_and(|f| turn(ab[0].atan2(ab[1]).to_degrees(), f).abs() > 90.0) {
            d += 10.0;
        }
        if d < best.0 {
            best = (d, route.along[i] + len2.sqrt() * t);
        }
    }
    best.1
}

/// The bearing of `route` over `span` metres from `d` (back from it, for
/// a negative span), degrees.
fn heading_over(route: &Route, d: f64, span: f64) -> f64 {
    let from = if span < 0.0 { d + span } else { d };
    let (a, b) = (point(route, from), point(route, from + span.abs()));
    let v = delta(a, b);
    v[0].atan2(v[1]).to_degrees().rem_euclid(360.0)
}

impl Drive {
    /// From `along` metres down `route` at `speed` m/s, in lane for the
    /// route's `steps`.
    pub fn new(g: &Routing, route: &Route, steps: &[Step], leg: u64, along: f64, speed: f64) -> Self {
        // (Or `ANNAIKI_DRIVE_UTC`'s, seconds since 1970, so a drive's run
        // again the same.)
        let now = || std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).map_or(0.0, |d| d.as_secs_f64());
        let utc = std::env::var("ANNAIKI_DRIVE_UTC").ok().and_then(|t| t.parse().ok()).unwrap_or_else(now);
        let mut d = Self::plan(g, route, steps, leg, along, speed, Receiver::new(0x5eed), utc);
        d.place(route);
        d.solve(0.0);
        d
    }

    /// On `route` instead, from where the car is, as it's going.
    pub fn replan(&mut self, g: &Routing, route: &Route, steps: &[Step], leg: u64) {
        let along = nearest(route, self.car.at, 0.0, 500.0);
        let receiver = self.receiver.clone();
        let mut d = Self::plan(g, route, steps, leg, along, self.speed, receiver, self.utc);
        (d.car, d.accel, d.clock, d.next_epoch, d.sent) = (self.car, self.accel, self.clock, self.next_epoch, std::mem::take(&mut self.sent));
        d.next_junction = d.junctions.partition_point(|j| j.at <= along);
        // Across its new road where it is.
        let (p, b) = (point(route, along), heading_over(route, along, 5.0));
        d.lateral.set(across(p, b, d.car.at));
        *self = d;
    }

    #[allow(clippy::too_many_arguments)]
    fn plan(g: &Routing, route: &Route, steps: &[Step], leg: u64, along: f64, speed: f64, receiver: Receiver, utc: f64) -> Self {
        let mut limits = Vec::with_capacity(route.segments.len());
        let mut roads = Vec::with_capacity(route.segments.len());
        let mut stops = Vec::new();
        let mut crossings = Vec::new();
        for (i, &s) in route.segments.iter().enumerate() {
            let (e, back) = g.segment_edge(s);
            let edge = &g.edges[e as usize];
            let posted = edge.maxspeed[back as usize];
            let mut kmh = if posted > 0 { posted as f64 } else { unposted(edge.class, edge.flags & EDGE_LINK != 0) };
            if edge.flags & EDGE_UNPAVED != 0 {
                kmh = kmh.min(edge.speed[back as usize] as f64 / 0.8);
            }
            let end = route.segment_end[i];
            limits.push((end, kmh / 3.6));
            roads.push(Road::of(g, s));
            // A stop sign before the junction the segment reaches, unless
            // it's where the route merges onto a freeway.
            let (_, v) = g.ends(s);
            let vertex = &g.vertices[v as usize];
            let merging = route.segments.get(i + 1).is_some_and(|&n| g.edge_of(n).flags & EDGE_LIMITED_ACCESS != 0);
            let signed = edge.stops[back as usize] > 0 || (vertex.flags & VERTEX_STOP != 0 && edge.class >= CLASS_TERTIARY);
            if i + 1 < route.segments.len() && signed && vertex.roads >= 3 && !merging && end > along + 3.0 {
                stops.push(end);
            }
            if i + 1 < route.segments.len() && vertex.roads >= 3 {
                crossings.push(end);
            }
        }
        stops.push(route.meters);
        let left_hand = roads.first().is_some_and(|r| r.left_hand);
        let ready = steps.iter().filter_map(|s| Ready::of(s, left_hand)).collect();
        let junctions = Self::junctions(g, route, &roads);
        let samples = (route.meters / SAMPLE).ceil() as usize + 1;
        let (curves, first) = (Vec::new(), ((along / SAMPLE) as usize).saturating_sub(HOLD));
        let next_junction = junctions.partition_point(|j: &Junction| j.at <= along);
        let mut d = Drive {
            along,
            speed,
            leg,
            limits,
            roads,
            ready,
            junctions,
            next_junction,
            crossings,
            arcs: Vec::new(),
            plan: None,
            tracking: 0.0,
            kept: None,
            curves,
            first,
            samples,
            stops,
            next_stop: 0,
            dwell: 0.0,
            stopping: false,
            length: route.meters,
            accel: 0.0,
            car: Car::default(),
            lateral: Lateral::default(),
            receiver,
            clock: 0.0,
            utc,
            next_epoch: ((utc * receiver::RATE).floor() + 1.0) / receiver::RATE - utc,
            sent: VecDeque::new(),
        };
        d.next_stop = d.stops.partition_point(|&s| s < along - 1.0);
        d.arcs = d.corners(route);
        // A stop's line short of the junction: where the turn through it
        // begins.
        for s in d.stops.iter_mut() {
            if let Some(a) = d.arcs.iter().find(|a| a.from < *s && *s <= a.to) {
                *s = s.min(a.from.max(along));
            }
        }
        d
    }

    /// The route's corners, turns and sharp bends, and the way round each.
    fn corners(&self, route: &Route) -> Vec<Arc> {
        // Each corner's sharpest point.
        let mut found: Vec<(f64, f64)> = Vec::new();
        for &a in route.along.iter().take(route.line.len().saturating_sub(1)).skip(1) {
            let t = turn(heading_over(route, a, LEG), heading_over(route, a, -LEG)).abs();
            if t < SHALLOW {
                continue;
            }
            match found.last_mut() {
                Some(last) if a - last.0 < LEG => {
                    if t > last.1 {
                        *last = (a, t);
                    }
                }
                _ => found.push((a, t)),
            }
        }
        // A turn round (a U-turn's crossover), too much for one arc: two
        // corners, each the sharpest of its half.
        let mut split = Vec::with_capacity(found.len());
        for &(a, t) in &found {
            let sweep = turn(heading_over(route, a + LEG / 2.0, LEG / 2.0), heading_over(route, a - LEG / 2.0, -LEG / 2.0)).abs();
            if sweep < 120.0 {
                split.push((a, t));
                continue;
            }
            let t = sweep;
            let metres = |lo: f64, hi: f64| (0..).map(move |i| lo.max(0.0) + i as f64).take_while(move |&d| d < hi.min(route.meters));
            let h0 = heading_over(route, a - LEG, -LEG / 2.0);
            let half = metres(a - LEG, a + LEG).find(|&d| turn(heading_over(route, d, LEG / 4.0), h0).abs() >= 0.5 * t).unwrap_or(a);
            let sharpest = |lo: f64, hi: f64| {
                metres(lo, hi).map(|d| (d, turn(heading_over(route, d, LEG / 4.0), heading_over(route, d, -LEG / 4.0)).abs())).max_by(|x, y| x.1.total_cmp(&y.1))
            };
            split.extend(sharpest(a - LEG, half - 2.0));
            split.extend(sharpest(half + 2.0, a + LEG));
        }
        // Turns at junctions, and corners as drawn (a road's turn at a node or
        // two): a bend in the road is driven down its lane.
        let crossing = |a: f64| {
            let k = self.crossings.partition_point(|&c| c < a - LEG / 2.0);
            self.crossings.get(k).is_some_and(|&c| c <= a + LEG / 2.0)
        };
        let sharp = |a: f64, t: f64| turn(heading_over(route, a + 4.0, 6.0), heading_over(route, a - 4.0, -6.0)).abs() >= 0.8 * t;
        let found: Vec<(f64, f64)> = split.into_iter().filter(|&(a, t)| crossing(a) || sharp(a, t)).collect();
        (0..found.len())
            .filter_map(|k| {
                let a = found[k].0;
                let before = if k > 0 { a - found[k - 1].0 } else { a };
                let after = found.get(k + 1).map_or(route.meters - a, |n| n.0 - a);
                self.round(route, a, before, after, None)
            })
            .collect()
    }

    /// The way round the corner `a` metres along, `before` and `after`
    /// metres from the corners either side: from the lane in to the lane
    /// out, as fast as a driver takes it within the room there is, the
    /// sideways pull a corner's taken with, and the rate the wheel's
    /// turned at.
    fn round(&self, route: &Route, a: f64, before: f64, after: f64, from_lane: Option<f64>) -> Option<Arc> {
        // The ways in and out, as straight lines through their parts away
        // from the corner, and their headings.
        let (qa, qb) = (point(route, a - LEG / 2.0), point(route, a + LEG / 2.0));
        let (b_in, b_out) = (heading_over(route, a - LEG / 2.0, -LEG / 2.0), heading_over(route, a + LEG / 2.0, LEG / 2.0));
        let sweep = turn(b_out, b_in);
        if sweep.abs() < SHALLOW || sweep.abs() >= 150.0 {
            return None;
        }
        // A corner the car slows for, not a kink in the drawing it takes
        // at speed.
        let v_bend = bend(route, a);
        if !v_bend.is_finite() || v_bend * v_bend / (4.0 - 0.07 * v_bend) > LARGEST {
            return None;
        }
        let (lane_in, lane_out) = (from_lane.unwrap_or_else(|| self.wanted(a - 2.0)), self.wanted(a + 2.0));
        // Where the lanes' lines cross: `t` on from `qa` along the way
        // in, `u` on from `qb` along the way out (m).
        let dir = |b: f64| {
            let (s, c) = b.to_radians().sin_cos();
            ([s, c], [c, -s])
        };
        let ((da, na), (db, nb)) = (dir(b_in), dir(b_out));
        let q = delta(qa, qb);
        let rhs = [q[0] + nb[0] * lane_out - na[0] * lane_in, q[1] + nb[1] * lane_out - na[1] * lane_in];
        let det = db[0] * da[1] - da[0] * db[1];
        let t = (db[0] * rhs[1] - db[1] * rhs[0]) / det;
        let u = (da[0] * rhs[1] - da[1] * rhs[0]) / det;
        let corner = [na[0] * lane_in + da[0] * t, na[1] * lane_in + da[1] * t];
        let (in_at, out_at) = (a - LEG / 2.0 + t, a + LEG / 2.0 + u);
        // Within the roads either side, short of the corners before and
        // after.
        let room = (in_at - (a - 0.45 * before)).min(a + 0.45 * after - out_at).max(0.0);
        // At `v`, the arc its sideways pull allows, wound on at the rate a
        // driver turns the wheel: the transition the curvature takes to
        // build at that speed.
        let shape = |v: f64| {
            let radius = (v * v / comfort(v)).max(MIN_RADIUS + 0.4);
            (radius, v / radius / PLANNED_STEER)
        };
        // The kerb inside the corner: the roads' paved edges on the side it
        // turns to, rounded by a kerb return of `KERB` m about `kerb`.
        let side = sweep.signum();
        let edge = |d: f64| self.roads[self.segment(d)].edges[(side > 0.0) as usize] + side * KERB;
        let (k_in, k_out) = (edge(a - 2.0), edge(a + 2.0));
        let rhs = [q[0] + nb[0] * k_out - na[0] * k_in, q[1] + nb[1] * k_out - na[1] * k_in];
        let tk = (db[0] * rhs[1] - db[1] * rhs[0]) / det;
        let kerb = [na[0] * k_in + da[0] * tk, na[1] * k_in + da[1] * tk];
        // Clear of it by half the car and a little.
        let clear = |r: f64, l: f64| {
            let tangent = tangent(r, l, sweep);
            let start = [corner[0] - da[0] * tangent, corner[1] - da[1] * tangent];
            spiral(r, l, sweep).iter().step_by(4).all(|(p, _, _)| {
                let at = [start[0] + da[0] * p[0] + na[0] * p[1], start[1] + da[1] * p[0] + na[1] * p[1]];
                (at[0] - kerb[0]).hypot(at[1] - kerb[1]) >= KERB + 0.5 * CAR_WIDTH + 0.3
            })
        };
        // The fastest that fits the room and keeps off the kerb: what they
        // leave, slower. (Where nothing keeps off it, the kerb's not where
        // the lanes put it: the room alone.)
        let kerbed = {
            let (r, l) = shape(CRAWL);
            clear(r, l)
        };
        let fits = |v: f64| {
            let (r, l) = shape(v);
            tangent(r, l, sweep) <= room && (!kerbed || clear(r, l))
        };
        let (mut lo, mut hi) = (CRAWL, v_bend.max(CRAWL));
        if fits(hi) {
            lo = hi;
        } else {
            for _ in 0..24 {
                let mid = 0.5 * (lo + hi);
                if fits(mid) { lo = mid } else { hi = mid }
            }
        }
        let v = lo;
        let (radius, mut transition) = shape(v);
        // Too little room even crawling: the tightest the car turns, wound
        // on as fast as its wheel goes.
        if !fits(v) {
            transition = transition.min(v / radius / STEER_RATE);
        }
        if v * v / radius > GRIP {
            return None;
        }
        let path = spiral(radius, transition, sweep);
        let tangent = tangent(radius, transition, sweep);
        let start = [corner[0] - da[0] * tangent, corner[1] - da[1] * tangent];
        let points = path.iter().map(|(p, _, _)| shift(qa, [start[0] + da[0] * p[0] + na[0] * p[1], start[1] + da[1] * p[0] + na[1] * p[1]])).collect();
        let curvature = path.iter().map(|(_, _, k)| *k).collect();
        Some(Arc { from: in_at - tangent, to: out_at + tangent, radius, speed: v, corner: a, room: [before, after], lane_in, points, curvature })
    }

    /// The junctions between the route's segments, and how each is driven
    /// through.
    fn junctions(g: &Routing, route: &Route, roads: &[Road]) -> Vec<Junction> {
        let mut out = Vec::new();
        for i in 0..route.segments.len().saturating_sub(1) {
            let at = route.segment_end[i];
            if at < 1.0 || at > route.meters - 1.0 {
                continue;
            }
            let (from, to) = (g.original(route.segments[i]), g.original(route.segments[i + 1]));
            let (b_in, b_out) = (heading_over(route, at, -25.0), heading_over(route, at, 25.0));
            let p = point(route, at);
            let mut j = Junction { at, through: Through::On, road: Vec::new(), bearing: b_in, side: 0.0, after: i + 1 };
            if turn(b_out, b_in).abs() >= SHALLOW {
                j.through = Through::Turn;
                j.side = turn(b_out, b_in).signum();
                out.push(j);
                continue;
            }
            let (_, v) = g.ends(from);
            let same_edge = |a: u32, b: u32| a / 2 == b / 2;
            // The road in goes on: the route leaves it. The road on comes
            // from further back: the route joins it.
            let straightest = |it: &mut dyn Iterator<Item = u32>, angle: &dyn Fn(u32) -> f64| it.map(|s| (angle(s).abs(), s)).filter(|a| a.0 < 30.0).min_by(|a, b| a.0.total_cmp(&b.0)).map(|a| a.1);
            // Only where the other road is the road through: a carriageway
            // over a ramp, a greater road over a lesser, else the
            // straighter.
            let ours = g.turn_angle(from, to).abs();
            let rank = |s: u32| {
                let e = g.edge_of(s);
                (e.flags & EDGE_LINK != 0, e.class)
            };
            let goes_on = straightest(&mut g.leaving(v).filter(|&o| o != to && !same_edge(o, from)), &|o| g.turn_angle(from, o))
                .filter(|&o| rank(o) < rank(to) || (rank(o) == rank(to) && g.turn_angle(from, o).abs() < ours));
            let comes_in = straightest(&mut g.reaching(v).filter(|&r| r != from && !same_edge(r, to)), &|r| g.turn_angle(r, to))
                .filter(|&r| rank(r) < rank(from) || (rank(r) == rank(from) && g.turn_angle(r, to).abs() < ours));
            let (a, b) = (&roads[i], &roads[i + 1]);
            let through = match (goes_on.is_some(), comes_in.is_some()) {
                (true, _) => Through::Split,
                (false, true) => Through::Merge,
                _ if a.oneway != b.oneway => Through::Redrawn,
                _ => Through::On,
            };
            j.through = through;
            let reach = KEPT + 100.0;
            let straight = |b: f64, d: f64| {
                let (s, c) = b.to_radians().sin_cos();
                shift(p, [d * s, d * c])
            };
            let probe = match through {
                Through::Split => {
                    j.road = goes_on.map_or_else(|| vec![p, straight(b_in, reach)], |o| road_on(g, o, reach));
                    at + 100.0
                }
                Through::Merge => {
                    j.bearing = b_out;
                    j.road = comes_in.map_or_else(|| vec![straight(b_out, -reach), p], |r| road_back(g, r, reach));
                    at - 100.0
                }
                _ => at,
            };
            if probe != at {
                let l = beside(&j.road, point(route, probe.clamp(0.0, route.meters)));
                j.side = l.signum();
                if l.abs() < 1.0 {
                    j.through = Through::On;
                }
            }
            out.push(j);
        }
        out
    }

    /// Which segment `d` metres along is on (index into the route's).
    fn segment(&self, d: f64) -> usize {
        self.limits.partition_point(|l| l.0 < d).min(self.limits.len().saturating_sub(1))
    }

    /// The limit `d` metres along, m/s.
    fn limit(&self, d: f64) -> f64 {
        self.limits.get(self.segment(d)).map_or(f64::INFINITY, |l| l.1)
    }

    /// The lane the car means to be in `d` metres along, metres right of
    /// the line: one in from the slow side on a freeway of three lanes or
    /// more, else the slow side's; ahead of a step, a lane for its way.
    fn wanted(&self, d: f64) -> f64 {
        let i = self.segment(d);
        let Some(r) = self.roads.get(i) else { return 0.0 };
        if r.narrow.is_some() {
            return r.lane(0);
        }
        let lanes = r.driving();
        // Where traffic keeps to the slow lane, there; else on a freeway of
        // three lanes or more, one in from it, out of the way of the
        // ramps' traffic.
        let mut cruise = r.slow_lane(if r.freeway && lanes.len() >= 3 && !r.keeps_slow { 1 } else { 0 });
        // Under way in a lane, kept to it where lanes are added or drawn
        // otherwise: a driver keeps its lane unless the way on needs
        // another, or it ends. (On a freeway, the lane kept is the one in
        // from the slow side: as lanes are added for the ramps, the same.)
        if self.clock > 0.0 && !r.freeway {
            let here = self.roads[self.segment(self.along)];
            let o = self.lateral.offset;
            let settled = self.lateral.span == 0.0 && here.driving().any(|j| (here.lane(j) - o).abs() < 0.3 * here.width);
            if let Some(j) = lanes.clone().min_by(|&a, &b| (r.lane(a) - o).abs().total_cmp(&(r.lane(b) - o).abs()))
                && settled
                && (r.lane(j) - o).abs() < 0.6 * r.width
            {
                cruise = j;
            }
        }
        // Out of a turn, the lane it brings the car to: as many lanes in
        // from the turn's inside as the lane it turns from (the leftmost for
        // a turn left from the leftmost); moved over from a while on.
        let k = self.junctions.partition_point(|j| j.at <= d + 2.0);
        if let Some(j) = self.junctions[..k].iter().rev().take_while(|j| j.through == Through::On || j.through == Through::Turn).find(|j| j.through == Through::Turn)
            && d + 2.0 - j.at < AFTER_TURN + 3.0 * self.limit(d)
        {
            let from = &self.roads[j.after.saturating_sub(1)];
            let before = from.driving();
            let o = self.wanted(j.at - 3.0);
            let k = before.clone().min_by(|&a, &b| (from.lane(a) - o).abs().total_cmp(&(from.lane(b) - o).abs())).unwrap_or(before.start);
            let rank = if j.side < 0.0 { k - before.start } else { before.end - 1 - k }.min(lanes.len() - 1);
            cruise = if j.side < 0.0 { lanes.start + rank } else { lanes.end - 1 - rank };
        }
        let k = self.ready.partition_point(|s| s.at <= d + 0.5);
        let Some(step) = self.ready.get(k) else { return r.lane(cruise) };
        let to = d - step.at;
        if step.across && to > -CENTRE_TURN && i == step.segment && let Some(c) = r.centre_lane() {
            return r.lane(c);
        }
        let n = lanes.len();
        let target = if !step.lanes.is_empty() {
            // The lane for the way nearest the one it's in, the step's
            // lanes spread across the road's where they number otherwise.
            let m = step.lanes.len();
            let map = |jj: usize| if m == n || m == 1 { lanes.start + jj.min(n - 1) } else { lanes.start + ((jj as f64 * (n - 1) as f64 / (m - 1) as f64).round() as usize) };
            (0..m).filter(|&jj| step.lanes[jj]).map(map).min_by_key(|&j| j.abs_diff(cruise)).unwrap_or(cruise)
        } else {
            match step.side {
                Some(Side::Left) => lanes.start,
                Some(Side::Right) => lanes.end - 1,
                Some(Side::Slow) => r.slow_lane(0),
                Some(Side::Fast) => r.slow_lane(n - 1),
                None => cruise,
            }
        };
        let base = if r.freeway { READY_FREEWAY } else { READY };
        let reach = base + target.abs_diff(cruise) as f64 * READY_PER_LANE * self.limit(d);
        if -to <= reach {
            return r.lane(target);
        }
        // A while before that, not moved away from it: kept to the lane it's
        // in where that's nearer the step's than the cruising lane is.
        if -to <= reach + LOOKING * self.limit(d) && i == self.segment(self.along) {
            let here = (lanes.start..lanes.end).min_by(|&a, &b| (r.lane(a) - self.lateral.offset).abs().total_cmp(&(r.lane(b) - self.lateral.offset).abs())).unwrap_or(cruise);
            if here.abs_diff(target) < cruise.abs_diff(target) {
                return r.lane(here);
            }
        }
        r.lane(cruise)
    }

    /// The lanes the car has still to cross for the next step ahead of `d`
    /// metres along, on the road it's on, and the room it has to cross
    /// them in (m): to where its way round the step begins.
    fn pending(&self, d: f64) -> Option<(f64, f64)> {
        let k = self.ready.partition_point(|s| s.at <= d + 0.5);
        let step = self.ready.get(k)?;
        // Not past a junction it turns, splits or merges at first: its lanes
        // are another road's.
        let first = self.junctions.partition_point(|j| j.at <= d);
        if self.junctions[first..].iter().take_while(|j| j.at < step.at - 1.0).any(|j| j.through != Through::On) {
            return None;
        }
        let r = &self.roads[self.segment(step.at - 0.5)];
        let target = self.wanted(step.at - 0.5);
        let l = &self.lateral;
        let now = if l.span > 0.0 { l.to } else { l.offset };
        let lanes = ((target - now).abs() / r.width).round();
        let ends = self.arcs.iter().find(|a| (a.from..=a.to + 1.0).contains(&step.at)).map_or(step.at - 15.0, |a| a.from - 5.0);
        (lanes >= 1.0).then_some((lanes, ends - d))
    }

    /// Where a split or merge holds the car, `d` metres along, metres
    /// right of the line: through a split, kept to the lane `kept` from
    /// before it until the road taken meets it; ahead of a merge, kept to
    /// its ramp until the ramp has brought it to the lane it joins.
    fn held(&self, k: usize, d: f64, route: &Route, kept: f64) -> Option<f64> {
        let j = self.junctions.get(k)?;
        let s = j.side;
        let within = match j.through {
            Through::Split | Through::Redrawn => (j.at..j.at + KEPT).contains(&d),
            Through::Merge => (j.at - KEPT..=j.at).contains(&d),
            _ => false,
        };
        if !within || turn(heading_over(route, d, 2.0), j.bearing).abs() > SHALLOW {
            return None;
        }
        // How far right of the road through the route is: on the side it
        // leaves or joins by, or no longer held.
        if j.through == Through::Redrawn {
            // Where it was, on the road as now drawn.
            let r = &self.roads[self.segment(d)];
            let lanes = r.driving();
            let (lo, hi) = (r.lane(lanes.start), r.lane(lanes.end - 1));
            let o = kept.clamp(lo.min(hi), lo.max(hi));
            return ((o - self.wanted(d)).abs() > IN_LANE).then_some(o);
        }
        let l = beside(&j.road, point(route, d));
        if s * l < 0.0 {
            return None;
        }
        if j.through == Through::Split {
            let new = self.wanted(d);
            let o = s * (s * (kept - l)).max(s * new);
            (o != new).then_some(o)
        } else {
            let joined = self.joined(k);
            let ramp = self.wanted(d);
            let o = s * (s * ramp).max(s * (joined - l));
            (o != ramp).then_some(o)
        }
    }

    /// The lane a merge joins: the one on the side it joins from.
    fn joined(&self, k: usize) -> f64 {
        let j = &self.junctions[k];
        let r = &self.roads[j.after];
        let lanes = r.driving();
        r.lane(if j.side > 0.0 { lanes.end - 1 } else { lanes.start })
    }

    /// The car across the road on `h` seconds, `d` metres along: held by a
    /// split or merge, else moving over toward the lane it wants.
    fn move_over(&mut self, route: &Route, d: f64, h: f64) {
        // Junctions passed.
        while let Some((at, through)) = self.junctions.get(self.next_junction).map(|j| (j.at, j.through))
            && at <= d
        {
            match through {
                Through::Turn => self.lateral.set(self.wanted(d)),
                Through::Split | Through::Redrawn => self.kept = Some((self.next_junction, self.lateral.offset)),
                _ => {}
            }
            self.next_junction += 1;
        }
        let held = match self.kept {
            Some((k, kept)) => {
                let o = self.held(k, d, route, kept);
                if o.is_none() {
                    self.kept = None;
                }
                o
            }
            None => self.junctions.get(self.next_junction).filter(|j| j.through == Through::Merge).and_then(|_| self.held(self.next_junction, d, route, 0.0)),
        };
        let l = &mut self.lateral;
        if let Some(o) = held {
            l.set(o);
            l.rest = 0.0;
            return;
        }
        l.rest += h;
        if l.span > 0.0 {
            l.t += h;
            l.offset = l.at(0.0);
            if l.t >= l.span {
                if (l.to - l.from).abs() > 1.0 {
                    l.rest = 0.0;
                }
                l.set(l.to);
            }
            return;
        }
        let want = self.wanted(d);
        let width = self.roads[self.segment(d)].width;
        // Round a corner, the lane kept.
        if self.arcs.get(self.arcs.partition_point(|a| a.to < d)).is_some_and(|a| a.from - (1.5 * self.speed).max(5.0) - 2.0 <= d) {
            return;
        }
        // Short of room for the lanes still to cross ahead of a step, the
        // changes made briskly, one on another.
        let (mut change, mut between) = (LANE_CHANGE, BETWEEN_CHANGES);
        if let Some((lanes, room)) = self.pending(d) {
            let time = room.max(0.0) / self.speed.max(1.0);
            if time < lanes * LANE_CHANGE + (lanes - 1.0) * BETWEEN_CHANGES {
                between = QUICK_BETWEEN;
                change = ((time - (lanes - 1.0) * QUICK_BETWEEN) / lanes).clamp(QUICK_CHANGE, LANE_CHANGE);
            }
        }
        let l = &mut self.lateral;
        let gap = want - l.offset;
        if gap.abs() <= IN_LANE {
            return;
        }
        // A lane's shift as the road's lanes change, made at once; a change
        // of lanes, a lane at a time, once under way and a while after the
        // last.
        let to = if gap.abs() < 0.6 * width {
            want
        } else if l.rest >= between && self.speed > 2.0 {
            if gap.abs() < 1.5 * width { want } else { l.offset + gap.signum() * width }
        } else {
            return;
        };
        // Longer the faster it goes: about five seconds a lane at freeway
        // speeds.
        let change = change * (1.0 + 0.02 * (self.speed - 14.0)).clamp(1.0, 1.4);
        let span = change * ((to - l.offset).abs() / 3.5).sqrt().clamp(0.75, 1.5);
        *l = Lateral { offset: l.offset, from: l.offset, to, t: 0.0, span, rest: l.rest };
    }

    /// The car set down `along` metres down the route, in the lane it
    /// wants, facing the road's way.
    fn place(&mut self, route: &Route) {
        let o = self.wanted(self.along);
        self.lateral = Lateral { rest: BETWEEN_CHANGES, ..Default::default() };
        self.lateral.set(o);
        let yaw = self.look(route);
        let (s, c) = yaw.to_radians().sin_cos();
        self.car = Car { at: shift(point(route, self.along), [o * c, -o * s]), yaw, curvature: 0.0, rate: 0.0 };
    }

    /// How far ahead of the car curves matter, metres: as far as it takes
    /// to slow from the speed it's going, as it plans to.
    fn reach(&self) -> f64 {
        self.speed * self.speed / (2.0 * PLANNED_BRAKING) + 2.0 * SAMPLE
    }

    /// Curves worked out as far as the car looks ahead from `d` metres
    /// along.
    fn look_ahead(&mut self, route: &Route, d: f64) {
        let want = (((d + self.reach()) / SAMPLE).ceil() as usize + HOLD + 2).min(self.samples);
        while self.first + self.curves.len() < want {
            let s = (self.first + self.curves.len()) as f64 * SAMPLE;
            self.curves.push(bend(route, s).min(self.round_speed(s)).min(self.plan_speed(s)));
        }
    }

    /// The speed the way planned allows `s` metres along, m/s: its curve's
    /// pull, and how fast the pull builds (lateral jerk), within what
    /// drivers take.
    fn plan_speed(&self, s: f64) -> f64 {
        let Some(p) = &self.plan else { return f64::INFINITY };
        let n = p.points.len();
        let i = ((s - p.from) / PLAN_STEP).round();
        if i < 0.0 || i >= n as f64 {
            return f64::INFINITY;
        }
        let i = i as usize;
        let k = (5.0 / PLAN_STEP) as usize;
        let (lo, hi) = (i.saturating_sub(k), (i + k).min(n - 1));
        // (Round a planned corner, at its own speed. Freeways and their
        // ramps are drawn smooth, their curves eased into as built: only
        // their pull, as gently as a planned corner's.)
        if p.cornering[lo..=hi].iter().any(|&c| c) {
            return f64::INFINITY;
        }
        let r = &self.roads[self.segment(s)];
        let most = p.curvature[lo..=hi].iter().fold(0.0f64, |m, c| m.max(c.abs()));
        let pull = if most > 1e-6 { cornering(1.0 / most) } else { f64::INFINITY };
        if r.freeway || r.link {
            // v² k = comfort(v), solved for v.
            let k = most.max(1e-9);
            let b = 0.06 / k;
            return ((-b + (b * b + 4.0 * 3.3 / k).sqrt()) / 2.0).min(pull).max(CRAWL);
        }
        let rate = (p.curvature[hi] - p.curvature[lo]).abs() / ((hi - lo) as f64 * PLAN_STEP).max(1.0);
        let jerk = if rate > 1e-7 { (LATERAL_JERK / rate).cbrt() } else { f64::INFINITY };
        pull.min(jerk).min(self.sight_speed(p, i, s)).max(CRAWL)
    }

    /// The speed a driver can stop from in the way it sees clear ahead,
    /// `i` along the plan (`s` m along), round a bend on a road both ways:
    /// as far as a line of sight stays within the road's verges or hedges,
    /// and on a road too narrow for two, half that, as an oncoming car
    /// must stop too (as Britain's Highway Code, rule 126, has it).
    fn sight_speed(&self, p: &Plan, i: usize, s: f64) -> f64 {
        let r = &self.roads[self.segment(s)];
        if r.oneway || r.freeway {
            return f64::INFINITY;
        }
        let clear = if r.narrow.is_some() { NARROW_CLEAR } else { CLEAR };
        let n = p.points.len();
        let a = p.points[i];
        let mut seen = 0.0;
        for j in i + 2..n {
            let b = p.points[j];
            let (ab, len) = {
                let v = [b[0] - a[0], b[1] - a[1]];
                (v, v[0].hypot(v[1]))
            };
            if len < 1e-6 {
                continue;
            }
            // The road between, off the line of sight.
            let blocked = (i + 1..j).any(|k| {
                let q = p.points[k];
                ((q[0] - a[0]) * ab[1] - (q[1] - a[1]) * ab[0]).abs() / len > clear
            });
            if blocked {
                break;
            }
            seen = (j - i) as f64 * PLAN_STEP;
            if seen > SIGHT {
                return f64::INFINITY;
            }
        }
        if i + 2 + (seen / PLAN_STEP) as usize >= n {
            return f64::INFINITY;
        }
        let room = if r.narrow.is_some() { 0.5 * seen } else { seen };
        // v t + v² / 2b within the room.
        STOPPING_BRAKE * (-REACTION + (REACTION * REACTION + 2.0 * room / STOPPING_BRAKE).sqrt())
    }

    /// The speed a planned corner allows `s` metres along, m/s.
    fn round_speed(&self, s: f64) -> f64 {
        let k = self.arcs.partition_point(|a| a.to < s);
        self.arcs.get(k).and_then(|a| a.index(s).map(|i| a.speed_at(i))).unwrap_or(f64::INFINITY)
    }

    /// The speed curves allow at sample `k`, as a driver takes them: each
    /// curve's slowest held across it and a little either side, so a curve
    /// drawn unevenly is taken at one speed, not braked for and pulled
    /// away from by turns.
    fn curve(&self, k: usize) -> Option<f64> {
        (k < self.samples).then(|| {
            let from = k.saturating_sub(HOLD).max(self.first) - self.first;
            let to = (k + HOLD + 1).saturating_sub(self.first).min(self.curves.len());
            self.curves.get(from..to).map_or(f64::INFINITY, |c| c.iter().copied().fold(f64::INFINITY, f64::min))
        })
    }

    /// The most the car may go at `d` metres along, over a step of `dt`
    /// seconds: what curves and limits from `lead` metres on, and the next
    /// stop ahead, leave it room to slow for.
    fn allowed(&self, at: f64, lead: f64, dt: f64) -> f64 {
        let d = at + lead;
        let k = (d / SAMPLE).floor() as usize;
        let here = self.curve(k).unwrap_or(f64::INFINITY).min(self.limit(d));
        let reach = self.reach();
        let mut best = here;
        let mut j = k + 1;
        while let Some(c) = self.curve(j) {
            let s = j as f64 * SAMPLE;
            if s - d > reach {
                break;
            }
            let v = c.min(self.limit(s));
            best = best.min((v * v + 2.0 * PLANNED_BRAKING * (s - d)).sqrt());
            j += 1;
        }
        // A lower limit slowed for by where it begins, not the sample after.
        let mut i = self.segment(d) + 1;
        while let (Some(&(start, _)), Some(&(_, v))) = (self.limits.get(i - 1), self.limits.get(i)) {
            if start - d > reach {
                break;
            }
            best = best.min((v * v + 2.0 * PLANNED_BRAKING * (start - d).max(0.0)).sqrt());
            i += 1;
        }
        // Lanes still to cross for a step ahead in town: slow enough to
        // cross them, briskly, in the room left. (On a freeway, the change
        // is made in the room there is.)
        if !self.roads[self.segment(at)].freeway
            && let Some((lanes, room)) = self.pending(at)
        {
            let time = lanes * QUICK_CHANGE + (lanes - 1.0) * QUICK_BETWEEN;
            // Slowed for as a driver slows, never braked hard for.
            best = best.min((room / time).max(LANE_CRAWL).max(self.speed - BRAKING * dt.max(0.1) - 1.0));
        }
        // To the stop, slowing evenly to rest at its line from as far ahead
        // as the pedals take to change over: so that where the step ends,
        // the car can still stop by it. Past the last, the leg's end, it
        // stays at rest.
        match self.stops.get(self.next_stop) {
            Some(&s) => {
                let b = BRAKING * dt;
                let to = self.way_to(s) + self.along - at;
                best.min(-b + (b * b + 2.0 * BRAKING * (to - lead.min(to - 0.5)).max(0.0)).sqrt())
            }
            None => 0.0,
        }
    }

    /// How far the car has to go to `s` m along, m: along the way it
    /// plans to take, which round a corner is shorter than the line.
    fn way_to(&self, s: f64) -> f64 {
        let left = s - self.along;
        let Some(p) = &self.plan else { return left };
        let end = p.from + (p.points.len() - 1) as f64 * PLAN_STEP;
        if left <= 0.0 || s > end || self.along < p.from {
            return left;
        }
        let (i, j) = (p.index(self.along), p.index(s));
        let (k0, k1) = (i.ceil() as usize, j.floor() as usize);
        let gap = |a: [f64; 2], b: [f64; 2]| (b[0] - a[0]).hypot(b[1] - a[1]);
        if k0 > k1 {
            return gap(p.at(i), p.at(j));
        }
        let mut way = gap(p.at(i), p.points[k0]) + gap(p.points[k1], p.at(j));
        for k in k0..k1 {
            way += gap(p.points[k], p.points[k + 1]);
        }
        way
    }

    /// Acceleration on from `v` m/s.
    fn pickup(v: f64) -> f64 {
        (ACCELERATION - 0.03 * v).max(0.8)
    }

    /// The speed to go on at for `dt` seconds: toward what's allowed, the
    /// pedals pressed and eased off as fast as a driver does.
    fn throttle(&mut self, route: &Route, dt: f64) -> f64 {
        if self.plan.as_ref().is_none_or(|p| self.stale(p, self.along)) {
            self.new_plan(route, self.along, self.speed);
        }
        // Curves and limits ahead are slowed for from as far ahead as the
        // car goes while its pedals change over to braking.
        let lead = self.speed * (self.accel.max(0.0) + BRAKING) / JERK / 2.0;
        self.look_ahead(route, self.along + lead);
        let allowed = self.allowed(self.along, lead, dt);
        let (mut want, mut hard) = if self.speed < allowed {
            // Easing off as it nears what's allowed, in time for the pedal to
            // come up at its usual rate, sooner where what's allowed falls
            // as the car goes (slowing for something ahead).
            let gap = allowed - self.speed;
            let falling = ((allowed - self.allowed(self.along + 0.5 * self.speed, lead, dt)) / 0.5).max(0.0);
            let a = Self::pickup(self.speed).min(CLOSING * gap + 0.05).min((2.0 * JERK * gap).sqrt() * 0.7 + 0.05 - falling).max(0.0);
            ((self.speed + a * dt).min(allowed), false)
        } else {
            // A small excess eased off.
            let excess = self.speed - allowed;
            let hard = excess >= 2.0;
            let rate = if hard { HARD_BRAKING } else { BRAKING.min(CLOSING * excess + 0.3) };
            ((self.speed - rate * dt).max(allowed), hard)
        };
        // Braking to rest at a stop's line, from when that takes the
        // braking planned for until stopped, as hard as it takes, easing
        // off toward it: speed falling as the 0.7th power of the way left,
        // so the braking tapers to nothing as the car stops.
        let to_stop = self.stops.get(self.next_stop).map_or(f64::INFINITY, |&s| self.way_to(s));
        let need = 0.7 * self.speed * self.speed / (to_stop - 0.1).max(0.05);
        // (Creeping up to it, from further back, more gently.)
        self.stopping |= need >= BRAKING.min(0.6 + 0.25 * self.speed) && self.speed > 0.0;
        if self.stopping {
            // The brake let off as the car comes to rest, but never so far
            // that it can't stop by the line.
            let by_line = self.speed * self.speed / (2.0 * to_stop.max(0.01));
            let need = need.min(HARD_BRAKING).min((2.0 * self.speed).max(by_line));
            want = want.min((self.speed - need * dt).max(0.0));
            hard |= need > BRAKING + 1.0;
        }
        let asked = (want - self.speed) / dt;
        let jerk = if hard && asked < self.accel { HARD_JERK } else { JERK };
        self.accel += (asked - self.accel).clamp(-jerk * dt, jerk * dt);
        // Short of what's allowed, and stopped rather than backing; where
        // what's allowed falls under it, the pedal let up as fast as it goes
        // rather than at once.
        let most = if allowed >= self.speed { allowed } else { self.speed + (self.accel - jerk * dt).max(0.0) * dt };
        let v = (self.speed + self.accel * dt).clamp(0.0, most);
        self.accel = (v - self.speed) / dt;
        v
    }

    /// On `dt` seconds.
    pub fn advance(&mut self, route: &Route, dt: f64) {
        // Waiting at a sign, then away again.
        let mut still = 0.0;
        if self.dwell > 0.0 {
            still = self.dwell.min(dt);
            self.dwell -= still;
        }
        let v0 = self.speed;
        let v1 = if dt > still { self.throttle(route, dt - still) } else { v0 };
        let next = self.stops.get(self.next_stop).copied();
        // The car's motion, in steps that end where the receiver solves.
        let (mut t, mut d) = (0.0, self.along);
        while t < dt {
            let h = TICK.min(dt - t).min((self.next_epoch - self.clock).max(1e-6));
            let mid = t + 0.5 * h;
            let v = if mid < still { 0.0 } else { v0 + (v1 - v0) * ((mid - still) / (dt - still)) };
            self.speed = v;
            self.steer(route, d, v, h);
            // By how far along the way planned it's got: the line's nearest
            // point jumps round a corner from the way in to the way out.
            d = match &self.plan {
                Some(p) if (p.from..p.from + (p.points.len() - 1) as f64 * PLAN_STEP).contains(&d) => {
                    let i = p.nearest(delta(p.origin, self.car.at), p.index(d));
                    p.from + i * PLAN_STEP
                }
                _ => nearest_facing(route, self.car.at, Some(self.car.yaw), d - 2.0, d + v * h + 15.0),
            }
            .max(d)
            .min(self.length);
            self.along = d;
            self.move_over(route, d, h);
            t += h;
            self.clock += h;
            if self.clock >= self.next_epoch - 1e-9 {
                self.solve(receiver::LATENCY);
                self.next_epoch += 1.0 / receiver::RATE;
            }
        }
        self.speed = v1;
        self.along = d;
        // At the line, stopping: stopped there. A stop overrun (as when
        // the leg changed just short of it) is passed rather than braked
        // for behind.
        if let Some(stop) = next
            && let left = self.way_to(stop)
            && (left <= 0.05 || (self.speed < 0.01 && left < 0.5))
        {
            if self.speed < STOPPING {
                self.along = self.along.min(stop);
                self.speed = 0.0;
                self.accel = 0.0;
                self.stopping = false;
                self.next_stop += 1;
                if self.next_stop < self.stops.len() {
                    self.dwell = DWELL;
                }
            } else if self.along > stop + 2.0 {
                self.stopping = false;
                self.next_stop += 1;
            }
        }
    }

    /// The car steered on `h` seconds at `v` m/s, `d` metres along: along
    /// the way it means to take.
    fn steer(&mut self, route: &Route, d: f64, v: f64, h: f64) {
        if v <= 0.0 {
            return;
        }
        // A corner ahead planned again from the lane the car's in, where
        // that's not the one it was planned from (a turn's lane opened
        // late), it's still on the road in, and the car can slow for it as
        // it slows; else the way's eased onto the corner as planned.
        let k = self.arcs.partition_point(|a| a.to < d);
        let on_road = |a: &Arc| {
            let e = self.roads[self.segment(a.from)].edges;
            (e[0]..=e[1]).contains(&self.lateral.offset)
        };
        if let Some(a) = self.arcs.get(k).filter(|a| a.from - (1.5 * v).max(5.0) <= d && (a.lane_in - self.lateral.offset).abs() > 0.5 && self.lateral.span == 0.0 && on_road(a))
            && let Some(again) = self.round(route, a.corner, a.room[0], a.room[1], Some(self.lateral.offset))
            && again.from > d
            && again.speed >= a.speed.min((v * v - 2.0 * BRAKING * (again.from - d - HOLD as f64 * SAMPLE).max(0.0)).max(0.0).sqrt()) - 0.5
        {
            // A stop's line where the turn now begins.
            let (was, now) = (self.arcs[k].clone(), again.from.max(d));
            for s in self.stops.iter_mut().skip(self.next_stop) {
                if was.from - 0.01 <= *s && *s <= was.to.max(again.to) {
                    *s = s.min(now);
                }
            }
            self.arcs[k] = again;
            // Its speed, as far as it's been looked ahead for, again, and the
            // way round it.
            self.curves.clear();
            self.first = ((d / SAMPLE) as usize).saturating_sub(HOLD);
            self.plan = None;
        }
        // Along the way planned: its curvature set a moment ahead, and the
        // car's drift off it taken out.
        if self.plan.as_ref().is_none_or(|p| self.stale(p, d)) {
            self.new_plan(route, d, v);
        }
        let p = self.plan.as_ref().unwrap();
        let car = delta(p.origin, self.car.at);
        let i = p.nearest(car, p.index(d));
        let (k0, u) = (i.floor() as usize, i.fract());
        let k1 = (k0 + 1).min(p.points.len() - 1);
        let b = p.headings[k0] + turn(p.headings[k1].to_degrees(), p.headings[k0].to_degrees()).to_radians() * u;
        let at = p.at(i);
        let (sb, cb) = b.sin_cos();
        let off = (car[0] - at[0]) * cb - (car[1] - at[1]) * sb;
        let yawed = turn(self.car.yaw, b.to_degrees()).to_radians();
        self.tracking = off;
        let ahead = ((i + v * PREVIEW / PLAN_STEP).round() as usize).min(p.points.len() - 1);
        // Settling over `SETTLE` seconds, but over no less than `SETTLE_SPAN`
        // m at a crawl, where the wheel can't keep up with the turns that
        // would take.
        let w = (1.0 / SETTLE).min(v / SETTLE_SPAN);
        let u = v.max(0.5);
        let mut want = p.curvature[ahead] - DAMPING * w / u * yawed - w * w / (u * u) * off;
        // Well off it (pulled up short of a turn, say, or out of a tight one
        // wide): for a point on it ahead, as a driver finds the way again.
        if off.abs() > ASTRAY || yawed.abs() > 0.9 {
            let reach = (1.5 * v).max(8.0);
            let to = p.at((i.max(p.index(d)) + reach / PLAN_STEP).min((p.points.len() - 1) as f64));
            let v0 = [to[0] - car[0], to[1] - car[1]];
            let dist = v0[0].hypot(v0[1]);
            if dist > 0.5 {
                let alpha = (v0[0].atan2(v0[1]) - self.car.yaw.to_radians() + 3.0 * std::f64::consts::PI).rem_euclid(std::f64::consts::TAU) - std::f64::consts::PI;
                want = if alpha.abs() > std::f64::consts::FRAC_PI_2 { alpha.signum() / MIN_RADIUS } else { 2.0 * alpha.sin() / dist };
            }
        }
        self.turn_by(want, v, h);
    }

    /// The way ahead planned again, and the speeds its curves allow looked
    /// ahead for again beyond where the car's already slowing for them.
    fn new_plan(&mut self, route: &Route, d: f64, v: f64) {
        self.plan = Some(self.make_plan(route, d, v));
        let kept = ((d + v * v / (2.0 * PLANNED_BRAKING) + 2.0 * SAMPLE) / SAMPLE).ceil() as usize;
        self.curves.truncate(kept.saturating_sub(self.first));
    }

    /// Whether the plan's to be made again, the car `d` m along: gone far
    /// enough on, or its lane changing otherwise than it was planned.
    fn stale(&self, p: &Plan, d: f64) -> bool {
        let l = &self.lateral;
        let end = p.from + (p.points.len() - 1) as f64 * PLAN_STEP;
        let moving = |to: f64, span: f64| if span > 0.0 { Some(to) } else { None };
        let lane = match (moving(l.to, l.span), moving(p.lane.0, p.lane.1)) {
            (Some(a), Some(b)) => (a - b).abs() > 0.1,
            (None, None) => false,
            _ => true,
        };
        d - p.made >= REPLAN || d < p.from || end < d + self.reach() + 60.0 || lane || p.lane.2 != self.next_junction || self.kept.is_some() != p.kept
    }

    /// The way ahead, from `d` m along at `v` m/s: down the lane the car
    /// means to be in, moving over as it means to, round the corners as
    /// planned; the drawing's kinks and jogs smoothed out, and its first
    /// stretch as it was.
    fn make_plan(&self, route: &Route, d: f64, v: f64) -> Plan {
        let from = d - PLAN_BACK;
        let ahead = (self.reach() + 90.0).max(PLAN_AHEAD).max(v * 8.0);
        let n = ((PLAN_BACK + ahead) / PLAN_STEP).ceil() as usize + 1;
        let origin = self.car.at;
        let mut q = Vec::with_capacity(n);
        let mut weights: Vec<f64> = Vec::with_capacity(n);
        let k = self.arcs.partition_point(|a| a.to < from);
        // Where across the road it'll be, as it goes on moving over as it
        // does: its lane logic run on ahead of it.
        let forecast = {
            let mut twin = self.clone();
            (twin.plan, twin.sent) = (None, VecDeque::new());
            twin.speed = v.max(3.0);
            let h = PLAN_STEP / twin.speed;
            let mut out = Vec::with_capacity(n);
            for i in 0..n {
                let s = from + i as f64 * PLAN_STEP;
                if s > d {
                    twin.along = s;
                    twin.move_over(route, s, h);
                }
                out.push(twin.lateral.offset);
            }
            out
        };
        let offset = |s: f64| forecast[(((s - from) / PLAN_STEP).round().max(0.0) as usize).min(n - 1)];
        let lane_at = |s: f64, o: f64| {
            let at = point(route, s);
            let b = heading_over(route, s - 4.0, 8.0).to_radians();
            shift(at, [o * b.cos(), -o * b.sin()])
        };
        let lane = |s: f64| lane_at(s, offset(s));
        // A corner's way round that meets the lanes either side.
        let meets = |a: &Arc| {
            let gap = |p: [f64; 2], q: [f64; 2]| {
                let v = delta(p, q);
                v[0].hypot(v[1])
            };
            gap(a.points[0], lane(a.from)) < 4.0 && gap(a.points[a.points.len() - 1], lane(a.to)) < 4.0
        };
        let arcs: Vec<&Arc> = self.arcs[k..].iter().take_while(|a| a.from <= from + n as f64 * PLAN_STEP).filter(|a| meets(a)).collect();
        let mut offsets = Vec::with_capacity(n);
        for i in 0..n {
            let s = from + i as f64 * PLAN_STEP;
            let arc = arcs.iter().take_while(|a| a.from <= s).find(|a| a.to >= s);
            if let Some(a) = arc
                && let Some(j) = a.index(s)
            {
                q.push(delta(origin, a.points[j]));
                weights.push(50.0);
                offsets.push(f64::NAN);
                continue;
            }
            let o = offset(s);
            q.push(delta(origin, lane_at(s, o)));
            weights.push(1.0);
            offsets.push(o);
        }
        // Within its lane: where the smoothing strays from its middle by
        // more than the lane leaves room for, held closer, and smoothed
        // again. Where the lane meant moves across, smoothed into the way on
        // with no more room kept.
        // Smoothed over as far as the car's going will smooth it there: as
        // fast as it can go round the way as drawn, and no faster than it
        // gets to from where it is, or than it slows to for what's on.
        let lambda = {
            let rough = smoothed(&q, &weights, &vec![(8.0 / PLAN_STEP).powi(4); n]);
            let mut fast: Vec<f64> = (0..n)
                .map(|i| {
                    let (a, b, c) = (rough[i.saturating_sub(5)], rough[i], rough[(i + 5).min(n - 1)]);
                    let (u, w) = ([b[0] - a[0], b[1] - a[1]], [c[0] - b[0], c[1] - b[1]]);
                    let lengths = u[0].hypot(u[1]) * w[0].hypot(w[1]) * (c[0] - a[0]).hypot(c[1] - a[1]);
                    let k = if lengths > 1e-9 { 2.0 * (u[0] * w[1] - u[1] * w[0]).abs() / lengths } else { 0.0 };
                    let s = from + i as f64 * PLAN_STEP;
                    let reached = (v * v + 2.0 * ACCELERATION * (s - d).max(0.0)).sqrt();
                    self.limit(s).min(if k > 1e-6 { cornering(1.0 / k) } else { f64::INFINITY }).min(reached)
                })
                .collect();
            for i in (0..n - 1).rev() {
                fast[i] = fast[i].min((fast[i + 1] * fast[i + 1] + 2.0 * BRAKING * PLAN_STEP).sqrt());
            }
            (0..n - 2).map(|i| (smoothing(fast[i + 1]) / PLAN_STEP).powi(4)).collect::<Vec<f64>>()
        };
        let span = (smoothing(v) / PLAN_STEP).ceil() as usize;
        // (A jump: where the line and the lane across it don't meet, the way
        // kinked sharper than any car turns.)
        let jumps: Vec<f64> = (0..n)
            .map(|i| {
                let kink = if i > 0 && i + 1 < n && offsets[i].is_finite() {
                    let (a, b, c) = (q[i - 1], q[i], q[i + 1]);
                    (a[0] - 2.0 * b[0] + c[0]).hypot(a[1] - 2.0 * b[1] + c[1])
                } else {
                    0.0
                };
                if kink > 0.2 * PLAN_STEP * PLAN_STEP { kink } else { 0.0 }
            })
            .collect();
        // (As much more room about a jump as it jumps.)
        let room: Vec<f64> = (0..n)
            .map(|i| {
                let r = &self.roads[self.segment(from + i as f64 * PLAN_STEP)];
                if weights[i] > 1.0 {
                    return 0.3;
                }
                let jump = jumps[i.saturating_sub(span)..(i + span + 1).min(n)].iter().fold(0.0f64, |m, &j| m.max(j));
                (0.5 * (r.width - CAR_WIDTH)).clamp(0.3, 0.9) + LANE_SLACK + jump
            })
            .collect();
        for i in 0..n {
            if jumps[i.saturating_sub(2)..(i + 3).min(n)].iter().any(|&j| j > 0.0) && weights[i] <= 1.0 {
                weights[i] = 0.05;
            }
        }
        // Where its points part (a corner's way round not meeting the lane on
        // as drawn), bridged, the lane eased onto the corner over the way
        // there.
        for i in 1..n {
            let gap = (q[i][0] - q[i - 1][0]).hypot(q[i][1] - q[i - 1][1]) - PLAN_STEP;
            if gap > 0.3 {
                let reach = ((gap * 4.0).ceil() as usize).max(3).min(span);
                for j in i.saturating_sub(reach)..(i + reach).min(n) {
                    weights[j] = weights[j].min(if offsets[j].is_nan() { 2.0 } else { 0.05 });
                }
            }
        }
        let mut points = smoothed(&q, &weights, &lambda);
        for _ in 0..8 {
            let mut moved = false;
            for i in 0..n {
                let off = (points[i][0] - q[i][0]).hypot(points[i][1] - q[i][1]);
                let room = room[i];
                if off > room && weights[i] < 30.0 {
                    weights[i] = (weights[i] * (1.0 + 3.0 * (off / room - 1.0).min(3.0))).min(30.0);
                    moved = true;
                }
            }
            if !moved {
                break;
            }
            points = smoothed(&q, &weights, &lambda);
        }
        // Where it was planned before, it's kept to under the car, eased
        // over to the new beyond.
        if let Some(old) = self.plan.as_ref().filter(|_| self.tracking.abs() < ASTRAY) {
            let keep = d + PLAN_KEPT + PLAN_KEPT_TIME * v;
            // Eased over further the more it's changed there.
            let at = (((keep - from) / PLAN_STEP) as usize).min(n - 1);
            let moved = {
                let o = delta(origin, shift(old.origin, old.at(old.index(keep))));
                (o[0] - points[at][0]).hypot(o[1] - points[at][1])
            };
            let ease = smoothing(v) * (1.0 + moved).min(3.0);
            let end = old.from + (old.points.len() - 1) as f64 * PLAN_STEP;
            for (i, p) in points.iter_mut().enumerate() {
                let s = from + i as f64 * PLAN_STEP;
                if s > keep + ease || s > end {
                    break;
                }
                if s >= old.from {
                    let o = delta(origin, shift(old.origin, old.at(old.index(s))));
                    let u = smooth(1.0 - (s - keep) / ease);
                    *p = [p[0] + (o[0] - p[0]) * u, p[1] + (o[1] - p[1]) * u];
                }
            }
        }
        let mut headings = vec![0.0; n];
        for i in 0..n {
            let (a, b) = (points[i.saturating_sub(1)], points[(i + 1).min(n - 1)]);
            headings[i] = (b[0] - a[0]).atan2(b[1] - a[1]);
        }
        // Its curvature over a few metres, as a car's turning is felt: the
        // circle through points either side.
        let k = ((0.5 * smoothing(v) / PLAN_STEP).round() as usize).clamp(2, 6);
        let mut curvature = vec![0.0; n];
        for i in 0..n {
            let (a, b, c) = (points[i.saturating_sub(k)], points[i], points[(i + k).min(n - 1)]);
            let (u, w) = ([b[0] - a[0], b[1] - a[1]], [c[0] - b[0], c[1] - b[1]]);
            let cross = u[0] * w[1] - u[1] * w[0];
            let lengths = u[0].hypot(u[1]) * w[0].hypot(w[1]) * (c[0] - a[0]).hypot(c[1] - a[1]);
            // East and north: a turn right is clockwise.
            curvature[i] = if lengths > 1e-9 { -2.0 * cross / lengths } else { 0.0 };
        }
        let l = &self.lateral;
        let cornering = offsets.iter().map(|o| o.is_nan()).collect();
        Plan { from, origin, points, headings, curvature, made: d, lane: (l.to, l.span, self.next_junction), kept: self.kept.is_some(), cornering }
    }

    /// The car moved on `h` seconds at `v` m/s, steering toward the
    /// curvature `want`: within its lock and its tyres' grip, as fast as
    /// its wheel turns.
    fn turn_by(&mut self, want: f64, v: f64, h: f64) {
        let most = (1.0 / MIN_RADIUS).min(GRIP / (v * v));
        let want = want.clamp(-most, most);
        let c = &mut self.car;
        let change = (want - c.curvature).clamp(-STEER_RATE * h, STEER_RATE * h);
        c.curvature += change;
        c.rate = change / h.max(1e-6);
        let turned = (v * h * c.curvature).to_degrees();
        let yaw = (c.yaw + 0.5 * turned).to_radians();
        c.at = shift(c.at, [v * h * yaw.sin(), v * h * yaw.cos()]);
        c.yaw = (c.yaw + turned).rem_euclid(360.0);
    }

    /// The receiver's solution for the car as it is now, sent `latency`
    /// seconds on.
    fn solve(&mut self, latency: f64) {
        let sky = !self.roads.get(self.segment(self.along)).is_some_and(|r| r.tunnel);
        let p = self.antenna();
        let at = [p[0] * 1e-7, p[1] * 1e-7];
        let truth = Truth { at, heading: self.car.yaw, speed: self.speed, sky };
        let e = self.receiver.solve(&truth, self.utc + self.clock, 1.0 / receiver::RATE);
        for s in nmea::encode(&e) {
            self.sent.push_back((self.clock, self.clock + latency, s));
        }
    }

    /// The receiver's sentences sent by now, each with how long ago its
    /// solution was.
    pub fn sentences(&mut self) -> Vec<(f64, String)> {
        let mut out = Vec::new();
        while self.sent.front().is_some_and(|s| s.1 <= self.clock + 1e-9) {
            let (solved, _, s) = self.sent.pop_front().unwrap();
            out.push((self.clock - solved, s));
        }
        out
    }

    /// The way the road runs where the car is, degrees: along a chord
    /// from a little behind it to further ahead the faster it goes, so the
    /// drawing's jitter averages out.
    fn look(&self, route: &Route) -> f64 {
        let back = (3.0 + 0.3 * self.speed).min(self.along);
        let (from, _) = route.at(self.along - back);
        let (to, _) = route.at(self.along + 8.0 + 0.8 * self.speed);
        if plan::meters(from, to) > 1.0 { plan::bearing(from, to) } else { route.at(self.along).1 }
    }

    /// Where its antenna is (e7 degrees), `ANTENNA` ahead of its rear axle.
    fn antenna(&self) -> [f64; 2] {
        let (s, c) = self.car.yaw.to_radians().sin_cos();
        shift(self.car.at, [ANTENNA * s, ANTENNA * c])
    }

    /// Where the car is, degrees, as its antenna is, and its heading.
    pub fn position(&self) -> ([f64; 2], f64) {
        let p = self.antenna();
        ([p[0] * 1e-7, p[1] * 1e-7], self.car.yaw)
    }

    /// At the speed it would be going where it is, as if it had been
    /// under way, its receiver's solution for it there sent.
    pub fn cruise(&mut self, route: &Route) {
        // How far ahead it looks depends on how fast it goes: settle.
        self.speed = self.limit(self.along);
        for _ in 0..4 {
            self.look_ahead(route, self.along);
            self.speed = self.allowed(self.along, 0.0, 0.0);
        }
        self.place(route);
        self.sent.clear();
        self.solve(0.0);
    }

    /// The way the car faces, degrees.
    pub fn heading(&self) -> f64 {
        self.car.yaw
    }

    /// The curvature it's steering, 1/m, right positive.
    pub fn curvature(&self) -> f64 {
        self.car.curvature
    }

    /// Where across the road it is, metres right of the route's line.
    pub fn offset(&self) -> f64 {
        self.lateral.offset
    }

    /// At the leg's end, stopped.
    pub fn parked(&self) -> bool {
        self.speed == 0.0 && self.next_stop >= self.stops.len()
    }

    /// Acceleration along the car, m/s², as its dash's module feels it,
    /// `SENSOR` ahead of the rear axle: less the pull toward the middle
    /// of the turn there.
    pub fn acceleration(&self) -> f64 {
        let yaw_rate = self.speed * self.car.curvature;
        self.accel - yaw_rate * yaw_rate * SENSOR
    }

    /// Acceleration across the car, m/s², right positive, as its dash's
    /// module feels it: the turn's pull, and the swing of its front as the
    /// steering winds on.
    pub fn lateral_acceleration(&self) -> f64 {
        self.speed * self.speed * self.car.curvature + SENSOR * (self.accel * self.car.curvature + self.speed * self.car.rate)
    }

    /// The paved edges of the road where the car is, as its lanes have
    /// it, metres right of the route's line.
    pub fn edges(&self) -> [f64; 2] {
        self.roads.get(self.segment(self.along)).map_or([0.0; 2], |r| r.edges)
    }

    /// How far right of the way it means to take the car is, m.
    pub fn tracking(&self) -> f64 {
        self.tracking
    }

    /// The way ahead it means to take (degrees), as last planned.
    pub fn planned(&self) -> Vec<[f64; 2]> {
        self.plan.as_ref().map_or_else(Vec::new, |p| p.points.iter().map(|&q| shift(p.origin, q)).map(|q| [q[0] * 1e-7, q[1] * 1e-7]).collect())
    }

    /// Whether the road where the car is has traffic both ways in lanes
    /// of their own.
    pub fn two_way(&self) -> bool {
        self.roads.get(self.segment(self.along)).is_some_and(|r| !r.oneway && r.narrow.is_none())
    }

    /// Stopped at a sign for now.
    pub fn waiting(&self) -> bool {
        self.dwell > 0.0
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn lanes_across() {
        let r = Road { lanes: 3, oneway: true, centre: false, left_hand: false, width: 3.7, narrow: None, freeway: true, link: false, tunnel: false, keeps_slow: false, edges: [0.0; 2] };
        assert_eq!([r.lane(0), r.lane(1), r.lane(2)], [-3.7, 0.0, 3.7]);
        assert_eq!((r.slow_lane(0), r.slow_lane(1)), (2, 1));
        // Two each way, a centre lane: the car's on the right.
        let r = Road { lanes: 3, oneway: false, centre: true, ..r };
        assert_eq!((r.driving(), r.lane(0), r.lane(1), r.lane(2)), (1..3, 0.0, 3.7, 7.4));
        let r = Road { lanes: 1, centre: false, width: 3.0, ..r };
        assert_eq!(r.lane(0), 1.5);
        // Keeping left: the mirror.
        let r = Road { lanes: 2, left_hand: true, ..r };
        assert_eq!((r.lane(0), r.lane(1), r.slow_lane(0)), (-4.5, -1.5, 0));
    }

    #[test]
    fn moves_smoothly() {
        assert_eq!((smooth(0.0), smooth(0.5), smooth(1.0)), (0.0, 0.5, 1.0));
        assert!(smooth(0.01) < 1e-4 && smooth(0.99) > 1.0 - 1e-4);
    }
}
