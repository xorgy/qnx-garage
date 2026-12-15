//! English as misaki's `en.G2P` gives it Kokoro: words from its gold
//! lexicon, then its silver, then by their suffixes (-s, -ed, -ing), and
//! eSpeak for the rest; the few words said by what follows them ("the",
//! "to"); stress raised on capitals. No part-of-speech tagger: a word
//! said by its part of speech takes its usual sound. Numbers are said as
//! their uses on the road say them: units' as amounts ("five hundred
//! feet"), routes' and exits' in pairs ("one twenty-seven").

use std::collections::HashMap;
use std::path::Path;

const PRIMARY: char = 'ˈ';
const SECONDARY: char = 'ˌ';
const VOWELS: &str = "AIOQWYaiuæɑɒɔəɛɜɪʊʌᵻ";
const CONSONANTS: &str = "bdfhjklmnpstvwzðŋɡɹɾʃʒʤʧθ";
const PUNCTS: &str = ";:,.!?—…\"“”";
/// Vowels a "t" between makes a flap of, in American English.
const TAUS: &str = "AIOWYiuæɑəɛɪɹʊʌ";

pub struct English {
    british: bool,
    golds: HashMap<String, String>,
    silvers: HashMap<String, String>,
}

/// A lexicon: each word's phonemes, a heteronym's usual ones.
fn lexicon(path: &Path) -> Result<HashMap<String, String>, String> {
    let text = std::fs::read_to_string(path).map_err(|e| format!("{}: {e}", path.display()))?;
    let v: serde_json::Value = serde_json::from_str(&text).map_err(|e| format!("{}: {e}", path.display()))?;
    let serde_json::Value::Object(m) = v else { return Err(format!("{}: not an object", path.display())) };
    let mut d: HashMap<String, String> = HashMap::new();
    for (k, v) in m {
        let ps = match v {
            serde_json::Value::String(s) => s,
            serde_json::Value::Object(o) => match o.get("DEFAULT") {
                Some(serde_json::Value::String(s)) => s.clone(),
                _ => continue,
            },
            _ => continue,
        };
        d.insert(k, ps);
    }
    // misaki's grow_dictionary: lower case words capitalized too, and
    // capitalized ones lower case.
    let mut extra = Vec::new();
    for (k, v) in &d {
        if k.chars().count() < 2 {
            continue;
        }
        let lower = k.to_lowercase();
        let cap = capitalize(&lower);
        if *k == lower && *k != cap {
            extra.push((cap, v.clone()));
        } else if *k == cap {
            extra.push((lower, v.clone()));
        }
    }
    for (k, v) in extra {
        d.entry(k).or_insert(v);
    }
    Ok(d)
}

fn capitalize(s: &str) -> String {
    let mut c = s.chars();
    c.next().map_or(String::new(), |f| f.to_uppercase().collect::<String>() + &c.as_str().to_lowercase())
}

fn is_vowel(c: char) -> bool {
    VOWELS.contains(c)
}

/// misaki's apply_stress.
fn apply_stress(ps: &str, stress: Option<f32>) -> String {
    let has = |c: char| ps.contains(c);
    let restress = |ps: String| -> String {
        // Each stress mark moved to just before the vowel it stresses.
        let chars: Vec<char> = ps.chars().collect();
        let mut keyed: Vec<(f32, char)> = chars.iter().enumerate().map(|(i, &c)| (i as f32, c)).collect();
        for i in 0..chars.len() {
            if chars[i] == PRIMARY || chars[i] == SECONDARY {
                if let Some(j) = (i..chars.len()).find(|&j| is_vowel(chars[j])) {
                    keyed[i].0 = j as f32 - 0.5;
                }
            }
        }
        keyed.sort_by(|a, b| a.0.total_cmp(&b.0));
        keyed.into_iter().map(|k| k.1).collect()
    };
    let Some(stress) = stress else { return ps.to_owned() };
    let unstressed = !has(PRIMARY) && !has(SECONDARY);
    let voweled = ps.chars().any(is_vowel);
    if stress < -1.0 {
        ps.replace([PRIMARY, SECONDARY], "")
    } else if stress == -1.0 || ((stress == 0.0 || stress == -0.5) && has(PRIMARY)) {
        ps.replace(SECONDARY, "").replace(PRIMARY, &SECONDARY.to_string())
    } else if (stress == 0.0 || stress == 0.5 || stress == 1.0) && unstressed {
        if voweled { restress(format!("{SECONDARY}{ps}")) } else { ps.to_owned() }
    } else if stress >= 1.0 && !has(PRIMARY) && has(SECONDARY) {
        ps.replace(SECONDARY, &PRIMARY.to_string())
    } else if stress > 1.0 && unstressed {
        if voweled { restress(format!("{PRIMARY}{ps}")) } else { ps.to_owned() }
    } else {
        ps.to_owned()
    }
}

const ONES: [&str; 20] = [
    "zero", "one", "two", "three", "four", "five", "six", "seven", "eight", "nine", "ten", "eleven", "twelve", "thirteen", "fourteen", "fifteen", "sixteen", "seventeen", "eighteen", "nineteen",
];
const TENS: [&str; 10] = ["", "", "twenty", "thirty", "forty", "fifty", "sixty", "seventy", "eighty", "ninety"];

/// A number as an amount: "five hundred", "one thousand two hundred".
pub(crate) fn cardinal(n: u64) -> String {
    match n {
        0..20 => ONES[n as usize].to_owned(),
        20..100 => {
            let t = TENS[(n / 10) as usize];
            if n % 10 == 0 { t.to_owned() } else { format!("{t}-{}", ONES[(n % 10) as usize]) }
        }
        100..1000 => {
            let rest = if n % 100 == 0 { String::new() } else { format!(" {}", cardinal(n % 100)) };
            format!("{} hundred{rest}", ONES[(n / 100) as usize])
        }
        _ => {
            let (scale, word) = if n >= 1_000_000_000 { (1_000_000_000, "billion") } else if n >= 1_000_000 { (1_000_000, "million") } else { (1000, "thousand") };
            let rest = if n % scale == 0 { String::new() } else { format!(" {}", cardinal(n % scale)) };
            format!("{} {word}{rest}", cardinal(n / scale))
        }
    }
}

/// A route's or exit's number as it's said: "ninety-six", "one
/// twenty-seven", "four oh seven", "one hundred".
fn paired(n: u64) -> String {
    match n {
        0..100 => cardinal(n),
        100..10_000 if n % 100 == 0 => cardinal(n),
        100..10_000 => {
            let (head, tail) = (n / 100, n % 100);
            let tail = if tail < 10 { format!("oh {}", ONES[tail as usize]) } else { cardinal(tail) };
            format!("{} {tail}", cardinal(head))
        }
        _ => cardinal(n),
    }
}

const UNITS: [&str; 16] = ["feet", "foot", "yards", "yard", "miles", "mile", "meters", "meter", "metres", "metre", "kilometers", "kilometer", "kilometres", "kilometre", "minutes", "hours"];

/// Numbers in words: amounts before their units, the rest in pairs;
/// letters apart from the numbers they're lettered with ("A40", "73A").
fn numbers_in_words(text: &str) -> String {
    let mut out = String::new();
    let chars: Vec<char> = text.chars().collect();
    let mut i = 0;
    while i < chars.len() {
        if !chars[i].is_ascii_digit() {
            out.push(chars[i]);
            i += 1;
            continue;
        }
        let start = i;
        while i < chars.len() && (chars[i].is_ascii_digit() || (chars[i] == ',' && chars.get(i + 1).is_some_and(|c| c.is_ascii_digit()) && i + 3 < chars.len() + 1)) {
            i += 1;
        }
        let whole: String = chars[start..i].iter().filter(|c| c.is_ascii_digit()).collect();
        let mut decimal = String::new();
        if chars.get(i) == Some(&'.') && chars.get(i + 1).is_some_and(|c| c.is_ascii_digit()) {
            i += 1;
            while i < chars.len() && chars[i].is_ascii_digit() {
                decimal.push(chars[i]);
                i += 1;
            }
        }
        let next: String = chars[i..].iter().collect::<String>().trim_start().split(|c: char| !c.is_alphabetic()).next().unwrap_or("").to_lowercase();
        let n: u64 = whole.parse().unwrap_or(0);
        let words = if !decimal.is_empty() {
            format!("{} point {}", cardinal(n), decimal.chars().map(|d| ONES[d.to_digit(10).unwrap_or(0) as usize]).collect::<Vec<_>>().join(" "))
        } else if UNITS.contains(&next.as_str()) || whole.len() > 4 {
            cardinal(n)
        } else {
            paired(n)
        };
        if out.chars().last().is_some_and(|c| c.is_alphabetic()) {
            out.push(' ');
        }
        out.push_str(&words);
        if chars.get(i).is_some_and(|c| c.is_alphabetic()) {
            out.push(' ');
        }
    }
    out
}

impl English {
    pub fn open(dir: &Path, british: bool) -> Result<English, String> {
        let p = if british { "gb" } else { "us" };
        Ok(English { british, golds: lexicon(&dir.join(format!("{p}_gold.json")))?, silvers: lexicon(&dir.join(format!("{p}_silver.json")))? })
    }

    fn is_known(&self, word: &str) -> bool {
        if self.golds.contains_key(word) || self.silvers.contains_key(word) {
            return true;
        }
        if !word.chars().all(|c| c.is_ascii_alphabetic() || c == '\'' || c == '-') {
            return false;
        }
        if word.chars().count() == 1 {
            return true;
        }
        if word == word.to_uppercase() && self.golds.contains_key(&word.to_lowercase()) {
            return true;
        }
        let rest: String = word.chars().skip(1).collect();
        rest == rest.to_uppercase()
    }

    /// Letters said one by one: "U.S.", "QEW".
    fn letters(&self, word: &str) -> Option<String> {
        let ps: Option<Vec<&String>> = word.chars().filter(|c| c.is_alphabetic()).map(|c| self.golds.get(&c.to_uppercase().to_string())).collect();
        let ps = apply_stress(&ps?.into_iter().map(String::as_str).collect::<String>(), Some(0.0));
        Some(match ps.rfind(SECONDARY) {
            Some(i) => format!("{}{PRIMARY}{}", &ps[..i], &ps[i + SECONDARY.len_utf8()..]),
            None => ps,
        })
    }

    fn lookup(&self, word: &str, stress: Option<f32>) -> Option<String> {
        let word = if word == word.to_uppercase() && !self.golds.contains_key(word) { word.to_lowercase() } else { word.to_owned() };
        let ps = self.golds.get(&word).or_else(|| self.silvers.get(&word));
        match ps {
            Some(ps) => Some(apply_stress(ps, stress)),
            None => self.letters(&word),
        }
    }

    fn plural(&self, stem: String) -> String {
        match stem.chars().last() {
            Some(c) if "ptkfθ".contains(c) => stem + "s",
            Some(c) if "szʃʒʧʤ".contains(c) => stem + if self.british { "ɪz" } else { "ᵻz" },
            _ => stem + "z",
        }
    }

    fn past(&self, stem: String) -> String {
        let chars: Vec<char> = stem.chars().collect();
        match chars.last() {
            Some(c) if "pkfθʃsʧ".contains(*c) => stem + "t",
            Some('d') => stem + if self.british { "ɪd" } else { "ᵻd" },
            Some(c) if *c != 't' => stem + "d",
            _ if self.british || chars.len() < 2 => stem + "ɪd",
            _ if TAUS.contains(chars[chars.len() - 2]) => chars[..chars.len() - 1].iter().collect::<String>() + "ɾᵻd",
            _ => stem + "ᵻd",
        }
    }

    fn progressive(&self, stem: String) -> Option<String> {
        let chars: Vec<char> = stem.chars().collect();
        if self.british && chars.last().is_some_and(|c| "əː".contains(*c)) {
            return None;
        }
        if !self.british && chars.len() > 1 && chars[chars.len() - 1] == 't' && TAUS.contains(chars[chars.len() - 2]) {
            return Some(chars[..chars.len() - 1].iter().collect::<String>() + "ɾɪŋ");
        }
        Some(stem + "ɪŋ")
    }

    fn by_suffix(&self, word: &str, stress: Option<f32>) -> Option<String> {
        let n = word.chars().count();
        if n >= 3 && word.ends_with('s') {
            let stem = if !word.ends_with("ss") && self.is_known(&word[..word.len() - 1]) {
                Some(word[..word.len() - 1].to_owned())
            } else if (word.ends_with("'s") || (n > 4 && word.ends_with("es") && !word.ends_with("ies"))) && self.is_known(&word[..word.len() - 2]) {
                Some(word[..word.len() - 2].to_owned())
            } else if n > 4 && word.ends_with("ies") && self.is_known(&format!("{}y", &word[..word.len() - 3])) {
                Some(format!("{}y", &word[..word.len() - 3]))
            } else {
                None
            };
            if let Some(stem) = stem {
                return self.lookup(&stem, stress).map(|s| self.plural(s));
            }
        }
        if n >= 4 && word.ends_with('d') {
            let stem = if !word.ends_with("dd") && self.is_known(&word[..word.len() - 1]) {
                Some(&word[..word.len() - 1])
            } else if n > 4 && word.ends_with("ed") && !word.ends_with("eed") && self.is_known(&word[..word.len() - 2]) {
                Some(&word[..word.len() - 2])
            } else {
                None
            };
            if let Some(stem) = stem {
                return self.lookup(stem, stress).map(|s| self.past(s));
            }
        }
        if n >= 5 && word.ends_with("ing") {
            let base = &word[..word.len() - 3];
            let doubled = base.len() > 1 && base.as_bytes()[base.len() - 1] == base.as_bytes()[base.len() - 2] && "bcdgklmnprstvxz".contains(base.as_bytes()[base.len() - 1] as char);
            let stem = if n > 5 && self.is_known(base) {
                Some(base.to_owned())
            } else if self.is_known(&format!("{base}e")) {
                Some(format!("{base}e"))
            } else if n > 5 && (doubled || word.ends_with("cking")) && self.is_known(&base[..base.len() - 1]) {
                Some(base[..base.len() - 1].to_owned())
            } else {
                None
            };
            if let Some(stem) = stem {
                return self.lookup(&stem, Some(stress.unwrap_or(0.5))).and_then(|s| self.progressive(s));
            }
        }
        None
    }

    /// A word's phonemes, `vowel` saying whether the next word starts with
    /// a vowel (none where punctuation or the end comes next).
    fn word(&self, word: &str, vowel: Option<bool>) -> Option<String> {
        match word {
            "a" => return Some("ɐ".into()),
            "A" => return Some("ˈA".into()),
            "an" | "An" | "AN" => return Some("ɐn".into()),
            "I" => return Some("ˈI".into()),
            "to" | "To" => {
                return Some(match vowel {
                    None => self.golds.get("to").cloned().unwrap_or("tˈu".into()),
                    Some(false) => "tə".into(),
                    Some(true) => "tʊ".into(),
                });
            }
            "in" | "In" => return Some(if vowel.is_none() { "ˈɪn".into() } else { "ɪn".into() }),
            "the" | "The" => return Some(if vowel == Some(true) { "ði".into() } else { "ðə".into() }),
            _ => {}
        }
        // Abbreviations: "U.S.".
        let bare = word.trim_matches('.');
        if bare.contains('.') && bare.replace('.', "").chars().all(char::is_alphabetic) && bare.split('.').all(|p| p.chars().count() < 3) {
            return self.letters(word);
        }
        let stress = if word == word.to_lowercase() { None } else if word == word.to_uppercase() { Some(2.0) } else { Some(0.5) };
        let lower = word.to_lowercase();
        let rest_lower = word.chars().skip(1).collect::<String>() == word.chars().skip(1).collect::<String>().to_lowercase();
        let word = if word.chars().count() > 1
            && word != lower
            && !self.golds.contains_key(word)
            && !self.silvers.contains_key(word)
            && (word == word.to_uppercase() || rest_lower)
            && (self.golds.contains_key(&lower) || self.silvers.contains_key(&lower) || self.by_suffix(&lower, stress).is_some())
        {
            lower.as_str()
        } else {
            word
        };
        let ps = if self.is_known(word) { self.lookup(word, stress) } else { self.by_suffix(word, stress) };
        ps.or_else(|| crate::espeak::english_word(word, self.british).ok())
    }

    pub fn phonemes(&self, text: &str) -> Result<String, String> {
        let text = numbers_in_words(&text.replace(['‘', '’'], "'").replace('&', " and "));
        // Words, punctuation and spaces, a hyphen splitting words.
        #[derive(PartialEq)]
        enum T {
            Word(String),
            Mark(char),
            Space,
        }
        let mut tokens: Vec<T> = Vec::new();
        for c in text.chars() {
            if c.is_alphanumeric() || c == '\'' || (c == '.' && matches!(tokens.last(), Some(T::Word(w)) if w.chars().last().is_some_and(char::is_uppercase))) {
                match tokens.last_mut() {
                    Some(T::Word(w)) => w.push(c),
                    _ => tokens.push(T::Word(c.to_string())),
                }
            } else if c.is_whitespace() || c == '-' {
                if tokens.last() != Some(&T::Space) {
                    tokens.push(T::Space);
                }
            } else {
                tokens.push(T::Mark(c));
            }
        }
        // A word's trailing dot that isn't an abbreviation's ends the sentence.
        let mut fixed = Vec::new();
        for t in tokens {
            match t {
                T::Word(w) if w.ends_with('.') && w.matches('.').count() == 1 => {
                    fixed.push(T::Word(w.trim_end_matches('.').to_owned()));
                    fixed.push(T::Mark('.'));
                }
                t => fixed.push(t),
            }
        }
        // Right to left, so each word knows what follows it.
        let mut out: Vec<String> = Vec::new();
        let mut vowel: Option<bool> = None;
        for t in fixed.iter().rev() {
            match t {
                T::Space => out.push(" ".into()),
                T::Mark(c) => {
                    vowel = None;
                    if PUNCTS.contains(*c) || "()".contains(*c) {
                        out.push(c.to_string());
                    }
                }
                T::Word(w) => {
                    let ps = self.word(w, vowel).unwrap_or_default();
                    if let Some(c) = ps.chars().find(|c| is_vowel(*c) || CONSONANTS.contains(*c)) {
                        vowel = Some(is_vowel(c));
                    }
                    out.push(ps);
                }
            }
        }
        out.reverse();
        let joined = out.concat();
        let mut s = String::new();
        for c in joined.chars() {
            if c == ' ' && (s.ends_with(' ') || s.is_empty()) {
                continue;
            }
            if PUNCTS.contains(c) && s.ends_with(' ') {
                s.pop();
            }
            s.push(c);
        }
        Ok(s.trim().to_owned())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn numbers() {
        assert_eq!(numbers_in_words("In 500 feet, take exit 148 A"), "In five hundred feet, take exit one forty-eight A");
        assert_eq!(numbers_in_words("U.S. 127 and the 407, the A40"), "U.S. one twenty-seven and the four oh seven, the A forty");
        assert_eq!(numbers_in_words("1000 feet, 2 miles, I 96, 1.5 km"), "one thousand feet, two miles, I ninety-six, one point five km");
        assert_eq!(numbers_in_words("exit 73A"), "exit seventy-three A");
    }

    #[test]
    fn stress() {
        assert_eq!(apply_stress("ɹˈOd", Some(0.5)), "ɹˈOd");
        assert_eq!(apply_stress("bɪɡ", Some(2.0)), "bˈɪɡ");
        assert_eq!(apply_stress("ˈæn", Some(-1.0)), "ˌæn");
    }
}
