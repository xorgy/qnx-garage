//! Speech to text by OpenAI's Whisper, all in Rust, for the viewer's voice
//! input: the model by candle on the CPU, its log-mel input and its tokens'
//! text worked out here, and on Linux the microphone heard through
//! PipeWire.
//!
//! A model is a directory (`tools/whisper/fetch.sh` fills one) of the
//! model's `config.json`, its weights as `model.safetensors`, and its
//! `tokenizer.json`, as Hugging Face keeps OpenAI's releases. Weights
//! quantized are kept beside them, made the first time they're asked for
//! (`model-q4k.gguf`); with them, the released ones may go.

#[cfg(target_os = "linux")]
pub mod listen;
mod steer;

pub use steer::Names;

pub use candle_core::quantized::GgmlDType;
use candle_core::quantized::{QTensor, gguf_file};
use candle_core::{Device, IndexOp, Tensor};
use candle_nn::VarBuilder;
use candle_transformers::models::whisper::{self as m, Config, audio};
use std::collections::HashMap;
use std::path::{Path, PathBuf};

/// Samples a second the model hears.
pub const RATE: u32 = m::SAMPLE_RATE as u32;

/// Tokens said at most for one window.
const MOST_TOKENS: usize = 224;

/// How the weights are kept.
#[derive(Clone, Copy, Debug, PartialEq)]
pub enum Weights {
    /// As released, 16-bit floats, run as 32-bit.
    Released,
    /// Quantized on disk, made floats again as they're loaded: as quick
    /// as released, its file half the size (`Q8_0`) or less.
    Stored(GgmlDType),
    /// Quantized in memory too: smaller there, but slower on a CPU, by
    /// 5x for `Q8_0` and 2.5x for `Q4K`, where candle multiplies them a
    /// row at a time.
    Quantized(GgmlDType),
}

impl Weights {
    /// By name: `released`, a quantization (`q8_0`, `q4k`) stored, or one
    /// run (`q8_0:run`).
    pub fn named(name: &str) -> Option<Weights> {
        let dtype = |q: &str| match q {
            "q8_0" => Some(GgmlDType::Q8_0),
            "q5_0" => Some(GgmlDType::Q5_0),
            "q4_0" => Some(GgmlDType::Q4_0),
            "q6k" => Some(GgmlDType::Q6K),
            "q5k" => Some(GgmlDType::Q5K),
            "q4k" => Some(GgmlDType::Q4K),
            _ => None,
        };
        match name.split_once(':') {
            _ if name == "released" => Some(Weights::Released),
            Some((q, "run")) => dtype(q).map(Weights::Quantized),
            None => dtype(name).map(Weights::Stored),
            _ => None,
        }
    }
}

/// Whether `dir` has a model's weights: as released, or quantized.
pub fn has_weights(dir: &Path) -> bool {
    dir.join("model.safetensors").is_file()
        || std::fs::read_dir(dir).into_iter().flatten().flatten().any(|e| e.file_name().to_string_lossy().starts_with("model-") && e.file_name().to_string_lossy().ends_with(".gguf"))
}

/// The model, as floats or quantized.
enum Model {
    Released(m::model::Whisper),
    Quantized(m::quantized_model::Whisper),
}

impl Model {
    fn encode(&mut self, mel: &Tensor) -> candle_core::Result<Tensor> {
        match self {
            Model::Released(w) => w.encoder.forward(mel, true),
            Model::Quantized(w) => w.encoder.forward(mel, true),
        }
    }

    fn decode(&mut self, tokens: &Tensor, features: &Tensor, flush: bool) -> candle_core::Result<Tensor> {
        match self {
            Model::Released(w) => w.decoder.forward(tokens, features, flush),
            Model::Quantized(w) => w.decoder.forward(tokens, features, flush),
        }
    }

    fn logits(&self, ys: &Tensor) -> candle_core::Result<Tensor> {
        match self {
            Model::Released(w) => w.decoder.final_linear(ys),
            Model::Quantized(w) => w.decoder.final_linear(ys),
        }
    }
}

pub struct Whisper {
    model: Model,
    config: Config,
    device: Device,
    filters: Vec<f32>,
    /// Each token's text, as bytes (its byte-level spelling undone).
    texts: Vec<Vec<u8>>,
    special: HashMap<String, u32>,
    /// The languages' tokens, and their codes.
    languages: Vec<(u32, String)>,
    /// Tokens never said: the model's own list, the specials, timestamps.
    suppressed: Vec<bool>,
    /// Frames of log-mel the encoder's given at the least: a window
    /// shorter than 30 s is quicker, if a little less sure.
    pub context: usize,
    encoder: steer::Encoder,
    /// Names leaned toward, and by how much: the log-probability added to
    /// a token going on with a name, and to one starting one.
    pub names: Names,
    pub lean: f32,
    pub lean_first: f32,
    /// What's added to ending, just after a name: a place's name is
    /// where an ask for it stops.
    pub lean_end: f32,
    /// Tokens that end a sentence ("。", "."), which may come between a
    /// name and the end.
    stops: Vec<u32>,
    /// The names, folded, and as written.
    named: Vec<(Vec<char>, String)>,
    /// How much less likely than what was heard a name said in its place
    /// may be, and still be taken (log-probability).
    pub lean_swap: f32,
}

/// Names tried in place of what was heard, at most.
const CANDIDATES: usize = 8;

/// What was heard: its words, and the language they're in.
#[derive(Clone, Debug)]
pub struct Heard {
    pub text: String,
    pub language: String,
}

/// The model's directory: `$ANNAIKI_WHISPER/<name>`, else
/// `~/.local/share/annaiki/whisper/<name>`.
pub fn default_dir(name: &str) -> PathBuf {
    let base = std::env::var_os("ANNAIKI_WHISPER").map(PathBuf::from).unwrap_or_else(|| {
        let home = std::env::var_os("HOME").map(PathBuf::from).unwrap_or_default();
        home.join(".local/share/annaiki/whisper")
    });
    base.join(name)
}

/// GPT-2's byte-level spelling: each byte as the character tokens write it
/// with, and back.
pub(crate) fn byte_chars() -> HashMap<char, u8> {
    let mut printable: Vec<u32> = (b'!' as u32..=b'~' as u32).chain(0xA1..=0xAC).chain(0xAE..=0xFF).collect();
    let mut chars: Vec<u32> = printable.clone();
    let mut n = 0;
    for b in 0..256u32 {
        if !printable.contains(&b) {
            printable.push(b);
            chars.push(256 + n);
            n += 1;
        }
    }
    printable.iter().zip(&chars).map(|(&b, &c)| (char::from_u32(c).unwrap(), b as u8)).collect()
}

/// The mel filters librosa makes (Slaney's scale and areas), as Whisper's
/// `mel_filters.npz` keeps them: `n_mels` rows of `1 + n_fft/2`.
fn mel_filters(rate: f64, n_fft: usize, n_mels: usize) -> Vec<f32> {
    let hz_to_mel = |f: f64| {
        let (sp, min_log_hz, logstep) = (200.0 / 3.0, 1000.0, (6.4f64).ln() / 27.0);
        if f >= min_log_hz { min_log_hz / sp + (f / min_log_hz).ln() / logstep } else { f / sp }
    };
    let mel_to_hz = |m: f64| {
        let (sp, min_log_hz, logstep) = (200.0 / 3.0, 1000.0, (6.4f64).ln() / 27.0);
        let min_log_mel = min_log_hz / sp;
        if m >= min_log_mel { min_log_hz * (logstep * (m - min_log_mel)).exp() } else { m * sp }
    };
    let bins = 1 + n_fft / 2;
    let freqs: Vec<f64> = (0..bins).map(|i| i as f64 * rate / n_fft as f64).collect();
    let (lo, hi) = (hz_to_mel(0.0), hz_to_mel(rate / 2.0));
    let mel_f: Vec<f64> = (0..n_mels + 2).map(|i| mel_to_hz(lo + (hi - lo) * i as f64 / (n_mels + 1) as f64)).collect();
    let mut out = vec![0f32; n_mels * bins];
    for i in 0..n_mels {
        let enorm = 2.0 / (mel_f[i + 2] - mel_f[i]);
        for (k, &f) in freqs.iter().enumerate() {
            let lower = (f - mel_f[i]) / (mel_f[i + 1] - mel_f[i]);
            let upper = (mel_f[i + 2] - f) / (mel_f[i + 2] - mel_f[i + 1]);
            out[i * bins + k] = (lower.min(upper).max(0.0) * enorm) as f32;
        }
    }
    out
}

fn err(e: impl std::fmt::Display) -> String {
    e.to_string()
}

/// The weights quantized as `dtype`, made from the released ones if they
/// aren't yet. Matrices are quantized; vectors, the convolutions and the
/// decoder's positions are kept as 32-bit floats.
fn quantized(dir: &Path, dtype: GgmlDType) -> Result<PathBuf, String> {
    let path = dir.join(format!("model-{}.gguf", format!("{dtype:?}").to_lowercase()));
    if path.exists() {
        return Ok(path);
    }
    if !dir.join("model.safetensors").exists() {
        return Err(format!("neither {} nor model.safetensors", path.display()));
    }
    let tensors = candle_core::safetensors::load(dir.join("model.safetensors"), &Device::Cpu).map_err(err)?;
    let mut names: Vec<&String> = tensors.keys().collect();
    names.sort();
    let mut q = Vec::with_capacity(names.len());
    for name in names {
        let t = tensors[name].to_dtype(candle_core::DType::F32).map_err(err)?;
        let matrix = t.rank() == 2 && t.dims()[1] % dtype.block_size() == 0 && !name.contains("embed_positions");
        q.push((name.as_str(), QTensor::quantize(&t, if matrix { dtype } else { GgmlDType::F32 }).map_err(err)?));
    }
    let partial = path.with_extension("gguf.partial");
    let mut out = std::io::BufWriter::new(std::fs::File::create(&partial).map_err(|e| format!("{}: {e}", partial.display()))?);
    gguf_file::write(&mut out, &[], &q.iter().map(|(n, t)| (*n, t)).collect::<Vec<_>>()).map_err(err)?;
    std::io::Write::flush(&mut out).map_err(err)?;
    std::fs::rename(&partial, &path).map_err(err)?;
    Ok(path)
}

impl Whisper {
    /// The model in `dir`, its weights kept as `weights` says.
    pub fn open(dir: &Path, weights: Weights) -> Result<Whisper, String> {
        let config: Config = serde_json::from_slice(&std::fs::read(dir.join("config.json")).map_err(|e| format!("config.json: {e}"))?).map_err(err)?;
        let tokenizer: serde_json::Value =
            serde_json::from_slice(&std::fs::read(dir.join("tokenizer.json")).map_err(|e| format!("tokenizer.json: {e}"))?).map_err(err)?;
        let device = Device::Cpu;
        let model = match weights {
            Weights::Released => {
                // SAFETY: the weights' file isn't changed while it's mapped.
                let vb = unsafe { VarBuilder::from_mmaped_safetensors(&[dir.join("model.safetensors")], m::DTYPE, &device) }.map_err(err)?;
                Model::Released(m::model::Whisper::load(&vb, config.clone()).map_err(err)?)
            }
            Weights::Stored(dtype) => {
                let path = quantized(dir, dtype)?;
                let mut file = std::io::BufReader::new(std::fs::File::open(&path).map_err(|e| format!("{}: {e}", path.display()))?);
                let content = gguf_file::Content::read(&mut file).map_err(err)?;
                let mut tensors = HashMap::new();
                for name in content.tensor_infos.keys() {
                    let t = content.tensor(&mut file, name, &device).map_err(err)?.dequantize(&device).map_err(err)?;
                    tensors.insert(name.clone(), t);
                }
                let vb = VarBuilder::from_tensors(tensors, m::DTYPE, &device);
                Model::Released(m::model::Whisper::load(&vb, config.clone()).map_err(err)?)
            }
            Weights::Quantized(dtype) => {
                let vb = m::quantized_model::VarBuilder::from_gguf(quantized(dir, dtype)?, &device).map_err(err)?;
                Model::Quantized(m::quantized_model::Whisper::load(&vb, config.clone()).map_err(err)?)
            }
        };

        // Its tokens' texts, and the special ones by name.
        let encoder = steer::Encoder::new(&tokenizer);
        let mut texts: Vec<Vec<u8>> = vec![Vec::new(); config.vocab_size];
        for (t, &id) in &encoder.ids {
            if let Some(text) = texts.get_mut(id as usize) {
                *text = t.clone();
            }
        }
        let mut special = HashMap::new();
        for t in tokenizer["added_tokens"].as_array().into_iter().flatten() {
            if let (Some(id), Some(content)) = (t["id"].as_u64(), t["content"].as_str()) {
                special.insert(content.to_owned(), id as u32);
            }
        }
        let id = |name: &str| special.get(name).copied().ok_or(format!("no {name} token"));
        let (sot, translate, no_timestamps) = (id(m::SOT_TOKEN)?, id(m::TRANSLATE_TOKEN)?, id(m::NO_TIMESTAMPS_TOKEN)?);
        // The languages' tokens come after the start's, up to translating's.
        let languages: Vec<(u32, String)> = special
            .iter()
            .filter(|&(_, &i)| i > sot && i < translate)
            .map(|(t, &i)| (i, t.trim_start_matches("<|").trim_end_matches("|>").to_owned()))
            .collect();
        let suppressed: Vec<bool> =
            (0..config.vocab_size as u32).map(|i| config.suppress_tokens.contains(&i) || i > no_timestamps || (i >= sot && special.values().any(|&s| s == i))).collect();
        let filters = mel_filters(m::SAMPLE_RATE as f64, m::N_FFT, config.num_mel_bins);
        let stops = [".", "。", "!", "?", "！", "？"].iter().map(|p| encoder.encode(p)).filter(|t| t.len() == 1).map(|t| t[0]).collect();
        Ok(Whisper { model, config, device, filters, texts, special, languages, suppressed, context: m::N_FRAMES, encoder, names: Names::default(), lean: 3.0, lean_first: 1.0, lean_end: 2.0, stops, named: Vec::new(), lean_swap: 6.0 })
    }

    /// `text` as the model's tokens.
    pub fn encode(&self, text: &str) -> Vec<u32> {
        self.encoder.encode(text)
    }

    /// Lean toward `names`, as they'd be written starting a sentence or
    /// after a word, and lowercased there as some languages write them;
    /// and try those near what's heard in its place.
    pub fn steer<S: AsRef<str>>(&mut self, names: &[S]) {
        let names: Vec<&str> = names.iter().map(|n| n.as_ref().trim()).filter(|n| !n.is_empty()).collect();
        let spellings = names.iter().flat_map(|n| [self.encode(n), self.encode(&format!(" {n}")), self.encode(&format!(" {}", n.to_lowercase()))]);
        self.names = Names::new(spellings.collect::<Vec<_>>());
        self.named = names.iter().map(|n| (steer::folded(n).into_iter().map(|c| c.0).collect(), n.to_string())).collect();
    }

    /// How likely the model finds `said`, then the end, after `prefix`.
    fn likelihood(&mut self, features: &Tensor, prefix: &[u32], said: &[u32], eot: u32) -> Result<f32, String> {
        let all: Vec<u32> = prefix.iter().chain(said).copied().collect();
        let t = Tensor::new(all.as_slice(), &self.device).map_err(err)?.unsqueeze(0).map_err(err)?;
        let ys = self.model.decode(&t, features, false).map_err(err)?;
        let logits = self.model.logits(&ys.i((..1, prefix.len() - 1..)).map_err(err)?).map_err(err)?.i(0).map_err(err)?;
        let lp: Vec<Vec<f32>> = candle_nn::ops::log_softmax(&logits, 1).map_err(err)?.to_vec2().map_err(err)?;
        Ok(said.iter().chain([&eot]).zip(&lp).map(|(&t, row)| row[t as usize]).sum())
    }

    /// What was heard, or a name near it said in its place where the model
    /// finds that about as likely: a name the speech comes near but greedy
    /// decoding spelled otherwise, and ending just after it.
    fn rescore(&mut self, features: &Tensor, prefix: &[u32], said: Vec<u32>, eot: u32) -> Result<Vec<u32>, String> {
        if self.named.is_empty() || said.is_empty() {
            return Ok(said);
        }
        let text = String::from_utf8_lossy(&said.iter().flat_map(|&t| self.texts.get(t as usize).cloned().unwrap_or_default()).collect::<Vec<u8>>()).into_owned();
        let letters = steer::folded(&text);
        let mut near: Vec<(f32, String)> = self
            .named
            .iter()
            .filter(|(f, _)| f.len() >= 3)
            .filter_map(|(f, name)| {
                let (at, edits) = steer::nearest(f, &letters)?;
                // Near, but not the same: at most a letter in three wrong.
                // Lowercase too, as a sentence may have it.
                let (before, after) = (&text[..at.start], &text[at.end..]);
                (edits > 0 && edits * 3 <= f.len()).then(|| [(edits as f32 / f.len() as f32, format!("{before}{name}{after}")), (edits as f32 / f.len() as f32, format!("{before}{}{after}", name.to_lowercase()))])
            })
            .flatten()
            .collect();
        near.sort_by(|a, b| a.0.total_cmp(&b.0));
        near.dedup_by(|a, b| a.1 == b.1);
        if near.is_empty() {
            return Ok(said);
        }
        let mut best = (self.likelihood(features, prefix, &said, eot)?, said);
        for (_, candidate) in near.into_iter().take(CANDIDATES) {
            let tokens = self.encode(&candidate);
            let l = self.likelihood(features, prefix, &tokens, eot)? + self.lean_swap;
            if l > best.0 {
                best = (l, tokens);
            }
        }
        Ok(best.1)
    }

    fn token(&self, name: &str) -> Result<u32, String> {
        self.special.get(name).copied().ok_or(format!("no {name} token"))
    }

    /// The first 30 s of `samples` (mono, `RATE` a second) heard: in
    /// `language` (its code, "en", "fr"), else whichever it sounds like.
    pub fn hear(&mut self, samples: &[f32], language: Option<&str>) -> Result<Heard, String> {
        let n_mels = self.config.num_mel_bins;
        let mel = audio::pcm_to_mel(&self.config, samples, &self.filters);
        let frames = mel.len() / n_mels;
        // As much of the window as there's speech, and a little more: at
        // least `context`, at most the window, an even count for the
        // encoder's stride.
        let spoken = samples.len() / m::HOP_LENGTH + 100;
        let take = spoken.max(self.context).min(m::N_FRAMES).min(frames) & !1;
        let mel = Tensor::from_vec(mel, (1, n_mels, frames), &self.device).map_err(err)?.narrow(2, 0, take).map_err(err)?;
        let features = self.model.encode(&mel).map_err(err)?;
        let sot = self.token(m::SOT_TOKEN)?;
        let language = match language {
            Some(code) => (self.token(&format!("<|{code}|>"))?, code.to_owned()),
            None => self.language(&features, sot)?,
        };
        let mut tokens = vec![sot, language.0, self.token(m::TRANSCRIBE_TOKEN)?, self.token(m::NO_TIMESTAMPS_TOKEN)?];
        let first = tokens.len();
        let eot = self.token(m::EOT_TOKEN)?;
        let (mut begun, mut ended) = (Vec::new(), false);
        for i in 0..MOST_TOKENS {
            let t = Tensor::new(tokens.as_slice(), &self.device).map_err(err)?.unsqueeze(0).map_err(err)?;
            let ys = self.model.decode(&t, &features, i == 0).map_err(err)?;
            let seq = ys.dim(1).map_err(err)?;
            let logits = self.model.logits(&ys.i((..1, seq - 1..)).map_err(err)?).map_err(err)?.i(0).map_err(err)?.i(0).map_err(err)?;
            // The end allowed; the rest of the specials not.
            let mut v: Vec<f32> = logits.to_vec1().map_err(err)?;
            let best = |v: &[f32]| v.iter().enumerate().filter(|&(i, _)| i == eot as usize || !self.suppressed[i]).max_by(|a, b| a.1.total_cmp(b.1)).map_or(eot, |(i, _)| i as u32);
            // Names can't keep it from ending.
            if best(&v) == eot {
                break;
            }
            // A logit raised is its log-probability raised as much, against
            // the others'.
            for (t, depth) in self.names.next(&begun) {
                if let Some(x) = v.get_mut(t as usize) {
                    *x += if depth == 0 { self.lean_first } else { self.lean };
                }
            }
            if ended {
                for &t in self.stops.iter().chain([&eot]) {
                    v[t as usize] += self.lean_end;
                }
            }
            let next = best(&v);
            if next == eot {
                break;
            }
            let (now, finished) = self.names.after(&begun, next);
            // Just past a name, and past the stop after it.
            ended = finished || (ended && self.stops.contains(&next));
            begun = now;
            tokens.push(next);
            if let Some(keep) = looping(&tokens[first..]) {
                tokens.truncate(first + keep);
                break;
            }
        }
        if let Some(keep) = said_twice(&tokens[first..]) {
            tokens.truncate(first + keep);
        }
        let said = self.rescore(&features, &tokens[..first], tokens[first..].to_vec(), eot)?;
        tokens.truncate(first);
        tokens.extend(said);
        let bytes: Vec<u8> = tokens[first..].iter().flat_map(|&t| self.texts.get(t as usize).cloned().unwrap_or_default()).collect();
        Ok(Heard { text: String::from_utf8_lossy(&bytes).trim().to_owned(), language: language.1 })
    }

    /// The language it sounds like: of the languages' tokens, the likeliest
    /// after the start.
    fn language(&mut self, features: &Tensor, sot: u32) -> Result<(u32, String), String> {
        let t = Tensor::new(&[sot], &self.device).map_err(err)?.unsqueeze(0).map_err(err)?;
        let ys = self.model.decode(&t, features, true).map_err(err)?;
        let logits = self.model.logits(&ys.i((..1, 0..1)).map_err(err)?).map_err(err)?.i(0).map_err(err)?.i(0).map_err(err)?;
        let v: Vec<f32> = logits.to_vec1().map_err(err)?;
        self.languages.iter().max_by(|a, b| v[a.0 as usize].total_cmp(&v[b.0 as usize])).cloned().ok_or("no languages".into())
    }
}

/// Where what's said has come round to the same tokens a third time
/// running, how much of it to keep: up to the first time.
fn looping(said: &[u32]) -> Option<usize> {
    (1..=said.len() / 3).find(|&p| {
        let tail = &said[said.len() - 3 * p..];
        tail[..p] == tail[p..2 * p] && tail[p..2 * p] == tail[2 * p..]
    }).map(|p| said.len() - 2 * p)
}

/// Where all that's said is one sentence said twice (as a short window
/// can have it), how much of it to keep: the first.
fn said_twice(said: &[u32]) -> Option<usize> {
    let half = said.len() / 2;
    (said.len().is_multiple_of(2) && half >= 3 && said[..half] == said[half..]).then_some(half)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn loops_cut() {
        assert_eq!(looping(&[1, 2, 3, 4, 4, 4]), Some(4));
        assert_eq!(looping(&[9, 1, 2, 1, 2, 1, 2]), Some(3));
        assert_eq!(looping(&[1, 2, 3, 1, 2]), None);
        assert_eq!(said_twice(&[5, 6, 7, 5, 6, 7]), Some(3));
        assert_eq!(said_twice(&[5, 5]), None);
    }

    /// The filters' peaks rise through the band, and each row's area is
    /// Slaney's.
    #[test]
    fn mel_filters_as_librosa_makes_them() {
        let f = mel_filters(16000.0, 400, 80);
        let bins = 201;
        let peak = |row: usize| (0..bins).max_by(|&a, &b| f[row * bins + a].total_cmp(&f[row * bins + b])).unwrap();
        assert!((1..80).all(|r| peak(r) >= peak(r - 1)));
        // librosa's first filter peaks at bin 1 at 0.02486.
        assert_eq!(peak(0), 1);
        assert!((f[1] - 0.02486).abs() < 1e-4, "{}", f[1]);
    }

    #[test]
    fn spelling_undone() {
        let b = byte_chars();
        assert_eq!(b[&'Ġ'], b' ');
        assert_eq!(b[&'a'], b'a');
        assert_eq!(b.len(), 256);
    }
}
