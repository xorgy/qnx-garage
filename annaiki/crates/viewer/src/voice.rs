//! Spoken search: the microphone, the end of speech told by its level,
//! then Whisper for the words.
//!
//! On Linux, where a model for Rust's Whisper is (`tools/whisper/fetch.sh`),
//! the microphone's heard through PipeWire natively and the words are
//! Whisper's in Rust, in the viewer (loaded once, kept warm); else the
//! microphone's a recorder's (PipeWire's, Pulse's, ALSA's, or SoX or ffmpeg
//! on a Mac) and the words whisper.cpp's server's (started once, kept warm).
//!
//! The model is `ANNAIKI_WHISPER_MODEL` (Rust's: a model's directory or its
//! name, turbo; whisper.cpp's: a model's file), then the first found of
//! Rust's turbo, small, large-v3 and base, then the usual places
//! whisper.cpp's models live, smallest good English model first.

use crate::ui::shell::VoiceEvent;
use std::io::{Read, Write};
use std::path::PathBuf;
use std::process::{Child, Command, Stdio};
use std::sync::mpsc::{Receiver, Sender, channel};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

const RATE: usize = 16_000;
/// 20 ms.
const FRAME: usize = RATE / 50;
const PORT: u16 = 18_765;

fn model() -> Option<PathBuf> {
    if let Some(p) = std::env::var_os("ANNAIKI_WHISPER_MODEL").map(PathBuf::from).filter(|p| p.exists()) {
        return Some(p);
    }
    let home = std::env::var_os("HOME").map(PathBuf::from).unwrap_or_default();
    let dirs = [
        home.join("whisper.cpp/models"),
        home.join(".local/share/whisper.cpp/models"),
        home.join(".local/share/whisper/models"),
        home.join("Library/Application Support/whisper.cpp/models"),
        PathBuf::from("/usr/share/whisper.cpp/models"),
        PathBuf::from("/usr/local/share/whisper-cpp"),
        PathBuf::from("/opt/homebrew/share/whisper-cpp"),
    ];
    let prefer = ["ggml-large-v3-turbo", "ggml-small.en", "ggml-medium.en", "ggml-base.en", "ggml-large-v3", "ggml-small", "ggml-medium", "ggml-base", "ggml-"];
    for name in prefer {
        for d in &dirs {
            let Ok(entries) = std::fs::read_dir(d) else { continue };
            let mut found: Vec<PathBuf> = entries.flatten().map(|e| e.path()).filter(|p| p.file_name().and_then(|n| n.to_str()).is_some_and(|n| n.starts_with(name) && n.ends_with(".bin"))).collect();
            found.sort();
            if let Some(p) = found.into_iter().next() {
                return Some(p);
            }
        }
    }
    None
}

/// Rust's Whisper's model: a directory of its config, weights and
/// tokenizer.
#[cfg(target_os = "linux")]
fn rust_model() -> Option<PathBuf> {
    let model = |d: PathBuf| annaiki_whisper::has_weights(&d).then_some(d);
    if let Some(m) = std::env::var_os("ANNAIKI_WHISPER_MODEL").filter(|m| !m.is_empty()) {
        let m = PathBuf::from(m);
        return if m.components().count() > 1 { model(m) } else { model(annaiki_whisper::default_dir(&m.to_string_lossy())) };
    }
    ["turbo", "small", "large-v3", "base"].into_iter().find_map(|n| model(annaiki_whisper::default_dir(n)))
}

#[cfg(not(target_os = "linux"))]
fn rust_model() -> Option<PathBuf> {
    None
}

fn which(name: &str) -> Option<PathBuf> {
    let path = std::env::var_os("PATH").unwrap_or_default();
    std::env::split_paths(&path).chain(["/opt/homebrew/bin".into(), "/usr/local/bin".into()]).map(|d| d.join(name)).find(|p| p.is_file())
}

/// A recorder writing raw 16 kHz mono s16le to its stdout.
fn recorder() -> Option<Command> {
    let rate = RATE.to_string();
    if let Some(p) = which("pw-record") {
        let mut c = Command::new(p);
        c.args(["--raw", "--rate", &rate, "--channels", "1", "--format", "s16", "-"]);
        return Some(c);
    }
    if let Some(p) = which("parecord") {
        let mut c = Command::new(p);
        c.args(["--raw", &format!("--rate={rate}"), "--channels=1", "--format=s16le"]);
        return Some(c);
    }
    if let Some(p) = which("arecord").filter(|_| cfg!(target_os = "linux")) {
        let mut c = Command::new(p);
        c.args(["-q", "-f", "S16_LE", "-r", &rate, "-c", "1", "-t", "raw"]);
        return Some(c);
    }
    if let Some(p) = which("sox") {
        let mut c = Command::new(p);
        c.args(["-q", "-d", "-t", "raw", "-r", &rate, "-c", "1", "-b", "16", "-e", "signed-integer", "-"]);
        return Some(c);
    }
    if let Some(p) = which("ffmpeg").filter(|_| cfg!(target_os = "macos")) {
        let mut c = Command::new(p);
        c.args(["-loglevel", "quiet", "-f", "avfoundation", "-i", ":0", "-ac", "1", "-ar", &rate, "-f", "s16le", "-"]);
        return Some(c);
    }
    None
}

/// Why voice won't work, if it won't.
pub fn unavailable() -> Option<String> {
    if cfg!(target_os = "qnx") {
        return Some("Voice search isn't available on QNX".into());
    }
    if rust_model().is_some() {
        return None;
    }
    if which("whisper-server").is_none() {
        return Some("Voice needs whisper.cpp's whisper-server".into());
    }
    if model().is_none() {
        return Some("Voice needs a whisper model (set ANNAIKI_WHISPER_MODEL)".into());
    }
    if recorder().is_none() {
        return Some("Voice needs a recorder: pw-record, parecord, sox or ffmpeg".into());
    }
    None
}

/// whisper.cpp's server, once started.
struct Server {
    child: Child,
}

impl Drop for Server {
    fn drop(&mut self) {
        let _ = self.child.kill();
        let _ = self.child.wait();
    }
}

#[derive(Clone, Copy, PartialEq)]
enum Control {
    Run,
    /// Stop listening now; recognize what's heard.
    Finish,
    Cancel,
}

/// A command to start, and where to send the started child.
type Spawn = (Command, Sender<std::io::Result<Child>>);

/// Rust's Whisper, once loaded.
#[cfg(target_os = "linux")]
type Engine = annaiki_whisper::Whisper;
#[cfg(not(target_os = "linux"))]
type Engine = ();

pub struct Voice {
    events: Receiver<VoiceEvent>,
    send: Sender<VoiceEvent>,
    control: Arc<Mutex<Control>>,
    server: Arc<Mutex<Option<Server>>>,
    engine: Arc<Mutex<Option<Engine>>>,
    /// To the thread that starts the server. It lives as long as this does:
    /// the server's told to end when the thread that started it ends, so it
    /// can't be started from a thread that's only listening.
    spawner: Sender<Spawn>,
    busy: bool,
}

impl Default for Voice {
    fn default() -> Self {
        Self::new()
    }
}

impl Voice {
    pub fn new() -> Self {
        let (send, events) = channel();
        let (spawner, spawns) = channel::<Spawn>();
        let _ = std::thread::Builder::new().name("whisper-keeper".into()).spawn(move || {
            for (mut command, reply) in spawns {
                let _ = reply.send(command.spawn());
            }
        });
        Voice { events, send, control: Arc::new(Mutex::new(Control::Run)), server: Arc::new(Mutex::new(None)), engine: Arc::new(Mutex::new(None)), spawner, busy: false }
    }

    pub fn poll(&mut self) -> Vec<VoiceEvent> {
        let out: Vec<VoiceEvent> = self.events.try_iter().collect();
        if out.iter().any(|e| matches!(e, VoiceEvent::Heard(_) | VoiceEvent::Failed(_))) {
            self.busy = false;
        }
        out
    }

    /// Listen until speech ends (or `finish`), then recognize it.
    /// Listen, and recognize what's said: with Rust's Whisper, leaning
    /// toward `names` (looked up while the user speaks).
    pub fn start(&mut self, prompt: String, names: impl FnOnce() -> Vec<String> + Send + 'static) {
        if self.busy {
            return;
        }
        if let Some(why) = unavailable() {
            let _ = self.send.send(VoiceEvent::Failed(why));
            return;
        }
        self.busy = true;
        *self.control.lock().unwrap() = Control::Run;
        let (send, control, server, spawner, engine) = (self.send.clone(), self.control.clone(), self.server.clone(), self.spawner.clone(), self.engine.clone());
        std::thread::spawn(move || {
            let result = match rust_model() {
                Some(model) => listen_in_rust(&send, &control, &engine, &model, names),
                None => listen(&send, &control, &server, &spawner, &prompt),
            };
            let _ = send.send(match result {
                Ok(text) => VoiceEvent::Heard(text),
                Err(e) => VoiceEvent::Failed(e),
            });
        });
    }

    pub fn finish(&mut self) {
        *self.control.lock().unwrap() = Control::Finish;
    }

    pub fn cancel(&mut self) {
        *self.control.lock().unwrap() = Control::Cancel;
    }
}

/// Start the server if it isn't running, and wait for it to answer.
fn ensure_server(server: &Mutex<Option<Server>>, spawner: &Sender<Spawn>, send: &Sender<VoiceEvent>) -> Result<(), String> {
    let mut s = server.lock().unwrap();
    if let Some(sv) = s.as_mut()
        && sv.child.try_wait().ok().flatten().is_none()
    {
        return Ok(());
    }
    let _ = send.send(VoiceEvent::Preparing);
    let model = model().ok_or("no whisper model")?;
    let bin = which("whisper-server").ok_or("no whisper-server")?;
    let threads = std::thread::available_parallelism().map_or(4, |n| n.get().min(8));
    let mut command = Command::new(bin);
    command
        .args(["-m", &model.to_string_lossy(), "--host", "127.0.0.1", "--port", &PORT.to_string(), "-t", &threads.to_string(), "-nt"])
        .stdin(Stdio::null());
    // What it says, for when it won't start.
    let log = crate::ui::state_dir().and_then(|d| {
        std::fs::create_dir_all(&d).ok()?;
        std::fs::File::create(d.join("whisper-server.log")).ok()
    });
    match log.as_ref().map(|f| (f.try_clone(), f.try_clone())) {
        Some((Ok(out), Ok(err))) => command.stdout(out).stderr(err),
        _ => command.stdout(Stdio::null()).stderr(Stdio::null()),
    };
    // On Linux, it ends when the viewer does, however that ends (when the
    // keeper thread that starts it does).
    #[cfg(target_os = "linux")]
    unsafe {
        use std::os::unix::process::CommandExt;
        command.pre_exec(|| {
            libc::prctl(libc::PR_SET_PDEATHSIG, libc::SIGTERM);
            Ok(())
        });
    }
    let (reply, started) = channel();
    spawner.send((command, reply)).map_err(|_| "whisper-server's keeper is gone".to_string())?;
    let child = started
        .recv()
        .map_err(|_| "whisper-server's keeper is gone".to_string())?
        .map_err(|e| format!("Couldn't start whisper-server: {e}"))?;
    *s = Some(Server { child });
    drop(s);
    let t = Instant::now();
    while t.elapsed() < Duration::from_secs(90) {
        if std::net::TcpStream::connect_timeout(&([127, 0, 0, 1], PORT).into(), Duration::from_millis(200)).is_ok() {
            return Ok(());
        }
        if server.lock().unwrap().as_mut().is_some_and(|sv| sv.child.try_wait().ok().flatten().is_some()) {
            return Err("whisper-server stopped while starting".into());
        }
        std::thread::sleep(Duration::from_millis(150));
    }
    Err("whisper-server took too long to start".into())
}

/// Record until the speech ends, and recognize it.
fn listen(send: &Sender<VoiceEvent>, control: &Mutex<Control>, server: &Mutex<Option<Server>>, spawner: &Sender<Spawn>, prompt: &str) -> Result<String, String> {
    // The server loads while the microphone opens: both take a moment.
    let warm = std::thread::scope(|scope| {
        let warming = scope.spawn(|| ensure_server(server, spawner, send));
        // For testing: raw 16 kHz mono s16le from a file, at its own pace,
        // then quiet, instead of the microphone.
        if let Some(path) = std::env::var_os("ANNAIKI_VOICE_FILE") {
            let speech = std::fs::read(&path).map_err(|e| format!("{}: {e}", PathBuf::from(&path).display()))?;
            let mut paced = Paced { data: speech, at: 0, start: Instant::now() };
            let _ = send.send(VoiceEvent::Listening);
            let samples = capture(&mut paced, send, control);
            let ready = warming.join().map_err(|_| "whisper-server failed".to_string())?;
            return Ok::<(Vec<i16>, Result<(), String>), String>((samples?, ready));
        }
        let mut rec = recorder().ok_or("no recorder")?.stdout(Stdio::piped()).stderr(Stdio::null()).stdin(Stdio::null()).spawn().map_err(|e| format!("Couldn't open the microphone: {e}"))?;
        let mut out = rec.stdout.take().ok_or("recorder gave no output")?;
        let _ = send.send(VoiceEvent::Listening);
        let samples = capture(&mut out, send, control);
        let _ = rec.kill();
        let _ = rec.wait();
        let ready = warming.join().map_err(|_| "whisper-server failed".to_string())?;
        Ok::<(Vec<i16>, Result<(), String>), String>((samples?, ready))
    });
    let (samples, ready) = warm?;
    ready?;
    if *control.lock().unwrap() == Control::Cancel {
        return Err(String::new());
    }
    let _ = send.send(VoiceEvent::Recognizing);
    let text = transcribe(&samples, prompt)?;
    let text = text.trim().to_owned();
    if text.is_empty() || text.starts_with('[') || text.starts_with('(') {
        return Err("Didn't catch that".into());
    }
    Ok(text)
}

/// How Rust's Whisper's weights are kept, unless `ANNAIKI_WHISPER_WEIGHTS`
/// says: quantized to 4 bits on disk, a quarter of the released file, as
/// quick as released and nearly as sure.
#[cfg(target_os = "linux")]
const WEIGHTS: annaiki_whisper::Weights = annaiki_whisper::Weights::Stored(annaiki_whisper::GgmlDType::Q4K);

/// Rust's Whisper loaded, if it isn't, from `model`'s directory: a ten
/// second window, quicker than the whole thirty and as sure of a short
/// request.
#[cfg(target_os = "linux")]
fn ensure_engine(engine: &Mutex<Option<Engine>>, model: &std::path::Path, send: &Sender<VoiceEvent>) -> Result<(), String> {
    let mut e = engine.lock().unwrap();
    if e.is_none() {
        let _ = send.send(VoiceEvent::Preparing);
        let weights = std::env::var("ANNAIKI_WHISPER_WEIGHTS").ok().and_then(|w| annaiki_whisper::Weights::named(&w)).unwrap_or(WEIGHTS);
        let mut w = annaiki_whisper::Whisper::open(model, weights).map_err(|err| format!("Whisper's model in {}: {err}", model.display()))?;
        w.context = 1000;
        *e = Some(w);
    }
    Ok(())
}

/// Hear the microphone through PipeWire until the speech ends, and
/// recognize it by Whisper in Rust, which loads meanwhile.
#[cfg(target_os = "linux")]
fn listen_in_rust(send: &Sender<VoiceEvent>, control: &Mutex<Control>, engine: &Mutex<Option<Engine>>, model: &std::path::Path, names: impl FnOnce() -> Vec<String> + Send) -> Result<String, String> {
    let (samples, ready) = std::thread::scope(|scope| {
        let warming = scope.spawn(|| {
            ensure_engine(engine, model, send)?;
            let names = names();
            if let Some(w) = engine.lock().unwrap().as_mut() {
                w.steer(&names);
            }
            Ok::<_, String>(())
        });
        let samples = match std::env::var_os("ANNAIKI_VOICE_FILE") {
            Some(path) => {
                let speech = std::fs::read(&path).map_err(|e| format!("{}: {e}", PathBuf::from(&path).display()));
                speech.and_then(|data| {
                    let _ = send.send(VoiceEvent::Listening);
                    capture(&mut Paced { data, at: 0, start: Instant::now() }, send, control)
                })
            }
            None => annaiki_whisper::listen::Microphone::open().map_err(|e| format!("Couldn't open the microphone: {e}")).and_then(|mut mic| {
                let _ = send.send(VoiceEvent::Listening);
                capture(&mut mic, send, control)
            }),
        };
        (samples, warming.join().map_err(|_| "Whisper failed to load".to_string()))
    });
    let samples = samples?;
    ready??;
    if *control.lock().unwrap() == Control::Cancel {
        return Err(String::new());
    }
    let _ = send.send(VoiceEvent::Recognizing);
    let pcm: Vec<f32> = samples.iter().map(|&s| s as f32 / 32768.0).collect();
    let heard = engine.lock().unwrap().as_mut().ok_or("Whisper isn't loaded")?.hear(&pcm, None)?;
    let text = heard.text.trim().to_owned();
    if text.is_empty() || text.starts_with('[') || text.starts_with('(') {
        return Err("Didn't catch that".into());
    }
    Ok(text)
}

#[cfg(not(target_os = "linux"))]
fn listen_in_rust(_: &Sender<VoiceEvent>, _: &Mutex<Control>, _: &Mutex<Option<Engine>>, _: &std::path::Path, _: impl FnOnce() -> Vec<String>) -> Result<String, String> {
    Err("Rust's Whisper is for Linux".into())
}

/// A recording read as though live: no faster than it was spoken, and
/// quiet once it's over.
struct Paced {
    data: Vec<u8>,
    at: usize,
    start: Instant,
}

impl Read for Paced {
    fn read(&mut self, buf: &mut [u8]) -> std::io::Result<usize> {
        let due = (self.start.elapsed().as_secs_f64() * RATE as f64 * 2.0) as usize;
        if self.at + buf.len() > due {
            std::thread::sleep(Duration::from_secs_f64((self.at + buf.len() - due) as f64 / (RATE as f64 * 2.0)));
        }
        for b in buf.iter_mut() {
            *b = self.data.get(self.at).copied().unwrap_or(0);
            self.at += 1;
        }
        Ok(buf.len())
    }
}

/// Samples until speech has ended: a stretch of quiet after it, or a stop.
fn capture(out: &mut impl Read, send: &Sender<VoiceEvent>, control: &Mutex<Control>) -> Result<Vec<i16>, String> {
    let mut samples: Vec<i16> = Vec::with_capacity(RATE * 10);
    let mut buf = vec![0u8; FRAME * 2];
    let mut floor = f32::MAX;
    let (mut speech, mut loud, mut quiet) = (0usize, 0usize, 0usize);
    let mut frames = 0usize;
    loop {
        match *control.lock().unwrap() {
            Control::Cancel => return Err(String::new()),
            Control::Finish => break,
            Control::Run => {}
        }
        out.read_exact(&mut buf).map_err(|_| "The microphone stopped".to_string())?;
        let frame: Vec<i16> = buf.chunks_exact(2).map(|b| i16::from_le_bytes([b[0], b[1]])).collect();
        let rms = (frame.iter().map(|&s| (s as f32).powi(2)).sum::<f32>() / FRAME as f32).sqrt();
        samples.extend_from_slice(&frame);
        frames += 1;
        // The room's own noise, from its quietest moments.
        floor = if floor == f32::MAX || rms < floor { rms } else { floor * 0.995 + rms * 0.005 };
        let threshold = (floor * 3.5).max(180.0);
        if rms > threshold {
            loud += 1;
            quiet = 0;
            if loud >= 3 {
                speech += 1;
            }
        } else {
            loud = 0;
            quiet += 1;
        }
        if frames.is_multiple_of(2) {
            let db = 20.0 * (rms.max(1.0) / 32768.0).log10();
            let _ = send.send(VoiceEvent::Level(((db + 55.0) / 45.0).clamp(0.0, 1.0)));
        }
        // Done: speech, then 0.8 s of quiet; or nothing said in 7 s; or 15 s.
        if speech > 10 && quiet > 40 {
            break;
        }
        if speech == 0 && frames > 350 {
            return Err("Didn't hear anything".into());
        }
        if frames > 750 {
            break;
        }
    }
    Ok(samples)
}

/// A WAV file of the samples.
fn wav(samples: &[i16]) -> Vec<u8> {
    let data = samples.len() as u32 * 2;
    let mut w = Vec::with_capacity(44 + data as usize);
    w.extend_from_slice(b"RIFF");
    w.extend_from_slice(&(36 + data).to_le_bytes());
    w.extend_from_slice(b"WAVEfmt ");
    w.extend_from_slice(&16u32.to_le_bytes());
    w.extend_from_slice(&1u16.to_le_bytes());
    w.extend_from_slice(&1u16.to_le_bytes());
    w.extend_from_slice(&(RATE as u32).to_le_bytes());
    w.extend_from_slice(&(RATE as u32 * 2).to_le_bytes());
    w.extend_from_slice(&2u16.to_le_bytes());
    w.extend_from_slice(&16u16.to_le_bytes());
    w.extend_from_slice(b"data");
    w.extend_from_slice(&data.to_le_bytes());
    for s in samples {
        w.extend_from_slice(&s.to_le_bytes());
    }
    w
}

/// The words, from the server.
pub fn transcribe(samples: &[i16], prompt: &str) -> Result<String, String> {
    let boundary = "annaiki7c1e9b";
    let mut body = Vec::new();
    let field = |body: &mut Vec<u8>, name: &str, value: &str| {
        body.extend_from_slice(format!("--{boundary}\r\nContent-Disposition: form-data; name=\"{name}\"\r\n\r\n{value}\r\n").as_bytes());
    };
    field(&mut body, "response_format", "json");
    field(&mut body, "temperature", "0.0");
    if !prompt.is_empty() {
        field(&mut body, "prompt", prompt);
    }
    body.extend_from_slice(format!("--{boundary}\r\nContent-Disposition: form-data; name=\"file\"; filename=\"speech.wav\"\r\nContent-Type: audio/wav\r\n\r\n").as_bytes());
    body.extend_from_slice(&wav(samples));
    body.extend_from_slice(format!("\r\n--{boundary}--\r\n").as_bytes());
    let mut s = std::net::TcpStream::connect(("127.0.0.1", PORT)).map_err(|e| format!("whisper-server: {e}"))?;
    s.set_read_timeout(Some(Duration::from_secs(30))).ok();
    let head = format!(
        "POST /inference HTTP/1.1\r\nHost: 127.0.0.1:{PORT}\r\nContent-Type: multipart/form-data; boundary={boundary}\r\nContent-Length: {}\r\nConnection: close\r\n\r\n",
        body.len()
    );
    s.write_all(head.as_bytes()).and_then(|_| s.write_all(&body)).map_err(|e| format!("whisper-server: {e}"))?;
    let mut reply = String::new();
    s.read_to_string(&mut reply).map_err(|e| format!("whisper-server: {e}"))?;
    let json = reply.split_once("\r\n\r\n").map_or(reply.as_str(), |r| r.1);
    json_text(json).ok_or_else(|| "whisper-server's answer had no text".into())
}

/// The `"text"` string of a JSON object, unescaped.
fn json_text(json: &str) -> Option<String> {
    let at = json.find("\"text\"")?;
    let rest = &json[at + 6..];
    let start = rest.find('"')? + 1;
    let mut out = String::new();
    let mut chars = rest[start..].chars();
    while let Some(c) = chars.next() {
        match c {
            '"' => return Some(out),
            '\\' => match chars.next()? {
                'n' | 'r' | 't' => out.push(' '),
                'u' => {
                    let hex: String = chars.by_ref().take(4).collect();
                    out.push(char::from_u32(u32::from_str_radix(&hex, 16).ok()?).unwrap_or(' '));
                }
                c => out.push(c),
            },
            c => out.push(c),
        }
    }
    None
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn answers() {
        assert_eq!(json_text(r#"{"text":" navigate to the nearest gas station.\n"}"#).as_deref(), Some(" navigate to the nearest gas station. "));
        assert_eq!(json_text(r#"{"text":"café \"Hub\""}"#).as_deref(), Some("café \"Hub\""));
        let w = wav(&[0, 1, -1]);
        assert_eq!(w.len(), 44 + 6);
        assert_eq!(&w[..4], b"RIFF");
    }
}
