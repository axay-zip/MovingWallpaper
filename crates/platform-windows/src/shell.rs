//! Explorer as a process: is the taskbar there, tell me when Explorer ends,
//! and start it again when Windows does not.

use std::ffi::c_void;
use std::path::{Path, PathBuf};

use windows::Win32::Foundation::*;
use windows::Win32::System::Threading::*;
use windows::Win32::UI::WindowsAndMessaging::{FindWindowW, GetWindowThreadProcessId};
use windows::core::{HSTRING, PCWSTR, PWSTR, Result, w};

/// The taskbar window exists, so Explorer is running as the shell.
pub fn shell_present() -> bool {
    shell_pid().is_some()
}

/// The process id of the Explorer that owns the taskbar.
pub fn shell_pid() -> Option<u32> {
    let bar = unsafe { FindWindowW(w!("Shell_TrayWnd"), PCWSTR::null()) }.ok()?;
    let mut pid = 0;
    unsafe { GetWindowThreadProcessId(bar, Some(&mut pid)) };
    (pid != 0).then_some(pid)
}

/// `%WINDIR%\explorer.exe`, falling back to the usual folder.
pub fn explorer_path(windir: Option<&Path>) -> PathBuf {
    windir
        .filter(|p| !p.as_os_str().is_empty())
        .unwrap_or(Path::new(r"C:\Windows"))
        .join("explorer.exe")
}

/// Starts Explorer as its own process, outside any job this program is in
/// where Windows allows it, so it outlives this program.
pub fn start_explorer() -> Result<()> {
    let windir = std::env::var_os("WINDIR").map(PathBuf::from);
    let exe = HSTRING::from(explorer_path(windir.as_deref()).as_os_str());
    let startup = STARTUPINFOW {
        cb: size_of::<STARTUPINFOW>() as u32,
        ..Default::default()
    };
    let launch = |flags: PROCESS_CREATION_FLAGS| {
        let mut info = PROCESS_INFORMATION::default();
        unsafe {
            CreateProcessW(
                &exe,
                None::<PWSTR>,
                None,
                None,
                false,
                flags,
                None,
                PCWSTR::null(),
                &startup,
                &mut info,
            )
        }
        .map(|()| unsafe {
            let _ = CloseHandle(info.hThread);
            let _ = CloseHandle(info.hProcess);
        })
    };
    // A job that does not allow breaking away refuses the first try.
    launch(CREATE_BREAKAWAY_FROM_JOB).or_else(|_| launch(PROCESS_CREATION_FLAGS(0)))
}

type OnExit = Box<dyn Fn() + Send + Sync>;

/// Calls `on_exit` once, on a Windows thread-pool thread, when a process ends.
/// Dropping it stops the watch and waits for a running call to finish.
pub struct ProcessWatch {
    process: HANDLE,
    wait: HANDLE,
    callback: *mut OnExit,
}

// The handles and the boxed callback are only touched by Drop, and the
// callback itself is Send + Sync.
unsafe impl Send for ProcessWatch {}

unsafe extern "system" fn exited(context: *mut c_void, _timed_out: u8) {
    // SAFETY: `context` is the `OnExit` box kept alive by the ProcessWatch,
    // which waits for this call to finish before freeing it.
    let on_exit = unsafe { &*(context as *const OnExit) };
    let _ = std::panic::catch_unwind(std::panic::AssertUnwindSafe(on_exit));
}

impl ProcessWatch {
    pub fn new(pid: u32, on_exit: impl Fn() + Send + Sync + 'static) -> Result<Self> {
        let process = unsafe { OpenProcess(PROCESS_SYNCHRONIZE, false, pid) }?;
        let callback: *mut OnExit = Box::into_raw(Box::new(Box::new(on_exit)));
        let mut wait = HANDLE::default();
        let registered = unsafe {
            RegisterWaitForSingleObject(
                &mut wait,
                process,
                Some(exited),
                Some(callback as *const c_void),
                INFINITE,
                WT_EXECUTEONLYONCE,
            )
        };
        if let Err(e) = registered {
            unsafe {
                drop(Box::from_raw(callback));
                let _ = CloseHandle(process);
            }
            return Err(e);
        }
        Ok(ProcessWatch {
            process,
            wait,
            callback,
        })
    }
}

impl Drop for ProcessWatch {
    fn drop(&mut self) {
        unsafe {
            // INVALID_HANDLE_VALUE: return only after a running callback ends.
            let _ = UnregisterWaitEx(self.wait, Some(INVALID_HANDLE_VALUE));
            drop(Box::from_raw(self.callback));
            let _ = CloseHandle(self.process);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::sync::mpsc;
    use std::time::Duration;

    #[test]
    fn explorer_path_uses_windir() {
        assert_eq!(
            explorer_path(Some(Path::new(r"D:\Win"))),
            PathBuf::from(r"D:\Win\explorer.exe")
        );
        assert_eq!(
            explorer_path(Some(Path::new(""))),
            PathBuf::from(r"C:\Windows\explorer.exe")
        );
        assert_eq!(
            explorer_path(None),
            PathBuf::from(r"C:\Windows\explorer.exe")
        );
    }

    #[test]
    fn watch_reports_the_end_of_a_process() {
        let mut child = std::process::Command::new("cmd")
            .args(["/c", "ping -n 2 127.0.0.1 >nul"])
            .spawn()
            .unwrap();
        let (tx, rx) = mpsc::channel();
        let tx = std::sync::Mutex::new(tx);
        let watch = ProcessWatch::new(child.id(), move || {
            let _ = tx.lock().unwrap().send(());
        })
        .unwrap();
        assert!(rx.recv_timeout(Duration::from_secs(10)).is_ok());
        child.wait().unwrap();
        drop(watch);
    }

    #[test]
    fn dropping_a_watch_before_the_end_is_quiet() {
        let mut child = std::process::Command::new("cmd")
            .args(["/c", "ping -n 3 127.0.0.1 >nul"])
            .spawn()
            .unwrap();
        let (tx, rx) = mpsc::channel();
        let tx = std::sync::Mutex::new(tx);
        let watch = ProcessWatch::new(child.id(), move || {
            let _ = tx.lock().unwrap().send(());
        })
        .unwrap();
        drop(watch);
        child.wait().unwrap();
        assert!(rx.recv_timeout(Duration::from_millis(500)).is_err());
    }

    #[test]
    fn watching_a_missing_process_fails() {
        assert!(ProcessWatch::new(u32::MAX - 3, || {}).is_err());
    }

    #[test]
    #[ignore = "needs a signed-in desktop with Explorer"]
    fn shell_present_here() {
        assert!(shell_present());
        assert!(shell_pid().is_some());
    }
}
