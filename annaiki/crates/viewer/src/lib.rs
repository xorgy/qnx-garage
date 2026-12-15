//! The renderer and its interface: tiles, labels and the route drawn with
//! Vulkan; search, trip and guidance over them; navigation followed by the
//! vehicle's position. [`app::App`] is all of it but the window and GPU.

pub mod advice;
pub mod app;
pub mod appearance;
pub mod camera;
pub mod controls;
pub mod drive;
pub mod exits;
pub mod gps;
pub mod gpu;
pub mod headless;
pub mod input;
pub mod interface;
pub mod labels;
pub mod nav;
pub mod nmea;
pub mod panel;
pub mod receiver;
pub mod render;
pub mod signs;
pub mod speak;
pub mod style;
pub mod target;
pub mod tiles;
pub mod ui;
pub mod voice;
#[cfg(target_os = "macos")]
pub mod macos;
#[cfg(target_os = "qnx")]
pub mod qnx;
#[cfg(not(any(target_os = "macos", target_os = "qnx")))]
pub mod wayland;

pub use app::nav_framing;
