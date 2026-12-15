//! Opening hours as OSM writes them (`opening_hours`), read for the common
//! forms: whether a place is open at a time, and until when, or when it
//! next opens. "24/7"; rules of days and times ("Mo-Fr 08:00-17:00; Sa
//! 09:00-14:00", "Mo,We 10:00-12:00,13:00-18:00", "08:00-15:00" every day,
//! "Su off"), later rules overriding earlier ones for their days. Anything
//! else (public holidays, months, sunrise) isn't guessed at.

/// Minutes from the start of a day, by weekday (0 Monday): the spans open.
type Week = [Vec<(u32, u32)>; 7];

fn day(s: &str) -> Option<usize> {
    ["mo", "tu", "we", "th", "fr", "sa", "su"].iter().position(|d| s.eq_ignore_ascii_case(d))
}

fn time(s: &str) -> Option<u32> {
    let (h, m) = s.trim().split_once(':')?;
    let (h, m): (u32, u32) = (h.parse().ok()?, m.parse().ok()?);
    (h <= 48 && m < 60).then_some(h * 60 + m)
}

/// The week a value describes, if it's of a form understood.
pub fn parse(value: &str) -> Option<Week> {
    let mut week: Week = Default::default();
    let v = value.trim();
    if v == "24/7" {
        for d in &mut week {
            d.push((0, 1440));
        }
        return Some(week);
    }
    for rule in v.split(';').map(str::trim).filter(|r| !r.is_empty()) {
        // Days first, if given, then times or "off".
        let (days, times) = match rule.split_once(' ') {
            Some((d, t)) if d.chars().next().is_some_and(char::is_alphabetic) => (Some(d), t.trim()),
            _ if rule.chars().next().is_some_and(char::is_alphabetic) && !rule.contains(':') => (Some(rule), "off"),
            _ => (None, rule),
        };
        let mut which = [false; 7];
        match days {
            None => which = [true; 7],
            Some(d) => {
                for part in d.split(',') {
                    match part.split_once('-') {
                        Some((a, b)) => {
                            let (a, b) = (day(a)?, day(b)?);
                            let mut i = a;
                            loop {
                                which[i] = true;
                                if i == b {
                                    break;
                                }
                                i = (i + 1) % 7;
                            }
                        }
                        None => which[day(part)?] = true,
                    }
                }
            }
        }
        let mut spans = Vec::new();
        if !matches!(times, "off" | "closed") {
            for t in times.split(',') {
                let (a, b) = t.split_once('-')?;
                let (a, b) = (time(a)?, time(b.trim_end_matches('+'))?);
                spans.push((a, if b <= a { b + 1440 } else { b }));
            }
        }
        for (d, on) in which.iter().enumerate() {
            if *on {
                week[d] = spans.clone();
            }
        }
    }
    Some(week)
}

/// Open or closed at a time, and the next change: (open, minutes from
/// then until it changes), within a week.
pub fn state(week: &Week, weekday: usize, minute: u32) -> (bool, Option<u32>) {
    let now = (weekday * 1440) as u32 + minute;
    // Spans as minutes of the week, wrapping, yesterday's past midnight too.
    let mut spans: Vec<(u32, u32)> = Vec::new();
    for (d, day) in week.iter().enumerate() {
        for &(a, b) in day {
            let base = (d * 1440) as u32;
            spans.push((base + a, base + b));
            spans.push((base + a + 7 * 1440, base + b + 7 * 1440));
        }
    }
    // Spans that meet are one: open till midnight and from midnight is open.
    spans.sort_unstable();
    let mut merged: Vec<(u32, u32)> = Vec::new();
    for s in spans {
        match merged.last_mut() {
            Some(m) if s.0 <= m.1 => m.1 = m.1.max(s.1),
            _ => merged.push(s),
        }
    }
    let spans = merged;
    let now2 = now + 7 * 1440;
    let open_at = |t: u32| spans.iter().find(|s| s.0 <= t && t < s.1);
    if let Some(s) = open_at(now).or_else(|| open_at(now2)) {
        let end = if s.0 <= now { s.1 - now } else { s.1 - now2 };
        // Open round the clock: no change to tell.
        return (true, (end < 7 * 1440).then_some(end));
    }
    let next = spans.iter().filter(|s| s.0 > now).map(|s| s.0 - now).min();
    (false, next)
}

/// What the card says: "Open 24 hours", "Open · until 5:00 PM", "Closed ·
/// opens 8:00 AM", "Closed · opens Mon 9:00 AM"; and whether open.
pub fn describe(value: &str, twelve_hour: bool) -> Option<(String, bool)> {
    let week = parse(value)?;
    if week.iter().all(|d| d.is_empty()) {
        return None;
    }
    let (weekday, minute) = local_now();
    let (open, change) = state(&week, weekday, minute);
    let clock = |m: u32| {
        let at = minute + m;
        let (d, t) = ((weekday + at as usize / 1440) % 7, at % 1440);
        let (h, mm) = (t / 60, t % 60);
        let s = if twelve_hour {
            format!("{}:{mm:02} {}", if h % 12 == 0 { 12 } else { h % 12 }, if h < 12 { "AM" } else { "PM" })
        } else {
            format!("{h}:{mm:02}")
        };
        if d == weekday { s } else { format!("{} {s}", ["Mon", "Tue", "Wed", "Thu", "Fri", "Sat", "Sun"][d]) }
    };
    Some(match (open, change) {
        (true, None) => ("Open 24 hours".into(), true),
        (true, Some(m)) => (format!("Open · until {}", clock(m)), true),
        (false, Some(m)) => (format!("Closed · opens {}", clock(m)), false),
        (false, None) => ("Closed".into(), false),
    })
}

/// The local weekday (0 Monday) and minute of the day.
fn local_now() -> (usize, u32) {
    let now = std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).map_or(0, |d| d.as_secs() as i64) as libc::time_t;
    let mut tm: libc::tm = unsafe { std::mem::zeroed() };
    unsafe { libc::localtime_r(&now, &mut tm) };
    (((tm.tm_wday + 6) % 7) as usize, (tm.tm_hour * 60 + tm.tm_min) as u32)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn reads() {
        let w = parse("Mo-Fr 08:00-17:00; Sa 09:00-14:00; Su off").unwrap();
        assert_eq!(state(&w, 0, 9 * 60), (true, Some(8 * 60)));
        assert_eq!(state(&w, 0, 7 * 60), (false, Some(60)));
        // Saturday evening: opens Monday 8:00.
        assert_eq!(state(&w, 5, 20 * 60), (false, Some(4 * 60 + 24 * 60 + 8 * 60)));
        let all = parse("24/7").unwrap();
        assert_eq!(state(&all, 3, 100), (true, None));
        // Every day, and past midnight.
        let late = parse("18:00-02:00").unwrap();
        assert_eq!(state(&late, 2, 60), (true, Some(60)));
        assert_eq!(state(&late, 2, 17 * 60), (false, Some(60)));
        // Split times, and a later rule over an earlier one's day.
        let split = parse("Mo-Sa 10:00-12:00,13:00-18:00; We off").unwrap();
        assert_eq!(state(&split, 0, 12 * 60 + 30), (false, Some(30)));
        assert!(split[2].is_empty());
        assert!(parse("Mo-Fr 08:00-17:00; PH off").is_none(), "public holidays aren't read");
    }
}
