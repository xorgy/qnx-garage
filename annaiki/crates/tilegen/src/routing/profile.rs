//! The car profile: which roads a car may drive, which way, and how fast,
//! from their tags; and what at a node slows or stops it.
//!
//! Speeds are what a car averages along a road between its junctions, not
//! its limit: a posted limit is discounted (more on lesser roads, where
//! traffic and driveways slow it), and without one the road's class sets a
//! default. Delays at junctions are the turns' to add (see `graph`).

use crate::rosm::TagView;
use annaiki_route::file::*;

pub struct WayProfile {
    pub class: u8,
    pub flags: u16,
    /// km/h forward and backward along the way; 0 where it can't be driven
    /// that way.
    pub speed: [u8; 2],
    /// The posted limit each way, km/h (the advisory speed where lower);
    /// 0 where none is posted.
    pub posted: [u8; 2],
    /// A ferry's crossing time, seconds, when it's tagged.
    pub duration: Option<f32>,
}

/// Default speeds (km/h) by `highway` value, without a posted limit.
fn class_of(highway: &str) -> Option<(u8, bool, f32)> {
    Some(match highway {
        "motorway" => (CLASS_MOTORWAY, false, 100.0),
        "motorway_link" => (CLASS_MOTORWAY, true, 50.0),
        "trunk" => (CLASS_TRUNK, false, 85.0),
        "trunk_link" => (CLASS_TRUNK, true, 40.0),
        "primary" => (CLASS_PRIMARY, false, 65.0),
        "primary_link" => (CLASS_PRIMARY, true, 30.0),
        "secondary" => (CLASS_SECONDARY, false, 55.0),
        "secondary_link" => (CLASS_SECONDARY, true, 25.0),
        "tertiary" => (CLASS_TERTIARY, false, 45.0),
        "tertiary_link" => (CLASS_TERTIARY, true, 20.0),
        "unclassified" | "road" => (CLASS_UNCLASSIFIED, false, 35.0),
        "residential" => (CLASS_RESIDENTIAL, false, 25.0),
        "living_street" => (CLASS_LIVING_STREET, false, 10.0),
        "service" => (CLASS_SERVICE, false, 15.0),
        "track" => (CLASS_TRACK, false, 15.0),
        _ => return None,
    })
}

/// What an access value means for a car.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum Access {
    Open,
    /// Local traffic only.
    Destination,
    /// Private, customers, deliveries: only to get somewhere on it.
    Private,
    Closed,
}

fn access_value(v: &str) -> Option<Access> {
    Some(match v {
        "yes" | "permissive" | "designated" | "official" => Access::Open,
        "destination" => Access::Destination,
        "private" | "customers" | "delivery" | "permit" | "residents" => Access::Private,
        "no" | "agricultural" | "forestry" | "emergency" | "military" | "psv" | "bus" | "hov" | "discouraged" | "use_sidepath" => {
            Access::Closed
        }
        _ => return None,
    })
}

/// Access for a car: the most specific tag that says.
pub fn access(tags: &TagView) -> Option<Access> {
    ["motorcar", "motor_vehicle", "vehicle", "access"].iter().find_map(|k| tags.get(k).and_then(access_value))
}

/// A speed tag in km/h: "50", "30 mph", "50;30" (the first).
pub fn parse_speed(v: &str) -> Option<f32> {
    let v = v.split(';').next()?.trim();
    if v == "none" {
        return Some(130.0);
    }
    let (num, mph) = match v.strip_suffix("mph") {
        Some(n) => (n.trim(), true),
        None => (v.strip_suffix("km/h").unwrap_or(v).trim(), false),
    };
    let n: f32 = num.parse().ok()?;
    (n > 0.0).then_some(if mph { n * 1.609_344 } else { n })
}

/// A crossing time, "1:30", "01:30:00" or minutes, in seconds.
fn parse_duration(v: &str) -> Option<f32> {
    let parts: Vec<f32> = v.split(':').map(|p| p.trim().parse().ok()).collect::<Option<_>>()?;
    Some(match parts[..] {
        [m] => m * 60.0,
        [h, m] => h * 3600.0 + m * 60.0,
        [h, m, s] => h * 3600.0 + m * 60.0 + s,
        _ => return None,
    })
}

/// The slowest a surface allows, km/h, and whether it's unpaved.
fn surface(v: &str) -> Option<(f32, bool)> {
    Some(match v {
        "compacted" => (60.0, true),
        "fine_gravel" => (50.0, true),
        "gravel" | "pebblestone" => (40.0, true),
        "unpaved" | "dirt" | "earth" | "ground" => (30.0, true),
        "wood" => (20.0, true),
        "grass" | "grass_paver" | "mud" | "sand" => (10.0, true),
        "sett" | "cobblestone" | "unhewn_cobblestone" => (30.0, false),
        "paving_stones" => (40.0, false),
        _ => return None,
    })
}

/// Which ways it's one way: 1 forward only, -1 backward only, 0 both, None
/// for neither (reversible: which way varies).
fn oneway(tags: &TagView, highway: &str) -> Option<i8> {
    Some(match tags.get("oneway") {
        Some("yes" | "true" | "1") => 1,
        Some("-1" | "reverse") => -1,
        Some("reversible") => return None,
        Some("no" | "false" | "0" | "alternating") => 0,
        _ if matches!(highway, "motorway" | "motorway_link") => 1,
        _ if matches!(tags.get("junction"), Some("roundabout" | "circular")) => 1,
        _ => 0,
    })
}

pub fn way(tags: &TagView) -> Option<WayProfile> {
    // Ferries carrying cars.
    if tags.is("route", "ferry") {
        let car = ["motorcar", "motor_vehicle", "vehicle"].iter().find_map(|k| tags.get(k).and_then(access_value));
        if car != Some(Access::Open) && car != Some(Access::Destination) {
            return None;
        }
        return Some(WayProfile { class: CLASS_FERRY, flags: 0, speed: [15, 15], posted: [0, 0], duration: tags.get("duration").and_then(parse_duration) });
    }
    let highway = tags.get("highway")?;
    let (class, link, mut speed) = class_of(highway)?;
    let mut flags = if link { EDGE_LINK } else { 0 };
    let access = access(tags);
    match access {
        Some(Access::Closed) => return None,
        Some(Access::Destination) => flags |= EDGE_DESTINATION,
        Some(Access::Private) => flags |= EDGE_PRIVATE,
        _ => {}
    }
    match highway {
        // Tracks only where cars are explicitly let on.
        "track" if access.is_none() => return None,
        "service" => match tags.get("service") {
            Some("emergency_access") => return None,
            Some("parking_aisle" | "driveway" | "drive-through") => speed = 8.0,
            Some("alley") => speed = 12.0,
            _ => {}
        },
        _ => {}
    }
    let dir = oneway(tags, highway)?;
    if matches!(tags.get("junction"), Some("roundabout" | "circular")) {
        flags |= EDGE_ROUNDABOUT;
    }
    if tags.is("toll", "yes") {
        flags |= EDGE_TOLL;
    }
    if class == CLASS_MOTORWAY || (class == CLASS_TRUNK && (tags.is("motorroad", "yes") || tags.is("expressway", "yes"))) {
        flags |= EDGE_LIMITED_ACCESS;
    }
    if tags.get("tunnel").is_some_and(|t| t != "no") {
        flags |= EDGE_TUNNEL;
    }
    if tags.get("bridge").is_some_and(|t| t != "no") {
        flags |= EDGE_BRIDGE;
    }
    // A posted limit, discounted: freeways are driven close to theirs,
    // other roads well under, between their junctions' delays.
    let posted = |key: &str| tags.get(key).and_then(parse_speed);
    let factor = if matches!(class, CLASS_MOTORWAY | CLASS_TRUNK) && !link { 0.9 } else { 0.8 };
    let mut each = [speed; 2];
    let mut limit = [0.0f32; 2];
    for (i, key) in ["maxspeed:forward", "maxspeed:backward"].iter().enumerate() {
        if let Some(s) = posted(key).or_else(|| posted("maxspeed")) {
            each[i] = s * factor;
            limit[i] = s;
        }
    }
    if let Some(a) = posted("maxspeed:advisory") {
        each = each.map(|s| s.min(a));
        limit = limit.map(|s| if s > 0.0 { s.min(a) } else { a });
    }
    if let Some((cap, unpaved)) = tags.get("surface").and_then(surface) {
        each = each.map(|s| s.min(cap));
        if unpaved {
            flags |= EDGE_UNPAVED;
        }
    }
    let kmh = |s: f32| s.round().clamp(1.0, 255.0) as u8;
    let speed = match dir {
        1 => [kmh(each[0]), 0],
        -1 => [0, kmh(each[1])],
        _ => [kmh(each[0]), kmh(each[1])],
    };
    let posted = limit.map(|s| if s > 0.0 { kmh(s) } else { 0 });
    Some(WayProfile { class, flags, speed, posted, duration: None })
}

/// What a node does to a car passing it.
#[derive(Default, Clone, Copy)]
pub struct NodeProfile {
    /// `VERTEX_*` flags.
    pub flags: u8,
    /// Applies only one way along the way it's on: 1 forward, -1 backward.
    pub direction: i8,
    /// A toll booth.
    pub toll: bool,
}

pub fn node(tags: &TagView) -> NodeProfile {
    let mut p = NodeProfile::default();
    match tags.get("highway") {
        Some("traffic_signals") => p.flags |= VERTEX_SIGNALS,
        Some("stop") => p.flags |= VERTEX_STOP,
        Some("give_way") => p.flags |= VERTEX_GIVE_WAY,
        Some("mini_roundabout") => p.flags |= VERTEX_MINI_ROUNDABOUT,
        _ => {}
    }
    if let Some(b) = tags.get("barrier") {
        let closed = access(tags) == Some(Access::Closed);
        match b {
            "toll_booth" => {
                p.flags |= VERTEX_SLOW;
                p.toll = true;
            }
            "gate" | "lift_gate" | "swing_gate" | "sliding_gate" | "border_control" | "sally_port" | "entrance" | "cattle_grid"
                if !closed =>
            {
                p.flags |= VERTEX_SLOW
            }
            // Open structures cars pass through or under.
            "height_restrictor" | "arch" | "no" | "kerb" if !closed => {}
            _ => p.flags |= VERTEX_BARRIER,
        }
    }
    p.direction = match tags.get("traffic_signals:direction").or(tags.get("direction")) {
        Some("forward") => 1,
        Some("backward") => -1,
        _ => 0,
    };
    p
}

/// Whether traffic keeps left at a coordinate: the places that do, among
/// those a map of North America, Europe or Japan reaches.
pub fn left_hand(c: [i32; 2]) -> bool {
    const LEFT: [[f64; 4]; 5] = [
        // Japan.
        [122.0, 24.0, 154.0, 46.0],
        // Great Britain and Ireland.
        [-11.0, 49.8, 2.0, 61.0],
        // Malta, Cyprus.
        [14.1, 35.7, 14.7, 36.1],
        [32.2, 34.5, 34.7, 35.8],
        // The US Virgin Islands.
        [-65.1, 17.6, -64.5, 18.5],
    ];
    let (x, y) = (c[0] as f64 * 1e-7, c[1] as f64 * 1e-7);
    LEFT.iter().any(|b| x >= b[0] && x <= b[2] && y >= b[1] && y <= b[3])
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn speeds() {
        assert_eq!(parse_speed("50"), Some(50.0));
        assert!((parse_speed("30 mph").unwrap() - 48.28).abs() < 0.01);
        assert_eq!(parse_speed("60;50"), Some(60.0));
        assert_eq!(parse_speed("RU:urban"), None);
        assert_eq!(parse_duration("1:30"), Some(5400.0));
        assert_eq!(parse_duration("45"), Some(2700.0));
    }
}
