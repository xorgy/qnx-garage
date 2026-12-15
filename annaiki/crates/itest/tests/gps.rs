//! The position from gpsd: its JSON protocol over TCP, the fix carried on
//! between reports, staleness, reconnecting, and a trip followed from it.
//! These run on real time against a stand-in gpsd.

use annaiki::gps::Gps;
use annaiki::nav::Destination;
use annaiki_itest::*;
use std::io::{BufRead, BufReader, Write};
use std::net::{TcpListener, TcpStream};
use std::sync::mpsc::{Receiver, channel};
use std::time::{Duration, Instant};

/// A gpsd on a port of its own: each client that connects, with the first
/// line it sent.
struct Gpsd {
    addr: String,
    clients: Receiver<(TcpStream, String)>,
}

impl Gpsd {
    fn start() -> Self {
        Self::on(TcpListener::bind("127.0.0.1:0").unwrap())
    }

    fn on(listener: TcpListener) -> Self {
        let addr = listener.local_addr().unwrap().to_string();
        let (send, clients) = channel();
        std::thread::spawn(move || {
            for s in listener.incoming().flatten() {
                let mut line = String::new();
                let _ = BufReader::new(s.try_clone().unwrap()).read_line(&mut line);
                if send.send((s, line)).is_err() {
                    break;
                }
            }
        });
        Gpsd { addr, clients }
    }

    fn client(&self, within: Duration) -> (TcpStream, String) {
        self.clients.recv_timeout(within).expect("no client connected")
    }
}

fn tpv(mode: u8, at: [f64; 2], speed: f64, track: f64) -> String {
    format!(
        "{{\"class\":\"TPV\",\"device\":\"/dev/ttyACM0\",\"mode\":{mode},\"time\":\"2026-10-13T12:00:00.000Z\",\"lat\":{:.8},\"lon\":{:.8},\"alt\":250.0,\"track\":{track:.1},\"speed\":{speed:.2}}}\n",
        at[1], at[0]
    )
}

fn send(s: &mut TcpStream, line: &str) {
    s.write_all(line.as_bytes()).unwrap();
    s.flush().unwrap();
}

/// Wait until `done`, for at most `within`.
fn until(within: Duration, mut done: impl FnMut() -> bool) -> bool {
    let t = Instant::now();
    while t.elapsed() < within {
        if done() {
            return true;
        }
        std::thread::sleep(Duration::from_millis(5));
    }
    done()
}

const HERE: [f64; 2] = [-84.40, 43.10];

/// A watching client and its connection.
fn connected() -> (Gpsd, Gps, TcpStream) {
    let d = Gpsd::start();
    let gps = Gps::start(d.addr.clone());
    let (s, _) = d.client(Duration::from_secs(3));
    assert!(until(Duration::from_secs(1), || gps.connected()));
    (d, gps, s)
}

/// `fix` of `at` arrived.
fn has_fix_at(gps: &Gps, at: [f64; 2]) -> bool {
    gps.fix().is_some_and(|f| (f.lon - at[0]).abs() < 1e-7 && (f.lat - at[1]).abs() < 1e-7)
}

mod protocol {
    use super::*;

    /// A client connecting.
    /// It asks to watch, in JSON, and says it's connected.
    #[test]
    fn asks_to_watch() {
        let d = Gpsd::start();
        let gps = Gps::start(d.addr.clone());
        let (_s, first) = d.client(Duration::from_secs(3));
        assert_eq!(first.trim(), "?WATCH={\"enable\":true,\"json\":true};");
        assert!(until(Duration::from_secs(1), || gps.connected()));
    }

    /// A 3D fix, then a 2D one.
    /// Each is taken whole: position, speed and track.
    #[test]
    fn takes_fixes() {
        let (_d, gps, mut s) = connected();
        send(&mut s, &tpv(3, HERE, 12.5, 270.0));
        assert!(until(Duration::from_secs(1), || has_fix_at(&gps, HERE)));
        let f = gps.fix().unwrap();
        assert_eq!((f.speed, f.track), (12.5, Some(270.0)));
        let there = [HERE[0] + 0.001, HERE[1]];
        send(&mut s, &tpv(2, there, 3.0, 90.0));
        assert!(until(Duration::from_secs(1), || has_fix_at(&gps, there)));
    }

    /// Reports without a fix: a TPV of mode 1, other classes, a TPV without a position.
    /// None of them is taken, and the fix before stays.
    #[test]
    fn ignores_what_isnt_a_fix() {
        let (_d, gps, mut s) = connected();
        send(&mut s, "{\"class\":\"VERSION\",\"release\":\"3.25\",\"proto_major\":3,\"proto_minor\":15}\n");
        send(&mut s, &tpv(1, [0.0, 0.0], 0.0, 0.0));
        send(&mut s, "{\"class\":\"SKY\",\"device\":\"/dev/ttyACM0\",\"lat\":1.0,\"lon\":1.0}\n");
        send(&mut s, "not json at all\n");
        std::thread::sleep(Duration::from_millis(150));
        assert!(gps.fix().is_none());
        send(&mut s, &tpv(3, HERE, 0.0, 0.0));
        assert!(until(Duration::from_secs(1), || has_fix_at(&gps, HERE)));
        send(&mut s, &tpv(1, [1.0, 1.0], 0.0, 0.0));
        send(&mut s, "{\"class\":\"TPV\",\"mode\":3,\"speed\":2.0}\n");
        std::thread::sleep(Duration::from_millis(150));
        assert!(has_fix_at(&gps, HERE));
    }

    /// A report split over two writes.
    /// It's read once whole.
    #[test]
    fn split_report() {
        let (_d, gps, mut s) = connected();
        let line = tpv(3, HERE, 5.0, 45.0);
        let (a, b) = line.split_at(line.len() / 2);
        send(&mut s, a);
        std::thread::sleep(Duration::from_millis(100));
        assert!(gps.fix().is_none());
        send(&mut s, b);
        assert!(until(Duration::from_secs(1), || has_fix_at(&gps, HERE)));
        assert_eq!(gps.fix().unwrap().track, Some(45.0));
    }

    /// A receiver slower than a walk (1 m/s).
    /// Its track is noise and isn't kept.
    #[test]
    fn slow_track_dropped() {
        let (_d, gps, mut s) = connected();
        send(&mut s, &tpv(3, HERE, 0.5, 123.0));
        assert!(until(Duration::from_secs(1), || has_fix_at(&gps, HERE)));
        assert_eq!(gps.fix().unwrap().track, None);
        assert_eq!(gps.fix().unwrap().speed, 0.5);
    }
}

mod position {
    use super::*;

    /// Metres north and east of `a` that `b` is.
    fn offset(a: [f64; 2], b: [f64; 2]) -> (f64, f64) {
        let north = (b[1] - a[1]) * 110_574.0;
        let east = (b[0] - a[0]) * 111_320.0 * a[1].to_radians().cos();
        (north, east)
    }

    /// A fix moving north at 20 m/s, half a second old.
    /// The vehicle is carried on along its track by how long it's been.
    #[test]
    fn carried_on_along_the_track() {
        let (_d, mut gps, mut s) = connected();
        send(&mut s, &tpv(3, HERE, 20.0, 0.0));
        assert!(until(Duration::from_secs(1), || gps.fix().is_some()));
        std::thread::sleep(Duration::from_millis(500));
        let before = gps.fix().unwrap().at.elapsed().as_secs_f64();
        let (at, heading) = gps.vehicle(0.0).unwrap();
        let after = gps.fix().unwrap().at.elapsed().as_secs_f64();
        let (north, east) = offset(HERE, at);
        assert!(north >= 20.0 * before - 0.05 && north <= 20.0 * after + 0.05, "{north} m north after {before}–{after} s");
        assert!(east.abs() < 0.01);
        assert_eq!(heading, 0.0);
    }

    /// A fix more than two seconds old.
    /// It's carried on no further than two seconds' worth.
    #[test]
    fn carried_on_at_most_two_seconds() {
        let (_d, mut gps, mut s) = connected();
        send(&mut s, &tpv(3, HERE, 10.0, 90.0));
        assert!(until(Duration::from_secs(1), || gps.fix().is_some()));
        std::thread::sleep(Duration::from_millis(2300));
        let (at, _) = gps.vehicle(0.0).unwrap();
        let (north, east) = offset(HERE, at);
        assert!((east - 20.0).abs() < 0.05, "{east} m east");
        assert!(north.abs() < 0.01);
    }

    /// A fix with no track (too slow).
    /// The vehicle stays where the fix is.
    #[test]
    fn no_track_stays_put() {
        let (_d, mut gps, mut s) = connected();
        send(&mut s, &tpv(3, HERE, 0.8, 90.0));
        assert!(until(Duration::from_secs(1), || gps.fix().is_some()));
        std::thread::sleep(Duration::from_millis(300));
        let (at, heading) = gps.vehicle(0.0).unwrap();
        assert_eq!(at, HERE);
        assert_eq!(heading, 0.0, "nothing known yet");
    }

    /// A new fix ten metres on from the vehicle shown.
    /// The vehicle eases there over a third of a second, not jumping.
    #[test]
    fn eases_to_a_new_fix() {
        let (_d, mut gps, mut s) = connected();
        send(&mut s, &tpv(3, HERE, 0.0, 0.0));
        assert!(until(Duration::from_secs(1), || has_fix_at(&gps, HERE)));
        assert_eq!(gps.vehicle(0.0).unwrap().0, HERE);
        let there = [HERE[0] + 10.0 / (111_320.0 * HERE[1].to_radians().cos()), HERE[1]];
        send(&mut s, &tpv(3, there, 0.0, 0.0));
        assert!(until(Duration::from_secs(1), || has_fix_at(&gps, there)));
        let (at, _) = gps.vehicle(0.1).unwrap();
        let (_, east) = offset(HERE, at);
        let k = 1.0 - (-0.1f64 / 0.3).exp();
        assert!((east - 10.0 * k).abs() < 0.05, "{east} m of 10 after 0.1 s");
        for _ in 0..60 {
            gps.vehicle(0.05);
        }
        let (_, east) = offset(HERE, gps.vehicle(0.05).unwrap().0);
        assert!((east - 10.0).abs() < 0.01, "arrived: {east}");
    }

    /// A new fix a kilometre from the vehicle shown.
    /// It's a jump (or a first fix after a gap): the vehicle goes straight there.
    #[test]
    fn jumps_straight() {
        let (_d, mut gps, mut s) = connected();
        send(&mut s, &tpv(3, HERE, 0.0, 0.0));
        assert!(until(Duration::from_secs(1), || has_fix_at(&gps, HERE)));
        gps.vehicle(0.0);
        let far = [HERE[0], HERE[1] + 0.01];
        send(&mut s, &tpv(3, far, 0.0, 0.0));
        assert!(until(Duration::from_secs(1), || has_fix_at(&gps, far)));
        assert_eq!(gps.vehicle(0.016).unwrap().0, far);
    }

    /// The track swinging from 350° to 10°.
    /// The heading shown turns the short way, through north.
    #[test]
    fn heading_turns_the_short_way() {
        let (_d, mut gps, mut s) = connected();
        send(&mut s, &tpv(3, HERE, 5.0, 350.0));
        assert!(until(Duration::from_secs(1), || gps.fix().is_some_and(|f| f.track == Some(350.0))));
        assert_eq!(gps.vehicle(0.0).unwrap().1, 350.0);
        send(&mut s, &tpv(3, HERE, 5.0, 10.0));
        assert!(until(Duration::from_secs(1), || gps.fix().is_some_and(|f| f.track == Some(10.0))));
        let h = gps.vehicle(0.1).unwrap().1;
        let k = 1.0 - (-0.1f64 / 0.3).exp();
        assert!((h - (350.0 + 20.0 * k)).abs() < 0.01, "heading {h}");
    }

    /// No report for five seconds.
    /// The fix is lost: no position, and no vehicle.
    #[test]
    fn stale_after_five_seconds() {
        let (_d, mut gps, mut s) = connected();
        send(&mut s, &tpv(3, HERE, 10.0, 0.0));
        assert!(until(Duration::from_secs(1), || gps.fix().is_some()));
        std::thread::sleep(Duration::from_millis(4700));
        assert!(gps.fix().is_some(), "not yet stale");
        std::thread::sleep(Duration::from_millis(500));
        assert!(gps.fix().is_none());
        assert!(gps.vehicle(0.1).is_none());
    }
}

mod connection {
    use super::*;

    /// gpsd closing the connection.
    /// The client says it's disconnected, comes back within a few seconds, and takes fixes again.
    #[test]
    fn reconnects_after_a_drop() {
        let (d, gps, s) = connected();
        drop(s);
        assert!(until(Duration::from_secs(1), || !gps.connected()));
        let (mut s, first) = d.client(Duration::from_secs(4));
        assert!(first.starts_with("?WATCH="));
        assert!(until(Duration::from_secs(1), || gps.connected()));
        send(&mut s, &tpv(3, HERE, 0.0, 0.0));
        assert!(until(Duration::from_secs(1), || has_fix_at(&gps, HERE)));
    }

    /// No gpsd when the client starts; one comes up on that port later.
    /// Not connected and no fix meanwhile; connected within a few seconds of it starting.
    #[test]
    fn waits_for_gpsd() {
        let port = TcpListener::bind("127.0.0.1:0").unwrap().local_addr().unwrap().port();
        let addr = format!("127.0.0.1:{port}");
        let gps = Gps::start(addr.clone());
        std::thread::sleep(Duration::from_millis(300));
        assert!(!gps.connected());
        assert!(gps.fix().is_none());
        let d = Gpsd::on(TcpListener::bind(&addr).unwrap());
        let (_s, _) = d.client(Duration::from_secs(4));
        assert!(until(Duration::from_secs(1), || gps.connected()));
    }

    /// A fix, then gpsd gone.
    /// The last fix is kept until it's stale, so a dropped connection isn't a lost position.
    #[test]
    fn fix_outlives_a_drop() {
        let (_d, gps, mut s) = connected();
        send(&mut s, &tpv(3, HERE, 0.0, 0.0));
        assert!(until(Duration::from_secs(1), || has_fix_at(&gps, HERE)));
        drop(s);
        assert!(until(Duration::from_secs(1), || !gps.connected()));
        assert!(has_fix_at(&gps, HERE));
    }
}

/// A road east 300 m, a to c, with a side street at b.
fn road() -> Fixture {
    let mut m = Map::grid(
        25.0,
        "
        a-----b-----c
              |
              d
        ",
    );
    m.way("abc", &[("highway", "residential"), ("name", "Elm Street")]);
    m.way("bd", &[("highway", "residential"), ("name", "Oak Street")]);
    Fixture::build(&m)
}

/// Report fixes along `from` → `to` at `speed` m/s, ten a second, for
/// `seconds`; then stop.
fn report_along(mut s: TcpStream, from: [f64; 2], to: [f64; 2], speed: f64, seconds: f64) -> std::thread::JoinHandle<TcpStream> {
    std::thread::spawn(move || {
        let (len, h) = (meters(from, to), heading(from, to));
        let t = Instant::now();
        while t.elapsed().as_secs_f64() < seconds {
            let k = (t.elapsed().as_secs_f64() * speed / len).min(1.0);
            let at = [from[0] + (to[0] - from[0]) * k, from[1] + (to[1] - from[1]) * k];
            if s.write_all(tpv(3, at, if k < 1.0 { speed } else { 0.0 }, h).as_bytes()).is_err() {
                break;
            }
            std::thread::sleep(Duration::from_millis(100));
        }
        s
    })
}

/// Frames on real time, the GPS's vehicle as the fix, for `seconds`.
fn follow(sim: &mut Sim, gps: &mut Gps, seconds: f64, mut each: impl FnMut(&Sim)) {
    let t = Instant::now();
    let mut last = Instant::now();
    while t.elapsed().as_secs_f64() < seconds {
        std::thread::sleep(Duration::from_millis(16));
        let dt = last.elapsed().as_secs_f64();
        last = Instant::now();
        sim.gps = gps.vehicle(dt);
        sim.step(dt);
        each(sim);
    }
}

mod following {
    use super::*;

    /// A trip driven with the position from gpsd.
    /// Progress only grows, the view keeps on the vehicle, and the trip arrives.
    #[test]
    fn trip_followed_to_its_end() {
        let f = road();
        let (a, c) = (f.map.ll('a'), f.map.ll('c'));
        let d = Gpsd::start();
        let mut gps = Gps::start(d.addr.clone());
        let (s, _) = d.client(Duration::from_secs(3));
        let mut sim = Sim::new(&f, a);
        assert!(sim.nav_mut().plan(a, Some(90.0), c));
        assert!((sim.nav().route.as_ref().unwrap().route.meters - meters(a, c)).abs() < 15.0);
        sim.app.following = true;
        let feeder = report_along(s, a, c, 120.0, 3.5);
        let mut last = 0.0;
        follow(&mut sim, &mut gps, 3.5, |sim| {
            if let (Some(p), Some((at, _))) = (sim.nav().route.as_ref(), sim.gps) {
                assert!(p.progress >= last - 30.0, "progress went back: {last} → {}", p.progress);
                last = p.progress;
                assert!(sim.off_follow(at) < 1.0, "the view keeps on the vehicle");
            }
        });
        drop(feeder.join());
        let p = sim.nav().route.as_ref().expect("still the trip");
        assert!(p.arrived(), "{} m left", p.meters_left());
        assert!(sim.sees("Arriving"), "{:?}", sim.lines());
    }

    /// A destination asked for before the first fix.
    /// The trip is planned from where the first fix puts the vehicle.
    #[test]
    fn planned_from_the_first_fix() {
        let f = road();
        let (a, b, c) = (f.map.ll('a'), f.map.ll('b'), f.map.ll('c'));
        let d = Gpsd::start();
        let mut gps = Gps::start(d.addr.clone());
        let (mut s, _) = d.client(Duration::from_secs(3));
        let mut sim = Sim::new(&f, a);
        sim.app.pending_to = Some(Destination::At(c));
        follow(&mut sim, &mut gps, 0.2, |_| {});
        assert!(sim.nav().route.is_none(), "no fix, no trip");
        send(&mut s, &tpv(3, b, 0.0, 90.0));
        follow(&mut sim, &mut gps, 0.3, |_| {});
        let p = sim.nav().route.as_ref().expect("a trip from the fix");
        assert!((p.route.meters - meters(b, c)).abs() < 15.0, "{} m from b", p.route.meters);
        assert!(sim.app.pending_to.is_none());
    }

    /// A trip between two points on one stretch of road (no junction between).
    /// It's the length of road between them, and isn't arrived at from the start.
    #[test]
    fn trip_along_one_stretch() {
        let f = road();
        let (from, to) = (f.map.between('a', 'b', 0.2), f.map.between('a', 'b', 0.9));
        let d = Gpsd::start();
        let mut gps = Gps::start(d.addr.clone());
        let (mut s, _) = d.client(Duration::from_secs(3));
        let mut sim = Sim::new(&f, from);
        sim.app.pending_to = Some(Destination::At(to));
        send(&mut s, &tpv(3, from, 0.0, 90.0));
        follow(&mut sim, &mut gps, 0.3, |_| {});
        let p = sim.nav().route.as_ref().expect("a trip");
        assert!((p.route.meters - meters(from, to)).abs() < 5.0, "{} m of {:.0}", p.route.meters, meters(from, to));
        assert!(!p.arrived());
    }

    /// The fix lost part-way (gpsd stops reporting).
    /// The trip keeps where it had got to: no replanning from the view's centre.
    #[test]
    fn lost_fix_holds_the_trip() {
        let f = road();
        let (a, b, c) = (f.map.ll('a'), f.map.ll('b'), f.map.ll('c'));
        let d = Gpsd::start();
        let mut gps = Gps::start(d.addr.clone());
        let (mut s, _) = d.client(Duration::from_secs(3));
        let mut sim = Sim::new(&f, a);
        assert!(sim.nav_mut().plan(a, Some(90.0), c));
        send(&mut s, &tpv(3, b, 0.0, 90.0));
        follow(&mut sim, &mut gps, 0.3, |_| {});
        let held = sim.nav().route.as_ref().unwrap().progress;
        assert!((held - meters(a, b)).abs() < 15.0, "at b: {held}");
        // The view moved far off, as by hand, while the fix goes stale.
        sim.app.camera.set_lon_lat([a[0] - 0.05, a[1]]);
        follow(&mut sim, &mut gps, 5.4, |_| {});
        assert!(sim.gps.is_none(), "the fix went stale");
        let p = sim.nav().route.as_ref().expect("the trip kept");
        assert_eq!(p.progress, held);
        assert!((p.route.meters - meters(a, c)).abs() < 15.0, "not replanned");
    }
}

/// The driven car's NMEA fed to a real gpsd over TCP, as a receiver's
/// network output is, and its position read back from gpsd as from any
/// receiver. Skipped where gpsd isn't installed.
mod through_gpsd {
    use super::*;
    use annaiki::nmea::Feed;
    use std::process::{Child, Command, Stdio};

    /// gpsd reading `source`, serving clients on a port of its own.
    struct Daemon {
        child: Child,
        addr: String,
    }

    impl Daemon {
        fn start(source: &str) -> Option<Daemon> {
            let port = TcpListener::bind("127.0.0.1:0").ok()?.local_addr().ok()?.port();
            let child = Command::new("gpsd").args(["-N", "-n", "-b", "-S", &port.to_string(), source]).stdout(Stdio::null()).stderr(Stdio::null()).spawn().ok()?;
            Some(Daemon { child, addr: format!("127.0.0.1:{port}") })
        }
    }

    impl Drop for Daemon {
        fn drop(&mut self) {
            let _ = self.child.kill();
            let _ = self.child.wait();
        }
    }

    /// The car driven from `a`, its sentences served to gpsd, the view
    /// following gpsd's reports.
    /// gpsd has a fix within a few seconds; what it reports stays within
    /// a few metres of the car, at its speed.
    #[test]
    fn the_cars_fix_comes_back() {
        let f = road();
        let (a, c) = (f.map.ll('a'), f.map.ll('c'));
        let feed = Feed::serve("127.0.0.1:0").unwrap();
        let Some(daemon) = Daemon::start(&format!("tcp://{}", feed.addr.unwrap())) else { return };
        let mut gps = Gps::start(daemon.addr.clone());
        let mut sim = Sim::new(&f, a);
        assert!(sim.nav_mut().plan(a, Some(90.0), c));
        sim.app.nmea.push(feed);
        sim.app.fix_from_service = true;
        sim.app.drive_from(0.0);
        let (mut first, mut worst, mut speed, mut seen) = (None, 0.0f64, 0.0f64, 0);
        follow(&mut sim, &mut gps, 8.0, |sim| {
            let (Some(d), Some((at, _))) = (sim.app.drive.as_ref(), sim.gps) else { return };
            first.get_or_insert(sim.t);
            seen += 1;
            if sim.t > first.unwrap() + 1.0 {
                worst = worst.max(meters(at, d.position().0));
                speed = speed.max(d.speed);
            }
        });
        assert!(first.is_some_and(|t| t < 4.0), "a fix from gpsd: {first:?}");
        let fix = gps.fix().expect("still a fix");
        assert!(seen > 100 && worst < 6.0, "{worst:.1} m from the car, {seen} frames");
        assert!(speed > 5.0 && (fix.speed - sim.app.drive.as_ref().unwrap().speed).abs() < 1.5, "{} m/s reported", fix.speed);
    }
}
