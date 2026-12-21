//! The background program: plays the wallpaper, owns the tray icon, and
//! serves the settings window. It starts quietly with the computer
//! (`--background`), or opens a window when the person starts it.
//! `--restore-background` puts the person's own background back and ends; the
//! uninstaller uses it.
//!
//! What the wallpaper does is decided in `controller`, the same on every
//! system; `win` and `mac` carry it out.

#![windows_subsystem = "windows"]
// The macOS program does not use the shared parts yet.
#![cfg_attr(target_os = "macos", allow(dead_code))]

mod controller;
mod crash_guard;
mod logfile;
#[cfg(target_os = "macos")]
mod mac;
#[cfg(windows)]
mod win;

fn main() {
    #[cfg(windows)]
    win::run();
    #[cfg(target_os = "macos")]
    mac::run();
}
