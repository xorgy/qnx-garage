//! Spoken guidance out loud: what the announcer says, made into speech
//! ahead of when it's wanted, then played in turn. On Linux by Kokoro,
//! where its files are (`tools/kokoro/fetch.sh`) and it speaks the
//! language, else by eSpeak NG's library, and played through PipeWire on
//! a thread of its own, a stream a prompt; else by the system's speech
//! (Speech Dispatcher, eSpeak NG, macOS's say) as it comes, or the
//! system's player where there's no PipeWire.
//!
//! Each place is spoken of in its own language (Quebec's French), unless
//! `ANNAIKI_SPEECH` names a locale to keep to ("ja-JP"; "off" for none).
//! `ANNAIKI_SPEECH_VOICE` names a Kokoro voice ("bm_george") for its
//! language, `ANNAIKI_SPEECH_SINK` the PipeWire sink to play it to (its
//! node's name or serial).

use annaiki_route::speech::{Lang, Spoken, Voice, Voices};
use std::collections::{HashMap, VecDeque};
use std::io::Write;
use std::path::PathBuf;
use std::process::{Command, Stdio};
use std::sync::mpsc::{Receiver, Sender, channel};

/// Speech kept made, the oldest let go past it.
const KEPT: usize = 48;

pub struct Speaker {
    tx: Sender<Ask>,
    worker: std::thread::JoinHandle<()>,
    pub voices: Voices,
}

enum Ask {
    Prepare(Spoken),
    Say(Spoken),
}

/// Speech made: its samples (mono), and how many a second.
#[derive(Clone)]
struct Clip {
    samples: Vec<f32>,
    rate: u32,
}

enum Play {
    Clip(Clip),
    /// Said by the system's speech, in a language (a tag, "de-DE").
    Text(String, String),
}

/// The voices the environment asks for, if any's to speak.
pub fn chosen_voices() -> Option<Voices> {
    match std::env::var("ANNAIKI_SPEECH").ok().filter(|v| !v.is_empty()).as_deref() {
        None | Some("local") => Some(Voices::Local),
        Some("off" | "none" | "0") => None,
        Some(v) => Some(Voices::Fixed(Voice::from_locale(v).unwrap_or(Voice { lang: Lang::English, country: "US".into() }))),
    }
}

impl Speaker {
    /// A speaker for the voices the environment asks for, if any.
    pub fn start() -> Option<Speaker> {
        let voices = chosen_voices()?;
        if cfg!(target_os = "qnx") {
            // Nothing there makes speech or plays it.
            eprintln!("speech: none on QNX");
            return None;
        }
        let (tx, rx) = channel();
        let worker = std::thread::Builder::new().name("speech".into()).spawn(move || work(rx)).ok()?;
        Some(Speaker { tx, worker, voices })
    }

    /// Everything asked to be said said, then done.
    pub fn finish(self) {
        drop(self.tx);
        let _ = self.worker.join();
    }

    /// Make ready what's likely to be said soon.
    pub fn prepare(&self, s: &Spoken) {
        let _ = self.tx.send(Ask::Prepare(s.clone()));
    }

    pub fn say(&self, s: &Spoken) {
        eprintln!("say ({}): {}", s.voice.tag(), s.text);
        let _ = self.tx.send(Ask::Say(s.clone()));
    }
}

fn which(name: &str) -> Option<PathBuf> {
    let path = std::env::var_os("PATH").unwrap_or_default();
    std::env::split_paths(&path).map(|d| d.join(name)).find(|p| p.is_file())
}

/// Plays what it's sent, one after another: through PipeWire where it's
/// running, else a WAV to the system's player.
fn player(rx: Receiver<Play>) {
    // A WAV on stdin: PipeWire's, Pulse's or ALSA's player.
    let wav_player = ["pw-play", "paplay", "aplay"].iter().find_map(|n| which(n).map(|p| (p, *n)));
    let mut native = true;
    for p in rx {
        if let Play::Clip(clip) = &p
            && native
        {
            match play(clip) {
                Ok(()) => continue,
                Err(e) => {
                    eprintln!("speech: no PipeWire ({e}); played by {}", wav_player.as_ref().map_or("nothing", |w| w.1));
                    native = false;
                }
            }
        }
        let child = match &p {
            Play::Clip(_) => wav_player.as_ref().map(|(path, name)| {
                let mut c = Command::new(path);
                match *name {
                    "pw-play" => c.arg("-"),
                    "aplay" => c.args(["-q", "-"]),
                    _ => &mut c,
                };
                c
            }),
            Play::Text(text, lang) => {
                if let Some(spd) = which("spd-say") {
                    let mut c = Command::new(spd);
                    c.args(["-w", "-l", lang.split('-').next().unwrap_or("en"), "--", text]);
                    Some(c)
                } else if let Some(espeak) = which("espeak-ng") {
                    let mut c = Command::new(espeak);
                    c.args(["-v", &lang.to_lowercase(), "--", text]);
                    Some(c)
                } else {
                    which("say").map(|say| {
                        let mut c = Command::new(say);
                        c.arg(text);
                        c
                    })
                }
            }
        };
        let Some(mut c) = child else {
            eprintln!("speech: nothing to play it with");
            continue;
        };
        let Ok(mut child) = c.stdin(Stdio::piped()).stdout(Stdio::null()).stderr(Stdio::null()).spawn() else { continue };
        if let (Play::Clip(clip), Some(mut stdin)) = (&p, child.stdin.take()) {
            let _ = stdin.write_all(&wav(clip));
        }
        let _ = child.wait();
    }
}

/// A clip as a WAV file: 16-bit PCM, mono.
fn wav(clip: &Clip) -> Vec<u8> {
    let data = (clip.samples.len() * 2) as u32;
    let mut out = Vec::with_capacity(44 + data as usize);
    out.extend_from_slice(b"RIFF");
    out.extend_from_slice(&(36 + data).to_le_bytes());
    out.extend_from_slice(b"WAVEfmt ");
    out.extend_from_slice(&16u32.to_le_bytes());
    out.extend_from_slice(&1u16.to_le_bytes());
    out.extend_from_slice(&1u16.to_le_bytes());
    out.extend_from_slice(&clip.rate.to_le_bytes());
    out.extend_from_slice(&(clip.rate * 2).to_le_bytes());
    out.extend_from_slice(&2u16.to_le_bytes());
    out.extend_from_slice(&16u16.to_le_bytes());
    out.extend_from_slice(b"data");
    out.extend_from_slice(&data.to_le_bytes());
    for s in &clip.samples {
        out.extend_from_slice(&((s.clamp(-1.0, 1.0) * 32767.0) as i16).to_le_bytes());
    }
    out
}

/// A clip played through PipeWire, start to end: a playback stream of its
/// own (a notification's role, named for the app), its samples as the
/// stream asks for them, drained, and gone. Errs where there's no
/// PipeWire to play it.
#[cfg(target_os = "linux")]
fn play(clip: &Clip) -> Result<(), String> {
    use pipewire as pw;
    use pw::spa;
    use spa::pod::Pod;
    static INIT: std::sync::Once = std::sync::Once::new();
    INIT.call_once(pw::init);
    let err = |e: pw::Error| e.to_string();
    let main = pw::main_loop::MainLoopRc::new(None).map_err(err)?;
    let context = pw::context::ContextRc::new(&main, None).map_err(err)?;
    let core = context.connect_rc(None).map_err(err)?;
    let mut properties = pw::properties::properties! {
        *pw::keys::MEDIA_TYPE => "Audio",
        *pw::keys::MEDIA_CATEGORY => "Playback",
        *pw::keys::MEDIA_ROLE => "Notification",
        *pw::keys::MEDIA_NAME => "Spoken guidance",
        *pw::keys::APP_NAME => "Annaiki",
        *pw::keys::AUDIO_CHANNELS => "1",
    };
    // To the sink asked for (a car's guidance channel, say), else wherever
    // PipeWire plays it.
    if let Some(sink) = std::env::var("ANNAIKI_SPEECH_SINK").ok().filter(|s| !s.is_empty()) {
        properties.insert("target.object", sink);
    }
    let stream = pw::stream::StreamBox::new(&core, "annaiki-guidance", properties).map_err(err)?;
    let samples = clip.samples.clone();
    let (done, failed) = (main.clone(), main.clone());
    let _listener = stream
        .add_local_listener_with_user_data((0usize, false))
        .process(move |stream, (at, drained)| {
            let Some(mut buffer) = stream.dequeue_buffer() else { return };
            let data = &mut buffer.datas_mut()[0];
            let n = match data.data() {
                Some(slice) => {
                    let n = (slice.len() / 4).min(samples.len() - *at);
                    for (out, s) in slice.chunks_exact_mut(4).zip(&samples[*at..*at + n]) {
                        out.copy_from_slice(&s.to_le_bytes());
                    }
                    *at += n;
                    n
                }
                None => 0,
            };
            let chunk = data.chunk_mut();
            *chunk.offset_mut() = 0;
            *chunk.stride_mut() = 4;
            *chunk.size_mut() = (4 * n) as u32;
            // All of it given: played out, then done.
            if *at == samples.len() && !*drained {
                *drained = true;
                let _ = stream.flush(true);
            }
        })
        .drained(move |_, _| done.quit())
        .state_changed(move |_, _, _, now| {
            if matches!(now, pw::stream::StreamState::Error(_) | pw::stream::StreamState::Unconnected) {
                failed.quit();
            }
        })
        .register()
        .map_err(err)?;
    let mut info = spa::param::audio::AudioInfoRaw::new();
    info.set_format(spa::param::audio::AudioFormat::F32LE);
    info.set_rate(clip.rate);
    info.set_channels(1);
    let mut position = [0; spa::param::audio::MAX_CHANNELS];
    position[0] = spa::sys::SPA_AUDIO_CHANNEL_MONO;
    info.set_position(position);
    let format: Vec<u8> = spa::pod::serialize::PodSerializer::serialize(
        std::io::Cursor::new(Vec::new()),
        &spa::pod::Value::Object(spa::pod::Object { type_: spa::sys::SPA_TYPE_OBJECT_Format, id: spa::sys::SPA_PARAM_EnumFormat, properties: info.into() }),
    )
    .map_err(|e| format!("{e:?}"))?
    .0
    .into_inner();
    let mut params = [Pod::from_bytes(&format).ok_or("format")?];
    stream.connect(spa::utils::Direction::Output, None, pw::stream::StreamFlags::AUTOCONNECT | pw::stream::StreamFlags::MAP_BUFFERS, &mut params).map_err(err)?;
    // Never longer than it lasts and a few seconds more, played or not.
    let late = main.clone();
    let timer = main.loop_().add_timer(move |_| late.quit());
    let _ = timer.update_timer(Some(std::time::Duration::from_secs_f64(clip.samples.len() as f64 / clip.rate as f64 + 3.0)), None);
    main.run();
    Ok(())
}

#[cfg(not(target_os = "linux"))]
fn play(_: &Clip) -> Result<(), String> {
    Err("not on this system".into())
}

/// Kokoro, for the languages it speaks: opened when first wanted.
#[cfg(target_os = "linux")]
struct Kokoro {
    engine: Option<annaiki_kokoro::Kokoro>,
    tried: bool,
}

#[cfg(target_os = "linux")]
impl Kokoro {
    fn new() -> Kokoro {
        Kokoro { engine: None, tried: false }
    }

    /// Kokoro's language for a voice, if it speaks it.
    fn lang(v: &Voice) -> Option<annaiki_kokoro::Lang> {
        use annaiki_kokoro::Lang as K;
        Some(match v.lang {
            Lang::English if matches!(v.country.as_str(), "" | "US" | "CA" | "PH" | "PR") => K::AmericanEnglish,
            Lang::English => K::BritishEnglish,
            Lang::Japanese => K::Japanese,
            Lang::Chinese => K::Mandarin,
            Lang::Spanish if matches!(v.country.as_str(), "" | "ES") => K::Spanish,
            Lang::Spanish => K::LatinAmericanSpanish,
            Lang::French => K::French,
            Lang::Italian => K::Italian,
            Lang::Portuguese => K::BrazilianPortuguese,
            _ => return None,
        })
    }

    /// Speech made by Kokoro, none where it can't: the language isn't
    /// one of its own, or its files aren't there.
    fn make(&mut self, s: &Spoken) -> Option<Clip> {
        let lang = Self::lang(&s.voice)?;
        let dir = annaiki_kokoro::default_dir();
        if !self.tried {
            self.tried = true;
            let threads = std::thread::available_parallelism().map_or(2, |n| (n.get() / 4).clamp(1, 4));
            match dir.join("model.onnx").exists().then(|| annaiki_kokoro::Kokoro::open(&dir, threads)) {
                Some(Ok(engine)) => self.engine = Some(engine),
                Some(Err(e)) => eprintln!("speech: no Kokoro ({e})"),
                None => eprintln!("speech: no Kokoro in {}", dir.display()),
            }
        }
        let engine = self.engine.as_mut()?;
        // Its voices' names start with their language's code.
        let code = lang.voices()[0].chars().next();
        let voice = std::env::var("ANNAIKI_SPEECH_VOICE")
            .ok()
            .filter(|n| n.chars().next() == code && dir.join("voices").join(format!("{n}.bin")).exists())
            .unwrap_or_else(|| lang.voices()[0].to_owned());
        match engine.speak(lang, &voice, &s.text, 1.0) {
            Ok(samples) => Some(Clip { samples, rate: annaiki_kokoro::RATE }),
            Err(e) => {
                eprintln!("speech: {e}");
                None
            }
        }
    }

    /// Speech made by eSpeak NG's library, in a language Kokoro doesn't
    /// speak (German, Dutch, Russian, Korean), where it's here.
    fn espeak(&self, s: &Spoken) -> Option<Clip> {
        let tag = s.voice.tag().to_lowercase();
        let lang = tag.split('-').next().unwrap_or("en");
        annaiki_kokoro::espeak(lang, &s.text).ok().filter(|(samples, _)| !samples.is_empty()).map(|(samples, rate)| Clip { samples, rate })
    }
}

#[cfg(not(target_os = "linux"))]
struct Kokoro;

#[cfg(not(target_os = "linux"))]
impl Kokoro {
    fn new() -> Kokoro {
        Kokoro
    }

    fn make(&mut self, _: &Spoken) -> Option<Clip> {
        None
    }

    fn espeak(&self, _: &Spoken) -> Option<Clip> {
        None
    }
}

/// Makes what's asked for ready, and what's to be said said: what's due
/// first, then what's to come.
fn work(rx: Receiver<Ask>) {
    let (play, plays) = channel();
    let Ok(player) = std::thread::Builder::new().name("speech-player".into()).spawn(move || player(plays)) else { return };
    let mut kokoro = Kokoro::new();
    let mut make = |s: &Spoken| kokoro.make(s).or_else(|| kokoro.espeak(s));
    let mut made: HashMap<Spoken, Clip> = HashMap::new();
    let mut order: VecDeque<Spoken> = VecDeque::new();
    let mut wanted: VecDeque<Spoken> = VecDeque::new();
    let mut due: VecDeque<Spoken> = VecDeque::new();
    loop {
        let idle = wanted.is_empty() && due.is_empty();
        let first = match if idle { rx.recv().map_err(|_| std::sync::mpsc::TryRecvError::Disconnected) } else { rx.try_recv() } {
            Ok(a) => Some(a),
            Err(std::sync::mpsc::TryRecvError::Disconnected) if due.is_empty() => {
                // What's playing played out; what was only likely isn't made.
                drop(play);
                let _ = player.join();
                return;
            }
            Err(_) => None,
        };
        for ask in first.into_iter().chain(std::iter::from_fn(|| rx.try_recv().ok())) {
            match ask {
                Ask::Say(s) => due.push_back(s),
                Ask::Prepare(s) if !made.contains_key(&s) && !wanted.contains(&s) => wanted.push_back(s),
                Ask::Prepare(_) => {}
            }
        }
        if let Some(s) = due.pop_front() {
            let clip = made.get(&s).cloned().or_else(|| {
                let clip = make(&s);
                if clip.is_some() {
                    eprintln!("speech: not made ahead: {}", s.text);
                }
                clip
            });
            let _ = play.send(match clip {
                Some(c) => Play::Clip(c),
                None => Play::Text(s.text.clone(), s.voice.tag()),
            });
            continue;
        }
        if let Some(s) = wanted.pop_front()
            && let Some(clip) = make(&s)
        {
            made.insert(s.clone(), clip);
            order.push_back(s);
            while order.len() > KEPT {
                if let Some(old) = order.pop_front() {
                    made.remove(&old);
                }
            }
        }
    }
}
