//! Russian, as navigation says it: "Через 300 метров поверните направо на
//! улицу Ленина", "держитесь правее", "на светофоре", "затем", "Вы
//! приехали"; numbers' plural forms, and names in the accusative.

use super::{Act, Amount, Lanes, Road, Say, Voice, capitalized, compass};
use crate::guidance::{Direction, Kind};

/// The form of a noun after a number: one, few (2–4) or many.
fn plural(n: u32, one: &str, few: &str, many: &str) -> String {
    let word = match (n % 10, n % 100) {
        (1, r) if r != 11 => one,
        (2..=4, r) if !(12..=14).contains(&r) => few,
        _ => many,
    };
    format!("{n} {word}")
}

/// After "через", and as a stretch: the accusative.
fn amount(a: Amount) -> String {
    match a {
        Amount::Feet(n) => plural(n, "фут", "фута", "футов"),
        Amount::Yards(n) => plural(n, "ярд", "ярда", "ярдов"),
        Amount::Miles(1) => "четверть мили".into(),
        Amount::Miles(2) => "полмили".into(),
        Amount::Miles(3) => "три четверти мили".into(),
        Amount::Miles(4) => "милю".into(),
        Amount::Miles(6) => "полторы мили".into(),
        Amount::Miles(q) if q % 4 == 0 => plural(q / 4, "милю", "мили", "миль"),
        Amount::Miles(q) => format!("{} с половиной мили", q / 4),
        Amount::Meters(n) => plural(n, "метр", "метра", "метров"),
        Amount::Km(1) => "500 метров".into(),
        Amount::Km(2) => "километр".into(),
        Amount::Km(3) => "полтора километра".into(),
        Amount::Km(5) => "два с половиной километра".into(),
        Amount::Km(h) => plural(h / 2, "километр", "километра", "километров"),
    }
}

/// A name in the accusative, as after "на": its words up to its head
/// noun declined where they're feminine ("Тверская улица" → "Тверскую
/// улицу", "Москва" → "Москву"), the rest as they are ("улица Ленина" →
/// "улицу Ленина").
fn accusative(name: &str) -> String {
    const HEADS: [&str; 10] = ["улица", "аллея", "дорога", "трасса", "набережная", "магистраль", "площадь", "линия", "просека", "эстакада"];
    let words: Vec<&str> = name.split(' ').collect();
    let head = words.iter().position(|w| HEADS.contains(&w.to_lowercase().as_str()));
    let last = head.unwrap_or(if words.len() == 1 { 0 } else { usize::MAX });
    words
        .iter()
        .enumerate()
        .map(|(i, w)| {
            if i > last && last != usize::MAX {
                return w.to_string();
            }
            let declined = if let Some(s) = w.strip_suffix("ая") {
                format!("{s}ую")
            } else if let Some(s) = w.strip_suffix("яя") {
                format!("{s}юю")
            } else if let Some(s) = w.strip_suffix('а') {
                format!("{s}у")
            } else if let Some(s) = w.strip_suffix('я') {
                format!("{s}ю")
            } else {
                w.to_string()
            };
            if head.is_some() || words.len() == 1 { declined } else { w.to_string() }
        })
        .collect::<Vec<_>>()
        .join(" ")
}

fn road(r: &Road) -> String {
    match r {
        Road::Named(n) => accusative(n),
        Road::Route(r, _) => super::designation(r),
    }
}

fn ordinal(n: u8) -> String {
    let words = ["первый", "второй", "третий", "четвёртый", "пятый", "шестой", "седьмой", "восьмой", "девятый", "десятый"];
    words.get(n.wrapping_sub(1) as usize).map_or(format!("{n}-й"), |w| w.to_string())
}

/// "на втором светофоре": the prepositional.
fn ordinal_at(n: u8) -> String {
    let words = ["первом", "втором", "третьем", "четвёртом", "пятом", "шестом", "седьмом", "восьмом", "девятом", "десятом"];
    words.get(n.wrapping_sub(1) as usize).map_or(format!("{n}-м"), |w| w.to_string())
}

fn clause(a: &Act, soon: bool) -> String {
    let toward = if a.toward.is_empty() { String::new() } else { format!(", на {}", a.toward.iter().map(|t| accusative(t)).collect::<Vec<_>>().join(" и ")) };
    let onto = a.road.as_ref().map_or(String::new(), |r| format!(" на {}", road(r)));
    let light = match a.light {
        0 => String::new(),
        1 => "на светофоре ".into(),
        n => format!("на {} светофоре ", ordinal_at(n)),
    };
    let way = |left: bool| if left { "налево" } else { "направо" };
    let keep = |left: bool| if left { "левее" } else { "правее" };
    match a.kind {
        Kind::Depart => {
            let to = ["север", "северо-восток", "восток", "юго-восток", "юг", "юго-запад", "запад", "северо-запад"][compass(a.heading)];
            format!("двигайтесь на {to}")
        }
        Kind::Turn(d) => {
            let left = matches!(d, Direction::SlightLeft | Direction::Left | Direction::SharpLeft);
            match d {
                Direction::Straight => format!("{light}двигайтесь прямо{toward}"),
                Direction::UTurn => format!("{light}развернитесь"),
                Direction::SlightLeft | Direction::SlightRight => format!("{light}возьмите {}{onto}{toward}", keep(left)),
                Direction::SharpLeft | Direction::SharpRight => format!("{light}резко поверните {}{onto}{toward}", way(left)),
                _ => format!("{light}поверните {}{onto}{toward}", way(left)),
            }
        }
        Kind::Continue => format!("двигайтесь прямо{toward}"),
        Kind::Keep(left) => format!("держитесь {}{toward}", keep(left)),
        Kind::Exit(left) => {
            let number = if a.exit.is_empty() { String::new() } else { format!(" {}", a.exit) };
            format!("держитесь {} и сверните на съезд{number}{toward}", keep(left))
        }
        Kind::Roundabout(n) => format!("на круговом движении сверните на {} съезд{toward}", ordinal(n)),
        Kind::UTurn => format!("{light}развернитесь"),
        Kind::Ferry => "воспользуйтесь паромом".into(),
        Kind::Arrive(_) if soon => "вы прибудете в пункт назначения".into(),
        Kind::Arrive(s) => {
            let at = s.map_or(String::new(), |l| format!(". Пункт назначения {}", if l { "слева" } else { "справа" }));
            format!("вы приехали{at}")
        }
    }
}

fn lanes(l: Lanes) -> String {
    let (left, n) = match l {
        Lanes::Left(n) => (true, n),
        Lanes::Right(n) => (false, n),
    };
    let side = if left { "лев" } else { "прав" };
    match n {
        1 => format!("Займите {side}ую полосу."),
        2..=4 => format!("Займите одну из {} {side}ых полос.", ["двух", "трёх", "четырёх"][n as usize - 2]),
        n => format!("Займите одну из {n} {side}ых полос."),
    }
}

pub fn say(_v: &Voice, s: &Say) -> String {
    let sentence = |s: String| format!("{}.", capitalized(&s));
    match s {
        Say::Start { depart, then, .. } => {
            let then = then.as_ref().map_or(String::new(), |t| format!(", затем {}", clause(t, true)));
            sentence(format!("{}{then}", clause(depart, false)))
        }
        Say::Ahead { at, act, then } => {
            let then = then.as_ref().map_or(String::new(), |t| format!(", затем {}", clause(t, true)));
            let mut out = match at {
                Some(a) => sentence(format!("через {} {}{then}", amount(*a), clause(act, true))),
                None => sentence(format!("{}{then}", clause(act, false))),
            };
            if at.is_some()
                && let Some(l) = act.lanes
            {
                out = format!("{out} {}", lanes(l));
            }
            out
        }
        Say::Follow { far, .. } => sentence(format!("двигайтесь прямо {}", amount(*far))),
        Say::Toll { at } => sentence(format!("через {} пункт оплаты", amount(*at))),
        Say::Rerouted => "Маршрут перестроен.".into(),
    }
}
