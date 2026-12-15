//! Text as the index and its queries both see it: folded, split into
//! words, and each word in one canonical spelling.
//!
//! Folding lowercases, takes accents off and drops apostrophes ("Tim
//! Hortons", "McDonald's", "Pâtisserie" become `tim hortons`, `mcdonalds`,
//! `patisserie`). A word then takes the canonical form of its kind: street
//! types, compass directions and the like as their usual abbreviations, and
//! ordinals as numbers ("Avenue" and "Ave." are `ave`, "North" `n`, "First"
//! `1st`). "St" is both Street and Saint, and both become `st`: the index
//! and the query make the same word of either, so the ambiguity never has to
//! be settled.
//!
//! Japanese folds as Japanese search does: katakana as hiragana (スタバ and
//! すたば are one word), full-width Latin and figures as their ASCII. A word
//! breaks where Latin or figures meet CJK ("東京IC" is `東京` and `ic`).

use std::sync::OnceLock;

/// Whether a character is CJK: an ideograph, kana or a CJK symbol.
pub fn is_cjk(c: char) -> bool {
    matches!(c as u32, 0x3040..=0x30FF | 0x31F0..=0x31FF | 0x3400..=0x4DBF | 0x4E00..=0x9FFF | 0xF900..=0xFAFF | 0x20000..=0x3FFFD)
}

/// A character lowercased with its accent off, as up to two characters.
fn fold(c: char, out: &mut String) {
    let c = match c as u32 {
        // Full-width ASCII, and katakana as hiragana.
        0xFF01..=0xFF5E => char::from_u32(c as u32 - 0xFEE0).unwrap_or(c),
        0x30A1..=0x30F6 => char::from_u32(c as u32 - 0x60).unwrap_or(c),
        _ => c,
    };
    for c in c.to_lowercase() {
        let base = match c {
            'à' | 'á' | 'â' | 'ã' | 'ä' | 'å' | 'ā' | 'ă' | 'ą' => 'a',
            'ç' | 'ć' | 'č' | 'ĉ' | 'ċ' => 'c',
            'ď' | 'đ' => 'd',
            'è' | 'é' | 'ê' | 'ë' | 'ē' | 'ĕ' | 'ė' | 'ę' | 'ě' => 'e',
            'ĝ' | 'ğ' | 'ġ' | 'ģ' => 'g',
            'ĥ' | 'ħ' => 'h',
            'ì' | 'í' | 'î' | 'ï' | 'ĩ' | 'ī' | 'ĭ' | 'į' | 'ı' => 'i',
            'ĵ' => 'j',
            'ķ' => 'k',
            'ĺ' | 'ļ' | 'ľ' | 'ŀ' | 'ł' => 'l',
            'ñ' | 'ń' | 'ņ' | 'ň' => 'n',
            'ò' | 'ó' | 'ô' | 'õ' | 'ö' | 'ø' | 'ō' | 'ŏ' | 'ő' => 'o',
            'ŕ' | 'ŗ' | 'ř' => 'r',
            'ś' | 'ŝ' | 'ş' | 'š' => 's',
            'ţ' | 'ť' | 'ŧ' => 't',
            'ù' | 'ú' | 'û' | 'ü' | 'ũ' | 'ū' | 'ŭ' | 'ů' | 'ű' | 'ų' => 'u',
            'ŵ' => 'w',
            'ý' | 'ÿ' | 'ŷ' => 'y',
            'ź' | 'ż' | 'ž' => 'z',
            'æ' => {
                out.push_str("ae");
                continue;
            }
            'œ' => {
                out.push_str("oe");
                continue;
            }
            'ß' => {
                out.push_str("ss");
                continue;
            }
            c => c,
        };
        out.push(base);
    }
}

fn is_apostrophe(c: char) -> bool {
    matches!(c, '\'' | '’' | 'ʼ' | '`' | '´')
}

/// Folded words, before their canonical forms. Letters and digits make
/// words; apostrophes vanish inside them; `&` is a word of its own (`and`);
/// a slash between digits stays ("1/2"); a period after a single letter
/// joins it to the next ("U.S." is `us`); anything else separates.
pub fn words(s: &str) -> Vec<String> {
    let chars: Vec<char> = s.chars().collect();
    let mut out = Vec::new();
    let mut cur = String::new();
    let flush = |cur: &mut String, out: &mut Vec<String>| {
        if !cur.is_empty() {
            out.push(std::mem::take(cur));
        }
    };
    for (i, &c) in chars.iter().enumerate() {
        let next = chars.get(i + 1).copied();
        // Japanese meeting Latin or figures, either way round; but a
        // district's number stays with its 丁目 ("1丁目").
        let chome = c == '丁' && next == Some('目') && i > 0 && chars[i - 1].is_ascii_digit();
        let script_break = i > 0 && chars[i - 1].is_alphanumeric() && (is_cjk(c) != is_cjk(chars[i - 1])) && c != 'ー' && !chome;
        if script_break {
            flush(&mut cur, &mut out);
        }
        if c.is_alphanumeric() || c == 'ー' && !cur.is_empty() {
            fold(c, &mut cur);
        } else if is_apostrophe(c) && !cur.is_empty() && next.is_some_and(|n| n.is_alphanumeric()) {
        } else if c == '/' && cur.chars().last().is_some_and(|p| p.is_ascii_digit()) && next.is_some_and(|n| n.is_ascii_digit()) {
            cur.push('/');
        } else if c == '.' && cur.chars().count() == 1 && cur.chars().all(char::is_alphabetic) && next.is_some_and(char::is_alphabetic) {
        } else if c == '&' {
            flush(&mut cur, &mut out);
            out.push("and".into());
        } else {
            flush(&mut cur, &mut out);
        }
    }
    flush(&mut cur, &mut out);
    out
}

/// A number in kanji (up to 99: 七, 十二, 二十三) as figures.
fn kanji_number(s: &str) -> Option<u32> {
    let digit = |c: char| "〇一二三四五六七八九".chars().position(|d| d == c).map(|d| d as u32);
    let c: Vec<char> = s.chars().collect();
    match c.as_slice() {
        ['十'] => Some(10),
        [d] => digit(*d),
        ['十', d] => Some(10 + digit(*d)?),
        [t, '十'] => Some(10 * digit(*t)?),
        [t, '十', d] => Some(10 * digit(*t)? + digit(*d)?),
        _ => None,
    }
}

/// A Japanese district as the index holds it: its 丁目 numbered in
/// figures ("京橋一丁目" → "京橋1丁目").
pub fn japanese_district(s: &str) -> String {
    let Some(i) = s.find("丁目") else { return s.to_owned() };
    let head = &s[..i];
    // The kanji numeral just before 丁目.
    let start = head.char_indices().rev().take_while(|(_, c)| "〇一二三四五六七八九十".contains(*c)).last().map(|(k, _)| k);
    match start.and_then(|k| Some((k, kanji_number(&head[k..])?))) {
        Some((k, n)) => format!("{}{n}{}", &head[..k], &s[i..]),
        None => s.to_owned(),
    }
}

/// A Japanese address read: the prefecture and locality it names (a
/// municipality, as "中央区" or "横浜市中区"), the district standing for a street
/// ("京橋1丁目"), and the block and building numbers ("7-2").
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct JapaneseAddress {
    pub prefecture: Option<&'static str>,
    pub locality: String,
    pub district: String,
    pub number: Option<String>,
}

/// The ways a query can be read as a Japanese address: "東京都中央区京橋
/// 1-7-2", "京橋一丁目7番2号", "京橋1丁目7-2". Two numbers after the
/// district are read both as 丁目 and 番, and as 番 and 号.
pub fn japanese_address(q: &str) -> Vec<JapaneseAddress> {
    // Figures and dashes as ASCII, no spaces.
    let s: String = q
        .chars()
        .filter(|c| !c.is_whitespace())
        .map(|c| match c as u32 {
            0xFF10..=0xFF19 => char::from_u32(c as u32 - 0xFEE0).unwrap(),
            0xFF0D | 0x2010..=0x2015 | 0x2212 => '-',
            _ => c,
        })
        .collect();
    if !s.chars().any(is_cjk) {
        return Vec::new();
    }
    let mut rest = s.as_str();
    let mut prefecture = None;
    if let Some(p) = STATES.iter().filter(|s| s.2 == "JP").map(|s| s.1).find(|p| rest.starts_with(p)) {
        rest = &rest[p.len()..];
        prefecture = Some(p);
    }
    // The municipality: to its first 市 or 区, a designated city's ward
    // with it; or a district's (郡) town or village.
    let mut locality = String::new();
    let city = rest.char_indices().find(|(_, c)| matches!(c, '市' | '区')).map(|(i, c)| i + c.len_utf8());
    if let Some(mut end) = city {
        if rest[..end].ends_with('市')
            && let Some((j, c)) = rest[end..].char_indices().take(5).find(|(_, c)| *c == '区')
        {
            end += j + c.len_utf8();
        }
        // Not a district's own name ("市ヶ谷"): something must follow.
        if end < rest.len() && end > '市'.len_utf8() {
            locality = rest[..end].to_owned();
            rest = &rest[end..];
        }
    } else if let Some(g) = rest.find('郡')
        && let Some((j, c)) = rest[g..].char_indices().find(|(_, c)| matches!(c, '町' | '村'))
    {
        let end = g + j + c.len_utf8();
        if end < rest.len() {
            locality = rest[..end].to_owned();
            rest = &rest[end..];
        }
    }
    // The district's name, up to its numbers.
    let first_figure = rest.char_indices().find(|(_, c)| c.is_ascii_digit()).map(|(i, _)| i);
    let chome = rest.find("丁目");
    let read = |district: String, numbers: &str| -> Option<JapaneseAddress> {
        let district = japanese_district(&district);
        if district.is_empty() || !district.chars().any(is_cjk) {
            return None;
        }
        // 7番2号, 7番地2, 7-2, 7番, 7.
        let n: String = numbers.replace("番地", "-").replace('番', "-").replace('号', "").replace("の", "-");
        let n = n.trim_matches('-');
        let ok = !n.is_empty() && n.split('-').all(|p| !p.is_empty() && p.chars().all(|c| c.is_ascii_digit())) && n.split('-').count() <= 2;
        Some(JapaneseAddress { prefecture, locality: locality.clone(), district, number: ok.then(|| n.to_owned()) })
    };
    let mut out = Vec::new();
    match (chome, first_figure) {
        // "京橋一丁目7番2号", "京橋1丁目7-2": the district runs to its 丁目.
        (Some(c), _) => out.extend(read(rest[..c + "丁目".len()].to_owned(), &rest[c + "丁目".len()..])),
        // "京橋1-7-2": 丁目, 番 and 号.
        (None, Some(f)) => {
            let (name, numbers) = rest.split_at(f);
            let parts: Vec<&str> = numbers.split('-').collect();
            if parts.len() >= 2 && parts.iter().all(|p| !p.is_empty() && p.chars().all(|c| c.is_ascii_digit() || "番号地".contains(c))) {
                let rest_numbers = parts[1..].join("-");
                out.extend(read(format!("{name}{}丁目", parts[0]), &rest_numbers));
            }
            if parts.len() <= 2 {
                out.extend(read(name.to_owned(), numbers));
            }
        }
        (None, None) => {}
    }
    out.retain(|a| a.number.is_some() || !a.locality.is_empty());
    out
}

/// Words and their canonical forms: the form is what the index holds, the
/// first long form listed is how it's spelled out.
const CANONICAL: &[(&str, &str)] = &[
    // Street types (USPS Publication 28, the common ones, and Canada's).
    ("street", "st"),
    ("str", "st"),
    ("strt", "st"),
    ("avenue", "ave"),
    ("av", "ave"),
    ("aven", "ave"),
    ("avn", "ave"),
    ("road", "rd"),
    ("drive", "dr"),
    ("drv", "dr"),
    ("boulevard", "blvd"),
    ("boul", "blvd"),
    ("blvrd", "blvd"),
    ("lane", "ln"),
    ("court", "ct"),
    ("place", "pl"),
    ("highway", "hwy"),
    ("hiway", "hwy"),
    ("hway", "hwy"),
    ("parkway", "pkwy"),
    ("pky", "pkwy"),
    ("expressway", "expy"),
    ("expwy", "expy"),
    ("freeway", "fwy"),
    ("trail", "trl"),
    ("circle", "cir"),
    ("terrace", "ter"),
    ("turnpike", "tpke"),
    ("square", "sq"),
    ("crossing", "xing"),
    ("crescent", "cres"),
    ("heights", "hts"),
    ("junction", "jct"),
    ("center", "ctr"),
    ("centre", "ctr"),
    ("route", "rte"),
    ("chemin", "ch"),
    // Compass directions.
    ("north", "n"),
    ("south", "s"),
    ("east", "e"),
    ("west", "w"),
    ("northeast", "ne"),
    ("northwest", "nw"),
    ("southeast", "se"),
    ("southwest", "sw"),
    ("nord", "n"),
    ("sud", "s"),
    ("est", "e"),
    ("ouest", "w"),
    // Names' words.
    ("saint", "st"),
    ("sainte", "ste"),
    ("mount", "mt"),
    ("fort", "ft"),
    ("junior", "jr"),
    ("interstate", "i"),
    // Ordinals.
    ("first", "1st"),
    ("second", "2nd"),
    ("third", "3rd"),
    ("fourth", "4th"),
    ("fifth", "5th"),
    ("sixth", "6th"),
    ("seventh", "7th"),
    ("eighth", "8th"),
    ("ninth", "9th"),
    ("tenth", "10th"),
    ("eleventh", "11th"),
    ("twelfth", "12th"),
    ("thirteenth", "13th"),
    ("fourteenth", "14th"),
    ("fifteenth", "15th"),
    ("sixteenth", "16th"),
    ("seventeenth", "17th"),
    ("eighteenth", "18th"),
    ("nineteenth", "19th"),
    ("twentieth", "20th"),
    ("premier", "1st"),
    ("premiere", "1st"),
];

/// Canonical forms that say what kind of street or which way, not which
/// one: a query that leaves them out still matches.
const WEAK: &[&str] = &[
    "st", "ave", "rd", "dr", "blvd", "ln", "ct", "pl", "hwy", "pkwy", "expy", "fwy", "trl", "cir", "ter", "tpke", "sq", "xing", "cres",
    "rte", "ch", "n", "s", "e", "w", "ne", "nw", "se", "sw", "the", "of", "and", "rue",
];

/// The words a canonical form is spelled out as ("st": street, saint...).
pub fn spellings(canonical: &str) -> impl Iterator<Item = &'static str> + '_ {
    CANONICAL.iter().filter(move |(_, c)| *c == canonical).map(|(long, _)| *long)
}

/// Words saying what kind of locality it is, which a query may leave out
/// ("Bath" for Bath Charter Township, "Maine" for Village of Maine).
pub fn is_locality_kind(word: &str) -> bool {
    matches!(word, "township" | "twp" | "charter" | "village" | "city" | "town" | "of" | "county" | "borough" | "municipality" | "ville")
}

/// Whether a canonical word is a compass direction.
pub fn is_direction(word: &str) -> bool {
    matches!(word, "n" | "s" | "e" | "w" | "ne" | "nw" | "se" | "sw")
}

/// A word's canonical form.
pub fn canonical(word: &str) -> &str {
    CANONICAL.iter().find(|(long, _)| *long == word).map_or(word, |(_, c)| c)
}

/// Words in their canonical forms: what the index holds and queries look
/// up.
pub fn normalize(s: &str) -> Vec<String> {
    words(s).into_iter().map(|w| canonical(&w).to_owned()).collect()
}

/// Whether a canonical word only says the kind of street or a direction.
pub fn is_weak(word: &str) -> bool {
    WEAK.contains(&word)
}

/// The canonical forms whose spelled-out word starts with `prefix`: a word
/// still being typed ("aven", "nort") as what the index holds.
pub fn completions(prefix: &str) -> Vec<&'static str> {
    let mut out: Vec<&'static str> =
        CANONICAL.iter().filter(|(long, c)| long.starts_with(prefix) && !c.starts_with(prefix)).map(|(_, c)| *c).collect();
    out.sort_unstable();
    out.dedup();
    out
}

/// Whether query word `q` matches index word `w`: the same, or (for a word
/// being typed) the start of it or of the word it abbreviates.
pub fn prefix_of(q: &str, w: &str) -> bool {
    w.starts_with(q) || CANONICAL.iter().any(|(long, c)| *c == w && long.starts_with(q))
}

/// Edits (insertions, deletions, substitutions and swaps of neighbours)
/// between two words, if at most `max`.
pub fn edits(a: &str, b: &str, max: usize) -> Option<usize> {
    let (a, b): (Vec<char>, Vec<char>) = (a.chars().collect(), b.chars().collect());
    if a.len().abs_diff(b.len()) > max {
        return None;
    }
    let w = b.len() + 1;
    let mut d = vec![0usize; (a.len() + 1) * w];
    for i in 0..=a.len() {
        d[i * w] = i;
    }
    for (j, v) in d.iter_mut().enumerate().take(b.len() + 1) {
        *v = j;
    }
    for i in 1..=a.len() {
        let mut row_min = usize::MAX;
        for j in 1..=b.len() {
            let sub = d[(i - 1) * w + j - 1] + (a[i - 1] != b[j - 1]) as usize;
            let mut v = sub.min(d[(i - 1) * w + j] + 1).min(d[i * w + j - 1] + 1);
            if i > 1 && j > 1 && a[i - 1] == b[j - 2] && a[i - 2] == b[j - 1] {
                v = v.min(d[(i - 2) * w + j - 2] + 1);
            }
            d[i * w + j] = v;
            row_min = row_min.min(v);
        }
        if row_min > max {
            return None;
        }
    }
    let r = d[a.len() * w + b.len()];
    (r <= max).then_some(r)
}

/// How many edits a word of this length may be misspelt by and still match.
/// As [`tolerance`], for a word: none for Japanese, whose every character
/// counts (東京 and 東宮 are other places).
pub fn word_tolerance(word: &str, len: usize) -> usize {
    if has_cjk(word) { 0 } else { tolerance(len) }
}

/// Whether text has CJK in it.
pub fn has_cjk(s: &str) -> bool {
    !s.is_ascii() && s.chars().any(is_cjk)
}

pub fn tolerance(len: usize) -> usize {
    match len {
        0..=4 => 0,
        5..=8 => 1,
        _ => 2,
    }
}

/// A house number: its numeric part, for ordering and interpolating, and
/// the whole of it folded, for matching exactly ("12B", "71-21",
/// "N123W4567", "123 1/2" as `12b`, `71-21`, `n123w4567`, `123 1/2`).
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct HouseNumber {
    pub number: u32,
    pub text: String,
}

impl HouseNumber {
    /// A house number as written, if it looks like one: digits, perhaps
    /// after a grid letter and before letters, a hyphen and more digits, or
    /// a fraction.
    pub fn parse(s: &str) -> Option<Self> {
        let mut text = String::new();
        for c in s.trim().chars() {
            if c.is_alphanumeric() {
                fold(c, &mut text);
            } else if matches!(c, '-' | '/' | ' ') {
                text.push(c);
            } else {
                return None;
            }
        }
        let text = text.split_whitespace().collect::<Vec<_>>().join(" ");
        let b = text.as_bytes();
        if b.is_empty() || b.len() > 16 {
            return None;
        }
        // Wisconsin's grid addresses start with a direction letter.
        let start = usize::from(b.len() > 1 && b[0].is_ascii_alphabetic() && b[1].is_ascii_digit());
        let digits = b[start..].iter().take_while(|c| c.is_ascii_digit()).count();
        if digits == 0 || digits > 7 {
            return None;
        }
        let rest = &text[start + digits..];
        // After the digits: a letter or two, a hyphenated part, a grid's
        // second half, or a fraction.
        let ok = rest.is_empty()
            || (rest.len() <= 2 && rest.bytes().all(|c| c.is_ascii_alphabetic()))
            || (rest.starts_with('-') && rest.len() > 1 && rest[1..].bytes().all(|c| c.is_ascii_alphanumeric()))
            || (start == 1 && rest.len() > 1 && rest.as_bytes()[0].is_ascii_alphabetic() && rest[1..].bytes().all(|c| c.is_ascii_digit()))
            || (rest.starts_with(' ') && rest[1..].contains('/') && rest[1..].bytes().all(|c| c.is_ascii_digit() || c == b'/'));
        if !ok {
            return None;
        }
        let number = text[start..start + digits].parse().ok()?;
        Some(HouseNumber { number, text })
    }

    /// Whether this is a plain number, nothing after it.
    pub fn plain(&self) -> bool {
        self.text.bytes().all(|c| c.is_ascii_digit())
    }
}

/// A postcode, if the words make one: a US ZIP code (five digits, perhaps
/// with four more), or a Canadian code (letter digit letter, digit letter
/// digit, with or without its space). Uppercase, without spaces; a ZIP
/// code's last four dropped.
pub fn postcode(words: &[&str]) -> Option<(String, usize)> {
    let w = words.first()?;
    let b = w.as_bytes();
    if b.len() == 5 && b.iter().all(u8::is_ascii_digit) {
        // ZIP+4 as one word ("48823-1234") is split by the tokenizer, so a
        // following four digits are part of it.
        let used = if words.get(1).is_some_and(|n| n.len() == 4 && n.bytes().all(|c| c.is_ascii_digit())) { 2 } else { 1 };
        return Some((w.to_string(), used));
    }
    let canadian = |s: &[u8]| {
        s.len() == 6
            && s.iter().enumerate().all(|(i, c)| if i % 2 == 0 { c.is_ascii_alphabetic() } else { c.is_ascii_digit() })
    };
    if canadian(b) {
        return Some((w.to_ascii_uppercase(), 1));
    }
    if b.len() == 3 && let Some(n) = words.get(1) {
        let joined = format!("{w}{n}");
        if canadian(joined.as_bytes()) {
            return Some((joined.to_ascii_uppercase(), 2));
        }
    }
    None
}

/// A Canadian postcode's forward sortation area: its first three.
pub fn postcode_area(code: &str) -> &str {
    if code.len() == 6 && code.as_bytes()[0].is_ascii_alphabetic() { &code[..3] } else { code }
}

/// Words that introduce a unit within a building.
const UNIT_WORDS: &[&str] = &["apt", "apartment", "unit", "suite", "ste", "room", "rm", "floor", "fl", "lot", "space", "spc", "bldg", "building", "trlr", "dept", "no"];

/// Whether `w` (folded) introduces a unit, given the word after it: "Ste
/// 200" does, "Ste Foy" doesn't.
pub fn is_unit_word(w: &str, next: Option<&str>) -> bool {
    UNIT_WORDS.contains(&w) && next.is_some_and(|n| n.chars().any(|c| c.is_ascii_digit()) || n.chars().count() == 1)
}

/// States, provinces and territories: code, name, country.
pub const STATES: &[(&str, &str, &str)] = &[
    ("AL", "Alabama", "US"),
    ("AK", "Alaska", "US"),
    ("AZ", "Arizona", "US"),
    ("AR", "Arkansas", "US"),
    ("CA", "California", "US"),
    ("CO", "Colorado", "US"),
    ("CT", "Connecticut", "US"),
    ("DE", "Delaware", "US"),
    ("DC", "District of Columbia", "US"),
    ("FL", "Florida", "US"),
    ("GA", "Georgia", "US"),
    ("HI", "Hawaii", "US"),
    ("ID", "Idaho", "US"),
    ("IL", "Illinois", "US"),
    ("IN", "Indiana", "US"),
    ("IA", "Iowa", "US"),
    ("KS", "Kansas", "US"),
    ("KY", "Kentucky", "US"),
    ("LA", "Louisiana", "US"),
    ("ME", "Maine", "US"),
    ("MD", "Maryland", "US"),
    ("MA", "Massachusetts", "US"),
    ("MI", "Michigan", "US"),
    ("MN", "Minnesota", "US"),
    ("MS", "Mississippi", "US"),
    ("MO", "Missouri", "US"),
    ("MT", "Montana", "US"),
    ("NE", "Nebraska", "US"),
    ("NV", "Nevada", "US"),
    ("NH", "New Hampshire", "US"),
    ("NJ", "New Jersey", "US"),
    ("NM", "New Mexico", "US"),
    ("NY", "New York", "US"),
    ("NC", "North Carolina", "US"),
    ("ND", "North Dakota", "US"),
    ("OH", "Ohio", "US"),
    ("OK", "Oklahoma", "US"),
    ("OR", "Oregon", "US"),
    ("PA", "Pennsylvania", "US"),
    ("RI", "Rhode Island", "US"),
    ("SC", "South Carolina", "US"),
    ("SD", "South Dakota", "US"),
    ("TN", "Tennessee", "US"),
    ("TX", "Texas", "US"),
    ("UT", "Utah", "US"),
    ("VT", "Vermont", "US"),
    ("VA", "Virginia", "US"),
    ("WA", "Washington", "US"),
    ("WV", "West Virginia", "US"),
    ("WI", "Wisconsin", "US"),
    ("WY", "Wyoming", "US"),
    ("PR", "Puerto Rico", "US"),
    ("VI", "United States Virgin Islands", "US"),
    ("GU", "Guam", "US"),
    ("AS", "American Samoa", "US"),
    ("MP", "Northern Mariana Islands", "US"),
    ("AB", "Alberta", "CA"),
    ("BC", "British Columbia", "CA"),
    ("MB", "Manitoba", "CA"),
    ("NB", "New Brunswick", "CA"),
    ("NL", "Newfoundland and Labrador", "CA"),
    ("NS", "Nova Scotia", "CA"),
    ("NT", "Northwest Territories", "CA"),
    ("NU", "Nunavut", "CA"),
    ("ON", "Ontario", "CA"),
    ("PE", "Prince Edward Island", "CA"),
    ("QC", "Quebec", "CA"),
    ("SK", "Saskatchewan", "CA"),
    ("YT", "Yukon", "CA"),
    ("AGS", "Aguascalientes", "MX"),
    ("BC", "Baja California", "MX"),
    ("BCS", "Baja California Sur", "MX"),
    ("CAMP", "Campeche", "MX"),
    ("CHIS", "Chiapas", "MX"),
    ("CHIH", "Chihuahua", "MX"),
    ("CDMX", "Ciudad de Mexico", "MX"),
    ("COAH", "Coahuila", "MX"),
    ("COL", "Colima", "MX"),
    ("DGO", "Durango", "MX"),
    ("GTO", "Guanajuato", "MX"),
    ("GRO", "Guerrero", "MX"),
    ("HGO", "Hidalgo", "MX"),
    ("JAL", "Jalisco", "MX"),
    ("MEX", "Estado de Mexico", "MX"),
    ("MICH", "Michoacan", "MX"),
    ("MOR", "Morelos", "MX"),
    ("NAY", "Nayarit", "MX"),
    ("NL", "Nuevo Leon", "MX"),
    ("OAX", "Oaxaca", "MX"),
    ("PUE", "Puebla", "MX"),
    ("QRO", "Queretaro", "MX"),
    ("QROO", "Quintana Roo", "MX"),
    ("SLP", "San Luis Potosi", "MX"),
    ("SIN", "Sinaloa", "MX"),
    ("SON", "Sonora", "MX"),
    ("TAB", "Tabasco", "MX"),
    ("TAMPS", "Tamaulipas", "MX"),
    ("TLAX", "Tlaxcala", "MX"),
    ("VER", "Veracruz", "MX"),
    ("YUC", "Yucatan", "MX"),
    ("ZAC", "Zacatecas", "MX"),
    // Japan's prefectures, by their names: codes are figures.
    ("北海道", "北海道", "JP"),
    ("青森県", "青森県", "JP"),
    ("岩手県", "岩手県", "JP"),
    ("宮城県", "宮城県", "JP"),
    ("秋田県", "秋田県", "JP"),
    ("山形県", "山形県", "JP"),
    ("福島県", "福島県", "JP"),
    ("茨城県", "茨城県", "JP"),
    ("栃木県", "栃木県", "JP"),
    ("群馬県", "群馬県", "JP"),
    ("埼玉県", "埼玉県", "JP"),
    ("千葉県", "千葉県", "JP"),
    ("東京都", "東京都", "JP"),
    ("神奈川県", "神奈川県", "JP"),
    ("新潟県", "新潟県", "JP"),
    ("富山県", "富山県", "JP"),
    ("石川県", "石川県", "JP"),
    ("福井県", "福井県", "JP"),
    ("山梨県", "山梨県", "JP"),
    ("長野県", "長野県", "JP"),
    ("岐阜県", "岐阜県", "JP"),
    ("静岡県", "静岡県", "JP"),
    ("愛知県", "愛知県", "JP"),
    ("三重県", "三重県", "JP"),
    ("滋賀県", "滋賀県", "JP"),
    ("京都府", "京都府", "JP"),
    ("大阪府", "大阪府", "JP"),
    ("兵庫県", "兵庫県", "JP"),
    ("奈良県", "奈良県", "JP"),
    ("和歌山県", "和歌山県", "JP"),
    ("鳥取県", "鳥取県", "JP"),
    ("島根県", "島根県", "JP"),
    ("岡山県", "岡山県", "JP"),
    ("広島県", "広島県", "JP"),
    ("山口県", "山口県", "JP"),
    ("徳島県", "徳島県", "JP"),
    ("香川県", "香川県", "JP"),
    ("愛媛県", "愛媛県", "JP"),
    ("高知県", "高知県", "JP"),
    ("福岡県", "福岡県", "JP"),
    ("佐賀県", "佐賀県", "JP"),
    ("長崎県", "長崎県", "JP"),
    ("熊本県", "熊本県", "JP"),
    ("大分県", "大分県", "JP"),
    ("宮崎県", "宮崎県", "JP"),
    ("鹿児島県", "鹿児島県", "JP"),
    ("沖縄県", "沖縄県", "JP"),
];

/// No state: [`STATES`] indices are below this.
pub const NO_STATE: u8 = u8::MAX;

/// Each state's name as canonical words.
fn state_words() -> &'static Vec<Vec<String>> {
    static WORDS: OnceLock<Vec<Vec<String>>> = OnceLock::new();
    WORDS.get_or_init(|| STATES.iter().map(|s| normalize(s.1)).collect())
}

/// The state a name (its canonical words) is, by name or code, among those
/// of `country` if given.
pub fn state_by_name(words: &[String]) -> Vec<u8> {
    let joined = words.join("");
    let mut out: Vec<u8> = STATES
        .iter()
        .enumerate()
        .filter(|(i, s)| state_words()[*i] == words || (words.len() == 1 && s.0.eq_ignore_ascii_case(&joined)))
        .map(|(i, _)| i as u8)
        .collect();
    out.dedup();
    out
}

/// How many of the last words name a state, and which states they could be:
/// the longest name that fits.
pub fn trailing_state(words: &[String]) -> Option<(usize, Vec<u8>)> {
    (1..=words.len().min(4)).rev().find_map(|n| {
        let s = state_by_name(&words[words.len() - n..]);
        (!s.is_empty()).then_some((n, s))
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn folding_and_words() {
        assert_eq!(words("McDonald's"), ["mcdonalds"]);
        assert_eq!(words("Pâtisserie Saint-Honoré"), ["patisserie", "saint", "honore"]);
        assert_eq!(words("U.S. 127"), ["us", "127"]);
        assert_eq!(words("A&W"), ["a", "and", "w"]);
        assert_eq!(words("123 1/2 Main St."), ["123", "1/2", "main", "st"]);
        assert_eq!(words("M-21"), ["m", "21"]);
        // Kana folds, full-width forms are ASCII, and Japanese stands apart
        // from Latin and figures.
        assert_eq!(words("スターバックス"), ["すたーばっくす"]);
        assert_eq!(words("東京ＩＣ"), ["東京", "ic"]);
        assert_eq!(words("国道16号"), ["国道", "16", "号"]);
        assert_eq!(words("とちのき通り"), ["とちのき通り"]);
        assert_eq!(word_tolerance("東京駅前", 4), 0);
        assert_eq!(words("京橋1丁目"), ["京橋", "1丁目"]);
    }

    #[test]
    fn japanese_addresses() {
        let a = |locality: &str, district: &str, number: Option<&str>| JapaneseAddress {
            prefecture: None,
            locality: locality.into(),
            district: district.into(),
            number: number.map(str::to_owned),
        };
        assert_eq!(japanese_district("京橋一丁目"), "京橋1丁目");
        assert_eq!(japanese_district("宮崎二十三丁目"), "宮崎23丁目");
        assert_eq!(japanese_address("東京都中央区京橋1-7-2")[0], JapaneseAddress { prefecture: Some("東京都"), ..a("中央区", "京橋1丁目", Some("7-2")) });
        assert_eq!(japanese_address("京橋一丁目7番2号")[0], a("", "京橋1丁目", Some("7-2")));
        assert_eq!(japanese_address("横浜市中区山下町279"), [a("横浜市中区", "山下町", Some("279"))]);
        assert_eq!(japanese_address("新宿区西新宿2-8-1")[0], a("新宿区", "西新宿2丁目", Some("8-1")));
        // Two numbers: as 丁目 and 番, and as 番 and 号.
        let two = japanese_address("有楽町1-3");
        assert!(two.contains(&a("", "有楽町1丁目", Some("3"))) && two.contains(&a("", "有楽町", Some("1-3"))), "{two:?}");
        assert!(japanese_address("Main Street 12").is_empty());
    }

    #[test]
    fn canonical_forms_agree() {
        assert_eq!(normalize("North Grand River Avenue"), normalize("N Grand River Ave."));
        assert_eq!(normalize("Saint Johns"), normalize("St. Johns"));
        assert_eq!(normalize("First Street"), ["1st", "st"]);
        assert_eq!(normalize("Rue Sainte-Catherine Ouest"), ["rue", "ste", "catherine", "w"]);
    }

    #[test]
    fn typing() {
        assert!(prefix_of("aven", "ave"));
        assert!(prefix_of("mai", "main"));
        assert!(!prefix_of("x", "ave"));
        assert!(completions("boul").contains(&"blvd"));
    }

    #[test]
    fn misspellings() {
        assert_eq!(edits("michigan", "michigna", 1), Some(1));
        assert_eq!(edits("lansing", "lancing", 1), Some(1));
        assert_eq!(edits("grand", "grnd", 1), Some(1));
        assert_eq!(edits("abc", "xyz", 1), None);
    }

    #[test]
    fn house_numbers() {
        assert_eq!(HouseNumber::parse("123").unwrap().number, 123);
        assert_eq!(HouseNumber::parse("12B").unwrap().text, "12b");
        assert_eq!(HouseNumber::parse("71-21").unwrap().number, 71);
        assert_eq!(HouseNumber::parse("N123W4567").unwrap().number, 123);
        assert_eq!(HouseNumber::parse("123 1/2").unwrap().text, "123 1/2");
        assert!(HouseNumber::parse("Main").is_none());
        assert!(HouseNumber::parse("1st").is_some_and(|h| h.text == "1st"));
    }

    #[test]
    fn postcodes_and_states() {
        assert_eq!(postcode(&["48879"]), Some(("48879".into(), 1)));
        assert_eq!(postcode(&["48879", "1234"]), Some(("48879".into(), 2)));
        assert_eq!(postcode(&["k1a", "0b1"]), Some(("K1A0B1".into(), 2)));
        assert_eq!(postcode(&["main"]), None);
        let w = normalize("Lansing MI");
        assert_eq!(trailing_state(&w).map(|s| s.0), Some(1));
        let w = normalize("Charlotte North Carolina");
        assert_eq!(trailing_state(&w).map(|s| s.0), Some(2));
    }
}
