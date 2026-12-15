//! Korean, as Korea's navigation says it: "300미터 앞에서 우회전입니다",
//! "잠시 후", "이어서", destinations' 방면, toll booths, "목적지에
//! 도착했습니다. 안내를 종료합니다".

use super::{Act, Amount, Lanes, Say, Voice};
use crate::guidance::{Direction, Kind};

fn amount(a: Amount) -> String {
    let (n, unit) = a.figure();
    format!("{n}{}", ["피트", "야드", "마일", "미터", "킬로미터"][unit])
}

fn ordinal(n: u8) -> String {
    let words = ["첫", "두", "세", "네", "다섯", "여섯", "일곱", "여덟", "아홉", "열"];
    words.get(n.wrapping_sub(1) as usize).map_or(format!("{n}"), |w| w.to_string()) + " 번째"
}

fn side(left: bool) -> &'static str {
    if left { "왼쪽" } else { "오른쪽" }
}

fn clause(a: &Act, soon: bool) -> String {
    let light = match a.light {
        0 => String::new(),
        1 => "신호등에서 ".into(),
        n => format!("{} 신호등에서 ", ordinal(n)),
    };
    match a.kind {
        Kind::Depart => "경로 안내를 시작합니다".into(),
        Kind::Turn(d) => match d {
            Direction::Straight => format!("{light}직진입니다"),
            Direction::SlightLeft | Direction::SlightRight => format!("{light}{} 방향입니다", side(d == Direction::SlightLeft)),
            Direction::UTurn => format!("{light}유턴입니다"),
            Direction::SharpLeft | Direction::Left => format!("{light}좌회전입니다"),
            _ => format!("{light}우회전입니다"),
        },
        Kind::Continue => "직진입니다".into(),
        Kind::Keep(left) => format!("{} 방향입니다", side(left)),
        Kind::Exit(left) if a.exit.is_empty() => format!("{} 출구로 나가세요", side(left)),
        Kind::Exit(_) => format!("{}번 출구로 나가세요", a.exit),
        Kind::Roundabout(n) => format!("회전교차로에서 {} 출구로 나가세요", ordinal(n)),
        Kind::UTurn => format!("{light}유턴입니다"),
        Kind::Ferry => "페리를 타세요".into(),
        Kind::Arrive(_) if soon => "목적지입니다".into(),
        Kind::Arrive(side_of) => {
            let at = side_of.map_or(String::new(), |l| format!(" 목적지는 {}에 있습니다.", side(l)));
            format!("목적지에 도착했습니다.{at} 안내를 종료합니다")
        }
    }
}

fn toward(a: &Act) -> String {
    if a.toward.is_empty() || matches!(a.kind, Kind::Arrive(_)) {
        return String::new();
    }
    format!(" {} 방면입니다.", a.toward.join(", "))
}

fn lanes(l: Lanes) -> String {
    match l {
        Lanes::Left(1) => " 왼쪽 차로를 이용하세요.".into(),
        Lanes::Right(1) => " 오른쪽 차로를 이용하세요.".into(),
        Lanes::Left(n) => format!(" 왼쪽 {n}개 차로를 이용하세요."),
        Lanes::Right(n) => format!(" 오른쪽 {n}개 차로를 이용하세요."),
    }
}

pub fn say(_v: &Voice, s: &Say) -> String {
    match s {
        Say::Start { .. } => "경로 안내를 시작합니다.".into(),
        Say::Ahead { at, act, then } => {
            let lead = match at {
                Some(a) if matches!(act.kind, Kind::Arrive(_)) => return format!("{} 앞에 목적지가 있습니다.", amount(*a)),
                Some(a) => format!("{} 앞에서 ", amount(*a)),
                None if matches!(act.kind, Kind::Arrive(_)) => String::new(),
                None => "잠시 후 ".into(),
            };
            let mut out = format!("{lead}{}.{}", clause(act, at.is_some()), toward(act));
            if at.is_some()
                && let Some(l) = act.lanes
            {
                out.push_str(&lanes(l));
            }
            if let Some(t) = then {
                out.push_str(&format!(" 이어서 {}.", clause(t, true)));
            }
            out
        }
        Say::Follow { far, .. } => format!("다음 안내까지 약 {}입니다.", amount(*far)),
        Say::Toll { at } => format!("{} 앞에 요금소가 있습니다.", amount(*at)),
        Say::Rerouted => "경로를 재탐색했습니다.".into(),
    }
}
