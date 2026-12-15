//! Japanese as misaki's `ja.JAG2P` (its cutlet) gives it Kokoro: each
//! word's reading from IPADIC (by vibrato, as MeCab's would be), words
//! grouped as misaki's word list has them, then kana to phonemes by
//! misaki's table, ん and っ by what follows them.

mod hepburn;

use std::collections::{HashMap, HashSet};
use std::path::Path;
use unicode_normalization::UnicodeNormalization;

pub struct Japanese {
    tokenizer: vibrato::Tokenizer,
    words: HashSet<String>,
    table: HashMap<&'static str, &'static str>,
}

/// MeCab's character types, as misaki tells words apart by them.
const SYMBOL: u8 = 3;
const KANA: u8 = 6;

#[derive(Clone)]
struct Word {
    surface: String,
    hira: String,
    kind: u8,
}

fn kata_to_hira(s: &str) -> String {
    s.chars().map(|c| if ('\u{30a1}'..='\u{30f6}').contains(&c) { char::from_u32(c as u32 - 0x60).unwrap_or(c) } else { c }).collect()
}

/// A character's MeCab type: kanji 2, symbol 3, number 4, Latin 5,
/// hiragana 6, katakana 7.
fn char_type(c: char) -> u8 {
    match c {
        '\u{3041}'..='\u{309f}' => 6,
        '\u{30a0}'..='\u{30ff}' | '\u{31f0}'..='\u{31ff}' => 7,
        '\u{4e00}'..='\u{9fff}' | '\u{3400}'..='\u{4dbf}' | '々' => 2,
        '0'..='9' => 4,
        c if c.is_alphabetic() => 5,
        c if c.is_whitespace() => 1,
        _ => SYMBOL,
    }
}

const ONES: [&str; 10] = ["ゼロ", "いち", "に", "さん", "よん", "ご", "ろく", "なな", "はち", "きゅう"];

/// A number as kana, as misaki's num2kana says it: さんびゃく, いっせん.
fn kana_number(n: u64) -> String {
    fn two(n: u64) -> String {
        match (n / 10, n % 10) {
            (0, o) => ONES[o as usize].into(),
            (1, 0) => "じゅう".into(),
            (1, o) => format!("じゅう{}", ONES[o as usize]),
            (t, 0) => format!("{}じゅう", ONES[t as usize]),
            (t, o) => format!("{}じゅう{}", ONES[t as usize], ONES[o as usize]),
        }
    }
    fn three(n: u64) -> String {
        if n < 100 {
            return two(n);
        }
        let head = match n / 100 {
            1 => "ひゃく".into(),
            3 => "さんびゃく".into(),
            6 => "ろっぴゃく".into(),
            8 => "はっぴゃく".into(),
            h => format!("{}ひゃく", ONES[h as usize]),
        };
        let rest = n % 100;
        if rest == 0 { head } else { head + &two(rest) }
    }
    fn four(n: u64, alone: bool) -> String {
        if n < 1000 {
            return three(n);
        }
        let head = match n / 1000 {
            1 if alone => "せん".into(),
            1 => "いっせん".into(),
            3 => "さんぜん".into(),
            8 => "はっせん".into(),
            t => format!("{}せん", ONES[t as usize]),
        };
        let rest = n % 1000;
        if rest == 0 { head } else { head + &three(rest) }
    }
    if n < 10_000 {
        return four(n, true);
    }
    let (oku, man, rest) = (n / 100_000_000, n / 10_000 % 10_000, n % 10_000);
    let mut out = String::new();
    if oku > 0 {
        out += &four(oku, false);
        out += "おく";
    }
    if man > 0 {
        out += &four(man, false);
        out += "まん";
    }
    if rest > 0 {
        out += &four(rest, false);
    }
    out
}

/// Text as misaki normalizes it: ranges' waves as から, NFKC, numbers in
/// kana.
fn normalized(text: &str) -> String {
    let mut s = String::new();
    let chars: Vec<char> = text.chars().collect();
    for (i, &c) in chars.iter().enumerate() {
        if matches!(c, '〜' | '～') && chars.get(i + 1).is_some_and(|d| d.is_ascii_digit() || ('０'..='９').contains(d)) {
            s.push_str("から");
        } else {
            s.push(c);
        }
    }
    let s: String = s.nfkc().collect();
    let mut out = String::new();
    let mut digits = String::new();
    for c in s.chars().chain(std::iter::once('\0')) {
        if c.is_ascii_digit() {
            digits.push(c);
            continue;
        }
        if !digits.is_empty() {
            out.push(' ');
            out.push_str(&kana_number(digits.parse().unwrap_or(0)));
            digits.clear();
        }
        if c != '\0' {
            out.push(c);
        }
    }
    out
}

fn add_dakuten(k: char) -> Option<char> {
    let plain = "かきくけこさしすせそたちつてとはひふへほ";
    let voiced = "がぎぐげござじずぜぞだぢづでどばびぶべぼ";
    plain.chars().position(|c| c == k).and_then(|i| voiced.chars().nth(i))
}

const SUTEGANA: &str = "ゃゅょぁぃぅぇぉ";

impl Japanese {
    pub fn open(dir: &Path) -> Result<Japanese, String> {
        let file = std::fs::File::open(dir.join("ipadic.dic.zst")).map_err(|e| format!("ipadic.dic.zst: {e}"))?;
        let reader = zstd::Decoder::new(file).map_err(|e| e.to_string())?;
        let dict = vibrato::Dictionary::read(reader).map_err(|e| e.to_string())?;
        let words = std::fs::read_to_string(dir.join("ja_words.txt")).map_err(|e| format!("ja_words.txt: {e}"))?;
        Ok(Japanese {
            tokenizer: vibrato::Tokenizer::new(dict),
            words: words.lines().map(|l| l.trim().to_owned()).filter(|l| !l.is_empty()).collect(),
            table: hepburn::HEPBURN.iter().copied().collect(),
        })
    }

    fn get(&self, s: &str) -> Option<&'static str> {
        self.table.get(s).copied()
    }

    /// misaki's _get_single_mapping: a kana by its neighbours.
    fn kana(&self, pk: Option<char>, kk: char, nk: Option<char>) -> String {
        let pair = |a: char, b: char| self.get(&format!("{a}{b}"));
        match kk {
            'ゝ' | 'ヽ' => return pk.map(String::from).unwrap_or_default(),
            'ゞ' | 'ヾ' => return pk.and_then(add_dakuten).and_then(|v| self.get(&v.to_string())).unwrap_or("").into(),
            '〃' | '々' => return String::new(),
            _ => {}
        }
        if let Some(p) = pk.and_then(|p| pair(p, kk)) {
            return p.into();
        }
        if nk.is_some_and(|n| pair(kk, n).is_some()) {
            return String::new();
        }
        if let Some(n) = nk.filter(|n| SUTEGANA.contains(*n)) {
            if kk == 'っ' {
                return String::new();
            }
            let mut base = self.get(&kk.to_string()).unwrap_or("").to_owned();
            base.pop();
            return base + self.get(&n.to_string()).unwrap_or("");
        }
        if SUTEGANA.contains(kk) {
            return String::new();
        }
        match kk {
            'ー' => "ː".into(),
            'っ' => "ʔ".into(),
            'ん' => {
                let next = nk.and_then(|n| self.get(&n.to_string())).unwrap_or("");
                match next.chars().next() {
                    Some('m' | 'p' | 'b') => "m".into(),
                    Some('k' | 'ɡ') => "ŋ".into(),
                    _ if ["ɲ", "ʨ", "ʥ"].iter().any(|p| next.starts_with(p)) => "ɲ".into(),
                    Some('n' | 't' | 'd' | 'ɾ' | 'z') => "n".into(),
                    _ => "ɴ".into(),
                }
            }
            _ => self.get(&kk.to_string()).unwrap_or("").into(),
        }
    }

    fn word_phonemes(&self, w: &Word) -> String {
        if w.surface.is_ascii() {
            return w.surface.clone();
        }
        if w.kind == SYMBOL {
            return w.surface.chars().map(|c| self.get(&c.to_string()).map_or(c.to_string(), str::to_owned)).collect();
        }
        if w.kind != KANA {
            return String::new();
        }
        let hira: Vec<char> = w.hira.chars().collect();
        (0..hira.len()).map(|i| self.kana(i.checked_sub(1).map(|j| hira[j]), hira[i], hira.get(i + 1).copied())).collect()
    }

    pub fn phonemes(&self, text: &str) -> Result<String, String> {
        let text = normalized(text);
        let mut worker = self.tokenizer.new_worker();
        worker.reset_sentence(&text);
        worker.tokenize();
        let mut words: Vec<Word> = Vec::new();
        for i in 0..worker.num_tokens() {
            let t = worker.token(i);
            let surface = t.surface().to_owned();
            if surface.trim().is_empty() {
                continue;
            }
            let f: Vec<&str> = t.feature().split(',').collect();
            // IPADIC: its reading at 7, its pronunciation at 8.
            let pron = f.get(8).or(f.get(7)).filter(|p| **p != "*").map_or(surface.as_str(), |p| p);
            let unknown = t.lex_type() == vibrato::dictionary::LexType::Unknown;
            let first = char_type(surface.chars().next().unwrap_or(' '));
            let kind = if first == 7 || !unknown { KANA } else { first };
            let kind = if kind == KANA && surface.chars().all(|c| char_type(c) == SYMBOL) { SYMBOL } else { kind };
            words.push(Word { hira: kata_to_hira(pron), surface, kind });
        }
        // Words misaki's list has as one, of a type, as one.
        let mut grouped: Vec<Word> = Vec::new();
        let mut i = 0;
        while i < words.len() {
            let z = (i + 1..words.len()).find(|&z| words[z].kind != words[i].kind).unwrap_or(words.len());
            let j = (i + 1..=z).rev().find(|&j| self.words.contains(&words[i..j].iter().map(|w| w.surface.as_str()).collect::<String>()));
            let j = j.unwrap_or(i + 1);
            grouped.push(Word {
                surface: words[i..j].iter().map(|w| w.surface.as_str()).collect(),
                hira: words[i..j].iter().map(|w| w.hira.as_str()).collect(),
                kind: words[i].kind,
            });
            i = j;
        }
        // Words apart, punctuation against the word before.
        let mut out: Vec<(String, bool)> = Vec::new();
        for w in &grouped {
            let roma = self.word_phonemes(w);
            let mut space = true;
            if "「『«".contains(w.surface.as_str()) || roma == "(" || roma == "[" {
                if let Some(p) = out.last_mut() {
                    p.1 = true;
                }
            } else if "」』»".contains(w.surface.as_str()) || matches!(roma.as_str(), "]" | ")" | "." | "," | "?" | "!" | ":") {
                if let Some(p) = out.last_mut() {
                    p.1 = false;
                }
            } else if roma == " " {
                space = false;
            }
            out.push((roma.replace('っ', ""), space));
        }
        let joined: String = out.iter().map(|(s, sp)| if *sp { format!("{s} ") } else { s.clone() }).collect();
        let ps = joined.split_whitespace().collect::<Vec<_>>().join(" ").replace('(', "«").replace(')', "»");
        // No space either side of a glottal stop, but after punctuation and
        // before quotes.
        let chars: Vec<char> = ps.chars().collect();
        let mut s = String::new();
        for (i, &c) in chars.iter().enumerate() {
            if c == ' ' {
                let before = i.checked_sub(1).map(|j| chars[j]);
                let after = chars.get(i + 1).copied();
                if after == Some('ʔ') && !before.is_some_and(|b| "!\",.:;?»—…”".contains(b)) {
                    continue;
                }
                if before == Some('ʔ') && !after.is_some_and(|a| "\"«“".contains(a)) {
                    continue;
                }
            }
            s.push(c);
        }
        Ok(s)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn numbers() {
        assert_eq!(kana_number(300), "さんびゃく");
        assert_eq!(kana_number(1000), "せん");
        assert_eq!(kana_number(700), "ななひゃく");
        assert_eq!(kana_number(12), "じゅうに");
        assert_eq!(kana_number(25_000), "にまんごせん");
        assert_eq!(kana_number(250_000), "にじゅうごまん");
    }
}
