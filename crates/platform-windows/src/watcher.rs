//! Tells the controller when something that can change the pause decision
//! has changed. Nothing here polls: Windows calls in.
//!
//! The controller owns one hidden window and its message loop. Its window
//! procedure passes every message to `Watcher::translate`, and after an event
//! it reads `app_windows` and `computer_now`.
//!
//! The window must be a normal hidden top-level window, not a message-only
//! one: Windows sends display changes and the restart of Explorer to
//! top-level windows only. Power, display and settings messages are sent
//! straight to the window procedure, so they never pass through a message
//! loop; `translate` must be called from the procedure.

use std::cell::Cell;
use std::collections::HashMap;
use std::marker::PhantomData;
use std::path::Path;
use std::sync::atomic::{AtomicBool, AtomicIsize, Ordering};

use engine::pause::{AppWindow, Area, Computer};
use windows::Win32::Foundation::*;
use windows::Win32::Graphics::Dwm::{
    DWMWA_CLOAKED, DWMWA_EXTENDED_FRAME_BOUNDS, DwmGetWindowAttribute,
};
use windows::Win32::Graphics::Gdi::{
    GetMonitorInfoW, MONITOR_DEFAULTTONEAREST, MONITORINFO, MonitorFromWindow,
};
use windows::Win32::System::Power::{
    GetSystemPowerStatus, HPOWERNOTIFY, POWERBROADCAST_SETTING, RegisterPowerSettingNotification,
    SYSTEM_POWER_STATUS, UnregisterPowerSettingNotification,
};
use windows::Win32::System::RemoteDesktop::{
    WTS_CURRENT_SESSION, WTSFreeMemory, WTSINFOEXW, WTSQuerySessionInformationW,
    WTSRegisterSessionNotification, WTSSessionInfoEx, WTSUnRegisterSessionNotification,
};
use windows::Win32::System::SystemServices::{GUID_ACDC_POWER_SOURCE, GUID_CONSOLE_DISPLAY_STATE};
use windows::Win32::System::Threading::{
    GetCurrentProcess, GetCurrentProcessId, OpenProcess, PROCESS_NAME_WIN32,
    PROCESS_QUERY_LIMITED_INFORMATION, QueryFullProcessImageNameW,
};
use windows::Win32::UI::Accessibility::{HWINEVENTHOOK, SetWinEventHook, UnhookWinEvent};
use windows::Win32::UI::WindowsAndMessaging::*;
use windows::core::{BOOL, Error, GUID, PWSTR, Result};

/// What the hook let through: event and window. For tests.
#[cfg(test)]
static SEEN: std::sync::Mutex<Vec<(u32, isize)>> = std::sync::Mutex::new(Vec::new());

/// What the lock query says in tests, instead of Windows: `None` asks Windows.
#[cfg(test)]
static LOCK_QUERY: std::sync::Mutex<Option<Option<bool>>> = std::sync::Mutex::new(None);

/// Runs right after the session registration in `watch`, in tests: a lock or
/// unlock at that moment.
#[cfg(test)]
static AT_REGISTRATION: std::sync::Mutex<Option<fn()>> = std::sync::Mutex::new(None);

/// Makes registering a power setting fail in tests.
#[cfg(test)]
static REGISTER_FAILS: AtomicBool = AtomicBool::new(false);

/// Lets a test ignore what the real desktop does, to count only its own changes.
#[cfg(test)]
static HOOKS_OFF: AtomicBool = AtomicBool::new(false);

#[cfg(test)]
static LIVE: std::sync::atomic::AtomicI32 = std::sync::atomic::AtomicI32::new(0);

/// Counts hooks and registrations alive, so tests can see none is left.
fn track(_change: i32) {
    #[cfg(test)]
    LIVE.fetch_add(_change, Ordering::SeqCst);
}

/// What the controller has to react to.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Event {
    /// Other windows moved, opened, closed or changed. At most one per
    /// `MERGE_MS`; a change that comes later gives another.
    WindowsChanged,
    /// Displays, their scale or their work areas changed.
    DisplaysChanged,
    /// Explorer started again, so the desktop windows are new.
    ExplorerRestarted,
    ComputerChanged(Computer),
}

/// How long changes of windows are collected before one event.
pub const MERGE_MS: u32 = 500;
/// The timer the watcher uses on the controller's window.
pub const MERGE_TIMER_ID: usize = 0x4D57;

const WM_WTSSESSION_CHANGE: u32 = 0x02B1;
const WM_DPICHANGED: u32 = 0x02E0;
const PBT_APMRESUMESUSPEND: usize = 0x0007;
const PBT_APMRESUMEAUTOMATIC: usize = 0x0012;
const WTS_SESSION_LOCK: usize = 7;
const WTS_SESSION_UNLOCK: usize = 8;
const PBT_POWERSETTINGCHANGE: usize = 0x8013;

/// The events that can change what covers the desktop: a new foreground
/// window, the end of a move or resize, minimizing and restoring, and
/// destroying, showing and hiding (in that order of the event numbers),
/// moving, and cloaking.
const HOOK_RANGES: [(u32, u32); 6] = [
    (EVENT_SYSTEM_FOREGROUND, EVENT_SYSTEM_FOREGROUND),
    (EVENT_SYSTEM_MOVESIZEEND, EVENT_SYSTEM_MOVESIZEEND),
    (EVENT_SYSTEM_MINIMIZESTART, EVENT_SYSTEM_MINIMIZEEND),
    (EVENT_OBJECT_DESTROY, EVENT_OBJECT_HIDE),
    (EVENT_OBJECT_LOCATIONCHANGE, EVENT_OBJECT_LOCATIONCHANGE),
    (EVENT_OBJECT_CLOAKED, EVENT_OBJECT_UNCLOAKED),
];

/// Hook callbacks carry no user data, so what they need is global. Only one
/// watcher can exist.
static ACTIVE: AtomicBool = AtomicBool::new(false);
/// The window that gets the timer; 0 when there is no watcher.
static LISTENER: AtomicIsize = AtomicIsize::new(0);
/// True from the first change until the timer has been handed over.
static PENDING: AtomicBool = AtomicBool::new(false);
/// Last display state Windows reported. Windows has no call to ask for it, but
/// it reports it as soon as a window registers.
static SCREEN_OFF: AtomicBool = AtomicBool::new(false);

/// Keeps the hooks and registrations. Dropping it removes all of them. It
/// stays on the thread that made it, because the hooks call back there.
pub struct Watcher {
    hwnd: isize,
    taskbar_created: u32,
    hooks: Vec<HWINEVENTHOOK>,
    /// The display state, registered again after sleep.
    display: Cell<Option<HPOWERNOTIFY>>,
    power_source: Option<HPOWERNOTIFY>,
    session: bool,
    one_thread: PhantomData<*const ()>,
}

/// Starts watching for `hwnd`, a hidden top-level window of the calling
/// thread (not a message-only one), which must run a message loop. Its window
/// procedure must pass every message to `Watcher::translate`.
/// Only one watcher can exist at a time.
///
/// Windows reports the display state and power source to the window right
/// away, as messages. Read `app_windows` once after this returns, because
/// nothing reports the windows that exist already. Drop the watcher before
/// destroying `hwnd`.
pub fn watch(hwnd: isize) -> Result<Watcher> {
    if ACTIVE.swap(true, Ordering::SeqCst) {
        return Err(Error::new(
            ERROR_ALREADY_EXISTS.to_hresult(),
            "a watcher exists already",
        ));
    }
    // From here on, dropping the watcher undoes whatever was done.
    let mut watcher = Watcher {
        hwnd,
        taskbar_created: 0,
        hooks: Vec::new(),
        display: Cell::new(None),
        power_source: None,
        session: false,
        one_thread: PhantomData,
    };
    LISTENER.store(hwnd, Ordering::SeqCst);
    watcher.taskbar_created = crate::desktop::taskbar_created_message()?;
    for (first, last) in HOOK_RANGES {
        // Our own windows never change what the wallpaper shows.
        let flags = WINEVENT_OUTOFCONTEXT | WINEVENT_SKIPOWNPROCESS;
        let hook = unsafe { SetWinEventHook(first, last, None, Some(on_event), 0, 0, flags) };
        if hook.is_invalid() {
            return Err(Error::from_thread());
        }
        track(1);
        watcher.hooks.push(hook);
    }
    watcher.display.set(Some(register_power_setting(
        hwnd,
        GUID_CONSOLE_DISPLAY_STATE,
    )?));
    watcher.power_source = Some(register_power_setting(hwnd, GUID_ACDC_POWER_SOURCE)?);
    // Only this session: locking and remote connections of other users do not matter.
    unsafe { WTSRegisterSessionNotification(HWND(hwnd as *mut _), 0)? };
    track(1);
    watcher.session = true;
    #[cfg(test)]
    if let Some(change) = *AT_REGISTRATION.lock().unwrap() {
        change();
    }
    // After the registration, so a change in between cannot be missed. From
    // now on, lock and unlock messages own the value; a query can be late.
    lock_state(&LOCKED, locked_now());
    Ok(watcher)
}

/// Windows sends the state of a setting to the window as soon as it registers.
fn register_power_setting(hwnd: isize, setting: GUID) -> Result<HPOWERNOTIFY> {
    #[cfg(test)]
    if REGISTER_FAILS.load(Ordering::SeqCst) {
        return Err(Error::from_hresult(ERROR_INVALID_PARAMETER.to_hresult()));
    }
    let target = HANDLE(hwnd as *mut _);
    let registered =
        unsafe { RegisterPowerSettingNotification(target, &setting, DEVICE_NOTIFY_WINDOW_HANDLE) }?;
    track(1);
    Ok(registered)
}

fn unregister_power_setting(registered: HPOWERNOTIFY) {
    let _ = unsafe { UnregisterPowerSettingNotification(registered) };
    track(-1);
}

impl Drop for Watcher {
    fn drop(&mut self) {
        // Nothing may call back into a watcher that is going away.
        LISTENER.store(0, Ordering::SeqCst);
        let window = HWND(self.hwnd as *mut _);
        unsafe {
            for hook in self.hooks.drain(..) {
                let _ = UnhookWinEvent(hook);
                track(-1);
            }
            for registered in self
                .display
                .take()
                .into_iter()
                .chain(self.power_source.take())
            {
                unregister_power_setting(registered);
            }
            if self.session {
                let _ = WTSUnRegisterSessionNotification(window);
                track(-1);
            }
            let _ = KillTimer(Some(window), MERGE_TIMER_ID);
        }
        PENDING.store(false, Ordering::SeqCst);
        SCREEN_OFF.store(false, Ordering::SeqCst);
        LOCKED.store(false, Ordering::SeqCst);
        #[cfg(test)]
        HOOKS_OFF.store(false, Ordering::SeqCst);
        ACTIVE.store(false, Ordering::SeqCst);
    }
}

impl Watcher {
    /// What a message of the controller's window means, if anything. Pass all
    /// of its messages; most give `None`.
    pub fn translate(&self, message: u32, wparam: usize, lparam: isize) -> Option<Event> {
        match message {
            WM_TIMER if wparam == MERGE_TIMER_ID => {
                let _ = unsafe { KillTimer(Some(HWND(self.hwnd as *mut _)), MERGE_TIMER_ID) };
                // Before the event goes out, so a change while it is handled starts a new timer.
                PENDING.store(false, Ordering::SeqCst);
                Some(Event::WindowsChanged)
            }
            WM_DISPLAYCHANGE | WM_DPICHANGED => Some(Event::DisplaysChanged),
            // The taskbar moved or hid itself, which changes the work area.
            WM_SETTINGCHANGE if wparam == SPI_SETWORKAREA.0 as usize => {
                Some(Event::DisplaysChanged)
            }
            m if m == self.taskbar_created => Some(Event::ExplorerRestarted),
            // Session changes. Lock and unlock state the lock themselves; for the
            // others the state is read again.
            WM_WTSSESSION_CHANGE => {
                // Lock and unlock state the lock themselves, and a query can
                // still show the old state. For the others (connecting,
                // switching users) it is read again.
                match wparam {
                    WTS_SESSION_LOCK => LOCKED.store(true, Ordering::SeqCst),
                    WTS_SESSION_UNLOCK => LOCKED.store(false, Ordering::SeqCst),
                    _ => {
                        lock_state(&LOCKED, locked_now());
                    }
                }
                Some(Event::ComputerChanged(computer_now()))
            }
            WM_POWERBROADCAST => match wparam {
                PBT_POWERSETTINGCHANGE => {
                    note_power_setting(lparam);
                    Some(Event::ComputerChanged(computer_now()))
                }
                PBT_APMRESUMEAUTOMATIC | PBT_APMRESUMESUSPEND => {
                    self.ask_display_state_again();
                    Some(Event::ComputerChanged(computer_now()))
                }
                _ => None,
            },
            _ => None,
        }
    }
}

impl Watcher {
    /// The "on" message may have been missed around sleep. Registering again
    /// makes Windows report the state again.
    fn ask_display_state_again(&self) {
        // The new one first: if that fails, the old one stays, so display
        // messages keep coming, and the next resume tries again.
        let Ok(new) = register_power_setting(self.hwnd, GUID_CONSOLE_DISPLAY_STATE) else {
            return;
        };
        if let Some(old) = self.display.replace(Some(new)) {
            unregister_power_setting(old);
        }
    }
}

/// Reads the display state out of a power setting message.
fn note_power_setting(lparam: isize) {
    let setting = lparam as *const POWERBROADCAST_SETTING;
    if setting.is_null() {
        return;
    }
    // SAFETY: for PBT_POWERSETTINGCHANGE, Windows passes a pointer to this
    // structure, followed by `DataLength` bytes, valid during the message.
    unsafe {
        let guid = (&raw const (*setting).PowerSetting).read_unaligned();
        let length = (&raw const (*setting).DataLength).read_unaligned();
        if guid == GUID_CONSOLE_DISPLAY_STATE && length >= 4 {
            // Taken from the start of the message: the data is longer than the field.
            let at = std::mem::offset_of!(POWERBROADCAST_SETTING, Data);
            let data = setting.cast::<u8>().add(at).cast::<u32>().read_unaligned();
            // 0 off, 1 on, 2 dimmed.
            SCREEN_OFF.store(data == 0, Ordering::SeqCst);
        }
    }
}

/// Whether a change of this object can alter what covers the desktop: only a
/// whole top-level window can, not a caret, a cursor or a control.
fn relevant(object: i32, child: i32, top_level: bool) -> bool {
    object == OBJID_WINDOW.0 && child == 0 && top_level
}

fn is_top_level(hwnd: HWND) -> bool {
    let parent = unsafe { GetAncestor(hwnd, GA_PARENT) };
    parent.is_invalid() || parent == unsafe { GetDesktopWindow() }
}

/// Runs on the thread that called `watch`, inside its message loop. Does as
/// little as possible, and never waits.
unsafe extern "system" fn on_event(
    _: HWINEVENTHOOK,
    _event: u32,
    hwnd: HWND,
    object: i32,
    child: i32,
    _: u32,
    _: u32,
) {
    if object == OBJID_WINDOW.0
        && child == 0
        && !hwnd.is_invalid()
        && relevant(object, child, is_top_level(hwnd))
    {
        #[cfg(test)]
        {
            SEEN.lock().unwrap().push((_event, hwnd.0 as isize));
            if HOOKS_OFF.load(Ordering::SeqCst) {
                return;
            }
        }
        request_merge();
    }
}

/// Notes a change: the first one after a quiet time starts the timer, the
/// others join it.
fn request_merge() {
    let listener = LISTENER.load(Ordering::SeqCst);
    if listener == 0 || PENDING.swap(true, Ordering::SeqCst) {
        return;
    }
    let window = HWND(listener as *mut _);
    if unsafe { SetTimer(Some(window), MERGE_TIMER_ID, MERGE_MS, None) } == 0 {
        // Without a timer the change would wait for the next one, so it
        // arrives at once instead.
        let posted =
            unsafe { PostMessageW(Some(window), WM_TIMER, WPARAM(MERGE_TIMER_ID), LPARAM(0)) };
        if posted.is_err() {
            // Nothing will come, so the next change has to try again.
            PENDING.store(false, Ordering::SeqCst);
        }
    }
}

/// True on battery power. A PC without a battery never is.
fn on_battery(ac_line: u8, battery_flag: u8) -> bool {
    const NO_BATTERY: u8 = 128;
    ac_line == 0 && battery_flag & NO_BATTERY == 0
}

fn battery_now() -> bool {
    let mut status = SYSTEM_POWER_STATUS::default();
    unsafe { GetSystemPowerStatus(&mut status) }.is_ok()
        && on_battery(status.ACLineStatus, status.BatteryFlag)
}

fn locked_now() -> Option<bool> {
    #[cfg(test)]
    if let Some(said) = *LOCK_QUERY.lock().unwrap() {
        return said;
    }
    query_lock()
}

/// What `SessionFlags` says: 0 locked, 1 unlocked, and anything else (the
/// documented 0xFFFFFFFF for "unknown" too) says nothing.
fn lock_from_flags(flags: i32) -> Option<bool> {
    match flags {
        0 => Some(true),
        1 => Some(false),
        _ => None,
    }
}

fn query_lock() -> Option<bool> {
    let mut buffer = PWSTR::null();
    let mut length = 0;
    let read = unsafe {
        WTSQuerySessionInformationW(
            None,
            WTS_CURRENT_SESSION,
            WTSSessionInfoEx,
            &mut buffer,
            &mut length,
        )
    };
    if read.is_err() || buffer.is_null() {
        return None;
    }
    // SAFETY: Windows returned a WTSINFOEXW of `length` bytes, freed below.
    let locked = unsafe {
        let info = buffer.0.cast::<WTSINFOEXW>();
        let whole = length as usize >= size_of::<WTSINFOEXW>();
        (whole && (*info).Level == 1)
            .then(|| lock_from_flags((*info).Data.WTSInfoExLevel1.SessionFlags))
            .flatten()
    };
    unsafe { WTSFreeMemory(buffer.0.cast()) };
    locked
}

/// Last known lock state, from a message or a query.
static LOCKED: AtomicBool = AtomicBool::new(false);

/// The lock state after a query: a failed one keeps the last known value.
fn lock_state(last: &AtomicBool, query: Option<bool>) -> bool {
    match query {
        Some(state) => {
            last.store(state, Ordering::SeqCst);
            state
        }
        None => last.load(Ordering::SeqCst),
    }
}

/// The state of the computer now. While a watcher exists, the lock state comes
/// from its messages. What Windows does not report counts as
/// "not locked", "screen on", "not remote" and "not on battery".
pub fn computer_now() -> Computer {
    Computer {
        locked: if ACTIVE.load(Ordering::SeqCst) {
            LOCKED.load(Ordering::SeqCst)
        } else {
            lock_state(&LOCKED, locked_now())
        },
        screen_off: SCREEN_OFF.load(Ordering::SeqCst),
        remote: unsafe { GetSystemMetrics(SM_REMOTESESSION) } != 0,
        on_battery: battery_now(),
    }
}

/// Whether a window is an overlay that people look through: click-through, or
/// layered with a constant alpha of 0. `alpha` is `None` when the window is
/// layered some other way, which says nothing about how it looks.
pub fn is_transparent(ex_style: u32, alpha: Option<u8>) -> bool {
    ex_style & WS_EX_TRANSPARENT.0 != 0 || (ex_style & WS_EX_LAYERED.0 != 0 && alpha == Some(0))
}

/// The lower case file name of a program.
fn program_of(path: &str) -> String {
    let name = Path::new(path).file_name();
    name.map(|n| n.to_string_lossy().to_lowercase())
        .unwrap_or_default()
}

/// Whether two programs are in the same folder, such as the app and its settings window.
fn same_folder(a: &str, b: &str) -> bool {
    let folder = |path: &str| {
        let parent = Path::new(path).parent()?.to_string_lossy().to_lowercase();
        (!parent.is_empty()).then_some(parent)
    };
    folder(a).is_some() && folder(a) == folder(b)
}

fn covers(area: Area, monitor: Area) -> bool {
    area.left <= monitor.left
        && area.top <= monitor.top
        && area.right >= monitor.right
        && area.bottom >= monitor.bottom
}

/// Whether a window belongs in the list. Tool windows are palettes and
/// tooltips unless they cover a whole display. `monitor` is only used for
/// them; without one, they are left out.
fn listed(ex_style: u32, area: Area, monitor: Option<Area>) -> bool {
    if area.right <= area.left || area.bottom <= area.top {
        return false;
    }
    let tool = ex_style & WS_EX_TOOLWINDOW.0 != 0 && ex_style & WS_EX_APPWINDOW.0 == 0;
    !tool || monitor.is_some_and(|monitor| covers(area, monitor))
}

#[derive(Clone, Debug, PartialEq)]
struct Program {
    name: String,
    ours: bool,
}

/// What is known about the processes seen in one listing.
#[derive(Default)]
struct Programs {
    known: HashMap<u32, Option<Program>>,
}

impl Programs {
    /// Looks a process up once; `open` runs only for a process not seen yet.
    /// One that cannot be opened is remembered too.
    fn get(&mut self, pid: u32, open: impl FnOnce(u32) -> Option<Program>) -> Option<Program> {
        self.known.entry(pid).or_insert_with(|| open(pid)).clone()
    }
}

/// The program of a process, or `None` if Windows does not let us look, as for
/// protected and elevated processes.
fn open_program(pid: u32, own_path: &str) -> Option<Program> {
    let path = unsafe {
        let process = OpenProcess(PROCESS_QUERY_LIMITED_INFORMATION, false, pid).ok()?;
        let path = image_path_of(process);
        let _ = CloseHandle(process);
        path?
    };
    let ours = pid == unsafe { GetCurrentProcessId() } || same_folder(&path, own_path);
    Some(Program {
        name: program_of(&path),
        ours,
    })
}

/// The path of a process's program, as Windows gives it for every process.
fn image_path_of(process: HANDLE) -> Option<String> {
    let mut buffer = [0u16; 2048];
    let mut length = buffer.len() as u32;
    unsafe {
        QueryFullProcessImageNameW(
            process,
            PROCESS_NAME_WIN32,
            PWSTR(buffer.as_mut_ptr()),
            &mut length,
        )
    }
    .ok()?;
    Some(String::from_utf16_lossy(&buffer[..length as usize]))
}

/// Where our own program is, written the way Windows writes the path of every
/// other process. `current_exe` keeps junctions and other aliases we were
/// started through, which would never match.
fn own_path() -> String {
    image_path_of(unsafe { GetCurrentProcess() })
        .or_else(|| {
            std::env::current_exe()
                .ok()
                .map(|p| p.to_string_lossy().into_owned())
        })
        .unwrap_or_default()
}

fn class_of(hwnd: HWND) -> String {
    let mut name = [0u16; 64];
    let length = unsafe { GetClassNameW(hwnd, &mut name) }.max(0) as usize;
    String::from_utf16_lossy(&name[..length])
}

fn process_of(hwnd: HWND) -> u32 {
    let mut pid = 0;
    unsafe { GetWindowThreadProcessId(hwnd, Some(&mut pid)) };
    pid
}

/// The process of the app inside a Store app's frame window.
fn framed_process(frame: HWND) -> Option<u32> {
    unsafe extern "system" fn find(child: HWND, found: LPARAM) -> BOOL {
        // SAFETY: `found` is the Option passed to EnumChildWindows below.
        let found = unsafe { &mut *(found.0 as *mut Option<u32>) };
        if class_of(child) == "Windows.UI.Core.CoreWindow" {
            *found = Some(process_of(child));
            return false.into();
        }
        true.into()
    }
    let mut found = None;
    let _ = unsafe { EnumChildWindows(Some(frame), Some(find), LPARAM(&raw mut found as isize)) };
    found.filter(|&pid| pid != process_of(frame))
}

fn rect_area(r: RECT) -> Area {
    Area {
        left: r.left,
        top: r.top,
        right: r.right,
        bottom: r.bottom,
    }
}

/// The visible frame, without the invisible resize border of Windows 10 and 11.
fn frame_of(hwnd: HWND) -> Option<Area> {
    let mut r = RECT::default();
    let size = size_of::<RECT>() as u32;
    let framed = unsafe {
        DwmGetWindowAttribute(hwnd, DWMWA_EXTENDED_FRAME_BOUNDS, (&raw mut r).cast(), size)
    };
    if framed.is_err() {
        unsafe { GetWindowRect(hwnd, &mut r) }.ok()?;
    }
    Some(rect_area(r))
}

/// The display a window is on, or `None` if Windows does not say.
fn monitor_of(hwnd: HWND) -> Option<Area> {
    let mut info = MONITORINFO {
        cbSize: size_of::<MONITORINFO>() as u32,
        ..Default::default()
    };
    let monitor = unsafe { MonitorFromWindow(hwnd, MONITOR_DEFAULTTONEAREST) };
    unsafe { GetMonitorInfoW(monitor, &mut info) }
        .as_bool()
        .then(|| rect_area(info.rcMonitor))
}

/// The constant alpha of a layered window, if it has one.
fn alpha_of(hwnd: HWND) -> Option<u8> {
    let (mut alpha, mut flags) = (0u8, LAYERED_WINDOW_ATTRIBUTES_FLAGS(0));
    unsafe { GetLayeredWindowAttributes(hwnd, None, Some(&mut alpha), Some(&mut flags)) }.ok()?;
    (flags.0 & LWA_ALPHA.0 != 0).then_some(alpha)
}

struct Scan {
    windows: Vec<AppWindow>,
    programs: Programs,
    own_path: String,
}

impl Scan {
    fn program(&mut self, pid: u32) -> Option<Program> {
        let own = &self.own_path;
        self.programs.get(pid, |pid| open_program(pid, own))
    }

    fn describe(&mut self, hwnd: HWND) -> Option<AppWindow> {
        if !unsafe { IsWindowVisible(hwnd) }.as_bool() {
            return None;
        }
        // The desktop and the taskbars are not apps.
        let class = class_of(hwnd);
        if matches!(
            class.as_str(),
            "Progman" | "WorkerW" | "Shell_TrayWnd" | "Shell_SecondaryTrayWnd"
        ) {
            return None;
        }
        let ex_style = unsafe { GetWindowLongPtrW(hwnd, GWL_EXSTYLE) } as u32;
        let area = frame_of(hwnd)?;
        let tool = ex_style & WS_EX_TOOLWINDOW.0 != 0;
        if !listed(ex_style, area, tool.then(|| monitor_of(hwnd)).flatten()) {
            return None;
        }
        let mut cloaked = 0u32;
        let _ = unsafe { DwmGetWindowAttribute(hwnd, DWMWA_CLOAKED, (&raw mut cloaked).cast(), 4) };
        let alpha = (ex_style & WS_EX_LAYERED.0 != 0)
            .then(|| alpha_of(hwnd))
            .flatten();

        let mut program = self.program(process_of(hwnd));
        // Every Store app sits in a frame of ApplicationFrameHost.
        if program
            .as_ref()
            .is_some_and(|p| p.name == "applicationframehost.exe")
            && let Some(real) = framed_process(hwnd).and_then(|pid| self.program(pid))
        {
            program = Some(real);
        }
        let program = program.unwrap_or(Program {
            name: String::new(),
            ours: false,
        });
        Some(AppWindow {
            area,
            program: program.name,
            minimized: unsafe { IsIconic(hwnd) }.as_bool(),
            cloaked: cloaked != 0,
            transparent: is_transparent(ex_style, alpha),
            ours: program.ours,
        })
    }
}

/// The foreground window's program (lower case) and window class. Titles
/// are never read.
pub fn foreground() -> Option<(String, String)> {
    let hwnd = unsafe { GetForegroundWindow() };
    if hwnd.is_invalid() {
        return None;
    }
    let mut pid = 0;
    unsafe { GetWindowThreadProcessId(hwnd, Some(&mut pid)) };
    let program = open_program(pid, "")?.name;
    let mut class = [0u16; 256];
    let n = unsafe { GetClassNameW(hwnd, &mut class) } as usize;
    Some((program, String::from_utf16_lossy(class.get(..n)?)))
}

/// The visible top-level windows that can cover the desktop. Window titles are
/// never read.
pub fn app_windows() -> Vec<AppWindow> {
    unsafe extern "system" fn collect(hwnd: HWND, scan: LPARAM) -> BOOL {
        // SAFETY: `scan` is the Scan passed to EnumWindows below.
        let scan = unsafe { &mut *(scan.0 as *mut Scan) };
        let described = scan.describe(hwnd);
        scan.windows.extend(described);
        true.into()
    }
    let own_path = own_path();
    let mut scan = Scan {
        windows: Vec::new(),
        programs: Programs::default(),
        own_path,
    };
    let _ = unsafe { EnumWindows(Some(collect), LPARAM(&raw mut scan as isize)) };
    scan.windows
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::sync::Mutex;
    use std::time::{Duration, Instant};
    use windows::Win32::Foundation::COLORREF;
    use windows::core::w;

    /// Hooks, the timer and the registrations exist once per process.
    static ONE_AT_A_TIME: Mutex<()> = Mutex::new(());

    fn lock() -> std::sync::MutexGuard<'static, ()> {
        ONE_AT_A_TIME.lock().unwrap_or_else(|e| e.into_inner())
    }

    const NO_AREA: Area = Area {
        left: 0,
        top: 0,
        right: 0,
        bottom: 0,
    };
    const MONITOR: Area = Area {
        left: 0,
        top: 0,
        right: 1920,
        bottom: 1080,
    };

    #[test]
    fn transparent_windows() {
        let (layered, click_through) = (WS_EX_LAYERED.0, WS_EX_TRANSPARENT.0);
        assert!(is_transparent(click_through, None));
        assert!(is_transparent(click_through | layered, Some(255)));
        assert!(is_transparent(layered, Some(0)));
        assert!(!is_transparent(layered, Some(255)));
        assert!(!is_transparent(layered, Some(128)));
        // Layered another way: the alpha is unknown, so the window is real.
        assert!(!is_transparent(layered, None));
        assert!(!is_transparent(0, None));
        // An alpha only means something for a layered window.
        assert!(!is_transparent(0, Some(0)));
    }

    #[test]
    fn battery_needs_a_battery_and_no_mains() {
        // ACLineStatus: 0 offline, 1 online, 255 unknown. Flag 128: no battery.
        assert!(on_battery(0, 1));
        assert!(on_battery(0, 0));
        assert!(!on_battery(1, 8));
        assert!(!on_battery(0, 128), "a desktop PC without a battery");
        assert!(!on_battery(255, 255));
        assert!(!on_battery(255, 0));
    }

    #[test]
    fn program_is_the_lower_case_file_name() {
        assert_eq!(
            program_of(r"C:\Program Files\Some App\Game.EXE"),
            "game.exe"
        );
        assert_eq!(program_of("notepad.exe"), "notepad.exe");
        assert_eq!(program_of(""), "");
    }

    #[test]
    fn same_folder_ignores_case_and_file() {
        assert!(same_folder(
            r"C:\Apps\Wall\core.exe",
            r"c:\apps\wall\Settings.exe"
        ));
        assert!(!same_folder(
            r"C:\Apps\Wall\core.exe",
            r"C:\Apps\Other\core.exe"
        ));
        assert!(!same_folder(
            r"C:\Apps\Wall\core.exe",
            r"C:\Apps\Wall\sub\x.exe"
        ));
        assert!(!same_folder("", ""));
    }

    #[test]
    fn tool_windows_count_only_when_they_cover_a_display() {
        let (tool, app) = (WS_EX_TOOLWINDOW.0, WS_EX_APPWINDOW.0);
        let small = Area {
            left: 10,
            top: 10,
            right: 200,
            bottom: 100,
        };
        assert!(listed(0, small, Some(MONITOR)));
        assert!(!listed(tool, small, Some(MONITOR)));
        assert!(listed(tool | app, small, Some(MONITOR)));
        assert!(listed(tool, MONITOR, Some(MONITOR)));
        let larger = Area {
            left: -8,
            top: -8,
            right: 1928,
            bottom: 1088,
        };
        assert!(listed(tool, larger, Some(MONITOR)));
        let almost = Area {
            right: 1919,
            ..MONITOR
        };
        assert!(!listed(tool, almost, Some(MONITOR)));
        // A display that cannot be found gives no reason to list a tool window,
        // however small and wherever it is.
        let at_origin = Area {
            left: 0,
            top: 0,
            right: 100,
            bottom: 100,
        };
        assert!(!listed(tool, at_origin, None));
        assert!(listed(0, at_origin, None));
        // No area, no window.
        assert!(!listed(0, NO_AREA, Some(MONITOR)));
    }

    #[test]
    fn only_whole_top_level_windows_are_relevant() {
        let (window, caret, cursor) = (OBJID_WINDOW.0, OBJID_CARET.0, OBJID_CURSOR.0);
        assert!(relevant(window, 0, true));
        assert!(!relevant(window, 0, false), "a child window");
        assert!(!relevant(window, 3, true), "a part of a window");
        assert!(!relevant(caret, 0, true));
        assert!(!relevant(cursor, 0, true));
    }

    #[test]
    fn a_process_is_opened_once_for_all_its_windows() {
        let mut programs = Programs::default();
        let mut opened = Vec::new();
        let mut open = |pid: u32| {
            opened.push(pid);
            (pid != 9).then(|| Program {
                name: format!("p{pid}.exe"),
                ours: false,
            })
        };
        for _ in 0..3 {
            let program = programs.get(5, &mut open);
            assert_eq!(program.unwrap().name, "p5.exe");
        }
        // One that cannot be opened is remembered too.
        for _ in 0..3 {
            assert_eq!(programs.get(9, &mut open), None);
        }
        assert_eq!(opened, [5, 9]);
    }

    // ---- windows of this test process ----

    thread_local! {
        /// The watcher the procedure hands messages to, while `pump` runs.
        static CURRENT: std::cell::Cell<*const Watcher> = const { std::cell::Cell::new(std::ptr::null()) };
        static HEARD: std::cell::RefCell<Vec<(Event, Instant)>> = const { std::cell::RefCell::new(Vec::new()) };
        /// Power settings that arrived, as Windows sent them.
        static POWER: std::cell::RefCell<Vec<windows::core::GUID>> = const { std::cell::RefCell::new(Vec::new()) };
    }

    /// Like the controller's window procedure: power, display and settings
    /// messages are sent here directly and never reach a message loop.
    unsafe extern "system" fn proc(
        h: HWND,
        m: u32,
        w: WPARAM,
        l: LPARAM,
    ) -> windows::Win32::Foundation::LRESULT {
        let watcher = CURRENT.get();
        if !watcher.is_null() {
            if m == WM_POWERBROADCAST && w.0 == PBT_POWERSETTINGCHANGE {
                let guid = unsafe { (*(l.0 as *const POWERBROADCAST_SETTING)).PowerSetting };
                POWER.with_borrow_mut(|p| p.push(guid));
            }
            // SAFETY: set by `pump`, which outlives every message it dispatches.
            if let Some(e) = unsafe { &*watcher }.translate(m, w.0, l.0) {
                HEARD.with_borrow_mut(|heard| heard.push((e, Instant::now())));
            }
        }
        unsafe { DefWindowProcW(h, m, w, l) }
    }

    /// Far outside every display, so nothing is ever seen.
    const FAR: i32 = -30_000;

    fn make_window(ex: WINDOW_EX_STYLE, style: WINDOW_STYLE, size: i32) -> HWND {
        use windows::Win32::System::LibraryLoader::GetModuleHandleW;
        // Otherwise Windows scales the positions and sizes.
        crate::enable_dpi_awareness().unwrap();
        let module = unsafe { GetModuleHandleW(None) }.unwrap().into();
        let class = WNDCLASSW {
            lpfnWndProc: Some(proc),
            hInstance: module,
            lpszClassName: w!("WatcherTestWindow"),
            ..Default::default()
        };
        unsafe { RegisterClassW(&class) };
        unsafe {
            CreateWindowExW(
                ex | WS_EX_NOACTIVATE,
                class.lpszClassName,
                None,
                style,
                FAR,
                FAR,
                size,
                size,
                None,
                None,
                Some(module),
                None,
            )
        }
        .unwrap()
    }

    /// Never shown, for the message queue only.
    fn message_window() -> HWND {
        make_window(WINDOW_EX_STYLE(0), WS_POPUP, 10)
    }

    /// Runs this thread's messages for `ms`, through the window procedure,
    /// and gives back what `watcher` made of them, with the time each came.
    fn pump(watcher: &Watcher, _hwnd: HWND, ms: u64) -> Vec<(Event, Duration)> {
        let start = Instant::now();
        HEARD.with_borrow_mut(Vec::clear);
        POWER.with_borrow_mut(Vec::clear);
        CURRENT.set(watcher);
        while start.elapsed() < Duration::from_millis(ms) {
            let mut message = MSG::default();
            while unsafe { PeekMessageW(&mut message, None, 0, 0, PM_REMOVE) }.as_bool() {
                unsafe { DispatchMessageW(&message) };
            }
            std::thread::sleep(Duration::from_millis(5));
        }
        CURRENT.set(std::ptr::null());
        HEARD
            .take()
            .into_iter()
            .map(|(e, at)| (e, at - start))
            .collect()
    }

    /// A watcher whose hooks do not start the timer, so that only the changes
    /// a test makes itself count; the desktop is never quiet.
    fn quiet_watch(hwnd: HWND) -> Watcher {
        let watcher = watch(hwnd.0 as isize).unwrap();
        HOOKS_OFF.store(true, Ordering::SeqCst);
        watcher
    }

    /// Like `pump`, but only the merged changes of windows.
    fn pump_windows(watcher: &Watcher, hwnd: HWND, ms: u64) -> Vec<(Event, Duration)> {
        let mut events = pump(watcher, hwnd, ms);
        events.retain(|(e, _)| *e == Event::WindowsChanged);
        events
    }

    #[test]
    fn many_changes_make_one_event_after_500_ms() {
        let _one = lock();
        let hwnd = message_window();
        let watcher = quiet_watch(hwnd);
        let start = Instant::now();
        for _ in 0..200 {
            request_merge();
            std::thread::sleep(Duration::from_millis(1));
        }
        let spent = start.elapsed();
        let events = pump_windows(&watcher, hwnd, 900);
        assert_eq!(events.len(), 1, "{events:?}");
        assert_eq!(events[0].0, Event::WindowsChanged);
        // Later changes did not restart the timer: it ran out 500 ms after the first.
        assert!(
            spent + events[0].1 < Duration::from_millis(1100),
            "{spent:?} {events:?}"
        );
        assert!(start.elapsed() >= Duration::from_millis(480));
        // Quiet afterwards.
        assert!(pump_windows(&watcher, hwnd, 700).is_empty());
        drop(watcher);
        unsafe { DestroyWindow(hwnd) }.unwrap();
    }

    #[test]
    fn a_change_during_handling_is_not_lost() {
        let _one = lock();
        let hwnd = message_window();
        let watcher = quiet_watch(hwnd);
        request_merge();
        // Wait for the timer message, hand it over, and change at once.
        let mut message = MSG::default();
        let give_up = Instant::now() + Duration::from_secs(2);
        let first = loop {
            if Instant::now() > give_up {
                break None;
            }
            if unsafe { PeekMessageW(&mut message, None, WM_TIMER, WM_TIMER, PM_REMOVE) }.as_bool()
            {
                break watcher.translate(message.message, message.wParam.0, message.lParam.0);
            }
            std::thread::sleep(Duration::from_millis(5));
        };
        assert_eq!(first, Some(Event::WindowsChanged));
        request_merge();
        let events = pump_windows(&watcher, hwnd, 900);
        assert_eq!(events.len(), 1, "{events:?}");
        drop(watcher);
        unsafe { DestroyWindow(hwnd) }.unwrap();
    }

    #[test]
    fn dropping_removes_the_timer_and_the_registrations() {
        let _one = lock();
        let hwnd = message_window();
        let watcher = quiet_watch(hwnd);
        assert!(LIVE.load(std::sync::atomic::Ordering::SeqCst) > 0);
        request_merge();
        drop(watcher);
        assert_eq!(LIVE.load(std::sync::atomic::Ordering::SeqCst), 0);
        // The timer is gone and later changes are ignored.
        request_merge();
        std::thread::sleep(Duration::from_millis(700));
        let mut message = MSG::default();
        let timer =
            unsafe { PeekMessageW(&mut message, Some(hwnd), WM_TIMER, WM_TIMER, PM_REMOVE) };
        assert!(!timer.as_bool());
        // And a new watcher can follow.
        let again = watch(hwnd.0 as isize).unwrap();
        drop(again);
        unsafe { DestroyWindow(hwnd) }.unwrap();
    }

    #[test]
    fn a_failed_watch_leaves_nothing_behind() {
        let _one = lock();
        // No window: the session registration is refused after the hooks are set.
        assert!(watch(0).is_err());
        assert_eq!(LIVE.load(std::sync::atomic::Ordering::SeqCst), 0);
        let hwnd = message_window();
        assert!(watch(hwnd.0 as isize).is_ok());
        assert_eq!(LIVE.load(std::sync::atomic::Ordering::SeqCst), 0);
        unsafe { DestroyWindow(hwnd) }.unwrap();
    }

    #[test]
    fn only_one_watcher_at_a_time() {
        let _one = lock();
        let hwnd = message_window();
        let first = watch(hwnd.0 as isize).unwrap();
        assert!(watch(hwnd.0 as isize).is_err());
        drop(first);
        unsafe { DestroyWindow(hwnd) }.unwrap();
    }

    #[test]
    fn messages_become_events() {
        let _one = lock();
        let hwnd = message_window();
        let watcher = watch(hwnd.0 as isize).unwrap();
        let t = |m: u32, w: usize, l: isize| watcher.translate(m, w, l);
        assert_eq!(t(WM_DISPLAYCHANGE, 32, 0), Some(Event::DisplaysChanged));
        assert_eq!(
            t(0x02E0, 0, 0),
            Some(Event::DisplaysChanged),
            "WM_DPICHANGED"
        );
        assert_eq!(
            t(WM_SETTINGCHANGE, SPI_SETWORKAREA.0 as usize, 0),
            Some(Event::DisplaysChanged)
        );
        assert_eq!(
            t(WM_SETTINGCHANGE, SPI_SETDESKWALLPAPER.0 as usize, 0),
            None
        );
        assert_eq!(t(WM_NULL, 0, 0), None);
        assert_eq!(t(WM_TIMER, MERGE_TIMER_ID + 1, 0), None, "another timer");
        let restarted = crate::taskbar_created_message().unwrap();
        assert_eq!(t(restarted, 0, 0), Some(Event::ExplorerRestarted));
        // Remote connections and the like: the state is read again. Lock and
        // unlock state themselves (see `lock_messages_state_the_lock`).
        let now = computer_now();
        for what in [3usize, 4, 1, 2] {
            assert_eq!(
                t(0x02B1, what, 1),
                Some(Event::ComputerChanged(now)),
                "{what}"
            );
        }
        drop(watcher);
        unsafe { DestroyWindow(hwnd) }.unwrap();
    }

    /// A power setting message as Windows builds it.
    fn power_setting(guid: windows::core::GUID, value: u32) -> Vec<u8> {
        let mut bytes = Vec::new();
        bytes.extend_from_slice(&guid.data1.to_le_bytes());
        bytes.extend_from_slice(&guid.data2.to_le_bytes());
        bytes.extend_from_slice(&guid.data3.to_le_bytes());
        bytes.extend_from_slice(&guid.data4);
        bytes.extend_from_slice(&4u32.to_le_bytes());
        bytes.extend_from_slice(&value.to_le_bytes());
        bytes
    }

    #[test]
    fn power_messages_carry_the_screen_state() {
        use windows::Win32::System::SystemServices::{
            GUID_ACDC_POWER_SOURCE, GUID_CONSOLE_DISPLAY_STATE,
        };
        let _one = lock();
        let hwnd = message_window();
        let watcher = watch(hwnd.0 as isize).unwrap();
        assert!(!computer_now().screen_off);
        let setting = |guid, value| {
            let bytes = power_setting(guid, value);
            watcher.translate(0x0218, 0x8013, bytes.as_ptr() as isize)
        };
        for (value, off) in [(0, true), (1, false), (2, false), (0, true)] {
            let event = setting(GUID_CONSOLE_DISPLAY_STATE, value).unwrap();
            let Event::ComputerChanged(c) = event else {
                panic!("{event:?}")
            };
            assert_eq!(c.screen_off, off, "value {value}");
            assert_eq!(computer_now().screen_off, off);
        }
        // The power source is read again, whatever the message says.
        let Some(Event::ComputerChanged(c)) = setting(GUID_ACDC_POWER_SOURCE, 1) else {
            panic!()
        };
        assert_eq!(c, computer_now());
        // Waking up from sleep.
        for what in [0x12usize, 7] {
            assert!(matches!(
                watcher.translate(0x0218, what, 0),
                Some(Event::ComputerChanged(_))
            ));
        }
        // A watcher that goes forgets what it was told.
        drop(watcher);
        assert!(!computer_now().screen_off);
        unsafe { DestroyWindow(hwnd) }.unwrap();
    }

    #[test]
    fn computer_is_known_before_any_event() {
        let _one = lock();
        let now = computer_now();
        assert!(!now.screen_off);
        assert!(!now.locked, "this test runs in a signed-in session");
        assert_eq!(now, computer_now());
    }

    #[test]
    fn listing_filters_and_describes_windows() {
        let _one = lock();
        let shown = WS_POPUP | WS_VISIBLE;
        let (layered, tool) = (WS_EX_LAYERED, WS_EX_TOOLWINDOW);
        let plain = make_window(WINDOW_EX_STYLE(0), shown, 101);
        let hidden = make_window(WINDOW_EX_STYLE(0), WS_POPUP, 102);
        let a_tool = make_window(tool, shown, 103);
        let see_through = make_window(layered, shown, 104);
        unsafe { SetLayeredWindowAttributes(see_through, COLORREF(0), 0, LWA_ALPHA) }.unwrap();
        let solid = make_window(layered, shown, 105);
        unsafe { SetLayeredWindowAttributes(solid, COLORREF(0), 255, LWA_ALPHA) }.unwrap();
        // Layered, but without constant alpha set.
        let other_way = make_window(layered, shown, 106);
        let click_through = make_window(WS_EX_TRANSPARENT, shown, 107);

        let listed = app_windows();
        let find = |size: i32| listed.iter().find(|w| w.area.right - w.area.left == size);
        let ours = |w: &AppWindow| w.ours && w.program.ends_with(".exe");
        assert!(ours(find(101).unwrap()));
        assert!(!find(101).unwrap().transparent);
        assert!(find(102).is_none(), "not visible");
        assert!(find(103).is_none(), "tool window");
        assert!(find(104).unwrap().transparent);
        assert!(!find(105).unwrap().transparent);
        assert!(!find(106).unwrap().transparent);
        assert!(find(107).unwrap().transparent);
        let w = find(101).unwrap();
        assert_eq!((w.area.left, w.area.top), (FAR, FAR));
        assert!(!w.minimized);
        // No program can be called "ours" unless it is.
        assert!(w.program == program_of(&std::env::current_exe().unwrap().to_string_lossy()));
        for h in [
            plain,
            hidden,
            a_tool,
            see_through,
            solid,
            other_way,
            click_through,
        ] {
            unsafe { DestroyWindow(h) }.unwrap();
        }
    }

    #[test]
    fn other_programs_are_listed_without_our_mark() {
        let _one = lock();
        let listed = app_windows();
        assert!(
            listed
                .iter()
                .all(|w| w.area.right > w.area.left && w.area.bottom > w.area.top),
            "windows without area are left out"
        );
        // Names are lower case and never a path.
        assert!(
            listed
                .iter()
                .all(|w| w.program == w.program.to_lowercase() && !w.program.contains('\\'))
        );
        assert!(
            listed
                .iter()
                .all(|w| !w.ours || w.program.ends_with(".exe"))
        );
        // The desktop and the taskbar are not apps. Some other program must exist.
        assert!(!listed.iter().any(|w| w.area.left == w.area.right));
    }

    #[test]
    fn windows_sends_the_display_state_and_power_source_on_registration() {
        use windows::Win32::System::SystemServices::{
            GUID_ACDC_POWER_SOURCE, GUID_CONSOLE_DISPLAY_STATE,
        };
        let _one = lock();
        let hwnd = message_window();
        let watcher = watch(hwnd.0 as isize).unwrap();
        let events = pump(&watcher, hwnd, 1500);
        let sent = POWER.take();
        assert!(sent.contains(&GUID_CONSOLE_DISPLAY_STATE), "{sent:?}");
        assert!(sent.contains(&GUID_ACDC_POWER_SOURCE), "{sent:?}");
        let computer = events
            .iter()
            .filter(|(e, _)| matches!(e, Event::ComputerChanged(_)));
        assert!(computer.count() >= 2, "{events:?}");
        assert!(
            !computer_now().screen_off,
            "this test runs with the screen on"
        );
        drop(watcher);
        unsafe { DestroyWindow(hwnd) }.unwrap();
    }

    #[test]
    fn lock_messages_state_the_lock() {
        let _one = lock();
        let hwnd = message_window();
        let watcher = watch(hwnd.0 as isize).unwrap();
        let now = computer_now();
        let lock = watcher.translate(WM_WTSSESSION_CHANGE, WTS_SESSION_LOCK, 1);
        assert_eq!(
            lock,
            Some(Event::ComputerChanged(Computer {
                locked: true,
                ..now
            }))
        );
        let unlock = watcher.translate(WM_WTSSESSION_CHANGE, WTS_SESSION_UNLOCK, 1);
        assert_eq!(
            unlock,
            Some(Event::ComputerChanged(Computer {
                locked: false,
                ..now
            }))
        );
        drop(watcher);
        unsafe { DestroyWindow(hwnd) }.unwrap();
    }

    #[test]
    fn a_failed_lock_query_keeps_the_last_value() {
        let last = AtomicBool::new(false);
        assert!(!lock_state(&last, None), "starts unlocked");
        assert!(lock_state(&last, Some(true)));
        assert!(lock_state(&last, None));
        assert!(!lock_state(&last, Some(false)));
        assert!(!lock_state(&last, None));
    }

    #[test]
    fn the_lock_can_be_read() {
        let _one = lock();
        assert_eq!(
            locked_now(),
            Some(false),
            "this test runs in a signed-in session"
        );
    }

    #[test]
    fn a_change_that_cannot_be_timed_is_not_stuck() {
        let _one = lock();
        // A window that does not exist: neither SetTimer nor PostMessage can work.
        LISTENER.store(0x7FFF_FFF0, Ordering::SeqCst);
        request_merge();
        assert!(!PENDING.load(Ordering::SeqCst));
        LISTENER.store(0, Ordering::SeqCst);
    }

    #[test]
    fn waking_up_asks_windows_for_the_display_state_again() {
        let _one = lock();
        let hwnd = message_window();
        let watcher = watch(hwnd.0 as isize).unwrap();
        pump(&watcher, hwnd, 800);
        let registered = LIVE.load(Ordering::SeqCst);
        // The "on" message was missed: the screen looks off.
        let bytes = power_setting(
            windows::Win32::System::SystemServices::GUID_CONSOLE_DISPLAY_STATE,
            0,
        );
        watcher.translate(
            WM_POWERBROADCAST,
            PBT_POWERSETTINGCHANGE,
            bytes.as_ptr() as isize,
        );
        assert!(computer_now().screen_off);
        watcher.translate(WM_POWERBROADCAST, PBT_APMRESUMEAUTOMATIC, 0);
        // Windows reports the state when a window registers, which fixes it.
        pump(&watcher, hwnd, 1000);
        assert!(!computer_now().screen_off);
        assert_eq!(
            LIVE.load(Ordering::SeqCst),
            registered,
            "none is added or lost"
        );
        drop(watcher);
        assert_eq!(LIVE.load(Ordering::SeqCst), 0);
        unsafe { DestroyWindow(hwnd) }.unwrap();
    }

    #[test]
    fn the_hooks_listen_to_the_right_events() {
        assert_eq!(
            HOOK_RANGES,
            [
                (0x0003, 0x0003), // foreground
                (0x000B, 0x000B), // end of move or resize
                (0x0016, 0x0017), // minimize start and end
                (0x8001, 0x8003), // destroy, create, show, hide
                (0x800B, 0x800B), // location change
                (0x8017, 0x8018), // cloak and uncloak
            ]
        );
    }

    #[test]
    fn every_hook_and_registration_is_counted() {
        let _one = lock();
        let hwnd = message_window();
        let watcher = watch(hwnd.0 as isize).unwrap();
        // The hooks, the display and power source settings, and the session.
        assert_eq!(
            LIVE.load(Ordering::SeqCst) as usize,
            HOOK_RANGES.len() + 2 + 1
        );
        drop(watcher);
        assert_eq!(LIVE.load(Ordering::SeqCst), 0);
        unsafe { DestroyWindow(hwnd) }.unwrap();
    }

    /// Run by `hooks_see_windows_of_other_programs` as another process, which
    /// is the only way to get events: the hooks skip our own process.
    #[test]
    #[ignore = "started by another test"]
    fn show_hide_minimize_and_destroy_child() {
        use std::io::{BufRead, Write};
        // Far away, see-through, click-through, a tool window (so not in the
        // taskbar) and never activated.
        let ex = WS_EX_LAYERED | WS_EX_TRANSPARENT | WS_EX_TOOLWINDOW;
        let hwnd = make_window(ex, WS_POPUP, 120);
        unsafe { SetLayeredWindowAttributes(hwnd, COLORREF(0), 0, LWA_ALPHA) }.unwrap();
        println!("CHILD-WINDOW {}", hwnd.0 as isize);
        std::io::stdout().flush().unwrap();
        let (send, receive) = std::sync::mpsc::channel();
        std::thread::spawn(move || {
            for line in std::io::stdin().lock().lines() {
                let Ok(line) = line else { break };
                let _ = send.send(line);
            }
            // The parent is gone.
            let _ = send.send("destroy".to_string());
        });
        loop {
            let mut message = MSG::default();
            while unsafe { PeekMessageW(&mut message, None, 0, 0, PM_REMOVE) }.as_bool() {
                unsafe { DispatchMessageW(&message) };
            }
            match receive.try_recv().as_deref() {
                Ok("show") => unsafe { _ = ShowWindow(hwnd, SW_SHOWNOACTIVATE) },
                Ok("hide") => unsafe { _ = ShowWindow(hwnd, SW_HIDE) },
                Ok("minimize") => unsafe { _ = ShowWindow(hwnd, SW_SHOWMINNOACTIVE) },
                Ok("destroy") => {
                    unsafe { DestroyWindow(hwnd) }.unwrap();
                    println!("CHILD-DONE");
                    return;
                }
                _ => {
                    std::thread::sleep(Duration::from_millis(5));
                    continue;
                }
            }
            println!("CHILD-DID");
            std::io::stdout().flush().unwrap();
        }
    }

    #[test]
    fn hooks_see_windows_of_other_programs() {
        use std::io::{BufRead, BufReader, Write};
        use std::process::{Command, Stdio};
        let _one = lock();
        let hwnd = message_window();
        let watcher = watch(hwnd.0 as isize).unwrap();
        let exe = std::env::current_exe().unwrap();
        let mut child = Command::new(exe)
            .args(["--ignored", "--exact", "--nocapture"])
            .arg("watcher::tests::show_hide_minimize_and_destroy_child")
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .spawn()
            .unwrap();
        let mut lines = BufReader::new(child.stdout.take().unwrap()).lines();
        let mut stdin = child.stdin.take().unwrap();
        let mut theirs = None;
        for line in lines.by_ref() {
            let line = line.unwrap();
            if let Some(h) = line.strip_prefix("CHILD-WINDOW ") {
                theirs = Some(h.parse::<isize>().unwrap());
                break;
            }
        }
        let theirs = theirs.expect("the other program made its window");
        // The child answers every command, so a stage never runs into the next.
        for (command, wanted) in [
            ("show", EVENT_OBJECT_SHOW),
            ("hide", EVENT_OBJECT_HIDE),
            ("show", EVENT_OBJECT_SHOW),
            ("minimize", EVENT_SYSTEM_MINIMIZESTART),
            ("destroy", EVENT_OBJECT_DESTROY),
        ] {
            pump(&watcher, hwnd, 700); // let earlier events end
            SEEN.lock().unwrap().clear();
            writeln!(stdin, "{command}").unwrap();
            stdin.flush().unwrap();
            let events = pump(&watcher, hwnd, 1200);
            let seen = SEEN.lock().unwrap().clone();
            assert!(seen.contains(&(wanted, theirs)), "{command}: {seen:x?}");
            assert!(
                events.iter().any(|(e, _)| *e == Event::WindowsChanged),
                "{command}: {events:?}"
            );
        }
        let _ = child.wait();
        drop(watcher);
        unsafe { DestroyWindow(hwnd) }.unwrap();
    }

    /// Run by `our_own_path_agrees_with_windows_under_an_alias` through a junction.
    #[test]
    #[ignore = "started by another test"]
    fn own_path_child() {
        let via_windows = image_path_of(unsafe { GetCurrentProcess() }).unwrap();
        assert!(
            same_folder(&own_path(), &via_windows),
            "{} against {via_windows}",
            own_path()
        );
    }

    #[test]
    fn our_own_path_agrees_with_windows_under_an_alias() {
        let exe = std::env::current_exe().unwrap();
        let folder = tempfile::tempdir().unwrap();
        let alias = folder.path().join("alias");
        let made = std::process::Command::new("cmd")
            .args(["/C", "mklink", "/J"])
            .arg(&alias)
            .arg(exe.parent().unwrap())
            .output()
            .unwrap();
        assert!(made.status.success(), "{made:?}");
        let ran = std::process::Command::new(alias.join(exe.file_name().unwrap()))
            .args(["--ignored", "--exact", "watcher::tests::own_path_child"])
            .output();
        // Only the link is removed, never what it points to.
        std::fs::remove_dir(&alias).unwrap();
        let ran = ran.unwrap();
        assert!(
            ran.status.success(),
            "{}",
            String::from_utf8_lossy(&ran.stdout)
        );
    }

    #[test]
    fn a_late_lock_query_does_not_undo_a_lock_message() {
        let _one = lock();
        let hwnd = message_window();
        let watcher = watch(hwnd.0 as isize).unwrap();
        let said = |state| *LOCK_QUERY.lock().unwrap() = Some(state);
        let setting = |guid, value| {
            let bytes = power_setting(guid, value);
            watcher.translate(
                WM_POWERBROADCAST,
                PBT_POWERSETTINGCHANGE,
                bytes.as_ptr() as isize,
            )
        };
        let power = windows::Win32::System::SystemServices::GUID_ACDC_POWER_SOURCE;
        for (message, state) in [(WTS_SESSION_UNLOCK, false), (WTS_SESSION_LOCK, true)] {
            watcher.translate(WM_WTSSESSION_CHANGE, message, 1);
            // The query still gives the old answer.
            said(Some(!state));
            assert_eq!(computer_now().locked, state);
            let Some(Event::ComputerChanged(c)) = setting(power, 1) else {
                panic!()
            };
            assert_eq!(c.locked, state);
        }
        // Other session changes read it again.
        said(Some(false));
        let Some(Event::ComputerChanged(c)) = watcher.translate(WM_WTSSESSION_CHANGE, 3, 1) else {
            panic!()
        };
        assert!(!c.locked);
        *LOCK_QUERY.lock().unwrap() = None;
        drop(watcher);
        unsafe { DestroyWindow(hwnd) }.unwrap();
    }

    #[test]
    fn a_failed_new_registration_keeps_the_old_one() {
        let _one = lock();
        let hwnd = message_window();
        let watcher = watch(hwnd.0 as isize).unwrap();
        pump(&watcher, hwnd, 800);
        let registered = LIVE.load(Ordering::SeqCst);
        REGISTER_FAILS.store(true, Ordering::SeqCst);
        watcher.translate(WM_POWERBROADCAST, PBT_APMRESUMEAUTOMATIC, 0);
        REGISTER_FAILS.store(false, Ordering::SeqCst);
        assert_eq!(
            LIVE.load(Ordering::SeqCst),
            registered,
            "the old one is kept"
        );
        // The next resume tries again, and then Windows reports the state.
        let off = power_setting(
            windows::Win32::System::SystemServices::GUID_CONSOLE_DISPLAY_STATE,
            0,
        );
        watcher.translate(
            WM_POWERBROADCAST,
            PBT_POWERSETTINGCHANGE,
            off.as_ptr() as isize,
        );
        assert!(computer_now().screen_off);
        watcher.translate(WM_POWERBROADCAST, PBT_APMRESUMEAUTOMATIC, 0);
        pump(&watcher, hwnd, 1000);
        assert!(!computer_now().screen_off);
        assert_eq!(LIVE.load(Ordering::SeqCst), registered);
        drop(watcher);
        unsafe { DestroyWindow(hwnd) }.unwrap();
    }

    #[test]
    fn the_lock_flags_say_locked_unlocked_or_nothing() {
        assert_eq!(lock_from_flags(0), Some(true));
        assert_eq!(lock_from_flags(1), Some(false));
        assert_eq!(lock_from_flags(-1), None, "0xFFFFFFFF: unknown");
        assert_eq!(lock_from_flags(2), None);
    }

    #[test]
    fn a_lock_during_the_start_is_not_missed() {
        let _one = lock();
        let hwnd = message_window();
        // The computer locks just as the session registration is made.
        *AT_REGISTRATION.lock().unwrap() = Some(|| *LOCK_QUERY.lock().unwrap() = Some(Some(true)));
        let watcher = watch(hwnd.0 as isize).unwrap();
        *AT_REGISTRATION.lock().unwrap() = None;
        assert!(computer_now().locked);
        *LOCK_QUERY.lock().unwrap() = None;
        drop(watcher);
        unsafe { DestroyWindow(hwnd) }.unwrap();
    }
}
