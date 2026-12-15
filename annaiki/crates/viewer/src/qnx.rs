//! On QNX: a Screen window where Screen runs (see `qnx_screen.rs`), else the
//! whole of a display. `ANNAIKI_QNX_DISPLAY=direct` takes the display even
//! with Screen running; `screen` asks for a window even where `/dev/screen`
//! isn't there.
//!
//! The display is shown through VK_KHR_display, with input from
//! virtio-input devices (keyboard, tablet, multi-touch, touchpad): what QEMU
//! gives a guest, through qnx-garage's devg-virtgpu and devi-virtio-input.
//! There's no window system: the display's mode is the window's size, and a
//! change of mode (the host's window resized) is a resize.
//!
//! - The display: the first of the Vulkan device's, in its preferred mode.
//!   Each mode is a surface of its own, so a resize makes a new one
//!   ([`Window::renew_surface`]). The modes change when the resource
//!   manager (devg-virtgpu) says the displays did, which a thread waits for.
//! - Input: `/dev/virtio-input<N>`, each one device's evdev events as
//!   virtio-input carries them (Linux's codes, which [`Input`] uses), and
//!   its configuration space (names, ranges) through a devctl. Text comes
//!   from what the keyboard says a key types, where it does, else by a US
//!   layout: there's no keymap service to ask. A
//!   touchpad's two fingers moving together pan (tilt, with Alt), and
//!   spreading or turning pinch, as a window system's gestures would.

#[path = "qnx_screen.rs"]
mod screen;

pub use crate::input::Input;
use crate::input::{TextEvent, TextField};
use ash::vk;
use std::ffi::{CStr, c_int, c_void};
use std::sync::atomic::{AtomicBool, Ordering};
use std::time::{Duration, Instant};

unsafe extern "C" {
    fn devctl(fd: c_int, dcmd: c_int, data: *mut c_void, nbytes: usize, info: *mut c_int) -> c_int;
}

const DCMD_MISC: u32 = 0x05;
const DEVDIR_TO: u32 = 0x8000_0000;
const DEVDIR_FROM: u32 = 0x4000_0000;
/// QNX's `__DIOF`/`__DIOT`/`__DIOTF`: direction, size, class and command.
const fn dcmd(dir: u32, cmd: u32, size: usize) -> c_int {
    ((size as u32) << 16).wrapping_add(DCMD_MISC << 8).wrapping_add(cmd).wrapping_add(dir) as c_int
}

// devg-virtgpu's (qnx-garage's include/virtgpu_qnx.h).
const VIRTGPU_PATH: &CStr = c"/dev/virtgpu0";
#[repr(C)]
struct VirtgpuMode {
    width: u32,
    height: u32,
    refresh_mhz: u32,
    flags: u32,
}
#[repr(C)]
struct VirtgpuDisplay {
    flags: u32,
    width: u32,
    height: u32,
    refresh_mhz: u32,
    refresh_min_mhz: u32,
    width_mm: u32,
    height_mm: u32,
    subpixel: u32,
    make: [u8; 16],
    name: [u8; 16],
    serial: [u8; 16],
    mode_count: u32,
    pad: u32,
    modes: [VirtgpuMode; 16],
}
#[repr(C)]
struct VirtgpuDisplayInfo {
    count: u32,
    generation: u32,
    displays: [VirtgpuDisplay; 16],
}
#[repr(C)]
struct VirtgpuWaitDisplay {
    generation: u32,
    pad: u32,
    timeout_ns: u64,
}
const DCMD_VIRTGPU_DISPLAY_INFO: c_int = dcmd(DEVDIR_FROM, 0x700 + 14, size_of::<VirtgpuDisplayInfo>());
const DCMD_VIRTGPU_WAIT_DISPLAY: c_int = dcmd(DEVDIR_TO, 0x700 + 19, size_of::<VirtgpuWaitDisplay>());

// devi-virtio-input's (qnx-garage's include/vinput_qnx.h).
#[repr(C)]
struct VirtioInputConfig {
    select: u8,
    subsel: u8,
    size: u8,
    reserved: [u8; 5],
    u: [u8; 128],
}
const DCMD_VINPUT_CONFIG: c_int = dcmd(DEVDIR_TO | DEVDIR_FROM, 0x780, size_of::<VirtioInputConfig>());
const CFG_ID_NAME: u8 = 0x01;
const CFG_PROP_BITS: u8 = 0x10;
const INPUT_PROP_POINTER: usize = 0;
const CFG_EV_BITS: u8 = 0x11;
const CFG_ABS_INFO: u8 = 0x12;

// Linux's input event codes.
const EV_SYN: u16 = 0;
const EV_KEY: u16 = 1;
const EV_REL: u16 = 2;
const EV_ABS: u16 = 3;
const EV_MSC: u16 = 4;
/// A QEMU virtio keyboard with keysyms=on (an addition to QEMU, not
/// upstream): the X11 keysym of what the key that follows types, in the
/// host's layout.
const MSC_QEMU_KEYSYM: u16 = 6;
const SYN_REPORT: u16 = 0;
const SYN_DROPPED: u16 = 3;
const REL_WHEEL: u16 = 8;
const REL_WHEEL_HI_RES: u16 = 11;
const ABS_X: u16 = 0;
const ABS_Y: u16 = 1;
const ABS_MT_SLOT: u16 = 0x2f;
const ABS_MT_POSITION_X: u16 = 0x35;
const ABS_MT_POSITION_Y: u16 = 0x36;
const ABS_MT_TRACKING_ID: u16 = 0x39;
const BTN_MISC: u16 = 0x100;
const BTN_TOUCH: u16 = 0x14a;
const MAX_SLOTS: usize = 16;

const KEY_LEFTCTRL: u16 = 29;
const KEY_A: u16 = 30;
const KEY_LEFTSHIFT: u16 = 42;
const KEY_RIGHTSHIFT: u16 = 54;
const KEY_LEFTALT: u16 = 56;
const KEY_CAPSLOCK: u16 = 58;
const KEY_RIGHTCTRL: u16 = 97;
const KEY_RIGHTALT: u16 = 100;
const KEY_LEFTMETA: u16 = 125;
const KEY_RIGHTMETA: u16 = 126;

/// What a key types, as the platform says it: `None` if it doesn't,
/// `Some(None)` for nothing (a function key, a dead key).
type Typed = Option<Option<char>>;

/// The character an X11 keysym (as QEMU's keyboard gives them) types, if
/// one: Latin-1's and Unicode's keysyms, and the keypad's digits.
fn keysym_char(keysym: u32) -> Option<char> {
    match keysym {
        0x20..=0x7e | 0xa0..=0xff => char::from_u32(keysym),
        0x0100_0000..=0x0110_ffff => char::from_u32(keysym & 0xff_ffff).filter(|c| !c.is_control()),
        0xffb0..=0xffb9 => char::from_digit(keysym - 0xffb0, 10),
        0xffaa => Some('*'),
        0xffab => Some('+'),
        0xffad => Some('-'),
        0xffae => Some('.'),
        0xffaf => Some('/'),
        0xffbd => Some('='),
        0xff80 => Some(' '),
        _ => None,
    }
}

/// What a key types on a US keyboard: plain, and with shift.
fn us_layout(key: u16) -> Option<(char, char)> {
    const ROWS: &[(u16, &str, &str)] = &[
        (2, "1234567890-=", "!@#$%^&*()_+"),
        (16, "qwertyuiop[]", "QWERTYUIOP{}"),
        (30, "asdfghjkl;'`", "ASDFGHJKL:\"~"),
        (43, "\\zxcvbnm,./", "|ZXCVBNM<>?"),
    ];
    if key == 57 {
        return Some((' ', ' '));
    }
    ROWS.iter().find_map(|&(first, plain, shifted)| {
        let i = key.checked_sub(first)? as usize;
        Some((plain.chars().nth(i)?, shifted.chars().nth(i)?))
    })
}

#[derive(Default)]
pub struct State {
    /// The display's mode: logical pixels are its pixels.
    pub size: (u32, u32),
    pub resized: bool,
    pub rescaled: bool,
    pub closed: bool,
    pub input: Vec<Input>,
    pub text: Vec<TextEvent>,
    pub pointer_inside: bool,
    pub pointer_events: u64,
    pub refresh_mhz: u32,
}

#[derive(Clone, Copy, Default)]
struct Slot {
    /// The touch's tracking id, -1 when up.
    id: i32,
    x: f64,
    y: f64,
    /// What's changed in this report.
    began: bool,
    moved: bool,
}

/// What a device is, from the events it says it sends.
#[derive(PartialEq)]
enum Kind {
    Keyboard,
    Pointer,
    Touch,
    Touchpad,
}

struct Device {
    fd: c_int,
    kind: Kind,
    /// Ranges of its absolute axes: x, y.
    range: [(i32, i32); 2],
    pending: Vec<u8>,
    // A pointer's position, and whether it moved in this report.
    at: [f64; 2],
    moved: bool,
    wheel_hi_res: bool,
    // A touch screen's slots.
    slot: usize,
    slots: [Slot; MAX_SLOTS],
    /// A touchpad's units per pixel, and its two fingers' centre, spread
    /// and angle at the last report, while two are down. The units per
    /// pixel are its resolution: QEMU's touchpad reports eighths of the
    /// host's pixels as a resolution of 8 (a real one's millimetres would
    /// count as pixels).
    units_per_px: f64,
    pair: Option<([f64; 2], f64, f64)>,
    /// A keyboard that says what its keys type (MSC_QEMU_KEYSYM), and what
    /// the next does.
    keysyms: bool,
    keysym: Option<u32>,
}

/// The display shown, and what's needed to make it a surface again.
struct Display {
    entry: ash::Entry,
    instance: ash::Instance,
    physical: vk::PhysicalDevice,
    display: vk::DisplayKHR,
    plane: u32,
    extent: vk::Extent2D,
}

pub struct Window {
    pub state: State,
    /// Shown in a Screen window, when Screen runs; else the whole display.
    screen: Option<screen::Screen>,
    devices: Vec<Device>,
    /// Becomes readable when the displays change.
    display_changes: c_int,
    display: Option<Display>,
    /// The key held, when it next repeats, and what it types.
    held: Option<(u32, Instant, Option<char>)>,
    shift: u8,
    ctrl: u8,
    alt: u8,
    logo: u8,
    caps: bool,
}

/// Whether the window is Screen's (Window::open decides, before the Vulkan
/// instance is made with instance_extensions()).
static IN_SCREEN: AtomicBool = AtomicBool::new(false);

/// Characters a second, and the wait before they start.
const REPEAT: (f64, Duration) = (25.0, Duration::from_millis(600));

impl Window {
    pub fn open(title: &str, size: (u32, u32), _hide_cursor: bool) -> Self {
        if screen::wanted() && !screen::vulkan_has_surface() {
            eprintln!("screen: Vulkan has no VK_QNX_screen_surface: the whole display instead");
        } else if screen::wanted() {
            match screen::Screen::open(title) {
                Some(s) => {
                    let size = s.size();
                    eprintln!("screen: a window, {}x{}", size.0, size.1);
                    IN_SCREEN.store(true, Ordering::Relaxed);
                    return Window {
                        state: State { size, refresh_mhz: host_refresh_mhz(), ..Default::default() },
                        screen: Some(s),
                        devices: Vec::new(),
                        display_changes: -1,
                        display: None,
                        held: None,
                        shift: 0,
                        ctrl: 0,
                        alt: 0,
                        logo: 0,
                        caps: false,
                    };
                }
                None => eprintln!("screen: no Screen window: the whole display instead"),
            }
        }
        let mut fds = [0; 2];
        unsafe {
            libc::pipe(fds.as_mut_ptr());
            for fd in fds {
                libc::fcntl(fd, libc::F_SETFD, libc::FD_CLOEXEC);
                libc::fcntl(fd, libc::F_SETFL, libc::O_NONBLOCK);
            }
        }
        let notify = fds[1];
        std::thread::Builder::new().name("display-watch".into()).spawn(move || watch_displays(notify)).unwrap();
        let devices = (0..16).filter_map(Device::open).collect::<Vec<_>>();
        eprintln!(
            "input: {}",
            if devices.is_empty() {
                "none (no /dev/virtio-input*)".to_owned()
            } else {
                devices
                    .iter()
                    .map(|d| match d.kind {
                        Kind::Keyboard => "keyboard",
                        Kind::Pointer => "pointer",
                        Kind::Touch => "touch",
                        Kind::Touchpad => "touchpad",
                    })
                    .collect::<Vec<_>>()
                    .join(", ")
            }
        );
        Window {
            state: State { size, ..Default::default() },
            screen: None,
            devices,
            display_changes: fds[0],
            display: None,
            held: None,
            shift: 0,
            ctrl: 0,
            alt: 0,
            logo: 0,
            caps: false,
        }
    }

    pub fn buffer_size(&self) -> (u32, u32) {
        self.state.size
    }

    pub fn pixel_ratio(&self) -> f64 {
        1.0
    }

    pub fn instance_extensions() -> &'static [&'static CStr] {
        if IN_SCREEN.load(Ordering::Relaxed) {
            &[ash::khr::surface::NAME, ash::qnx::screen_surface::NAME]
        } else {
            &[ash::khr::surface::NAME, ash::khr::display::NAME]
        }
    }

    /// A surface on the first display, in its preferred mode.
    pub fn create_surface(&mut self, entry: &ash::Entry, instance: &ash::Instance) -> vk::SurfaceKHR {
        if let Some(s) = &self.screen {
            return s.create_surface(entry, instance);
        }
        let f = ash::khr::display::Instance::new(entry, instance);
        unsafe {
            let (physical, display) = instance
                .enumerate_physical_devices()
                .unwrap()
                .into_iter()
                .find_map(|p| Some((p, f.get_physical_device_display_properties(p).ok()?.first()?.display)))
                .expect("no display");
            let planes = f.get_physical_device_display_plane_properties(physical).unwrap();
            let plane = (0..planes.len() as u32)
                .find(|&i| f.get_display_plane_supported_displays(physical, i).is_ok_and(|d| d.contains(&display)))
                .expect("no plane for the display");
            self.display = Some(Display {
                entry: entry.clone(),
                instance: instance.clone(),
                physical,
                display,
                plane,
                extent: vk::Extent2D::default(),
            });
        }
        self.surface_in_preferred_mode()
    }

    fn surface_in_preferred_mode(&mut self) -> vk::SurfaceKHR {
        let d = self.display.as_mut().unwrap();
        let f = ash::khr::display::Instance::new(&d.entry, &d.instance);
        unsafe {
            // The first mode is the preferred one.
            let mode = f.get_display_mode_properties(d.physical, d.display).unwrap()[0];
            let extent = mode.parameters.visible_region;
            d.extent = extent;
            self.state.size = (extent.width, extent.height);
            self.state.refresh_mhz = mode.parameters.refresh_rate;
            eprintln!(
                "display: {}x{} @ {:.3} Hz",
                extent.width,
                extent.height,
                mode.parameters.refresh_rate as f64 / 1000.0
            );
            f.create_display_plane_surface(
                &vk::DisplaySurfaceCreateInfoKHR::default()
                    .display_mode(mode.display_mode)
                    .plane_index(d.plane)
                    .transform(vk::SurfaceTransformFlagsKHR::IDENTITY)
                    .alpha_mode(vk::DisplayPlaneAlphaFlagsKHR::OPAQUE)
                    .global_alpha(1.0)
                    .image_extent(extent),
                None,
            )
            .expect("create display surface")
        }
    }

    /// A surface in the display's preferred mode, when that's changed (the
    /// caller destroys the old one once its swapchain is gone).
    pub fn renew_surface(&mut self) -> Option<vk::SurfaceKHR> {
        let d = self.display.as_ref()?;
        let f = ash::khr::display::Instance::new(&d.entry, &d.instance);
        let mode = unsafe { f.get_display_mode_properties(d.physical, d.display) }.ok()?.into_iter().next()?;
        (mode.parameters.visible_region != d.extent).then(|| self.surface_in_preferred_mode())
    }

    pub fn refresh_hz(&self) -> f64 {
        self.state.refresh_mhz as f64 / 1000.0
    }

    /// Nothing to wake: [`Window::wait`] watches the tile loader's fd.
    pub fn waker(&self) -> Option<std::sync::Arc<dyn Fn() + Send + Sync>> {
        None
    }

    /// No input methods here.
    pub fn set_text_field(&mut self, _field: Option<&TextField>) {}

    /// No clipboard either.
    pub fn paste(&mut self) {}

    pub fn repeating(&self) -> bool {
        self.held.is_some()
    }

    pub fn poll(&mut self) {
        if self.screen.is_some() {
            self.read_screen_events();
        } else {
            self.read_events();
        }
        self.tick();
    }

    pub fn wait(&mut self, timeout_ms: i32, extra_fd: Option<i32>) {
        let wake = self.screen.as_ref().map_or(-1, |s| s.wake_fd());
        let mut fds: Vec<libc::pollfd> = self.devices.iter().map(|d| d.fd).chain([self.display_changes, wake, extra_fd.unwrap_or(-1)])
            .map(|fd| libc::pollfd { fd, events: libc::POLLIN, revents: 0 })
            .collect();
        let timeout = match &self.held {
            Some((_, next, _)) => timeout_ms.min(next.saturating_duration_since(Instant::now()).as_millis() as i32),
            None => timeout_ms,
        };
        unsafe { libc::poll(fds.as_mut_ptr(), fds.len() as _, timeout) };
        self.poll();
    }

    /// Screen's events: keys as the keyboard's (Linux's codes), and the
    /// pointer, touches and the window's size as they are.
    fn read_screen_events(&mut self) {
        let mut events = Vec::new();
        let Some(s) = self.screen.as_mut() else { return };
        s.drain(&mut events);
        for e in events {
            match e {
                screen::Event::Key { key, value, typed } => self.key(key, value, typed),
                screen::Event::Pointer { x, y, buttons, wheel } => {
                    let s = self.screen.as_mut().unwrap();
                    self.state.input.push(Input::PointerMove { x, y });
                    for (button, pressed) in s.buttons_changed(buttons) {
                        self.state.input.push(Input::Button { button, pressed });
                    }
                    if wheel != 0 {
                        self.state.input.push(Input::Scroll { dy: wheel as f64 });
                    }
                    self.state.pointer_inside = true;
                    self.state.pointer_events += 1;
                }
                screen::Event::TouchDown { id, x, y } => self.state.input.push(Input::TouchDown { id, x, y }),
                screen::Event::TouchMove { id, x, y } => self.state.input.push(Input::TouchMove { id, x, y }),
                screen::Event::TouchUp { id } => self.state.input.push(Input::TouchUp { id }),
                screen::Event::Resized(w, h) => {
                    if (w, h) != self.state.size {
                        self.state.size = (w, h);
                        self.state.refresh_mhz = host_refresh_mhz();
                        self.state.resized = true;
                    }
                }
                screen::Event::Closed => self.state.closed = true,
            }
        }
    }

    fn read_events(&mut self) {
        let mut buf = [0u8; 64];
        while unsafe { libc::read(self.display_changes, buf.as_mut_ptr().cast(), buf.len()) } > 0 {
            self.state.resized = true;
        }
        let (w, h) = self.state.size;
        let mut keys = Vec::new();
        for d in &mut self.devices {
            let before = self.state.input.len();
            d.read(&mut self.state, [w as f64, h as f64], &mut keys, self.alt > 0);
            if d.kind == Kind::Pointer && self.state.input.len() > before {
                self.state.pointer_inside = true;
            }
        }
        for (key, value, typed) in keys {
            self.key(key, value, typed);
        }
    }

    /// A key (Linux's code; 0 up, 1 down, 2 the device's repeat), and what
    /// it types where the platform says (else a US layout's).
    fn key(&mut self, key: u16, value: i32, typed: Typed) {
        // 2 is the device's own repeat: ours stands in for it.
        if value == 2 {
            return;
        }
        let pressed = value != 0;
        let count = |n: &mut u8| if pressed { *n += 1 } else { *n = n.saturating_sub(1) };
        let modifier = match key {
            KEY_LEFTSHIFT | KEY_RIGHTSHIFT => Some(&mut self.shift),
            KEY_LEFTCTRL | KEY_RIGHTCTRL => Some(&mut self.ctrl),
            KEY_LEFTALT | KEY_RIGHTALT => Some(&mut self.alt),
            KEY_LEFTMETA | KEY_RIGHTMETA => Some(&mut self.logo),
            _ => None,
        };
        let is_modifier = modifier.is_some();
        if let Some(m) = modifier {
            count(m);
        }
        if key == KEY_CAPSLOCK && pressed {
            self.caps = !self.caps;
        }
        self.state.input.push(Input::Key { key: key as u32, pressed });
        if is_modifier {
            self.state.input.push(Input::Modifiers {
                ctrl: self.ctrl > 0,
                shift: self.shift > 0,
                alt: self.alt > 0,
                logo: self.logo > 0,
            });
        }
        if !pressed {
            if self.held.as_ref().is_some_and(|h| h.0 == key as u32) {
                self.held = None;
            }
            return;
        }
        if is_modifier || key == KEY_CAPSLOCK {
            return;
        }
        let us = || {
            us_layout(key).map(|(plain, shifted)| {
                let upper = (self.shift > 0) != (self.caps && plain.is_ascii_alphabetic());
                if upper { shifted } else { plain }
            })
        };
        let text = typed.unwrap_or_else(us).filter(|_| self.ctrl == 0 && self.logo == 0);
        if let Some(c) = text {
            self.state.text.push(TextEvent::Commit(c.to_string()));
        }
        self.held = Some((key as u32, Instant::now() + REPEAT.1, text));
    }

    /// Key repeats due.
    fn tick(&mut self) {
        let Some((key, next, text)) = &mut self.held else { return };
        let now = Instant::now();
        while *next <= now {
            self.state.input.push(Input::Key { key: *key, pressed: true });
            if let Some(c) = text {
                self.state.text.push(TextEvent::Commit(c.to_string()));
            }
            *next += Duration::from_secs_f64(1.0 / REPEAT.0);
        }
    }
}

/// The refresh rate of the host's first display (devg-virtgpu's), 0 if
/// unknown: what a Screen window is shown at.
fn host_refresh_mhz() -> u32 {
    let fd = unsafe { libc::open(VIRTGPU_PATH.as_ptr(), libc::O_RDWR | libc::O_CLOEXEC) };
    if fd < 0 {
        return 0;
    }
    let mut info: Box<VirtgpuDisplayInfo> = unsafe { Box::new_zeroed().assume_init() };
    let r = unsafe { devctl(fd, DCMD_VIRTGPU_DISPLAY_INFO, (&mut *info as *mut VirtgpuDisplayInfo).cast(), size_of::<VirtgpuDisplayInfo>(), std::ptr::null_mut()) };
    unsafe { libc::close(fd) };
    if r != 0 || info.count == 0 {
        return 0;
    }
    info.displays[0].refresh_mhz
}

/// Writes to `notify` whenever devg-virtgpu says the displays changed.
fn watch_displays(notify: c_int) {
    let fd = unsafe { libc::open(VIRTGPU_PATH.as_ptr(), libc::O_RDWR | libc::O_CLOEXEC) };
    if fd < 0 {
        eprintln!("display: can't open {}: not following its changes", VIRTGPU_PATH.to_string_lossy());
        return;
    }
    let generation = || {
        let mut info: Box<VirtgpuDisplayInfo> = unsafe { Box::new_zeroed().assume_init() };
        let r = unsafe { devctl(fd, DCMD_VIRTGPU_DISPLAY_INFO, (&mut *info as *mut VirtgpuDisplayInfo).cast(), size_of::<VirtgpuDisplayInfo>(), std::ptr::null_mut()) };
        if r == 0 { Ok(info.generation) } else { Err(r) }
    };
    let lost = |what: &str, r: c_int| eprintln!("display: {what}: {}: no longer following its changes", std::io::Error::from_raw_os_error(r));
    let mut seen = match generation() {
        Ok(g) => g,
        Err(r) => return lost("its state", r),
    };
    loop {
        let mut wait = VirtgpuWaitDisplay { generation: seen, pad: 0, timeout_ns: u64::MAX };
        let r = unsafe { devctl(fd, DCMD_VIRTGPU_WAIT_DISPLAY, (&mut wait as *mut VirtgpuWaitDisplay).cast(), size_of::<VirtgpuWaitDisplay>(), std::ptr::null_mut()) };
        match r {
            0 => {
                seen = match generation() {
                    Ok(g) => g,
                    Err(r) => return lost("its state", r),
                };
                unsafe { libc::write(notify, b"d".as_ptr().cast(), 1) };
            }
            libc::ETIMEDOUT | libc::EINTR => {}
            r => return lost("waiting for it", r),
        }
    }
}

impl Device {
    fn open(n: u32) -> Option<Self> {
        let path = std::ffi::CString::new(format!("/dev/virtio-input{n}")).unwrap();
        let fd = unsafe { libc::open(path.as_ptr(), libc::O_RDONLY | libc::O_NONBLOCK | libc::O_CLOEXEC) };
        if fd < 0 {
            return None;
        }
        let config = |select: u8, subsel: u8| {
            let mut c = VirtioInputConfig { select, subsel, size: 0, reserved: [0; 5], u: [0; 128] };
            let r = unsafe { devctl(fd, DCMD_VINPUT_CONFIG, (&mut c as *mut VirtioInputConfig).cast(), size_of::<VirtioInputConfig>(), std::ptr::null_mut()) };
            (r == 0).then_some(c)
        };
        let has = |ev: u16, code: u16| {
            config(CFG_EV_BITS, ev as u8).is_some_and(|c| (code as usize) < c.size as usize * 8 && c.u[code as usize / 8] & (1 << (code % 8)) != 0)
        };
        let range = |axis: u16| {
            config(CFG_ABS_INFO, axis as u8)
                .filter(|c| c.size >= 8)
                .map(|c| (i32::from_le_bytes(c.u[0..4].try_into().unwrap()), i32::from_le_bytes(c.u[4..8].try_into().unwrap())))
                .unwrap_or((0, 0x7fff))
        };
        let pointer_prop = config(CFG_PROP_BITS, 0).is_some_and(|c| c.size > 0 && c.u[0] & (1 << INPUT_PROP_POINTER) != 0);
        let res = config(CFG_ABS_INFO, ABS_MT_POSITION_X as u8)
            .filter(|c| c.size >= 20)
            .map_or(0, |c| u32::from_le_bytes(c.u[16..20].try_into().unwrap()));
        let (kind, range) = if has(EV_ABS, ABS_MT_SLOT) && pointer_prop {
            (Kind::Touchpad, [range(ABS_MT_POSITION_X), range(ABS_MT_POSITION_Y)])
        } else if has(EV_ABS, ABS_MT_SLOT) {
            (Kind::Touch, [range(ABS_MT_POSITION_X), range(ABS_MT_POSITION_Y)])
        } else if has(EV_ABS, ABS_X) {
            (Kind::Pointer, [range(ABS_X), range(ABS_Y)])
        } else if has(EV_KEY, KEY_A) {
            (Kind::Keyboard, [(0, 1); 2])
        } else if has(EV_REL, 0) {
            // A relative mouse: no position on the display to give.
            eprintln!("input: {}: a relative pointer, ignored", path.to_string_lossy());
            unsafe { libc::close(fd) };
            return None;
        } else {
            unsafe { libc::close(fd) };
            return None;
        };
        if let Some(c) = config(CFG_ID_NAME, 0) {
            let name = String::from_utf8_lossy(&c.u[..c.size as usize]).into_owned();
            eprintln!("input: {}: {name}", path.to_string_lossy());
        }
        let keysyms = kind == Kind::Keyboard && has(EV_MSC, MSC_QEMU_KEYSYM);
        Some(Device {
            fd,
            kind,
            range,
            pending: Vec::new(),
            at: [0.0; 2],
            moved: false,
            wheel_hi_res: has(EV_REL, REL_WHEEL_HI_RES),
            keysyms,
            keysym: None,
            slot: 0,
            slots: [Slot { id: -1, ..Default::default() }; MAX_SLOTS],
            units_per_px: res.max(1) as f64,
            pair: None,
        })
    }

    /// An axis' value in display pixels.
    fn scale(&self, axis: usize, value: i32, size: f64) -> f64 {
        let (min, max) = self.range[axis];
        (value - min) as f64 * size / (max - min + 1).max(1) as f64
    }

    /// Takes the events that came, into `s` and (keys) `keys`.
    fn read(&mut self, s: &mut State, size: [f64; 2], keys: &mut Vec<(u16, i32, Typed)>, alt: bool) {
        let mut buf = [0u8; 8 * 64];
        loop {
            let n = unsafe { libc::read(self.fd, buf.as_mut_ptr().cast(), buf.len()) };
            if n <= 0 {
                break;
            }
            self.pending.extend_from_slice(&buf[..n as usize]);
        }
        let pending = std::mem::take(&mut self.pending);
        let (events, rest) = pending.as_chunks::<8>();
        for e in events {
            let ty = u16::from_le_bytes([e[0], e[1]]);
            let code = u16::from_le_bytes([e[2], e[3]]);
            let value = i32::from_le_bytes([e[4], e[5], e[6], e[7]]);
            self.event(s, size, keys, alt, ty, code, value);
        }
        self.pending = rest.to_vec();
    }

    #[allow(clippy::too_many_arguments)]
    fn event(&mut self, s: &mut State, size: [f64; 2], keys: &mut Vec<(u16, i32, Typed)>, alt: bool, ty: u16, code: u16, value: i32) {
        if self.kind == Kind::Touchpad {
            self.touchpad_event(s, alt, ty, code, value);
            return;
        }
        match (ty, &self.kind) {
            (EV_MSC, Kind::Keyboard) if code == MSC_QEMU_KEYSYM => self.keysym = Some(value as u32),
            (EV_KEY, Kind::Keyboard) => {
                let typed = if self.keysyms { Some(self.keysym.and_then(keysym_char)) } else { None };
                self.keysym = None;
                keys.push((code, value, typed));
            }
            (EV_KEY, Kind::Pointer) if code >= BTN_MISC => {
                self.flush_motion(s);
                if value != 2 {
                    s.input.push(Input::Button { button: code as u32, pressed: value != 0 });
                }
            }
            (EV_ABS, Kind::Pointer) if code == ABS_X || code == ABS_Y => {
                let axis = code as usize;
                self.at[axis] = self.scale(axis, value, size[axis]);
                self.moved = true;
            }
            (EV_REL, Kind::Pointer) => match code {
                REL_WHEEL if !self.wheel_hi_res => s.input.push(Input::Scroll { dy: -value as f64 }),
                REL_WHEEL_HI_RES => s.input.push(Input::Scroll { dy: -value as f64 / 120.0 }),
                _ => {}
            },
            (EV_ABS, Kind::Touch) => match code {
                ABS_MT_SLOT => self.slot = (value.max(0) as usize).min(MAX_SLOTS - 1),
                ABS_MT_TRACKING_ID => {
                    let t = &mut self.slots[self.slot];
                    if value < 0 {
                        if t.id >= 0 {
                            s.input.push(Input::TouchUp { id: self.slot as i32 });
                        }
                        t.id = -1;
                    } else if t.id != value {
                        // A new contact (QEMU repeats the id of one that
                        // goes on).
                        if t.id >= 0 {
                            s.input.push(Input::TouchUp { id: self.slot as i32 });
                        }
                        t.id = value;
                        t.began = true;
                    }
                }
                ABS_MT_POSITION_X | ABS_MT_POSITION_Y => {
                    let axis = (code - ABS_MT_POSITION_X) as usize;
                    let v = self.scale(axis, value, size[axis]);
                    let t = &mut self.slots[self.slot];
                    if axis == 0 { t.x = v } else { t.y = v }
                    t.moved = true;
                }
                _ => {}
            },
            (EV_KEY, Kind::Touch) if code == BTN_TOUCH => {}
            (EV_SYN, _) if code == SYN_REPORT => {
                self.flush_motion(s);
                for (i, t) in self.slots.iter_mut().enumerate() {
                    if t.id >= 0 && t.began {
                        s.input.push(Input::TouchDown { id: i as i32, x: t.x, y: t.y });
                    } else if t.id >= 0 && t.moved {
                        s.input.push(Input::TouchMove { id: i as i32, x: t.x, y: t.y });
                    }
                    t.began = false;
                    t.moved = false;
                }
            }
            (EV_SYN, _) if code == SYN_DROPPED => {
                // Events were lost: start over from nothing held.
                if self.slots.iter().any(|t| t.id >= 0) {
                    s.input.push(Input::TouchCancel);
                }
                self.slots = [Slot { id: -1, ..Default::default() }; MAX_SLOTS];
            }
            _ => {}
        }
    }

    /// A touchpad's fingers: two moving together pan, spreading or turning
    /// pinch.
    fn touchpad_event(&mut self, s: &mut State, alt: bool, ty: u16, code: u16, value: i32) {
        match (ty, code) {
            (EV_ABS, ABS_MT_SLOT) => self.slot = (value.max(0) as usize).min(MAX_SLOTS - 1),
            (EV_ABS, ABS_MT_TRACKING_ID) => self.slots[self.slot].id = value,
            (EV_ABS, ABS_MT_POSITION_X) => self.slots[self.slot].x = value as f64,
            (EV_ABS, ABS_MT_POSITION_Y) => self.slots[self.slot].y = value as f64,
            (EV_SYN, SYN_REPORT) => {
                let down: Vec<&Slot> = self.slots.iter().filter(|t| t.id >= 0).collect();
                let now = (down.len() == 2).then(|| {
                    let (a, b) = (down[0], down[1]);
                    let k = 1.0 / self.units_per_px;
                    let centre = [(a.x + b.x) * 0.5 * k, (a.y + b.y) * 0.5 * k];
                    let (dx, dy) = ((b.x - a.x) * k, (b.y - a.y) * k);
                    (centre, dx.hypot(dy), dy.atan2(dx))
                });
                if let (Some((c, spread, angle)), Some((c0, spread0, angle0))) = (now, self.pair) {
                    let (dx, dy) = (c[0] - c0[0], c[1] - c0[1]);
                    let scale = if spread0 > 0.0 { spread / spread0 } else { 1.0 };
                    let mut rotation = angle - angle0;
                    if rotation > std::f64::consts::PI {
                        rotation -= std::f64::consts::TAU;
                    } else if rotation < -std::f64::consts::PI {
                        rotation += std::f64::consts::TAU;
                    }
                    let pinching = (scale - 1.0).abs() > 1e-6 || rotation.abs() > 1e-6;
                    if dx != 0.0 || dy != 0.0 {
                        s.input.push(if alt && !pinching { Input::Tilt { dx, dy } } else { Input::Pan { dx, dy } });
                    }
                    if pinching {
                        s.input.push(Input::Pinch { scale, rotation });
                    }
                }
                self.pair = now;
            }
            (EV_SYN, SYN_DROPPED) => {
                self.slots = [Slot { id: -1, ..Default::default() }; MAX_SLOTS];
                self.pair = None;
            }
            _ => {}
        }
    }

    fn flush_motion(&mut self, s: &mut State) {
        if self.moved {
            self.moved = false;
            s.pointer_events += 1;
            s.input.push(Input::PointerMove { x: self.at[0], y: self.at[1] });
        }
    }
}
