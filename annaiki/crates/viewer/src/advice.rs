//! Advice on the trip under way, worked out off the main thread: a way
//! that takes less energy for not much longer, and stops to charge or fill
//! up where the car would run low, or on a long leg.

use crate::nav::{Nav, Where};
use annaiki_route::energy::{self, Vehicle};
use annaiki_route::metric::{Metric, Objective, Preferences};
use annaiki_route::overlay::{self, Weights};
use annaiki_route::plan::{self, Route};
use annaiki_route::query::Query;
use annaiki_search::query::{Around, Hit, Request, Searcher};
use std::collections::HashSet;
use std::sync::mpsc::{Receiver, TryRecvError, channel};
use std::sync::{Arc, OnceLock};

/// A greener way is offered if it draws this share less, and at least
/// this much (J), for at most this share more time, or a minute where
/// that's less, and never over ten minutes.
const GREENER_SHARE: f64 = 0.05;
const GREENER_LEAST: [f64; 2] = [0.3 * 3.6e6, 0.1 * energy::PETROL];
const SLOWER_SHARE: f64 = 0.1;
const SLOWER_LEAST: f64 = 60.0;
const SLOWER_MOST: f64 = 600.0;
/// A leg longer than this (seconds) wants a stop, between these times in.
const LONG_LEG: f64 = 3.0 * 3600.0;
const BREAK_FROM: f64 = 1.5 * 3600.0;
const BREAK_TO: f64 = 2.5 * 3600.0;
/// How far off the route a stop may be, seconds of detour.
const STOP_DETOUR: f64 = 900.0;
/// How far short of running low a stop is looked for, metres; and what
/// arriving with more than the reserve costs a stop, seconds a share of
/// capacity (so later is better, but not by much).
const SHORT_OF_LOW: f64 = 2000.0;
const EARLY_COST: f64 = 600.0;
/// Metres along a leg between looks at whether the car will run low.
const RECHECK: f64 = 20_000.0;

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum Kind {
    Greener,
    Refuel,
}

/// Why a stop to charge or fill up.
#[derive(Clone, Debug, PartialEq)]
pub enum Why {
    /// Without it, the car would run under its reserve before the end of
    /// a leg: its name.
    Low(String),
    /// The leg's long: a break, and a charge or a fill up while at it.
    Long,
}

#[derive(Clone, Debug)]
pub enum Advice {
    /// A way for the leg being driven that draws `saves` J less, for
    /// `slower` seconds more (or less); it leaves the leg's route
    /// `diverges` metres along.
    Greener { leg: u64, route: Route, saves: f64, share: f64, slower: f64, diverges: f64 },
    /// A stop at `hit`, before the leg `leg` ends: reached with `arrive` of
    /// capacity, adding `adds` seconds to the trip, charging included.
    Refuel { leg: u64, hit: Hit, why: Why, arrive: f64, adds: f64 },
}

impl Advice {
    pub fn kind(&self) -> Kind {
        match self {
            Advice::Greener { .. } => Kind::Greener,
            Advice::Refuel { .. } => Kind::Refuel,
        }
    }

    pub fn leg(&self) -> u64 {
        match self {
            Advice::Greener { leg, .. } | Advice::Refuel { leg, .. } => *leg,
        }
    }
}

#[derive(Default)]
pub struct Advisor {
    pending: Option<Receiver<Option<Advice>>>,
    pub advice: Option<Advice>,
    /// Each leg's advice of each kind put away or taken; and each leg
    /// looked at for a greener way.
    done: HashSet<(u64, Kind)>,
    greener_asked: HashSet<u64>,
    /// The leg last looked at for running low, and how far along.
    checked: Option<(u64, f64)>,
    /// The economical metric's weights, for the powertrain: customized
    /// once, when first wanted.
    eco: Arc<OnceLock<Arc<Weights<'static>>>>,
}

/// A leg as it is now, to look along: where it's got to, and how full
/// the car is there.
struct Leg {
    id: u64,
    name: String,
    route: Arc<Route>,
    sums: Vec<f64>,
    from: f64,
    level: f64,
}

impl Nav {
    /// Advice for the trip: what's been worked out taken in, what no longer
    /// holds dropped, and what's due next set going.
    pub fn advise(&mut self) {
        let a = &mut self.advisor;
        if let Some(rx) = &a.pending {
            match rx.try_recv() {
                Ok(found) => {
                    a.pending = None;
                    a.advice = found.filter(|x| !a.done.contains(&(x.leg(), x.kind())));
                }
                Err(TryRecvError::Empty) => {}
                Err(TryRecvError::Disconnected) => a.pending = None,
            }
        }
        if self.advisor.advice.as_ref().is_some_and(|x| !self.holds(x)) {
            self.advisor.advice = None;
        }
        if self.advisor.pending.is_some() || self.advisor.advice.is_some() {
            return;
        }
        let Some(p) = &self.route else { return };
        if p.arrived() {
            return;
        }
        let (id, progress) = (p.id, p.progress);
        let due = self.advisor.checked.is_none_or(|(leg, at)| leg != id || progress - at > RECHECK);
        if due && !self.advisor.done.contains(&(id, Kind::Refuel)) {
            self.advisor.checked = Some((id, progress));
            self.look_for_stops();
        } else if !self.advisor.greener_asked.contains(&id) && self.prefs.objective != Objective::Economical && !p.rerouted {
            self.advisor.greener_asked.insert(id);
            self.look_for_greener();
        }
    }

    /// The advice standing, if any.
    pub fn advice(&self) -> Option<&Advice> {
        self.advisor.advice.as_ref()
    }

    /// The advice put away: none of its kind again for its leg.
    pub fn dismiss_advice(&mut self) {
        if let Some(x) = self.advisor.advice.take() {
            self.advisor.done.insert((x.leg(), x.kind()));
        }
    }

    /// The advice taken: the greener way driven, or the stop added. False
    /// if it couldn't be.
    pub fn take_advice(&mut self, from: [f64; 2], heading: Option<f64>) -> bool {
        let Some(x) = self.advisor.advice.take() else { return false };
        self.advisor.done.insert((x.leg(), x.kind()));
        match x {
            Advice::Greener { leg, route, .. } => self.route.as_ref().is_some_and(|p| p.id == leg) && self.adopt(route),
            Advice::Refuel { leg, hit, .. } => {
                let mut stops = self.stops();
                let Some(i) = std::iter::once(self.route.as_ref().map(|p| p.id)).flatten().chain(self.legs.iter().map(|l| l.id)).position(|id| id == leg) else { return false };
                let Some(to) = self.snap_hit(&hit) else { return false };
                stops.insert(i, crate::nav::Stop { destination: crate::nav::degrees(hit.point), target: Some(to), name: hit.name.clone(), refuel: true });
                self.arrange(from, heading, &stops)
            }
        }
    }

    /// Whether advice still holds: its leg still to drive, and for the
    /// leg under way, what it's about not yet passed.
    fn holds(&self, x: &Advice) -> bool {
        let Some(p) = &self.route else { return false };
        match x {
            Advice::Greener { leg, diverges, .. } => p.id == *leg && p.progress < *diverges - 50.0,
            Advice::Refuel { leg, hit, .. } if p.id == *leg => hit.ahead.is_none_or(|a| p.progress < a - 50.0),
            Advice::Refuel { leg, .. } => self.legs.iter().any(|l| l.id == *leg),
        }
    }

    /// Run `work` for advice: here and now when `inline`, else on a thread.
    fn work_out(&mut self, work: impl FnOnce() -> Option<Advice> + Send + 'static) {
        let (give, take) = channel();
        if self.inline {
            let _ = give.send(work());
        } else if std::thread::Builder::new().name("advice".into()).spawn(move || { let _ = give.send(work()); }).is_err() {
            return;
        }
        self.advisor.pending = Some(take);
    }

    /// The legs from here to the end, each with how full the car is where
    /// it's got to on it: brought up at each stop to charge or fill up at.
    fn legs_ahead(&self) -> Vec<Leg> {
        let Some(p) = &self.route else { return Vec::new() };
        let v = &self.vehicle;
        let mut level = self.level;
        let mut out = Vec::new();
        for (i, l) in std::iter::once(p).chain(&self.legs).enumerate() {
            let from = if i == 0 { l.progress } else { 0.0 };
            out.push(Leg { id: l.id, name: l.name.clone(), route: Arc::new(l.route.clone()), sums: l.energy.clone(), from, level });
            level -= if i == 0 { l.energy_left() } else { l.energy_total() };
            if l.refuel {
                level = v.refueled(level / v.capacity) * v.capacity;
            }
        }
        out
    }

    /// Set looking for a stop to charge or fill up at: where the car would
    /// run under its reserve, or on a long leg.
    fn look_for_stops(&mut self) {
        let Some(file) = self.search else { return };
        let legs = self.legs_ahead();
        let long = self.route.as_ref().is_some_and(|p| p.seconds_left() > LONG_LEG && !p.refuel);
        let (g, prefs, weights, vehicle) = (self.g, self.prefs, self.weights(), self.car());
        self.work_out(move || stop_for(file, g, prefs, &weights, &vehicle, &legs, long));
    }

    /// Set looking for a way for the leg under way that draws less.
    fn look_for_greener(&mut self) {
        let Some(p) = &self.route else { return };
        let Some(to) = p.target else { return };
        let Some(start) = crate::nav::on_route(self.g, &p.route, p.progress) else { return };
        let heading = p.route.at(p.progress).1;
        let (g, vehicle, eco) = (self.g, self.car(), self.advisor.eco.clone());
        let prefs = Preferences { objective: Objective::Economical, powertrain: vehicle.powertrain, ..self.prefs };
        let (leg, route, sums, progress, seconds) = (p.id, Arc::new(p.route.clone()), p.energy.clone(), p.progress, p.seconds_left());
        self.work_out(move || {
            let w = eco.get_or_init(|| Arc::new(overlay::customize(g, &Metric::new(g, prefs))));
            let other = plan::plan(g, w, prefs, start, Some(heading), to, &mut Query::default())?;
            greener(g, &vehicle, leg, &route, &sums, progress, seconds, other)
        });
    }
}

/// The greener way, if it's worth offering: drawing enough less for not
/// too much more time.
#[allow(clippy::too_many_arguments)]
fn greener(g: &annaiki_route::file::Routing, v: &Vehicle, leg: u64, route: &Route, sums: &[f64], progress: f64, seconds: f64, other: Route) -> Option<Advice> {
    let i0 = route.segment_at(progress);
    let ahead = &route.segments[i0..];
    let same = ahead.iter().zip(&other.segments).take_while(|(a, b)| a == b).count();
    if same >= ahead.len().min(other.segments.len()) {
        return None;
    }
    let diverges = if same == 0 { progress } else { route.segment_end[i0 + same - 1] };
    let now = sums.last().copied().unwrap_or(0.0) - energy::at(route, sums, progress);
    let then = energy::along(g, &other, v).last().copied().unwrap_or(0.0);
    let (saves, slower) = (now - then, other.seconds - seconds);
    let least = GREENER_LEAST[if v.electric() { 0 } else { 1 }];
    let allowed = (seconds * SLOWER_SHARE).clamp(SLOWER_LEAST, SLOWER_MOST);
    (saves >= least && saves >= now * GREENER_SHARE && slower <= allowed).then(|| Advice::Greener { leg, route: other, saves, share: saves / now.max(1.0), slower, diverges })
}

/// Where along `leg` the car falls to `reserve` J, metres, if it does.
fn runs_low(leg: &Leg, reserve: f64) -> Option<f64> {
    let base = energy::at(&leg.route, &leg.sums, leg.from);
    let left = |d: f64| leg.level - (energy::at(&leg.route, &leg.sums, d) - base);
    if left(leg.route.meters) >= reserve {
        return None;
    }
    let (mut lo, mut hi) = (leg.from, leg.route.meters);
    for _ in 0..40 {
        let mid = 0.5 * (lo + hi);
        if left(mid) >= reserve { lo = mid } else { hi = mid }
    }
    Some(lo)
}

/// A stop to charge or fill up at, if one's wanted: before the first leg
/// on which the car would run under its reserve, or on a long leg under
/// way.
fn stop_for(file: &annaiki_search::file::SearchFile, g: &annaiki_route::file::Routing, prefs: Preferences, weights: &Weights, v: &Vehicle, legs: &[Leg], long: bool) -> Option<Advice> {
    let reserve = v.reserve * v.capacity;
    // Fast chargers, unless there are none (or the search file doesn't
    // tell them): then any.
    let asks: &[&str] = if v.electric() { &["fast charging", "ev charging"] } else { &["gas"] };
    let found = |leg: &Leg, horizon: f64| -> Vec<Hit> {
        let around = || Around::Route { route: &leg.route, progress: leg.from, horizon, detour: STOP_DETOUR };
        let mut hits = Vec::new();
        for text in asks {
            hits = Searcher::new(file, g).search(&Request { text, around: around(), limit: 24, prefs, weights: Some(weights) }).0;
            hits.retain(|h| h.detour.is_some() && h.ahead.is_some());
            if !hits.is_empty() {
                break;
            }
        }
        crate::nav::reach(g, weights, prefs, v, &Where::Route { route: leg.route.clone(), progress: leg.from }, &mut hits);
        hits
    };
    let advice = |leg: &Leg, h: Hit, why: Why| {
        let arrive = (leg.level - h.energy.unwrap_or(0.0)) / v.capacity;
        let adds = h.detour.unwrap_or(0.0) + v.refuel_seconds(arrive, v.refueled(arrive));
        Advice::Refuel { leg: leg.id, hit: h, why, arrive, adds }
    };
    for leg in legs {
        let Some(low) = runs_low(leg, reserve) else { continue };
        let seconds = leg.route.seconds * (low - leg.from) / leg.route.meters.max(1.0);
        let hits = found(leg, seconds + STOP_DETOUR);
        let best = hits
            .into_iter()
            .filter(|h| leg.from + h.ahead.unwrap_or(f64::MAX) <= low - SHORT_OF_LOW && h.energy.is_some_and(|e| leg.level - e > 0.5 * reserve))
            .map(|h| {
                let arrive = (leg.level - h.energy.unwrap_or(0.0)) / v.capacity;
                (h.detour.unwrap_or(0.0) + EARLY_COST * (arrive - v.reserve).max(0.0), h)
            })
            .min_by(|a, b| a.0.total_cmp(&b.0))?;
        return Some(advice(leg, best.1, Why::Low(leg.name.clone())));
    }
    if !long {
        return None;
    }
    let leg = legs.first()?;
    let best = found(leg, BREAK_TO + STOP_DETOUR)
        .into_iter()
        .filter(|h| h.seconds.is_some_and(|s| (BREAK_FROM..=BREAK_TO).contains(&s)))
        .min_by(|a, b| a.detour.unwrap_or(f64::MAX).total_cmp(&b.detour.unwrap_or(f64::MAX)))?;
    Some(advice(leg, best, Why::Long))
}
