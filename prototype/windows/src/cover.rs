//! Works out whether anyone can see the desktop.

use std::sync::atomic::{AtomicIsize, Ordering};
use windows::Win32::Foundation::{HWND, LPARAM, RECT, WPARAM};
use windows::Win32::Graphics::Dwm::{DWMWA_CLOAKED, DWMWA_EXTENDED_FRAME_BOUNDS, DwmGetWindowAttribute};
use windows::Win32::System::Threading::GetCurrentProcessId;
use windows::Win32::UI::Accessibility::{HWINEVENTHOOK, SetWinEventHook, UnhookWinEvent};
use windows::Win32::UI::WindowsAndMessaging::*;
use windows::core::{BOOL, Result};

/// Posted to the wallpaper window when other windows change.
pub const WINDOWS_CHANGED: u32 = WM_APP + 1;

#[derive(Clone, Copy, PartialEq, Debug)]
pub struct Area {
    pub left: i32,
    pub top: i32,
    pub right: i32,
    pub bottom: i32,
}

/// What is known about another app's window.
#[derive(Clone, Copy, Debug)]
pub struct Seen {
    pub area: Area,
    pub visible: bool,
    pub minimized: bool,
    /// Present but not drawn, such as a suspended Store app.
    pub cloaked: bool,
}

/// Returns the parts of `a` that `b` does not cover.
fn subtract(a: Area, b: Area) -> Vec<Area> {
    let (left, right) = (a.left.max(b.left), a.right.min(b.right));
    let (top, bottom) = (a.top.max(b.top), a.bottom.min(b.bottom));
    if left >= right || top >= bottom {
        return vec![a];
    }
    [
        Area { bottom: top, ..a },
        Area { top: bottom, ..a },
        Area { left: a.left, right: left, top, bottom },
        Area { left: right, right: a.right, top, bottom },
    ]
    .into_iter()
    .filter(|r| r.left < r.right && r.top < r.bottom)
    .collect()
}

/// True when the windows together hide the whole work area.
pub fn is_covered(work_area: Area, windows: &[Seen]) -> bool {
    let mut uncovered = vec![work_area];
    for w in windows.iter().filter(|w| w.visible && !w.minimized && !w.cloaked) {
        uncovered = uncovered.into_iter().flat_map(|a| subtract(a, w.area)).collect();
    }
    uncovered.is_empty()
}

/// The primary display without the taskbar.
pub fn work_area() -> Result<Area> {
    let mut r = RECT::default();
    unsafe { SystemParametersInfoW(SPI_GETWORKAREA, 0, Some(&raw mut r as *mut _), Default::default())? };
    Ok(Area { left: r.left, top: r.top, right: r.right, bottom: r.bottom })
}

/// Other apps' top-level windows, without the desktop, taskbar and overlays.
pub fn visible_windows() -> Vec<Seen> {
    unsafe extern "system" fn collect(hwnd: HWND, out: LPARAM) -> BOOL {
        // SAFETY: `out` is the vector passed to EnumWindows below.
        let out = unsafe { &mut *(out.0 as *mut Vec<Seen>) };
        out.extend(describe(hwnd));
        true.into()
    }
    let mut found: Vec<Seen> = Vec::new();
    unsafe {
        let _ = EnumWindows(Some(collect), LPARAM(&raw mut found as isize));
    }
    found
}

fn describe(hwnd: HWND) -> Option<Seen> {
    unsafe {
        if !IsWindowVisible(hwnd).as_bool() {
            return None;
        }
        let mut process = 0;
        GetWindowThreadProcessId(hwnd, Some(&mut process));
        // Click-through windows are overlays, such as performance counters.
        let style = GetWindowLongPtrW(hwnd, GWL_EXSTYLE) as u32;
        if process == GetCurrentProcessId() || style & WS_EX_TRANSPARENT.0 != 0 {
            return None;
        }
        let mut name = [0u16; 64];
        let length = GetClassNameW(hwnd, &mut name) as usize;
        let name = String::from_utf16_lossy(&name[..length]);
        if matches!(name.as_str(), "Progman" | "WorkerW" | "Shell_TrayWnd" | "Shell_SecondaryTrayWnd") {
            return None;
        }

        let (mut r, mut cloaked) = (RECT::default(), 0u32);
        let size = size_of::<RECT>() as u32;
        DwmGetWindowAttribute(hwnd, DWMWA_EXTENDED_FRAME_BOUNDS, &raw mut r as *mut _, size).ok()?;
        let _ = DwmGetWindowAttribute(hwnd, DWMWA_CLOAKED, &raw mut cloaked as *mut _, 4);
        Some(Seen {
            area: Area { left: r.left, top: r.top, right: r.right, bottom: r.bottom },
            visible: true,
            minimized: IsIconic(hwnd).as_bool(),
            cloaked: cloaked != 0,
        })
    }
}

/// Window to notify. Event callbacks carry no user data, so it is global.
static LISTENER: AtomicIsize = AtomicIsize::new(0);

unsafe extern "system" fn on_event(
    _: HWINEVENTHOOK, _: u32, hwnd: HWND, object: i32, child: i32, _: u32, _: u32,
) {
    // Only whole top-level windows matter, not carets, cursors or controls.
    if object != OBJID_WINDOW.0 || child != 0 || hwnd.is_invalid() {
        return;
    }
    unsafe {
        let parent = GetAncestor(hwnd, GA_PARENT);
        if parent.is_invalid() || parent == GetDesktopWindow() {
            let listener = HWND(LISTENER.load(Ordering::Relaxed) as *mut _);
            let _ = PostMessageW(Some(listener), WINDOWS_CHANGED, WPARAM(0), LPARAM(0));
        }
    }
}

/// Keeps the event hooks alive.
pub struct Watcher(Vec<HWINEVENTHOOK>);

impl Drop for Watcher {
    fn drop(&mut self) {
        for hook in &self.0 {
            let _ = unsafe { UnhookWinEvent(*hook) };
        }
    }
}

/// Posts `WINDOWS_CHANGED` to `hwnd` when other windows change.
/// The calling thread must run a message loop.
pub fn watch(hwnd: HWND) -> Result<Watcher> {
    LISTENER.store(hwnd.0 as isize, Ordering::Relaxed);
    let mut watcher = Watcher(Vec::new());
    for (first, last) in [
        (EVENT_SYSTEM_FOREGROUND, EVENT_SYSTEM_FOREGROUND),
        (EVENT_SYSTEM_MOVESIZEEND, EVENT_SYSTEM_MOVESIZEEND),
        (EVENT_SYSTEM_MINIMIZESTART, EVENT_SYSTEM_MINIMIZEEND),
        (EVENT_OBJECT_DESTROY, EVENT_OBJECT_HIDE),
        (EVENT_OBJECT_LOCATIONCHANGE, EVENT_OBJECT_LOCATIONCHANGE),
        (EVENT_OBJECT_CLOAKED, EVENT_OBJECT_UNCLOAKED),
    ] {
        let flags = WINEVENT_OUTOFCONTEXT | WINEVENT_SKIPOWNPROCESS;
        let hook = unsafe { SetWinEventHook(first, last, None, Some(on_event), 0, 0, flags) };
        if hook.is_invalid() {
            return Err(windows::core::Error::from_thread());
        }
        watcher.0.push(hook);
    }
    Ok(watcher)
}

#[cfg(test)]
mod tests {
    use super::*;

    const WORK: Area = Area { left: 0, top: 0, right: 1920, bottom: 1040 };

    fn seen(left: i32, top: i32, right: i32, bottom: i32) -> Seen {
        Seen { area: Area { left, top, right, bottom }, visible: true, minimized: false, cloaked: false }
    }

    #[test]
    fn empty_desktop() {
        assert!(!is_covered(WORK, &[]));
    }

    #[test]
    fn maximized_window() {
        assert!(is_covered(WORK, &[seen(-8, -8, 1928, 1048)]));
    }

    #[test]
    fn full_screen_window() {
        assert!(is_covered(WORK, &[seen(0, 0, 1920, 1080)]));
    }

    #[test]
    fn two_halves() {
        assert!(is_covered(WORK, &[seen(0, 0, 960, 1040), seen(960, 0, 1920, 1040)]));
    }

    #[test]
    fn two_halves_with_gap() {
        assert!(!is_covered(WORK, &[seen(0, 0, 950, 1040), seen(960, 0, 1920, 1040)]));
    }

    #[test]
    fn minimized_is_ignored() {
        assert!(!is_covered(WORK, &[Seen { minimized: true, ..seen(0, 0, 1920, 1040) }]));
    }

    #[test]
    fn cloaked_is_ignored() {
        assert!(!is_covered(WORK, &[Seen { cloaked: true, ..seen(0, 0, 1920, 1040) }]));
    }

    #[test]
    fn hidden_is_ignored() {
        assert!(!is_covered(WORK, &[Seen { visible: false, ..seen(0, 0, 1920, 1040) }]));
    }
}
