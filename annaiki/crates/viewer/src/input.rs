//! Input, as both platforms' windows report it: positions and distances in
//! logical (surface) pixels, buttons and keys in Linux evdev codes.

#[derive(Clone, Copy, Debug)]
// Macs have no touch screens.
#[cfg_attr(target_os = "macos", allow(dead_code))]
pub enum Input {
    PointerMove { x: f64, y: f64 },
    /// Linux evdev button code.
    Button { button: u32, pressed: bool },
    /// A mouse wheel, in steps (positive = towards the user).
    Scroll { dy: f64 },
    /// A touchpad's (or smooth mouse's) two-finger scroll: how far the
    /// content under the fingers moves, the platform's scroll direction
    /// setting already applied.
    Pan { dx: f64, dy: f64 },
    /// The same with the tilt modifier (Option, Alt) held: up and down tilt
    /// the view, across turns it.
    Tilt { dx: f64, dy: f64 },
    /// A touchpad pinch: the scale since the last report, and its turn in
    /// radians, clockwise.
    Pinch { scale: f64, rotation: f64 },
    /// Linux evdev key code.
    Key { key: u32, pressed: bool },
    TouchDown { id: i32, x: f64, y: f64 },
    TouchMove { id: i32, x: f64, y: f64 },
    TouchUp { id: i32 },
    /// Every touch ended without a decision (the compositor took them).
    TouchCancel,
    /// Which modifiers are held, whenever that changes.
    Modifiers { ctrl: bool, shift: bool, alt: bool, logo: bool },
}

/// Text, as the platform's keyboard and input methods give it: apart from
/// [`Input`], as it carries strings.
#[derive(Clone, Debug)]
pub enum TextEvent {
    /// Characters typed, a key or a repeat's worth.
    Commit(String),
    /// An input method's change, as a whole (text-input-v3's `done`,
    /// AppKit's marked text): bytes to delete around the cursor (before,
    /// after), text to commit, then what's being composed, if anything,
    /// and its cursor within it (bytes).
    Ime { delete: (u32, u32), commit: String, preedit: Option<(String, Option<(usize, usize)>)> },
    /// The clipboard's text, asked for by a paste.
    Paste(String),
}

/// What a focused text field tells the platform, so an input method can
/// place its candidates by the cursor and read around it.
#[derive(Clone, Debug, PartialEq)]
pub struct TextField {
    /// The cursor's rectangle, logical px: x, y, width, height.
    pub cursor: [f32; 4],
    pub text: String,
    /// Bytes.
    pub caret: usize,
    pub anchor: usize,
}
