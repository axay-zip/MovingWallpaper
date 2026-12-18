//! Measures what watching costs while windows move, without showing anything:
//! `cargo run --release -p platform-windows --example watcher_probe`
//!
//! Starts a second copy of itself. That one moves a window as fast as a
//! mouse drag (about 125 times per second) for 30 s. The window is far
//! outside every display, fully see-through and click-through, and takes no
//! focus. This process watches through its window procedure, as the controller
//! will, and at each event lists the windows as the
//! controller does. It prints its own processor time. Before the move, it
//! measures 10 s of quiet for comparison.

use std::cell::Cell;
use std::error::Error;
use std::io::Read;
use std::process::{Command, Stdio};
use std::time::{Duration, Instant};

use platform_windows::enable_dpi_awareness;
use platform_windows::watcher::{Event, Watcher, app_windows, watch};
use windows::Win32::Foundation::{COLORREF, FILETIME, HWND, LPARAM, LRESULT, WPARAM};
use windows::Win32::System::LibraryLoader::GetModuleHandleW;
use windows::Win32::System::Threading::*;
use windows::Win32::UI::WindowsAndMessaging::*;
use windows::core::w;

type Outcome<T> = Result<T, Box<dyn Error>>;

const MOVE_SECONDS: u64 = 30;
const QUIET_SECONDS: u64 = 10;
/// Far outside every display.
const FAR: i32 = -30_000;

thread_local! {
    /// The watcher, for the window procedure. Windows sends power, display and
    /// settings messages straight to the procedure, not through the loop.
    static WATCHER: Cell<*const Watcher> = const { Cell::new(std::ptr::null()) };
    static EVENTS: Cell<u64> = const { Cell::new(0) };
    static LISTED: Cell<usize> = const { Cell::new(0) };
}

/// What the controller's procedure does: translate, and list the windows at
/// each event.
unsafe extern "system" fn window_proc(h: HWND, m: u32, w: WPARAM, l: LPARAM) -> LRESULT {
    let watcher = WATCHER.get();
    // SAFETY: set in `main`, which keeps the watcher alive while messages are taken.
    if !watcher.is_null()
        && unsafe { &*watcher }.translate(m, w.0, l.0) == Some(Event::WindowsChanged)
    {
        EVENTS.set(EVENTS.get() + 1);
        LISTED.set(app_windows().len());
    }
    unsafe { DefWindowProcW(h, m, w, l) }
}

/// A window that is never shown on a display. `moving` makes it a
/// see-through, click-through one that counts as shown, so that it can move.
fn make_window(moving: bool) -> Outcome<HWND> {
    let module = unsafe { GetModuleHandleW(None)? }.into();
    let class = WNDCLASSW {
        lpfnWndProc: Some(window_proc),
        hInstance: module,
        lpszClassName: w!("WatcherProbeWindow"),
        ..Default::default()
    };
    unsafe { RegisterClassW(&class) };
    let (ex, style) = if moving {
        let ex = WS_EX_LAYERED | WS_EX_TRANSPARENT | WS_EX_NOACTIVATE | WS_EX_TOOLWINDOW;
        (ex, WS_POPUP | WS_VISIBLE)
    } else {
        (WS_EX_NOACTIVATE, WS_POPUP)
    };
    let hwnd = unsafe {
        CreateWindowExW(
            ex,
            class.lpszClassName,
            None,
            style,
            FAR,
            FAR,
            200,
            200,
            None,
            None,
            Some(module),
            None,
        )?
    };
    if moving {
        unsafe { SetLayeredWindowAttributes(hwnd, COLORREF(0), 0, LWA_ALPHA)? };
    }
    Ok(hwnd)
}

/// Takes all waiting messages.
fn take_messages(mut each: impl FnMut(&MSG)) {
    let mut message = MSG::default();
    while unsafe { PeekMessageW(&mut message, None, 0, 0, PM_REMOVE) }.as_bool() {
        each(&message);
        unsafe { DispatchMessageW(&message) };
    }
}

/// Moves the window about 125 times per second, and prints how often it did.
fn mover() -> Outcome<()> {
    enable_dpi_awareness()?;
    let hwnd = make_window(true)?;
    let timer = unsafe {
        CreateWaitableTimerExW(
            None,
            None,
            CREATE_WAITABLE_TIMER_HIGH_RESOLUTION,
            TIMER_ALL_ACCESS.0,
        )?
    };
    // 8 ms apart, the first one at once.
    unsafe { SetWaitableTimer(timer, &-1, 8, None, None, false)? };
    let (start, mut moves) = (Instant::now(), 0u64);
    while start.elapsed() < Duration::from_secs(MOVE_SECONDS) {
        unsafe { WaitForSingleObject(timer, 100) };
        moves += 1;
        let x = FAR + (moves % 50) as i32;
        let flags = SWP_NOSIZE | SWP_NOZORDER | SWP_NOACTIVATE;
        unsafe { SetWindowPos(hwnd, None, x, FAR, 0, 0, flags)? };
        take_messages(|_| {});
    }
    println!("{moves}");
    unsafe { DestroyWindow(hwnd)? };
    Ok(())
}

fn processor_seconds() -> Outcome<f64> {
    let [mut made, mut ended, mut kernel, mut user] = [FILETIME::default(); 4];
    unsafe {
        GetProcessTimes(
            GetCurrentProcess(),
            &mut made,
            &mut ended,
            &mut kernel,
            &mut user,
        )?
    };
    let ticks =
        |t: FILETIME| (u64::from(t.dwHighDateTime) << 32 | u64::from(t.dwLowDateTime)) as f64;
    Ok((ticks(kernel) + ticks(user)) / 10_000_000.0)
}

struct Measured {
    seconds: f64,
    cpu: f64,
    events: u64,
    windows_listed: usize,
}

/// Takes messages for `seconds`; the window procedure does the work.
fn watch_for(seconds: u64) -> Outcome<Measured> {
    let (start, cpu_start) = (Instant::now(), processor_seconds()?);
    let end = start + Duration::from_secs(seconds);
    let events_before = EVENTS.get();
    loop {
        let left = end.saturating_duration_since(Instant::now());
        if left.is_zero() {
            break;
        }
        unsafe { MsgWaitForMultipleObjects(None, false, left.as_millis() as u32, QS_ALLINPUT) };
        take_messages(|_| {});
    }
    Ok(Measured {
        seconds: start.elapsed().as_secs_f64(),
        cpu: processor_seconds()? - cpu_start,
        events: EVENTS.get() - events_before,
        windows_listed: LISTED.get(),
    })
}

fn report(what: &str, r: &Measured) {
    let cores = std::thread::available_parallelism().map_or(1, |n| n.get()) as f64;
    let one_core = r.cpu / r.seconds * 100.0;
    println!(
        "{what:<8} {:5.1} s   {:5} events   {:3} windows listed   CPU {:.3}% of one core, {:.3}% of the PC ({cores} cores)",
        r.seconds,
        r.events,
        r.windows_listed,
        one_core,
        one_core / cores,
    );
}

fn main() -> Outcome<()> {
    if std::env::args().nth(1).as_deref() == Some("--mover") {
        return mover();
    }
    enable_dpi_awareness()?;
    let hwnd = make_window(false)?;
    let watcher = watch(hwnd.0 as isize)?;
    WATCHER.set(&watcher);
    // The first listing makes the process known to Windows; it is not part of the figures.
    app_windows();

    report("quiet", &watch_for(QUIET_SECONDS)?);

    let mut child = Command::new(std::env::current_exe()?)
        .arg("--mover")
        .stdout(Stdio::piped())
        .spawn()?;
    let moving = watch_for(MOVE_SECONDS);
    let mut moves = String::new();
    // The mover ends itself a moment after the measurement.
    let ended = child.wait_timeout_or_kill();
    if let Some(mut out) = child.stdout.take() {
        out.read_to_string(&mut moves)?;
    }
    let moving = moving?;
    report("moving", &moving);
    println!(
        "moves made by the other copy: {} ({:.0} per second)",
        moves.trim(),
        moves.trim().parse::<f64>().unwrap_or(0.0) / MOVE_SECONDS as f64
    );
    println!(
        "window of the mover: see-through, click-through, at {FAR},{FAR}; the other copy ended: {ended}"
    );
    WATCHER.set(std::ptr::null());
    drop(watcher);
    unsafe { DestroyWindow(hwnd)? };
    Ok(())
}

trait ChildExt {
    fn wait_timeout_or_kill(&mut self) -> bool;
}

impl ChildExt for std::process::Child {
    /// Waits up to 5 s for the child, then stops it. Only a process we started.
    fn wait_timeout_or_kill(&mut self) -> bool {
        let end = Instant::now() + Duration::from_secs(5);
        while Instant::now() < end {
            if matches!(self.try_wait(), Ok(Some(_))) {
                return true;
            }
            std::thread::sleep(Duration::from_millis(50));
        }
        let _ = self.kill();
        let _ = self.wait();
        false
    }
}
