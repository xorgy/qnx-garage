//! eSpeak NG's phonemes, from its library loaded when first wanted, mapped
//! to Kokoro's as misaki maps them: for whole sentences in Spanish,
//! French, Italian, Portuguese and Hindi (misaki's `EspeakG2P`), and for
//! English words its lexicons lack (`EspeakFallback`).

use std::ffi::{CStr, CString, c_char, c_int, c_void};
use std::sync::{Mutex, OnceLock};

/// espeak_AUDIO_OUTPUT's AUDIO_OUTPUT_SYNCHRONOUS.
const SYNCHRONOUS: c_int = 2;
const CHARS_UTF8: c_int = 1;
/// espeakINITIALIZE_DONT_EXIT: errors are returned, never exit().
const DONT_EXIT: c_int = 0x8000;
/// IPA, with '^' tying a phoneme's letters (phonemizer's `tie='^'`).
const IPA_TIED: c_int = 0x02 | 0x80 | (b'^' as c_int) << 8;

/// espeak_VOICE, as a voice is asked for by its language.
#[repr(C)]
struct VoiceSpec {
    name: *const c_char,
    languages: *const c_char,
    identifier: *const c_char,
    gender: u8,
    age: u8,
    variant: u8,
    xx1: u8,
    score: c_int,
    spare: *mut c_void,
}

/// espeak_Synth's callback: samples, how many, and events.
type Callback = unsafe extern "C" fn(*mut i16, c_int, *mut c_void) -> c_int;

struct Library {
    _lib: libloading::Library,
    set_voice: unsafe extern "C" fn(*mut VoiceSpec) -> c_int,
    to_phonemes: unsafe extern "C" fn(*mut *const c_void, c_int, c_int) -> *const c_char,
    set_callback: unsafe extern "C" fn(Callback),
    synth: unsafe extern "C" fn(*const c_void, usize, u32, c_int, u32, u32, *mut u32, *mut c_void) -> c_int,
    /// Its samples a second, and the voice set last.
    rate: u32,
    voice: String,
}

// The library's state is global; it's only used under the mutex.
unsafe impl Send for Library {}

fn library() -> Result<&'static Mutex<Library>, String> {
    static LIB: OnceLock<Result<Mutex<Library>, String>> = OnceLock::new();
    LIB.get_or_init(|| {
        let names = ["libespeak-ng.so.1", "libespeak-ng.so"];
        let lib = names.iter().find_map(|n| unsafe { libloading::Library::new(n) }.ok()).ok_or("no libespeak-ng")?;
        unsafe {
            let init: libloading::Symbol<unsafe extern "C" fn(c_int, c_int, *const c_char, c_int) -> c_int> = lib.get(b"espeak_Initialize\0").map_err(|e| e.to_string())?;
            let rate = init(SYNCHRONOUS, 0, std::ptr::null(), DONT_EXIT);
            if rate <= 0 {
                return Err("espeak_Initialize failed".into());
            }
            let set_voice = *lib.get(b"espeak_SetVoiceByProperties\0").map_err(|e| e.to_string())?;
            let to_phonemes = *lib.get(b"espeak_TextToPhonemes\0").map_err(|e| e.to_string())?;
            let set_callback = *lib.get(b"espeak_SetSynthCallback\0").map_err(|e| e.to_string())?;
            let synth = *lib.get(b"espeak_Synth\0").map_err(|e| e.to_string())?;
            Ok(Mutex::new(Library { _lib: lib, set_voice, to_phonemes, set_callback, synth, rate: rate as u32, voice: String::new() }))
        }
    })
    .as_ref()
    .map_err(Clone::clone)
}

/// The voice for a language set, where it isn't already.
fn set_language(lib: &mut Library, language: &str) -> Result<(), String> {
    if lib.voice != language {
        let code = CString::new(language).map_err(|e| e.to_string())?;
        let mut spec = VoiceSpec {
            name: std::ptr::null(),
            languages: code.as_ptr(),
            identifier: std::ptr::null(),
            gender: 0,
            age: 0,
            variant: 0,
            xx1: 0,
            score: 0,
            spare: std::ptr::null_mut(),
        };
        if unsafe { (lib.set_voice)(&mut spec) } != 0 {
            return Err(format!("no espeak voice for {language}"));
        }
        lib.voice = language.to_owned();
    }
    Ok(())
}

/// A text's phonemes in a language ("en-us", "fr-fr"), stressed and tied,
/// clause by clause as eSpeak gives them, spaces between.
fn phonemize(language: &str, text: &str) -> Result<String, String> {
    let mut lib = library()?.lock().map_err(|_| "espeak poisoned")?;
    set_language(&mut lib, language)?;
    let text = CString::new(text).map_err(|e| e.to_string())?;
    let mut ptr = text.as_ptr() as *const c_void;
    let mut out: Vec<String> = Vec::new();
    while !ptr.is_null() {
        let ps = unsafe { (lib.to_phonemes)(&mut ptr, CHARS_UTF8, IPA_TIED) };
        if ps.is_null() {
            break;
        }
        let ps = unsafe { CStr::from_ptr(ps) }.to_string_lossy().trim().to_owned();
        if !ps.is_empty() {
            out.push(ps);
        }
    }
    Ok(out.join(" "))
}

thread_local! {
    /// What eSpeak's said so far, as it says it on this thread.
    static SAID: std::cell::RefCell<Vec<i16>> = const { std::cell::RefCell::new(Vec::new()) };
}

unsafe extern "C" fn heard(wav: *mut i16, n: c_int, _events: *mut c_void) -> c_int {
    if !wav.is_null() && n > 0 {
        let samples = unsafe { std::slice::from_raw_parts(wav, n as usize) };
        SAID.with(|s| s.borrow_mut().extend_from_slice(samples));
    }
    0
}

/// A text said by eSpeak NG itself, in a language ("de", "nl", "ru"): its
/// samples, and how many a second.
pub fn speak(language: &str, text: &str) -> Result<(Vec<f32>, u32), String> {
    let mut lib = library()?.lock().map_err(|_| "espeak poisoned")?;
    set_language(&mut lib, language)?;
    let text = CString::new(text).map_err(|e| e.to_string())?;
    SAID.with(|s| s.borrow_mut().clear());
    // espeakCHARS_UTF8 | espeakENDPAUSE, from the start (POS_CHARACTER).
    let said = unsafe {
        (lib.set_callback)(heard);
        (lib.synth)(text.as_ptr() as *const c_void, text.as_bytes().len() + 1, 0, 1, 0, CHARS_UTF8 as u32 | 0x1000, std::ptr::null_mut(), std::ptr::null_mut())
    };
    if said != 0 {
        return Err(format!("espeak_Synth failed ({said})"));
    }
    let samples = SAID.with(|s| s.borrow_mut().drain(..).map(|v| v as f32 / 32768.0).collect());
    Ok((samples, lib.rate))
}

/// Without the "(en)" a language switch is marked with, nor its words'
/// phonemes' flags.
fn without_flags(ps: &str) -> String {
    let mut out = String::with_capacity(ps.len());
    let mut depth = 0;
    for c in ps.chars() {
        match c {
            '(' => depth += 1,
            ')' if depth > 0 => depth -= 1,
            _ if depth == 0 => out.push(c),
            _ => {}
        }
    }
    out
}

/// Punctuation kept as it is, as phonemizer's `preserve_punctuation` keeps
/// it, the text between it said.
const MARKS: &str = ";:,.!?¡¿—…\"«»“”(){}[]";

/// A text with each stretch between punctuation put through `f`, the
/// punctuation and the spaces around it kept.
pub(crate) fn between_marks(text: &str, mut f: impl FnMut(&str) -> Result<String, String>) -> Result<String, String> {
    let mut out = String::new();
    let mut run = String::new();
    let mut flush = |run: &mut String, out: &mut String| -> Result<(), String> {
        let t = run.trim();
        if !t.is_empty() {
            if run.starts_with(' ') && !out.is_empty() {
                out.push(' ');
            }
            out.push_str(f(t)?.trim());
            if run.ends_with(' ') {
                out.push(' ');
            }
        } else if !run.is_empty() && !out.ends_with(' ') && !out.is_empty() {
            out.push(' ');
        }
        run.clear();
        Ok(())
    };
    for c in text.chars() {
        if MARKS.contains(c) {
            flush(&mut run, &mut out)?;
            if out.ends_with(' ') && !matches!(c, '(' | '«' | '“' | '¡' | '¿') {
                out.pop();
            }
            out.push(c);
        } else {
            run.push(c);
        }
    }
    flush(&mut run, &mut out)?;
    Ok(out.trim().to_owned())
}

/// misaki's `EspeakG2P`: a sentence in an eSpeak language ("es", "fr-fr").
pub fn sentence(language: &str, text: &str) -> Result<String, String> {
    const E2M: [(&str, &str); 11] = [
        ("a^ɪ", "I"),
        ("a^ʊ", "W"),
        ("d^z", "ʣ"),
        ("d^ʒ", "ʤ"),
        ("e^ɪ", "A"),
        ("o^ʊ", "O"),
        ("s^s", "S"),
        ("t^s", "ʦ"),
        ("t^ʃ", "ʧ"),
        ("ə^ʊ", "Q"),
        ("ɔ^ɪ", "Y"),
    ];
    let text = text.replace('«', "\u{201c}").replace('»', "\u{201d}").replace('(', "«").replace(')', "»");
    let mut ps = between_marks(&text, |t| phonemize(language, t).map(|p| without_flags(&p)))?;
    for (old, new) in E2M {
        ps = ps.replace(old, new);
    }
    Ok(ps.replace('^', "").replace('-', "").replace('«', "(").replace('»', ")"))
}

/// misaki's `EspeakFallback`: an English word misaki's lexicons lack.
pub fn english_word(word: &str, british: bool) -> Result<String, String> {
    // Longest first, as misaki sorts them.
    const E2M: [(&str, &str); 20] = [
        ("ʔˌn\u{329}", "ʔn"),
        ("ʔn\u{329}", "ʔn"),
        ("a^ɪ", "I"),
        ("a^ʊ", "W"),
        ("d^ʒ", "ʤ"),
        ("e^ɪ", "A"),
        ("t^ʃ", "ʧ"),
        ("ɔ^ɪ", "Y"),
        ("ə^l", "ᵊl"),
        ("ʲo", "jo"),
        ("ʲə", "jə"),
        ("ʲ", ""),
        ("e", "A"),
        ("ɚ", "əɹ"),
        ("r", "ɹ"),
        ("x", "k"),
        ("ç", "k"),
        ("ɐ", "ə"),
        ("ɬ", "l"),
        ("\u{303}", ""),
    ];
    let mut ps = without_flags(&phonemize(if british { "en-gb" } else { "en-us" }, word)?);
    for (old, new) in E2M {
        ps = ps.replace(old, new);
    }
    // A syllabic consonant: "ᵊ" before it.
    let mut out = String::new();
    for c in ps.chars() {
        if c == '\u{329}' {
            if let Some(prev) = out.pop() {
                out.push('ᵊ');
                out.push(prev);
            }
        } else {
            out.push(c);
        }
    }
    let mut ps = out;
    if british {
        ps = ps.replace("e^ə", "ɛː").replace("iə", "ɪə").replace("ə^ʊ", "Q");
    } else {
        ps = ps.replace("o^ʊ", "O").replace("ɜːɹ", "ɜɹ").replace("ɜː", "ɜɹ").replace("ɪə", "iə").replace('ː', "");
    }
    Ok(ps.replace('o', "ɔ").replace('ɾ', "T").replace('ʔ', "t").replace('^', ""))
}

#[cfg(test)]
mod tests {
    /// A sentence of German said by eSpeak NG itself, where it's here: a
    /// second or two of speech, at its own rate.
    #[test]
    fn says_itself() {
        let Ok((samples, rate)) = super::speak("de", "In 300 Metern rechts abbiegen.") else { return };
        let seconds = samples.len() as f64 / rate as f64;
        assert!((1.0..5.0).contains(&seconds) && rate > 8000, "{seconds:.2} s at {rate} Hz");
        assert!(samples.iter().any(|s| s.abs() > 0.05), "silent");
    }
}
