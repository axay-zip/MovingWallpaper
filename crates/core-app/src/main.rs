//! The background program: plays the wallpaper, owns the tray icon, and
//! serves the settings window. It starts quietly with the computer
//! (`--background`), or opens a window when the person starts it.
//! `--restore-background` puts the person's own background back and ends; the
//! uninstaller uses it.
//!
//! What the wallpaper does is decided in `controller`, the same on every
//! system; `win`, `mac` and `linux` carry it out.

#![windows_subsystem = "windows"]
// Elsewhere the taskbar and the smaller copies stay unused.
#[cfg_attr(not(windows), allow(dead_code))]
mod controller;
mod crash_guard;
#[cfg(target_os = "linux")]
mod linux;
mod logfile;
#[cfg(target_os = "macos")]
mod mac;
mod shared;
#[cfg(unix)]
mod unix;
#[cfg(windows)]
mod win;

fn main() {
    #[cfg(windows)]
    win::run();
    #[cfg(target_os = "macos")]
    mac::run();
    #[cfg(target_os = "linux")]
    linux::run();
}
