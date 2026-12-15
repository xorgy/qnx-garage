//! Turn restrictions (`type=restriction`), for cars.
//!
//! Over a via node, a restriction is a turn removed (`no_*`) or the only one
//! kept (`only_*`). Over via ways, it's a sequence: from, along the via ways,
//! then to. The via segments are copied, the from segment's turn onto the
//! first redirected to its copy, and the copies keep every onward turn but
//! the forbidden one (or only the mandated one), so the sequence is
//! forbidden (or forced) while each segment stays drivable on its own.

use super::graph::{self, Network, TurnTmp};
use crate::rosm::Rosm;
use std::collections::{HashMap, HashSet};

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
enum Kind {
    Left,
    Right,
    Straight,
    UTurn,
    /// `no_entry`, `no_exit`: any turn between the members.
    Any,
}

/// What a restriction value forbids or mandates, for cars: `(only, kind)`.
fn parse(value: &str) -> Option<(bool, Kind)> {
    let (only, rest) = if let Some(r) = value.strip_prefix("only_") {
        (true, r)
    } else {
        (false, value.strip_prefix("no_")?)
    };
    let kind = match rest {
        "left_turn" => Kind::Left,
        "right_turn" => Kind::Right,
        "straight_on" => Kind::Straight,
        "u_turn" => Kind::UTurn,
        "entry" | "exit" => Kind::Any,
        _ => return None,
    };
    Some((only, kind))
}

/// Whether a turn of `angle` degrees (positive right) is of the kind.
fn fits(kind: Kind, angle: f64, uturn: bool) -> bool {
    match kind {
        Kind::Left => angle < -20.0 && !uturn,
        Kind::Right => angle > 20.0 && !uturn,
        Kind::Straight => angle.abs() < 50.0,
        Kind::UTurn => uturn || angle.abs() > 120.0,
        Kind::Any => true,
    }
}

#[derive(Default, Debug)]
pub struct Stats {
    pub via_node: usize,
    pub via_way: usize,
    pub skipped: usize,
}

pub fn apply(rosm: &Rosm, net: &mut Network) -> Stats {
    let mut stats = Stats::default();
    // Restrictions for cars, and the ways they name.
    struct Restriction {
        only: bool,
        kind: Kind,
        from: Vec<u32>,
        via_ways: Vec<u32>,
        via_node: Option<i64>,
        to: Vec<u32>,
    }
    let mut list = Vec::new();
    for (ri, r) in rosm.relations.iter().enumerate() {
        let tags = rosm.tag_slice(r.tags);
        if !tags.is("type", "restriction") {
            continue;
        }
        let Some(value) = tags.get("restriction:motorcar").or(tags.get("restriction:motor_vehicle")).or(tags.get("restriction")) else {
            continue;
        };
        if tags.get("except").is_some_and(|e| e.split(';').any(|x| matches!(x.trim(), "motorcar" | "motor_vehicle"))) {
            continue;
        }
        let Some((only, kind)) = parse(value) else { continue };
        let members = &rosm.members[r.members[0] as usize..r.members[1] as usize];
        let role = |m: &crate::rosm::Member| rosm.str(m.role);
        let ways = |want: &str| members.iter().filter(|m| role(m) == want).map(|m| m.way).collect::<Vec<u32>>();
        let via_node = rosm.relation_nodes(ri as u32).iter().find(|m| rosm.str(m.role) == "via").map(|m| m.id);
        list.push(Restriction { only, kind, from: ways("from"), via_ways: ways("via"), via_node, to: ways("to") });
    }
    // The edges of each way named.
    let named: HashSet<u32> = list.iter().flat_map(|r| r.from.iter().chain(&r.via_ways).chain(&r.to).copied()).collect();
    let mut way_edges: HashMap<u32, Vec<u32>> = HashMap::new();
    for (e, &(way, _, _)) in net.edge_way.iter().enumerate() {
        if named.contains(&way) {
            way_edges.entry(way).or_default().push(e as u32);
        }
    }
    let edges_of = |ways: &[u32]| -> Vec<u32> { ways.iter().flat_map(|w| way_edges.get(w).into_iter().flatten().copied()).collect() };

    // The turns at every vertex a restriction names or might, by (from,
    // to), and which are gone.
    let mut at: Vec<u32> = Vec::new();
    for r in &list {
        if let Some(id) = r.via_node
            && let Ok(v) = net.vertex_ids.binary_search(&id)
        {
            at.push(v as u32);
        }
        if !r.via_ways.is_empty() {
            for e in edges_of(&r.from).into_iter().chain(edges_of(&r.via_ways)).chain(edges_of(&r.to)) {
                at.push(net.edges[e as usize].from);
                at.push(net.edges[e as usize].to);
            }
        }
    }
    at.sort_unstable();
    at.dedup();
    let turns = graph::turns_at(net, &at);
    let mut gone = vec![false; turns.len()];
    let mut added: Vec<TurnTmp> = Vec::new();
    let turns_from = |turns: &[TurnTmp], s: u32| {
        let a = turns.partition_point(|t| t.from < s);
        a..a + turns[a..].partition_point(|t| t.from == s)
    };

    // A segment of `edge` into or out of `v`.
    let into = |net: &Network, edge: u32, v: u32| -> Option<u32> {
        [2 * edge, 2 * edge + 1].into_iter().find(|&s| net.drivable(s) && net.ends(s).1 == v)
    };
    let out_of = |net: &Network, edge: u32, v: u32| -> Option<u32> {
        [2 * edge, 2 * edge + 1].into_iter().find(|&s| net.drivable(s) && net.ends(s).0 == v)
    };

    for r in &list {
        if let Some(id) = r.via_node {
            let Ok(v) = net.vertex_ids.binary_search(&id) else {
                stats.skipped += 1;
                continue;
            };
            let v = v as u32;
            let froms: Vec<u32> = edges_of(&r.from).into_iter().filter_map(|e| into(net, e, v)).collect();
            let tos: Vec<u32> = edges_of(&r.to).into_iter().filter_map(|e| out_of(net, e, v)).collect();
            // The pairs of the restriction's kind, if any are; a way running
            // through the via node approaches it from both sides, and only
            // one of them makes the named turn.
            let mut pairs: Vec<(u32, u32, usize)> = Vec::new();
            for &f in &froms {
                let range = turns_from(&turns, f);
                for &to in &tos {
                    if let Some(i) = range.clone().find(|&i| turns[i].to == to) {
                        pairs.push((f, to, i));
                    }
                }
            }
            let fitting: Vec<(u32, u32, usize)> = pairs
                .iter()
                .copied()
                .filter(|&(_, _, i)| fits(r.kind, turns[i].angle as f64, turns[i].to == turns[i].from ^ 1))
                .collect();
            let chosen = if fitting.is_empty() { pairs } else { fitting };
            if chosen.is_empty() {
                stats.skipped += 1;
                continue;
            }
            for &(f, to, i) in &chosen {
                if r.only {
                    for j in turns_from(&turns, f) {
                        if !chosen.iter().any(|c| c.0 == f && turns[j].to == c.1) {
                            gone[j] = true;
                        }
                    }
                } else {
                    let _ = to;
                    gone[i] = true;
                }
            }
            stats.via_node += 1;
        } else if !r.via_ways.is_empty() {
            match via_way(net, &turns, r.only, &edges_of(&r.from), &edges_of(&r.via_ways), &edges_of(&r.to), &mut gone, &mut added) {
                true => stats.via_way += 1,
                false => stats.skipped += 1,
            }
        } else {
            stats.skipped += 1;
        }
    }
    net.forbid = turns.iter().zip(&gone).filter(|(_, g)| **g).map(|(t, _)| [t.from, t.to]).collect();
    net.extra = added.iter().map(|t| [t.from, t.to]).collect();
    net.extra.sort_unstable();
    net.extra.dedup();
    stats
}

/// Apply one via-way restriction by copying the via segments.
#[allow(clippy::too_many_arguments)]
fn via_way(net: &mut Network, turns: &[TurnTmp], only: bool, from: &[u32], via: &[u32], to: &[u32], gone: &mut [bool], added: &mut Vec<TurnTmp>) -> bool {
    // Where the from way meets the via ways, and its segment into there.
    let ends = |e: u32| (net.edges[e as usize].from, net.edges[e as usize].to);
    let via_vertices: HashSet<u32> = via.iter().flat_map(|&e| [ends(e).0, ends(e).1]).collect();
    let Some((f, a)) = from.iter().find_map(|&e| {
        [2 * e, 2 * e + 1].into_iter().filter(|&s| net.drivable(s)).find_map(|s| {
            let (_, b) = net.ends(s);
            via_vertices.contains(&b).then_some((s, b))
        })
    }) else {
        return false;
    };
    // Along the via segments from there to where a to segment leaves.
    let to_out: Vec<(u32, u32)> = to
        .iter()
        .flat_map(|&e| [2 * e, 2 * e + 1])
        .filter(|&s| net.drivable(s))
        .map(|s| (net.ends(s).0, s))
        .collect();
    let mut path: Vec<u32> = Vec::new();
    let mut at = a;
    let mut used = HashSet::new();
    let t = loop {
        if !path.is_empty()
            && let Some(&(_, t)) = to_out.iter().find(|&&(v, _)| v == at)
        {
            break t;
        }
        let next = via.iter().flat_map(|&e| [2 * e, 2 * e + 1]).find(|&s| net.drivable(s) && net.ends(s).0 == at && !used.contains(&(s / 2)));
        let Some(s) = next else { return false };
        used.insert(s / 2);
        path.push(s);
        at = net.ends(s).1;
        if path.len() > via.len() + 4 {
            return false;
        }
    };
    let find = |turns: &[TurnTmp], a: u32, b: u32| {
        let i = turns.partition_point(|x| (x.from, x.to) < (a, b));
        (i < turns.len() && turns[i].from == a && turns[i].to == b).then_some(i)
    };
    let Some(entry) = find(turns, f, path[0]) else { return false };
    if gone[entry] {
        return false;
    }
    // Copies, and the entry redirected to the first.
    let copies: Vec<u32> = path
        .iter()
        .map(|&p| {
            let c = net.segments() as u32;
            net.copies.push(p);
            c
        })
        .collect();
    gone[entry] = true;
    added.push(TurnTmp { to: copies[0], ..turns[entry] });
    let m = path.len();
    for i in 0..m {
        let a = turns.partition_point(|x| x.from < path[i]);
        for j in a..turns.len() {
            let turn = turns[j];
            if turn.from != path[i] {
                break;
            }
            if gone[j] {
                continue;
            }
            let to = if i + 1 < m {
                if turn.to == path[i + 1] {
                    Some(copies[i + 1])
                } else if only {
                    None
                } else {
                    Some(turn.to)
                }
            } else if (turn.to == t) == only {
                Some(turn.to)
            } else {
                None
            };
            if let Some(to) = to {
                added.push(TurnTmp { from: copies[i], to, ..turn });
            }
        }
    }
    true
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn values() {
        assert_eq!(parse("no_left_turn"), Some((false, Kind::Left)));
        assert_eq!(parse("only_straight_on"), Some((true, Kind::Straight)));
        assert_eq!(parse("no_entry"), Some((false, Kind::Any)));
        assert_eq!(parse("give_way"), None);
        assert!(fits(Kind::Left, -90.0, false));
        assert!(!fits(Kind::Left, 90.0, false));
        assert!(fits(Kind::UTurn, 10.0, true));
    }
}
