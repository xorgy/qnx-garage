//! A car's positioning receiver: satellites fused with dead reckoning
//! from wheel speed and a gyro, as automotive dead-reckoning receivers do,
//! solving ten times a second. Its errors are those such receivers have:
//! position off by a metre or so, wandering over tens of seconds rather
//! than jittering; heading off by a few tenths of a degree; speed from
//! the wheels, a fraction of a percent off its scale. Without satellites
//! (a tunnel) it carries on by dead reckoning alone, its error growing
//! with the distance, and settles back once they're in view again.

use crate::nmea::{Epoch, Quality};

/// Solutions a second, and how long after its moment each is sent.
pub const RATE: f64 = 10.0;
pub const LATENCY: f64 = 0.05;

/// Satellites in view: each axis's error (m) and how long it wanders
/// over (s); smoothed over `POSITION_SMOOTH` seconds, as the fusion's
/// filter smooths it, so it drifts rather than steps.
const POSITION_SIGMA: f64 = 1.0;
const POSITION_TAU: f64 = 40.0;
const POSITION_SMOOTH: f64 = 2.0;
/// Heading error, degrees, and its wander, s.
const HEADING_SIGMA: f64 = 0.3;
const HEADING_TAU: f64 = 60.0;
/// The wheel-speed scale's error, and its wander, s.
const SCALE_SIGMA: f64 = 0.003;
const SCALE_TAU: f64 = 900.0;
/// Speed noise, m/s.
const SPEED_NOISE: f64 = 0.02;
/// Dead reckoning alone: the gyro's heading drift, degrees per √s.
const GYRO_WALK: f64 = 0.05;
/// Seconds the fusion takes to pull a dead-reckoned error back in.
const SETTLE: f64 = 4.0;
/// Slower than this (m/s), the receiver knows it's standing still.
const STANDSTILL: f64 = 0.05;

/// The car as it is: where (degrees), heading (degrees), speed (m/s),
/// and whether the sky's in view.
#[derive(Clone, Copy, Debug)]
pub struct Truth {
    pub at: [f64; 2],
    pub heading: f64,
    pub speed: f64,
    pub sky: bool,
}

/// A small, seeded generator (splitmix64), so a drive's errors are the
/// same each time.
#[derive(Clone)]
struct Rng(u64);

impl Rng {
    fn next(&mut self) -> u64 {
        self.0 = self.0.wrapping_add(0x9e37_79b9_7f4a_7c15);
        let mut z = self.0;
        z = (z ^ (z >> 30)).wrapping_mul(0xbf58_476d_1ce4_e5b9);
        z = (z ^ (z >> 27)).wrapping_mul(0x94d0_49bb_1331_11eb);
        z ^ (z >> 31)
    }

    fn uniform(&mut self) -> f64 {
        ((self.next() >> 11) as f64 + 0.5) / (1u64 << 53) as f64
    }

    /// A standard normal draw.
    fn normal(&mut self) -> f64 {
        let (u, v) = (self.uniform(), self.uniform());
        (-2.0 * u.ln()).sqrt() * (std::f64::consts::TAU * v).cos()
    }

    /// `x` a step of `dt` on in a process wandering about 0 with standard
    /// deviation `sigma` over `tau` seconds (first-order Gauss-Markov).
    fn wander(&mut self, x: f64, sigma: f64, tau: f64, dt: f64) -> f64 {
        let k = (-dt / tau).exp();
        x * k + sigma * (1.0 - k * k).sqrt() * self.normal()
    }
}

#[derive(Clone)]
pub struct Receiver {
    rng: Rng,
    /// Error with satellites in view, metres east and north, and as
    /// smoothed.
    error: [f64; 2],
    smoothed: [f64; 2],
    /// Error dead reckoning has built up, metres east and north.
    drift: [f64; 2],
    heading: f64,
    scale: f64,
    /// Seconds without satellites, and metres driven meanwhile.
    dark: f64,
    dark_meters: f64,
    satellites: f64,
}

impl Receiver {
    pub fn new(seed: u64) -> Self {
        let mut rng = Rng(seed);
        let error = [POSITION_SIGMA * rng.normal(), POSITION_SIGMA * rng.normal()];
        let (heading, scale) = (HEADING_SIGMA * rng.normal(), SCALE_SIGMA * rng.normal());
        Receiver { rng, error, smoothed: error, drift: [0.0; 2], heading, scale, dark: 0.0, dark_meters: 0.0, satellites: 16.0 }
    }

    /// The solution for the car as it is at UTC `time`, `dt` seconds since
    /// the last.
    pub fn solve(&mut self, car: &Truth, time: f64, dt: f64) -> Epoch {
        let r = &mut self.rng;
        let moving = car.speed >= STANDSTILL;
        let moved = car.speed * dt;
        // Standing still the solution holds: the wheels say so.
        if moving {
            self.scale = r.wander(self.scale, SCALE_SIGMA, SCALE_TAU, dt);
            if car.sky {
                self.heading = r.wander(self.heading, HEADING_SIGMA, HEADING_TAU, dt);
                let k = 1.0 - (-dt / POSITION_SMOOTH).exp();
                for (e, s) in self.error.iter_mut().zip(&mut self.smoothed) {
                    *e = r.wander(*e, POSITION_SIGMA, POSITION_TAU, dt);
                    *s += (*e - *s) * k;
                }
            } else {
                // Off along the way it thinks it's heading, at the speed
                // its wheels' scale gives.
                self.heading += GYRO_WALK * dt.sqrt() * r.normal();
                let (s, c) = car.heading.to_radians().sin_cos();
                let across = moved * self.heading.to_radians();
                let along = moved * self.scale;
                self.drift[0] += along * s + across * c;
                self.drift[1] += along * c - across * s;
            }
        }
        if car.sky {
            self.dark = 0.0;
            self.dark_meters = 0.0;
            let k = (-dt / SETTLE).exp();
            self.drift = self.drift.map(|d| d * k);
            self.satellites = r.wander(self.satellites - 16.0, 2.5, 30.0, dt) + 16.0;
        } else {
            self.dark += dt;
            self.dark_meters += moved;
        }
        let east = self.smoothed[0] + self.drift[0];
        let north = self.smoothed[1] + self.drift[1];
        let lat = car.at[1] + north / 110_574.0;
        let lon = car.at[0] + east / (111_320.0 * car.at[1].to_radians().cos());
        let speed = if moving { (car.speed * (1.0 + self.scale) + SPEED_NOISE * r.normal()).max(0.0) } else { 0.0 };
        let satellites = if car.sky { self.satellites.round().clamp(6.0, 24.0) as u8 } else { 0 };
        let hdop = 0.4 + 7.0 / satellites.max(1) as f64;
        // What it reckons its error to be: its fused error, and dead
        // reckoning's growing with the way driven.
        let reckoned = 0.01 * self.dark_meters + 0.05 * self.dark;
        let sigma = (POSITION_SIGMA * hdop).hypot(reckoned + self.drift[0].hypot(self.drift[1]) * 0.5);
        Epoch {
            time,
            lon,
            lat,
            speed,
            course: (car.heading + self.heading).rem_euclid(360.0),
            quality: if car.sky { Quality::Gnss } else { Quality::Estimated },
            satellites,
            hdop,
            sigma: [sigma, sigma],
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// East at 25 m/s for `seconds`, a tunnel from 60 s to 60 + `dark`:
    /// each solution's error, metres, and whether it was dead reckoned.
    fn run(seconds: f64, dark: f64) -> Vec<(f64, f64, bool)> {
        let mut rx = Receiver::new(7);
        let mut out = Vec::new();
        let dt = 1.0 / RATE;
        let mut t = 0.0;
        while t < seconds {
            let at = [-84.0 + 25.0 * t / (111_320.0 * 42f64.to_radians().cos()), 42.0];
            let sky = !(60.0..60.0 + dark).contains(&t);
            let e = rx.solve(&Truth { at, heading: 90.0, speed: 25.0, sky }, t, dt);
            let off = ((e.lon - at[0]) * 111_320.0 * 42f64.to_radians().cos()).hypot((e.lat - at[1]) * 110_574.0);
            out.push((t, off, e.quality == Quality::Estimated));
            t += dt;
        }
        out
    }

    /// In open sky the error is a metre or two, and it wanders: one
    /// solution to the next, it moves by centimetres.
    #[test]
    fn open_sky() {
        let r = run(600.0, 0.0);
        let mean = r.iter().map(|x| x.1).sum::<f64>() / r.len() as f64;
        assert!((0.5..2.5).contains(&mean), "{mean:.2} m");
        let step = r.windows(2).map(|w| (w[1].1 - w[0].1).abs()).fold(0.0, f64::max);
        assert!(step < 0.05, "{step:.3} m between solutions");
    }

    /// Through a kilometre of tunnel the error grows to some metres, not
    /// tens, and is drawn back in within half a minute after.
    #[test]
    fn through_a_tunnel() {
        let r = run(160.0, 40.0);
        assert!((395..=405).contains(&r.iter().filter(|x| x.2).count()));
        let worst = r.iter().filter(|x| x.2).map(|x| x.1).fold(0.0, f64::max);
        assert!((1.0..20.0).contains(&worst), "{worst:.1} m at the tunnel's end");
        let after = r.iter().filter(|x| x.0 > 130.0).map(|x| x.1).fold(0.0, f64::max);
        assert!(after < 4.0, "{after:.1} m after");
    }
}
