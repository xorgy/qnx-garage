//! On QNX with Screen running (the SDP's window system): a Screen window,
//! shown through VK_QNX_screen_surface, with Screen's input events. The
//! window manager sizes the window (qnx-garage's screen-wm, to what's shown
//! of the display); a change of size is a resize, on the same surface.
//!
//! libscreen is opened at run time, so that annaiki runs without Screen too
//! (through VK_KHR_display: see `qnx.rs`). Screen's events are waited for on
//! a thread of their own, which wakes [`super::Window::wait`] through a pipe,
//! so that the tile loader's fd is waited on with them.

use ash::vk;
use std::ffi::{c_int, c_void};
use std::sync::mpsc;

type Ctx = *mut c_void;
type Win = *mut c_void;
type Ev = *mut c_void;

// screen.h
const SCREEN_APPLICATION_CONTEXT: c_int = 0;
const SCREEN_EVENT_PROPERTY: c_int = 2;
const SCREEN_EVENT_CLOSE: c_int = 3;
const SCREEN_EVENT_POINTER: c_int = 6;
const SCREEN_EVENT_KEYBOARD: c_int = 7;
const SCREEN_EVENT_MTOUCH_TOUCH: c_int = 100;
const SCREEN_EVENT_MTOUCH_MOVE: c_int = 101;
const SCREEN_EVENT_MTOUCH_RELEASE: c_int = 102;
const SCREEN_PROPERTY_BUTTONS: c_int = 6;
const SCREEN_PROPERTY_ID_STRING: c_int = 20;
const SCREEN_PROPERTY_FLAGS: c_int = 25;
const SCREEN_PROPERTY_SCAN: c_int = 27;
const SCREEN_PROPERTY_SYM: c_int = 28;
const SCREEN_PROPERTY_NAME: c_int = 30;
const SCREEN_PROPERTY_POSITION: c_int = 35;
const SCREEN_PROPERTY_SIZE: c_int = 40;
const SCREEN_PROPERTY_SOURCE_POSITION: c_int = 41;
const SCREEN_PROPERTY_TYPE: c_int = 47;
const SCREEN_PROPERTY_WINDOW: c_int = 52;
const SCREEN_PROPERTY_DISPLAY_COUNT: c_int = 59;
const SCREEN_PROPERTY_DISPLAYS: c_int = 60;
const SCREEN_PROPERTY_TOUCH_ID: c_int = 73;
const SCREEN_PROPERTY_MOUSE_WHEEL: c_int = 94;
// sys/keycodes.h
const KEY_DOWN: c_int = 0x01;
const KEY_REPEAT: c_int = 0x02;
const KEY_SCAN_VALID: c_int = 0x20;
const KEY_SYM_VALID: c_int = 0x40;
// screen.h's event flags
const SCREEN_FLAG_SOURCE_POSITION_VALID: c_int = 1 << 14;
// linux/input-event-codes.h
const BTN_LEFT: u32 = 0x110;
const BTN_RIGHT: u32 = 0x111;
const BTN_MIDDLE: u32 = 0x112;
const BTN_SIDE: u32 = 0x113;
const BTN_EXTRA: u32 = 0x114;

/// Screen's scan codes (USB HID usages, as qnx-garage's input module gives
/// them for evdev's codes) as Linux's key codes, which
/// [`crate::input::Input`] uses.
const USB_TO_EVDEV: &[(u8, u16)] = &[
    (0x04, 30), (0x05, 48), (0x06, 46), (0x07, 32), (0x08, 18), (0x09, 33), (0x0a, 34), (0x0b, 35),
    (0x0c, 23), (0x0d, 36), (0x0e, 37), (0x0f, 38), (0x10, 50), (0x11, 49), (0x12, 24), (0x13, 25),
    (0x14, 16), (0x15, 19), (0x16, 31), (0x17, 20), (0x18, 22), (0x19, 47), (0x1a, 17), (0x1b, 45),
    (0x1c, 21), (0x1d, 44), (0x1e, 2), (0x1f, 3), (0x20, 4), (0x21, 5), (0x22, 6), (0x23, 7),
    (0x24, 8), (0x25, 9), (0x26, 10), (0x27, 11), (0x28, 28), (0x29, 1), (0x2a, 14), (0x2b, 15),
    (0x2c, 57), (0x2d, 12), (0x2e, 13), (0x2f, 26), (0x30, 27), (0x31, 43), (0x33, 39), (0x34, 40),
    (0x35, 41), (0x36, 51), (0x37, 52), (0x38, 53), (0x39, 58), (0x3a, 59), (0x3b, 60), (0x3c, 61),
    (0x3d, 62), (0x3e, 63), (0x3f, 64), (0x40, 65), (0x41, 66), (0x42, 67), (0x43, 68), (0x44, 87),
    (0x45, 88), (0x46, 99), (0x47, 70), (0x48, 119), (0x49, 110), (0x4a, 102), (0x4b, 104),
    (0x4c, 111), (0x4d, 107), (0x4e, 109), (0x4f, 106), (0x50, 105), (0x51, 108), (0x52, 103),
    (0x53, 69), (0x54, 98), (0x55, 55), (0x56, 74), (0x57, 78), (0x58, 96), (0x59, 79), (0x5a, 80),
    (0x5b, 81), (0x5c, 75), (0x5d, 76), (0x5e, 77), (0x5f, 71), (0x60, 72), (0x61, 73), (0x62, 82),
    (0x63, 83), (0x64, 86), (0x65, 127), (0x66, 116), (0x67, 117), (0x68, 183), (0x69, 184),
    (0x6a, 185), (0x6b, 186), (0x6c, 187), (0x6d, 188), (0x6e, 189), (0x6f, 190), (0x70, 191),
    (0x71, 192), (0x72, 193), (0x73, 194), (0x7f, 113), (0x80, 115), (0x81, 114), (0x85, 121),
    (0x87, 89), (0x88, 93), (0x89, 124), (0x8a, 92), (0x8b, 94), (0x90, 122), (0x91, 123),
    (0x94, 85), (0xe0, 29), (0xe1, 42), (0xe2, 56), (0xe3, 125), (0xe4, 97), (0xe5, 54),
    (0xe6, 100), (0xe7, 126),
];

fn evdev_key(scan: c_int) -> Option<u16> {
    USB_TO_EVDEV.iter().find(|&&(u, _)| u as c_int == scan).map(|&(_, k)| k)
}

/// The libscreen functions used.
#[derive(Clone, Copy)]
struct Fns {
    create_context: unsafe extern "C" fn(*mut Ctx, c_int) -> c_int,
    create_window: unsafe extern "C" fn(*mut Win, Ctx) -> c_int,
    create_event: unsafe extern "C" fn(*mut Ev) -> c_int,
    destroy_event: unsafe extern "C" fn(Ev) -> c_int,
    get_event: unsafe extern "C" fn(Ctx, Ev, u64) -> c_int,
    get_event_property_iv: unsafe extern "C" fn(Ev, c_int, *mut c_int) -> c_int,
    get_event_property_pv: unsafe extern "C" fn(Ev, c_int, *mut *mut c_void) -> c_int,
    get_window_property_iv: unsafe extern "C" fn(Win, c_int, *mut c_int) -> c_int,
    set_window_property_iv: unsafe extern "C" fn(Win, c_int, *const c_int) -> c_int,
    set_window_property_cv: unsafe extern "C" fn(Win, c_int, c_int, *const u8) -> c_int,
    get_context_property_iv: unsafe extern "C" fn(Ctx, c_int, *mut c_int) -> c_int,
    get_context_property_pv: unsafe extern "C" fn(Ctx, c_int, *mut *mut c_void) -> c_int,
    get_display_property_iv: unsafe extern "C" fn(*mut c_void, c_int, *mut c_int) -> c_int,
    flush_context: unsafe extern "C" fn(Ctx, c_int) -> c_int,
}

impl Fns {
    // (each function's type is its field's)
    #[allow(clippy::missing_transmute_annotations)]
    fn load() -> Option<Fns> {
        unsafe {
            let lib = libc::dlopen(c"libscreen.so.1".as_ptr(), libc::RTLD_NOW);
            if lib.is_null() {
                return None;
            }
            macro_rules! f {
                ($name:literal) => {{
                    let p = libc::dlsym(lib, concat!("screen_", $name, "\0").as_ptr().cast());
                    if p.is_null() {
                        eprintln!("screen: libscreen has no screen_{}", $name);
                        return None;
                    }
                    std::mem::transmute::<*mut c_void, _>(p)
                }};
            }
            Some(Fns {
                create_context: f!("create_context"),
                create_window: f!("create_window"),
                create_event: f!("create_event"),
                destroy_event: f!("destroy_event"),
                get_event: f!("get_event"),
                get_event_property_iv: f!("get_event_property_iv"),
                get_event_property_pv: f!("get_event_property_pv"),
                get_window_property_iv: f!("get_window_property_iv"),
                set_window_property_iv: f!("set_window_property_iv"),
                set_window_property_cv: f!("set_window_property_cv"),
                get_context_property_iv: f!("get_context_property_iv"),
                get_context_property_pv: f!("get_context_property_pv"),
                get_display_property_iv: f!("get_display_property_iv"),
                flush_context: f!("flush_context"),
            })
        }
    }
}

/// What came from Screen, for [`super::Window`] to make input of.
pub enum Event {
    /// Linux's key code; 0 up, 1 down, 2 repeated; and what it types, as
    /// Screen's symbol has it.
    Key { key: u16, value: i32, typed: super::Typed },
    Pointer { x: f64, y: f64, buttons: i32, wheel: i32 },
    TouchDown { id: i32, x: f64, y: f64 },
    TouchMove { id: i32, x: f64, y: f64 },
    TouchUp { id: i32 },
    /// The window's new size.
    Resized(u32, u32),
    Closed,
}

pub struct Screen {
    fns: Fns,
    ctx: Ctx,
    win: Win,
    events: mpsc::Receiver<usize>,
    /// Readable when an event came.
    wake: c_int,
    buttons: i32,
}

/// Whether to show annaiki in a Screen window: if Screen is running, unless
/// ANNAIKI_QNX_DISPLAY says `direct` (or `screen`).
pub fn wanted() -> bool {
    match std::env::var("ANNAIKI_QNX_DISPLAY").as_deref() {
        Ok("direct") => false,
        Ok("screen") => true,
        _ => std::path::Path::new("/dev/screen").exists(),
    }
}

/// Whether a Vulkan library offers VK_QNX_screen_surface, as Gpu::new
/// will look for it (a loader that doesn't know Screen has none). The
/// libraries stay loaded, as Gpu::new keeps them: QNX's loader corrupts its
/// heap when it's unloaded.
pub fn vulkan_has_surface() -> bool {
    crate::gpu::vulkan_libraries().into_iter().any(|library| unsafe {
        let Ok(entry) = ash::Entry::load_from(&library) else { return false };
        let exts = entry.enumerate_instance_extension_properties(None).unwrap_or_default();
        std::mem::forget(entry);
        crate::gpu::has(&exts, ash::qnx::screen_surface::NAME)
    })
}

impl Screen {
    /// A window the size of the first display (until the window manager
    /// sizes it).
    pub fn open(title: &str) -> Option<Screen> {
        let fns = Fns::load()?;
        unsafe {
            let mut ctx: Ctx = std::ptr::null_mut();
            let mut win: Win = std::ptr::null_mut();
            if (fns.create_context)(&mut ctx, SCREEN_APPLICATION_CONTEXT) != 0
                || (fns.create_window)(&mut win, ctx) != 0
            {
                eprintln!("screen: no window: {}", std::io::Error::last_os_error());
                return None;
            }
            let mut count = 0;
            (fns.get_context_property_iv)(ctx, SCREEN_PROPERTY_DISPLAY_COUNT, &mut count);
            if count > 0 {
                let mut displays = vec![std::ptr::null_mut::<c_void>(); count as usize];
                (fns.get_context_property_pv)(ctx, SCREEN_PROPERTY_DISPLAYS, displays.as_mut_ptr());
                let mut size = [0; 2];
                (fns.get_display_property_iv)(displays[0], SCREEN_PROPERTY_SIZE, size.as_mut_ptr());
                if size[0] > 0 && size[1] > 0 {
                    (fns.set_window_property_iv)(win, SCREEN_PROPERTY_SIZE, size.as_ptr());
                }
            }
            (fns.set_window_property_cv)(win, SCREEN_PROPERTY_ID_STRING, title.len() as c_int, title.as_ptr());
            (fns.flush_context)(ctx, 0);

            let mut fds = [0; 2];
            libc::pipe(fds.as_mut_ptr());
            for fd in fds {
                libc::fcntl(fd, libc::F_SETFD, libc::FD_CLOEXEC);
                libc::fcntl(fd, libc::F_SETFL, libc::O_NONBLOCK);
            }
            let (tx, events) = mpsc::channel();
            let (ctx_addr, notify) = (ctx as usize, fds[1]);
            std::thread::Builder::new()
                .name("screen-events".into())
                .spawn(move || {
                    let mut failures = 0;
                    while failures < 5 {
                        let mut ev: Ev = std::ptr::null_mut();
                        if (fns.create_event)(&mut ev) != 0 || (fns.get_event)(ctx_addr as Ctx, ev, u64::MAX) != 0 {
                            let e = std::io::Error::last_os_error();
                            if !ev.is_null() {
                                (fns.destroy_event)(ev);
                            }
                            if e.kind() != std::io::ErrorKind::Interrupted {
                                eprintln!("screen: no event: {e}");
                                failures += 1;
                                std::thread::sleep(std::time::Duration::from_millis(20));
                            }
                            continue;
                        }
                        failures = 0;
                        if tx.send(ev as usize).is_err() {
                            (fns.destroy_event)(ev);
                            return;
                        }
                        libc::write(notify, b"e".as_ptr().cast(), 1);
                    }
                    // Screen's gone: the window, woken, finds no thread to
                    // hear from, and closes.
                    drop(tx);
                    libc::write(notify, b"e".as_ptr().cast(), 1);
                })
                .ok()?;
            Some(Screen { fns, ctx, win, events, wake: fds[0], buttons: 0 })
        }
    }

    pub fn size(&self) -> (u32, u32) {
        let mut size = [0; 2];
        unsafe { (self.fns.get_window_property_iv)(self.win, SCREEN_PROPERTY_SIZE, size.as_mut_ptr()) };
        (size[0].max(1) as u32, size[1].max(1) as u32)
    }

    pub fn create_surface(&self, entry: &ash::Entry, instance: &ash::Instance) -> vk::SurfaceKHR {
        // ash has the extension's function table, but no wrapper of it.
        let f = ash::qnx::screen_surface::Instance::new(entry, instance);
        let info = vk::ScreenSurfaceCreateInfoQNX { context: self.ctx.cast(), window: self.win.cast(), ..Default::default() };
        let mut surface = vk::SurfaceKHR::null();
        unsafe { (f.fp().create_screen_surface_qnx)(instance.handle(), &info, std::ptr::null(), &mut surface) }
            .result()
            .expect("create Screen surface");
        surface
    }

    /// Readable when there are events.
    pub fn wake_fd(&self) -> c_int {
        self.wake
    }

    /// The events that came.
    pub fn drain(&mut self, out: &mut Vec<Event>) {
        let mut buf = [0u8; 64];
        while unsafe { libc::read(self.wake, buf.as_mut_ptr().cast(), buf.len()) } > 0 {}
        loop {
            match self.events.try_recv() {
                Ok(ev) => {
                    let ev = ev as Ev;
                    self.event(ev, out);
                    unsafe { (self.fns.destroy_event)(ev) };
                }
                Err(mpsc::TryRecvError::Empty) => break,
                // The session's over: nothing more is heard or shown.
                Err(mpsc::TryRecvError::Disconnected) => {
                    out.push(Event::Closed);
                    break;
                }
            }
        }
    }

    fn event(&mut self, ev: Ev, out: &mut Vec<Event>) {
        let fns = self.fns;
        let iv = |property: c_int| {
            let mut v = 0;
            unsafe { (fns.get_event_property_iv)(ev, property, &mut v) };
            v
        };
        // In the window's buffer (what's drawn), where Screen says it is;
        // else the event's own.
        let position = || {
            let mut p = [0; 2];
            let property = if iv(SCREEN_PROPERTY_FLAGS) & SCREEN_FLAG_SOURCE_POSITION_VALID != 0 {
                SCREEN_PROPERTY_SOURCE_POSITION
            } else {
                SCREEN_PROPERTY_POSITION
            };
            unsafe { (fns.get_event_property_iv)(ev, property, p.as_mut_ptr()) };
            (p[0] as f64, p[1] as f64)
        };
        let ours = || {
            let mut w: *mut c_void = std::ptr::null_mut();
            unsafe { (fns.get_event_property_pv)(ev, SCREEN_PROPERTY_WINDOW, &mut w) };
            w == self.win
        };
        match iv(SCREEN_PROPERTY_TYPE) {
            SCREEN_EVENT_KEYBOARD => {
                let flags = iv(SCREEN_PROPERTY_FLAGS);
                if flags & KEY_SCAN_VALID == 0 {
                    return;
                }
                let Some(key) = evdev_key(iv(SCREEN_PROPERTY_SCAN)) else { return };
                let value = if flags & KEY_DOWN == 0 { 0 } else if flags & KEY_REPEAT != 0 { 2 } else { 1 };
                // (a character's code point; sys/keycodes.h's other keys are
                // in the private use area)
                let typed = (flags & KEY_SYM_VALID != 0).then(|| {
                    char::from_u32(iv(SCREEN_PROPERTY_SYM) as u32)
                        .filter(|c| !c.is_control() && !('\u{e000}'..='\u{f8ff}').contains(c))
                });
                out.push(Event::Key { key, value, typed });
            }
            SCREEN_EVENT_POINTER => {
                let (x, y) = position();
                let buttons = iv(SCREEN_PROPERTY_BUTTONS);
                out.push(Event::Pointer { x, y, buttons, wheel: iv(SCREEN_PROPERTY_MOUSE_WHEEL) });
            }
            t @ (SCREEN_EVENT_MTOUCH_TOUCH | SCREEN_EVENT_MTOUCH_MOVE | SCREEN_EVENT_MTOUCH_RELEASE) => {
                let id = iv(SCREEN_PROPERTY_TOUCH_ID);
                let (x, y) = position();
                out.push(match t {
                    SCREEN_EVENT_MTOUCH_TOUCH => Event::TouchDown { id, x, y },
                    SCREEN_EVENT_MTOUCH_MOVE => Event::TouchMove { id, x, y },
                    _ => Event::TouchUp { id },
                });
            }
            SCREEN_EVENT_PROPERTY if ours() && iv(SCREEN_PROPERTY_NAME) == SCREEN_PROPERTY_SIZE => {
                let (w, h) = self.size();
                out.push(Event::Resized(w, h));
            }
            SCREEN_EVENT_CLOSE if ours() => out.push(Event::Closed),
            _ => {}
        }
    }

    /// The buttons that changed since the last pointer event, as Linux's
    /// codes: (button, pressed).
    pub fn buttons_changed(&mut self, buttons: i32) -> Vec<(u32, bool)> {
        let changed = buttons ^ self.buttons;
        self.buttons = buttons;
        // (Screen names three; the side buttons are the bits after)
        [(1, BTN_LEFT), (2, BTN_MIDDLE), (4, BTN_RIGHT), (8, BTN_SIDE), (16, BTN_EXTRA)]
            .into_iter()
            .filter(|&(bit, _)| changed & bit != 0)
            .map(|(bit, code)| (code, buttons & bit != 0))
            .collect()
    }
}
