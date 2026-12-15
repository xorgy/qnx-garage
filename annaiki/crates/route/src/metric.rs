//! Metrics: what a segment and a turn cost, under a driver's preferences.
//!
//! Costs are tenths of a second, or their equivalent. The fastest metric is
//! travel time: each road at its expected speed, plus what its junctions
//! take (the turn, by its angle; signals, signs, gates). The shortest is
//! distance, with a little time so it doesn't thread side streets to save a
//! metre. The economical one is time plus energy, traded at a fixed rate,
//! by the typical car of the powertrain (see [`crate::energy`]): rolling
//! resistance and air drag along the road at its limit, what's drawn
//! besides over the time it takes, and the kinetic energy thrown away
//! slowing for a stop or a turn, an electric car's partly given back.
//!
//! Avoiding a kind of road (freeways, tolls, ferries, unpaved roads) makes
//! it cost several times more and adds a charge for getting onto it, rather
//! than ruling it out: a route that can't do without one still uses it, as
//! little as it can.

use crate::energy::{Powertrain, Vehicle};
use crate::file::*;

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, Default)]
pub enum Objective {
    #[default]
    Fastest,
    Shortest,
    Economical,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, Default)]
pub struct Preferences {
    pub objective: Objective,
    pub avoid_highways: bool,
    pub avoid_tolls: bool,
    pub avoid_ferries: bool,
    pub avoid_unpaved: bool,
    /// What the economical metric counts the energy of.
    pub powertrain: Powertrain,
}

/// Metrics computed when the file is built, in this order.
pub const PRECOMPUTED: [Preferences; 2] = [
    Preferences { objective: Objective::Fastest, avoid_highways: false, avoid_tolls: false, avoid_ferries: false, avoid_unpaved: false, powertrain: Powertrain::Combustion },
    Preferences { objective: Objective::Fastest, avoid_highways: true, avoid_tolls: false, avoid_ferries: false, avoid_unpaved: false, powertrain: Powertrain::Combustion },
];

impl Preferences {
    /// As far as costs go: the powertrain counts only where energy does.
    pub fn costed(self) -> Preferences {
        if self.objective == Objective::Economical { self } else { Preferences { powertrain: Powertrain::default(), ..self } }
    }
}

/// Which of the metrics in the file costs as `prefs` do, if one does.
pub fn precomputed(prefs: Preferences) -> Option<usize> {
    PRECOMPUTED.iter().position(|p| *p == prefs.costed())
}

/// Delays, seconds: the average wait at signals (red half the time), a
/// stop sign's full stop, a give-way's slowing, a gate's.
pub const SIGNAL_SECONDS: f64 = 8.0;
pub const STOP_SECONDS: f64 = 5.0;
pub const GIVE_WAY_SECONDS: f64 = 2.0;
/// A toll booth, on top of slowing for it.
pub const TOLL_BOOTH_SECONDS: f64 = 15.0;
/// Waiting to board a ferry.
pub const FERRY_BOARDING_SECONDS: f64 = 900.0;
/// Turning onto a road for local traffic only, or a private one: enough
/// that a route only does it to reach somewhere on it.
const DESTINATION_PENALTY: f64 = 120.0;
const PRIVATE_PENALTY: f64 = 900.0;

/// How much time energy is worth, seconds a joule: about four minutes a
/// litre of petrol, two a kilowatt-hour of charge (a battery's energy goes
/// some three times as far).
fn eco_seconds(p: Powertrain) -> f64 {
    match p {
        Powertrain::Combustion => 240.0 / crate::energy::PETROL,
        Powertrain::Electric => 120.0 / 3.6e6,
    }
}

/// How much harder tires roll on an unpaved road.
const UNPAVED_ROLLING: f64 = 1.8;

/// How often traffic slows a car between junctions on a kind of road, a
/// kilometre, and to what share of its speed: hardly on a freeway, more
/// on a highway, most in town, where cars ahead turn, park and pull out.
fn traffic(class: u8, flags: u16) -> (f64, f64) {
    if flags & EDGE_LIMITED_ACCESS != 0 {
        return (0.2, 0.9);
    }
    match class {
        CLASS_MOTORWAY | CLASS_TRUNK => (0.5, 0.75),
        CLASS_PRIMARY | CLASS_SECONDARY => (1.5, 0.6),
        CLASS_TERTIARY | CLASS_UNCLASSIFIED => (1.5, 0.6),
        _ => (2.0, 0.5),
    }
}

/// The speed a turn is taken at, m/s, by its angle.
fn turning_speed(angle: f64, cruise: f64) -> f64 {
    let a = angle.abs();
    if a < 30.0 {
        cruise
    } else if a > 150.0 {
        0.0
    } else {
        // 25 km/h for a slight turn down to 12 for a sharp one.
        (25.0 - (a - 30.0) / 120.0 * 13.0) / 3.6
    }
}

pub struct Metric<'g, 'a> {
    g: &'g Routing<'a>,
    pub prefs: Preferences,
}

fn tenths(seconds: f64) -> u32 {
    (seconds * 10.0).round().clamp(0.0, (u32::MAX / 4) as f64) as u32
}

impl<'g, 'a> Metric<'g, 'a> {
    pub fn new(g: &'g Routing<'a>, prefs: Preferences) -> Self {
        Metric { g, prefs }
    }

    /// Seconds to drive a whole segment.
    pub fn segment_seconds(&self, s: u32) -> f64 {
        let (e, back) = self.g.segment_edge(s);
        let e = &self.g.edges[e as usize];
        let d = back as usize;
        let speed = e.speed[d].max(1) as f64 / 3.6;
        e.length as f64 / speed + e.signals[d] as f64 * SIGNAL_SECONDS + e.stops[d] as f64 * STOP_SECONDS
    }

    /// Seconds a turn takes, signals and signs at its junction included.
    pub fn turn_seconds(&self, s: u32, t: u32) -> f64 {
        let (_, v) = self.g.ends(s);
        let vertex = &self.g.vertices[v as usize];
        let uturn = t == s ^ 1 && !self.g.is_copy(s) && !self.g.is_copy(t);
        let mut secs = if uturn {
            UTURN_SECONDS
        } else if vertex.roads > 2 {
            turn_seconds(self.g.turn_angle(s, t), vertex.flags & VERTEX_LEFT_HAND != 0)
        } else {
            0.0
        };
        if vertex.flags & VERTEX_SIGNALS != 0 {
            secs += SIGNAL_SECONDS;
        }
        if vertex.flags & (VERTEX_STOP | VERTEX_SLOW) != 0 {
            secs += STOP_SECONDS;
        }
        if vertex.flags & VERTEX_GIVE_WAY != 0 {
            secs += GIVE_WAY_SECONDS;
        }
        if vertex.flags & VERTEX_TOLL != 0 {
            secs += TOLL_BOOTH_SECONDS;
        }
        let (from, to) = (self.g.edge_of(s), self.g.edge_of(t));
        if to.class == CLASS_FERRY && from.class != CLASS_FERRY {
            secs += FERRY_BOARDING_SECONDS;
        }
        secs
    }

    /// The speed a car keeps between junctions, m/s: the posted limit,
    /// or what the road's expected speed is discounted from.
    pub fn cruising(&self, s: u32) -> f64 {
        let (e, back) = self.g.segment_edge(s);
        let e = &self.g.edges[e as usize];
        let d = back as usize;
        // Discounted by 0.8 off freeways, 0.9 on them; a surface's cap isn't.
        let expected = e.speed[d].max(1) as f64;
        let kmh = if e.maxspeed[d] > 0 { (e.maxspeed[d] as f64).min(expected / 0.8) } else { expected / 0.85 };
        kmh / 3.6
    }

    /// Energy, J, `v` draws driving a whole segment: cruising (rolling
    /// harder unpaved), slowing for traffic as its kind of road has it,
    /// and stopping where its signs say (half the time at signals).
    pub fn segment_energy(&self, s: u32, v: &Vehicle) -> f64 {
        let (i, back) = self.g.segment_edge(s);
        let e = &self.g.edges[i as usize];
        let d = back as usize;
        let speed = self.cruising(s);
        let stops = e.stops[d] as f64 + 0.5 * e.signals[d] as f64;
        let waits = e.stops[d] as f64 * STOP_SECONDS + e.signals[d] as f64 * SIGNAL_SECONDS;
        let rough = if e.flags & EDGE_UNPAVED != 0 { Vehicle { rolling: v.rolling * UNPAVED_ROLLING, ..*v } } else { *v };
        let (per_km, to) = traffic(e.class, e.flags);
        let slowed = e.length as f64 / 1000.0 * per_km * v.slowing(speed, speed * to);
        rough.cruise(e.length as f64, speed) + slowed + stops * v.slowing(speed, 0.0) + v.standing(waits)
    }

    /// Energy, J, a turn costs `v`: slowing for it, stopping where the
    /// junction makes it (half the time at signals), and waiting there.
    pub fn turn_energy(&self, s: u32, t: u32, v: &Vehicle) -> f64 {
        let (_, j) = self.g.ends(s);
        let vertex = &self.g.vertices[j as usize];
        let cruise = self.cruising(s);
        let mut slow = if vertex.roads > 2 || t == s ^ 1 { turning_speed(self.g.turn_angle(s, t), cruise) } else { cruise };
        let mut energy = v.standing(self.turn_seconds(s, t));
        if vertex.flags & (VERTEX_STOP | VERTEX_SLOW | VERTEX_TOLL) != 0 {
            slow = 0.0;
        }
        if vertex.flags & VERTEX_SIGNALS != 0 {
            energy += 0.5 * v.slowing(slow, 0.0);
        }
        energy + v.slowing(cruise, slow)
    }

    /// What driving a whole segment costs.
    pub fn segment(&self, s: u32) -> u32 {
        let e = self.g.edge_of(s);
        let p = &self.prefs;
        let mut cost = match p.objective {
            Objective::Fastest => self.segment_seconds(s),
            // A metre a tenth; a second a metre.
            Objective::Shortest => e.length as f64 * 0.1 + self.segment_seconds(s) * 0.1,
            Objective::Economical => self.segment_seconds(s) + self.segment_energy(s, &Vehicle::typical(p.powertrain)) * eco_seconds(p.powertrain),
        };
        if p.avoid_highways && e.flags & EDGE_LIMITED_ACCESS != 0 {
            cost *= 4.0;
        }
        if p.avoid_tolls && e.flags & EDGE_TOLL != 0 {
            cost *= 10.0;
        }
        if p.avoid_ferries && e.class == CLASS_FERRY {
            cost *= 10.0;
        }
        if p.avoid_unpaved && e.flags & EDGE_UNPAVED != 0 {
            cost *= 5.0;
        }
        tenths(cost)
    }

    /// What entering `t` from an ordinary road adds, so that a route only
    /// takes a road for local traffic, or a private one, to get somewhere
    /// on it: what arriving somewhere on it shouldn't count.
    pub fn entering(&self, t: u32) -> u32 {
        let to = self.g.edge_of(t);
        let mut cost = 0.0;
        if to.flags & EDGE_PRIVATE != 0 {
            cost += PRIVATE_PENALTY;
        } else if to.flags & EDGE_DESTINATION != 0 {
            cost += DESTINATION_PENALTY;
        }
        tenths(cost)
    }

    /// What a turn costs.
    pub fn turn(&self, s: u32, t: u32) -> u32 {
        let p = &self.prefs;
        let secs = self.turn_seconds(s, t);
        let mut cost = match p.objective {
            Objective::Fastest => secs,
            Objective::Shortest => secs * 0.5,
            Objective::Economical => secs + self.turn_energy(s, t, &Vehicle::typical(p.powertrain)) * eco_seconds(p.powertrain),
        };
        let (from, to) = (self.g.edge_of(s), self.g.edge_of(t));
        let entering = |flag: u16| to.flags & flag != 0 && from.flags & flag == 0;
        if entering(EDGE_DESTINATION) && from.flags & EDGE_PRIVATE == 0 {
            cost += DESTINATION_PENALTY;
        }
        if entering(EDGE_PRIVATE) {
            cost += PRIVATE_PENALTY;
        }
        if p.avoid_highways && entering(EDGE_LIMITED_ACCESS) {
            cost += 300.0;
        }
        let (_, v) = self.g.ends(s);
        if p.avoid_tolls && (entering(EDGE_TOLL) || self.g.vertices[v as usize].flags & VERTEX_TOLL != 0) {
            cost += 1800.0;
        }
        if p.avoid_ferries && to.class == CLASS_FERRY && from.class != CLASS_FERRY {
            cost += 3600.0;
        }
        tenths(cost)
    }
}

/// What the overlay and searches need of a metric.
pub trait Cost: Sync {
    fn segment(&self, s: u32) -> u32;
    fn turn(&self, s: u32, t: u32) -> u32;
}

impl Cost for Metric<'_, '_> {
    fn segment(&self, s: u32) -> u32 {
        Metric::segment(self, s)
    }
    fn turn(&self, s: u32, t: u32) -> u32 {
        Metric::turn(self, s, t)
    }
}
