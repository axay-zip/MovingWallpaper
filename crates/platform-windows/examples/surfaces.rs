//! Colours the desktop of every display, to check the windows by eye.
//!
//! This DRAWS ON SCREEN. It removes everything again when it ends:
//! `cargo run -p platform-windows --example surfaces -- [seconds, default 60]`
//!
//! Expected: each display has its own colour behind the icons, icons can still
//! be clicked, and the colours follow display changes and Explorer restarts.

use std::error::Error;
use std::sync::atomic::{AtomicBool, AtomicU32, Ordering::Relaxed};
use std::time::{Duration, Instant};

use platform_windows::{
    AttachRetry, DesktopLayer, Surface, displays, enable_dpi_awareness, taskbar_created_message,
};
use windows::Win32::Foundation::*;
use windows::Win32::Graphics::Gdi::*;
use windows::Win32::UI::WindowsAndMessaging::*;
use windows::core::w;

/// Blue, green, red, yellow and purple, as 0x00BBGGRR.
const COLOURS: [u32; 5] = [
    0x00B0_5020,
    0x0040_9030,
    0x0030_30B0,
    0x0020_A0C0,
    0x0090_3080,
];

// Windows delivers these messages straight to the window procedure.
static DISPLAYS_CHANGED: AtomicBool = AtomicBool::new(false);
static EXPLORER_STARTED: AtomicBool = AtomicBool::new(false);
static TASKBAR_CREATED: AtomicU32 = AtomicU32::new(0);

unsafe extern "system" fn listener_proc(h: HWND, message: u32, w: WPARAM, l: LPARAM) -> LRESULT {
    if message == WM_DISPLAYCHANGE || message == WM_DPICHANGED {
        DISPLAYS_CHANGED.store(true, Relaxed);
    } else if message == TASKBAR_CREATED.load(Relaxed) {
        EXPLORER_STARTED.store(true, Relaxed);
    }
    unsafe { DefWindowProcW(h, message, w, l) }
}

/// A hidden top-level window, because only those hear about changes.
fn create_listener() -> windows::core::Result<HWND> {
    let class = WNDCLASSW {
        lpfnWndProc: Some(listener_proc),
        lpszClassName: w!("SurfacesExampleListener"),
        ..Default::default()
    };
    unsafe {
        RegisterClassW(&class);
        let ex = WS_EX_NOACTIVATE | WS_EX_TOOLWINDOW;
        let name = class.lpszClassName;
        CreateWindowExW(ex, name, None, WS_POPUP, 0, 0, 0, 0, None, None, None, None)
    }
}

fn paint(surfaces: &[Surface]) {
    for (surface, colour) in surfaces.iter().zip(COLOURS.iter().cycle()) {
        let hwnd = HWND(surface.hwnd as *mut _);
        unsafe {
            let _ = ShowWindow(hwnd, SW_SHOWNA);
            let mut area = RECT::default();
            let _ = GetClientRect(hwnd, &mut area);
            let brush = CreateSolidBrush(COLORREF(*colour));
            let dc = GetDC(Some(hwnd));
            FillRect(dc, &area, brush);
            ReleaseDC(Some(hwnd), dc);
            let _ = DeleteObject(brush.into());
        }
    }
}

fn sync(layer: &mut DesktopLayer) -> windows::core::Result<Vec<Surface>> {
    let displays = displays()?;
    println!("{displays:#?}");
    layer.sync(&displays)
}

fn main() -> Result<(), Box<dyn Error>> {
    let seconds = std::env::args().nth(1).map_or(Ok(60), |s| s.parse())?;
    enable_dpi_awareness()?;
    TASKBAR_CREATED.store(taskbar_created_message()?, Relaxed);
    let listener = create_listener()?;
    unsafe { SetTimer(Some(listener), 1, 250, None) };

    let mut layer = Some(DesktopLayer::attach()?);
    let mut surfaces = Vec::new();
    DISPLAYS_CHANGED.store(true, Relaxed);
    let mut retry = AttachRetry::default();
    let mut try_at: Option<Instant> = None;
    // Explorer may move the surfaces along with its own windows for a while.
    let mut settled_at = Instant::now();

    let end = Instant::now() + Duration::from_secs(seconds);
    let mut message = MSG::default();
    while Instant::now() < end && unsafe { GetMessageW(&mut message, None, 0, 0) }.0 > 0 {
        unsafe { DispatchMessageW(&message) };

        let alive = layer.as_ref().is_some_and(DesktopLayer::is_alive);
        if EXPLORER_STARTED.swap(false, Relaxed) && !alive {
            println!("Explorer restarted");
            layer = None;
            surfaces.clear();
            retry = AttachRetry::default();
            try_at = retry.next_wait().map(|wait| Instant::now() + wait);
        }
        if try_at.is_some_and(|at| Instant::now() >= at) {
            try_at = None;
            match DesktopLayer::attach() {
                Ok(new) => {
                    layer = Some(new);
                    DISPLAYS_CHANGED.store(true, Relaxed);
                }
                Err(e) => {
                    println!("{e}");
                    let wait = retry.next_wait().ok_or(e)?;
                    try_at = Some(Instant::now() + wait);
                }
            }
        }
        if let Some(layer) = layer.as_mut().filter(|l| l.is_alive()) {
            let changed = DISPLAYS_CHANGED.swap(false, Relaxed);
            if changed {
                settled_at = Instant::now() + Duration::from_secs(5);
            }
            if changed || (Instant::now() < settled_at && layer.needs_sync()) {
                match sync(layer) {
                    Ok(new) => surfaces = new,
                    Err(e) => {
                        println!("{e}");
                        // Try again on the next tick.
                        DISPLAYS_CHANGED.store(true, Relaxed);
                    }
                }
            }
            paint(&surfaces);
        }
    }
    Ok(())
}
