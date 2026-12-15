//! Kokoro-82M (v1.0), speech from text: phonemes as misaki gives the
//! model them, then the model, by ONNX Runtime, as 24 kHz samples.
//!
//! What it reads is in one directory (`tools/kokoro/fetch.sh` fills it):
//! the model (`model.onnx`), its vocabulary (`config.json`), voices
//! (`voices/<name>.bin`, a style vector for each length of phonemes),
//! misaki's English lexicons and Japanese word list, and IPADIC for
//! Japanese readings. ONNX Runtime's and eSpeak NG's libraries are loaded
//! from the system when first wanted.

mod en;
mod espeak;
mod ja;
mod zh;

pub use espeak::speak as espeak;

use std::collections::HashMap;
use std::path::{Path, PathBuf};

pub const RATE: u32 = 24_000;

/// Phonemes the model takes at once, less the two ends.
const MAX_PHONEMES: usize = 510;
const STYLE: usize = 256;

/// The languages Kokoro speaks, as its codes name them.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum Lang {
    /// a
    AmericanEnglish,
    /// b
    BritishEnglish,
    /// e
    Spanish,
    /// e, as Latin America says it (eSpeak's es-419): s, not θ, for z
    /// and soft c.
    LatinAmericanSpanish,
    /// f
    French,
    /// h
    Hindi,
    /// i
    Italian,
    /// j
    Japanese,
    /// p
    BrazilianPortuguese,
    /// z
    Mandarin,
}

impl Lang {
    /// A woman's voice of the language's, and a man's.
    pub fn voices(self) -> [&'static str; 2] {
        match self {
            Lang::AmericanEnglish => ["af_heart", "am_michael"],
            Lang::BritishEnglish => ["bf_emma", "bm_george"],
            Lang::Spanish | Lang::LatinAmericanSpanish => ["ef_dora", "em_alex"],
            Lang::French => ["ff_siwis", "ff_siwis"],
            Lang::Hindi => ["hf_alpha", "hm_omega"],
            Lang::Italian => ["if_sara", "im_nicola"],
            Lang::Japanese => ["jf_alpha", "jm_kumo"],
            Lang::BrazilianPortuguese => ["pf_dora", "pm_alex"],
            Lang::Mandarin => ["zf_xiaobei", "zm_yunxi"],
        }
    }
}

/// The directory Kokoro's files are in: `$ANNAIKI_KOKORO`, else
/// ~/.local/share/annaiki/kokoro.
pub fn default_dir() -> PathBuf {
    if let Some(d) = std::env::var_os("ANNAIKI_KOKORO") {
        return d.into();
    }
    let home = std::env::var_os("HOME").map(PathBuf::from).unwrap_or_default();
    home.join(".local/share/annaiki/kokoro")
}

/// Each language's way to phonemes, made when first wanted.
#[derive(Default)]
struct G2p {
    english: [Option<en::English>; 2],
    japanese: Option<ja::Japanese>,
    mandarin: Option<zh::Mandarin>,
}

pub struct Kokoro {
    dir: PathBuf,
    session: ort::session::Session,
    _env: ort::environment::Environment,
    vocab: HashMap<char, i64>,
    voices: HashMap<String, Vec<f32>>,
    g2p: G2p,
}

fn err(e: impl std::fmt::Display) -> String {
    e.to_string()
}

/// ONNX Runtime's library: `$ORT_DYLIB_PATH`, else the system's.
fn onnxruntime() -> PathBuf {
    std::env::var_os("ORT_DYLIB_PATH").map(PathBuf::from).unwrap_or_else(|| "libonnxruntime.so.1".into())
}

/// The vocabulary in Kokoro's config.json: each phoneme's token.
fn vocab(dir: &Path) -> Result<HashMap<char, i64>, String> {
    let text = std::fs::read_to_string(dir.join("config.json")).map_err(|e| format!("config.json: {e}"))?;
    let v: serde_json::Value = serde_json::from_str(&text).map_err(err)?;
    let m = v.get("vocab").and_then(|v| v.as_object()).ok_or("config.json has no vocab")?;
    Ok(m.iter().filter_map(|(k, v)| Some((k.chars().next()?, v.as_i64()?))).collect())
}

impl Kokoro {
    /// The model in `dir`, run on `threads` threads.
    pub fn open(dir: &Path, threads: usize) -> Result<Kokoro, String> {
        let env = ort::init_from(onnxruntime()).map_err(err)?.with_name("annaiki-kokoro").build().map_err(err)?;
        let session = ort::session::Session::builder(&env)
            .map_err(err)?
            .with_intra_threads(threads)
            .map_err(err)?
            .commit_from_file(dir.join("model.onnx"))
            .map_err(err)?;
        Ok(Kokoro { dir: dir.to_owned(), session, _env: env, vocab: vocab(dir)?, voices: HashMap::new(), g2p: G2p::default() })
    }

    /// A text's phonemes, as misaki gives them in the language.
    pub fn phonemes(&mut self, lang: Lang, text: &str) -> Result<String, String> {
        let dir = &self.dir;
        match lang {
            Lang::AmericanEnglish | Lang::BritishEnglish => {
                let british = lang == Lang::BritishEnglish;
                let slot = &mut self.g2p.english[british as usize];
                if slot.is_none() {
                    *slot = Some(en::English::open(dir, british)?);
                }
                slot.as_ref().unwrap().phonemes(text)
            }
            Lang::Japanese => {
                if self.g2p.japanese.is_none() {
                    self.g2p.japanese = Some(ja::Japanese::open(dir)?);
                }
                self.g2p.japanese.as_ref().unwrap().phonemes(text)
            }
            Lang::Mandarin => self.g2p.mandarin.get_or_insert_with(zh::Mandarin::new).phonemes(text),
            Lang::Spanish => espeak::sentence("es", text),
            Lang::LatinAmericanSpanish => espeak::sentence("es-419", text),
            Lang::French => espeak::sentence("fr-fr", &east(text)),
            Lang::Hindi => espeak::sentence("hi", text),
            Lang::Italian => espeak::sentence("it", text),
            Lang::BrazilianPortuguese => espeak::sentence("pt-br", text),
        }
    }

    fn voice(&mut self, name: &str) -> Result<&[f32], String> {
        if !self.voices.contains_key(name) {
            let path = self.dir.join("voices").join(format!("{name}.bin"));
            let bytes = std::fs::read(&path).map_err(|e| format!("{}: {e}", path.display()))?;
            let floats = bytes.chunks_exact(4).map(|b| f32::from_le_bytes([b[0], b[1], b[2], b[3]])).collect();
            self.voices.insert(name.to_owned(), floats);
        }
        Ok(&self.voices[name])
    }

    /// Phonemes said by a voice at a speed (1 as it's made), as samples
    /// at [`RATE`]: in pieces of what the model takes at once, split at
    /// sentences' and clauses' ends.
    pub fn speak_phonemes(&mut self, voice: &str, phonemes: &str, speed: f32) -> Result<Vec<f32>, String> {
        let tokens: Vec<i64> = phonemes.chars().filter_map(|c| self.vocab.get(&c).copied()).collect();
        let mut out = Vec::new();
        let mut start = 0;
        while start < tokens.len() {
            let mut end = (start + MAX_PHONEMES).min(tokens.len());
            if end < tokens.len() {
                let stops: Vec<i64> = ['.', '!', '?', ';', ',', ' '].iter().filter_map(|c| self.vocab.get(c).copied()).collect();
                if let Some(cut) = (start + 1..end).rev().find(|&i| stops.contains(&tokens[i])) {
                    end = cut + 1;
                }
            }
            out.extend(self.run(voice, &tokens[start..end], speed)?);
            start = end;
        }
        Ok(out)
    }

    fn run(&mut self, voice: &str, tokens: &[i64], speed: f32) -> Result<Vec<f32>, String> {
        let n = tokens.len();
        let style = self.voice(voice)?;
        let row = n.min(style.len() / STYLE - 1);
        let style = style[row * STYLE..(row + 1) * STYLE].to_vec();
        let mut ids = Vec::with_capacity(n + 2);
        ids.push(0);
        ids.extend_from_slice(tokens);
        ids.push(0);
        use ort::value::Tensor;
        let inputs = ort::inputs![
            "input_ids" => Tensor::from_array((vec![1i64, ids.len() as i64], ids)).map_err(err)?,
            "style" => Tensor::from_array((vec![1i64, STYLE as i64], style)).map_err(err)?,
            "speed" => Tensor::from_array((vec![1i64], vec![speed])).map_err(err)?,
        ];
        let outputs = self.session.run(inputs).map_err(err)?;
        let (_, samples) = outputs["waveform"].try_extract_tensor::<f32>().map_err(err)?;
        Ok(samples.to_vec())
    }

    /// Text said in a language by a voice, as samples at [`RATE`].
    pub fn speak(&mut self, lang: Lang, voice: &str, text: &str, speed: f32) -> Result<Vec<f32>, String> {
        let ps = self.phonemes(lang, text)?;
        self.speak_phonemes(voice, &ps, speed)
    }
}

/// French with "est" the compass point's, as eSpeak reads it only spelled
/// "èst" ("rue Notre-Dame Est", "vers l'est"): its verb has no place in
/// what's said.
fn east(text: &str) -> String {
    let chars: Vec<char> = text.chars().collect();
    let mut out = String::with_capacity(text.len());
    let mut i = 0;
    while i < chars.len() {
        let word = chars.get(i..i + 3).is_some_and(|w| w[0].eq_ignore_ascii_case(&'e') && w[1] == 's' && w[2] == 't');
        let before = i.checked_sub(1).map(|j| chars[j]);
        let after = chars.get(i + 3);
        if word && !before.is_some_and(char::is_alphabetic) && !after.is_some_and(|c| c.is_alphabetic()) {
            out.push(if chars[i] == 'E' { 'È' } else { 'è' });
            out.push_str("st");
            i += 3;
        } else {
            out.push(chars[i]);
            i += 1;
        }
    }
    out
}

/// Samples as a 16-bit mono WAV file's bytes.
pub fn wav(samples: &[f32]) -> Vec<u8> {
    let data = (samples.len() * 2) as u32;
    let mut out = Vec::with_capacity(44 + data as usize);
    out.extend_from_slice(b"RIFF");
    out.extend_from_slice(&(36 + data).to_le_bytes());
    out.extend_from_slice(b"WAVEfmt ");
    out.extend_from_slice(&16u32.to_le_bytes());
    out.extend_from_slice(&1u16.to_le_bytes());
    out.extend_from_slice(&1u16.to_le_bytes());
    out.extend_from_slice(&RATE.to_le_bytes());
    out.extend_from_slice(&(RATE * 2).to_le_bytes());
    out.extend_from_slice(&2u16.to_le_bytes());
    out.extend_from_slice(&16u16.to_le_bytes());
    out.extend_from_slice(b"data");
    out.extend_from_slice(&data.to_le_bytes());
    for s in samples {
        out.extend_from_slice(&((s.clamp(-1.0, 1.0) * 32767.0) as i16).to_le_bytes());
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Kokoro's files, where they've been fetched.
    fn engine() -> Option<Kokoro> {
        let dir = default_dir();
        dir.join("model.onnx").exists().then(|| Kokoro::open(&dir, 2).expect("open Kokoro"))
    }

    /// A prompt in each language, as misaki's rules give its phonemes.
    #[test]
    fn phonemes() {
        let Some(mut k) = engine() else { return };
        for (lang, text, ps) in [
            (Lang::AmericanEnglish, "Keep left to stay on I 96 East.", "kˈip lˈɛft tə stˈA ˌɔn ˈI nˈIndi sˈɪks ˈist."),
            (Lang::AmericanEnglish, "In 500 feet, turn right onto U.S. 127.", "ɪn fˈIv hˈʌndɹəd fˈit, tˈɜɹn ɹˈIt ˈɑntˌu jˌuˈɛs wˈʌn twˈɛnti sˈɛvən."),
            (Lang::BritishEnglish, "At the roundabout, take the third exit onto the M40.", "ˌat ðə ɹˈWndəbWt, tˈAk ðə θˈɜːd ˈɛksɪt ˈɒntuː ði ˈɛm fˈɔːti."),
            (Lang::Japanese, "まもなく、左方向、出口です。横浜公園方面です。", "mamonakɯ, çidaɾʲi hoːkoː, deɡɯʨi desɨ. jokohamakoːeɴ hoːmeɴ desɨ."),
            (Lang::Japanese, "およそ300メートル先、二つ目の信号を右方向です。", "ojoso saɴ bʲakɯ meːtoɾɯ sakʲi, ɸɯtaʦɨ me no ɕiŋɡoː o mʲiɡʲi hoːkoː desɨ."),
            (Lang::Mandarin, "已到达目的地附近，本次导航结束。", "i↓ tau↘ta↗ mu↘tɤti↘ fu↘ʨi↘n, pə↓nʦʰɨ↘ tau↓xa↗ŋ ʨje↗ʂu↘."),
            (Lang::Spanish, "En la rotonda, tome la tercera salida.", "en la rotˈonda, tˈome la teɾθˈeɾa salˈiða."),
            (Lang::LatinAmericanSpanish, "Tome la tercera salida.", "tˈome la teɾsˈeɾa salˈiða."),
            (Lang::French, "Au rond-point, prenez la deuxième sortie.", "o ʁˈɔ̃pwˈɛ̃, pʁənˈe la døzjˈɛm sɔʁtˈi."),
            (Lang::French, "Tournez à droite sur la rue Notre-Dame Est.", "tuʁnˈez a dʁwˈat syʁ la ʁˈy notʁdˈam ˈɛst."),
            (Lang::Italian, "Al secondo semaforo, svolta a sinistra.", "al sekˈondo semˈaforo, zvˈɔlta a sinˈistra."),
        ] {
            assert_eq!(k.phonemes(lang, text).unwrap(), ps, "{text}");
        }
    }

    /// Said, a sentence comes out about as long as it takes to say.
    #[test]
    fn speaks() {
        let Some(mut k) = engine() else { return };
        let samples = k.speak(Lang::AmericanEnglish, "af_heart", "Turn right onto Main Street.", 1.0).unwrap();
        let seconds = samples.len() as f64 / RATE as f64;
        assert!((1.0..4.0).contains(&seconds), "{seconds} s");
        assert!(samples.iter().any(|s| s.abs() > 0.1));
    }
}
