//! What the app needs from a Wayland desktop with `layer-shell`, such as
//! Hyprland and Sway. Rules are kept out of the system calls and build
//! everywhere, so they are tested on any computer.

pub mod heads;

#[cfg(target_os = "linux")]
pub mod wayland;
