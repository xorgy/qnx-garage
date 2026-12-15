//! Chinese, as navigation in mainland China says it ("前方300米右转，进入
//! 中山路", "随后", "已到达目的地附近，本次导航结束", the trip's length and
//! time at the start), and in traditional characters for Taiwan (公尺,
//! 圓環, 迴轉) and Hong Kong and Macau.

use super::{Act, Amount, Lanes, Road, Say, Voice};
use crate::guidance::{Direction, Kind};

/// Which characters and words: mainland's, Taiwan's, or Hong Kong's.
#[derive(Clone, Copy, PartialEq)]
enum Script {
    Simplified,
    Taiwan,
    HongKong,
}

fn script(v: &Voice) -> Script {
    match v.country.as_str() {
        "TW" => Script::Taiwan,
        "HK" | "MO" => Script::HongKong,
        _ => Script::Simplified,
    }
}

/// A phrase in the voice's characters: the mainland's, else traditional.
fn t<'a>(s: Script, simplified: &'a str, traditional: &'a str) -> &'a str {
    if s == Script::Simplified { simplified } else { traditional }
}

fn amount(s: Script, a: Amount) -> String {
    let (n, unit) = a.figure();
    let meters = if s == Script::Taiwan { "公尺" } else { "米" };
    format!("{n}{}", [t(s, "英尺", "英尺"), t(s, "码", "碼"), t(s, "英里", "英里"), meters, "公里"][unit])
}

fn ordinal(n: u8) -> String {
    let digits = ["一", "二", "三", "四", "五", "六", "七", "八", "九", "十"];
    digits.get(n.wrapping_sub(1) as usize).map_or(n.to_string(), |d| d.to_string())
}

fn count(n: u8) -> String {
    if n == 2 { "两".into() } else { ordinal(n) }
}

fn road(r: &Road) -> String {
    match r {
        Road::Named(n) => n.clone(),
        Road::Route(r, _) => super::designation(r),
    }
}

fn side(s: Script, left: bool) -> &'static str {
    match (s, left) {
        (_, true) => "左",
        (_, false) => "右",
    }
}

fn clause(s: Script, a: &Act, soon: bool) -> String {
    let light = match a.light {
        0 => String::new(),
        1 => t(s, "在红绿灯路口", "在紅綠燈路口").into(),
        n => format!("{}{}{}", t(s, "在第", "在第"), ordinal(n), t(s, "个红绿灯路口", "個紅綠燈路口")),
    };
    let into = a.road.as_ref().map_or(String::new(), |r| format!("，{}{}", t(s, "进入", "進入"), road(r)));
    let toward = if a.toward.is_empty() { String::new() } else { format!("，{}{}{}", t(s, "往", "往"), a.toward.join("、"), t(s, "方向", "方向")) };
    match a.kind {
        Kind::Depart => t(s, "开始导航", "開始導航").into(),
        Kind::Turn(d) => {
            let left = matches!(d, Direction::SlightLeft | Direction::Left | Direction::SharpLeft);
            let way = match d {
                Direction::Straight => t(s, "直行", "直行").to_owned(),
                Direction::SlightLeft | Direction::SlightRight => format!("{}{}{}", t(s, "向", "向"), side(s, left), t(s, "前方行驶", "前方行駛")),
                Direction::SharpLeft | Direction::SharpRight => format!("{}{}{}", t(s, "向", "向"), side(s, left), t(s, "后方行驶", "後方行駛")),
                Direction::UTurn => t(s, "掉头", "迴轉").to_owned(),
                _ => format!("{}{}", side(s, left), t(s, "转", "轉")),
            };
            format!("{light}{way}{into}{toward}")
        }
        Kind::Continue => format!("{}{into}{toward}", t(s, "直行", "直行")),
        Kind::Keep(left) => format!("{}{}{}{toward}", t(s, "靠", "靠"), side(s, left), t(s, "行驶", "行駛")),
        Kind::Exit(left) => {
            let exit = if a.exit.is_empty() { format!("{}{}", side(s, left), t(s, "侧出口", "側出口")) } else { format!("{}{}", a.exit, t(s, "号出口", "號出口")) };
            format!("{}{exit}{}{toward}", t(s, "从", "從"), t(s, "离开", "離開"))
        }
        Kind::Roundabout(n) => {
            let circle = match s {
                Script::Simplified => "进入环岛",
                Script::Taiwan => "進入圓環",
                Script::HongKong => "進入迴旋處",
            };
            format!("{circle}，{}{}{}{into}", t(s, "从第", "從第"), ordinal(n), t(s, "个出口离开", "個出口離開"))
        }
        Kind::UTurn => format!("{light}{}", t(s, "掉头", "迴轉")),
        Kind::Ferry => t(s, "乘坐渡轮", "乘坐渡輪").into(),
        Kind::Arrive(_) if soon => t(s, "到达目的地", "到達目的地").into(),
        Kind::Arrive(side_of) => {
            let at = side_of.map_or(String::new(), |l| format!("{}{}{}，", t(s, "目的地在您的", "目的地在您的"), side(s, l), t(s, "侧", "側")));
            format!("{}，{at}{}", t(s, "已到达目的地附近", "已到達目的地附近"), t(s, "本次导航结束", "本次導航結束"))
        }
    }
}

fn lanes(s: Script, l: Lanes) -> String {
    let (left, n) = match l {
        Lanes::Left(n) => (true, n),
        Lanes::Right(n) => (false, n),
    };
    let lane = t(s, "车道", "車道");
    if n == 1 { format!("{}{}{}{lane}", t(s, "请走", "請走"), side(s, left), t(s, "侧", "側")) } else { format!("{}{}{}{}{}{lane}", t(s, "请走", "請走"), side(s, left), t(s, "侧", "側"), count(n), t(s, "条", "條")) }
}

/// A duration as said: "1小时32分钟".
fn duration(s: Script, seconds: f64) -> String {
    let m = (seconds / 60.0).round().max(1.0) as u32;
    let (minutes, hours) = (t(s, "分钟", "分鐘"), t(s, "小时", "小時"));
    if m < 60 { format!("{m}{minutes}") } else if m.is_multiple_of(60) { format!("{}{hours}", m / 60) } else { format!("{}{hours}{}{minutes}", m / 60, m % 60) }
}

pub fn say(v: &Voice, said: &Say) -> String {
    let s = script(v);
    match said {
        Say::Start { meters, seconds, depart, .. } => {
            let km = Amount::Km(((meters / 1000.0).round().max(1.0) * 2.0) as u32);
            let length = if depart.units.metric() { amount(s, km) } else { amount(s, Amount::of(*meters, depart.units)) };
            format!("{}，{}{length}，{}{}。", t(s, "开始导航", "開始導航"), t(s, "全程", "全程"), t(s, "大约需要", "大約需要"), duration(s, *seconds))
        }
        Say::Ahead { at, act, then } => {
            let lead = match at {
                Some(a) => format!("{}{}，", t(s, "前方", "前方"), amount(s, *a)),
                None if matches!(act.kind, Kind::Arrive(_)) => String::new(),
                None => t(s, "请", "請").into(),
            };
            let mut out = format!("{lead}{}", clause(s, act, at.is_some()));
            if at.is_some()
                && let Some(l) = act.lanes
            {
                out.push_str(&format!("，{}", lanes(s, l)));
            }
            if let Some(n) = then {
                out.push_str(&format!("，{}{}", t(s, "随后", "隨後"), clause(s, n, true)));
            }
            out.push('。');
            out
        }
        Say::Follow { far, .. } => format!("{}{}。", t(s, "沿当前道路继续行驶", "沿目前道路繼續行駛"), amount(s, *far)),
        Say::Toll { at } => format!("{}{}{}。", t(s, "前方", "前方"), amount(s, *at), t(s, "有收费站", "有收費站")),
        Say::Rerouted => t(s, "已为您重新规划路线。", "已為您重新規劃路線。").into(),
    }
}
