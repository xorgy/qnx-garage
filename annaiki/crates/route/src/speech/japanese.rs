//! Japanese, as Japan's car navigation says it: "およそ300メートル先、
//! 信号を右方向です", "まもなく", "その先", "しばらく道なりです", "目的地
//! 周辺です。音声案内を終了します", toll booths and the destinations'
//! 方面 rather than roads' names.

use super::{Act, Amount, Lanes, Say, Voice};
use crate::guidance::{Direction, Kind};

fn amount(a: Amount) -> String {
    let (n, unit) = a.figure();
    format!("{n}{}", ["フィート", "ヤード", "マイル", "メートル", "キロ"][unit])
}

/// Facilities as they're said, not lettered: 浜崎橋JCT is 浜崎橋ジャンクション.
fn spoken(name: &str) -> String {
    let mut s = name.to_owned();
    for (short, long) in [("JCT", "ジャンクション"), ("IC", "インター"), ("SA", "サービスエリア"), ("PA", "パーキングエリア"), ("TB", "料金所"), ("SIC", "スマートインター")] {
        if s.ends_with(short) {
            s.truncate(s.len() - short.len());
            s.push_str(long);
        }
    }
    s
}

fn side(left: bool) -> &'static str {
    if left { "左" } else { "右" }
}

fn clause(a: &Act, soon: bool) -> String {
    let light = match a.light {
        0 => String::new(),
        1 => "信号を".into(),
        // In kanji, as つ counts: 二つ目 is ふたつめ.
        n => format!("{}つ目の信号を", ["二", "三"].get(n as usize - 2).copied().unwrap_or("四")),
    };
    match a.kind {
        Kind::Depart => "ルート案内を開始します".into(),
        Kind::Turn(d) => {
            let left = matches!(d, Direction::SlightLeft | Direction::Left | Direction::SharpLeft);
            match d {
                Direction::Straight => format!("{light}直進です"),
                Direction::SlightLeft | Direction::SlightRight => format!("{light}斜め{}方向です", side(left)),
                Direction::SharpLeft | Direction::SharpRight => format!("{light}大きく{}方向です", side(left)),
                Direction::UTurn => "ユーターンです".into(),
                _ => format!("{light}{}方向です", side(left)),
            }
        }
        Kind::Continue => "直進です".into(),
        Kind::Keep(left) => format!("{}方向です", side(left)),
        Kind::Exit(left) => format!("{}方向、出口です", side(left)),
        Kind::Roundabout(n) => format!("ラウンドアバウトを{n}番目の出口です"),
        Kind::UTurn => "ユーターンです".into(),
        Kind::Ferry => "フェリー乗り場です".into(),
        Kind::Arrive(_) if soon => "目的地です".into(),
        Kind::Arrive(side_of) => {
            let at = side_of.map_or(String::new(), |l| format!("目的地は{}側です。", side(l)));
            format!("目的地周辺です。{at}音声案内を終了します")
        }
    }
}

/// The places it's signed to, as a sentence: "浜崎橋ジャンクション方面です。"
fn toward(a: &Act) -> String {
    if a.toward.is_empty() || matches!(a.kind, Kind::Arrive(_)) {
        return String::new();
    }
    format!("{}方面です。", a.toward.iter().map(|t| spoken(t)).collect::<Vec<_>>().join("・"))
}

fn lanes(l: Lanes) -> String {
    match l {
        Lanes::Left(1) => "左側の車線をお進みください。".into(),
        Lanes::Right(1) => "右側の車線をお進みください。".into(),
        Lanes::Left(n) => format!("左側{n}車線をお進みください。"),
        Lanes::Right(n) => format!("右側{n}車線をお進みください。"),
    }
}

pub fn say(_v: &Voice, s: &Say) -> String {
    match s {
        Say::Start { .. } => "ルート案内を開始します。実際の交通規制に従って走行してください。".into(),
        Say::Ahead { at, act, then } => {
            let lead = match at {
                Some(a) => format!("およそ{}先、", amount(*a)),
                None if matches!(act.kind, Kind::Arrive(_)) => String::new(),
                None => "まもなく、".into(),
            };
            let mut out = format!("{lead}{}。{}", clause(act, at.is_some()), toward(act));
            if at.is_some()
                && let Some(l) = act.lanes
            {
                out.push_str(&lanes(l));
            }
            if let Some(t) = then {
                out.push_str(&format!("その先、{}。", clause(t, true)));
            }
            out
        }
        Say::Follow { far, .. } => format!("この先、およそ{}道なりです。", amount(*far)),
        Say::Toll { at } => format!("およそ{}先、料金所です。", amount(*at)),
        Say::Rerouted => "新しいルートを案内します。".into(),
    }
}
