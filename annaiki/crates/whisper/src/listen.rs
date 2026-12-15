//! The microphone through PipeWire: a capture stream of its own, at the
//! model's rate and mono (PipeWire converting what the source gives), on a
//! thread of its own, its samples read as a recorder's output would be:
//! 16-bit little-endian.

use pipewire as pw;
use pw::spa;
use spa::pod::Pod;
use std::sync::mpsc;

/// The microphone, open: its samples as they come, until it's dropped.
pub struct Microphone {
    samples: mpsc::Receiver<Vec<f32>>,
    stop: pw::channel::Sender<()>,
    thread: Option<std::thread::JoinHandle<()>>,
    /// Of what's come, the bytes not yet read.
    left: Vec<u8>,
}

impl Microphone {
    /// The default source, or the one `ANNAIKI_MIC_SOURCE` names
    /// (`monitor:<sink>` hears what's played to a sink, as a test hears
    /// speech). Errs where there's no PipeWire to hear it through.
    pub fn open() -> Result<Microphone, String> {
        let (samples, heard) = mpsc::channel();
        let (opened, open) = mpsc::channel();
        let (stop, stops) = pw::channel::channel::<()>();
        let thread = std::thread::Builder::new()
            .name("microphone".into())
            .spawn(move || {
                if let Err(e) = run(samples, stops, &opened) {
                    let _ = opened.send(Err(e));
                }
            })
            .map_err(|e| e.to_string())?;
        match open.recv() {
            Ok(Ok(())) => Ok(Microphone { samples: heard, stop, thread: Some(thread), left: Vec::new() }),
            Ok(Err(e)) => Err(e),
            Err(_) => Err("the microphone's thread ended".into()),
        }
    }
}

impl std::io::Read for Microphone {
    fn read(&mut self, buf: &mut [u8]) -> std::io::Result<usize> {
        while self.left.is_empty() {
            let Ok(more) = self.samples.recv() else { return Ok(0) };
            self.left = more.iter().flat_map(|s| ((s.clamp(-1.0, 1.0) * 32767.0) as i16).to_le_bytes()).collect();
        }
        let n = buf.len().min(self.left.len());
        buf[..n].copy_from_slice(&self.left[..n]);
        self.left.drain(..n);
        Ok(n)
    }
}

impl Drop for Microphone {
    fn drop(&mut self) {
        let _ = self.stop.send(());
        if let Some(t) = self.thread.take() {
            let _ = t.join();
        }
    }
}

/// The stream, run until it's told to stop: what it hears sent on, its
/// opening (or not) said.
fn run(samples: mpsc::Sender<Vec<f32>>, stops: pw::channel::Receiver<()>, opened: &mpsc::Sender<Result<(), String>>) -> Result<(), String> {
    static INIT: std::sync::Once = std::sync::Once::new();
    INIT.call_once(pw::init);
    let err = |e: pw::Error| e.to_string();
    let main = pw::main_loop::MainLoopRc::new(None).map_err(err)?;
    let context = pw::context::ContextRc::new(&main, None).map_err(err)?;
    let core = context.connect_rc(None).map_err(err)?;
    let mut properties = pw::properties::properties! {
        *pw::keys::MEDIA_TYPE => "Audio",
        *pw::keys::MEDIA_CATEGORY => "Capture",
        *pw::keys::MEDIA_ROLE => "Communication",
        *pw::keys::MEDIA_NAME => "Voice",
        *pw::keys::APP_NAME => "Annaiki",
        *pw::keys::AUDIO_CHANNELS => "1",
    };
    if let Some(source) = std::env::var("ANNAIKI_MIC_SOURCE").ok().filter(|s| !s.is_empty()) {
        if let Some(sink) = source.strip_prefix("monitor:") {
            properties.insert("target.object", sink.to_owned());
            properties.insert("stream.capture.sink", "true");
        } else {
            properties.insert("target.object", source);
        }
    }
    let stream = pw::stream::StreamBox::new(&core, "annaiki-voice", properties).map_err(err)?;
    let failed = main.clone();
    let _listener = stream
        .add_local_listener_with_user_data(())
        .process(move |stream, _| {
            let Some(mut buffer) = stream.dequeue_buffer() else { return };
            let data = &mut buffer.datas_mut()[0];
            let size = data.chunk().size() as usize;
            let Some(bytes) = data.data() else { return };
            let heard: Vec<f32> = bytes[..size.min(bytes.len())].as_chunks::<4>().0.iter().map(|&b| f32::from_le_bytes(b)).collect();
            if !heard.is_empty() {
                let _ = samples.send(heard);
            }
        })
        .state_changed(move |_, _, _, now| {
            if matches!(now, pw::stream::StreamState::Error(_) | pw::stream::StreamState::Unconnected) {
                failed.quit();
            }
        })
        .register()
        .map_err(err)?;
    let mut info = spa::param::audio::AudioInfoRaw::new();
    info.set_format(spa::param::audio::AudioFormat::F32LE);
    info.set_rate(super::RATE);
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
    stream
        .connect(spa::utils::Direction::Input, None, pw::stream::StreamFlags::AUTOCONNECT | pw::stream::StreamFlags::MAP_BUFFERS, &mut params)
        .map_err(err)?;
    let quit = main.clone();
    let _stops = stops.attach(main.loop_(), move |()| quit.quit());
    let _ = opened.send(Ok(()));
    main.run();
    Ok(())
}
