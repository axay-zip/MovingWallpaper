//! Finds the window layer behind the desktop icons.
//!
//! Windows has no official API for this. Explorer keeps the icons in a
//! `SHELLDLL_DefView` window, and creates a `WorkerW` window behind it when
//! asked with an undocumented message. Where those windows sit depends on the
//! Windows build, so the layout is read first and unfamiliar ones are refused.

use windows::Win32::Foundation::{COLORREF, HWND, LPARAM, LRESULT, POINT, WPARAM};
use windows::Win32::Graphics::Gdi::ScreenToClient;
use windows::Win32::System::LibraryLoader::GetModuleHandleW;
use windows::Win32::UI::WindowsAndMessaging::*;
use windows::core::{PCWSTR, Result, w};

use crate::render::PresentMode;

/// A window handle value. Plain data, so tests need no real windows.
#[derive(Clone, Copy, PartialEq, Debug)]
pub struct Win(pub isize);

impl Win {
    pub fn hwnd(self) -> HWND {
        HWND(self.0 as *mut _)
    }
}

impl From<HWND> for Win {
    fn from(h: HWND) -> Self {
        Win(h.0 as isize)
    }
}

/// Where Explorer currently keeps its desktop windows.
#[derive(Clone, PartialEq, Debug)]
pub struct Layout {
    pub progman: Win,
    /// Newer Windows 11 builds draw the desktop without a redirection bitmap.
    pub raised: bool,
    /// The window that holds the icons.
    pub def_view_parent: Option<Win>,
    pub def_view: Option<Win>,
    /// The next top-level `WorkerW` after `def_view_parent`.
    pub worker_after_parent: Option<Win>,
    /// Shows the normal wallpaper on raised desktops. Only reported by `inspect`.
    pub worker_in_progman: Option<Win>,
}

/// Where the wallpaper window belongs.
#[derive(Clone, Copy, PartialEq, Debug)]
pub enum Target {
    /// A layered child of Progman, directly under the icons.
    Raised { parent: Win, below: Win },
    /// A plain child filling a `WorkerW`.
    Child { parent: Win },
}

/// Chooses a safe place for the wallpaper, or `None` for an unfamiliar layout.
pub fn choose_target(l: &Layout) -> Option<Target> {
    let (icons_in, icons) = (l.def_view_parent?, l.def_view?);
    if icons_in == l.progman {
        // Without the raised style, a child of Progman could hide the icons.
        return l.raised.then_some(Target::Raised { parent: l.progman, below: icons });
    }
    l.worker_after_parent.map(|parent| Target::Child { parent })
}

/// Finds the next window of `class` under `parent` (top level when `None`).
fn find(parent: Option<Win>, after: Option<Win>, class: PCWSTR) -> Option<Win> {
    unsafe {
        FindWindowExW(parent.map(Win::hwnd), after.map(Win::hwnd), class, PCWSTR::null())
            .ok()
            .map(Win::from)
    }
}

pub fn read_layout() -> Result<Layout> {
    let progman = Win::from(unsafe { FindWindowW(w!("Progman"), PCWSTR::null())? });
    let style = unsafe { GetWindowLongPtrW(progman.hwnd(), GWL_EXSTYLE) } as u32;

    // The icons are in Progman itself or in one of the top-level WorkerW windows.
    let icons_in = |parent: Win| find(Some(parent), None, w!("SHELLDLL_DefView"));
    let mut holder = icons_in(progman).map(|view| (progman, view));
    let mut worker = None;
    while holder.is_none() {
        worker = find(None, worker, w!("WorkerW"));
        let Some(candidate) = worker else { break };
        holder = icons_in(candidate).map(|view| (candidate, view));
    }

    Ok(Layout {
        progman,
        raised: style & WS_EX_NOREDIRECTIONBITMAP.0 != 0,
        def_view_parent: holder.map(|h| h.0),
        def_view: holder.map(|h| h.1),
        worker_after_parent: holder.and_then(|h| find(None, Some(h.0), w!("WorkerW"))),
        worker_in_progman: find(Some(progman), None, w!("WorkerW")),
    })
}

/// Asks Explorer to create the layer behind the icons. Harmless if it exists.
pub fn request_layer(progman: Win) -> Result<()> {
    let sent = unsafe {
        SendMessageTimeoutW(progman.hwnd(), 0x052C, WPARAM(0xD), LPARAM(1), SMTO_NORMAL, 1000, None)
    };
    if sent.0 == 0 { Err(windows::core::Error::from_thread()) } else { Ok(()) }
}

unsafe extern "system" fn window_proc(hwnd: HWND, message: u32, w: WPARAM, l: LPARAM) -> LRESULT {
    match message {
        // The video covers everything, so there is no background to paint.
        WM_ERASEBKGND => LRESULT(1),
        WM_DESTROY => {
            unsafe { PostQuitMessage(0) };
            LRESULT(0)
        }
        _ => unsafe { DefWindowProcW(hwnd, message, w, l) },
    }
}

fn create_window(
    ex: WINDOW_EX_STYLE,
    style: WINDOW_STYLE,
    parent: Option<HWND>,
    (x, y, width, height): (i32, i32, i32, i32),
) -> Result<HWND> {
    unsafe {
        let module = GetModuleHandleW(None)?.into();
        let class = WNDCLASSW {
            lpfnWndProc: Some(window_proc),
            hInstance: module,
            lpszClassName: w!("WallpaperPrototype"),
            ..Default::default()
        };
        // Registering twice fails harmlessly; CreateWindowExW reports real problems.
        RegisterClassW(&class);
        CreateWindowExW(
            ex,
            class.lpszClassName,
            w!("Wallpaper prototype"),
            style,
            x,
            y,
            width,
            height,
            parent,
            None,
            Some(module),
            None,
        )
    }
}

/// An ordinary window, for checking playback away from the desktop.
pub fn create_test_window() -> Result<HWND> {
    create_window(WS_EX_NOACTIVATE, WS_OVERLAPPEDWINDOW, None, (100, 100, 1280, 720))
}

/// Creates the hidden wallpaper window over the primary display.
/// It never takes focus or mouse input.
pub fn create_wallpaper_window(target: Target, width: i32, height: i32) -> Result<HWND> {
    let quiet = WS_EX_NOACTIVATE | WS_EX_TRANSPARENT;
    let (parent, ex) = match target {
        Target::Raised { parent, .. } => (parent, quiet | WS_EX_LAYERED),
        Target::Child { parent } => (parent, quiet),
    };
    unsafe {
        // The primary display starts at 0,0 on screen, but the parent may not.
        let mut origin = POINT::default();
        let _ = ScreenToClient(parent.hwnd(), &mut origin);
        let area = (origin.x, origin.y, width, height);
        let hwnd = create_window(ex, WS_CHILD | WS_DISABLED, Some(parent.hwnd()), area)?;
        let placed = match target {
            Target::Raised { below, .. } => {
                SetLayeredWindowAttributes(hwnd, COLORREF(0), 255, LWA_ALPHA).and_then(|()| {
                    // "Insert after" means directly beneath the icons.
                    let flags = SWP_NOMOVE | SWP_NOSIZE | SWP_NOACTIVATE;
                    SetWindowPos(hwnd, Some(below.hwnd()), 0, 0, 0, 0, flags)
                })
            }
            Target::Child { .. } => Ok(()),
        };
        if let Err(e) = placed {
            let _ = DestroyWindow(hwnd);
            return Err(e);
        }
        Ok(hwnd)
    }
}

/// Microsoft describes blt presents for the raised desktop's layered window.
pub fn default_present(target: Target) -> PresentMode {
    match target {
        Target::Raised { .. } => PresentMode::Blt,
        Target::Child { .. } => PresentMode::Flip,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn layout() -> Layout {
        Layout {
            progman: Win(1),
            raised: false,
            def_view_parent: None,
            def_view: None,
            worker_after_parent: None,
            worker_in_progman: None,
        }
    }

    #[test]
    fn raised_goes_under_icons() {
        let l = Layout {
            raised: true,
            def_view_parent: Some(Win(1)),
            def_view: Some(Win(2)),
            worker_in_progman: Some(Win(3)),
            ..layout()
        };
        assert_eq!(choose_target(&l), Some(Target::Raised { parent: Win(1), below: Win(2) }));
    }

    #[test]
    fn classic_uses_worker_after_icons() {
        let l = Layout {
            def_view_parent: Some(Win(4)),
            def_view: Some(Win(2)),
            worker_after_parent: Some(Win(5)),
            ..layout()
        };
        assert_eq!(choose_target(&l), Some(Target::Child { parent: Win(5) }));
    }

    #[test]
    fn worker_only_in_progman_is_refused() {
        let l = Layout {
            def_view_parent: Some(Win(4)),
            def_view: Some(Win(2)),
            worker_in_progman: Some(Win(3)),
            ..layout()
        };
        assert_eq!(choose_target(&l), None);
    }

    #[test]
    fn unknown_layout_is_refused() {
        assert_eq!(choose_target(&layout()), None);
    }

    #[test]
    fn icons_in_progman_without_raised_is_refused() {
        let l = Layout {
            def_view_parent: Some(Win(1)),
            def_view: Some(Win(2)),
            ..layout()
        };
        assert_eq!(choose_target(&l), None);
    }

    #[test]
    fn present_mode_follows_layout() {
        let raised = Target::Raised { parent: Win(1), below: Win(2) };
        assert_eq!(default_present(raised), PresentMode::Blt);
        assert_eq!(default_present(Target::Child { parent: Win(5) }), PresentMode::Flip);
    }
}
