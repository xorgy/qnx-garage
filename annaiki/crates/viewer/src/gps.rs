//! Position from gpsd: a thread keeps a connection to its JSON socket
//! (reconnecting when it drops), asks it to stream reports, and keeps the
//! latest time-position-velocity fix. Between fixes the vehicle is carried
//! along at its last speed and track, so a view following it moves every
//! frame rather than once a second.

use std::io::{BufRead, BufReader, ErrorKind, Read, Write};
use std::net::TcpStream;
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

/// A fix: where, which way and how fast, and when it came.
#[derive(Clone, Copy, Debug)]
pub struct Fix {
    pub lon: f64,
    pub lat: f64,
    /// Degrees clockwise from north, when moving fast enough to tell; and
    /// as a dead-reckoning receiver gives it at any speed, where one does.
    pub track: Option<f64>,
    pub course: Option<f64>,
    /// Metres a second.
    pub speed: f64,
    pub at: Instant,
}

#[derive(Default)]
struct Shared {
    fix: Option<Fix>,
    connected: bool,
}

pub struct Gps {
    shared: Arc<Mutex<Shared>>,
    track: Track,
}

/// The vehicle as drawn from its fixes: each carried on along its track
/// for its age, a new fix's difference from what was shown eased away.
#[derive(Default)]
pub struct Track {
    shown: Option<([f64; 2], f64)>,
    /// The fix carried on, and what's shown off it: degrees east and
    /// north, and of heading.
    last: Option<Fix>,
    correction: [f64; 3],
}

/// Seconds a new fix's difference from what was shown takes to ease
/// most of the way out.
const EASE: f64 = 0.3;

/// Slower than this, a receiver's track is noise.
const MOVING: f64 = 1.0;
/// Carry a fix forward at most this long.
const DEAD_RECKON: f64 = 2.0;
/// A fix older than this is lost.
const STALE: f64 = 5.0;

/// Between one try at gpsd and the next.
const RETRY: Duration = Duration::from_secs(2);
/// Quiet this long, gpsd is asked if it's there; and as long again, gone.
const QUIET: Duration = Duration::from_secs(10);
/// A connection that lasted so long was a good one, whose loss is news.
const STEADY: Duration = Duration::from_secs(60);
/// The longest line taken from it, bytes: more isn't gpsd.
const LINE: u64 = 64 << 10;

/// The value of a key in a flat JSON object: a number, or a string's
/// contents.
fn field<'a>(json: &'a str, key: &str) -> Option<&'a str> {
    let pat = format!("\"{key}\":");
    let rest = json[json.find(&pat)? + pat.len()..].trim_start();
    if let Some(s) = rest.strip_prefix('"') {
        return Some(&s[..s.find('"')?]);
    }
    let end = rest.find([',', '}']).unwrap_or(rest.len());
    Some(rest[..end].trim())
}

/// A TPV report's fix, if it has one (mode 2 or 3).
fn parse(line: &str, at: Instant) -> Option<Fix> {
    if field(line, "class")? != "TPV" || field(line, "mode")?.parse::<u8>().ok()? < 2 {
        return None;
    }
    let num = |k: &str| field(line, k).and_then(|v| v.parse::<f64>().ok());
    let speed = num("speed").unwrap_or(0.0);
    Some(Fix { lon: num("lon")?, lat: num("lat")?, track: num("track").filter(|_| speed >= MOVING), course: None, speed, at })
}

impl Gps {
    /// Watch gpsd at `addr` (host:port).
    pub fn start(addr: String) -> Self {
        let shared = Arc::new(Mutex::new(Shared::default()));
        let s = shared.clone();
        std::thread::Builder::new()
            .name("gpsd".into())
            .spawn(move || {
                // Connections refused or soon lost, one after another.
                let mut failures = 0u64;
                loop {
                    let begun = Instant::now();
                    let say = failures == 0 || failures.is_power_of_two();
                    let ended = Self::watch(&addr, &s, QUIET, say);
                    s.lock().unwrap().connected = false;
                    failures = if begun.elapsed() > STEADY { 1 } else { failures + 1 };
                    if failures.is_power_of_two() {
                        eprintln!("gpsd at {addr}: {}; retrying", ended.map_or_else(|e| e.to_string(), |()| "closed".into()));
                    }
                    std::thread::sleep(RETRY);
                }
            })
            .expect("spawn gpsd thread");
        Gps { shared, track: Track::default() }
    }

    /// Follow gpsd's reports until it closes the connection, or goes so
    /// quiet that it's gone without doing so. Says it's there: with `say`
    /// at its first report, else once it has lasted.
    fn watch(addr: &str, shared: &Mutex<Shared>, quiet: Duration, say: bool) -> std::io::Result<()> {
        let mut stream = TcpStream::connect(addr)?;
        stream.set_read_timeout(Some(quiet))?;
        stream.write_all(b"?WATCH={\"enable\":true,\"json\":true};\n")?;
        shared.lock().unwrap().connected = true;
        let mut reports = BufReader::new(stream.try_clone()?).take(LINE);
        let (mut line, mut asked) = (Vec::new(), false);
        let (begun, mut said) = (Instant::now(), false);
        loop {
            match reports.read_until(b'\n', &mut line) {
                // What came of a line before a quiet stays in it.
                Err(e) if matches!(e.kind(), ErrorKind::WouldBlock | ErrorKind::TimedOut) => {
                    if asked {
                        return Err(e);
                    }
                    // No receiver, or no gpsd: it answers this if it's there.
                    stream.write_all(b"?VERSION;\n")?;
                    asked = true;
                    continue;
                }
                Err(e) if e.kind() == ErrorKind::Interrupted => continue,
                Err(e) => return Err(e),
                Ok(_) if line.last() != Some(&b'\n') => {
                    return if line.len() as u64 >= LINE { Err(ErrorKind::InvalidData.into()) } else { Ok(()) };
                }
                Ok(_) => {}
            }
            asked = false;
            if !said && (say || begun.elapsed() > STEADY) {
                said = true;
                eprintln!("gpsd at {addr}: watching");
            }
            if let Some(fix) = parse(&String::from_utf8_lossy(&line), Instant::now()) {
                shared.lock().unwrap().fix = Some(fix);
            }
            line.clear();
            reports.set_limit(LINE);
        }
    }

    /// The latest fix, unless it's gone stale.
    pub fn fix(&self) -> Option<Fix> {
        self.shared.lock().unwrap().fix.filter(|f| f.at.elapsed().as_secs_f64() < STALE)
    }

    pub fn connected(&self) -> bool {
        self.shared.lock().unwrap().connected
    }

    /// Where the vehicle is now, and its heading (degrees), as
    /// [`Track::vehicle`] has it.
    pub fn vehicle(&mut self, dt: f64) -> Option<([f64; 2], f64)> {
        let fix = self.fix()?;
        Some(self.track.vehicle(&fix, fix.at.elapsed().as_secs_f64(), dt))
    }
}

impl Track {
    /// The vehicle as last drawn.
    pub fn shown(&self) -> Option<([f64; 2], f64)> {
        self.shown
    }

    /// Where the vehicle is now, and its heading (degrees): `fix`, `age`
    /// seconds old, carried on along its track for that long; a new fix
    /// eased into over `dt` seconds on, so it doesn't jolt the view, and
    /// what's shown never falls behind.
    pub fn vehicle(&mut self, fix: &Fix, age: f64, dt: f64) -> ([f64; 2], f64) {
        let heading = fix.track.or(self.shown.map(|s| s.1)).or(fix.course).unwrap_or(0.0);
        let at = carried(fix, heading, age);
        let last = self.last.replace(*fix);
        match (self.shown, last) {
            // Far off (a first fix, or a jump): straight there.
            (Some((p, h)), Some(last)) if (p[0] - at[0]).abs() < 1e-3 && (p[1] - at[1]).abs() < 1e-3 => {
                if last.at != fix.at {
                    // What would have shown without it: the last fix's
                    // way carried on a frame.
                    let was = last.track.map_or(p, |t| {
                        let d = carried(&last, t, dt);
                        [p[0] + d[0] - last.lon, p[1] + d[1] - last.lat]
                    });
                    self.correction = [was[0] - at[0], was[1] - at[1], (h - heading + 540.0) % 360.0 - 180.0];
                }
                let k = (-dt / EASE).exp();
                self.correction = self.correction.map(|c| c * k);
            }
            _ => self.correction = [0.0; 3],
        }
        let c = self.correction;
        let shown = ([at[0] + c[0], at[1] + c[1]], (heading + c[2]).rem_euclid(360.0));
        self.shown = Some(shown);
        shown
    }
}

/// Where `fix` puts the vehicle `age` seconds on along `heading`, where
/// it's moving.
fn carried(fix: &Fix, heading: f64, age: f64) -> [f64; 2] {
    let mut at = [fix.lon, fix.lat];
    if fix.track.is_some() {
        let d = fix.speed * age.clamp(0.0, DEAD_RECKON);
        let (s, c) = heading.to_radians().sin_cos();
        at[0] += d * s / (111_320.0 * fix.lat.to_radians().cos());
        at[1] += d * c / 110_574.0;
    }
    at
}

/// An NMEA RMC sentence's fix, had at `at`, from a receiver that dead
/// reckons: its course holds at a standstill.
pub fn from_nmea(line: &str, at: Instant) -> Option<Fix> {
    let r = crate::nmea::rmc(line)?;
    Some(Fix { lon: r.lon, lat: r.lat, track: r.course.filter(|_| r.speed >= MOVING), course: r.course, speed: r.speed, at })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn tpv() {
        let now = Instant::now();
        let line = r#"{"class":"TPV","device":"/dev/ttyACM0","mode":3,"time":"2026-10-10T12:00:00.000Z","lat":43.001123,"lon":-84.559200,"alt":250.1,"track":87.5,"speed":13.2}"#;
        let f = parse(line, now).unwrap();
        assert_eq!((f.lon, f.lat, f.track, f.speed), (-84.5592, 43.001123, Some(87.5), 13.2));
        // Standing still: no track to trust.
        let still = r#"{"class":"TPV","mode":2,"lat":43.0,"lon":-84.5,"track":12.0,"speed":0.2}"#;
        assert_eq!(parse(still, now).unwrap().track, None);
        // No fix, or not a TPV.
        assert!(parse(r#"{"class":"TPV","mode":1}"#, now).is_none());
        assert!(parse(r#"{"class":"SKY","mode":3,"lat":1,"lon":2}"#, now).is_none());
    }

    /// A gpsd that comes late, sends a line in pieces, restarts, and says
    /// things that aren't text is still heard.
    #[test]
    fn reconnects() {
        let listener = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
        let gps = Gps::start(listener.local_addr().unwrap().to_string());
        let hears = |lon: f64, send: &[&[u8]]| {
            let (mut client, _) = listener.accept().unwrap();
            for s in send {
                client.write_all(s).unwrap();
                std::thread::sleep(Duration::from_millis(30));
            }
            let t = Instant::now();
            while gps.fix().is_none_or(|f| f.lon != lon) {
                assert!(t.elapsed().as_secs() < 5, "no fix at {lon}");
                std::thread::sleep(Duration::from_millis(5));
            }
        };
        hears(-84.5, &[b"{\"class\":\"VERSION\"}\r\n{\"class\":\"TPV\",\"mode\":3,\"lat\":43.0,", b"\"lon\":-84.5,\"speed\":0.2}\r\n"]);
        hears(-84.25, &[b"\xff\xfe\n", b"{\"class\":\"TPV\",\"mode\":3,\"lat\":43.0,\"lon\":-84.25}\n"]);
    }

    /// A connection whose other end is gone, but never closed it, ends;
    /// one that only has nothing to report doesn't.
    #[test]
    fn quiet_is_asked_about() {
        let listener = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
        let addr = listener.local_addr().unwrap().to_string();
        let watch = std::thread::spawn(move || Gps::watch(&addr, &Mutex::new(Shared::default()), Duration::from_millis(200), false));
        let (client, _) = listener.accept().unwrap();
        let mut asked = BufReader::new(client.try_clone().unwrap()).lines().map_while(Result::ok);
        assert!(asked.next().unwrap().starts_with("?WATCH"));
        for _ in 0..3 {
            assert_eq!(asked.next().unwrap(), "?VERSION;");
            (&client).write_all(b"{\"class\":\"VERSION\"}\n").unwrap();
        }
        assert_eq!(asked.next().unwrap(), "?VERSION;");
        assert!(watch.join().unwrap().is_err());
    }
}
