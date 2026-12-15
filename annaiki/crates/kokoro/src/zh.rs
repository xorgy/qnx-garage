//! Mandarin as misaki's `zh.ZHG2P` gives Kokoro v1.0 (its legacy call):
//! digits as Chinese numerals (cn2an), Chinese punctuation as Latin, words
//! by jieba, each syllable's pinyin to IPA (misaki's transcription, after
//! stefantaubert's pinyin-to-ipa), its tone an arrow.

use pinyin::ToPinyin;

pub struct Mandarin {
    jieba: jieba_rs::Jieba,
}

const DIGITS: [char; 10] = ['零', '一', '二', '三', '四', '五', '六', '七', '八', '九'];

/// An integer in Chinese numerals, as cn2an writes it: 十五, 三百, 一千零五.
fn numerals(n: u64) -> String {
    fn under_10k(n: u64, leading: bool) -> String {
        let mut out = String::new();
        let mut zero = false;
        for (unit, place) in [(1000, "千"), (100, "百"), (10, "十"), (1, "")] {
            let d = n / unit % 10;
            if d == 0 {
                zero = !out.is_empty();
                continue;
            }
            if zero {
                out.push('零');
                zero = false;
            }
            // 十五, not 一十五, at the head of a number.
            if !(unit == 10 && d == 1 && out.is_empty() && leading) {
                out.push(DIGITS[d as usize]);
            }
            out.push_str(place);
        }
        out
    }
    if n == 0 {
        return "零".into();
    }
    let mut out = String::new();
    for (scale, word) in [(100_000_000, "亿"), (10_000, "万"), (1, "")] {
        let part = n / scale % 10_000;
        if part == 0 {
            continue;
        }
        if !out.is_empty() && part < 1000 {
            out.push('零');
        }
        out += &under_10k(part, out.is_empty());
        out += word;
    }
    out
}

/// Arabic numerals as Chinese: "1.5公里" → "一点五公里".
fn an2cn(text: &str) -> String {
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
        while i < chars.len() && chars[i].is_ascii_digit() {
            i += 1;
        }
        let whole: String = chars[start..i].iter().collect();
        out += &numerals(whole.parse().unwrap_or(0));
        if chars.get(i) == Some(&'.') && chars.get(i + 1).is_some_and(|c| c.is_ascii_digit()) {
            out.push('点');
            i += 1;
            while i < chars.len() && chars[i].is_ascii_digit() {
                out.push(DIGITS[chars[i].to_digit(10).unwrap_or(0) as usize]);
                i += 1;
            }
        }
    }
    out
}

fn map_punctuation(text: &str) -> String {
    let mut s = text.to_owned();
    for (from, to) in [
        ("、", ", "),
        ("，", ", "),
        ("。", ". "),
        ("．", ". "),
        ("！", "! "),
        ("：", ": "),
        ("；", "; "),
        ("？", "? "),
        ("«", " “"),
        ("»", "” "),
        ("《", " “"),
        ("》", "” "),
        ("「", " “"),
        ("」", "” "),
        ("【", " “"),
        ("】", "” "),
        ("（", " ("),
        ("）", ") "),
    ] {
        s = s.replace(from, to);
    }
    s.trim().to_owned()
}

fn han(c: char) -> bool {
    ('\u{4e00}'..='\u{9fff}').contains(&c)
}

/// Words whose characters' usual readings aren't theirs.
const READINGS: [(&str, &str); 13] = [
    ("行驶", "xing2 shi3"),
    ("银行", "yin2 hang2"),
    ("重新", "chong2 xin1"),
    ("重庆", "chong2 qing4"),
    ("长沙", "chang2 sha1"),
    ("长春", "chang2 chun1"),
    ("长安", "chang2 an1"),
    ("厦门", "xia4 men2"),
    ("大约", "da4 yue1"),
    ("大約", "da4 yue1"),
    ("行駛", "xing2 shi3"),
    ("调头", "diao4 tou2"),
    ("乘坐", "cheng2 zuo4"),
];

/// A syllable's pinyin, tone numbered at its end ("zhuan3"), as IPA.
fn syllable(py: &str) -> String {
    let (normal, tone) = match py.chars().last().and_then(|c| c.to_digit(10)) {
        Some(t) => (&py[..py.len() - 1], t),
        None => (py, 5),
    };
    let normal = normal.replace('v', "ü");
    let tone = ["", "˥", "˧˥", "˧˩˧", "˥˩", ""][tone.min(5) as usize];
    let toned = |parts: &[&str]| parts.iter().map(|p| p.replace('0', tone)).collect::<String>();
    match normal.as_str() {
        "io" => return toned(&["j", "ɔ0"]),
        "ê" => return toned(&["ɛ0"]),
        "er" => return toned(&["ɚ0"]),
        "o" => return toned(&["ɔ0"]),
        "hm" => return toned(&["h", "m0"]),
        "hng" => return toned(&["h", "ŋ0"]),
        "m" => return toned(&["m0"]),
        "n" => return toned(&["n0"]),
        "ng" => return toned(&["ŋ0"]),
        _ => {}
    }
    const INITIALS: [(&str, &str); 21] = [
        ("zh", "\u{ab67}"),
        ("ch", "\u{ab67}ʰ"),
        ("sh", "ʂ"),
        ("b", "p"),
        ("c", "ʦʰ"),
        ("d", "t"),
        ("f", "f"),
        ("g", "k"),
        ("h", "x"),
        ("j", "ʨ"),
        ("k", "kʰ"),
        ("l", "l"),
        ("m", "m"),
        ("n", "n"),
        ("p", "pʰ"),
        ("q", "ʨʰ"),
        ("r", "ɻ"),
        ("s", "s"),
        ("t", "tʰ"),
        ("x", "ɕ"),
        ("z", "ʦ"),
    ];
    let initial = INITIALS.iter().find(|(p, _)| normal.starts_with(p)).copied();
    let rest = initial.map_or(normal.as_str(), |(p, _)| &normal[p.len()..]);
    // The final as written strictly: y and w spelled out, ü after j, q
    // and x, the abbreviated finals whole.
    let strict = match (initial.map(|i| i.0), rest) {
        (None, r) => match r {
            "yi" => "i".to_owned(),
            "yu" => "ü".into(),
            "wu" => "u".into(),
            r if r.starts_with("yu") => format!("ü{}", &r[2..]),
            r if r.starts_with('y') => {
                let f = &r[1..];
                if f == "ou" { "iou".into() } else if f.starts_with('i') { f.into() } else { format!("i{f}") }
            }
            r if r.starts_with('w') => {
                let f = &r[1..];
                match f {
                    "ei" => "uei".into(),
                    "en" => "uen".into(),
                    f => format!("u{f}"),
                }
            }
            r => r.into(),
        },
        (Some("j" | "q" | "x"), r) if r.starts_with('u') => format!("ü{}", &r[1..]),
        (_, "iu") => "iou".into(),
        (_, "ui") => "uei".into(),
        (_, "un") => "uen".into(),
        (_, r) => r.into(),
    };
    let fin: &[&str] = match (initial.map(|i| i.0), strict.as_str()) {
        (Some("zh" | "ch" | "sh" | "r"), "i") => &["ɻ̩0"],
        (Some("z" | "c" | "s"), "i") => &["ɹ̩0"],
        (_, f) => match f {
            "a" => &["a0"],
            "ai" => &["ai̯0"],
            "an" => &["a0", "n"],
            "ang" => &["a0", "ŋ"],
            "ao" => &["au̯0"],
            "e" => &["ɤ0"],
            "ei" => &["ei̯0"],
            "en" => &["ə0", "n"],
            "eng" => &["ə0", "ŋ"],
            "i" => &["i0"],
            "ia" => &["j", "a0"],
            "ian" => &["j", "ɛ0", "n"],
            "iang" => &["j", "a0", "ŋ"],
            "iao" => &["j", "au̯0"],
            "ie" => &["j", "e0"],
            "in" => &["i0", "n"],
            "iou" => &["j", "ou̯0"],
            "ing" => &["i0", "ŋ"],
            "iong" => &["j", "ʊ0", "ŋ"],
            "ong" => &["ʊ0", "ŋ"],
            "ou" => &["ou̯0"],
            "u" => &["u0"],
            "uei" => &["w", "ei̯0"],
            "ua" => &["w", "a0"],
            "uai" => &["w", "ai̯0"],
            "uan" => &["w", "a0", "n"],
            "uen" => &["w", "ə0", "n"],
            "uang" => &["w", "a0", "ŋ"],
            "ueng" => &["w", "ə0", "ŋ"],
            "uo" | "o" => &["w", "o0"],
            "ü" => &["y0"],
            "üe" => &["ɥ", "e0"],
            "üan" => &["ɥ", "ɛ0", "n"],
            "ün" => &["y0", "n"],
            _ => &[],
        },
    };
    let mut out = initial.map_or(String::new(), |i| i.1.to_owned());
    out += &toned(fin);
    out
}

/// misaki's retone: tones as arrows, the apical vowels as ɨ.
fn retone(p: &str) -> String {
    p.replace("˧˩˧", "↓").replace("˧˥", "↗").replace("˥˩", "↘").replace('˥', "→").replace("ɻ̩", "ɨ").replace("ɹ̩", "ɨ")
}

impl Mandarin {
    pub fn new() -> Mandarin {
        Mandarin { jieba: jieba_rs::Jieba::new() }
    }

    fn word(&self, w: &str) -> String {
        if let Some((_, r)) = READINGS.iter().find(|(word, _)| *word == w) {
            return r.split(' ').map(|py| retone(&syllable(py))).collect();
        }
        w.chars()
            .map(|c| match c.to_pinyin() {
                Some(p) => retone(&syllable(p.with_tone_num_end())),
                None => c.to_string(),
            })
            .collect()
    }

    pub fn phonemes(&self, text: &str) -> Result<String, String> {
        let text = map_punctuation(&an2cn(text));
        let mut out = String::new();
        let mut run = String::new();
        let mut in_han = false;
        let flush = |run: &mut String, out: &mut String, was_han: bool| {
            if was_han {
                let words: Vec<String> = self.jieba.cut(run, false).into_iter().map(|t| self.word(t.word)).collect();
                out.push_str(&words.join(" "));
            } else {
                out.push_str(run);
            }
            run.clear();
        };
        for c in text.chars() {
            if han(c) != in_han && !run.is_empty() {
                flush(&mut run, &mut out, in_han);
            }
            in_han = han(c);
            run.push(c);
        }
        flush(&mut run, &mut out, in_han);
        Ok(out.replace('\u{32f}', ""))
    }
}

impl Default for Mandarin {
    fn default() -> Self {
        Mandarin::new()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn numbers() {
        assert_eq!(an2cn("300米"), "三百米");
        assert_eq!(an2cn("15公里"), "十五公里");
        assert_eq!(an2cn("1.5公里"), "一点五公里");
        assert_eq!(an2cn("1005"), "一千零五");
        assert_eq!(an2cn("110"), "一百一十");
    }

    #[test]
    fn syllables() {
        assert_eq!(retone(&syllable("zhuan3")), "ꭧwa↓n");
        assert_eq!(retone(&syllable("shi4")), "ʂɨ↘");
        assert_eq!(retone(&syllable("yue1")), "ɥe→");
        assert_eq!(retone(&syllable("you3")), "jou̯↓");
        assert_eq!(retone(&syllable("qu4")), "ʨʰy↘");
        assert_eq!(retone(&syllable("de5")), "tɤ");
    }
}
