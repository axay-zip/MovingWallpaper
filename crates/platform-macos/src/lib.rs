//! What the app needs from macOS. Conversions and rules are kept out of the
//! system calls and build everywhere, so they are tested on any computer.

pub mod geometry;

#[cfg(target_os = "macos")]
pub mod displays;
