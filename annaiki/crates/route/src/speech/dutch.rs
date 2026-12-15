//! Dutch, as navigation says it, the distance after the verb ("Sla over
//! 300 meter rechtsaf naar Damrak", "Neem over 2 kilometer afrit 12
//! richting Utrecht"), "daarna" and "bij de verkeerslichten".

use super::{Act, Amount, Lanes, Road, Say, Voice, capitalized, compass};
use crate::guidance::{Direction, Kind};

fn amount(a: Amount) -> String {
    match a {
        Amount::Feet(n) => format!("{n} voet"),
        Amount::Yards(n) => format!("{n} yard"),
        Amount::Miles(1) => "een kwart mijl".into(),
        Amount::Miles(2) => "een halve mijl".into(),
        Amount::Miles(3) => "driekwart mijl".into(),
        Amount::Miles(4) => "een mijl".into(),
        Amount::Miles(6) => "anderhalve mijl".into(),
        Amount::Miles(q) if q % 4 == 0 => format!("{} mijl", q / 4),
        Amount::Miles(q) => format!("{},5 mijl", q / 4),
        Amount::Meters(n) => format!("{n} meter"),
        Amount::Km(1) => "500 meter".into(),
        Amount::Km(2) => "een kilometer".into(),
        Amount::Km(3) => "anderhalve kilometer".into(),
        Amount::Km(5) => "tweeënhalve kilometer".into(),
        Amount::Km(h) => format!("{} kilometer", h / 2),
    }
}

/// Streets by their bare names, routes with "de": "de A2".
fn road(r: &Road) -> String {
    match r {
        Road::Named(n) => n.clone(),
        Road::Route(r, _) => format!("de {}", super::designation(r)),
    }
}

fn ordinal(n: u8) -> String {
    let words = ["eerste", "tweede", "derde", "vierde", "vijfde", "zesde", "zevende", "achtste", "negende", "tiende"];
    words.get(n.wrapping_sub(1) as usize).map_or(format!("{n}e"), |w| w.to_string())
}

/// A step as a verb and the rest, the distance going between: ("Sla",
/// "rechtsaf naar Damrak").
fn clause(a: &Act, soon: bool) -> (String, String) {
    let toward = if a.toward.is_empty() { String::new() } else { format!(", richting {}", a.toward.join(" en ")) };
    let to = a.road.as_ref().map_or(String::new(), |r| format!(" naar {}", road(r)));
    let light = match a.light {
        0 => String::new(),
        1 => "bij de verkeerslichten ".into(),
        n => format!("bij de {} verkeerslichten ", ordinal(n)),
    };
    let side = |left: bool| if left { "links" } else { "rechts" };
    let pair = |v: &str, rest: String| (v.to_owned(), rest);
    match a.kind {
        Kind::Depart => {
            let way = ["noordelijke", "noordoostelijke", "oostelijke", "zuidoostelijke", "zuidelijke", "zuidwestelijke", "westelijke", "noordwestelijke"][compass(a.heading)];
            let on = a.road.as_ref().map_or(String::new(), |r| format!(" op {}", road(r)));
            pair("rijd", format!("in {way} richting{on}"))
        }
        Kind::Turn(d) => {
            let left = matches!(d, Direction::SlightLeft | Direction::Left | Direction::SharpLeft);
            let how = match d {
                Direction::Straight => return pair("ga", format!("{light}rechtdoor{to}{toward}")),
                Direction::UTurn => return pair("keer", format!("{light}om")),
                Direction::SlightLeft | Direction::SlightRight => "schuin ",
                Direction::SharpLeft | Direction::SharpRight => "scherp ",
                _ => "",
            };
            pair("sla", format!("{light}{how}{}af{to}{toward}", side(left)))
        }
        Kind::Continue => pair("ga", format!("rechtdoor{to}{toward}")),
        Kind::Keep(left) if a.stays && a.road.is_some() => pair("houd", format!("{} aan om op {} te blijven", side(left), a.road.as_ref().map_or(String::new(), road))),
        Kind::Keep(left) => pair("houd", format!("{} aan{to}{toward}", side(left))),
        Kind::Exit(left) => {
            let exit = if a.exit.is_empty() { "de afrit".to_owned() } else { format!("afrit {}", a.exit) };
            let on_side = if left != a.drives_left { format!(" aan de {}kant", if left { "linker" } else { "rechter" }) } else { String::new() };
            pair("neem", format!("{exit}{on_side}{toward}"))
        }
        Kind::Roundabout(n) => pair("neem", format!("op de rotonde de {} afslag{to}{toward}", ordinal(n))),
        Kind::UTurn => pair("keer", format!("{light}om")),
        Kind::Ferry => pair("neem", "de veerboot".into()),
        Kind::Arrive(s) if soon => {
            let at = s.map_or(String::new(), |l| format!(", aan de {}kant", if l { "linker" } else { "rechter" }));
            pair("bereikt", format!("u uw bestemming{at}"))
        }
        Kind::Arrive(s) => {
            let at = s.map_or(String::new(), |l| format!(". Die bevindt zich aan de {}kant", if l { "linker" } else { "rechter" }));
            pair("u", format!("hebt uw bestemming bereikt{at}"))
        }
    }
}

/// A step said after another: "daarna rechtsaf", "daarna afrit 12".
fn then(a: &Act) -> String {
    let (verb, rest) = clause(a, true);
    match (a.kind, verb.as_str()) {
        (Kind::Arrive(_), _) => format!("daarna bereikt {rest}"),
        (_, "sla" | "ga" | "neem") => format!("daarna {rest}"),
        (_, "keer") => "daarna omkeren".into(),
        _ => format!("daarna {verb} {rest}"),
    }
}

fn lanes(l: Lanes) -> String {
    match l {
        Lanes::Left(1) => "Gebruik de linkerrijstrook.".into(),
        Lanes::Right(1) => "Gebruik de rechterrijstrook.".into(),
        Lanes::Left(n) => format!("Gebruik de linker {n} rijstroken."),
        Lanes::Right(n) => format!("Gebruik de rechter {n} rijstroken."),
    }
}

pub fn say(_v: &Voice, s: &Say) -> String {
    let sentence = |s: String| format!("{}.", capitalized(&s));
    let joined = |(verb, rest): (String, String)| format!("{verb} {rest}");
    match s {
        Say::Start { depart, then: next, .. } => {
            let next = next.as_ref().map_or(String::new(), |t| format!(", {}", then(t)));
            sentence(format!("{}{next}", joined(clause(depart, false))))
        }
        Say::Ahead { at, act, then: next } => {
            let next = next.as_ref().map_or(String::new(), |t| format!(", {}", then(t)));
            let (verb, rest) = clause(act, at.is_some());
            let mut out = match at {
                Some(a) if matches!(act.kind, Kind::Arrive(_)) => sentence(format!("over {} {verb} {rest}{next}", amount(*a))),
                Some(a) => sentence(format!("{verb} over {} {rest}{next}", amount(*a))),
                None => sentence(format!("{verb} {rest}{next}")),
            };
            if at.is_some()
                && let Some(l) = act.lanes
            {
                out = format!("{out} {}", lanes(l));
            }
            out
        }
        Say::Follow { road: r, far, .. } => match r {
            Some(r) => sentence(format!("volg {} nog {}", road(r), amount(*far))),
            None => sentence(format!("volg de weg nog {}", amount(*far))),
        },
        Say::Toll { at } => sentence(format!("over {} tolpoort", amount(*at))),
        Say::Rerouted => "De route wordt opnieuw berekend.".into(),
    }
}
