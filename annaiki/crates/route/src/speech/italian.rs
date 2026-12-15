//! Italian, as navigation says it: "Tra 300 metri, svolta a destra in via
//! Roma", "al semaforo", "poi", "sulla A1", "in direzione Milano".

use super::{Act, Amount, Lanes, Road, Say, Voice, capitalized, compass};
use crate::guidance::{Direction, Kind};

fn amount(a: Amount) -> String {
    match a {
        Amount::Feet(n) => format!("{n} piedi"),
        Amount::Yards(n) => format!("{n} iarde"),
        Amount::Miles(1) => "un quarto di miglio".into(),
        Amount::Miles(2) => "mezzo miglio".into(),
        Amount::Miles(3) => "tre quarti di miglio".into(),
        Amount::Miles(4) => "un miglio".into(),
        Amount::Miles(6) => "un miglio e mezzo".into(),
        Amount::Miles(q) if q % 4 == 0 => format!("{} miglia", q / 4),
        Amount::Miles(q) => format!("{} miglia e mezzo", q / 4),
        Amount::Meters(n) => format!("{n} metri"),
        Amount::Km(1) => "500 metri".into(),
        Amount::Km(2) => "un chilometro".into(),
        Amount::Km(3) => "un chilometro e mezzo".into(),
        Amount::Km(h) if h % 2 == 0 => format!("{} chilometri", h / 2),
        Amount::Km(h) => format!("{} chilometri e mezzo", h / 2),
    }
}

/// The type word a name starts with, if it's one said after "in": via,
/// viale, corso, piazza…
fn typed(n: &str) -> Option<(String, &str)> {
    let (first, rest) = n.split_once(' ')?;
    let lower = first.to_lowercase();
    const TYPES: [&str; 17] = ["via", "viale", "corso", "piazza", "piazzale", "largo", "vicolo", "lungotevere", "lungomare", "lungarno", "borgo", "galleria", "salita", "circonvallazione", "strada", "contrada", "rampa"];
    TYPES.contains(&lower.as_str()).then_some((lower, rest))
}

/// Into a road: "in via Roma", "sulla A1".
fn into(r: &Road) -> String {
    match r {
        Road::Route(r, _) => format!("sulla {}", super::designation(r)),
        Road::Named(n) => typed(n).map_or(format!("su {n}"), |(t, rest)| format!("in {t} {rest}")),
    }
}

/// Along a road: "su via Roma", "sulla A1".
fn on(r: &Road) -> String {
    match r {
        Road::Route(r, _) => format!("sulla {}", super::designation(r)),
        Road::Named(n) => typed(n).map_or(format!("su {n}"), |(t, rest)| format!("su {t} {rest}")),
    }
}

fn ordinal(n: u8) -> String {
    let words = ["prima", "seconda", "terza", "quarta", "quinta", "sesta", "settima", "ottava", "nona", "decima"];
    words.get(n.wrapping_sub(1) as usize).map_or(format!("{n}ª"), |w| w.to_string())
}

fn ordinal_m(n: u8) -> String {
    let words = ["primo", "secondo", "terzo", "quarto", "quinto", "sesto", "settimo", "ottavo", "nono", "decimo"];
    words.get(n.wrapping_sub(1) as usize).map_or(format!("{n}º"), |w| w.to_string())
}

fn side(left: bool) -> &'static str {
    if left { "a sinistra" } else { "a destra" }
}

fn clause(a: &Act, soon: bool) -> String {
    let toward = if a.toward.is_empty() { String::new() } else { format!(" in direzione {}", a.toward.join(" e ")) };
    let onto = a.road.as_ref().map_or(String::new(), |r| format!(" {}", into(r)));
    let light = match a.light {
        0 => String::new(),
        1 => "al semaforo, ".into(),
        n => format!("al {} semaforo, ", ordinal_m(n)),
    };
    match a.kind {
        Kind::Depart => {
            let way = ["nord", "nord-est", "est", "sud-est", "sud", "sud-ovest", "ovest", "nord-ovest"][compass(a.heading)];
            let along = a.road.as_ref().map_or(String::new(), |r| format!(" {}", on(r)));
            format!("procedi in direzione {way}{along}")
        }
        Kind::Turn(d) => {
            let left = matches!(d, Direction::SlightLeft | Direction::Left | Direction::SharpLeft);
            let how = match d {
                Direction::Straight => return format!("{light}prosegui dritto{toward}"),
                Direction::UTurn => return format!("{light}fai inversione a U"),
                Direction::SlightLeft | Direction::SlightRight => "leggermente ",
                Direction::SharpLeft | Direction::SharpRight => "decisamente ",
                _ => "",
            };
            format!("{light}svolta {how}{}{onto}{toward}", side(left))
        }
        Kind::Continue if a.stays && a.road.is_some() => format!("prosegui dritto {}", a.road.as_ref().map_or(String::new(), on)),
        Kind::Continue => format!("prosegui dritto{toward}"),
        Kind::Keep(left) if a.stays && a.road.is_some() => format!("mantieni la {} per restare {}", if left { "sinistra" } else { "destra" }, a.road.as_ref().map_or(String::new(), on)),
        Kind::Keep(left) => format!("mantieni la {}{toward}", if left { "sinistra" } else { "destra" }),
        Kind::Exit(left) => {
            let number = if a.exit.is_empty() { String::new() } else { format!(" {}", a.exit) };
            let on_side = if left != a.drives_left { format!(" {}", side(left)) } else { String::new() };
            format!("prendi l'uscita{number}{on_side}{toward}")
        }
        Kind::Roundabout(n) => format!("alla rotonda, prendi la {} uscita{onto}{toward}", ordinal(n)),
        Kind::UTurn => format!("{light}fai inversione a U"),
        Kind::Ferry => "prendi il traghetto".into(),
        Kind::Arrive(s) if soon => {
            let at = s.map_or(String::new(), |l| format!(", sulla {}", if l { "sinistra" } else { "destra" }));
            format!("arriverai a destinazione{at}")
        }
        Kind::Arrive(s) => {
            let at = s.map_or(String::new(), |l| format!(". La destinazione è sulla {}", if l { "sinistra" } else { "destra" }));
            format!("sei arrivato a destinazione{at}")
        }
    }
}

fn lanes(l: Lanes) -> String {
    match l {
        Lanes::Left(1) => "Usa la corsia di sinistra.".into(),
        Lanes::Right(1) => "Usa la corsia di destra.".into(),
        Lanes::Left(2) => "Usa le due corsie di sinistra.".into(),
        Lanes::Right(2) => "Usa le due corsie di destra.".into(),
        Lanes::Left(n) => format!("Usa le {n} corsie di sinistra."),
        Lanes::Right(n) => format!("Usa le {n} corsie di destra."),
    }
}

pub fn say(_v: &Voice, s: &Say) -> String {
    let sentence = |s: String| format!("{}.", capitalized(&s));
    match s {
        Say::Start { depart, then, .. } => {
            let then = then.as_ref().map_or(String::new(), |t| format!(", poi {}", clause(t, true)));
            sentence(format!("{}{then}", clause(depart, false)))
        }
        Say::Ahead { at, act, then } => {
            let then = then.as_ref().map_or(String::new(), |t| format!(", poi {}", clause(t, true)));
            let mut out = match at {
                Some(a) => sentence(format!("tra {}, {}{then}", amount(*a), clause(act, true))),
                None => sentence(format!("{}{then}", clause(act, false))),
            };
            if at.is_some()
                && let Some(l) = act.lanes
            {
                out = format!("{out} {}", lanes(l));
            }
            out
        }
        Say::Follow { road, far, .. } => match road {
            Some(r) => sentence(format!("continua {} per {}", on(r), amount(*far))),
            None => sentence(format!("prosegui dritto per {}", amount(*far))),
        },
        Say::Toll { at } => sentence(format!("tra {}, casello", amount(*at))),
        Say::Rerouted => "Ricalcolo del percorso.".into(),
    }
}
