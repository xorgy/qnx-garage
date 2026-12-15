use annaiki_tilegen::{build, exits, geom, ingest, region, rosm, routes, routing, search, signs, stats};

use std::path::PathBuf;

fn usage() -> ! {
    eprintln!(
        "usage:\n  tilegen ingest <in.osm.pbf> <out.rosm> [--bbox minlon,minlat,maxlon,maxlat | --poly region.poly] [--margin degrees]\n  \
         tilegen sort <file.rosm>\n  \
         tilegen stats <archive.akt> [--zoom z]\n  \
         tilegen compare <a.akt> <b.akt>\n  \
         tilegen exits <in.rosm> [corridor filter, e.g. I96]\n  \
         tilegen find <in.rosm> <name substring | key=value> [--bbox ...]\n  \
         tilegen route <in.rosm> <out.akr>\n  \
         tilegen search <in.rosm> <in.akr> <out.aks> [--level 2]\n  \
         tilegen build <in.rosm> <out.akt> [--zooms 2,4,6,8,10,12,14] [--level 9] [--font label.ttf,fallback.otf,...] [--signs dir] [--fhwa dir] [--populations population.tsv]"
    );
    std::process::exit(2)
}

fn main() {
    // Accept `--flag=value` as well as `--flag value`.
    let args: Vec<String> = std::env::args()
        .skip(1)
        .flat_map(|a| match a.split_once('=') {
            Some((f, v)) if a.starts_with("--") => vec![f.to_owned(), v.to_owned()],
            _ => vec![a],
        })
        .collect();
    let flag = |name: &str| args.iter().position(|a| a == name).and_then(|i| args.get(i + 1)).cloned();
    let positional: Vec<&String> = {
        let mut v = Vec::new();
        let mut i = 0;
        while i < args.len() {
            if args[i].starts_with("--") { i += 2 } else { v.push(&args[i]); i += 1 }
        }
        v
    };
    match positional.first().map(|s| s.as_str()) {
        Some("ingest") if positional.len() == 3 => {
            let margin = flag("--margin").map_or(0.15, |s| s.parse().unwrap_or_else(|_| usage()));
            let region = match (flag("--bbox"), flag("--poly")) {
                (Some(b), None) => Some(region::Region::rect(ingest::Bbox::parse(&b).unwrap_or_else(|| usage()), margin)),
                (None, Some(p)) => {
                    let text = std::fs::read_to_string(&p).unwrap_or_else(|e| panic!("{p}: {e}"));
                    Some(region::Region::poly(&text, margin).unwrap_or_else(|| panic!("{p}: not a polygon file")))
                }
                (None, None) => None,
                _ => usage(),
            };
            ingest::ingest(&PathBuf::from(positional[1]), &PathBuf::from(positional[2]), region.as_ref());
        }
        Some("sort") if positional.len() == 2 => {
            let path = PathBuf::from(positional[1]);
            let sorted = path.with_extension("sorted.tmp");
            rosm::sort(&path, &sorted).expect("sort rosm");
            std::fs::rename(&sorted, &path).expect("replace rosm");
        }
        Some("build") if positional.len() == 3 => {
            let num = |name: &str, default: i32| flag(name).map_or(default, |s| s.parse().unwrap_or_else(|_| usage()));
            let zooms: Vec<u8> = flag("--zooms")
                .unwrap_or_else(|| "2,4,6,8,10,12,14".into())
                .split(',')
                .map(|z| z.trim().parse().unwrap_or_else(|_| usage()))
                .collect();
            if zooms.is_empty() || zooms.windows(2).any(|w| w[0] >= w[1]) {
                usage();
            }
            let opts = build::Options {
                zooms,
                level: num("--level", 9),
                fonts: flag("--font").map_or_else(build::default_fonts, |f| f.split(',').map(PathBuf::from).collect()),
                signvecs: flag("--signs").map(PathBuf::from).unwrap_or_else(|| home("Downloads/osm-proc/signvecs")),
                fhwa_fonts: flag("--fhwa").map(PathBuf::from).unwrap_or_else(|| home("src/roadgeek-fonts")),
                populations: Some(flag("--populations").map_or_else(annaiki_tilegen::places::Populations::default_path, PathBuf::from)),
            };
            build::build(&PathBuf::from(positional[1]), &PathBuf::from(positional[2]), &opts);
        }
        Some("route") if positional.len() == 3 => routing::build(&PathBuf::from(positional[1]), &PathBuf::from(positional[2])),
        Some("search") if positional.len() == 4 => {
            let level = flag("--level").map_or(2, |l| l.parse().unwrap_or_else(|_| usage()));
            search::build(&PathBuf::from(positional[1]), &PathBuf::from(positional[2]), &PathBuf::from(positional[3]), level)
        }
        Some("signs-debug") if positional.len() == 3 => {
            signs::debug(&PathBuf::from(positional[1]), positional[2].parse().unwrap_or_else(|_| usage()))
        }
        Some("exits") if positional.len() >= 2 => {
            let file = std::fs::File::open(positional[1]).expect("open rosm");
            let map = unsafe { memmap2::Mmap::map(&file) }.expect("map rosm");
            let r = rosm::Rosm::new(&map).expect("parse rosm");
            let data = exits::extract(&r, &routes::way_routes(&r));
            exits::print(&data, positional.get(2).map_or("", |s| s.as_str()));
        }
        Some("stats") if positional.len() == 2 => {
            let zoom = flag("--zoom").map(|z| z.parse().unwrap_or_else(|_| usage()));
            stats::stats(&PathBuf::from(positional[1]), zoom)
        }
        Some("compare") if positional.len() == 3 => stats::compare(&PathBuf::from(positional[1]), &PathBuf::from(positional[2])),
        Some("rel") if positional.len() == 3 => rel(&PathBuf::from(positional[1]), positional[2].parse().unwrap_or_else(|_| usage())),
        Some("find") if positional.len() == 3 => {
            let bbox = flag("--bbox").map(|s| ingest::Bbox::parse(&s).unwrap_or_else(|| usage()));
            find(&PathBuf::from(positional[1]), positional[2], bbox)
        }
        _ => usage(),
    }
}

/// Print features whose name contains `pattern` (or with tag `k=v`, when
/// it has an `=`), optionally only those starting in a bbox.
fn find(path: &std::path::Path, pattern: &str, bbox: Option<ingest::Bbox>) {
    let file = std::fs::File::open(path).expect("open rosm");
    let map = unsafe { memmap2::Mmap::map(&file) }.expect("map rosm");
    let r = rosm::Rosm::new(&map).expect("parse rosm");
    let tag = pattern.split_once('=');
    let show = |kind: &str, id: i64, c: [i32; 2], tags: rosm::TagView| {
        if bbox.is_some_and(|b| !b.contains(c)) {
            return;
        }
        let hit = match tag {
            Some((k, v)) => tags.is(k, v),
            None => tags.get("name").is_some_and(|n| n.contains(pattern)),
        };
        if hit {
            let all: Vec<String> = tags.iter().map(|(k, v)| format!("{k}={v}")).collect();
            println!("{kind} {id} at {:.5},{:.5}: {}", c[0] as f64 * 1e-7, c[1] as f64 * 1e-7, all.join(" "));
        }
    };
    for n in r.nodes {
        show("node", n.id, n.coord, r.tag_slice(n.tags));
    }
    for w in r.ways {
        show("way", w.id, r.way_coords(w)[0], r.tag_slice(w.tags));
    }
    for rel in r.relations {
        let c = r.members[rel.members[0] as usize..rel.members[1] as usize]
            .first()
            .map_or([0, 0], |m| r.way_coords(&r.ways[m.way as usize])[0]);
        show("relation", rel.id, c, r.tag_slice(rel.tags));
    }
}

/// Report how a multipolygon relation's rings assemble.
fn rel(path: &std::path::Path, id: i64) {
    let file = std::fs::File::open(path).expect("open rosm");
    let map = unsafe { memmap2::Mmap::map(&file) }.expect("map rosm");
    let r = rosm::Rosm::new(&map).expect("parse rosm");
    let Some(rel) = r.relations.iter().find(|x| x.id == id) else {
        println!("relation {id} not present");
        return;
    };
    let members = &r.members[rel.members[0] as usize..rel.members[1] as usize];
    for role in ["outer", "inner"] {
        let ways: Vec<&[[i32; 2]]> =
            members.iter().filter(|m| (r.str(m.role) == "inner") == (role == "inner")).map(|m| r.way_coords(&r.ways[m.way as usize])).collect();
        let (rings, open) = geom::assemble(&ways);
        println!("{role}: {} ways, {} closed rings, {} open chains", ways.len(), rings.len(), open.len());
        for c in open.iter().take(6) {
            let (a, b) = (c[0], c[c.len() - 1]);
            println!("  open chain of {} points: {:.4},{:.4} .. {:.4},{:.4}", c.len(), a[0] as f64 * 1e-7, a[1] as f64 * 1e-7, b[0] as f64 * 1e-7, b[1] as f64 * 1e-7);
        }
    }
}

fn home(rel: &str) -> PathBuf {
    PathBuf::from(std::env::var("HOME").unwrap_or_default()).join(rel)
}
