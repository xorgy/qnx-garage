//! How well Whisper in Rust hears places' names: names from around a point
//! in each of eight markets, asked for in its language by Kokoro (eSpeak NG
//! for German), heard by each model and quantization asked for, steered
//! toward the names around or not. Names from 300 km off, which the
//! steering doesn't know, and asks with no name at all show what steering
//! costs where it can't help.
//!
//! `cargo test --release -p annaiki-itest --test hearing -- --ignored --nocapture`,
//! with `ANNAIKI_HEARING` the models (`turbo` as released, `turbo:q8_0`
//! stored quantized, `small:q4k:run` run quantized; by default
//! `turbo,turbo:q4k`, the viewer's), `ANNAIKI_HEARING_LEAN` the steering's leans
//! (`first,rest,end,swap;…`, by default `1,3,2,6`; a swap of -inf
//! tries no names in place of what's heard) and `ANNAIKI_HEARING_AREAS` a few of
//! the areas by name. Needs the models, Kokoro's files, `michigan`, `japan` and
//! `planet` search files.

#![cfg(target_os = "linux")]

use annaiki_kokoro::Lang;
use annaiki_search::file::SearchFile;
use annaiki_whisper::{Weights, Whisper};
use std::time::Instant;

struct Area {
    name: &'static str,
    file: &'static str,
    at: [f64; 2],
    /// Kokoro's language, or eSpeak's code where Kokoro has none.
    voice: Result<Lang, &'static str>,
    /// Asking to go to a place.
    go: fn(&str) -> String,
    /// Asks without a name.
    plain: [&'static str; 2],
}

const AREAS: [Area; 8] = [
    Area { name: "lansing", file: "michigan", at: [-84.5555, 42.7325], voice: Ok(Lang::AmericanEnglish), go: |n| format!("Navigate to {n}."), plain: ["Find a gas station near me.", "Coffee along the way."] },
    Area { name: "montreal", file: "planet", at: [-73.5673, 45.5017], voice: Ok(Lang::French), go: |n| format!("Emmène-moi à {n}."), plain: ["Trouve une station-service près d'ici.", "Un café sur le chemin."] },
    Area { name: "tokyo", file: "japan", at: [139.7671, 35.6812], voice: Ok(Lang::Japanese), go: |n| format!("{n}まで案内して。"), plain: ["近くのガソリンスタンドを探して。", "途中でコーヒーを飲みたい。"] },
    Area { name: "mexico", file: "planet", at: [-99.1332, 19.4326], voice: Ok(Lang::LatinAmericanSpanish), go: |n| format!("Llévame a {n}."), plain: ["Busca una gasolinera cerca.", "Un café en el camino."] },
    Area { name: "rome", file: "planet", at: [12.4964, 41.9028], voice: Ok(Lang::Italian), go: |n| format!("Portami a {n}."), plain: ["Trova un distributore qui vicino.", "Un caffè lungo la strada."] },
    Area { name: "saopaulo", file: "planet", at: [-46.6333, -23.5505], voice: Ok(Lang::BrazilianPortuguese), go: |n| format!("Me leve para {n}."), plain: ["Procure um posto de gasolina perto daqui.", "Um café no caminho."] },
    Area { name: "shanghai", file: "planet", at: [121.4737, 31.2304], voice: Ok(Lang::Mandarin), go: |n| format!("导航到{n}。"), plain: ["找一下附近的加油站。", "路上找个咖啡店。"] },
    Area { name: "berlin", file: "planet", at: [13.405, 52.52], voice: Err("de"), go: |n| format!("Navigiere zu {n}."), plain: ["Suche eine Tankstelle in der Nähe.", "Ein Café auf dem Weg."] },
];

/// Names steered toward, as the viewer gives them.
const NAMES: usize = 2000;
/// Names asked for in each area, from around it and from afar.
const NEAR: usize = 12;
const FAR: usize = 4;

fn e7(ll: [f64; 2]) -> [i32; 2] {
    [(ll[0] * 1e7).round() as i32, (ll[1] * 1e7).round() as i32]
}

/// Words as search reads them ("St." as "Saint" is), run together: what's
/// compared.
fn folded(s: &str) -> String {
    annaiki_search::text::normalize(s).into_iter().map(|w| if w == "saint" { "st".to_owned() } else { w }).collect()
}

/// `want` of `names`, evenly through them, of those a person would say:
/// some letters, not too long, not a number alone.
fn spread(names: &[String], want: usize) -> Vec<String> {
    let sayable: Vec<&String> = names.iter().filter(|n| n.chars().any(char::is_alphabetic) && n.chars().count() <= 32 && folded(n).chars().count() >= 3).collect();
    (0..want).filter_map(|i| sayable.get(i * sayable.len() / want.max(1)).map(|s| (*s).clone())).collect()
}

/// Band-limited resampling by a windowed sinc.
fn resample(x: &[f32], from: u32, to: u32) -> Vec<f32> {
    let ratio = from as f64 / to as f64;
    let cut = (1.0 / ratio).min(1.0);
    let n = (x.len() as f64 / ratio) as usize;
    (0..n)
        .map(|i| {
            let t = i as f64 * ratio;
            let c = t.floor() as i64;
            let mut s = 0.0;
            for k in c - 16..=c + 16 {
                let Some(&v) = usize::try_from(k).ok().and_then(|k| x.get(k)) else { continue };
                let d = t - k as f64;
                let sinc = if d.abs() < 1e-9 { 1.0 } else { (std::f64::consts::PI * d * cut).sin() / (std::f64::consts::PI * d * cut) };
                let window = 0.5 + 0.5 * (std::f64::consts::PI * d / 17.0).cos();
                s += v as f64 * sinc * cut * window;
            }
            s as f32
        })
        .collect()
}

struct Speaker(Option<annaiki_kokoro::Kokoro>);

impl Speaker {
    /// `text` at Whisper's rate, with a little quiet around it.
    fn say(&mut self, voice: Result<Lang, &str>, text: &str) -> Option<Vec<f32>> {
        let (samples, rate) = match voice {
            Ok(lang) => (self.0.as_mut()?.speak(lang, lang.voices()[0], text, 1.0).ok()?, annaiki_kokoro::RATE),
            Err(code) => annaiki_kokoro::espeak(code, text).ok()?,
        };
        let quiet = vec![0.0; annaiki_whisper::RATE as usize * 3 / 10];
        Some([&quiet[..], &resample(&samples, rate, annaiki_whisper::RATE), &quiet[..]].concat())
    }
}

/// One ask: what was said, the name in it if any, and whether the steering
/// knows the name.
struct Ask {
    area: &'static str,
    said: String,
    name: Option<String>,
    near: bool,
    audio: Vec<f32>,
}

#[derive(Default)]
struct Tally {
    near: (usize, usize),
    far: (usize, usize),
    plain: (usize, usize),
    seconds: f64,
    asks: usize,
}

fn rate((n, of): (usize, usize)) -> String {
    format!("{n}/{of}")
}

#[test]
#[ignore = "measures: minutes, and needs models and planet data"]
fn names_heard() {
    let models: Vec<(String, Weights)> = std::env::var("ANNAIKI_HEARING")
        .unwrap_or("turbo,turbo:q4k".into())
        .split(',')
        .map(|m| match m.split_once(':') {
            Some((name, w)) => (name.to_owned(), Weights::named(w).unwrap_or_else(|| panic!("no weights {w}"))),
            None => (m.to_owned(), Weights::Released),
        })
        .collect();
    // How much steering leans toward a name's first token, the rest,
    // ending after one, and a name in place of what was heard.
    let leans: Vec<[f32; 4]> = std::env::var("ANNAIKI_HEARING_LEAN")
        .unwrap_or("1,3,2,6".into())
        .split(';')
        .filter_map(|l| l.split(',').map(|x| x.parse().ok()).collect::<Option<Vec<f32>>>()?.try_into().ok())
        .collect();
    let only: Option<Vec<String>> = std::env::var("ANNAIKI_HEARING_AREAS").ok().map(|a| a.split(',').map(str::to_owned).collect());
    let kokoro = annaiki_kokoro::default_dir();
    let mut speaker = Speaker(annaiki_kokoro::Kokoro::open(&kokoro, 8).ok());

    // What's asked, and the names around each area.
    let mut asks = Vec::new();
    let mut around: Vec<(&str, Vec<String>)> = Vec::new();
    for a in AREAS.iter().filter(|a| only.as_ref().is_none_or(|o| o.iter().any(|n| n == a.name))) {
        let path = annaiki_itest::real::dir().join(format!("{}.aks", a.file));
        let Ok(file) = std::fs::File::open(&path) else {
            eprintln!("skipped {}: no {}", a.name, path.display());
            continue;
        };
        // SAFETY: the search file isn't changed while it's mapped.
        let map = unsafe { memmap2::Mmap::map(&file) }.unwrap();
        let search = SearchFile::new(&map).unwrap();
        let t = Instant::now();
        let names = search.names_near(&[e7(a.at)], NAMES);
        let took = t.elapsed();
        // 300 km north, or south where north is the sea's.
        let far_at = [a.at[0], a.at[1] + if a.name == "lansing" || a.name == "tokyo" { -2.7 } else { 2.7 }];
        let far: Vec<String> = search.names_near(&[e7(far_at)], 400).into_iter().filter(|n| !names.iter().any(|m| folded(m) == folded(n))).collect();
        println!("{}: {} names in {took:.1?}, nearest {:?}", a.name, names.len(), &names[..names.len().min(8)]);
        let mut add = |said: String, name: Option<String>, near: bool| {
            if let Some(audio) = speaker.say(a.voice, &said) {
                asks.push(Ask { area: a.name, said, name, near, audio });
            }
        };
        for n in spread(&names[..names.len().min(600)], NEAR) {
            add((a.go)(&n), Some(n), true);
        }
        for n in spread(&far, FAR) {
            add((a.go)(&n), Some(n), false);
        }
        for p in a.plain {
            add(p.to_owned(), None, true);
        }
        around.push((a.name, names));
    }
    assert!(!asks.is_empty(), "nothing to ask: no search files or voices");

    for (model, q) in &models {
        let dir = annaiki_whisper::default_dir(model);
        let t = Instant::now();
        let Ok(mut w) = Whisper::open(&dir, *q) else {
            eprintln!("skipped {model}: nothing in {}", dir.display());
            continue;
        };
        w.context = 1000;
        println!("\n{model} {q:?}: open in {:.1?}", t.elapsed());
        let mut tallies: Vec<(Option<[f32; 4]>, Tally)> = std::iter::once(None).chain(leans.iter().copied().map(Some)).map(|l| (l, Tally::default())).collect();
        for (lean, tally) in tallies.iter_mut() {
            for a in &asks {
                let names = &around.iter().find(|n| n.0 == a.area).unwrap().1;
                match lean {
                    Some([first, rest, end, swap]) => {
                        w.steer(names);
                        (w.lean_first, w.lean, w.lean_end, w.lean_swap) = (*first, *rest, *end, *swap);
                    }
                    None => w.steer::<&str>(&[]),
                }
                let t = Instant::now();
                let heard = w.hear(&a.audio, None).map(|h| h.text).unwrap_or_else(|e| format!("({e})"));
                tally.seconds += t.elapsed().as_secs_f64();
                tally.asks += 1;
                let right = match &a.name {
                    Some(n) => folded(&heard).contains(&folded(n)),
                    None => folded(&heard) == folded(&a.said),
                };
                let slot = match (&a.name, a.near) {
                    (None, _) => &mut tally.plain,
                    (Some(_), true) => &mut tally.near,
                    (Some(_), false) => &mut tally.far,
                };
                slot.0 += right as usize;
                slot.1 += 1;
                if !right {
                    println!("  {}{} {}: {:?} heard {heard:?}", lean.map_or(String::new(), |l| format!("{l:?} ")), a.area, if a.near { "near" } else { "far" }, a.said);
                }
            }
        }
        println!("{model} {q:?}           near     far    plain   each");
        for (lean, t) in &tallies {
            println!("  {:<18} {:>7} {:>7} {:>7} {:>5.2} s", lean.map_or("as heard".into(), |l| format!("steered {l:?}")), rate(t.near), rate(t.far), rate(t.plain), t.seconds / t.asks.max(1) as f64);
        }
    }
}
