//! What the app needs from macOS. Conversions and rules are kept out of the
//! system calls and build everywhere, so they are tested on any computer.

pub mod geometry;
pub mod rules;

#[cfg(target_os = "macos")]
pub mod desktop;
#[cfg(target_os = "macos")]
pub mod displays;
#[cfg(target_os = "macos")]
pub mod video;
