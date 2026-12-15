//! German, as navigation says it: infinitives ("In 300 Metern rechts
//! abbiegen"), "Jetzt", "danach", "Bitte wenden", roads with their article
//! ("auf die Hauptstraße", "auf den Ring", "der A 9 folgen").

use super::{Act, Amount, Lanes, Road, Say, Voice, capitalized, compass};
use crate::guidance::{Direction, Kind};

/// "In …": the dative.
fn ahead(a: Amount) -> String {
    match a {
        Amount::Feet(n) => format!("{n} Fuß"),
        Amount::Yards(n) => format!("{n} Yards"),
        Amount::Miles(1) => "einer Viertelmeile".into(),
        Amount::Miles(2) => "einer halben Meile".into(),
        Amount::Miles(3) => "einer Dreiviertelmeile".into(),
        Amount::Miles(4) => "einer Meile".into(),
        Amount::Miles(6) => "anderthalb Meilen".into(),
        Amount::Miles(10) => "zweieinhalb Meilen".into(),
        Amount::Miles(q) => format!("{} Meilen", q / 4),
        Amount::Meters(n) => format!("{n} Metern"),
        Amount::Km(1) => "einem halben Kilometer".into(),
        Amount::Km(2) => "einem Kilometer".into(),
        Amount::Km(3) => "anderthalb Kilometern".into(),
        Amount::Km(5) => "zweieinhalb Kilometern".into(),
        Amount::Km(h) => format!("{} Kilometern", h / 2),
    }
}

/// A stretch: the accusative.
fn stretch(a: Amount) -> String {
    match a {
        Amount::Miles(4) => "eine Meile".into(),
        Amount::Miles(q) if q < 4 => ahead(a).replacen("einer", "eine", 1),
        Amount::Meters(n) => format!("{n} Meter"),
        Amount::Km(1) => "einen halben Kilometer".into(),
        Amount::Km(2) => "einen Kilometer".into(),
        Amount::Km(3) => "anderthalb Kilometer".into(),
        Amount::Km(5) => "zweieinhalb Kilometer".into(),
        Amount::Km(h) => format!("{} Kilometer", h / 2),
        _ => ahead(a),
    }
}

#[derive(Clone, Copy, PartialEq)]
enum Gender {
    F,
    M,
    N,
}

/// A road's gender, by its type: Straße, Weg, Ufer…; a route's is the
/// Autobahn's or Bundesstraße's.
fn gender(r: &Road) -> Option<Gender> {
    let n = match r {
        Road::Route(..) => return Some(Gender::F),
        Road::Named(n) => n.to_lowercase(),
    };
    let first = n.split([' ', '-']).next().unwrap_or("");
    let last = n.rsplit([' ', '-']).next().unwrap_or("");
    let of = |w: &str| {
        const F: [&str; 14] = ["straße", "strasse", "str.", "allee", "gasse", "chaussee", "promenade", "brücke", "zeile", "steige", "autobahn", "landstraße", "bahn", "schneise"];
        const M: [&str; 18] = ["weg", "platz", "ring", "damm", "steig", "pfad", "graben", "markt", "kai", "wall", "deich", "berg", "tunnel", "gürtel", "hof", "anger", "zubringer", "boulevard"];
        const N: [&str; 3] = ["ufer", "tor", "feld"];
        if F.iter().any(|s| w.ends_with(s)) {
            Some(Gender::F)
        } else if M.iter().any(|s| w.ends_with(s)) {
            Some(Gender::M)
        } else if N.iter().any(|s| w.ends_with(s)) {
            Some(Gender::N)
        } else {
            None
        }
    };
    of(last).or_else(|| of(first))
}

fn name(r: &Road) -> String {
    match r {
        Road::Named(n) => n.replace("Str.", "Straße").replace("str.", "straße"),
        Road::Route(r, d) => {
            let way = match d {
                b'N' => " Nord",
                b'S' => " Süd",
                b'E' => " Ost",
                b'W' => " West",
                _ => "",
            };
            // Letters and number apart, as they're said: "A 9".
            let n = &super::designation(r);
            let split = n.find(|c: char| c.is_ascii_digit()).filter(|&i| i > 0 && !n[..i].ends_with(' '));
            let n = split.map_or(n.clone(), |i| format!("{} {}", &n[..i], &n[i..]));
            format!("{n}{way}")
        }
    }
}

/// "auf die Hauptstraße", "auf den Ring".
fn onto(r: &Road) -> String {
    match gender(r) {
        Some(Gender::F) => format!("auf die {}", name(r)),
        Some(Gender::M) => format!("auf den {}", name(r)),
        Some(Gender::N) => format!("auf das {}", name(r)),
        None => format!("auf {}", name(r)),
    }
}

/// "der A 9", "dem Ring".
fn dative(r: &Road) -> String {
    match gender(r) {
        Some(Gender::F) => format!("der {}", name(r)),
        Some(Gender::M | Gender::N) => format!("dem {}", name(r)),
        None => name(r),
    }
}

fn ordinal(n: u8) -> String {
    let words = ["erste", "zweite", "dritte", "vierte", "fünfte", "sechste", "siebte", "achte", "neunte", "zehnte"];
    words.get(n.wrapping_sub(1) as usize).map_or(format!("{n}."), |w| w.to_string())
}

fn side(left: bool) -> &'static str {
    if left { "links" } else { "rechts" }
}

fn clause(a: &Act, soon: bool) -> String {
    let toward = if a.toward.is_empty() { String::new() } else { format!(", Richtung {}", a.toward.join(" und ")) };
    let light = match a.light {
        0 => String::new(),
        1 => "an der Ampel ".into(),
        n => format!("an der {}n Ampel ", ordinal(n)),
    };
    let on = |r: &Option<Road>| r.as_ref().map_or(String::new(), |r| format!("{} ", onto(r)));
    match a.kind {
        Kind::Depart => {
            let way = ["Norden", "Nordosten", "Osten", "Südosten", "Süden", "Südwesten", "Westen", "Nordwesten"][compass(a.heading)];
            let on = a.road.as_ref().map_or(String::new(), |r| format!("auf {} ", dative(r)));
            format!("{on}Richtung {way} fahren")
        }
        Kind::Turn(d) => {
            let left = matches!(d, Direction::SlightLeft | Direction::Left | Direction::SharpLeft);
            let how = match d {
                Direction::Straight => return format!("{light}geradeaus {}fahren{toward}", on(&a.road)),
                Direction::UTurn => return format!("{light}wenden"),
                Direction::SlightLeft | Direction::SlightRight => "leicht ",
                Direction::SharpLeft | Direction::SharpRight => "scharf ",
                _ => "",
            };
            format!("{light}{how}{} {}abbiegen{toward}", side(left), on(&a.road))
        }
        Kind::Continue if a.stays => format!("geradeaus auf {} bleiben", a.road.as_ref().map_or(String::new(), dative)),
        Kind::Continue => format!("geradeaus {}weiterfahren{toward}", on(&a.road)),
        Kind::Keep(left) if a.stays && a.road.is_some() => format!("{} halten, um auf {} zu bleiben", side(left), a.road.as_ref().map_or(String::new(), dative)),
        Kind::Keep(left) => match &a.road {
            Some(r) => format!("{} halten und {} fahren{toward}", side(left), onto(r)),
            None => format!("{} halten{toward}", side(left)),
        },
        Kind::Exit(left) => {
            let number = if a.exit.is_empty() { String::new() } else { format!(" {}", a.exit) };
            let on_side = if left != a.drives_left { format!(" {}", side(left)) } else { String::new() };
            format!("die Ausfahrt{number}{on_side} nehmen{toward}")
        }
        Kind::Roundabout(n) => format!("im Kreisverkehr die {} Ausfahrt nehmen{toward}", ordinal(n)),
        Kind::UTurn => format!("{light}wenden"),
        Kind::Ferry => "die Fähre nehmen".into(),
        Kind::Arrive(s) if soon => {
            let at = s.map_or(String::new(), |l| format!(", es liegt {}", side(l)));
            format!("erreichen Sie Ihr Ziel{at}")
        }
        Kind::Arrive(s) => {
            let at = s.map_or(String::new(), |l| format!(". Es liegt auf der {} Seite", if l { "linken" } else { "rechten" }));
            format!("Sie haben Ihr Ziel erreicht{at}")
        }
    }
}

fn lanes(l: Lanes) -> String {
    match l {
        Lanes::Left(1) => "Die linke Spur benutzen.".into(),
        Lanes::Right(1) => "Die rechte Spur benutzen.".into(),
        Lanes::Left(2) => "Die linken beiden Spuren benutzen.".into(),
        Lanes::Right(2) => "Die rechten beiden Spuren benutzen.".into(),
        Lanes::Left(n) => format!("Die linken {n} Spuren benutzen."),
        Lanes::Right(n) => format!("Die rechten {n} Spuren benutzen."),
    }
}

pub fn say(_v: &Voice, s: &Say) -> String {
    let sentence = |s: String| format!("{}.", capitalized(&s));
    match s {
        Say::Start { depart, then, .. } => {
            let then = then.as_ref().map_or(String::new(), |t| format!(", danach {}", clause(t, true)));
            sentence(format!("{}{then}", clause(depart, false)))
        }
        Say::Ahead { at, act, then } => {
            let then = then.as_ref().map_or(String::new(), |t| format!(", danach {}", clause(t, true)));
            let arriving = matches!(act.kind, Kind::Arrive(_));
            let mut out = match at {
                Some(a) => sentence(format!("in {} {}{then}", ahead(*a), clause(act, true))),
                None if arriving => sentence(format!("{}{then}", clause(act, false))),
                None if act.kind == Kind::UTurn => sentence(format!("bitte wenden{then}")),
                None => sentence(format!("jetzt {}{then}", clause(act, false))),
            };
            if at.is_some()
                && let Some(l) = act.lanes
            {
                out = format!("{out} {}", lanes(l));
            }
            out
        }
        Say::Follow { road, far, .. } => match road.as_ref().filter(|r| gender(r).is_some()) {
            Some(r) => sentence(format!("{} {} folgen", stretch(*far), dative(r))),
            None => sentence(format!("dem Straßenverlauf {} folgen", stretch(*far))),
        },
        Say::Toll { at } => sentence(format!("in {} Mautstelle", ahead(*at))),
        Say::Rerouted => "Die Route wird neu berechnet.".into(),
    }
}
