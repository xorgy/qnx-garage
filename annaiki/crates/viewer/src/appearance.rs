//! Whether the system is in dark mode, for the map's theme to follow.
//!
//! On a Mac, AppKit's effective appearance says. Elsewhere the desktop
//! portal's `org.freedesktop.appearance` `color-scheme` does, read over the
//! session bus by a thread that then watches for it changing. Unknown (no
//! bus, no portal) is `None`.

#[cfg(not(target_os = "macos"))]
use std::sync::Arc;
#[cfg(not(target_os = "macos"))]
use std::sync::atomic::{AtomicU8, Ordering};

pub struct Appearance {
    /// 0 unknown, 1 dark, 2 light.
    #[cfg(not(target_os = "macos"))]
    scheme: Arc<AtomicU8>,
}

impl Appearance {
    /// Whether the system is in dark mode, waiting up to `timeout` for the
    /// portal's first answer.
    pub fn dark_within(&self, timeout: std::time::Duration) -> Option<bool> {
        let t = std::time::Instant::now();
        loop {
            let dark = self.dark();
            if dark.is_some() || t.elapsed() >= timeout {
                return dark;
            }
            std::thread::sleep(std::time::Duration::from_millis(10));
        }
    }
}

#[cfg(target_os = "macos")]
impl Appearance {
    pub fn start() -> Self {
        Appearance {}
    }

    /// The application's appearance, as AppKit keeps it up to date (on the
    /// main thread only).
    pub fn dark(&self) -> Option<bool> {
        use objc2_app_kit::{NSAppearanceNameAqua, NSAppearanceNameDarkAqua, NSApplication};
        use objc2_foundation::NSArray;
        let mtm = objc2::MainThreadMarker::new()?;
        let appearance = NSApplication::sharedApplication(mtm).effectiveAppearance();
        // SAFETY: AppKit's constant strings.
        let (aqua, dark) = unsafe { (NSAppearanceNameAqua, NSAppearanceNameDarkAqua) };
        let best = appearance.bestMatchFromAppearancesWithNames(&NSArray::from_slice(&[aqua, dark]))?;
        Some(&*best == dark)
    }
}

#[cfg(not(target_os = "macos"))]
impl Appearance {
    /// Watch the portal's setting from a thread, trying again now and then
    /// while there's no bus or portal to ask.
    pub fn start() -> Self {
        let scheme = Arc::new(AtomicU8::new(0));
        let shared = scheme.clone();
        let spawned = std::thread::Builder::new().name("appearance".into()).spawn(move || {
            // Each failure said once, not every try.
            let mut said = String::new();
            loop {
                let set = |v: u32| shared.store(if v == 1 { 1 } else { 2 }, Ordering::Relaxed);
                if let Err(e) = portal::watch(set)
                    && e.to_string() != said
                {
                    said = e.to_string();
                    eprintln!("appearance: {said}");
                }
                shared.store(0, Ordering::Relaxed);
                std::thread::sleep(std::time::Duration::from_secs(10));
            }
        });
        if let Err(e) = spawned {
            eprintln!("appearance: {e}");
        }
        Appearance { scheme }
    }

    pub fn dark(&self) -> Option<bool> {
        match self.scheme.load(Ordering::Relaxed) {
            1 => Some(true),
            2 => Some(false),
            _ => None,
        }
    }
}

/// Just enough of a D-Bus client to read one portal setting and hear it
/// change: a session bus connection, method calls and their returns, and
/// signals.
#[cfg(unix)]
pub mod portal {
    use std::io::{self, Read, Write};
    use std::os::unix::net::UnixStream;

    const NAMESPACE: &str = "org.freedesktop.appearance";
    const KEY: &str = "color-scheme";
    const SETTINGS: &str = "org.freedesktop.portal.Settings";

    /// Read `color-scheme` (0 no preference, 1 dark, 2 light) and hand it
    /// to `set`, then each new value as it changes, until the bus goes.
    pub fn watch(mut set: impl FnMut(u32)) -> io::Result<()> {
        let mut bus = Bus::connect()?;
        let mut on_signal = |m: &Message| {
            if let Some(v) = setting_changed(m) {
                set(v);
            }
        };
        bus.call(&Call::bus("Hello"), &mut on_signal)?;
        let rule = format!("type='signal',interface='{SETTINGS}',member='SettingChanged',arg0='{NAMESPACE}',arg1='{KEY}'");
        bus.call(&Call { args: vec![rule], ..Call::bus("AddMatch") }, &mut on_signal)?;
        // ReadOne is newer; Read wraps the value in a second variant.
        let reply = match bus.call(&Call::settings("ReadOne"), &mut on_signal) {
            Ok(r) => r,
            Err(_) => bus.call(&Call::settings("Read"), &mut on_signal)?,
        };
        let value = Reader::new(&reply.body, reply.big_endian).variant_u32().ok_or_else(|| bad("no color-scheme value"))?;
        set(value);
        loop {
            if let Some(v) = setting_changed(&bus.read()?) {
                set(v);
            }
        }
    }

    /// A `SettingChanged` signal's new `color-scheme`.
    fn setting_changed(m: &Message) -> Option<u32> {
        if m.kind != SIGNAL || m.interface.as_deref() != Some(SETTINGS) || m.member.as_deref() != Some("SettingChanged") {
            return None;
        }
        let mut r = Reader::new(&m.body, m.big_endian);
        (r.string()? == NAMESPACE && r.string()? == KEY).then_some(())?;
        r.variant_u32()
    }

    fn bad(what: &str) -> io::Error {
        io::Error::new(io::ErrorKind::InvalidData, what.to_string())
    }

    const METHOD_CALL: u8 = 1;
    const METHOD_RETURN: u8 = 2;
    const ERROR: u8 = 3;
    const SIGNAL: u8 = 4;

    /// A method call with string arguments.
    pub struct Call {
        pub destination: &'static str,
        pub path: &'static str,
        pub interface: &'static str,
        pub member: &'static str,
        pub args: Vec<String>,
    }

    impl Call {
        fn bus(member: &'static str) -> Self {
            Call { destination: "org.freedesktop.DBus", path: "/org/freedesktop/DBus", interface: "org.freedesktop.DBus", member, args: Vec::new() }
        }

        fn settings(member: &'static str) -> Self {
            Call {
                destination: "org.freedesktop.portal.Desktop",
                path: "/org/freedesktop/portal/desktop",
                interface: SETTINGS,
                member,
                args: vec![NAMESPACE.into(), KEY.into()],
            }
        }

        /// The call as bytes on the wire, little-endian.
        pub fn encode(&self, serial: u32) -> Vec<u8> {
            let mut body = Writer::default();
            for a in &self.args {
                body.string(a);
            }
            let mut w = Writer::default();
            w.buf.extend_from_slice(&[b'l', METHOD_CALL, 0, 1]);
            w.u32(body.buf.len() as u32);
            w.u32(serial);
            let mut fields = Writer { buf: Vec::new() };
            // Fields are aligned from the message's start: 16 bytes in.
            fields.buf.resize(16, 0);
            let field = |f: &mut Writer, code: u8, sig: &str, value: &dyn Fn(&mut Writer)| {
                f.align(8);
                f.buf.push(code);
                f.signature(sig);
                value(f);
            };
            field(&mut fields, 1, "o", &|f| f.string(self.path));
            field(&mut fields, 2, "s", &|f| f.string(self.interface));
            field(&mut fields, 3, "s", &|f| f.string(self.member));
            field(&mut fields, 6, "s", &|f| f.string(self.destination));
            if !self.args.is_empty() {
                field(&mut fields, 8, "g", &|f| f.signature(&"s".repeat(self.args.len())));
            }
            w.u32(fields.buf.len() as u32 - 16);
            w.buf.extend_from_slice(&fields.buf[16..]);
            w.align(8);
            w.buf.extend_from_slice(&body.buf);
            w.buf
        }
    }

    #[derive(Default)]
    struct Writer {
        buf: Vec<u8>,
    }

    impl Writer {
        fn align(&mut self, n: usize) {
            self.buf.resize(self.buf.len().next_multiple_of(n), 0);
        }

        fn u32(&mut self, v: u32) {
            self.align(4);
            self.buf.extend_from_slice(&v.to_le_bytes());
        }

        fn string(&mut self, s: &str) {
            self.u32(s.len() as u32);
            self.buf.extend_from_slice(s.as_bytes());
            self.buf.push(0);
        }

        fn signature(&mut self, s: &str) {
            self.buf.push(s.len() as u8);
            self.buf.extend_from_slice(s.as_bytes());
            self.buf.push(0);
        }
    }

    /// A message as read: what it is, and its body still encoded.
    #[derive(Default, Debug)]
    pub struct Message {
        pub kind: u8,
        pub big_endian: bool,
        pub reply_serial: Option<u32>,
        pub interface: Option<String>,
        pub member: Option<String>,
        pub error: Option<String>,
        pub body: Vec<u8>,
    }

    impl Message {
        /// A whole message from its bytes.
        pub fn decode(bytes: &[u8]) -> Option<Message> {
            let big_endian = match *bytes.first()? {
                b'l' => false,
                b'B' => true,
                _ => return None,
            };
            let mut r = Reader::new(bytes, big_endian);
            r.pos = 4;
            let body_len = r.u32()? as usize;
            let _serial = r.u32()?;
            let fields_end = 16 + r.u32()? as usize;
            let mut m = Message { kind: bytes[1], big_endian, ..Message::default() };
            while r.pos < fields_end {
                r.align(8);
                let code = r.u8()?;
                let sig = r.signature()?;
                match (code, sig.as_str()) {
                    (2, "s") => m.interface = Some(r.string()?),
                    (3, "s") => m.member = Some(r.string()?),
                    (4, "s") => m.error = Some(r.string()?),
                    (5, "u") => m.reply_serial = Some(r.u32()?),
                    _ => r.skip(&sig)?,
                }
            }
            r.pos = fields_end;
            r.align(8);
            m.body = bytes.get(r.pos..r.pos + body_len)?.to_vec();
            Some(m)
        }
    }

    /// Values from a message body, aligned as from the body's start, which
    /// is itself 8-aligned in the message.
    struct Reader<'a> {
        bytes: &'a [u8],
        pos: usize,
        big_endian: bool,
    }

    impl<'a> Reader<'a> {
        fn new(bytes: &'a [u8], big_endian: bool) -> Self {
            Reader { bytes, pos: 0, big_endian }
        }

        fn align(&mut self, n: usize) {
            self.pos = self.pos.next_multiple_of(n);
        }

        fn take(&mut self, n: usize) -> Option<&'a [u8]> {
            let s = self.bytes.get(self.pos..self.pos + n)?;
            self.pos += n;
            Some(s)
        }

        fn u8(&mut self) -> Option<u8> {
            Some(self.take(1)?[0])
        }

        fn u32(&mut self) -> Option<u32> {
            self.align(4);
            let b: [u8; 4] = self.take(4)?.try_into().ok()?;
            Some(if self.big_endian { u32::from_be_bytes(b) } else { u32::from_le_bytes(b) })
        }

        fn string(&mut self) -> Option<String> {
            let n = self.u32()? as usize;
            let s = String::from_utf8(self.take(n)?.to_vec()).ok()?;
            self.take(1)?;
            Some(s)
        }

        fn signature(&mut self) -> Option<String> {
            let n = self.u8()? as usize;
            let s = String::from_utf8(self.take(n)?.to_vec()).ok()?;
            self.take(1)?;
            Some(s)
        }

        /// Past a value of a single basic type.
        fn skip(&mut self, sig: &str) -> Option<()> {
            match sig {
                "y" => self.take(1).map(drop),
                "n" | "q" => {
                    self.align(2);
                    self.take(2).map(drop)
                }
                "b" | "i" | "u" | "h" => self.u32().map(drop),
                "x" | "t" | "d" => {
                    self.align(8);
                    self.take(8).map(drop)
                }
                "s" | "o" => self.string().map(drop),
                "g" => self.signature().map(drop),
                "v" => {
                    let inner = self.signature()?;
                    self.skip(&inner)
                }
                _ => None,
            }
        }

        /// A variant holding a `u`, however many variants deep.
        fn variant_u32(&mut self) -> Option<u32> {
            match self.signature()?.as_str() {
                "v" => self.variant_u32(),
                "u" => self.u32(),
                _ => None,
            }
        }
    }

    pub struct Bus {
        stream: UnixStream,
        serial: u32,
    }

    impl Bus {
        /// Connect to the session bus and authenticate as this user.
        pub fn connect() -> io::Result<Bus> {
            let mut stream = connect_session()?;
            // SAFETY: getuid can't fail.
            let uid = unsafe { libc::getuid() }.to_string();
            let hex: String = uid.bytes().map(|b| format!("{b:02x}")).collect();
            stream.write_all(format!("\0AUTH EXTERNAL {hex}\r\n").as_bytes())?;
            let line = read_line(&mut stream)?;
            if !line.starts_with("OK ") {
                return Err(bad(&format!("bus refused us: {line}")));
            }
            stream.write_all(b"BEGIN\r\n")?;
            Ok(Bus { stream, serial: 0 })
        }

        /// Make a call and wait for its return, passing signals that come
        /// meanwhile to `on_signal`.
        pub fn call(&mut self, call: &Call, on_signal: &mut impl FnMut(&Message)) -> io::Result<Message> {
            self.serial += 1;
            let serial = self.serial;
            self.stream.write_all(&call.encode(serial))?;
            loop {
                let m = self.read()?;
                match m.kind {
                    METHOD_RETURN | ERROR if m.reply_serial == Some(serial) => {
                        if m.kind == ERROR {
                            return Err(io::Error::other(format!("{}: {}", call.member, m.error.unwrap_or_default())));
                        }
                        return Ok(m);
                    }
                    SIGNAL => on_signal(&m),
                    _ => {}
                }
            }
        }

        /// The next message.
        pub fn read(&mut self) -> io::Result<Message> {
            let mut head = [0u8; 16];
            self.stream.read_exact(&mut head)?;
            let big_endian = head[0] == b'B';
            let word = |i: usize| {
                let b: [u8; 4] = head[i..i + 4].try_into().unwrap();
                (if big_endian { u32::from_be_bytes(b) } else { u32::from_le_bytes(b) }) as usize
            };
            let (body, fields) = (word(4), word(12));
            let len = (16 + fields).next_multiple_of(8) + body;
            if len > 1 << 27 {
                return Err(bad("message too long"));
            }
            let mut bytes = head.to_vec();
            bytes.resize(len, 0);
            self.stream.read_exact(&mut bytes[16..])?;
            Message::decode(&bytes).ok_or_else(|| bad("malformed message"))
        }
    }

    /// One line of the authentication exchange, without its CRLF.
    fn read_line(stream: &mut UnixStream) -> io::Result<String> {
        let mut line = Vec::new();
        let mut b = [0u8];
        while !line.ends_with(b"\r\n") {
            stream.read_exact(&mut b)?;
            line.push(b[0]);
            if line.len() > 4096 {
                return Err(bad("authentication line too long"));
            }
        }
        line.truncate(line.len() - 2);
        Ok(String::from_utf8_lossy(&line).into_owned())
    }

    /// The session bus's socket: from `DBUS_SESSION_BUS_ADDRESS`, or where
    /// systemd puts it.
    fn connect_session() -> io::Result<UnixStream> {
        let address = std::env::var("DBUS_SESSION_BUS_ADDRESS").ok().or_else(|| {
            let dir = std::env::var("XDG_RUNTIME_DIR").ok()?;
            Some(format!("unix:path={dir}/bus"))
        });
        let address = address.ok_or_else(|| io::Error::new(io::ErrorKind::NotFound, "no session bus"))?;
        let mut last = io::Error::new(io::ErrorKind::NotFound, "no unix session bus address");
        for a in address.split(';') {
            let Some(params) = a.strip_prefix("unix:") else { continue };
            for p in params.split(',') {
                let result = if let Some(path) = p.strip_prefix("path=") {
                    UnixStream::connect(unescape(path))
                } else if let Some(name) = p.strip_prefix("abstract=") {
                    connect_abstract(&unescape(name))
                } else {
                    continue;
                };
                match result {
                    Ok(s) => return Ok(s),
                    Err(e) => last = e,
                }
            }
        }
        Err(last)
    }

    #[cfg(target_os = "linux")]
    fn connect_abstract(name: &str) -> io::Result<UnixStream> {
        use std::os::linux::net::SocketAddrExt;
        UnixStream::connect_addr(&std::os::unix::net::SocketAddr::from_abstract_name(name.as_bytes())?)
    }

    #[cfg(not(target_os = "linux"))]
    fn connect_abstract(_: &str) -> io::Result<UnixStream> {
        Err(io::Error::new(io::ErrorKind::Unsupported, "abstract sockets are Linux's"))
    }

    /// An address value with its `%xx` escapes undone.
    fn unescape(s: &str) -> String {
        let b = s.as_bytes();
        let mut out = Vec::with_capacity(b.len());
        let mut i = 0;
        while i < b.len() {
            if b[i] == b'%'
                && let Some(v) = s.get(i + 1..i + 3).and_then(|h| u8::from_str_radix(h, 16).ok())
            {
                out.push(v);
                i += 3;
            } else {
                out.push(b[i]);
                i += 1;
            }
        }
        String::from_utf8_lossy(&out).into_owned()
    }

    #[cfg(test)]
    mod tests {
        use super::*;

        /// A signal as a bus would send it: `SettingChanged` with a value
        /// in a variant.
        fn signal(namespace: &str, key: &str, value: u32) -> Vec<u8> {
            let mut body = Writer::default();
            body.string(namespace);
            body.string(key);
            body.signature("u");
            body.u32(value);
            let mut w = Writer::default();
            w.buf.extend_from_slice(&[b'l', SIGNAL, 0, 1]);
            w.u32(body.buf.len() as u32);
            w.u32(7);
            let mut f = Writer { buf: vec![0; 16] };
            for (code, sig, v) in [(1u8, "o", "/org/freedesktop/portal/desktop"), (2, "s", SETTINGS), (3, "s", "SettingChanged")] {
                f.align(8);
                f.buf.push(code);
                f.signature(sig);
                f.string(v);
            }
            f.align(8);
            f.buf.push(8);
            f.signature("g");
            f.signature("ssv");
            w.u32(f.buf.len() as u32 - 16);
            w.buf.extend_from_slice(&f.buf[16..]);
            w.align(8);
            w.buf.extend_from_slice(&body.buf);
            w.buf
        }

        #[test]
        fn call_round_trips() {
            let bytes = Call::settings("ReadOne").encode(3);
            let m = Message::decode(&bytes).unwrap();
            assert_eq!(m.kind, METHOD_CALL);
            assert_eq!(m.interface.as_deref(), Some(SETTINGS));
            assert_eq!(m.member.as_deref(), Some("ReadOne"));
            let mut r = Reader::new(&m.body, false);
            assert_eq!(r.string().as_deref(), Some(NAMESPACE));
            assert_eq!(r.string().as_deref(), Some(KEY));
        }

        #[test]
        fn hears_the_setting_change() {
            let m = Message::decode(&signal(NAMESPACE, KEY, 1)).unwrap();
            assert_eq!(setting_changed(&m), Some(1));
            let other = Message::decode(&signal(NAMESPACE, "accent-color", 1)).unwrap();
            assert_eq!(setting_changed(&other), None);
        }

        #[test]
        fn reads_nested_variants() {
            // Read's return: a variant in a variant.
            let mut body = Writer::default();
            body.signature("v");
            body.signature("u");
            body.u32(2);
            assert_eq!(Reader::new(&body.buf, false).variant_u32(), Some(2));
        }

        #[test]
        fn unescapes_addresses() {
            assert_eq!(unescape("/run/user/1000/b%75s"), "/run/user/1000/bus");
        }
    }
}
