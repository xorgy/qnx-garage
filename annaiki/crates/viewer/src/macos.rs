//! A macOS window on AppKit, for the same frame loop the Wayland window
//! drives. Events are drained from the application's queue when the loop
//! asks, without blocking, as SDL does: the loop keeps sampling input as late
//! as it likes, and a poll costs microseconds. (winit's pump, on macOS, runs
//! the whole application loop each time and takes about a frame.) Vulkan
//! draws to the view's CAMetalLayer through MoltenVK.
//!
//! Trackpad gestures map as Maps' do: two fingers pan (with Option held,
//! tilt and turn), pinching zooms, twisting turns, a two-finger double tap
//! zooms in. A mouse wheel zooms.
//!
//! Text goes through AppKit's text input system while a field has focus:
//! the view is an `NSTextInputClient`, so keyboard layouts, dead keys and
//! input methods (marked text, candidates by the caret) work as in any Mac
//! app. Paste reads the general pasteboard.

pub use crate::input::Input;
use crate::input::{TextEvent, TextField};
use ash::vk;
use objc2::rc::{Retained, autoreleasepool};
use objc2::runtime::{AnyObject, NSObjectProtocol, Sel};
use objc2::{DefinedClass, MainThreadMarker, MainThreadOnly, define_class, msg_send};
use objc2_app_kit::{
    NSApplication, NSApplicationActivationPolicy, NSBackingStoreType, NSCursor, NSEvent, NSEventMask, NSEventModifierFlags,
    NSEventType, NSPasteboard, NSPasteboardTypeString, NSResponder, NSTextInputClient, NSView, NSWindow, NSWindowStyleMask,
};
use objc2_foundation::{
    NSArray, NSAttributedString, NSAttributedStringKey, NSDate, NSDefaultRunLoopMode, NSNotFound, NSObject, NSPoint, NSRange,
    NSRect, NSSize, NSString, NSUInteger,
};
use objc2_quartz_core::CAMetalLayer;
use std::cell::RefCell;
use std::sync::Arc;

#[derive(Default)]
struct ViewState {
    /// What the text system sent since last taken.
    text: RefCell<Vec<TextEvent>>,
    /// What an input method is composing.
    marked: RefCell<String>,
    /// The focused field, in the view's logical px, y down.
    field: RefCell<Option<TextField>>,
}

/// A text, as AppKit hands it: a string, or an attributed one.
fn string_of(obj: &AnyObject) -> String {
    if let Some(a) = obj.downcast_ref::<NSAttributedString>() {
        a.string().to_string()
    } else if let Some(s) = obj.downcast_ref::<NSString>() {
        s.to_string()
    } else {
        String::new()
    }
}

/// The byte offset in `s` of UTF-16 offset `u`.
fn byte_at(s: &str, u: usize) -> usize {
    let mut n = 0;
    for (i, c) in s.char_indices() {
        if n >= u {
            return i;
        }
        n += c.len_utf16();
    }
    s.len()
}

define_class!(
    // SAFETY: NSView has no subclassing requirements; nothing implements
    // Drop.
    #[unsafe(super(NSView, NSResponder, NSObject))]
    #[thread_kind = MainThreadOnly]
    #[name = "AnnaikiView"]
    #[ivars = ViewState]
    struct TextView;

    impl TextView {
        #[unsafe(method(acceptsFirstResponder))]
        fn accepts_first_responder(&self) -> bool {
            true
        }
    }

    unsafe impl NSObjectProtocol for TextView {}

    unsafe impl NSTextInputClient for TextView {
        #[unsafe(method(insertText:replacementRange:))]
        fn insert_text(&self, string: &AnyObject, _replacement: NSRange) {
            let text = string_of(string);
            let mut marked = self.ivars().marked.borrow_mut();
            let mut out = self.ivars().text.borrow_mut();
            if marked.is_empty() {
                out.push(TextEvent::Commit(text));
            } else {
                out.push(TextEvent::Ime { delete: (0, 0), commit: text, preedit: None });
                marked.clear();
            }
        }

        #[unsafe(method(doCommandBySelector:))]
        fn do_command(&self, _selector: Sel) {
            // Editing keys come as keys; nothing to do, and no beep.
        }

        #[unsafe(method(setMarkedText:selectedRange:replacementRange:))]
        fn set_marked_text(&self, string: &AnyObject, selected: NSRange, _replacement: NSRange) {
            let text = string_of(string);
            let (a, b) = (byte_at(&text, selected.location), byte_at(&text, selected.location + selected.length));
            let preedit = (!text.is_empty()).then(|| (text.clone(), Some((a, b))));
            self.ivars().text.borrow_mut().push(TextEvent::Ime { delete: (0, 0), commit: String::new(), preedit });
            *self.ivars().marked.borrow_mut() = text;
        }

        #[unsafe(method(unmarkText))]
        fn unmark_text(&self) {
            let marked = std::mem::take(&mut *self.ivars().marked.borrow_mut());
            if !marked.is_empty() {
                self.ivars().text.borrow_mut().push(TextEvent::Ime { delete: (0, 0), commit: marked, preedit: None });
            }
        }

        #[unsafe(method(selectedRange))]
        fn selected_range(&self) -> NSRange {
            let field = self.ivars().field.borrow();
            let caret = field.as_ref().map_or(0, |f| f.text[..f.caret.min(f.text.len())].encode_utf16().count());
            NSRange::new(caret, 0)
        }

        #[unsafe(method(markedRange))]
        fn marked_range(&self) -> NSRange {
            let marked = self.ivars().marked.borrow();
            if marked.is_empty() {
                return NSRange::new(NSNotFound as NSUInteger, 0);
            }
            let field = self.ivars().field.borrow();
            let caret = field.as_ref().map_or(0, |f| f.text[..f.caret.min(f.text.len())].encode_utf16().count());
            NSRange::new(caret, marked.encode_utf16().count())
        }

        #[unsafe(method(hasMarkedText))]
        fn has_marked_text(&self) -> bool {
            !self.ivars().marked.borrow().is_empty()
        }

        #[unsafe(method_id(attributedSubstringForProposedRange:actualRange:))]
        fn attributed_substring(&self, _range: NSRange, _actual: *mut NSRange) -> Option<Retained<NSAttributedString>> {
            None
        }

        #[unsafe(method_id(validAttributesForMarkedText))]
        fn valid_attributes(&self) -> Retained<NSArray<NSAttributedStringKey>> {
            NSArray::new()
        }

        #[unsafe(method(firstRectForCharacterRange:actualRange:))]
        fn first_rect(&self, _range: NSRange, _actual: *mut NSRange) -> NSRect {
            // The caret, in screen coordinates (y up), for the candidates.
            let field = self.ivars().field.borrow();
            let Some(f) = field.as_ref() else { return NSRect::ZERO };
            let h = self.frame().size.height;
            let local = NSRect::new(NSPoint::new(f.cursor[0] as f64, h - (f.cursor[1] + f.cursor[3]) as f64), NSSize::new(f.cursor[2] as f64, f.cursor[3] as f64));
            let in_window = self.convertRect_toView(local, None);
            self.window().map_or(in_window, |w| w.convertRectToScreen(in_window))
        }

        #[unsafe(method(characterIndexForPoint:))]
        fn character_index(&self, _point: NSPoint) -> NSUInteger {
            NSNotFound as NSUInteger
        }
    }
);

impl TextView {
    fn new(mtm: MainThreadMarker, frame: NSRect) -> Retained<Self> {
        let this = Self::alloc(mtm).set_ivars(ViewState::default());
        // SAFETY: NSView's designated initializer.
        unsafe { msg_send![super(this), initWithFrame: frame] }
    }
}

#[derive(Default)]
pub struct State {
    pub input: Vec<Input>,
    pub closed: bool,
    pub resized: bool,
    pub rescaled: bool,
    /// Logical size (points).
    pub size: (u32, u32),
    pub pointer_inside: bool,
    pub pointer_events: u64,
    scale: f64,
    alt: bool,
    command: bool,
    /// Keys down, let go when the window stops being the key window.
    down: Vec<u32>,
    /// Text typed, composed or pasted, since last taken.
    pub text: Vec<TextEvent>,
}

pub struct Window {
    mtm: MainThreadMarker,
    app: Retained<NSApplication>,
    window: Retained<NSWindow>,
    view: Retained<TextView>,
    layer: Retained<CAMetalLayer>,
    pub state: State,
}

/// The Linux evdev code for a Mac virtual key code, as the rest of the
/// viewer names keys.
fn evdev(code: u16) -> Option<u32> {
    Some(match code {
        0x35 => 1,   // Escape
        0x12 => 2,   // 1
        0x13 => 3,   // 2
        0x14 => 4,   // 3
        0x15 => 5,   // 4
        0x17 => 6,   // 5
        0x16 => 7,   // 6
        0x1A => 8,   // 7
        0x1C => 9,   // 8
        0x19 => 10,  // 9
        0x1D => 11,  // 0
        0x1B => 12,  // -
        0x18 => 13,  // =
        0x0C => 16,  // Q
        0x0D => 17,  // W
        0x0E => 18,  // E
        0x0F => 19,  // R
        0x11 => 20,  // T
        0x10 => 21,  // Y
        0x20 => 22,  // U
        0x22 => 23,  // I
        0x1F => 24,  // O
        0x23 => 25,  // P
        0x00 => 30,  // A
        0x01 => 31,  // S
        0x02 => 32,  // D
        0x03 => 33,  // F
        0x05 => 34,  // G
        0x04 => 35,  // H
        0x26 => 36,  // J
        0x28 => 37,  // K
        0x25 => 38,  // L
        0x06 => 44,  // Z
        0x07 => 45,  // X
        0x08 => 46,  // C
        0x09 => 47,  // V
        0x0B => 48,  // B
        0x2D => 49,  // N
        0x2E => 50,  // M
        0x31 => 57,  // Space
        0x7E => 103, // Up
        0x7B => 105, // Left
        0x7C => 106, // Right
        0x7D => 108, // Down
        _ => return None,
    })
}

impl Window {
    pub fn open(title: &str, size: (u32, u32), hide_cursor: bool) -> Self {
        let mtm = MainThreadMarker::new().expect("the window opens on the main thread");
        let app = NSApplication::sharedApplication(mtm);
        app.setActivationPolicy(NSApplicationActivationPolicy::Regular);
        // Once, before events are taken from the queue.
        app.finishLaunching();
        let rect = NSRect::new(NSPoint::new(0.0, 0.0), NSSize::new(size.0 as f64, size.1 as f64));
        let style = NSWindowStyleMask::Titled
            | NSWindowStyleMask::Closable
            | NSWindowStyleMask::Miniaturizable
            | NSWindowStyleMask::Resizable;
        // SAFETY: a plain titled window on the main thread.
        let window = unsafe {
            NSWindow::initWithContentRect_styleMask_backing_defer(NSWindow::alloc(mtm), rect, style, NSBackingStoreType::Buffered, false)
        };
        // SAFETY: kept by `Window`; closing hides it rather than freeing it.
        unsafe { window.setReleasedWhenClosed(false) };
        window.setTitle(&NSString::from_str(title));
        window.setAcceptsMouseMovedEvents(true);
        window.center();
        // The content view: ours, so text input reaches it.
        let view = TextView::new(mtm, rect);
        window.setContentView(Some(&view));
        window.makeFirstResponder(Some(&view));
        let layer = CAMetalLayer::new();
        view.setWantsLayer(true);
        view.setLayer(Some(&layer));
        let scale = window.backingScaleFactor();
        layer.setContentsScale(scale);
        window.makeKeyAndOrderFront(None);
        #[allow(deprecated)]
        app.activateIgnoringOtherApps(true);
        if hide_cursor {
            NSCursor::hide();
        }
        let mut w = Window { mtm, app, window, view, layer, state: State { size, scale, ..Default::default() } };
        w.poll();
        w.state.resized = false;
        w.state.rescaled = false;
        w
    }

    /// Take events from the queue, waiting until `until` for the first.
    fn drain(&mut self, until: Retained<NSDate>) {
        let mut until = until;
        loop {
            let event = autoreleasepool(|_| {
                // SAFETY: on the main thread, in the default mode.
                unsafe {
                    self.app.nextEventMatchingMask_untilDate_inMode_dequeue(NSEventMask::Any, Some(&until), NSDefaultRunLoopMode, true)
                }
            });
            let Some(event) = event else { break };
            if self.handle(&event) {
                self.app.sendEvent(&event);
            }
            until = NSDate::distantPast();
        }
        self.observe();
    }

    /// Note a new size, scale or closing.
    fn observe(&mut self) {
        if !self.window.isVisible() {
            self.state.closed = true;
        }
        if !self.state.down.is_empty() && !self.window.isKeyWindow() {
            let s = &mut self.state;
            s.input.extend(s.down.drain(..).map(|key| Input::Key { key, pressed: false }));
        }
        let scale = self.window.backingScaleFactor();
        if scale != self.state.scale {
            self.state.scale = scale;
            self.layer.setContentsScale(scale);
            self.state.rescaled = true;
        }
        if let Some(view) = self.window.contentView() {
            let f = view.frame();
            let size = (f.size.width.round().max(1.0) as u32, f.size.height.round().max(1.0) as u32);
            if size != self.state.size {
                self.state.size = size;
                self.state.resized = true;
            }
        }
    }

    /// Turn an event into input; returns whether AppKit should see it too.
    fn handle(&mut self, event: &NSEvent) -> bool {
        let kind = event.r#type();
        let ours = event.window(self.mtm).is_some_and(|w| Retained::as_ptr(&w) == Retained::as_ptr(&self.window));
        let s = &mut self.state;
        // Where the pointer is, in the content view's points, y down.
        let p = event.locationInWindow();
        let (x, y) = (p.x, s.size.1 as f64 - p.y);
        match kind {
            NSEventType::MouseMoved | NSEventType::LeftMouseDragged | NSEventType::RightMouseDragged | NSEventType::OtherMouseDragged
                if ours =>
            {
                s.pointer_inside = x >= 0.0 && y >= 0.0 && x < s.size.0 as f64 && y < s.size.1 as f64;
                s.pointer_events += 1;
                s.input.push(Input::PointerMove { x, y });
            }
            NSEventType::LeftMouseDown
            | NSEventType::LeftMouseUp
            | NSEventType::RightMouseDown
            | NSEventType::RightMouseUp
            | NSEventType::OtherMouseDown
            | NSEventType::OtherMouseUp
                if ours =>
            {
                let pressed = matches!(kind, NSEventType::LeftMouseDown | NSEventType::RightMouseDown | NSEventType::OtherMouseDown);
                // Presses on the title bar are the window's to handle.
                if pressed && y < 0.0 {
                    return true;
                }
                // Control-click is a right click on a Mac.
                let control = event.modifierFlags().contains(NSEventModifierFlags::Control);
                let button = match kind {
                    NSEventType::LeftMouseDown | NSEventType::LeftMouseUp if !control => 0x110,
                    NSEventType::LeftMouseDown | NSEventType::LeftMouseUp | NSEventType::RightMouseDown | NSEventType::RightMouseUp => 0x111,
                    _ => 0x112,
                };
                s.input.push(Input::PointerMove { x, y });
                s.input.push(Input::Button { button, pressed });
            }
            NSEventType::ScrollWheel if ours => {
                let (dx, dy) = (event.scrollingDeltaX(), event.scrollingDeltaY());
                if event.hasPreciseScrollingDeltas() {
                    // A trackpad's or Magic Mouse's glide, momentum and all:
                    // the content moves with the fingers.
                    s.input.push(if s.alt { Input::Tilt { dx, dy } } else { Input::Pan { dx, dy } });
                } else if dy != 0.0 {
                    // A wheel's notches: zoom.
                    s.input.push(Input::Scroll { dy: -dy });
                }
            }
            NSEventType::Magnify if ours => {
                s.input.push(Input::Pinch { scale: (1.0 + event.magnification()).max(0.01), rotation: 0.0 });
            }
            // Degrees, counterclockwise.
            NSEventType::Rotate if ours => {
                s.input.push(Input::Pinch { scale: 1.0, rotation: -(event.rotation() as f64).to_radians() });
            }
            // A two-finger double tap: in a level.
            NSEventType::SmartMagnify if ours => s.input.push(Input::Scroll { dy: -2.0 }),
            NSEventType::FlagsChanged => {
                let flags = event.modifierFlags();
                s.alt = flags.contains(NSEventModifierFlags::Option);
                s.command = flags.contains(NSEventModifierFlags::Command);
                s.input.push(Input::Modifiers {
                    ctrl: flags.contains(NSEventModifierFlags::Control),
                    shift: flags.contains(NSEventModifierFlags::Shift),
                    alt: s.alt,
                    logo: s.command,
                });
            }
            NSEventType::KeyDown | NSEventType::KeyUp => {
                let pressed = kind == NSEventType::KeyDown;
                let code = event.keyCode();
                // Command-Q and Command-W close, as anywhere on a Mac (there's
                // no menu to do it).
                if s.command && pressed && matches!(code, 0x0C | 0x0D) {
                    s.closed = true;
                } else if let Some(key) = evdev(code) {
                    s.input.push(Input::Key { key, pressed });
                    s.down.retain(|&d| d != key);
                    if pressed {
                        s.down.push(key);
                    }
                }
                // Into a focused field: through the text system, for the
                // keyboard layout, dead keys and input methods.
                let focused = self.view.ivars().field.borrow().is_some();
                if pressed && focused && !s.command {
                    self.view.interpretKeyEvents(&NSArray::from_slice(&[event]));
                    s.text.append(&mut self.view.ivars().text.borrow_mut());
                }
                // Keys stop here: passed on, an unhandled one beeps.
                return false;
            }
            _ => {}
        }
        true
    }

    /// The focused text field (logical px), or none: for the text system's
    /// marked text and candidate window.
    pub fn set_text_field(&mut self, field: Option<&TextField>) {
        let had = self.view.ivars().field.borrow().is_some();
        *self.view.ivars().field.borrow_mut() = field.cloned();
        if had && field.is_none() && !self.view.ivars().marked.borrow().is_empty() {
            self.view.ivars().marked.borrow_mut().clear();
            if let Some(ctx) = self.view.inputContext() {
                ctx.discardMarkedText();
            }
        }
    }

    /// The pasteboard's text, as a [`TextEvent::Paste`].
    pub fn paste(&mut self) {
        let pb = NSPasteboard::generalPasteboard();
        // SAFETY: a string constant of AppKit's.
        if let Some(text) = pb.stringForType(unsafe { NSPasteboardTypeString }) {
            self.state.text.push(TextEvent::Paste(text.to_string()));
        }
    }

    /// AppKit repeats keys itself.
    pub fn repeating(&self) -> bool {
        false
    }

    /// Handle whatever events have arrived, without blocking.
    pub fn poll(&mut self) {
        self.drain(NSDate::distantPast());
    }

    /// Block until an event arrives, a [`Window::waker`] is called, or
    /// `timeout_ms` passes.
    pub fn wait(&mut self, timeout_ms: i32, _extra_fd: Option<i32>) {
        self.drain(NSDate::dateWithTimeIntervalSinceNow(timeout_ms.max(0) as f64 / 1000.0));
    }

    /// Something another thread can call to cut a [`Window::wait`] short:
    /// it posts an empty application event, which `postEvent` takes from any
    /// thread.
    pub fn waker(&self) -> Option<Arc<dyn Fn() + Send + Sync>> {
        let app = Retained::as_ptr(&self.app) as usize;
        Some(Arc::new(move || {
            autoreleasepool(|_| {
                // SAFETY: the application object lives as long as the
                // process; NSEvent's constructor and postEvent are safe off
                // the main thread.
                unsafe {
                    let event: *mut AnyObject = msg_send![
                        objc2::class!(NSEvent),
                        otherEventWithType: NSEventType::ApplicationDefined,
                        location: NSPoint::new(0.0, 0.0),
                        modifierFlags: NSEventModifierFlags::empty(),
                        timestamp: 0.0f64,
                        windowNumber: 0isize,
                        context: std::ptr::null_mut::<AnyObject>(),
                        subtype: 0i16,
                        data1: 0isize,
                        data2: 0isize
                    ];
                    if !event.is_null() {
                        let _: () = msg_send![app as *mut AnyObject, postEvent: event, atStart: false];
                    }
                }
            });
        }))
    }

    /// Buffer size in pixels.
    pub fn buffer_size(&self) -> (u32, u32) {
        let (w, h) = self.state.size;
        ((w as f64 * self.state.scale).round() as u32, (h as f64 * self.state.scale).round() as u32)
    }

    /// Buffer pixels per logical pixel.
    pub fn pixel_ratio(&self) -> f64 {
        self.state.scale
    }

    /// A new surface for a new swapchain, if the old one won't do: never,
    /// as a window's surface takes any size.
    pub fn renew_surface(&mut self) -> Option<vk::SurfaceKHR> {
        None
    }

    /// The refresh of the display the window is on, Hz, 0 if unknown.
    pub fn refresh_hz(&self) -> f64 {
        self.window.screen().map_or(0.0, |s| s.maximumFramesPerSecond() as f64)
    }

    /// Instance extensions a surface for this window needs.
    pub fn instance_extensions() -> &'static [&'static std::ffi::CStr] {
        &[ash::khr::surface::NAME, ash::ext::metal_surface::NAME]
    }

    /// A Vulkan surface on the window's Metal layer.
    pub fn create_surface(&mut self, entry: &ash::Entry, instance: &ash::Instance) -> vk::SurfaceKHR {
        let f = ash::ext::metal_surface::Instance::new(entry, instance);
        let info = vk::MetalSurfaceCreateInfoEXT::default().layer(Retained::as_ptr(&self.layer) as *const _);
        unsafe { f.create_metal_surface(&info, None) }.expect("create Metal surface")
    }
}
