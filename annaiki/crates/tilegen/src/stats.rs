//! Where an archive's bytes go: per zoom, and per payload section.

use annaiki_format::archive::Archive;
use annaiki_format::class::{FillClass, LabelClass, LineClass};
use annaiki_format::tile::{Batch, KIND_FILL, TileHeader, TileId, TileView};
use rayon::prelude::*;
use std::collections::{BTreeMap, HashSet};

#[derive(Default, Clone)]
struct Tally {
    tiles: usize,
    raw: u64,
    stored: u64,
}

/// Raw bytes and attributed stored bytes, per section.
type Sections = BTreeMap<String, (u64, f64)>;

fn sections(raw: &[u8], stored: usize, level: i32) -> Sections {
    let Some(view) = TileView::new(raw) else { return Sections::new() };
    let mut groups: BTreeMap<String, Vec<u8>> = BTreeMap::new();
    let mut put = |name: String, bytes: &[u8]| groups.entry(name).or_default().extend_from_slice(bytes);
    let tables = size_of::<TileHeader>() + std::mem::size_of_val(view.batches);
    put("tables".into(), &raw[..tables]);
    for b in view.batches {
        let pts = &raw[b.points_offset as usize..b.points_offset as usize + b.point_count as usize * 4];
        if b.kind == KIND_FILL {
            let class = FillClass::from_u8(b.class).map_or("?".into(), |c| format!("{c:?}"));
            put(format!("fill {class} points"), pts);
            put(format!("fill {class} indices"), &raw[b.index_offset as usize..b.index_offset as usize + b.index_count as usize * 2]);
        } else {
            let class = LineClass::from_u8(b.class).map_or("?".into(), |c| format!("{c:?}"));
            put(format!("line {class}"), pts);
        }
    }
    let labels_offset = view.gpu_size;
    put("label table".into(), &raw[labels_offset..labels_offset + std::mem::size_of_val(view.labels)]);
    let (mut runs, mut paths) = (HashSet::new(), HashSet::new());
    for l in view.labels {
        // A shield's "glyphs" are its route list's bytes, counted in bytes.
        let shield = l.class == LabelClass::Shield as u8;
        if l.glyph_count > 0 && runs.insert(l.glyphs_offset) {
            if shield {
                let start = l.glyphs_offset as usize;
                put("shield routes".into(), &raw[start..start + l.glyph_count as usize]);
            } else {
                put("label glyphs".into(), bytemuck::cast_slice(view.glyphs(l)));
            }
        }
        if l.path_count > 0 && paths.insert(l.path_offset) {
            put("label paths".into(), bytemuck::cast_slice(view.points(l.path_offset, l.path_count as u32)));
        }
    }
    // Attribute the tile's stored bytes by how each section compresses alone.
    let alone: Vec<(String, u64, f64)> = groups
        .into_iter()
        .map(|(k, v)| {
            let c = zstd::bulk::compress(&v, level).map_or(v.len(), |c| c.len()) as f64;
            (k, v.len() as u64, c)
        })
        .collect();
    let total: f64 = alone.iter().map(|a| a.2).sum::<f64>().max(1.0);
    alone.into_iter().map(|(k, raw, c)| (k, (raw, c / total * stored as f64))).collect()
}

pub fn stats(path: &std::path::Path, zoom: Option<u8>) {
    let file = std::fs::File::open(path).expect("open archive");
    let map = unsafe { memmap2::Mmap::map(&file) }.expect("map archive");
    let archive = Archive::new(&map).expect("parse archive");
    let entries = archive.entries();
    let unique: HashSet<u64> = entries.iter().map(|e| e.offset).collect();
    println!(
        "{}: {} tiles, {} unique payloads, file {:.1} MB, tile data {:.1} MB",
        path.display(),
        entries.len(),
        unique.len(),
        map.len() as f64 / 1e6,
        archive.data_len() as f64 / 1e6
    );
    // Each unique payload once, attributed to the zoom of its first tile.
    let mut seen = HashSet::new();
    let firsts: Vec<_> = entries
        .iter()
        .filter(|e| zoom.is_none_or(|z| TileId::from_key(e.key).z == z))
        .filter(|e| seen.insert(e.offset))
        .collect();
    let per_tile: Vec<(u8, u64, u64, Sections, BTreeMap<String, (u64, u64)>)> = firsts
        .par_iter()
        .map_init(Vec::new, |buf, e| {
            let z = TileId::from_key(e.key).z;
            buf.clear();
            buf.reserve(e.raw_len as usize);
            zstd::bulk::Decompressor::new().unwrap().decompress_to_buffer(archive.payload(e), buf).unwrap();
            // Labels per class: how many, and their glyph bytes.
            let mut classes: BTreeMap<String, (u64, u64)> = BTreeMap::new();
            if let Some(view) = TileView::new(buf) {
                for l in view.labels {
                    let c = LabelClass::from_u8(l.class).map_or("?".into(), |c| format!("{c:?}"));
                    let e = classes.entry(c).or_default();
                    e.0 += 1;
                    e.1 += l.glyph_count as u64 * 4;
                }
            }
            (z, e.raw_len as u64, e.len as u64, sections(buf, e.len as usize, 9), classes)
        })
        .collect();
    let mut zooms: BTreeMap<u8, Tally> = BTreeMap::new();
    for e in entries {
        zooms.entry(TileId::from_key(e.key).z).or_default().tiles += 1;
    }
    let mut total = Sections::new();
    let mut label_classes: BTreeMap<String, (u64, u64)> = BTreeMap::new();
    for (z, raw, stored, s, classes) in &per_tile {
        for (k, (n, g)) in classes {
            let e = label_classes.entry(k.clone()).or_default();
            e.0 += n;
            e.1 += g;
        }
        let t = zooms.entry(*z).or_default();
        t.raw += raw;
        t.stored += stored;
        for (k, (r, c)) in s {
            let e = total.entry(k.clone()).or_default();
            e.0 += r;
            e.1 += c;
        }
    }
    println!("{:>4} {:>9} {:>10} {:>11}", "zoom", "tiles", "raw MB", "stored MB");
    for (z, t) in &zooms {
        println!("{:>4} {:>9} {:>10.1} {:>11.1}", z, t.tiles, t.raw as f64 / 1e6, t.stored as f64 / 1e6);
    }
    let stored_total: f64 = total.values().map(|v| v.1).sum();
    let mut rows: Vec<_> = total.into_iter().collect();
    rows.sort_by(|a, b| b.1.1.total_cmp(&a.1.1));
    println!("{:<32} {:>10} {:>11} {:>6}", "section", "raw MB", "stored MB", "share");
    for (k, (r, c)) in rows.iter().take(28) {
        println!("{:<32} {:>10.1} {:>11.1} {:>5.1}%", k, *r as f64 / 1e6, c / 1e6, c / stored_total * 100.0);
    }
    println!("{:<16} {:>10} {:>14}", "label class", "labels", "glyph run MB");
    for (k, (n, g)) in &label_classes {
        println!("{:<16} {:>10} {:>14.1}", k, n, *g as f64 / 1e6);
    }
}

/// Compare two archives tile by tile: which are identical, which differ in
/// their geometry (the GPU part) or only their labels, and which are
/// missing from either.
pub fn compare(a: &std::path::Path, b: &std::path::Path) {
    let open = |p: &std::path::Path| {
        let f = std::fs::File::open(p).expect("open archive");
        unsafe { memmap2::Mmap::map(&f) }.expect("map archive")
    };
    let (ma, mb) = (open(a), open(b));
    let (aa, ab) = (Archive::new(&ma).expect("parse"), Archive::new(&mb).expect("parse"));
    let raw = |archive: &Archive, e: &annaiki_format::archive::DirEntry| -> Vec<u8> {
        let mut raw = zstd::bulk::decompress(archive.payload(e), e.raw_len as usize).expect("decompress");
        if archive.meta.codec == 1 {
            annaiki_format::codec::decode(&mut raw, &mut Vec::new());
        }
        raw
    };
    // Per zoom: same, geometry differs, labels only differ, only in a, only in b.
    let mut by_zoom: BTreeMap<u8, [usize; 5]> = BTreeMap::new();
    let results: Vec<(u8, usize)> = aa
        .entries()
        .par_iter()
        .map(|e| {
            let z = TileId::from_key(e.key).z;
            let Ok(i) = ab.entries().binary_search_by_key(&e.key, |f| f.key) else { return (z, 3) };
            let (ra, rb) = (raw(&aa, e), raw(&ab, &ab.entries()[i]));
            if ra == rb {
                return (z, 0);
            }
            let gpu = |r: &[u8]| TileView::new(r).map(|v| r[..v.gpu_size].to_vec());
            let same = gpu(&ra) == gpu(&rb);
            if !same && std::env::var_os("COMPARE_VERBOSE").is_some() {
                let (va, vb) = (TileView::new(&ra).unwrap(), TileView::new(&rb).unwrap());
                let id = TileId::from_key(e.key);
                let batch = |r: &[u8], b: &Batch| {
                    let pts = &r[b.points_offset as usize..b.points_offset as usize + b.point_count as usize * 4];
                    (b.kind, b.class, b.structure, b.point_count, b.index_count, pts.to_vec())
                };
                let ba: Vec<_> = va.batches.iter().map(|b| batch(&ra, b)).collect();
                let bb: Vec<_> = vb.batches.iter().map(|b| batch(&rb, b)).collect();
                let diffs: Vec<String> = ba
                    .iter()
                    .zip(&bb)
                    .filter(|(x, y)| x != y)
                    .map(|(x, y)| {
                        let mut sa: Vec<[u8; 4]> = x.5.chunks(4).map(|c| c.try_into().unwrap()).collect();
                        let mut sb: Vec<[u8; 4]> = y.5.chunks(4).map(|c| c.try_into().unwrap()).collect();
                        sa.sort();
                        sb.sort();
                        let rings = |p: &[u8]| -> Vec<(usize, [i16; 2])> {
                            let pts: Vec<[i16; 2]> = p.chunks(4).map(|c| [i16::from_le_bytes([c[0], c[1]]), i16::from_le_bytes([c[2], c[3]])]).collect();
                            pts.split(|q| q[0] == annaiki_format::tile::BREAK).map(|r| (r.len(), r.first().copied().unwrap_or([0, 0]))).collect()
                        };
                        format!("kind {} class {} s{} pts {}/{} idx {}/{} same-multiset {} rings {:?} vs {:?}", x.0, x.1, x.2, x.3, y.3, x.4, y.4, sa == sb, rings(&x.5), rings(&y.5))
                    })
                    .collect();
                eprintln!("{}/{}/{}: {} vs {} batches; {}", id.z, id.x, id.y, ba.len(), bb.len(), diffs.join("; "));
            }
            (z, if same { 2 } else { 1 })
        })
        .collect();
    for (z, k) in results {
        by_zoom.entry(z).or_default()[k] += 1;
    }
    for e in ab.entries() {
        if aa.entries().binary_search_by_key(&e.key, |f| f.key).is_err() {
            by_zoom.entry(TileId::from_key(e.key).z).or_default()[4] += 1;
        }
    }
    for name in ["corridor", "cpoints", "exits", "exitstr", "exitlat", "exitstop", "exitrgn", "icons", "shields", "layers", "fhwa", "fglyphs", "font", "glyphs", "atlas"] {
        let (x, y) = (aa.section(name), ab.section(name));
        if x != y {
            println!("section {name} differs: {} vs {} bytes", x.len(), y.len());
        }
    }
    println!("zoom  identical  geometry-differs  labels-differ  only-a  only-b");
    for (z, c) in by_zoom {
        println!("z{z:<4} {:>9} {:>17} {:>14} {:>7} {:>7}", c[0], c[1], c[2], c[3], c[4]);
    }
}
