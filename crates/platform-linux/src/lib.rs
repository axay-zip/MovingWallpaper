//! What the app needs from a Wayland desktop with `layer-shell`, such as
//! Hyprland and Sway. Rules are kept out of the system calls and build
//! everywhere, so they are tested on any computer.

pub mod heads;
pub mod place;
pub mod region;
pub mod startup;
pub mod windows;

#[cfg(target_os = "linux")]
pub mod bus;
#[cfg(target_os = "linux")]
mod desktop;
#[cfg(target_os = "linux")]
pub mod ending;
#[cfg(target_os = "linux")]
mod frames;
#[cfg(target_os = "linux")]
pub mod gif;
#[cfg(target_os = "linux")]
mod gl;
#[cfg(target_os = "linux")]
pub mod probe;
#[cfg(target_os = "linux")]
pub mod scene;
#[cfg(target_os = "linux")]
pub mod still;
#[cfg(target_os = "linux")]
pub mod tray;
#[cfg(target_os = "linux")]
pub mod video;
#[cfg(target_os = "linux")]
pub mod waker;
#[cfg(target_os = "linux")]
pub mod watcher;
#[cfg(target_os = "linux")]
pub mod wayland;

use engine::pause::Area;

/// Waits until one of these is readable or the time is over, and tells which.
#[cfg(target_os = "linux")]
pub fn wait(fds: &[std::os::fd::BorrowedFd], time: Option<std::time::Duration>) -> Vec<bool> {
    use rustix::event::{PollFd, PollFlags, Timespec, poll};
    let time = time.map(|t| Timespec {
        tv_sec: t.as_secs() as i64,
        tv_nsec: t.subsec_nanos().into(),
    });
    let watched = fds
        .iter()
        .map(|fd| PollFd::from_borrowed_fd(*fd, PollFlags::IN));
    let mut watched: Vec<_> = watched.collect();
    // Interrupted by a signal: whoever waits looks around and waits again.
    let _ = poll(&mut watched, time.as_ref());
    watched.iter().map(|fd| !fd.revents().is_empty()).collect()
}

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
