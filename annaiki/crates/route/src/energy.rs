//! Energy: what driving takes from a car's battery or tank, by a physical
//! model of the car. The wheels' work is rolling resistance, air drag and
//! the kinetic energy gathering speed; slowing gives it back to the brakes,
//! or (driven by a motor) partly to the battery. On top is what's drawn
//! besides: an electric car's electronics and climate, a combustion
//! engine's fuel turning over with no load, which it burns stopped too.
//!
//! The defaults are of well documented cars: a Tesla Model 3 Long Range
//! (2021–2023) and a Toyota Camry 2.5 L (2018–2024). At a steady 70 mph
//! the Model 3 takes 157 Wh/km (tests measure 150–160); at 65 mph the
//! Camry takes 5.1 L/100 km (46 mpg; tests measure 46–47). A file describes
//! another car (see [`Vehicle::parse`]).
//!
//! What's known of the conditions counts too ([`Vehicle::in_weather`]):
//! the air outside, from a reading or the climate of the place and time of
//! year, thickens with cold, stiffens tires, and sets the cabin's heating
//! or cooling: a heat pump's or a heater's draw on a battery; nothing for
//! an engine's heat, but its air conditioning, and its oil thick when
//! cold. Traffic slows the car between junctions as well as at them, the
//! more on town streets ([`Metric::segment_energy`]).
//!
//! The road is taken as level: there's no elevation to climb.

use crate::file::Routing;
use crate::metric::{Metric, Preferences};
use crate::plan::Route;

/// What drives the wheels.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, Default)]
pub enum Powertrain {
    #[default]
    Combustion,
    Electric,
}

/// A car, as its energy goes. Energy is joules: of charge in the battery,
/// or of fuel in the tank.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Vehicle {
    pub powertrain: Powertrain,
    /// Kilograms, with a driver and a little load.
    pub mass: f64,
    /// Rolling resistance coefficient, on real roads.
    pub rolling: f64,
    /// Drag coefficient times frontal area, m².
    pub drag_area: f64,
    /// Of the energy drawn for the wheels, the share reaching them: battery
    /// to wheels, or fuel to wheels at the margin (Willans' line).
    pub efficiency: f64,
    /// Of the energy braking takes from the wheels, the share back in the
    /// battery.
    pub regeneration: f64,
    /// Watts drawn besides driving, moving or not.
    pub auxiliary: f64,
    /// Usable energy when full, J.
    pub capacity: f64,
    /// Fuel's energy, J a litre; 0 for a battery.
    pub fuel_energy: f64,
    /// The share of capacity to keep in hand: running lower is running low.
    pub reserve: f64,
    /// A fast charger's power at its peak, W, and the share it's charged to.
    pub charge_power: f64,
    pub charge_to: f64,
    /// An electric car's cabin heated by a heat pump, not a resistive heater.
    pub heat_pump: bool,
}

const AIR_DENSITY: f64 = 1.2;
/// The heat a cabin loses, W a degree between it and the air outside
/// (walls, glass and fresh air); what the sun puts into it on a hot day,
/// W; and how much heat a compressor moves for its work, cooling: an
/// electric one, or one the engine's belt turns.
pub const CABIN_LOSS: f64 = 110.0;
const SUN: f64 = 500.0;
const COOLING_COP: f64 = 2.5;
const BELT_COOLING_COP: f64 = 1.6;
const GRAVITY: f64 = 9.81;
/// Petrol (E10) and diesel, J a litre.
pub const PETROL: f64 = 32.8e6;
pub const DIESEL: f64 = 35.8e6;
const KWH: f64 = 3.6e6;
/// Pulling in, filling up and paying, seconds; and plugging in and out.
const REFUEL_SECONDS: f64 = 360.0;
const PLUG_SECONDS: f64 = 180.0;

/// Tesla Model 3 Long Range AWD: 1844 kg and a driver; Cd 0.23 over
/// 2.22 m²; 75 kWh usable; 250 kW at the charger's peak, 10–80% in about
/// 29 minutes.
pub const ELECTRIC: Vehicle = Vehicle {
    powertrain: Powertrain::Electric,
    mass: 1925.0,
    rolling: 0.0095,
    drag_area: 0.51,
    efficiency: 0.87,
    regeneration: 0.6,
    auxiliary: 450.0,
    capacity: 75.0 * KWH,
    fuel_energy: 0.0,
    reserve: 0.1,
    charge_power: 250e3,
    charge_to: 0.8,
    heat_pump: true,
};

/// Toyota Camry 2.5 L: 1520 kg and a driver; Cd 0.28 over 2.22 m²; a
/// 60 L tank; 0.8 L/h idling.
pub const COMBUSTION: Vehicle = Vehicle {
    powertrain: Powertrain::Combustion,
    mass: 1600.0,
    rolling: 0.010,
    drag_area: 0.62,
    efficiency: 0.33,
    regeneration: 0.0,
    auxiliary: 7300.0,
    capacity: 60.0 * PETROL,
    fuel_energy: PETROL,
    reserve: 0.12,
    charge_power: 0.0,
    charge_to: 1.0,
    heat_pump: false,
};

impl Default for Vehicle {
    fn default() -> Self {
        COMBUSTION
    }
}

impl Vehicle {
    /// The typical car with this powertrain.
    pub fn typical(p: Powertrain) -> Vehicle {
        match p {
            Powertrain::Electric => ELECTRIC,
            Powertrain::Combustion => COMBUSTION,
        }
    }

    pub fn electric(&self) -> bool {
        self.powertrain == Powertrain::Electric
    }

    /// The car as it goes with the air outside at `celsius`: these figures
    /// are at 20 °C, a mild day. Air is denser in the cold, and tires roll
    /// stiffer. The cabin is kept at 21 °C: heat leaks out of it at
    /// [`CABIN_LOSS`], made good by a heat pump (less efficient the colder
    /// it is) or a heater, and below freezing the battery is kept warm
    /// too; an engine's own heat warms the cabin, but cold oil drags.
    /// Cooling takes a compressor, run by the battery or the engine, and
    /// the sun beats in.
    pub fn in_weather(&self, celsius: f64) -> Vehicle {
        let t = celsius.clamp(-40.0, 50.0);
        let mut v = *self;
        v.drag_area *= (273.15 + 20.0) / (273.15 + t);
        v.rolling *= 1.0 + 0.006 * (20.0 - t).max(-10.0);
        // Those in it, and its electronics, keep it warm down to 18 °C.
        let heat = CABIN_LOSS * (18.0 - t).max(0.0);
        let cool = if t > 22.0 { CABIN_LOSS * (t - 21.0) + SUN } else { 0.0 };
        if self.electric() {
            let cop = if self.heat_pump { (2.8 + 0.06 * t).clamp(1.3, 3.5) } else { 1.0 };
            let battery = if t < 0.0 { 40.0 * -t } else { 0.0 };
            v.auxiliary += heat / cop + battery + cool / COOLING_COP;
        } else {
            v.auxiliary *= 1.0 + 0.008 * (20.0 - t).max(0.0);
            v.auxiliary += cool / BELT_COOLING_COP / self.efficiency;
        }
        v
    }

    /// The force holding the car back at `speed` m/s, N.
    fn resistance(&self, speed: f64) -> f64 {
        self.mass * GRAVITY * self.rolling + 0.5 * AIR_DENSITY * self.drag_area * speed * speed
    }

    /// Energy drawn for `wheels` J of work at the wheels: driving them, or
    /// (negative) braking them.
    fn drawn(&self, wheels: f64) -> f64 {
        if wheels > 0.0 { wheels / self.efficiency } else { wheels * self.regeneration }
    }

    /// Energy to drive `length` metres at a steady `speed` m/s.
    pub fn cruise(&self, length: f64, speed: f64) -> f64 {
        let speed = speed.max(0.5);
        self.drawn(self.resistance(speed) * length) + self.auxiliary * length / speed
    }

    /// Energy lost slowing from `from` to `to` m/s and gathering speed
    /// again: what the brakes take, less what's given back.
    pub fn slowing(&self, from: f64, to: f64) -> f64 {
        let kinetic = 0.5 * self.mass * (from * from - to * to).max(0.0);
        self.drawn(kinetic) + self.drawn(-kinetic)
    }

    /// Energy drawn standing `seconds`.
    pub fn standing(&self, seconds: f64) -> f64 {
        self.auxiliary * seconds.max(0.0)
    }

    /// Energy drawn over `dt` seconds going from `v0` to `v1` m/s, speed
    /// changing steadily: as a car driven is metered.
    pub fn step(&self, v0: f64, v1: f64, dt: f64) -> f64 {
        let mean = 0.5 * (v0 + v1);
        let wheels = 0.5 * self.mass * (v1 * v1 - v0 * v0) + self.resistance(mean) * mean * dt;
        self.drawn(wheels) + self.auxiliary * dt
    }

    /// Seconds a stop to charge or fill up takes, from `from` to `to` of
    /// capacity: a fast charger's power tapers as the battery fills.
    pub fn refuel_seconds(&self, from: f64, to: f64) -> f64 {
        if !self.electric() {
            return REFUEL_SECONDS;
        }
        let (mut level, to) = (from.clamp(0.0, 1.0), to.clamp(0.0, 1.0));
        let mut seconds = PLUG_SECONDS;
        while level < to {
            let step = (to - level).min(0.005);
            let power = (self.charge_power * taper(level + 0.5 * step)).max(1e3);
            seconds += step * self.capacity / power;
            level += step;
        }
        seconds
    }

    /// What a stop to refuel brings the level to, as a share.
    pub fn refueled(&self, level: f64) -> f64 {
        level.max(self.charge_to)
    }

    /// Energy as the driver reads it: kWh of charge, or litres of fuel.
    pub fn quantity(&self, energy: f64) -> f64 {
        if self.electric() { energy / KWH } else { energy / self.fuel_energy.max(1.0) }
    }

    /// A car described by a file of `key = value` lines (`#` comments):
    /// `base` (`electric` or `combustion`: the typical car it starts from,
    /// as `powertrain` also sets), `mass_kg`, `rolling_resistance`,
    /// `drag_area_m2` (or `drag_coefficient` and `frontal_area_m2`),
    /// `efficiency`, `regeneration`, `auxiliary_w` (or for fuel,
    /// `idle_l_per_h`), `battery_kwh` (usable), `fuel` (`petrol` or
    /// `diesel`), `tank_l`, `reserve`, `charge_kw`, `charge_to`,
    /// `heat_pump` (`yes` or `no`), and `level`
    /// (how full it starts, returned beside it). Shares are a fraction or a
    /// percentage.
    pub fn parse(text: &str) -> Result<(Vehicle, Option<f64>), String> {
        let mut pairs = Vec::new();
        for (n, line) in text.lines().enumerate() {
            let line = line.split('#').next().unwrap_or("").trim();
            if line.is_empty() {
                continue;
            }
            let (k, v) = line.split_once('=').ok_or_else(|| format!("line {}: no '='", n + 1))?;
            pairs.push((n + 1, k.trim().to_owned(), v.trim().to_owned()));
        }
        let base = pairs.iter().find(|p| p.1 == "base" || p.1 == "powertrain").map(|p| p.2.as_str());
        let mut v = match base {
            Some("electric") => ELECTRIC,
            None | Some("combustion") => COMBUSTION,
            Some(other) => return Err(format!("no powertrain {other:?}: electric or combustion")),
        };
        let (mut cd, mut area, mut level, mut tank, mut idle) = (None, None, None, None, None);
        for (n, k, s) in &pairs {
            let num = || s.trim_end_matches('%').trim().parse::<f64>().map_err(|_| format!("line {n}: {s:?} isn't a number"));
            let share = || num().map(|x| if s.ends_with('%') || x > 1.0 { x / 100.0 } else { x });
            match k.as_str() {
                "base" | "powertrain" => {}
                "mass_kg" => v.mass = num()?,
                "rolling_resistance" => v.rolling = num()?,
                "drag_area_m2" => v.drag_area = num()?,
                "drag_coefficient" => cd = Some(num()?),
                "frontal_area_m2" => area = Some(num()?),
                "efficiency" => v.efficiency = share()?,
                "regeneration" => v.regeneration = share()?,
                "auxiliary_w" => v.auxiliary = num()?,
                "idle_l_per_h" => idle = Some(num()?),
                "battery_kwh" => v.capacity = num()? * KWH,
                "fuel" => {
                    v.fuel_energy = match s.as_str() {
                        "petrol" | "gasoline" => PETROL,
                        "diesel" => DIESEL,
                        _ => return Err(format!("line {n}: no fuel {s:?}: petrol or diesel")),
                    }
                }
                "tank_l" => tank = Some(num()?),
                "reserve" => v.reserve = share()?,
                "charge_kw" => v.charge_power = num()? * 1e3,
                "charge_to" => v.charge_to = share()?,
                "level" => level = Some(share()?),
                "heat_pump" => v.heat_pump = matches!(s.as_str(), "yes" | "true" | "1"),
                _ => return Err(format!("line {n}: no setting {k:?}")),
            }
        }
        match (cd, area) {
            (Some(c), Some(a)) => v.drag_area = c * a,
            (None, None) => {}
            _ => return Err("drag_coefficient and frontal_area_m2 go together".into()),
        }
        if !v.electric() {
            v.capacity = tank.unwrap_or(v.capacity / COMBUSTION.fuel_energy) * v.fuel_energy;
            if let Some(l) = idle {
                v.auxiliary = l / 3600.0 * 1e-3 * v.fuel_energy * 1e3;
            }
        }
        if !(v.mass > 0.0 && v.efficiency > 0.0 && v.capacity > 0.0) {
            return Err("mass, efficiency and capacity must be more than 0".into());
        }
        Ok((v, level))
    }
}

/// The air outside, °C, as the climate has it at latitude `lat` on day
/// `day` of the year (from the 1st of January) at `hour` (local solar
/// time): a mean that falls away from the tropics, a swing through the
/// year that grows with latitude, warmest late in July north of the
/// equator (late January south of it), and a day's swing of 5 °C either
/// side, warmest at three in the afternoon. A reading, where there is
/// one, is better.
pub fn climate(lat: f64, day: f64, hour: f64) -> f64 {
    let away = (lat.abs() - 15.0).max(0.0);
    let mean = 27.0 - 0.6 * away;
    let swing = 0.4 * (lat.abs() - 10.0).max(0.0);
    let warmest = if lat >= 0.0 { 201.0 } else { 18.0 };
    let year = (std::f64::consts::TAU * (day - warmest) / 365.25).cos();
    let daily = (std::f64::consts::TAU * (hour - 15.0) / 24.0).cos();
    mean + swing * year + 5.0 * daily
}

/// Energy, J, `v` draws along `route`: summed to where each of its
/// segments ends, as [`Route::segment_end`] has them.
pub fn along(g: &Routing, route: &Route, v: &Vehicle) -> Vec<f64> {
    let m = Metric::new(g, Preferences::default());
    let n = route.segments.len();
    let mut sum = 0.0;
    let mut out = Vec::with_capacity(n);
    for (i, &s) in route.segments.iter().enumerate() {
        let a = if i == 0 { route.start } else { 0.0 };
        let b = if i == n - 1 { route.end } else { 1.0 };
        if i > 0 {
            sum += m.turn_energy(route.segments[i - 1], s, v);
        }
        sum += m.segment_energy(s, v) * (b - a).max(0.0);
        out.push(sum);
    }
    out
}

/// Energy, J, drawn `d` metres along `route`, of the sums [`along`] gave.
pub fn at(route: &Route, sums: &[f64], d: f64) -> f64 {
    let Some(&last) = sums.last() else { return 0.0 };
    if d >= route.meters {
        return last;
    }
    let i = route.segment_at(d.max(0.0));
    let (begins, before) = if i == 0 { (0.0, 0.0) } else { (route.segment_end[i - 1], sums[i - 1]) };
    let span = route.segment_end[i] - begins;
    let share = if span > 0.0 { ((d - begins) / span).clamp(0.0, 1.0) } else { 1.0 };
    before + (sums[i] - before) * share
}

/// The share of its peak a fast charger gives a battery this full: all of
/// it to 20%, falling to 40% by half full, 20% by 80%, 5% at full, as a
/// Model 3's charging curve goes.
fn taper(level: f64) -> f64 {
    let points = [(0.0, 1.0), (0.2, 1.0), (0.5, 0.4), (0.8, 0.2), (1.0, 0.05)];
    for w in points.windows(2) {
        let ((a, pa), (b, pb)) = (w[0], w[1]);
        if level <= b {
            return pa + (pb - pa) * ((level - a) / (b - a)).clamp(0.0, 1.0);
        }
    }
    0.05
}

#[cfg(test)]
mod tests {
    use super::*;

    const MPH: f64 = 0.447_04;

    #[test]
    fn steady_speeds_as_measured() {
        // Wh/km for the Model 3, L/100 km for the Camry.
        let wh = |v: &Vehicle, mph: f64| v.cruise(1000.0, mph * MPH) / 3600.0;
        let l100 = |v: &Vehicle, mph: f64| v.cruise(100_000.0, mph * MPH) / v.fuel_energy;
        assert!((150.0..165.0).contains(&wh(&ELECTRIC, 70.0)), "{}", wh(&ELECTRIC, 70.0));
        assert!((110.0..130.0).contains(&wh(&ELECTRIC, 55.0)), "{}", wh(&ELECTRIC, 55.0));
        assert!((4.8..5.4).contains(&l100(&COMBUSTION, 65.0)), "{}", l100(&COMBUSTION, 65.0));
        assert!((5.2..6.0).contains(&l100(&COMBUSTION, 70.0)), "{}", l100(&COMBUSTION, 70.0));
        // About 0.8 L/h idling.
        let idle = COMBUSTION.standing(3600.0) / PETROL;
        assert!((0.7..0.9).contains(&idle), "{idle}");
        // A stop from 50 km/h: some 15 mL of fuel; an electric car gets much
        // of it back.
        let stop = COMBUSTION.slowing(13.9, 0.0) / PETROL * 1000.0;
        assert!((12.0..20.0).contains(&stop), "{stop}");
        assert!(ELECTRIC.slowing(13.9, 0.0) < ELECTRIC.drawn(0.5 * ELECTRIC.mass * 13.9 * 13.9) * 0.5);
    }

    #[test]
    fn metered_as_cruised() {
        // Driven steadily, a step at a time, as cruising says.
        let (v, dt) = (25.0, 0.1);
        let stepped: f64 = (0..1000).map(|_| ELECTRIC.step(v, v, dt)).sum();
        let cruised = ELECTRIC.cruise(v * dt * 1000.0, v);
        assert!((stepped - cruised).abs() < 1e-6 * cruised);
        // Up to speed and back down: what slowing says is lost.
        let up: f64 = (0..100).map(|k| COMBUSTION.step(k as f64 * 0.2, (k + 1) as f64 * 0.2, 0.1)).sum();
        let down: f64 = (0..100).map(|k| COMBUSTION.step((100 - k) as f64 * 0.2, (99 - k) as f64 * 0.2, 0.1)).sum();
        let moving = 2.0 * COMBUSTION.cruise(100.0, 10.0);
        assert!((up + down - moving - COMBUSTION.slowing(20.0, 0.0)).abs() < 0.25 * COMBUSTION.slowing(20.0, 0.0));
    }

    #[test]
    fn weather() {
        // Mild: as it is.
        assert_eq!(ELECTRIC.in_weather(20.0).auxiliary, ELECTRIC.auxiliary);
        // Freezing: a Model 3 at 55 mph takes some 20–35% more (heat pump,
        // battery kept warm, denser air), a heater more still.
        let at = |v: &Vehicle| v.cruise(1000.0, 24.6);
        let cold = at(&ELECTRIC.in_weather(-5.0)) / at(&ELECTRIC);
        let heater = at(&Vehicle { heat_pump: false, ..ELECTRIC }.in_weather(-5.0)) / at(&ELECTRIC);
        assert!((1.2..1.35).contains(&cold) && heater > cold, "{cold} {heater}");
        // A combustion car feels the cold less, and the air conditioning
        // on a hot day costs it some 0.3–0.6 L/h.
        let fuel_cold = at(&COMBUSTION.in_weather(-5.0)) / at(&COMBUSTION);
        assert!((1.05..1.2).contains(&fuel_cold), "{fuel_cold}");
        let ac = (COMBUSTION.in_weather(33.0).auxiliary - COMBUSTION.auxiliary) * 3600.0 / PETROL;
        assert!((0.3..0.6).contains(&ac), "{ac} L/h");
    }

    #[test]
    fn climates() {
        // Lansing, mid-January at dawn and mid-July in the afternoon; Miami
        // in January; Sydney in July, its winter.
        let lansing_jan = climate(42.7, 15.0, 6.0);
        let lansing_jul = climate(42.7, 196.0, 15.0);
        assert!((-12.0..-3.0).contains(&lansing_jan), "{lansing_jan}");
        assert!((24.0..32.0).contains(&lansing_jul), "{lansing_jul}");
        assert!((17.0..25.0).contains(&climate(25.8, 15.0, 12.0)));
        assert!((7.0..15.0).contains(&climate(-33.9, 196.0, 12.0)));
    }

    #[test]
    fn fast_charging() {
        let minutes = ELECTRIC.refuel_seconds(0.1, 0.8) / 60.0;
        assert!((25.0..35.0).contains(&minutes), "{minutes}");
        assert!(ELECTRIC.refuel_seconds(0.5, 0.8) < ELECTRIC.refuel_seconds(0.1, 0.8));
        assert_eq!(COMBUSTION.refuel_seconds(0.1, 1.0), REFUEL_SECONDS);
    }

    #[test]
    fn described() {
        let (v, level) = Vehicle::parse("base = electric\nmass_kg = 2100 # with family\nbattery_kwh = 60\nlevel = 55%\n").unwrap();
        assert_eq!((v.powertrain, v.mass, level), (Powertrain::Electric, 2100.0, Some(0.55)));
        assert!((v.capacity - 60.0 * KWH).abs() < 1.0);
        let (v, _) = Vehicle::parse("fuel = diesel\ntank_l = 70\nidle_l_per_h = 1.0\ndrag_coefficient = 0.3\nfrontal_area_m2 = 2.5").unwrap();
        assert_eq!(v.capacity, 70.0 * DIESEL);
        assert!((v.drag_area - 0.75).abs() < 1e-9);
        assert!((v.standing(3600.0) / DIESEL - 1.0).abs() < 1e-9);
        assert!(Vehicle::parse("mass = 3").is_err());
    }
}
