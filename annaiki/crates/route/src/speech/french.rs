//! French, as navigation says it: "Dans 300 mètres, tournez à droite sur
//! la rue de Rivoli", "au feu", "puis", "direction Lyon", roads with their
//! article ("l'A6", "le boulevard Haussmann").

use super::{Act, Amount, Lanes, Road, Say, Voice, capitalized, compass};
use crate::guidance::{Direction, Kind};

fn amount(a: Amount) -> String {
    match a {
        Amount::Feet(n) => format!("{n} pieds"),
        Amount::Yards(n) => format!("{n} verges"),
        Amount::Miles(1) => "un quart de mille".into(),
        Amount::Miles(2) => "un demi-mille".into(),
        Amount::Miles(3) => "trois quarts de mille".into(),
        Amount::Miles(4) => "un mille".into(),
        Amount::Miles(q) if q % 4 == 0 => format!("{} milles", q / 4),
        Amount::Miles(q) => format!("{} milles et demi", q / 4),
        Amount::Meters(n) => format!("{n} mètres"),
        Amount::Km(1) => "500 mètres".into(),
        Amount::Km(2) => "un kilomètre".into(),
        Amount::Km(3) => "un kilomètre et demi".into(),
        Amount::Km(h) if h % 2 == 0 => format!("{} kilomètres", h / 2),
        Amount::Km(h) => format!("{} kilomètres et demi", h / 2),
    }
}

/// A road with its article, its type word in lower case: "la rue de
/// Rivoli", "l'avenue Foch", "l'A6".
fn road(r: &Road) -> String {
    let n = match r {
        Road::Route(r, _) => {
            use annaiki_format::signs::*;
            let n = &super::designation(r);
            return match r.kind {
                SHIELD_QC_AUTOROUTE => format!("l'autoroute {n}"),
                SHIELD_QC_ROUTE => format!("la route {n}"),
                SHIELD_TRANS_CANADA => format!("la Transcanadienne {n}"),
                _ if n.starts_with(['A', 'E']) => format!("l'{n}"),
                _ => format!("la {n}"),
            };
        }
        Road::Named(n) => n,
    };
    let (first, rest) = n.split_once(' ').unwrap_or((n, ""));
    let lower = first.to_lowercase();
    const F: [&str; 18] = ["rue", "route", "avenue", "place", "allée", "impasse", "chaussée", "voie", "promenade", "autoroute", "rocade", "corniche", "montée", "côte", "traverse", "ruelle", "esplanade", "descente"];
    const M: [&str; 14] = ["boulevard", "chemin", "quai", "cours", "pont", "passage", "square", "rond-point", "sentier", "carrefour", "faubourg", "mail", "parvis", "viaduc"];
    let vowel = lower.starts_with(['a', 'e', 'é', 'i', 'o', 'u', 'h']);
    let article = if F.contains(&lower.as_str()) {
        if vowel { "l'" } else { "la " }
    } else if M.contains(&lower.as_str()) {
        if vowel { "l'" } else { "le " }
    } else {
        return n.clone();
    };
    if rest.is_empty() { format!("{article}{lower}") } else { format!("{article}{lower} {rest}") }
}

fn ordinal(n: u8) -> String {
    let words = ["première", "deuxième", "troisième", "quatrième", "cinquième", "sixième", "septième", "huitième", "neuvième", "dixième"];
    words.get(n.wrapping_sub(1) as usize).map_or(format!("{n}e"), |w| w.to_string())
}

fn side(left: bool) -> &'static str {
    if left { "à gauche" } else { "à droite" }
}

fn clause(a: &Act, soon: bool) -> String {
    let toward = if a.toward.is_empty() { String::new() } else { format!(", direction {}", a.toward.join(" et ")) };
    let on = a.road.as_ref().map_or(String::new(), |r| format!(" sur {}", road(r)));
    let light = match a.light {
        0 => String::new(),
        1 => "au feu, ".into(),
        n => format!("au {} feu, ", ordinal(n)),
    };
    match a.kind {
        Kind::Depart => {
            let way = ["le nord", "le nord-est", "l'est", "le sud-est", "le sud", "le sud-ouest", "l'ouest", "le nord-ouest"][compass(a.heading)];
            format!("dirigez-vous vers {way}{on}")
        }
        Kind::Turn(d) => {
            let left = matches!(d, Direction::SlightLeft | Direction::Left | Direction::SharpLeft);
            let how = match d {
                Direction::Straight => return format!("{light}continuez tout droit{on}{toward}"),
                Direction::UTurn => return format!("{light}faites demi-tour"),
                Direction::SlightLeft | Direction::SlightRight => "légèrement ",
                Direction::SharpLeft | Direction::SharpRight => "fortement ",
                _ => "",
            };
            format!("{light}tournez {how}{}{on}{toward}", side(left))
        }
        Kind::Continue => format!("continuez tout droit{on}{toward}"),
        Kind::Keep(left) if a.stays && a.road.is_some() => format!("serrez {} pour rester{on}", side(left)),
        Kind::Keep(left) => format!("serrez {}{on}{toward}", side(left)),
        Kind::Exit(left) => {
            let number = if a.exit.is_empty() { String::new() } else { format!(" {}", a.exit) };
            let on_side = if left != a.drives_left { format!(" {}", side(left)) } else { String::new() };
            format!("prenez la sortie{number}{on_side}{toward}")
        }
        Kind::Roundabout(n) => format!("au rond-point, prenez la {} sortie{on}{toward}", ordinal(n)),
        Kind::UTurn => format!("{light}faites demi-tour"),
        Kind::Ferry => "prenez le ferry".into(),
        Kind::Arrive(s) if soon => match s {
            Some(l) => format!("votre destination se trouvera sur la {}", if l { "gauche" } else { "droite" }),
            None => "vous arriverez à destination".into(),
        },
        Kind::Arrive(s) => {
            let at = s.map_or(String::new(), |l| format!(". Votre destination se trouve sur la {}", if l { "gauche" } else { "droite" }));
            format!("vous êtes arrivé à destination{at}")
        }
    }
}

fn lanes(l: Lanes) -> String {
    match l {
        Lanes::Left(1) => "Utilisez la voie de gauche.".into(),
        Lanes::Right(1) => "Utilisez la voie de droite.".into(),
        Lanes::Left(2) => "Utilisez les deux voies de gauche.".into(),
        Lanes::Right(2) => "Utilisez les deux voies de droite.".into(),
        Lanes::Left(n) => format!("Utilisez les {n} voies de gauche."),
        Lanes::Right(n) => format!("Utilisez les {n} voies de droite."),
    }
}

pub fn say(_v: &Voice, s: &Say) -> String {
    let sentence = |s: String| format!("{}.", capitalized(&s));
    match s {
        Say::Start { depart, then, .. } => {
            let then = then.as_ref().map_or(String::new(), |t| format!(", puis {}", clause(t, true)));
            sentence(format!("{}{then}", clause(depart, false)))
        }
        Say::Ahead { at, act, then } => {
            let then = then.as_ref().map_or(String::new(), |t| format!(", puis {}", clause(t, true)));
            let mut out = match at {
                Some(a) => sentence(format!("dans {}, {}{then}", amount(*a), clause(act, true))),
                None => sentence(format!("{}{then}", clause(act, false))),
            };
            if at.is_some()
                && let Some(l) = act.lanes
            {
                out = format!("{out} {}", lanes(l));
            }
            out
        }
        Say::Follow { road: r, far, .. } => match r {
            Some(r) => sentence(format!("continuez sur {} pendant {}", road(r), amount(*far))),
            None => sentence(format!("continuez tout droit pendant {}", amount(*far))),
        },
        Say::Toll { at } => sentence(format!("dans {}, péage", amount(*at))),
        Say::Rerouted => "Recalcul de l'itinéraire.".into(),
    }
}
