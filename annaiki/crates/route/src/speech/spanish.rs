//! Spanish, formal (usted), as navigation says it, with the regions'
//! words: Spain's "rotonda" and "cambie de sentido", Mexico's "glorieta",
//! "dé vuelta" and "carretera federal", and miles where the US has them.

use super::{Act, Amount, Lanes, Road, Say, Voice, capitalized, compass};
use crate::guidance::{Direction, Kind};
use annaiki_format::signs::*;

#[derive(Clone, Copy, PartialEq)]
enum Region {
    Spain,
    Mexico,
    Americas,
}

fn region(v: &Voice) -> Region {
    match v.country.as_str() {
        "ES" | "" => Region::Spain,
        "MX" => Region::Mexico,
        _ => Region::Americas,
    }
}

fn amount(a: Amount) -> String {
    match a {
        Amount::Feet(n) => format!("{n} pies"),
        Amount::Yards(n) => format!("{n} yardas"),
        Amount::Miles(1) => "un cuarto de milla".into(),
        Amount::Miles(2) => "media milla".into(),
        Amount::Miles(3) => "tres cuartos de milla".into(),
        Amount::Miles(4) => "una milla".into(),
        Amount::Miles(6) => "una milla y media".into(),
        Amount::Miles(q) if q % 4 == 0 => format!("{} millas", q / 4),
        Amount::Miles(q) => format!("{} millas y media", q / 4),
        Amount::Meters(n) => format!("{n} metros"),
        Amount::Km(1) => "500 metros".into(),
        Amount::Km(2) => "un kilómetro".into(),
        Amount::Km(3) => "un kilómetro y medio".into(),
        Amount::Km(h) if h % 2 == 0 => format!("{} kilómetros", h / 2),
        Amount::Km(h) => format!("{} kilómetros y medio", h / 2),
    }
}

/// A road with its article, its type word in lower case: "la calle de
/// Alcalá", "el paseo de la Castellana", "la A-6", "la carretera federal 15".
fn road(r: &Road) -> String {
    let n = match r {
        Road::Route(r, _) => {
            return match r.kind {
                SHIELD_MX_FEDERAL => format!("la carretera federal {}", r.number),
                SHIELD_MX_FEDERAL_TOLL => format!("la autopista {}D", r.number),
                SHIELD_MX_STATE => format!("la carretera estatal {}", r.number),
                _ => format!("la {}", super::designation(r)),
            };
        }
        Road::Named(n) => n,
    };
    if n.starts_with("Gran Vía") {
        return format!("la {n}");
    }
    let (first, rest) = n.split_once(' ').unwrap_or((n, ""));
    let lower = first.to_lowercase();
    const F: [&str; 19] = ["calle", "avenida", "carretera", "autopista", "autovía", "ronda", "plaza", "vía", "travesía", "glorieta", "rambla", "calzada", "costanera", "diagonal", "cuesta", "senda", "prolongación", "privada", "circunvalación"];
    const M: [&str; 16] = ["paseo", "camino", "bulevar", "boulevard", "pasaje", "puente", "periférico", "circuito", "eje", "viaducto", "anillo", "callejón", "andador", "malecón", "libramiento", "acceso"];
    let article = if F.contains(&lower.as_str()) {
        "la"
    } else if M.contains(&lower.as_str()) {
        "el"
    } else {
        return n.clone();
    };
    if rest.is_empty() { format!("{article} {lower}") } else { format!("{article} {lower} {rest}") }
}

/// After "por": "por el paseo", "por la calle".
fn by(r: &Road) -> String {
    format!("por {}", road(r))
}

fn ordinal(n: u8) -> String {
    let words = ["primera", "segunda", "tercera", "cuarta", "quinta", "sexta", "séptima", "octava", "novena", "décima"];
    words.get(n.wrapping_sub(1) as usize).map_or(format!("{n}.ª"), |w| w.to_string())
}

fn ordinal_m(n: u8) -> String {
    let words = ["primer", "segundo", "tercer", "cuarto", "quinto", "sexto", "séptimo", "octavo", "noveno", "décimo"];
    words.get(n.wrapping_sub(1) as usize).map_or(format!("{n}.º"), |w| w.to_string())
}

fn side(left: bool) -> &'static str {
    if left { "a la izquierda" } else { "a la derecha" }
}

fn clause(r: Region, a: &Act, soon: bool) -> String {
    let toward = if a.toward.is_empty() { String::new() } else { format!(" en dirección a {}", a.toward.join(" y ")) };
    let onto = a.road.as_ref().map_or(String::new(), |x| format!(" hacia {}", road(x)));
    let light = match a.light {
        0 => String::new(),
        1 => "en el semáforo, ".into(),
        n => format!("en el {} semáforo, ", ordinal_m(n)),
    };
    let u_turn = match r {
        Region::Spain => "cambie de sentido",
        Region::Mexico => "dé vuelta en U",
        Region::Americas => "haga un giro en U",
    };
    let turn = if r == Region::Mexico { "dé vuelta" } else { "gire" };
    let straight = if r == Region::Spain { "siga recto" } else { "siga derecho" };
    match a.kind {
        Kind::Depart => {
            let way = ["el norte", "el noreste", "el este", "el sureste", "el sur", "el suroeste", "el oeste", "el noroeste"][compass(a.heading)];
            let on = a.road.as_ref().map_or(String::new(), |x| format!(" {}", by(x)));
            format!("diríjase hacia {way}{on}")
        }
        Kind::Turn(d) => {
            let left = matches!(d, Direction::SlightLeft | Direction::Left | Direction::SharpLeft);
            let how = match d {
                Direction::Straight => return format!("{light}{straight}{onto}{toward}"),
                Direction::UTurn => return format!("{light}{u_turn}"),
                Direction::SlightLeft | Direction::SlightRight => " ligeramente",
                Direction::SharpLeft | Direction::SharpRight => " bruscamente",
                _ => "",
            };
            format!("{light}{turn}{how} {}{onto}{toward}", side(left))
        }
        Kind::Continue if a.stays && a.road.is_some() => format!("continúe {}", a.road.as_ref().map_or(String::new(), by)),
        Kind::Continue => format!("{straight}{onto}{toward}"),
        Kind::Keep(left) if a.stays && a.road.is_some() => format!("manténgase {} para continuar {}", side(left), a.road.as_ref().map_or(String::new(), by)),
        Kind::Keep(left) => format!("manténgase {}{onto}{toward}", side(left)),
        Kind::Exit(left) => {
            let number = if a.exit.is_empty() { String::new() } else { format!(" {}", a.exit) };
            let on_side = if left != a.drives_left { format!(" {}", side(left)) } else { String::new() };
            format!("tome la salida{number}{on_side}{toward}")
        }
        Kind::Roundabout(n) => {
            let circle = if r == Region::Mexico { "en la glorieta" } else { "en la rotonda" };
            format!("{circle}, tome la {} salida{onto}{toward}", ordinal(n))
        }
        Kind::UTurn => format!("{light}{u_turn}"),
        Kind::Ferry => "tome el ferry".into(),
        Kind::Arrive(s) if soon => {
            let at = s.map_or(String::new(), |l| format!(", que está {}", side(l)));
            format!("llegará a su destino{at}")
        }
        Kind::Arrive(s) => {
            let at = s.map_or(String::new(), |l| format!(". Está {}", side(l)));
            format!("ha llegado a su destino{at}")
        }
    }
}

fn lanes(l: Lanes) -> String {
    match l {
        Lanes::Left(1) => "Use el carril izquierdo.".into(),
        Lanes::Right(1) => "Use el carril derecho.".into(),
        Lanes::Left(2) => "Use los dos carriles de la izquierda.".into(),
        Lanes::Right(2) => "Use los dos carriles de la derecha.".into(),
        Lanes::Left(n) => format!("Use los {n} carriles de la izquierda."),
        Lanes::Right(n) => format!("Use los {n} carriles de la derecha."),
    }
}

pub fn say(v: &Voice, s: &Say) -> String {
    let r = region(v);
    let sentence = |s: String| format!("{}.", capitalized(&s));
    match s {
        Say::Start { depart, then, .. } => {
            let then = then.as_ref().map_or(String::new(), |t| format!(", luego {}", clause(r, t, true)));
            sentence(format!("{}{then}", clause(r, depart, false)))
        }
        Say::Ahead { at, act, then } => {
            let then = then.as_ref().map_or(String::new(), |t| format!(", luego {}", clause(r, t, true)));
            let mut out = match at {
                Some(a) => sentence(format!("en {}, {}{then}", amount(*a), clause(r, act, true))),
                None => sentence(format!("{}{then}", clause(r, act, false))),
            };
            if at.is_some()
                && let Some(l) = act.lanes
            {
                out = format!("{out} {}", lanes(l));
            }
            out
        }
        Say::Follow { road: x, far, .. } => match x {
            Some(x) => sentence(format!("continúe {} durante {}", by(x), amount(*far))),
            None => sentence(format!("{} durante {}", if r == Region::Spain { "siga recto" } else { "siga derecho" }, amount(*far))),
        },
        Say::Toll { at } => sentence(format!("en {}, {}", amount(*at), if r == Region::Mexico { "caseta de cobro" } else { "peaje" })),
        Say::Rerouted => "Recalculando la ruta.".into(),
    }
}
