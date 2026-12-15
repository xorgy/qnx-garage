//! A bare xdg-shell toplevel with pointer, keyboard and touch input, and
//! touchpad gestures: a two-finger scroll (by its source) pans, a pinch
//! zooms and turns.
//!
//! Text comes three ways. Keys through the keymap (xkbcommon), with compose
//! sequences for dead keys and repeats at the rate the compositor gives.
//! Input methods through text-input-v3, enabled while a text field has focus:
//! what they're composing, what they commit, and what they take back, with
//! the field's text and cursor told to them so their candidates sit by it.
//! And the clipboard, asked for on a paste.

use wayland_client::protocol::{
    wl_compositor::WlCompositor, wl_data_device::{self, WlDataDevice}, wl_data_device_manager::WlDataDeviceManager,
    wl_data_offer::{self, WlDataOffer}, wl_keyboard::{self, WlKeyboard}, wl_output::{self, WlOutput},
    wl_pointer::{self, WlPointer}, wl_registry::{self, WlRegistry}, wl_seat::{self, WlSeat},
    wl_surface::{self, WlSurface}, wl_touch::{self, WlTouch},
};
use wayland_client::{Connection, Dispatch, EventQueue, Proxy, QueueHandle, WEnum, delegate_noop, event_created_child};
use wayland_protocols::wp::fractional_scale::v1::client::{
    wp_fractional_scale_manager_v1::WpFractionalScaleManagerV1, wp_fractional_scale_v1::{self, WpFractionalScaleV1},
};
use wayland_protocols::wp::pointer_gestures::zv1::client::{
    zwp_pointer_gesture_pinch_v1::{self, ZwpPointerGesturePinchV1}, zwp_pointer_gestures_v1::ZwpPointerGesturesV1,
};
use wayland_protocols::wp::text_input::zv3::client::{
    zwp_text_input_manager_v3::ZwpTextInputManagerV3, zwp_text_input_v3::{self, ZwpTextInputV3},
};
use wayland_protocols::wp::viewporter::client::{wp_viewport::WpViewport, wp_viewporter::WpViewporter};
use xkbcommon::xkb;
use wayland_protocols::xdg::shell::client::{
    xdg_surface::{self, XdgSurface}, xdg_toplevel::{self, XdgToplevel}, xdg_wm_base::{self, XdgWmBase},
};

pub use crate::input::Input;
use crate::input::{TextEvent, TextField};
use ash::vk;
use std::os::fd::FromRawFd;
use std::time::{Duration, Instant};

/// An input method's change, gathered until its `done`.
#[derive(Default)]
struct ImePending {
    delete: (u32, u32),
    commit: String,
    preedit: Option<(String, Option<(usize, usize)>)>,
}

/// The keymap and where its modifiers are.
struct Keys {
    context: xkb::Context,
    state: Option<xkb::State>,
    keymap: Option<xkb::Keymap>,
    compose: Option<xkb::compose::State>,
    /// Characters a second, and the wait before they start, ms.
    repeat: (i32, i32),
    /// The key held, when it next repeats, and what it types.
    held: Option<(u32, Instant, Option<String>)>,
    /// Keys down, let go when the window loses the keyboard.
    down: Vec<u32>,
    ctrl: bool,
}

#[derive(Default)]
pub struct State {
    compositor: Option<WlCompositor>,
    wm_base: Option<XdgWmBase>,
    pub surface: Option<WlSurface>,
    xdg_surface: Option<XdgSurface>,
    toplevel: Option<XdgToplevel>,
    seat: Option<WlSeat>,
    pointer: Option<WlPointer>,
    keyboard: Option<WlKeyboard>,
    touch: Option<WlTouch>,
    outputs: Vec<(WlOutput, i32)>,
    viewporter: Option<WpViewporter>,
    fractional: Option<WpFractionalScaleManagerV1>,
    viewport: Option<WpViewport>,
    gestures: Option<ZwpPointerGesturesV1>,
    pinch: Option<ZwpPointerGesturePinchV1>,
    /// The pinch's scale so far, to report each update's change.
    pinch_scale: f64,
    /// This frame's scroll source, and the smooth scroll it's gathered.
    axis_source: Option<wl_pointer::AxisSource>,
    pan: [f64; 2],
    /// Alt held: two-finger scrolls tilt.
    alt: bool,
    /// Buffer pixels per surface unit, as the compositor prefers.
    pub scale: f64,
    pub rescaled: bool,
    /// Refresh of the output the surface is on, in mHz, 0 if unknown.
    pub refresh_mhz: i32,
    pub configured: bool,
    pub size: (u32, u32),
    pub resized: bool,
    pub closed: bool,
    pub input: Vec<Input>,
    scroll_discrete: bool,
    /// Whether the pointer is over the surface, and motion events seen.
    pub pointer_inside: bool,
    pub pointer_events: u64,
    /// Hide the cursor over the window (no cursor plane for the compositor
    /// to move or toggle).
    pub hide_cursor: bool,
    /// Text typed, composed or pasted, since last taken.
    pub text: Vec<TextEvent>,
    keys: Option<Keys>,
    text_inputs: Option<ZwpTextInputManagerV3>,
    text_input: Option<ZwpTextInputV3>,
    /// The method's focus is on our surface; it's enabled; what it was
    /// last told.
    ime_entered: bool,
    ime_enabled: bool,
    ime_told: Option<TextField>,
    ime: ImePending,
    data_manager: Option<WlDataDeviceManager>,
    data_device: Option<WlDataDevice>,
    /// Offers being described, and the clipboard's.
    offers: Vec<(WlDataOffer, Vec<String>)>,
    selection: Option<(WlDataOffer, Vec<String>)>,
    pasted: Option<std::sync::mpsc::Receiver<String>>,
}

pub struct Window {
    pub conn: Connection,
    pub queue: EventQueue<State>,
    pub state: State,
}

impl Window {
    pub fn open(title: &str, size: (u32, u32), hide_cursor: bool) -> Self {
        let conn = Connection::connect_to_env().expect("connect to Wayland");
        let mut queue = conn.new_event_queue();
        let qh = queue.handle();
        conn.display().get_registry(&qh, ());
        let mut state = State { size, scale: 1.0, hide_cursor, ..Default::default() };
        queue.roundtrip(&mut state).unwrap();
        let compositor = state.compositor.clone().expect("no wl_compositor");
        let wm_base = state.wm_base.clone().expect("no xdg_wm_base");
        let surface = compositor.create_surface(&qh, ());
        let xdg_surface = wm_base.get_xdg_surface(&surface, &qh, ());
        let toplevel = xdg_surface.get_toplevel(&qh, ());
        // Fractional scaling: render at the preferred scale into a buffer
        // the viewport maps back to the surface size.
        if let (Some(vp), Some(fs)) = (&state.viewporter, &state.fractional) {
            state.viewport = Some(vp.get_viewport(&surface, &qh, ()));
            fs.get_fractional_scale(&surface, &qh, ());
        }
        toplevel.set_title(title.into());
        toplevel.set_app_id("annaiki".into());
        surface.commit();
        state.surface = Some(surface);
        state.xdg_surface = Some(xdg_surface);
        state.toplevel = Some(toplevel);
        while !state.configured {
            queue.blocking_dispatch(&mut state).unwrap();
        }
        Window { conn, queue, state }
    }

    /// Buffer size in pixels for the current surface size and scale, and
    /// point the viewport at the surface size.
    pub fn buffer_size(&self) -> (u32, u32) {
        let (w, h) = self.state.size;
        if let Some(vp) = &self.state.viewport {
            vp.set_destination(w as i32, h as i32);
            ((w as f64 * self.state.scale).round() as u32, (h as f64 * self.state.scale).round() as u32)
        } else {
            (w, h)
        }
    }

    /// Buffer pixels per surface unit actually in effect.
    pub fn pixel_ratio(&self) -> f64 {
        if self.state.viewport.is_some() { self.state.scale } else { 1.0 }
    }

    /// Instance extensions a surface for this window needs.
    pub fn instance_extensions() -> &'static [&'static std::ffi::CStr] {
        &[ash::khr::surface::NAME, ash::khr::wayland_surface::NAME]
    }

    /// A Vulkan surface on the window.
    pub fn create_surface(&self, entry: &ash::Entry, instance: &ash::Instance) -> vk::SurfaceKHR {
        let display = self.conn.backend().display_ptr() as *mut std::ffi::c_void;
        let surface = self.state.surface.as_ref().unwrap().id().as_ptr() as *mut std::ffi::c_void;
        let f = ash::khr::wayland_surface::Instance::new(entry, instance);
        unsafe { f.create_wayland_surface(&vk::WaylandSurfaceCreateInfoKHR::default().display(display).surface(surface), None) }
            .expect("create Wayland surface")
    }

    /// A new surface for a new swapchain, if the old one won't do: never,
    /// as a window's surface takes any size.
    pub fn renew_surface(&mut self) -> Option<vk::SurfaceKHR> {
        None
    }

    /// The refresh of the output the window is on, Hz, 0 if unknown.
    pub fn refresh_hz(&self) -> f64 {
        self.state.refresh_mhz as f64 / 1000.0
    }

    /// Something another thread can call to cut a [`Window::wait`] short:
    /// nothing here, as the wait watches the waker's fd itself.
    pub fn waker(&self) -> Option<std::sync::Arc<dyn Fn() + Send + Sync>> {
        None
    }

    /// Tell an input method about the focused text field (surface units),
    /// or that none has focus.
    pub fn set_text_field(&mut self, field: Option<&TextField>) {
        let s = &mut self.state;
        let Some(ti) = s.text_input.clone() else { return };
        match field {
            Some(f) if s.ime_entered => {
                let mut changed = false;
                if !s.ime_enabled {
                    ti.enable();
                    ti.set_content_type(zwp_text_input_v3::ContentHint::None, zwp_text_input_v3::ContentPurpose::Normal);
                    s.ime_enabled = true;
                    s.ime_told = None;
                    changed = true;
                }
                if s.ime_told.as_ref() != Some(f) {
                    ti.set_surrounding_text(f.text.clone(), f.caret as i32, f.anchor as i32);
                    ti.set_text_change_cause(zwp_text_input_v3::ChangeCause::Other);
                    let r = f.cursor.map(|v| v.round() as i32);
                    ti.set_cursor_rectangle(r[0], r[1], r[2].max(1), r[3].max(1));
                    s.ime_told = Some(f.clone());
                    changed = true;
                }
                if changed {
                    ti.commit();
                }
            }
            _ if s.ime_enabled => {
                ti.disable();
                ti.commit();
                s.ime_enabled = false;
                s.ime_told = None;
            }
            _ => {}
        }
    }

    /// Ask for the clipboard's text; it comes as a [`TextEvent::Paste`].
    pub fn paste(&mut self) {
        let Some((offer, mimes)) = &self.state.selection else { return };
        let Some(mime) = ["text/plain;charset=utf-8", "UTF8_STRING", "text/plain"].into_iter().find(|m| mimes.iter().any(|x| x == m)) else { return };
        let mut fds = [0i32; 2];
        if unsafe { libc::pipe2(fds.as_mut_ptr(), libc::O_CLOEXEC) } != 0 {
            return;
        }
        let (read, write) = unsafe { (std::os::fd::OwnedFd::from_raw_fd(fds[0]), std::os::fd::OwnedFd::from_raw_fd(fds[1])) };
        offer.receive(mime.to_owned(), std::os::fd::AsFd::as_fd(&write));
        self.conn.flush().ok();
        drop(write);
        let (send, recv) = std::sync::mpsc::channel();
        std::thread::spawn(move || {
            let mut text = String::new();
            let _ = std::io::Read::read_to_string(&mut std::fs::File::from(read), &mut text);
            let _ = send.send(text);
        });
        self.state.pasted = Some(recv);
    }

    /// Key repeats due, and pasted text arrived.
    fn tick(&mut self) {
        let s = &mut self.state;
        if let Some(rx) = &s.pasted
            && let Ok(text) = rx.try_recv()
        {
            s.text.push(TextEvent::Paste(text));
            s.pasted = None;
        }
        let Some(keys) = &mut s.keys else { return };
        let Some((key, next, text)) = &mut keys.held else { return };
        let now = Instant::now();
        let (rate, _) = keys.repeat;
        if rate <= 0 {
            return;
        }
        let step = Duration::from_secs_f64(1.0 / rate as f64);
        while *next <= now {
            s.input.push(Input::Key { key: *key, pressed: true });
            if let Some(t) = text {
                s.text.push(TextEvent::Commit(t.clone()));
            }
            *next += step;
        }
    }

    /// Whether a key is held that repeats (frames are wanted to repeat it).
    pub fn repeating(&self) -> bool {
        self.state.keys.as_ref().is_some_and(|k| k.held.is_some() && k.repeat.0 > 0)
    }

    /// Handle whatever events have arrived, without blocking.
    pub fn poll(&mut self) {
        self.conn.flush().ok();
        if let Some(guard) = self.queue.prepare_read() {
            // Only read if the socket has data; reading never blocks then.
            let fd = guard.connection_fd();
            let mut pfd = libc::pollfd { fd: std::os::fd::AsRawFd::as_raw_fd(&fd), events: libc::POLLIN, revents: 0 };
            if unsafe { libc::poll(&mut pfd, 1, 0) } > 0 {
                guard.read().ok();
            }
        }
        self.queue.dispatch_pending(&mut self.state).unwrap();
        // After the events: a key let go while a frame ran isn't repeated.
        self.tick();
    }

    /// Block until an event arrives or `timeout_ms` passes.
    pub fn wait(&mut self, timeout_ms: i32, extra_fd: Option<i32>) {
        self.conn.flush().ok();
        if let Some(guard) = self.queue.prepare_read() {
            let fd = std::os::fd::AsRawFd::as_raw_fd(&guard.connection_fd());
            let mut pfds = [
                libc::pollfd { fd, events: libc::POLLIN, revents: 0 },
                libc::pollfd { fd: extra_fd.unwrap_or(-1), events: libc::POLLIN, revents: 0 },
            ];
            if unsafe { libc::poll(pfds.as_mut_ptr(), 2, timeout_ms) } > 0 && pfds[0].revents != 0 {
                guard.read().ok();
            }
        }
        self.queue.dispatch_pending(&mut self.state).unwrap();
    }
}

impl Dispatch<WlRegistry, ()> for State {
    fn event(s: &mut Self, registry: &WlRegistry, event: wl_registry::Event, _: &(), _: &Connection, qh: &QueueHandle<Self>) {
        if let wl_registry::Event::Global { name, interface, version } = event {
            match interface.as_str() {
                "wl_compositor" => s.compositor = Some(registry.bind(name, version.min(6), qh, ())),
                "xdg_wm_base" => s.wm_base = Some(registry.bind(name, version.min(5), qh, ())),
                "wl_seat" => s.seat = Some(registry.bind(name, version.min(8), qh, ())),
                "wp_viewporter" => s.viewporter = Some(registry.bind(name, 1, qh, ())),
                "wp_fractional_scale_manager_v1" => s.fractional = Some(registry.bind(name, 1, qh, ())),
                "zwp_pointer_gestures_v1" => s.gestures = Some(registry.bind(name, 1, qh, ())),
                "zwp_text_input_manager_v3" => s.text_inputs = Some(registry.bind(name, 1, qh, ())),
                "wl_data_device_manager" => s.data_manager = Some(registry.bind(name, version.min(3), qh, ())),
                "wl_output" => {
                    let o: WlOutput = registry.bind(name, version.min(4), qh, ());
                    s.outputs.push((o, 0));
                }
                _ => {}
            }
        }
    }
}

delegate_noop!(State: ignore WlCompositor);
delegate_noop!(State: ignore WpViewporter);
delegate_noop!(State: ignore WpViewport);
delegate_noop!(State: ignore WpFractionalScaleManagerV1);
delegate_noop!(State: ignore ZwpPointerGesturesV1);
delegate_noop!(State: ignore ZwpTextInputManagerV3);
delegate_noop!(State: ignore WlDataDeviceManager);

impl Dispatch<ZwpTextInputV3, ()> for State {
    fn event(s: &mut Self, _: &ZwpTextInputV3, event: zwp_text_input_v3::Event, _: &(), _: &Connection, _: &QueueHandle<Self>) {
        match event {
            zwp_text_input_v3::Event::Enter { .. } => {
                s.ime_entered = true;
                s.ime_enabled = false;
                s.ime_told = None;
            }
            zwp_text_input_v3::Event::Leave { .. } => {
                s.ime_entered = false;
                s.ime_enabled = false;
                s.ime_told = None;
            }
            zwp_text_input_v3::Event::PreeditString { text, cursor_begin, cursor_end } => {
                let cursor = (cursor_begin >= 0 && cursor_end >= 0).then_some((cursor_begin as usize, cursor_end as usize));
                s.ime.preedit = text.filter(|t| !t.is_empty()).map(|t| (t, cursor));
            }
            zwp_text_input_v3::Event::CommitString { text } => s.ime.commit = text.unwrap_or_default(),
            zwp_text_input_v3::Event::DeleteSurroundingText { before_length, after_length } => s.ime.delete = (before_length, after_length),
            zwp_text_input_v3::Event::Done { .. } => {
                let p = std::mem::take(&mut s.ime);
                s.text.push(TextEvent::Ime { delete: p.delete, commit: p.commit, preedit: p.preedit });
                // What it was told may be out of date now; tell it again.
                s.ime_told = None;
            }
            _ => {}
        }
    }
}

impl Dispatch<WlDataDevice, ()> for State {
    fn event(s: &mut Self, _: &WlDataDevice, event: wl_data_device::Event, _: &(), _: &Connection, _: &QueueHandle<Self>) {
        match event {
            wl_data_device::Event::DataOffer { id } => s.offers.push((id, Vec::new())),
            wl_data_device::Event::Selection { id } => {
                if let Some((old, _)) = s.selection.take() {
                    old.destroy();
                }
                if let Some(offer) = id {
                    let mimes = s.offers.iter().position(|o| o.0 == offer).map(|i| s.offers.remove(i).1).unwrap_or_default();
                    s.selection = Some((offer, mimes));
                }
            }
            _ => {}
        }
    }

    event_created_child!(State, WlDataDevice, [
        wl_data_device::EVT_DATA_OFFER_OPCODE => (WlDataOffer, ()),
    ]);
}

impl Dispatch<WlDataOffer, ()> for State {
    fn event(s: &mut Self, offer: &WlDataOffer, event: wl_data_offer::Event, _: &(), _: &Connection, _: &QueueHandle<Self>) {
        if let wl_data_offer::Event::Offer { mime_type } = event {
            if let Some(o) = s.offers.iter_mut().find(|o| o.0 == *offer) {
                o.1.push(mime_type);
            } else if let Some(sel) = s.selection.as_mut().filter(|sel| sel.0 == *offer) {
                sel.1.push(mime_type);
            }
        }
    }
}

impl Dispatch<WpFractionalScaleV1, ()> for State {
    fn event(s: &mut Self, _: &WpFractionalScaleV1, event: wp_fractional_scale_v1::Event, _: &(), _: &Connection, _: &QueueHandle<Self>) {
        if let wp_fractional_scale_v1::Event::PreferredScale { scale } = event {
            let scale = scale as f64 / 120.0;
            if scale != s.scale {
                s.scale = scale;
                s.rescaled = true;
            }
        }
    }
}

impl Dispatch<WlSurface, ()> for State {
    fn event(s: &mut Self, _: &WlSurface, event: wl_surface::Event, _: &(), _: &Connection, _: &QueueHandle<Self>) {
        if let wl_surface::Event::Enter { output } = event
            && let Some((_, mhz)) = s.outputs.iter().find(|(o, _)| *o == output)
        {
            s.refresh_mhz = *mhz;
        }
    }
}

impl Dispatch<WlOutput, ()> for State {
    fn event(s: &mut Self, output: &WlOutput, event: wl_output::Event, _: &(), _: &Connection, _: &QueueHandle<Self>) {
        if let wl_output::Event::Mode { flags: WEnum::Value(flags), refresh, .. } = event
            && flags.contains(wl_output::Mode::Current)
            && let Some(o) = s.outputs.iter_mut().find(|(o, _)| o == output)
        {
            o.1 = refresh;
            if s.refresh_mhz == 0 {
                s.refresh_mhz = refresh;
            }
        }
    }
}

impl Dispatch<XdgWmBase, ()> for State {
    fn event(_: &mut Self, wm: &XdgWmBase, event: xdg_wm_base::Event, _: &(), _: &Connection, _: &QueueHandle<Self>) {
        if let xdg_wm_base::Event::Ping { serial } = event {
            wm.pong(serial);
        }
    }
}

impl Dispatch<XdgSurface, ()> for State {
    fn event(s: &mut Self, xs: &XdgSurface, event: xdg_surface::Event, _: &(), _: &Connection, _: &QueueHandle<Self>) {
        if let xdg_surface::Event::Configure { serial } = event {
            xs.ack_configure(serial);
            s.configured = true;
        }
    }
}

impl Dispatch<XdgToplevel, ()> for State {
    fn event(s: &mut Self, _: &XdgToplevel, event: xdg_toplevel::Event, _: &(), _: &Connection, _: &QueueHandle<Self>) {
        match event {
            xdg_toplevel::Event::Configure { width, height, .. } if width > 0 && height > 0 => {
                let size = (width as u32, height as u32);
                if size != s.size {
                    s.size = size;
                    s.resized = true;
                }
            }
            xdg_toplevel::Event::Close => s.closed = true,
            _ => {}
        }
    }
}

impl Dispatch<WlSeat, ()> for State {
    fn event(s: &mut Self, seat: &WlSeat, event: wl_seat::Event, _: &(), _: &Connection, qh: &QueueHandle<Self>) {
        if let wl_seat::Event::Capabilities { capabilities: WEnum::Value(caps) } = event {
            // Devices come and go (a keyboard unplugged, a virtual one
            // closed): drop what's gone, so what comes back is taken anew.
            if !caps.contains(wl_seat::Capability::Keyboard)
                && let Some(k) = s.keyboard.take()
            {
                if k.version() >= 3 {
                    k.release();
                }
                if let Some(keys) = &mut s.keys {
                    keys.held = None;
                }
            }
            if !caps.contains(wl_seat::Capability::Pointer)
                && let Some(p) = s.pointer.take()
            {
                if p.version() >= 3 {
                    p.release();
                }
                s.pinch = None;
            }
            if !caps.contains(wl_seat::Capability::Touch)
                && let Some(t) = s.touch.take()
                && t.version() >= 3
            {
                t.release();
            }
            if caps.contains(wl_seat::Capability::Pointer) && s.pointer.is_none() {
                let pointer = seat.get_pointer(qh, ());
                if let Some(g) = &s.gestures {
                    s.pinch = Some(g.get_pinch_gesture(&pointer, qh, ()));
                }
                s.pointer = Some(pointer);
            }
            if caps.contains(wl_seat::Capability::Keyboard) && s.keyboard.is_none() {
                s.keyboard = Some(seat.get_keyboard(qh, ()));
            }
            if caps.contains(wl_seat::Capability::Keyboard) && s.keys.is_none() {
                s.keys = Some(Keys {
                    context: xkb::Context::new(xkb::CONTEXT_NO_FLAGS),
                    state: None,
                    keymap: None,
                    compose: None,
                    repeat: (25, 600),
                    held: None,
                    down: Vec::new(),
                    ctrl: false,
                });
            }
            // Text input whatever the devices: a touch screen's on-screen
            // keyboard is an input method, with no keyboard on the seat.
            if s.text_input.is_none()
                && let Some(m) = &s.text_inputs
            {
                s.text_input = Some(m.get_text_input(seat, qh, ()));
            }
            if s.data_device.is_none()
                && let Some(m) = &s.data_manager
            {
                s.data_device = Some(m.get_data_device(seat, qh, ()));
            }
            if caps.contains(wl_seat::Capability::Touch) && s.touch.is_none() {
                s.touch = Some(seat.get_touch(qh, ()));
            }
        }
    }
}

impl Dispatch<WlPointer, ()> for State {
    fn event(s: &mut Self, pointer: &WlPointer, event: wl_pointer::Event, _: &(), _: &Connection, _: &QueueHandle<Self>) {
        if let wl_pointer::Event::Enter { serial, .. } = event
            && s.hide_cursor
        {
            pointer.set_cursor(serial, None, 0, 0);
        }
        match event {
            wl_pointer::Event::Enter { surface_x, surface_y, .. } | wl_pointer::Event::Motion { surface_x, surface_y, .. } => {
                s.pointer_inside = true;
                s.pointer_events += 1;
                s.input.push(Input::PointerMove { x: surface_x, y: surface_y })
            }
            wl_pointer::Event::Leave { .. } => s.pointer_inside = false,
            wl_pointer::Event::Button { button, state, .. } => {
                s.input.push(Input::Button { button, pressed: state == WEnum::Value(wl_pointer::ButtonState::Pressed) })
            }
            wl_pointer::Event::AxisSource { axis_source: WEnum::Value(source) } => s.axis_source = Some(source),
            wl_pointer::Event::AxisValue120 { axis: WEnum::Value(wl_pointer::Axis::VerticalScroll), value120 } => {
                s.scroll_discrete = true;
                s.input.push(Input::Scroll { dy: value120 as f64 / 120.0 });
            }
            wl_pointer::Event::Axis { axis: WEnum::Value(axis), value, .. } => {
                let smooth = matches!(s.axis_source, Some(wl_pointer::AxisSource::Finger | wl_pointer::AxisSource::Continuous));
                if smooth {
                    // Fingers on a touchpad: the content moves against the
                    // scroll (natural scrolling is already applied).
                    let i = if axis == wl_pointer::Axis::HorizontalScroll { 0 } else { 1 };
                    s.pan[i] -= value;
                } else if axis == wl_pointer::Axis::VerticalScroll && !s.scroll_discrete {
                    // A wheel without discrete steps: 15 units a step.
                    s.input.push(Input::Scroll { dy: value / 15.0 });
                }
            }
            wl_pointer::Event::Frame => {
                if s.pan != [0.0, 0.0] {
                    let [dx, dy] = s.pan;
                    s.input.push(if s.alt { Input::Tilt { dx, dy } } else { Input::Pan { dx, dy } });
                    s.pan = [0.0, 0.0];
                }
                s.scroll_discrete = false;
                s.axis_source = None;
            }
            _ => {}
        }
    }
}

/// The locale compose sequences are for.
fn locale() -> std::ffi::OsString {
    ["LC_ALL", "LC_CTYPE", "LANG"].iter().filter_map(std::env::var_os).find(|v| !v.is_empty()).unwrap_or_else(|| "C".into())
}

impl Dispatch<WlKeyboard, ()> for State {
    fn event(s: &mut Self, _: &WlKeyboard, event: wl_keyboard::Event, _: &(), _: &Connection, _: &QueueHandle<Self>) {
        match event {
            wl_keyboard::Event::Keymap { format: WEnum::Value(wl_keyboard::KeymapFormat::XkbV1), fd, size } => {
                if let Some(k) = &mut s.keys {
                    // SAFETY: the compositor's keymap, mapped privately.
                    let keymap = unsafe { xkb::Keymap::new_from_fd(&k.context, fd, size as usize, xkb::KEYMAP_FORMAT_TEXT_V1, xkb::KEYMAP_COMPILE_NO_FLAGS) };
                    if let Ok(Some(keymap)) = keymap {
                        k.state = Some(xkb::State::new(&keymap));
                        k.keymap = Some(keymap);
                    }
                    k.compose = xkb::compose::Table::new_from_locale(&k.context, &locale(), xkb::compose::COMPILE_NO_FLAGS)
                        .ok()
                        .map(|t| xkb::compose::State::new(&t, xkb::compose::STATE_NO_FLAGS));
                }
            }
            wl_keyboard::Event::RepeatInfo { rate, delay } => {
                if let Some(k) = &mut s.keys {
                    k.repeat = (rate, delay);
                }
            }
            wl_keyboard::Event::Leave { .. } => {
                if let Some(k) = &mut s.keys {
                    k.held = None;
                    s.input.extend(k.down.drain(..).map(|key| Input::Key { key, pressed: false }));
                }
            }
            wl_keyboard::Event::Key { key, state, .. } => {
                let pressed = state == WEnum::Value(wl_keyboard::KeyState::Pressed);
                s.input.push(Input::Key { key, pressed });
                let Some(k) = &mut s.keys else { return };
                k.down.retain(|&d| d != key);
                if pressed {
                    k.down.push(key);
                }
                if !pressed {
                    if k.held.as_ref().is_some_and(|h| h.0 == key) {
                        k.held = None;
                    }
                    return;
                }
                let Some(st) = &k.state else { return };
                let code = xkb::Keycode::new(key + 8);
                let sym = st.key_get_one_sym(code);
                // Through compose (dead keys and sequences), else the key's.
                let mut text = Some(st.key_get_utf8(code));
                if let Some(c) = &mut k.compose
                    && c.feed(sym) == xkb::compose::FeedResult::Accepted
                {
                    text = match c.status() {
                        xkb::compose::Status::Composing => None,
                        xkb::compose::Status::Composed => {
                            let t = c.utf8();
                            c.reset();
                            t
                        }
                        xkb::compose::Status::Cancelled => {
                            c.reset();
                            None
                        }
                        xkb::compose::Status::Nothing => text,
                    };
                }
                let text = text.filter(|t| !t.is_empty() && !t.chars().any(char::is_control) && !k.ctrl);
                if let Some(t) = &text {
                    s.text.push(TextEvent::Commit(t.clone()));
                }
                let repeats = k.keymap.as_ref().is_some_and(|m| m.key_repeats(code));
                k.held = repeats.then(|| (key, Instant::now() + Duration::from_millis(k.repeat.1.max(0) as u64), text));
            }
            wl_keyboard::Event::Modifiers { mods_depressed, mods_latched, mods_locked, group, .. } => {
                // Mod1 is Alt in every keymap that matters.
                s.alt = mods_depressed & 0x8 != 0;
                let Some(k) = &mut s.keys else { return };
                let Some(st) = &mut k.state else { return };
                st.update_mask(mods_depressed, mods_latched, mods_locked, 0, 0, group);
                let on = |name: &str| st.mod_name_is_active(name, xkb::STATE_MODS_EFFECTIVE);
                let (ctrl, shift, alt, logo) = (on(xkb::MOD_NAME_CTRL), on(xkb::MOD_NAME_SHIFT), on(xkb::MOD_NAME_ALT), on(xkb::MOD_NAME_LOGO));
                k.ctrl = ctrl;
                s.input.push(Input::Modifiers { ctrl, shift, alt, logo });
            }
            _ => {}
        }
    }
}

impl Dispatch<WlTouch, ()> for State {
    fn event(s: &mut Self, _: &WlTouch, event: wl_touch::Event, _: &(), _: &Connection, _: &QueueHandle<Self>) {
        match event {
            wl_touch::Event::Down { id, x, y, .. } => s.input.push(Input::TouchDown { id, x, y }),
            wl_touch::Event::Motion { id, x, y, .. } => s.input.push(Input::TouchMove { id, x, y }),
            wl_touch::Event::Up { id, .. } => s.input.push(Input::TouchUp { id }),
            wl_touch::Event::Cancel => s.input.push(Input::TouchCancel),
            _ => {}
        }
    }
}

impl Dispatch<ZwpPointerGesturePinchV1, ()> for State {
    fn event(s: &mut Self, _: &ZwpPointerGesturePinchV1, event: zwp_pointer_gesture_pinch_v1::Event, _: &(), _: &Connection, _: &QueueHandle<Self>) {
        match event {
            zwp_pointer_gesture_pinch_v1::Event::Begin { .. } => s.pinch_scale = 1.0,
            zwp_pointer_gesture_pinch_v1::Event::Update { dx, dy, scale, rotation, .. } => {
                // The fingers' middle moves the content with it.
                if dx != 0.0 || dy != 0.0 {
                    s.input.push(Input::Pan { dx, dy });
                }
                let step = if s.pinch_scale > 0.0 { scale / s.pinch_scale } else { 1.0 };
                s.pinch_scale = scale;
                s.input.push(Input::Pinch { scale: step, rotation: rotation.to_radians() });
            }
            _ => {}
        }
    }
}
