//! Steering: names the user's likely to say (the places around them),
//! leaned toward as they're said. Each name's tokens are a path in a trie;
//! a token that starts a name, or goes on with one begun, has its
//! log-probability raised, so a name the model half hears comes out as
//! it's spelled, and one it doesn't hear isn't forced.

use std::collections::HashMap;

/// GPT-2's pieces, as its pattern splits text before byte pairs are
/// merged: `'s|'t|'re|'ve|'m|'ll|'d| ?\p{L}+| ?\p{N}+| ?[^\s\p{L}\p{N}]+|\s+(?!\S)|\s+`.
pub(crate) fn pieces(text: &str) -> Vec<&str> {
    let chars: Vec<(usize, char)> = text.char_indices().collect();
    let at = |i: usize| chars.get(i).map_or(text.len(), |c| c.0);
    let letter = |c: char| c.is_alphabetic();
    let number = |c: char| c.is_numeric();
    let other = |c: char| !c.is_whitespace() && !c.is_alphabetic() && !c.is_numeric();
    let mut out = Vec::new();
    let mut i = 0;
    while i < chars.len() {
        let start = i;
        let c = chars[i].1;
        if c == '\'' {
            let rest = &text[at(i + 1)..];
            if let Some(n) = ["s", "t", "re", "ve", "m", "ll", "d"].iter().find(|s| rest.starts_with(**s)).map(|s| s.len()) {
                i += 1 + n;
                out.push(&text[at(start)..at(i)]);
                continue;
            }
        }
        let spaced = c == ' ' && chars.get(i + 1).is_some_and(|n| !n.1.is_whitespace());
        let first = if spaced { i + 1 } else { i };
        let f = chars[first].1;
        let class: Option<&dyn Fn(char) -> bool> = if letter(f) {
            Some(&letter)
        } else if number(f) {
            Some(&number)
        } else if other(f) {
            Some(&other)
        } else {
            None
        };
        match class {
            Some(class) => {
                i = first;
                while i < chars.len() && class(chars[i].1) {
                    i += 1;
                }
            }
            None => {
                while i < chars.len() && chars[i].1.is_whitespace() {
                    i += 1;
                }
                // A run of spaces before a word leaves its last to the word.
                if i < chars.len() && i - start > 1 {
                    i -= 1;
                }
            }
        }
        out.push(&text[at(start)..at(i)]);
    }
    out
}

/// Byte-pair encoding: a vocabulary's tokens by their bytes, and its
/// merges by rank.
pub(crate) struct Encoder {
    pub ids: HashMap<Vec<u8>, u32>,
    pub ranks: HashMap<(Vec<u8>, Vec<u8>), usize>,
}

impl Encoder {
    /// From a Hugging Face `tokenizer.json`'s model.
    pub fn new(tokenizer: &serde_json::Value) -> Encoder {
        let bytes = crate::byte_chars();
        let unspell = |t: &str| -> Vec<u8> { t.chars().filter_map(|c| bytes.get(&c).copied()).collect() };
        let model = &tokenizer["model"];
        let ids = model["vocab"].as_object().into_iter().flatten().filter_map(|(t, id)| Some((unspell(t), id.as_u64()? as u32))).collect();
        let merges = model["merges"].as_array().into_iter().flatten().filter_map(|m| m.as_str()?.split_once(' '));
        let ranks = merges.enumerate().map(|(rank, (a, b))| ((unspell(a), unspell(b)), rank)).collect();
        Encoder { ids, ranks }
    }

    pub fn encode(&self, text: &str) -> Vec<u32> {
        let mut out = Vec::new();
        for piece in pieces(text) {
            let mut symbols: Vec<Vec<u8>> = piece.bytes().map(|b| vec![b]).collect();
            loop {
                let best = symbols.windows(2).enumerate().filter_map(|(i, w)| self.ranks.get(&(w[0].clone(), w[1].clone())).map(|&r| (r, i))).min();
                let Some((_, i)) = best else { break };
                let next = symbols.remove(i + 1);
                symbols[i].extend(next);
            }
            out.extend(symbols.iter().filter_map(|s| self.ids.get(s).copied()));
        }
        out
    }
}

/// A text's letters and digits, lowercased, each with where it is in
/// the text.
pub(crate) fn folded(text: &str) -> Vec<(char, std::ops::Range<usize>)> {
    text.char_indices().filter(|(_, c)| c.is_alphanumeric()).flat_map(|(i, c)| c.to_lowercase().map(move |l| (l, i..i + c.len_utf8()))).collect()
}

/// The stretch of `text` (folded) that `name` (folded) comes nearest to,
/// of whole words (or any characters, in scripts without spaces): where it
/// is in the text, and how many letters differ.
pub(crate) fn nearest(name: &[char], text: &[(char, std::ops::Range<usize>)]) -> Option<(std::ops::Range<usize>, usize)> {
    let (n, m) = (name.len(), text.len());
    if n == 0 || m == 0 {
        return None;
    }
    let spaceless = |c: char| matches!(c as u32, 0x3040..=0x30ff | 0x3400..=0x9fff | 0xac00..=0xd7af | 0xf900..=0xfaff);
    // Whether a word starts at each letter, and ends before it.
    let joined = |j: usize| j > 0 && j < m && text[j - 1].1.end == text[j].1.start && !spaceless(text[j - 1].0) && !spaceless(text[j].0);
    // Edits to make the name of text ending at each letter, and where
    // that stretch starts (Sellers').
    let far = n + m + 1;
    let mut row: Vec<(usize, usize)> = (0..=m).map(|j| (if joined(j) { far } else { 0 }, j)).collect();
    for (i, &c) in name.iter().enumerate() {
        let mut next = vec![(i + 1, 0); m + 1];
        for j in 1..=m {
            let same = (row[j - 1].0 + (text[j - 1].0 != c) as usize, row[j - 1].1);
            let skip_name = (row[j].0 + 1, row[j].1);
            let skip_text = (next[j - 1].0 + 1, next[j - 1].1);
            next[j] = [same, skip_name, skip_text].into_iter().min_by_key(|e| e.0).unwrap();
        }
        row = next;
    }
    let (end, &(edits, start)) = row.iter().enumerate().skip(1).filter(|&(j, _)| !joined(j)).min_by_key(|(_, e)| e.0)?;
    (start < end && edits < far).then(|| (text[start].1.start..text[end - 1].1.end, edits))
}

/// The names, as a trie of their tokens.
#[derive(Default)]
pub struct Names {
    /// Each node's children, by token; the root is the first.
    nodes: Vec<HashMap<u32, u32>>,
    /// How many tokens into its names each node is.
    depth: Vec<usize>,
    /// Whether a name ends there.
    ends: Vec<bool>,
}

impl Names {
    pub(crate) fn new(spellings: impl IntoIterator<Item = Vec<u32>>) -> Names {
        let (mut nodes, mut depth, mut ends) = (vec![HashMap::new()], vec![0], vec![false]);
        for tokens in spellings {
            let mut at = 0usize;
            for t in tokens {
                let next = nodes.len() as u32;
                let n = *nodes[at].entry(t).or_insert(next);
                if n == next {
                    nodes.push(HashMap::new());
                    depth.push(depth[at] + 1);
                    ends.push(false);
                }
                at = n as usize;
            }
            ends[at] = at != 0;
        }
        Names { nodes, depth, ends }
    }

    pub fn is_empty(&self) -> bool {
        self.nodes.len() <= 1
    }

    /// Tokens that would start a name, or go on with one of `begun`:
    /// each with how far into its name it'd be.
    pub(crate) fn next(&self, begun: &[u32]) -> HashMap<u32, usize> {
        let mut out = HashMap::new();
        for &n in std::iter::once(&0).chain(begun) {
            let d = self.depth[n as usize];
            for &t in self.nodes[n as usize].keys() {
                let e = out.entry(t).or_insert(d);
                *e = (*e).max(d);
            }
        }
        out
    }

    /// The names begun, after `token`, of those begun before it; and
    /// whether it ended one.
    pub(crate) fn after(&self, begun: &[u32], token: u32) -> (Vec<u32>, bool) {
        let reached: Vec<u32> = std::iter::once(&0).chain(begun).filter_map(|&n| self.nodes[n as usize].get(&token).copied()).collect();
        let ended = reached.iter().any(|&n| self.ends[n as usize]);
        let mut out: Vec<u32> = reached.into_iter().filter(|&n| !self.nodes[n as usize].is_empty()).collect();
        out.sort_unstable();
        out.dedup();
        (out, ended)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn pieces_as_gpt2_splits() {
        assert_eq!(pieces("Navigate to Daybreak Coffee"), ["Navigate", " to", " Daybreak", " Coffee"]);
        assert_eq!(pieces("Tim Hortons' 24-hour  drive"), ["Tim", " Hortons", "'", " 24", "-", "hour", " ", " drive"]);
        assert_eq!(pieces("it's 東京駅"), ["it", "'s", " 東京駅"]);
    }

    /// As the `tokenizers` library encodes them, where turbo's tokenizer
    /// has been fetched.
    #[test]
    fn encodes_as_tokenizers_does() {
        let Ok(json) = std::fs::read(crate::default_dir("turbo").join("tokenizer.json")) else { return };
        let e = Encoder::new(&serde_json::from_slice(&json).unwrap());
        let cases: [(&str, &[u32]); 7] = [
            (" Daybreak Coffee", &[5226, 13225, 25481]),
            ("Tim Hortons", &[32278, 389, 477, 892]),
            (" 東京駅八重洲口", &[220, 18413, 31375, 165, 100, 227, 33453, 12624, 48706, 18144]),
            (" Rue Sainte-Catherine Ouest", &[497, 622, 318, 491, 975, 12, 34, 16351, 422, 11493]),
            (" McDonald's", &[16889, 311]),
            (" Straße am Großen Wannsee 42", &[43817, 669, 12981, 8989, 343, 969, 17109, 14034]),
            (" Café São José", &[46701, 526, 22401, 34342]),
        ];
        for (text, ids) in cases {
            assert_eq!(e.encode(text), ids, "{text}");
        }
    }

    #[test]
    fn nearest_stretch() {
        let text = "Emmène-moi Copy Branch.";
        let name: Vec<char> = folded("Copper Branch").into_iter().map(|c| c.0).collect();
        let (at, edits) = nearest(&name, &folded(text)).unwrap();
        assert_eq!((&text[at], edits), ("Copy Branch", 3));
        // Not inside a word.
        let bmo: Vec<char> = "bmo".chars().collect();
        assert_eq!(nearest(&bmo, &folded("Emmène-moi")).map(|n| n.1), Some(2));
        let (at, _) = nearest(&"丸の内二丁目".chars().collect::<Vec<_>>(), &folded("丸の内に日の留まで案内して")).unwrap();
        assert!("丸の内に日の留まで案内して"[at].starts_with("丸の内"));
    }

    #[test]
    fn trie_goes_on_with_what_began() {
        let n = Names::new([vec![1, 2, 3], vec![1, 4], vec![5]]);
        let first = n.next(&[]);
        assert_eq!(first.keys().copied().collect::<std::collections::BTreeSet<_>>(), [1, 5].into());
        let (begun, ended) = n.after(&[], 1);
        assert!(!ended);
        let next = n.next(&begun);
        assert_eq!(next.get(&2), Some(&1));
        assert_eq!(next.get(&4), Some(&1));
        // A name ended isn't begun any more.
        assert_eq!(n.after(&begun, 4), (vec![], true));
        // One ending where a longer one goes on.
        let n = Names::new([vec![1], vec![1, 2]]);
        assert_eq!(n.after(&[], 1), (vec![1], true));
    }
}
