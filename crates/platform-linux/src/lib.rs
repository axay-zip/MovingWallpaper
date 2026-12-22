//! What the app needs from a Wayland desktop with `layer-shell`, such as
//! Hyprland and Sway. Rules are kept out of the system calls and build
//! everywhere, so they are tested on any computer.

pub mod heads;
pub mod place;
pub mod region;
pub mod windows;

#[cfg(target_os = "linux")]
mod bus;
#[cfg(target_os = "linux")]
mod desktop;
#[cfg(target_os = "linux")]
mod frames;
#[cfg(target_os = "linux")]
pub mod gif;
#[cfg(target_os = "linux")]
mod gl;
#[cfg(target_os = "linux")]
pub mod scene;
#[cfg(target_os = "linux")]
pub mod video;
#[cfg(target_os = "linux")]
pub mod waker;
#[cfg(target_os = "linux")]
pub mod watcher;
#[cfg(target_os = "linux")]
pub mod wayland;

use engine::pause::Area;

/// The same news a session gives on the other systems.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum VideoEvent {
    /// The first picture is on a display. Comes once.
    FirstFrame,
    /// Playback has ended for good, with a plain sentence. Nothing follows.
    Failed(String),
}

/// The displays a session draws to, by id.
#[derive(Debug, Clone, Default, PartialEq)]
pub struct Targets {
    pub displays: Vec<String>,
    /// The whole area one picture is spread over, when it is.
    pub span: Option<Area>,
}
