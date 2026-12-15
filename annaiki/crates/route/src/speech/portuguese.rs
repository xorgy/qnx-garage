//! Portuguese, Brazil's ("Em 300 metros, vire à direita na Rua Augusta",
//! "rotatória", "faça o retorno", "pegue a saída") and Portugal's ("Daqui
//! a 300 metros", "rotunda", "inverta a marcha", "quilómetros").

use super::{Act, Amount, Lanes, Road, Say, Voice, capitalized, compass};
use crate::guidance::{Direction, Kind};

fn portugal(v: &Voice) -> bool {
    matches!(v.country.as_str(), "PT" | "AO" | "MZ")
}

fn amount(pt: bool, a: Amount) -> String {
    let km = if pt { "quilómetro" } else { "quilômetro" };
    match a {
        Amount::Feet(n) => format!("{n} pés"),
        Amount::Yards(n) => format!("{n} jardas"),
        Amount::Miles(1) => "um quarto de milha".into(),
        Amount::Miles(2) => "meia milha".into(),
        Amount::Miles(3) => "três quartos de milha".into(),
        Amount::Miles(4) => "uma milha".into(),
        Amount::Miles(6) => "uma milha e meia".into(),
        Amount::Miles(q) if q % 4 == 0 => format!("{} milhas", q / 4),
        Amount::Miles(q) => format!("{} milhas e meia", q / 4),
        Amount::Meters(n) => format!("{n} metros"),
        Amount::Km(1) => "500 metros".into(),
        Amount::Km(2) => format!("um {km}"),
        Amount::Km(3) => format!("um {km} e meio"),
        Amount::Km(h) if h % 2 == 0 => format!("{} {km}s", h / 2),
        Amount::Km(h) => format!("{} {km}s e meio", h / 2),
    }
}

/// Whether a road's feminine, by its type word or as a route (a rodovia,
/// an autoestrada); none where its type isn't known.
fn feminine(r: &Road) -> Option<bool> {
    let n = match r {
        Road::Route(..) => return Some(true),
        Road::Named(n) => n,
    };
    let first = n.split(' ').next().unwrap_or("").to_lowercase();
    const F: [&str; 15] = ["rua", "avenida", "estrada", "rodovia", "praça", "alameda", "travessa", "marginal", "via", "ladeira", "ponte", "autoestrada", "calçada", "vila", "rotatória"];
    const M: [&str; 13] = ["largo", "viaduto", "túnel", "elevado", "anel", "acesso", "contorno", "caminho", "beco", "parque", "complexo", "cais", "passeio"];
    if F.contains(&first.as_str()) {
        Some(true)
    } else if M.contains(&first.as_str()) {
        Some(false)
    } else {
        None
    }
}

fn name(r: &Road) -> String {
    match r {
        Road::Named(n) => n.clone(),
        Road::Route(r, _) => super::designation(r),
    }
}

/// "na Rua Augusta", "no Viaduto do Chá".
fn at(r: &Road) -> String {
    match feminine(r) {
        Some(true) => format!("na {}", name(r)),
        Some(false) => format!("no {}", name(r)),
        None => format!("em {}", name(r)),
    }
}

/// "pela BR-116", "pelo Elevado".
fn by(r: &Road) -> String {
    match feminine(r) {
        Some(true) => format!("pela {}", name(r)),
        Some(false) => format!("pelo {}", name(r)),
        None => format!("por {}", name(r)),
    }
}

fn ordinal(n: u8) -> String {
    let words = ["primeira", "segunda", "terceira", "quarta", "quinta", "sexta", "sétima", "oitava", "nona", "décima"];
    words.get(n.wrapping_sub(1) as usize).map_or(format!("{n}ª"), |w| w.to_string())
}

fn ordinal_m(n: u8) -> String {
    let words = ["primeiro", "segundo", "terceiro", "quarto", "quinto", "sexto", "sétimo", "oitavo", "nono", "décimo"];
    words.get(n.wrapping_sub(1) as usize).map_or(format!("{n}º"), |w| w.to_string())
}

fn side(left: bool) -> &'static str {
    if left { "à esquerda" } else { "à direita" }
}

fn clause(pt: bool, a: &Act, soon: bool) -> String {
    let toward = if a.toward.is_empty() { String::new() } else { format!(" em direção a {}", a.toward.join(" e ")) };
    let onto = a.road.as_ref().map_or(String::new(), |r| format!(" {}", at(r)));
    let light = match (a.light, pt) {
        (0, _) => String::new(),
        (1, false) => "no semáforo, ".into(),
        (1, true) => "nos semáforos, ".into(),
        (n, false) => format!("no {} semáforo, ", ordinal_m(n)),
        (n, true) => format!("nos {}s semáforos, ", ordinal_m(n)),
    };
    let u_turn = if pt { "inverta a marcha" } else { "faça o retorno" };
    let take = if pt { "tome" } else { "pegue" };
    match a.kind {
        Kind::Depart => {
            let east = if pt { "este" } else { "leste" };
            let way = ["norte", "nordeste", east, "sudeste", "sul", "sudoeste", "oeste", "noroeste"][compass(a.heading)];
            let along = a.road.as_ref().map_or(String::new(), |r| format!(" {}", by(r)));
            format!("siga para o {way}{along}")
        }
        Kind::Turn(d) => {
            let left = matches!(d, Direction::SlightLeft | Direction::Left | Direction::SharpLeft);
            let how = match d {
                Direction::Straight => return format!("{light}siga em frente{toward}"),
                Direction::UTurn => return format!("{light}{u_turn}"),
                Direction::SlightLeft | Direction::SlightRight => "levemente ",
                Direction::SharpLeft | Direction::SharpRight => "acentuadamente ",
                _ => "",
            };
            format!("{light}vire {how}{}{onto}{toward}", side(left))
        }
        Kind::Continue if a.stays && a.road.is_some() => format!("siga em frente {}", a.road.as_ref().map_or(String::new(), by)),
        Kind::Continue => format!("siga em frente{toward}"),
        Kind::Keep(left) if a.stays && a.road.is_some() => format!("mantenha-se {} para continuar {}", side(left), a.road.as_ref().map_or(String::new(), at)),
        Kind::Keep(left) => format!("mantenha-se {}{toward}", side(left)),
        Kind::Exit(left) => {
            let number = if a.exit.is_empty() { String::new() } else { format!(" {}", a.exit) };
            let on_side = if left != a.drives_left { format!(" {}", side(left)) } else { String::new() };
            format!("{take} a saída{number}{on_side}{toward}")
        }
        Kind::Roundabout(n) => format!("na {}, {take} a {} saída{toward}", if pt { "rotunda" } else { "rotatória" }, ordinal(n)),
        Kind::UTurn => format!("{light}{u_turn}"),
        Kind::Ferry => if pt { "apanhe o ferry" } else { "pegue a balsa" }.into(),
        Kind::Arrive(s) if soon => {
            let at = s.map_or(String::new(), |l| format!(", {}", side(l)));
            format!("{}chegará ao seu destino{at}", if pt { "" } else { "você " })
        }
        Kind::Arrive(s) => {
            let at = s.map_or(String::new(), |l| format!(". {}ica {}", if pt { "F" } else { "Ele f" }, side(l)));
            format!("{}hegou ao seu destino{at}", if pt { "c" } else { "você c" })
        }
    }
}

fn lanes(pt: bool, l: Lanes) -> String {
    let (verb, lane) = if pt { ("Utilize", "via") } else { ("Use", "faixa") };
    match l {
        Lanes::Left(1) => format!("{verb} a {lane} da esquerda."),
        Lanes::Right(1) => format!("{verb} a {lane} da direita."),
        Lanes::Left(2) => format!("{verb} as duas {lane}s da esquerda."),
        Lanes::Right(2) => format!("{verb} as duas {lane}s da direita."),
        Lanes::Left(n) => format!("{verb} as {n} {lane}s da esquerda."),
        Lanes::Right(n) => format!("{verb} as {n} {lane}s da direita."),
    }
}

pub fn say(v: &Voice, s: &Say) -> String {
    let pt = portugal(v);
    let sentence = |s: String| format!("{}.", capitalized(&s));
    match s {
        Say::Start { depart, then, .. } => {
            let then = then.as_ref().map_or(String::new(), |t| format!(", depois {}", clause(pt, t, true)));
            sentence(format!("{}{then}", clause(pt, depart, false)))
        }
        Say::Ahead { at, act, then } => {
            let then = then.as_ref().map_or(String::new(), |t| format!(", depois {}", clause(pt, t, true)));
            let lead = if pt { "daqui a" } else { "em" };
            let mut out = match at {
                Some(a) => sentence(format!("{lead} {}, {}{then}", amount(pt, *a), clause(pt, act, true))),
                None => sentence(format!("{}{then}", clause(pt, act, false))),
            };
            if at.is_some()
                && let Some(l) = act.lanes
            {
                out = format!("{out} {}", lanes(pt, l));
            }
            out
        }
        Say::Follow { road, far, .. } => {
            let (verb, time) = if pt { ("continue", "durante") } else { ("siga", "por") };
            match road {
                Some(r) => sentence(format!("{verb} {} {time} {}", by(r), amount(pt, *far))),
                None => sentence(format!("siga em frente {time} {}", amount(pt, *far))),
            }
        }
        Say::Toll { at } => sentence(format!("{} {}, {}", if pt { "daqui a" } else { "em" }, amount(pt, *at), if pt { "portagem" } else { "pedágio" })),
        Say::Rerouted => if pt { "A recalcular o percurso." } else { "Recalculando a rota." }.into(),
    }
}
