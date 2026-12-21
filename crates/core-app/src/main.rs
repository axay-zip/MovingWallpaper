//! The background program: plays the wallpaper, owns the tray icon, and
//! serves the settings window. It starts quietly with the computer
//! (`--background`), or opens a window when the person starts it.
//! `--restore-background` puts the person's own background back and ends; the
//! uninstaller uses it.

#![windows_subsystem = "windows"]

mod controller;
mod crash_guard;
mod logfile;
mod real;
mod tray;

use std::cell::RefCell;
use std::time::{Duration, SystemTime, UNIX_EPOCH};

use controller::{Controller, Launch, Platform, Played};
use crash_guard::{CrashGuard, Start};
use engine::explorer::Watchdog;
use engine::settings::{Loaded, Settings};
use platform_windows::pipe::{Client, Incoming, Server, pipe_name};
use platform_windows::shell::{self, ProcessWatch};
use platform_windows::watcher::{self, Event, Watcher};
use platform_windows::{AttachError, AttachRetry, DesktopLayer, SessionEvent};
use protocol::{Reply, Request};
use real::{OptimizeEvent, Places, Real};
use windows::Win32::Foundation::{HWND, LPARAM, LRESULT, WPARAM};
use windows::Win32::System::LibraryLoader::GetModuleHandleW;
use windows::Win32::UI::WindowsAndMessaging::*;
use windows::core::w;

/// Messages the program posts to its own window.
pub const WM_SESSION: u32 = WM_APP + 10;
pub const WM_REQUEST: u32 = WM_APP + 11;
pub const WM_STILL: u32 = WM_APP + 12;
pub const WM_TRAY: u32 = WM_APP + 13;
pub const WM_QUIT_APP: u32 = WM_APP + 14;
pub const WM_LATER: u32 = WM_APP + 15;
pub const WM_OPTIMIZE: u32 = WM_APP + 16;
pub const WM_THUMBNAILS: u32 = WM_APP + 17;
/// Explorer, which draws the taskbar and desktop, has ended.
pub const WM_SHELL_LOST: u32 = WM_APP + 18;

const TIMER_TICK: usize = 1;
const TIMER_SYNC: usize = 2;
const TIMER_ATTACH: usize = 3;
/// Runs only while Explorer is missing.
const TIMER_SHELL: usize = 4;
const SHELL_CHECK_MS: u32 = 2000;
/// How long surfaces are checked after a display change; Explorer may still
/// move its windows then.
const SYNC_CHECK_MS: u32 = 250;
const SYNC_CHECKS: u32 = 20;

/// The app's name, kept only in branding.toml.
fn brand() -> (String, String) {
    let text = include_str!("../../../branding.toml");
    let table: toml::Table = toml::from_str(text).expect("branding.toml is valid");
    let get = |k: &str| {
        table
            .get(k)
            .and_then(|v| v.as_str())
            .unwrap_or_default()
            .to_string()
    };
    (get("name"), get("identifier"))
}

struct App {
    ctl: Controller<Real>,
    watcher: Option<Watcher>,
    guard: CrashGuard,
    requests: std::sync::Arc<std::sync::Mutex<Vec<Incoming>>>,
    _tray: Option<tray::Tray>,
    taskbar_created: u32,
    /// The Explorer part's reports.
    part_status: u32,
    attach: Option<AttachRetry>,
    sync_checks: u32,
    /// Window events that came while the app was busy, handled afterwards.
    later: Vec<Event>,
    /// Tells the window when Explorer ends.
    shell_watch: Option<ProcessWatch>,
    watchdog: Watchdog,
}

thread_local! {
    static APP: RefCell<Option<App>> = const { RefCell::new(None) };
}

fn now_epoch_ms() -> u64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|d| d.as_millis() as u64)
        .unwrap_or(0)
}

fn main() {
    let args: Vec<String> = std::env::args().skip(1).collect();
    let background = args.iter().any(|a| a == "--background");
    let restore_only = args.iter().any(|a| a == "--restore-background");
    // Asks a running copy to quit properly; the uninstaller uses it.
    let quit_running = args.iter().any(|a| a == "--quit");

    let (name, identifier) = brand();
    let Some(places) = places(&name) else {
        return;
    };
    logfile::start(&places.data.join("logs"));
    if let Err(e) = platform_windows::enable_dpi_awareness() {
        tracing::warn!("cannot follow display scaling: {e}");
    }

    if restore_only {
        let mut real = Real::new(places, 0, None);
        real.restore_now();
        return;
    }

    let Ok(pipe) = pipe_name(&identifier) else {
        tracing::error!("cannot name the pipe");
        return;
    };
    // Commands for a running copy, as the tray menu sends them.
    let command = if quit_running {
        Some(Request::Quit)
    } else if args.iter().any(|a| a == "--pause") {
        Some(Request::Pause(true))
    } else if args.iter().any(|a| a == "--resume") {
        Some(Request::Pause(false))
    } else {
        None
    };
    if let Some(request) = command {
        ask_running_copy(&pipe, &places.exe, request);
        return;
    }
    let (server, inbox) = match Server::start(&pipe) {
        Ok((s, rx)) => (Some(s), Some(rx)),
        Err(e) if e.kind() == std::io::ErrorKind::AddrInUse => {
            // Already running: ask that copy to open its window, then end.
            if !background {
                ask_running_copy(&pipe, &places.exe, Request::OpenWindow);
            }
            return;
        }
        Err(e) => {
            tracing::error!("the settings window cannot be served: {e}");
            (None, None)
        }
    };

    let (settings, damaged) = match engine::settings::load(&places.settings) {
        Ok(Loaded::Fine(s)) => (s, false),
        Ok(Loaded::Recovered { settings, .. }) => (settings, true),
        Err(e) => {
            tracing::error!("the settings cannot be read: {e}");
            (Settings::default(), true)
        }
    };
    let (guard, start) = CrashGuard::begin(&places.data, now_epoch_ms());

    let Some(hwnd) = make_window() else {
        return;
    };
    let mut real = Real::new(places, hwnd.0 as isize, server);
    let mut attach = None;
    match DesktopLayer::attach() {
        Ok(layer) => real.layer = Some(layer),
        Err(AttachError::UnknownLayout(layout)) => {
            tracing::error!("this desktop layout is not supported: {layout}");
        }
        Err(e) => {
            tracing::warn!("{e}; trying again");
            attach = Some(AttachRetry::default());
        }
    }
    let displays = platform_windows::displays().unwrap_or_default();
    real.sync(&displays);

    let watcher = match watcher::watch(hwnd.0 as isize) {
        Ok(w) => Some(w),
        Err(e) => {
            tracing::error!("cannot watch windows: {e}");
            None
        }
    };
    let requests = std::sync::Arc::new(std::sync::Mutex::new(Vec::new()));
    if let Some(inbox) = inbox {
        forward_requests(inbox, requests.clone(), hwnd.0 as isize);
    }
    let tray = tray::Tray::new(&name, hwnd.0 as isize)
        .map_err(|e| tracing::warn!("no tray icon: {e}"))
        .ok();

    let mut ctl = Controller::new(real, settings, displays);
    let crashed = match start {
        Start::Normal => None,
        Start::Paused { reason } => Some(reason),
    };
    if damaged {
        tracing::warn!("the settings file was damaged; defaults are used and a copy was kept");
    }
    ctl.launch(
        if background {
            Launch::Background
        } else {
            Launch::Normal
        },
        crashed,
    );
    let taskbar_created = platform_windows::taskbar_created_message().unwrap_or(0);
    APP.with(|app| {
        *app.borrow_mut() = Some(App {
            ctl,
            watcher,
            guard,
            requests,
            _tray: tray,
            taskbar_created,
            part_status: platform_windows::taskbar::status_message(),
            attach,
            sync_checks: 0,
            later: Vec::new(),
            shell_watch: None,
            watchdog: Watchdog::new(),
        })
    });
    with_app(|app| {
        watch_shell(app, hwnd);
        sync_tray(app);
    });
    if APP.with(|a| a.borrow().as_ref().is_some_and(|a| a.attach.is_some())) {
        schedule_attach(hwnd);
    }
    // Windows already open at start are counted now.
    with_app(|a| a.ctl.windows_changed());
    arm_tick(hwnd);

    let mut message = MSG::default();
    while unsafe { GetMessageW(&mut message, None, 0, 0) }.as_bool() {
        unsafe {
            let _ = TranslateMessage(&message);
            DispatchMessageW(&message);
        }
    }

    APP.with(|app| {
        if let Some(app) = app.borrow_mut().take() {
            // The watchers go before their window.
            drop(app.shell_watch);
            drop(app.watcher);
            app.guard.clean_exit();
        }
    });
    let _ = unsafe { DestroyWindow(hwnd) };
}

fn places(name: &str) -> Option<Places> {
    let exe = std::env::current_exe().ok()?;
    let program_dir = exe.parent()?.to_path_buf();
    let config = engine::settings::config_dir(
        std::env::var_os("MW_CONFIG_DIR").as_deref(),
        std::env::var_os("APPDATA").as_deref(),
        name,
    )?;
    Some(Places {
        name: name.to_string(),
        settings: config.join("settings.toml"),
        data: config.clone(),
        // Tests keep everything in one folder.
        local: engine::settings::config_dir(
            std::env::var_os("MW_CONFIG_DIR").as_deref(),
            std::env::var_os("LOCALAPPDATA").as_deref(),
            name,
        )?,
        program_dir,
        exe,
    })
}

fn ask_running_copy(pipe: &str, exe: &std::path::Path, request: Request) {
    match Client::connect(pipe, Duration::from_secs(3), exe) {
        Ok((client, _pushes)) => {
            if let Err(e) = client.request(request, Duration::from_secs(10)) {
                tracing::warn!("the running copy did not answer: {e:?}");
            }
        }
        Err(e) => tracing::warn!("cannot reach the running copy: {e}"),
    }
}

/// Requests arrive on the pipe's thread; this hands them to the window thread.
fn forward_requests(
    inbox: std::sync::mpsc::Receiver<Incoming>,
    queue: std::sync::Arc<std::sync::Mutex<Vec<Incoming>>>,
    hwnd: isize,
) {
    let spawned = std::thread::Builder::new()
        .name("requests".into())
        .spawn(move || {
            while let Ok(incoming) = inbox.recv() {
                queue.lock().unwrap().push(incoming);
                let _ = unsafe {
                    PostMessageW(Some(HWND(hwnd as *mut _)), WM_REQUEST, WPARAM(0), LPARAM(0))
                };
            }
        });
    if let Err(e) = spawned {
        tracing::error!("cannot start the request thread: {e}");
    }
}

fn make_window() -> Option<HWND> {
    unsafe {
        let module = GetModuleHandleW(None).ok()?;
        let class = WNDCLASSW {
            lpfnWndProc: Some(window_proc),
            hInstance: module.into(),
            lpszClassName: w!("WallpaperCore"),
            ..Default::default()
        };
        RegisterClassW(&class);
        // A normal top-level window that is never shown: message-only windows
        // do not get the broadcasts the watcher needs.
        CreateWindowExW(
            WS_EX_TOOLWINDOW,
            w!("WallpaperCore"),
            w!(""),
            WS_POPUP,
            0,
            0,
            0,
            0,
            None,
            None,
            Some(module.into()),
            None,
        )
        .map_err(|e| tracing::error!("cannot make the program's window: {e}"))
        .ok()
    }
}

/// Runs `f` on the app unless it is already busy, which happens when Windows
/// delivers a message while the app is in a call. Returns false then.
fn with_app(f: impl FnOnce(&mut App)) -> bool {
    APP.with(|cell| match cell.try_borrow_mut() {
        Ok(mut guard) => match guard.as_mut() {
            Some(app) => {
                f(app);
                true
            }
            None => false,
        },
        Err(_) => false,
    })
}

fn arm_tick(hwnd: HWND) {
    APP.with(|cell| {
        let Ok(guard) = cell.try_borrow() else { return };
        let Some(app) = guard.as_ref() else { return };
        match app.ctl.next_wake() {
            Some(at) => {
                let now = app.ctl.platform.now_ms();
                let ms = at.saturating_sub(now).clamp(1, u32::MAX as u64) as u32;
                unsafe { SetTimer(Some(hwnd), TIMER_TICK, ms, None) };
            }
            None => {
                let _ = unsafe { KillTimer(Some(hwnd), TIMER_TICK) };
            }
        }
    });
}

fn schedule_attach(hwnd: HWND) {
    let wait = APP.with(|cell| {
        cell.try_borrow_mut()
            .ok()
            .and_then(|mut g| g.as_mut().and_then(|a| a.attach.as_mut()?.next_wait()))
    });
    match wait {
        Some(d) => unsafe {
            SetTimer(Some(hwnd), TIMER_ATTACH, d.as_millis() as u32, None);
        },
        None => tracing::error!("the desktop could not be reached after several tries"),
    }
}

/// Waits on the Explorer that owns the taskbar; its end posts `WM_SHELL_LOST`.
fn watch_shell(app: &mut App, hwnd: HWND) {
    if app.shell_watch.is_some() {
        return;
    }
    let Some(pid) = shell::shell_pid() else {
        return;
    };
    let window = hwnd.0 as isize;
    match ProcessWatch::new(pid, move || unsafe {
        let _ = PostMessageW(
            Some(HWND(window as *mut _)),
            WM_SHELL_LOST,
            WPARAM(0),
            LPARAM(0),
        );
    }) {
        Ok(w) => app.shell_watch = Some(w),
        Err(e) => tracing::warn!("cannot watch Explorer: {e}"),
    }
}

/// While Explorer is missing: start it if Windows has not after a while.
fn check_shell(app: &mut App, hwnd: HWND) {
    let present = shell::shell_present();
    let now = app.ctl.platform.now_ms();
    if app.watchdog.shell(present, now) {
        match shell::start_explorer() {
            Ok(()) => tracing::warn!("Explorer did not come back by itself; started it"),
            Err(e) => tracing::error!("Explorer did not come back and could not be started: {e}"),
        }
    }
    if present {
        let _ = unsafe { KillTimer(Some(hwnd), TIMER_SHELL) };
        watch_shell(app, hwnd);
    }
}

fn handle_event(app: &mut App, event: Event, hwnd: HWND) {
    match event {
        Event::WindowsChanged => app.ctl.windows_changed(),
        Event::DisplaysChanged => {
            let Ok(displays) = platform_windows::displays() else {
                // Kept as it is; tried again at the next change.
                return;
            };
            app.ctl.platform.sync(&displays);
            app.ctl.displays_changed(displays);
            app.sync_checks = SYNC_CHECKS;
            unsafe { SetTimer(Some(hwnd), TIMER_SYNC, SYNC_CHECK_MS, None) };
        }
        Event::ExplorerRestarted => reattach(app, hwnd),
        Event::ComputerChanged(c) => app.ctl.computer_changed(c),
    }
}

fn reattach(app: &mut App, hwnd: HWND) {
    if app.ctl.platform.layer_alive() {
        return;
    }
    match DesktopLayer::attach() {
        Ok(layer) => {
            app.ctl.platform.layer = Some(layer);
            app.attach = None;
            let displays = platform_windows::displays().unwrap_or_default();
            app.ctl.platform.sync(&displays);
            app.ctl.desktop_rebuilt();
        }
        Err(e) => {
            tracing::warn!("{e}; trying again");
            if app.attach.is_none() {
                app.attach = Some(AttachRetry::default());
            }
            if let Some(d) = app.attach.as_mut().and_then(AttachRetry::next_wait) {
                unsafe { SetTimer(Some(hwnd), TIMER_ATTACH, d.as_millis() as u32, None) };
            }
        }
    }
}

fn session_message(app: &mut App) {
    let events: Vec<_> = std::mem::take(&mut *app.ctl.platform.session_events.lock().unwrap());
    for (key, event) in events {
        let played = match event {
            SessionEvent::FirstFrame { hardware } => Played::FirstFrame { hardware },
            SessionEvent::SurfaceFailed(d) => Played::SurfaceFailed(d),
            SessionEvent::Failed(m) => Played::Failed(m),
            SessionEvent::Started | SessionEvent::Released => continue,
        };
        app.ctl.played(key, played);
    }
}

fn optimize_message(app: &mut App) {
    let events: Vec<_> = std::mem::take(&mut *app.ctl.platform.optimize_events.lock().unwrap());
    for event in events {
        match event {
            OptimizeEvent::Progress(id, percent) => app.ctl.optimize_progress(id, percent),
            OptimizeEvent::Done(id, result) => {
                app.ctl.platform.copy_done();
                app.ctl.optimized(id, result);
            }
        }
    }
}

fn still_message(app: &mut App) {
    let results: Vec<_> = std::mem::take(&mut *app.ctl.platform.still_events.lock().unwrap());
    for (display, wallpaper, result) in results {
        app.ctl.still_done(&display, wallpaper, result);
    }
}

fn request_message(app: &mut App) {
    let incoming: Vec<_> = std::mem::take(&mut *app.requests.lock().unwrap());
    for Incoming {
        request, responder, ..
    } in incoming
    {
        let reply = app.ctl.request(request);
        // A window that left in the meantime simply gets no answer.
        let _ = responder.reply(reply);
    }
    sync_tray(app);
}

fn tray_message(app: &mut App, command: usize) {
    let request = match command {
        tray::OPEN => Request::OpenWindow,
        tray::PAUSE => {
            let paused = app
                .ctl
                .state()
                .paused
                .values()
                .any(|r| *r == engine::pause::Reason::User);
            Request::Pause(!paused)
        }
        tray::NEXT => match next_wallpaper(&app.ctl) {
            Some(r) => r,
            None => return,
        },
        tray::QUIT => Request::Quit,
        tray::WALLPAPER => Request::SetSettings(protocol::SettingsPatch {
            wallpaper_on: Some(!app.ctl.settings().wallpaper_on),
            ..protocol::SettingsPatch::default()
        }),
        tray::TASKBAR => {
            let mut t = app.ctl.settings().taskbar;
            t.on = !t.on;
            Request::SetSettings(protocol::SettingsPatch {
                taskbar: Some(t),
                ..protocol::SettingsPatch::default()
            })
        }
        _ => return,
    };
    if let Reply::Error { message, .. } = app.ctl.request(request) {
        tracing::warn!("tray: {message}");
    }
    sync_tray(app);
}

/// The tray's switches follow the settings, however they were changed.
fn sync_tray(app: &App) {
    if let Some(t) = app._tray.as_ref() {
        let s = app.ctl.settings();
        t.set_checks(s.wallpaper_on, s.taskbar.on);
    }
}

/// The library entry after the one on the main display, on every display.
fn next_wallpaper(ctl: &Controller<Real>) -> Option<Request> {
    let s = ctl.settings();
    let playable: Vec<u64> = s
        .library
        .iter()
        .filter(|w| w.is_supported())
        .map(|w| w.id)
        .collect();
    if playable.is_empty() {
        return None;
    }
    let current = s.assigned.values().next().copied();
    let at = current.and_then(|c| playable.iter().position(|id| *id == c));
    let next = playable[at.map_or(0, |i| (i + 1) % playable.len())];
    Some(Request::Apply {
        id: next,
        displays: vec![],
        confirmed: true,
    })
}

unsafe extern "system" fn window_proc(hwnd: HWND, message: u32, w: WPARAM, l: LPARAM) -> LRESULT {
    // The watcher sees everything first; its events may come while busy.
    let mut event = None;
    let mut handled_by_watcher = false;
    APP.with(|cell| {
        if let Ok(guard) = cell.try_borrow()
            && let Some(watcher) = guard.as_ref().and_then(|a| a.watcher.as_ref())
        {
            event = watcher.translate(message, w.0, l.0);
            handled_by_watcher =
                event.is_some() || message == WM_TIMER && w.0 == watcher::MERGE_TIMER_ID;
        }
    });
    if let Some(e) = event {
        let done = with_app(|app| handle_event(app, e, hwnd));
        if !done {
            // Busy: remember it and come back once the call is over.
            APP.with(|cell| {
                if let Ok(mut g) = cell.try_borrow_mut()
                    && let Some(a) = g.as_mut()
                {
                    a.later.push(e);
                }
            });
            let _ = unsafe { PostMessageW(Some(hwnd), WM_LATER, WPARAM(0), LPARAM(0)) };
        }
        arm_tick(hwnd);
        return LRESULT(0);
    }
    if handled_by_watcher {
        return LRESULT(0);
    }
    let (taskbar_created, part_status) = APP.with(|cell| {
        cell.try_borrow()
            .ok()
            .and_then(|g| g.as_ref().map(|a| (a.taskbar_created, a.part_status)))
            .unwrap_or((0, 0))
    });
    match message {
        m if m == taskbar_created && m != 0 => {
            with_app(|app| {
                reattach(app, hwnd);
                watch_shell(app, hwnd);
                app.ctl.explorer_back();
            });
        }
        m if m == part_status && m != 0 => {
            with_app(|app| app.ctl.part_status(w.0, l.0));
        }
        WM_SHELL_LOST => {
            with_app(|app| {
                tracing::info!("Explorer ended");
                app.shell_watch = None;
                app.ctl.explorer_lost();
                check_shell(app, hwnd);
            });
            unsafe { SetTimer(Some(hwnd), TIMER_SHELL, SHELL_CHECK_MS, None) };
        }
        WM_SESSION => {
            with_app(session_message);
        }
        WM_REQUEST => {
            with_app(request_message);
        }
        WM_TRAY => {
            with_app(|app| tray_message(app, w.0));
        }
        WM_LATER => {
            with_app(|app| {
                for e in std::mem::take(&mut app.later) {
                    handle_event(app, e, hwnd);
                }
            });
        }
        WM_STILL => {
            with_app(still_message);
        }
        WM_OPTIMIZE => {
            with_app(optimize_message);
        }
        WM_THUMBNAILS => {
            with_app(|app| app.ctl.thumbnails_ready());
        }
        WM_QUIT_APP => unsafe { PostQuitMessage(0) },
        WM_TIMER => match w.0 {
            TIMER_TICK => {
                let _ = unsafe { KillTimer(Some(hwnd), TIMER_TICK) };
                with_app(|app| app.ctl.tick());
            }
            TIMER_SYNC => {
                with_app(|app| {
                    if app.ctl.platform.needs_sync() {
                        let displays = platform_windows::displays().unwrap_or_default();
                        app.ctl.platform.sync(&displays);
                        app.ctl.displays_changed(displays);
                    }
                    app.sync_checks = app.sync_checks.saturating_sub(1);
                    if app.sync_checks == 0 {
                        let _ = unsafe { KillTimer(Some(hwnd), TIMER_SYNC) };
                    }
                });
            }
            TIMER_SHELL => {
                with_app(|app| check_shell(app, hwnd));
            }
            TIMER_ATTACH => {
                let _ = unsafe { KillTimer(Some(hwnd), TIMER_ATTACH) };
                with_app(|app| reattach(app, hwnd));
            }
            _ => {}
        },
        WM_QUERYENDSESSION => return LRESULT(1),
        WM_SETTINGCHANGE if l.0 != 0 => {
            // SAFETY: with this message the text is a null-terminated string
            // from Windows, valid for the call.
            let text = unsafe { windows::core::PCWSTR(l.0 as *const u16).to_string() };
            if text.is_ok_and(|t| platform_windows::theme::is_mode_change(&t)) {
                with_app(|app| app.ctl.windows_theme_changed());
            }
        }
        WM_ENDSESSION if w.0 != 0 => {
            // Windows is shutting down: put the own background back first.
            with_app(|app| app.ctl.quit());
            APP.with(|cell| {
                if let Ok(g) = cell.try_borrow()
                    && let Some(a) = g.as_ref()
                {
                    a.guard.clean_exit();
                }
            });
            return LRESULT(0);
        }
        _ => return unsafe { DefWindowProcW(hwnd, message, w, l) },
    }
    arm_tick(hwnd);
    LRESULT(0)
}

#[cfg(test)]
mod tests {
    use super::*;

    /// The value of the first `"version": "..."` in a JSON file.
    fn version_in(json: &str) -> Option<&str> {
        let after = json.split_once("\"version\"")?.1;
        let value = after.split_once(':')?.1.trim_start().strip_prefix('"')?;
        value.split_once('"').map(|(v, _)| v)
    }

    #[test]
    fn version_is_read_from_json() {
        assert_eq!(
            version_in(r#"{ "name": "x", "version": "1.2.3" }"#),
            Some("1.2.3")
        );
        assert_eq!(
            version_in(r#"{"version":"0.0.1","other":"version"}"#),
            Some("0.0.1")
        );
        assert_eq!(version_in(r#"{ "name": "x" }"#), None);
    }

    #[test]
    fn one_version_everywhere() {
        let app = env!("CARGO_PKG_VERSION");
        let package = include_str!("../../../settings-ui/package.json");
        let tauri = include_str!("../../../settings-ui/src-tauri/tauri.conf.json");
        assert_eq!(version_in(package), Some(app), "settings-ui/package.json");
        assert_eq!(
            version_in(tauri),
            Some(app),
            "settings-ui/src-tauri/tauri.conf.json"
        );
    }

    #[test]
    fn the_brand_comes_from_branding_toml() {
        let (name, identifier) = brand();
        assert!(!name.is_empty());
        assert!(!identifier.is_empty() && !identifier.contains(' '));
    }

    #[test]
    fn places_use_the_config_folder() {
        let p = places("Example").unwrap();
        assert!(p.settings.ends_with("settings.toml"));
    }
}
