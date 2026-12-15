//! A road's lanes as guidance reads them, one way along it: the lanes cars
//! may use, what each is marked for and signed to, which are reserved for
//! others, and whether lane changes are barred.
//!
//! Lane tags without a direction apply both ways on a two-way road, as OSRM
//! reads them; lane destinations only on a one-way road, as the wiki has it.

use crate::rosm::TagView;
use annaiki_route::file::{Legends, WAY_CENTRE_LANE, WAY_NO_CHANGE, WAY_SINGLE_TRACK};

#[derive(Clone, Debug, Default, PartialEq)]
pub struct Lanes {
    /// `turn:lanes` form, a lane each: empty where nothing marks them.
    pub turn: String,
    /// Each lane's destinations, as [`Legends`], `|` between; empty where
    /// none are signed.
    pub destinations: String,
    /// 0 where not known.
    pub count: u8,
    pub reserved: u16,
    pub flags: u8,
}

/// Access for cars, most general key first.
const CAR_KEYS: [&str; 4] = ["access", "vehicle", "motor_vehicle", "motorcar"];
/// Vehicles a lane can be reserved for.
const RESERVED_KEYS: [&str; 6] = ["bus", "psv", "taxi", "minibus", "share_taxi", "hov"];
/// Lane destination keys, by the kind of legend each gives, in
/// [`Legends::kinds`]' order.
const DESTINATION_KEYS: [&str; 5] =
    ["destination:lanes", "destination:street:lanes", "destination:ref:lanes", "destination:to:lanes", "destination:ref:to:lanes"];

fn car_access(v: &str) -> Option<bool> {
    match v.trim() {
        "no" | "private" | "agricultural" | "forestry" | "delivery" | "emergency" | "use_sidepath" => Some(false),
        "yes" | "designated" | "permissive" | "destination" | "customers" => Some(true),
        _ => None,
    }
}

/// The lanes going `backward` (against the way) or forward. `two_way`: it's
/// driven both ways; `left_hand`: traffic keeps left.
pub fn lanes(tags: &TagView, backward: bool, two_way: bool, left_hand: bool) -> Lanes {
    let way = if backward { "backward" } else { "forward" };
    // A lane tag for this way: its own, else the plain one.
    let get = |key: &str| tags.get(&format!("{key}:{way}")).or_else(|| tags.get(key));
    let conditional = |key: &str| tags.get(&format!("{key}:{way}:conditional")).or_else(|| tags.get(&format!("{key}:conditional")));
    let number = |v: Option<&str>| v.and_then(|v| v.trim().parse::<usize>().ok());

    // How many lanes the counts give.
    let tagged = match number(tags.get(&format!("lanes:{way}"))) {
        Some(n) => Some(n),
        None if !two_way => number(tags.get("lanes")),
        None => number(tags.get("lanes")).and_then(|total| {
            let centre = number(tags.get("lanes:both_ways")).unwrap_or(0);
            let rest = total.checked_sub(centre)?;
            (rest % 2 == 0 && rest > 0).then_some(rest / 2)
        }),
    };
    let tagged_turns = get("turn:lanes").is_some() || (get("turn").is_some() && tagged.is_some_and(|n| n > 0));
    let mut turn: Vec<String> = match get("turn:lanes") {
        Some(t) => t.split('|').map(str::to_owned).collect(),
        // The same for every lane.
        None => match (get("turn"), tagged) {
            (Some(t), Some(n)) if n > 0 => vec![t.to_owned(); n],
            _ => vec![String::new(); tagged.unwrap_or(0)],
        },
    };
    let mut destinations: Vec<Legends> = vec![Legends::default(); turn.len()];
    for (kind, key) in DESTINATION_KEYS.into_iter().enumerate() {
        let Some(v) = tags.get(&format!("{key}:{way}")).or(if two_way { None } else { tags.get(key) }) else { continue };
        let lanes: Vec<&str> = v.split('|').collect();
        if turn.is_empty() {
            turn = vec![String::new(); lanes.len()];
            destinations = vec![Legends::default(); lanes.len()];
        }
        if lanes.len() != turn.len() {
            continue;
        }
        for (d, l) in destinations.iter_mut().zip(lanes) {
            let d = d.kinds_mut().into_iter().nth(kind).unwrap();
            for item in l.split(';').map(str::trim).filter(|s| !s.is_empty() && *s != "none") {
                if !d.iter().any(|x| x == item) {
                    d.push(item.to_owned());
                }
            }
        }
    }
    let n = turn.len();
    // Each lane's access for cars, the most specific key deciding; and
    // which a car-specific key opens.
    let mut open: Vec<Option<bool>> = vec![None; n];
    for key in CAR_KEYS {
        let Some(v) = get(&format!("{key}:lanes")) else { continue };
        let values: Vec<&str> = v.split('|').collect();
        if values.len() == n {
            for (o, v) in open.iter_mut().zip(values) {
                *o = car_access(v).or(*o);
            }
        }
    }
    let mut closed: Vec<bool> = open.iter().map(|o| *o == Some(false)).collect();
    // Bike lanes listed among the lanes, which the lane count leaves out.
    if let Some(count) = tagged.filter(|&c| c < n) {
        let bike = get("bicycle:lanes").or_else(|| get("cycleway:lanes")).map(|v| v.split('|').map(str::trim).collect::<Vec<_>>());
        if let Some(bike) = bike.filter(|b| b.len() == n) {
            let mut excess = n - count;
            for i in 0..n {
                if excess > 0 && matches!(bike[i], "designated" | "lane" | "track") && open[i].is_none() && !closed[i] {
                    closed[i] = true;
                    excess -= 1;
                }
            }
        }
    }
    // Reserved for buses, carpools and the like, or closed to cars at
    // times.
    let mut reserved = vec![false; n];
    for key in RESERVED_KEYS {
        for v in [get(&format!("{key}:lanes")), conditional(&format!("{key}:lanes"))].into_iter().flatten() {
            let values: Vec<&str> = v.split('|').collect();
            if values.len() == n {
                for (r, v) in reserved.iter_mut().zip(values) {
                    let v = v.trim();
                    *r |= v.starts_with("designated") || v.starts_with("only");
                }
            }
        }
    }
    for key in CAR_KEYS {
        let Some(v) = conditional(&format!("{key}:lanes")) else { continue };
        let values: Vec<&str> = v.split('|').collect();
        if values.len() == n {
            for (r, v) in reserved.iter_mut().zip(values) {
                *r |= v.trim().starts_with("no");
            }
        }
    }
    let keep: Vec<usize> = (0..n).filter(|&i| !closed[i]).collect();
    let mut turn: Vec<String> = keep.iter().map(|&i| std::mem::take(&mut turn[i])).collect();
    let mut destinations: Vec<Legends> = keep.iter().map(|&i| std::mem::take(&mut destinations[i])).collect();
    let mut reserved: Vec<bool> = keep.iter().map(|&i| reserved[i]).collect();

    let mut flags = 0;
    if get("change:lanes").is_some_and(|v| v.split('|').any(|c| matches!(c.trim(), "no" | "not_left" | "not_right"))) {
        flags |= WAY_NO_CHANGE;
    }
    // A centre turn lane, the driver's side of the others.
    if two_way
        && let Some(centre) = tags.get("turn:lanes:both_ways").and_then(|v| v.split('|').next()).map(str::trim)
        && !matches!(centre, "" | "none")
        && tags.get("access:lanes:both_ways").and_then(car_access) != Some(false)
    {
        if turn.is_empty() {
            turn.push(String::new());
            destinations.push(Legends::default());
            reserved.push(false);
        }
        let at = if left_hand { turn.len() } else { 0 };
        turn.insert(at, centre.to_owned());
        destinations.insert(at, Legends::default());
        reserved.insert(at, false);
        flags |= WAY_CENTRE_LANE;
    }
    // One lane for both ways: a single-track road.
    if two_way && number(tags.get("lanes")) == Some(1) && tags.get(&format!("lanes:{way}")).is_none() {
        flags |= WAY_SINGLE_TRACK;
    }
    let signed = destinations.iter().any(|d| !d.is_empty());
    Lanes {
        turn: if tagged_turns || signed || flags & WAY_CENTRE_LANE != 0 { turn.join("|") } else { String::new() },
        destinations: if signed { destinations.iter().map(Legends::encode).collect::<Vec<_>>().join("|") } else { String::new() },
        count: if turn.is_empty() { 0 } else { turn.len().min(255) as u8 },
        reserved: reserved.iter().take(16).enumerate().fold(0, |a, (i, &r)| if r { a | 1 << i } else { a }),
        flags,
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::rosm::{Rosm, RosmWriter, Strings, Tag};

    /// Each way's lanes forward and back for each tag set (`k=v` pairs).
    fn read(ways: &[&[(&str, &str)]], two_way: bool, left_hand: bool) -> Vec<[Lanes; 2]> {
        let dir = tempdir();
        let path = dir.join("t.rosm");
        let strings = Strings::default();
        let mut w = RosmWriter::create(&path).unwrap();
        for (i, tags) in ways.iter().enumerate() {
            let t: Vec<Tag> = tags.iter().map(|(k, v)| Tag { key: strings.intern(k), value: strings.intern(v) }).collect();
            let range = w.push_tags(&t);
            w.push_way(i as i64 + 1, &[[0, 0], [1, 1]], None, range);
        }
        w.finish(strings).unwrap();
        let bytes = std::fs::read(&path).unwrap();
        let r = Rosm::new(&bytes).unwrap();
        let out = r.ways.iter().map(|w| {
            let t = r.tag_slice(w.tags);
            [lanes(&t, false, two_way, left_hand), lanes(&t, true, two_way, left_hand)]
        });
        let out = out.collect();
        std::fs::remove_dir_all(&dir).ok();
        out
    }

    fn tempdir() -> std::path::PathBuf {
        use std::sync::atomic::{AtomicU32, Ordering};
        static N: AtomicU32 = AtomicU32::new(0);
        let d = std::env::temp_dir().join(format!("lanes-test-{}-{}", std::process::id(), N.fetch_add(1, Ordering::Relaxed)));
        std::fs::create_dir_all(&d).unwrap();
        d
    }

    fn one(tags: &[(&str, &str)]) -> Lanes {
        read(&[tags], false, false).remove(0)[0].clone()
    }

    #[test]
    fn marked_lanes_as_tagged() {
        let l = one(&[("lanes", "3"), ("turn:lanes", "left|through|right")]);
        assert_eq!((l.turn.as_str(), l.count, l.reserved, l.flags), ("left|through|right", 3, 0, 0));
        // Unmarked, but there.
        assert_eq!(one(&[("lanes", "2"), ("turn:lanes", "none|")]).turn, "none|");
        // Counted only: nothing said of them.
        assert_eq!(one(&[("lanes", "2")]).turn, "");
        // `turn` for every lane.
        assert_eq!(one(&[("lanes", "2"), ("turn", "left")]).turn, "left|left");
    }

    #[test]
    fn closed_lanes_left_out() {
        // A bus-only left lane, closed to everything else.
        let l = one(&[("lanes", "3"), ("turn:lanes", "left||"), ("access:lanes", "no||"), ("bus:lanes", "designated|yes|yes")]);
        assert_eq!((l.turn.as_str(), l.count, l.reserved), ("|", 2, 0));
        // A bike lane among the lanes, which `lanes` doesn't count.
        let l = one(&[("lanes", "3"), ("turn:lanes", "left;through|through||right"), ("bicycle:lanes", "yes|yes|designated|yes")]);
        assert_eq!(l.turn, "left;through|through|right");
        // Closed by `vehicle:lanes`, opened for cars by nothing.
        let l = one(&[("lanes", "4"), ("turn:lanes", "left||||right"), ("vehicle:lanes", "yes|yes|yes|no|yes")]);
        assert_eq!(l.turn, "left|||right");
        // A car-specific key opens what a general one closes.
        let l = one(&[("lanes", "2"), ("turn:lanes", "left|right"), ("vehicle:lanes", "no|yes"), ("motor_vehicle:lanes", "yes|yes")]);
        assert_eq!(l.turn, "left|right");
    }

    #[test]
    fn reserved_lanes_kept() {
        let l = one(&[("lanes", "4"), ("turn:lanes", "slight_left|||"), ("hov:lanes", "designated|designated|yes|yes")]);
        assert_eq!((l.count, l.reserved), (4, 0b11));
        let l = one(&[("lanes", "2"), ("turn:lanes", "|right"), ("bus:lanes", "|designated")]);
        assert_eq!(l.reserved, 0b10);
        let l = one(&[("lanes", "2"), ("turn:lanes", "|right"), ("hov:lanes:conditional", "designated @ (Mo-Fr 06:00-09:00)|")]);
        assert_eq!(l.reserved, 0b01);
    }

    #[test]
    fn two_way_roads() {
        // Plain lane tags apply both ways; the plain lane count is both
        // ways' together.
        let [f, b] = read(&[&[("lanes", "4"), ("turn:lanes", "left|through;right")]], true, false).remove(0);
        assert_eq!((f.turn.as_str(), b.turn.as_str()), ("left|through;right", "left|through;right"));
        let [f, b] = read(&[&[("lanes", "4"), ("turn:lanes:forward", "left|")]], true, false).remove(0);
        assert_eq!((f.turn.as_str(), f.count, b.turn.as_str(), b.count), ("left|", 2, "", 2));
        // Lane destinations only where they say which way.
        let [f, _] = read(&[&[("lanes", "2"), ("destination:lanes", "A|B")]], true, false).remove(0);
        assert_eq!(f.destinations, "");
    }

    #[test]
    fn centre_turn_lane() {
        let tags: &[(&str, &str)] = &[("lanes", "3"), ("lanes:both_ways", "1"), ("turn:lanes:both_ways", "left")];
        let [f, b] = read(&[tags], true, false).remove(0);
        assert_eq!((f.turn.as_str(), f.count, f.flags), ("left|", 2, WAY_CENTRE_LANE));
        assert_eq!(b.turn, "left|");
        // On the right where traffic keeps left.
        let [f, _] = read(&[tags], true, true).remove(0);
        assert_eq!(f.turn, "|left");
        // With the lanes marked at the junction it ends at.
        let [f, _] = read(&[&[("lanes", "5"), ("lanes:both_ways", "1"), ("turn:lanes:both_ways", "left"), ("turn:lanes:forward", "through|through;right")]], true, false).remove(0);
        assert_eq!(f.turn, "left|through|through;right");
        // A painted median isn't one.
        let [f, _] = read(&[&[("lanes", "3"), ("turn:lanes:both_ways", "left"), ("access:lanes:both_ways", "no")]], true, false).remove(0);
        assert_eq!(f.flags & WAY_CENTRE_LANE, 0);
    }

    #[test]
    fn lane_destinations() {
        let l = one(&[
            ("lanes", "4"),
            ("destination:lanes", "Salzburg;Graz|Salzburg;Graz;Passau|Passau;Praha|Praha;Linz"),
            ("destination:ref:lanes", "A1|A1|A1;A7|A7"),
        ]);
        let lanes: Vec<Legends> = l.destinations.split('|').map(Legends::decode).collect();
        let v = |s: &[&str]| s.iter().map(|s| s.to_string()).collect::<Vec<_>>();
        assert_eq!(lanes[2], Legends { places: v(&["Passau", "Praha"]), refs: v(&["A1", "A7"]), ..Default::default() });
        assert_eq!(lanes.len(), 4);
        assert_eq!(l.turn, "|||");
        // Streets apart from places and routes.
        let l = one(&[("lanes", "2"), ("destination:ref:lanes", "AK 1 South|AK 1 North"), ("destination:street:lanes", "Sterling Highway|Sterling Highway")]);
        let left = Legends::decode(l.destinations.split('|').next().unwrap());
        assert_eq!(left, Legends { streets: v(&["Sterling Highway"]), refs: v(&["AK 1 South"]), ..Default::default() });
        // Signed but not counted.
        let l = one(&[("destination:lanes", "A|B")]);
        assert_eq!((l.count, l.destinations.as_str()), (2, "A|B"));
    }

    #[test]
    fn lane_changes_barred() {
        assert_eq!(one(&[("lanes", "3"), ("turn:lanes", "through|slight_right|slight_right"), ("change:lanes", "no|not_left|yes")]).flags, WAY_NO_CHANGE);
        assert_eq!(one(&[("lanes", "2"), ("change:lanes", "yes|yes")]).flags, 0);
    }

    #[test]
    fn single_track() {
        // One lane for both ways, each way's count unknown.
        let [f, b] = read(&[&[("lanes", "1")]], true, true).remove(0);
        assert_eq!((f.count, f.flags & WAY_SINGLE_TRACK, b.flags & WAY_SINGLE_TRACK), (0, WAY_SINGLE_TRACK, WAY_SINGLE_TRACK));
        // A lane each way isn't, nor a one-way road's one lane.
        let [f, _] = read(&[&[("lanes", "2")]], true, true).remove(0);
        assert_eq!(f.flags & WAY_SINGLE_TRACK, 0);
        assert_eq!(one(&[("lanes", "1")]).flags & WAY_SINGLE_TRACK, 0);
    }
}
