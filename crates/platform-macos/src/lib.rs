//! What the app needs from macOS. Conversions and rules are kept out of the
//! system calls and build everywhere, so they are tested on any computer.

pub mod geometry;
pub mod rules;
pub mod watch;

#[cfg(target_os = "macos")]
pub use protocol::socket as channel;

#[cfg(target_os = "macos")]
pub mod app;
#[cfg(target_os = "macos")]
pub mod background;
#[cfg(target_os = "macos")]
pub mod desktop;
#[cfg(target_os = "macos")]
pub mod displays;
#[cfg(target_os = "macos")]
pub mod gif;
#[cfg(target_os = "macos")]
pub mod menu;
#[cfg(target_os = "macos")]
pub mod probe;
#[cfg(target_os = "macos")]
pub mod scene;
#[cfg(target_os = "macos")]
pub mod startup;
#[cfg(target_os = "macos")]
pub mod still;
#[cfg(target_os = "macos")]
pub mod theme;
#[cfg(target_os = "macos")]
pub mod timer;
#[cfg(target_os = "macos")]
pub mod video;
#[cfg(target_os = "macos")]
pub mod watcher;
