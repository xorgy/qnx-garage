//! NMEA 0183, as a positioning receiver speaks it: the sentences it sends
//! each solution (RMC, GGA, GST), read and written, and a feed of them to
//! location services. A feed serves them over TCP as a receiver's network
//! output does (gpsd reads it as `tcp://host:port`) or writes them to a
//! file, FIFO or pseudo-terminal, as a serial line carries them.

use std::io::Write;
use std::net::{TcpListener, TcpStream};
use std::sync::mpsc;
use std::time::Duration;

/// The port registered for NMEA 0183 over TCP.
pub const PORT: u16 = 10110;

/// Knots in a metre a second.
const KNOTS: f64 = 3600.0 / 1852.0;

/// How the solution was made.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Quality {
    /// Satellites in view, fused with dead reckoning.
    Gnss,
    /// Dead reckoning alone, as in a tunnel.
    Estimated,
}

/// One solution, as a receiver reports it.
#[derive(Clone, Copy, Debug)]
pub struct Epoch {
    /// UTC, seconds since 1970.
    pub time: f64,
    pub lon: f64,
    pub lat: f64,
    /// Metres a second, and degrees clockwise from true north.
    pub speed: f64,
    pub course: f64,
    pub quality: Quality,
    pub satellites: u8,
    pub hdop: f64,
    /// Standard deviations of its error, metres: latitude, longitude.
    pub sigma: [f64; 2],
}

/// The XOR of a sentence's characters between `$` and `*`.
pub fn checksum(body: &str) -> u8 {
    body.bytes().fold(0, |a, b| a ^ b)
}

/// `body` framed as a sentence, without its line ending.
fn frame(body: &str) -> String {
    format!("${body}*{:02X}", checksum(body))
}

/// Degrees as NMEA's degrees and minutes (`width` digits of degrees,
/// minutes to five places: 2 cm), and the hemisphere.
fn angle(v: f64, width: usize, pos: char, neg: char) -> (String, char) {
    let a = v.abs();
    // Rounded in whole hundred-thousandths of a minute, so 59.999995'
    // carries into the degrees.
    let units = (a * 60.0 * 1e5).round() as u64;
    let (deg, rest) = (units / (60 * 100_000), units % (60 * 100_000));
    (format!("{deg:0width$}{:02}.{:05}", rest / 100_000, rest % 100_000), if v < 0.0 { neg } else { pos })
}

/// Days since 1970 as (year, month, day).
fn civil(days: i64) -> (i64, u32, u32) {
    let z = days + 719_468;
    let era = z.div_euclid(146_097);
    let doe = z.rem_euclid(146_097);
    let yoe = (doe - doe / 1460 + doe / 36_524 - doe / 146_096) / 365;
    let doy = doe - (365 * yoe + yoe / 4 - yoe / 100);
    let mp = (5 * doy + 2) / 153;
    let d = (doy - (153 * mp + 2) / 5 + 1) as u32;
    let m = if mp < 10 { mp + 3 } else { mp - 9 } as u32;
    (yoe + era * 400 + (m <= 2) as i64, m, d)
}

/// UTC seconds as NMEA's time of day (`hhmmss.ss`) and date (`ddmmyy`).
fn clock(t: f64) -> (String, String) {
    let cs = (t * 100.0).round() as i64;
    let (days, cs) = (cs.div_euclid(8_640_000), cs.rem_euclid(8_640_000));
    let (y, m, d) = civil(days);
    let s = cs / 100;
    (format!("{:02}{:02}{:02}.{:02}", s / 3600, s / 60 % 60, s % 60, cs % 100), format!("{d:02}{m:02}{:02}", y.rem_euclid(100)))
}

/// The sentences a receiver sends for a solution: RMC (position, speed
/// and course), GGA (fix quality and satellites) and GST (its error
/// estimates). With no height known, GGA's altitude is left empty.
pub fn encode(e: &Epoch) -> [String; 3] {
    let (time, date) = clock(e.time);
    let (lat, ns) = angle(e.lat, 2, 'N', 'S');
    let (lon, ew) = angle(e.lon, 3, 'E', 'W');
    let speed = format!("{:.3}", e.speed * KNOTS);
    let cd = (e.course * 100.0).round().rem_euclid(36_000.0) as u32;
    let course = format!("{}.{:02}", cd / 100, cd % 100);
    let (mode, quality) = match e.quality {
        Quality::Gnss => ('A', 1),
        Quality::Estimated => ('E', 6),
    };
    let hdop = if e.satellites > 0 { format!("{:.2}", e.hdop) } else { String::new() };
    let rms = e.sigma[0].hypot(e.sigma[1]);
    let (major, minor) = (e.sigma[0].max(e.sigma[1]), e.sigma[0].min(e.sigma[1]));
    let orient = if e.sigma[0] >= e.sigma[1] { 0.0 } else { 90.0 };
    [
        frame(&format!("GNRMC,{time},A,{lat},{ns},{lon},{ew},{speed},{course},{date},,,{mode}")),
        frame(&format!("GNGGA,{time},{lat},{ns},{lon},{ew},{quality},{:02},{hdop},,M,,M,,", e.satellites)),
        frame(&format!("GNGST,{time},{rms:.2},{major:.2},{minor:.2},{orient:.1},{:.2},{:.2},", e.sigma[0], e.sigma[1])),
    ]
}

/// A sentence's fields, after its address (`GNRMC`...), if its checksum
/// holds: its type (`RMC`) and the fields.
fn fields(line: &str) -> Option<(&str, Vec<&str>)> {
    let body = line.trim_end().strip_prefix('$')?;
    let (body, sum) = body.rsplit_once('*')?;
    if u8::from_str_radix(sum, 16).ok()? != checksum(body) {
        return None;
    }
    let mut it = body.split(',');
    let address = it.next()?;
    Some((address.get(2..)?, it.collect()))
}

/// NMEA's degrees and minutes, and hemisphere, as degrees.
fn degrees(v: &str, hemisphere: &str, width: usize) -> Option<f64> {
    let deg: f64 = v.get(..width)?.parse().ok()?;
    let min: f64 = v.get(width..)?.parse().ok()?;
    let a = deg + min / 60.0;
    match hemisphere {
        "N" | "E" => Some(a),
        "S" | "W" => Some(-a),
        _ => None,
    }
}

/// What a receiver's RMC says: where, how fast (m/s), and its course
/// (degrees), when it has a fix.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Rmc {
    pub lon: f64,
    pub lat: f64,
    pub speed: f64,
    pub course: Option<f64>,
    /// Dead reckoning alone.
    pub estimated: bool,
}

/// An RMC sentence with a valid fix.
pub fn rmc(line: &str) -> Option<Rmc> {
    let (kind, f) = fields(line)?;
    if kind != "RMC" || f.len() < 9 || f[1] != "A" {
        return None;
    }
    let mode = f.get(11).copied().unwrap_or("A");
    if mode == "N" {
        return None;
    }
    Some(Rmc {
        lat: degrees(f[2], f[3], 2)?,
        lon: degrees(f[4], f[5], 3)?,
        speed: f[6].parse::<f64>().map_or(0.0, |k| k / KNOTS),
        course: f[7].parse().ok(),
        estimated: mode == "E",
    })
}

/// Where sentences go: a TCP server's clients, or a file.
pub struct Feed {
    tx: mpsc::Sender<String>,
    /// The address served on.
    pub addr: Option<std::net::SocketAddr>,
}

impl Feed {
    /// Serve sentences to whoever connects to `addr` (host:port), each
    /// from the next sentence on. Clients that stop reading are dropped.
    pub fn serve(addr: &str) -> std::io::Result<Feed> {
        let listener = TcpListener::bind(addr)?;
        listener.set_nonblocking(true)?;
        let addr = listener.local_addr()?;
        eprintln!("nmea: serving on {addr}");
        let (tx, rx) = mpsc::channel::<String>();
        std::thread::Builder::new().name("nmea".into()).spawn(move || {
            let mut clients: Vec<TcpStream> = Vec::new();
            for line in rx {
                while let Ok((s, peer)) = listener.accept() {
                    if s.set_nonblocking(false).is_ok() && s.set_write_timeout(Some(Duration::from_millis(200))).is_ok() {
                        eprintln!("nmea: {peer} connected");
                        clients.push(s);
                    }
                }
                clients.retain_mut(|c| c.write_all(line.as_bytes()).is_ok());
            }
        })?;
        Ok(Feed { tx, addr: Some(addr) })
    }

    /// Write sentences to `path`: a file (appended to), a FIFO (opened
    /// once something reads it) or a pseudo-terminal.
    pub fn write(path: &std::path::Path) -> Feed {
        let (tx, rx) = mpsc::channel::<String>();
        let path = path.to_owned();
        std::thread::Builder::new()
            .name("nmea".into())
            .spawn(move || {
                let mut out = match std::fs::OpenOptions::new().append(true).create(true).open(&path) {
                    Ok(f) => f,
                    Err(e) => return eprintln!("nmea: {}: {e}", path.display()),
                };
                for line in rx {
                    if let Err(e) = out.write_all(line.as_bytes()) {
                        return eprintln!("nmea: {}: {e}", path.display());
                    }
                }
            })
            .expect("spawn nmea thread");
        Feed { tx, addr: None }
    }

    /// Send a sentence on, with its line ending.
    pub fn send(&self, sentence: &str) {
        let _ = self.tx.send(format!("{sentence}\r\n"));
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn checksums() {
        // A sentence from a u-blox receiver's documentation.
        assert!(fields("$GPRMC,083559.00,A,4717.11437,N,00833.91522,E,0.004,77.52,091202,,,A*57").is_some());
        assert!(fields("$GPRMC,083559.00,A,4717.11437,N,00833.91522,E,0.004,77.52,091202,,,A*58").is_none());
    }

    #[test]
    fn written_and_read() {
        let e = Epoch {
            time: 1_792_000_000.25,
            lon: -84.559_212_3,
            lat: 42.733_456_7,
            speed: 13.4,
            course: 359.996,
            quality: Quality::Gnss,
            satellites: 16,
            hdop: 0.81,
            sigma: [1.1, 0.9],
        };
        let [r, g, s] = encode(&e);
        // 2026-10-14 17:46:40.25 UTC.
        assert!(r.starts_with("$GNRMC,174640.25,A,4244.00740,N,08433.55274,W,26.048,0.00,141026,,,A*"), "{r}");
        assert!(g.starts_with("$GNGGA,174640.25,4244.00740,N,08433.55274,W,1,16,0.81,,M,,M,,*"), "{g}");
        assert!(s.starts_with("$GNGST,174640.25,1.42,1.10,0.90,0.0,1.10,0.90,*"), "{s}");
        let back = rmc(&r).unwrap();
        // Within the sentence's 2 cm, 0.001 knot.
        assert!((back.lat - e.lat).abs() < 2e-7 && (back.lon - e.lon).abs() < 2e-7, "{back:?}");
        assert!((back.speed - e.speed).abs() < 1e-3 && !back.estimated);
        assert!(rmc(&g).is_none());
    }

    #[test]
    fn minutes_carry() {
        assert_eq!(angle(42.999_999_999, 2, 'N', 'S').0, "4300.00000");
        assert_eq!(angle(-0.5, 3, 'E', 'W'), ("00030.00000".into(), 'W'));
        assert_eq!(clock(0.0), ("000000.00".into(), "010170".into()));
        assert_eq!(clock(951_782_400.0).1, "290200");
    }

    #[test]
    fn dead_reckoned() {
        let e = Epoch { time: 0.0, lon: 1.0, lat: 1.0, speed: 0.0, course: 0.0, quality: Quality::Estimated, satellites: 0, hdop: 0.0, sigma: [3.0, 3.0] };
        let [r, g, _] = encode(&e);
        assert!(rmc(&r).unwrap().estimated);
        assert!(g.contains(",6,00,,"), "{g}");
    }
}
