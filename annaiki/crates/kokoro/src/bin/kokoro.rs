//! `kokoro <a|b|e|e-419|f|h|i|j|p|z> <voice|-> <text> [out.wav]`: a text's
//! phonemes, and with a file, the text said into it ("-": the language's
//! first voice).

use annaiki_kokoro::{Kokoro, Lang, default_dir, wav};

fn main() {
    let args: Vec<String> = std::env::args().collect();
    if args.len() < 4 {
        eprintln!("usage: kokoro <a|b|e|e-419|f|h|i|j|p|z> <voice|-> <text> [out.wav]");
        std::process::exit(2);
    }
    let lang = match args[1].as_str() {
        "a" => Lang::AmericanEnglish,
        "b" => Lang::BritishEnglish,
        "e" => Lang::Spanish,
        "e-419" => Lang::LatinAmericanSpanish,
        "f" => Lang::French,
        "h" => Lang::Hindi,
        "i" => Lang::Italian,
        "j" => Lang::Japanese,
        "p" => Lang::BrazilianPortuguese,
        "z" => Lang::Mandarin,
        l => panic!("no language {l}"),
    };
    let voice = if args[2] == "-" { lang.voices()[0].to_owned() } else { args[2].clone() };
    let t = std::time::Instant::now();
    let mut k = Kokoro::open(&default_dir(), 4).expect("open Kokoro");
    let opened = t.elapsed();
    let t = std::time::Instant::now();
    let ps = k.phonemes(lang, &args[3]).expect("phonemes");
    println!("{ps}");
    if let Some(out) = args.get(4) {
        let samples = k.speak_phonemes(&voice, &ps, 1.0).expect("speak");
        std::fs::write(out, wav(&samples)).expect("write");
        eprintln!("{:.2} s of speech in {:.2?} (opened in {opened:.2?})", samples.len() as f64 / annaiki_kokoro::RATE as f64, t.elapsed());
    }
}
