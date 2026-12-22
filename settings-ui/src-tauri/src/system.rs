//! What differs between the systems: the way to the core, and what the person
//! chose for their whole computer.

use std::path::{Path, PathBuf};
use std::time::Duration;

use protocol::link::{Client, PushReceiver};

/// Where the core is reached.
pub struct Core {
    #[cfg(windows)]
    pipe: String,
    /// The pipe must belong to this program.
    #[cfg(windows)]
    program: PathBuf,
    /// In a folder that only this person can reach.
    #[cfg(target_os = "macos")]
    socket: PathBuf,
}

#[cfg(windows)]
impl Core {
    pub fn find(identifier: &str, program_dir: &Path) -> Option<Core> {
        Some(Core {
            pipe: platform_windows::pipe::pipe_name(identifier).ok()?,
            program: program_dir.join("core-app.exe"),
        })
    }

    pub fn connect(&self, within: Duration) -> Option<(Client, PushReceiver)> {
        platform_windows::pipe::connect(&self.pipe, within, &self.program).ok()
    }
}

#[cfg(target_os = "macos")]
impl Core {
    pub fn find(identifier: &str, _program_dir: &Path) -> Option<Core> {
        Some(Core {
            socket: platform_macos::channel::channel_path(identifier).ok()?,
        })
    }

    pub fn connect(&self, within: Duration) -> Option<(Client, PushReceiver)> {
        platform_macos::channel::connect(&self.socket, within).ok()
    }
}

/// Whether the system's apps are dark.
#[cfg(windows)]
pub fn is_dark() -> bool {
    platform_windows::theme::apps_dark()
}

#[cfg(target_os = "macos")]
pub fn is_dark() -> bool {
    platform_macos::theme::dark()
}

/// Windows' text size (Settings > Accessibility > Text size), 1 for 100%.
#[cfg(windows)]
pub fn text_scale() -> f64 {
    use windows::Win32::System::Registry::{HKEY_CURRENT_USER, RRF_RT_REG_DWORD, RegGetValueW};
    use windows::core::w;
    let mut value = 100u32;
    let mut size = size_of::<u32>() as u32;
    let read = unsafe {
        RegGetValueW(
            HKEY_CURRENT_USER,
            w!(r"Software\Microsoft\Accessibility"),
            w!("TextScaleFactor"),
            RRF_RT_REG_DWORD,
            None,
            Some((&mut value as *mut u32).cast()),
            Some(&mut size),
        )
    };
    if read.is_ok() && (100..=225).contains(&value) {
        f64::from(value) / 100.0
    } else {
        1.0
    }
}

/// macOS has no text size for all apps.
#[cfg(target_os = "macos")]
pub fn text_scale() -> f64 {
    1.0
}
