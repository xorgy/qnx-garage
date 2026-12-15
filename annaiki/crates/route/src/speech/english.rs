//! English, as American navigation says it, and as British: "towards",
//! "at the traffic lights", "the M40", motorway exits by junction.

use super::{Act, Amount, Lanes, Road, Say, Voice, capitalized, compass};
use crate::guidance::{Direction, Kind, route_name_in};
use annaiki_format::signs::{Route as Shield, *};

/// Whether the voice speaks Britain's English (and the Commonwealth's)
/// rather than America's.
fn british(v: &Voice) -> bool {
    !matches!(v.country.as_str(), "" | "US" | "CA" | "PH" | "PR")
}

/// Whether a place calls its roads' numbers "the M40", "the A1".
fn says_the(place: &str) -> bool {
    matches!(annaiki_format::conventions::country(place), "GB" | "IE" | "IM" | "JE" | "GG" | "AU" | "NZ" | "ZA")
}

fn amount(a: Amount) -> String {
    match a {
        Amount::Feet(n) => format!("{n} feet"),
        Amount::Yards(n) => format!("{n} yards"),
        Amount::Miles(q) => match q {
            1 => "a quarter mile".into(),
            2 => "half a mile".into(),
            3 => "three quarters of a mile".into(),
            4 => "1 mile".into(),
            q if q % 4 == 0 => format!("{} miles", q / 4),
            q => format!("{} and a half miles", q / 4),
        },
        Amount::Meters(n) => format!("{n} meters"),
        Amount::Km(h) => match h {
            1 => "half a kilometer".into(),
            2 => "1 kilometer".into(),
            h if h % 2 == 0 => format!("{} kilometers", h / 2),
            h => format!("{} and a half kilometers", h / 2),
        },
    }
}

/// British spelling of a distance: "metres".
fn spelled(v: &Voice, s: String) -> String {
    if british(v) { s.replace("meter", "metre") } else { s }
}

/// A name as it's said, its signs' abbreviations spelled out: "N
/// Territorial Rd" is "North Territorial Road".
pub(super) fn spoken_name(name: &str) -> String {
    let words: Vec<&str> = name.split_whitespace().collect();
    let n = words.len();
    words
        .iter()
        .enumerate()
        .map(|(i, w)| {
            let bare = w.trim_end_matches('.');
            let last = i == n - 1 && n > 1;
            let first = i == 0 && n > 1;
            let full = match bare {
                "St" if last => "Street",
                "St" if first => "Saint",
                "Rd" if last => "Road",
                "Ave" | "Av" if last => "Avenue",
                "Blvd" if last => "Boulevard",
                "Dr" if last => "Drive",
                "Hwy" => "Highway",
                "Pkwy" => "Parkway",
                "Expy" => "Expressway",
                "Fwy" => "Freeway",
                "Ln" if last => "Lane",
                "Ct" if last => "Court",
                "Pl" if last => "Place",
                "Cir" if last => "Circle",
                "Ter" if last => "Terrace",
                "Trl" if last => "Trail",
                "Sq" if last => "Square",
                "Ctr" => "Center",
                "Hts" => "Heights",
                "Twp" => "Township",
                "Jct" => "Junction",
                "Intl" => "International",
                "Natl" => "National",
                "Mt" if !last => "Mount",
                "JCT" if last => "Junction",
                "IC" if last => "Interchange",
                "Ft" if !last => "Fort",
                "N" if first || last => "North",
                "S" if first || last => "South",
                "E" if first || last => "East",
                "W" if first || last => "West",
                "NE" if last => "Northeast",
                "NW" if last => "Northwest",
                "SE" if last => "Southeast",
                "SW" if last => "Southwest",
                "&" => "and",
                _ => return w.to_string(),
            };
            full.to_owned()
        })
        .collect::<Vec<_>>()
        .join(" ")
}

/// A route as it's said where `place` is: "I 96", "U.S. 127 South", "M 21",
/// "the M40".
pub(super) fn route(r: &Shield, direction: u8, place: &str) -> String {
    let way = match direction {
        b'N' => " North",
        b'S' => " South",
        b'E' => " East",
        b'W' => " West",
        _ => "",
    };
    let n = &r.number;
    let name = match r.kind {
        SHIELD_QC_AUTOROUTE => format!("Autoroute {n}"),
        SHIELD_JP_NATIONAL => format!("National Route {n}"),
        SHIELD_JP_PREFECTURAL => format!("Prefectural Route {n}"),
        SHIELD_JP_EXPRESSWAY | SHIELD_JP_CREST => format!("Route {n}"),
        SHIELD_COUNTRY if says_the(place) => format!("the {}", super::designation(r)),
        SHIELD_COUNTRY => super::designation(r),
        SHIELD_NAMED => n.clone(),
        _ => {
            let plain = Shield { direction: 0, ..r.clone() };
            route_name_in(&plain, place).replace("I-", "I ").replace("US ", "U.S. ").replace("M-", "M ").replace("K-", "K ")
        }
    };
    format!("{name}{way}")
}

pub(super) fn road(r: &Road, place: &str) -> String {
    match r {
        Road::Named(n) => spoken_name(n),
        Road::Route(r, d) => route(r, *d, place),
    }
}

fn ordinal(n: u8) -> String {
    let words = ["first", "second", "third", "fourth", "fifth", "sixth", "seventh", "eighth", "ninth", "tenth"];
    words.get(n.wrapping_sub(1) as usize).map_or(format!("number {n}"), |w| w.to_string())
}

fn side(left: bool) -> &'static str {
    if left { "left" } else { "right" }
}

/// An exit's number as it's said: "148 A and B".
fn exit_number(n: &str) -> String {
    let mut out = String::new();
    let mut prev: Option<char> = None;
    for c in n.chars() {
        if c == '-' || c == '/' {
            out.push_str(" and ");
        } else {
            if prev.is_some_and(|p| p.is_ascii_digit() != c.is_ascii_digit() && p != ' ' && p != '-' && c != ' ') {
                out.push(' ');
            }
            out.push(c);
        }
        prev = Some(c);
    }
    out.replace("  ", " ")
}

/// What a step has done, as a clause: "turn right onto Main Street";
/// `soon` where it's yet to come (an arrival's "will be").
fn clause(v: &Voice, a: &Act, soon: bool) -> String {
    let gb = british(v);
    let toward_word = if gb { "towards" } else { "toward" };
    let toward = if a.toward.is_empty() { String::new() } else { format!(" {toward_word} {}", a.toward.iter().map(|t| spoken_name(t)).collect::<Vec<_>>().join(" and ")) };
    let onto = a.road.as_ref().map_or(String::new(), |r| format!(" onto {}", road(r, &a.place)));
    let light = match (a.light, gb) {
        (0, _) => String::new(),
        (1, false) => " at the light".into(),
        (n, false) => format!(" at the {} light", ordinal(n)),
        (1, true) => " at the traffic lights".into(),
        (n, true) => format!(" at the {} set of traffic lights", ordinal(n)),
    };
    let routes = || a.routes.iter().map(|(r, d)| route(r, *d, &a.place)).collect::<Vec<_>>().join(" and ");
    match a.kind {
        Kind::Depart => {
            let way = ["north", "northeast", "east", "southeast", "south", "southwest", "west", "northwest"][compass(a.heading)];
            match &a.road {
                Some(r) => format!("head {way} on {}", road(r, &a.place)),
                None => format!("head {way}"),
            }
        }
        Kind::Turn(d) => {
            let how = match d {
                Direction::SlightLeft | Direction::SlightRight => "bear",
                Direction::SharpLeft | Direction::SharpRight => "make a sharp",
                Direction::Straight => return format!("continue straight{light}{onto}{toward}"),
                Direction::UTurn => return format!("make a U-turn{light}"),
                _ => "turn",
            };
            let left = matches!(d, Direction::SlightLeft | Direction::Left | Direction::SharpLeft);
            format!("{how} {}{light}{onto}{toward}", side(left))
        }
        Kind::Continue if a.stays => format!("continue straight to stay on {}", a.road.as_ref().map_or(String::new(), |r| road(r, &a.place))),
        Kind::Continue => format!("continue straight{onto}{toward}"),
        Kind::Keep(left) if a.stays && a.road.is_some() => format!("keep {} to stay on {}", side(left), a.road.as_ref().map_or(String::new(), |r| road(r, &a.place))),
        Kind::Keep(left) if a.freeway && !a.routes.is_empty() => format!("keep {} for {}{toward}", side(left), routes()),
        Kind::Keep(left) => format!("keep {}{onto}{toward}", side(left)),
        Kind::Exit(left) => {
            let country = annaiki_format::conventions::country(&a.place);
            let unusual = left != a.drives_left;
            let on_side = if unusual { format!(" on the {}", side(left)) } else { String::new() };
            let to = if a.routes.is_empty() { String::new() } else { format!(" for {}", routes()) };
            if matches!(country, "GB" | "IE") && !a.exit.is_empty() {
                format!("at junction {}, take the exit{on_side}{to}{toward}", exit_number(&a.exit))
            } else if a.exit.is_empty() {
                format!("take the exit{on_side}{to}{toward}")
            } else {
                format!("take exit {}{on_side}{to}{toward}", exit_number(&a.exit))
            }
        }
        Kind::Roundabout(n) => format!("at the roundabout, take the {} exit{onto}", ordinal(n)),
        Kind::UTurn => format!("make a U-turn{light}"),
        Kind::Ferry => format!("take the ferry{onto}"),
        Kind::Arrive(side_of) => match (side_of, soon) {
            (Some(l), true) => format!("your destination will be on the {}", side(l)),
            (None, true) => "you'll arrive at your destination".into(),
            (Some(l), false) => format!("you have arrived. Your destination is on the {}", side(l)),
            (None, false) => "you have arrived at your destination".into(),
        },
    }
}

fn lanes(l: Lanes) -> String {
    match l {
        Lanes::Left(1) => "use the left lane".into(),
        Lanes::Right(1) => "use the right lane".into(),
        Lanes::Left(n) => format!("use the left {n} lanes"),
        Lanes::Right(n) => format!("use the right {n} lanes"),
    }
}

pub fn say(v: &Voice, s: &Say) -> String {
    let sentence = |s: String| format!("{}.", capitalized(&s));
    match s {
        Say::Start { depart, then, .. } => {
            let then = then.as_ref().map_or(String::new(), |t| format!(", then {}", clause(v, t, true)));
            sentence(format!("{}{then}", clause(v, depart, false)))
        }
        Say::Ahead { at, act, then } => {
            let mut core = clause(v, act, at.is_some() || then.is_some());
            // The lanes, ahead of time: "use the right 2 lanes to take…".
            if at.is_some()
                && let Some(l) = act.lanes
                && !matches!(act.kind, Kind::Arrive(_))
            {
                core = format!("{} to {core}", lanes(l));
            }
            let then = then.as_ref().map_or(String::new(), |t| format!(", then {}", clause(v, t, true)));
            match at {
                Some(a) => sentence(format!("in {}, {core}{then}", spelled(v, amount(*a)))),
                None => sentence(format!("{core}{then}")),
            }
        }
        Say::Follow { road: r, far, place } => {
            let far = spelled(v, amount(*far));
            match r {
                Some(r) => sentence(format!("continue on {} for {far}", road(r, place))),
                None => sentence(format!("continue for {far}")),
            }
        }
        Say::Toll { at } => sentence(format!("in {}, there's a toll booth", spelled(v, amount(*at)))),
        Say::Rerouted => "Rerouting.".into(),
    }
}
