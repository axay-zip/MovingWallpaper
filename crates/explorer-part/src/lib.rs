//! The small part of the app that Windows loads into Explorer, through its
//! documented XAML diagnostics, to change how the taskbar looks.
//!
//! It runs inside Explorer, so it must never panic (the release build aborts
//! on panic, which would end Explorer), never block the taskbar's thread for
//! long, and always be able to put Windows' own look back.
//!
//! How it works (findings in the design notes, section 16):
//! - Windows creates `Tap` and calls `SetSite` with the diagnostics site.
//! - A message hook on each taskbar thread receives the core's commands,
//!   posted to the taskbar windows, and applies them on that thread.
//! - The taskbar's background rectangles are found by walking that thread's
//!   tree; new ones are reported by the diagnostics' change callback.
//! - If the core ends, Windows' own look is put back.
#![deny(
    clippy::unwrap_used,
    clippy::expect_used,
    clippy::indexing_slicing,
    clippy::panic
)]
// COM finds these two exports by name; the linker would like them PRIVATE.
#![allow(linker_messages)]

mod state;
mod winrt;
mod xamlom;

use std::cell::{Cell, RefCell};
use std::ffi::c_void;
use std::sync::Mutex;
use std::sync::OnceLock;
use std::sync::atomic::{AtomicBool, Ordering};

use engine::taskbar::{
    COMMAND_MESSAGE, Command, EXPLORER_PART_CLSID, Part, PartInit, PartStatus, STATUS_MESSAGE,
    decode, encode, parse_init,
};
use windows::Win32::Foundation::*;
use windows::Win32::System::Com::{IClassFactory, IClassFactory_Impl};
use windows::Win32::System::LibraryLoader::{
    GET_MODULE_HANDLE_EX_FLAG_FROM_ADDRESS, GET_MODULE_HANDLE_EX_FLAG_UNCHANGED_REFCOUNT,
    GetModuleHandleExW,
};
use windows::Win32::System::Ole::{IObjectWithSite, IObjectWithSite_Impl};
use windows::Win32::System::Threading::*;
use windows::Win32::UI::WindowsAndMessaging::*;
use windows_core::{
    BOOL, GUID, HRESULT, IUnknown, IUnknownImpl, Interface, PCWSTR, Ref, implement, w,
};

use state::{Bars, Flood, Step};
use winrt::{IDependencyObject, Original, Painter, Tree};
use xamlom::{
    IVisualTreeService, IVisualTreeServiceCallback, IVisualTreeServiceCallback_Impl,
    IXamlDiagnostics, MUTATION_ADD, MUTATION_REMOVE, ParentChildRelation, VisualElement,
};

pub const CLSID: GUID = GUID::from_u128(EXPLORER_PART_CLSID);

/// The diagnostics site, as a raw owned pointer (kept for Explorer's life).
static SITE: Mutex<usize> = Mutex::new(0);
static INIT: Mutex<Option<PartInit>> = Mutex::new(None);
/// The last command, so taskbars found later get it too.
static LAST: Mutex<Command> = Mutex::new(Command::RESTORE);
/// Threads that own a taskbar window and carry our hook.
static HOOKED: Mutex<Vec<u32>> = Mutex::new(Vec::new());
static ADVISED: AtomicBool = AtomicBool::new(false);
/// (wait handle, process handle) watching the core.
static CORE_WATCH: Mutex<Option<(usize, usize)>> = Mutex::new(None);

thread_local! {
    static BARS: RefCell<Bars<IDependencyObject, Original>> = RefCell::new(Bars::default());
    static PAINTER: RefCell<Option<Painter>> = const { RefCell::new(None) };
    static WALKED: Cell<bool> = const { Cell::new(false) };
    /// Set while this part changes a Fill, so its own changes are not
    /// mistaken for Explorer's.
    static APPLYING: Cell<bool> = const { Cell::new(false) };
    /// Elements whose Fill Explorer changed, to paint over shortly.
    static PENDING: RefCell<Vec<u64>> = const { RefCell::new(Vec::new()) };
    static REAPPLY_DUE: Cell<bool> = const { Cell::new(false) };
    static FLOOD: RefCell<Flood> = RefCell::new(Flood::default());
}

/// Opt-in log for finding problems: written only when a file named
/// `explorer-part.log` already exists next to this DLL.
fn log(line: &str) {
    static PATH: OnceLock<Option<std::path::PathBuf>> = OnceLock::new();
    let path = PATH.get_or_init(|| {
        let module = this_module()?;
        let mut buffer = [0u16; 1024];
        let n = unsafe {
            windows::Win32::System::LibraryLoader::GetModuleFileNameW(
                Some(windows::Win32::Foundation::HMODULE(module.0)),
                &mut buffer,
            )
        } as usize;
        let dll = std::path::PathBuf::from(String::from_utf16_lossy(buffer.get(..n)?));
        let log = dll.with_file_name("explorer-part.log");
        log.is_file().then_some(log)
    });
    if let Some(path) = path
        && let Ok(mut f) = std::fs::OpenOptions::new().append(true).open(path)
    {
        use std::io::Write;
        let _ = writeln!(f, "[{}] {line}", tid());
    }
}

fn registered(cell: &'static OnceLock<u32>, name: &str) -> u32 {
    *cell.get_or_init(|| unsafe { RegisterWindowMessageW(&windows_core::HSTRING::from(name)) })
}

fn command_message() -> u32 {
    static M: OnceLock<u32> = OnceLock::new();
    registered(&M, COMMAND_MESSAGE)
}

fn status_message() -> u32 {
    static M: OnceLock<u32> = OnceLock::new();
    registered(&M, STATUS_MESSAGE)
}

fn last() -> Command {
    LAST.lock().map(|c| *c).unwrap_or(Command::RESTORE)
}

fn site() -> Option<IXamlDiagnostics> {
    let p = *SITE.lock().ok()? as *mut c_void;
    if p.is_null() {
        return None;
    }
    unsafe { IUnknown::from_raw_borrowed(&p) }.and_then(|u| u.cast().ok())
}

fn tid() -> u32 {
    unsafe { GetCurrentThreadId() }
}

fn is_taskbar_thread() -> bool {
    HOOKED.lock().is_ok_and(|h| h.contains(&tid()))
}

/// Every taskbar window: the main one and one per other display.
fn taskbar_windows() -> Vec<HWND> {
    let mut found = Vec::new();
    unsafe {
        if let Ok(h) = FindWindowW(w!("Shell_TrayWnd"), PCWSTR::null()) {
            found.push(h);
        }
        let mut after = HWND::default();
        while let Ok(h) = FindWindowExW(
            None,
            Some(after),
            w!("Shell_SecondaryTrayWnd"),
            PCWSTR::null(),
        ) {
            found.push(h);
            after = h;
            if found.len() > 32 {
                break;
            }
        }
    }
    found
}

fn post_to_taskbars(c: Command) {
    let (wp, lp) = encode(c);
    for bar in taskbar_windows() {
        let _ = unsafe { PostMessageW(Some(bar), command_message(), WPARAM(wp), LPARAM(lp)) };
    }
}

fn report(changed: usize, status: PartStatus) {
    let window = INIT
        .lock()
        .ok()
        .and_then(|i| i.as_ref().map(|i| i.core_window));
    if let Some(w) = window {
        let _ = unsafe {
            PostMessageW(
                Some(HWND(w as *mut c_void)),
                status_message(),
                WPARAM(changed),
                LPARAM(status as isize),
            )
        };
    }
}

fn this_module() -> Option<HINSTANCE> {
    let mut m = windows::Win32::Foundation::HMODULE::default();
    unsafe {
        GetModuleHandleExW(
            GET_MODULE_HANDLE_EX_FLAG_FROM_ADDRESS | GET_MODULE_HANDLE_EX_FLAG_UNCHANGED_REFCOUNT,
            PCWSTR(hook_proc as *const u16),
            &mut m,
        )
    }
    .ok()?;
    Some(HINSTANCE(m.0))
}

/// Puts our hook on every taskbar thread that does not have it yet.
fn hook_taskbars() {
    let Some(module) = this_module() else { return };
    for bar in taskbar_windows() {
        let thread = unsafe { GetWindowThreadProcessId(bar, None) };
        let Ok(mut hooked) = HOOKED.lock() else {
            return;
        };
        if thread == 0 || hooked.contains(&thread) {
            continue;
        }
        let hooked_now =
            unsafe { SetWindowsHookExW(WH_GETMESSAGE, Some(hook_proc), Some(module), thread) }
                .is_ok();
        log(&format!("hook on taskbar thread {thread}: {hooked_now}"));
        if hooked_now {
            hooked.push(thread);
        }
    }
}

/// Runs on each taskbar thread for every message it takes from its queue.
unsafe extern "system" fn hook_proc(code: i32, wparam: WPARAM, lparam: LPARAM) -> LRESULT {
    if code >= 0 && wparam.0 == PM_REMOVE.0 as usize && lparam.0 != 0 {
        // SAFETY: with WH_GETMESSAGE, lParam points to the MSG being taken.
        let msg = unsafe { &*(lparam.0 as *const MSG) };
        if msg.message == command_message()
            && let Some(c) = decode(msg.wParam.0, msg.lParam.0)
        {
            on_command(c);
        }
    }
    unsafe { CallNextHookEx(None, code, wparam, lparam) }
}

fn on_command(c: Command) {
    if let Ok(mut l) = LAST.lock() {
        *l = c;
    }
    if !WALKED.get() {
        let content = winrt::window_content();
        log(&format!(
            "command {c:?}: window content found: {}",
            content.is_some()
        ));
        if let Some(content) = content {
            walk_from(content);
        }
    }
    let steps = BARS.with(|b| b.try_borrow().map(|b| b.plan(c)).unwrap_or_default());
    let planned = steps.len();
    run(steps);
    let changed = BARS.with(|b| b.try_borrow().map(|b| b.changed()).unwrap_or(0));
    log(&format!(
        "command {c:?}: {planned} steps, {changed} changed"
    ));
    report(changed, PartStatus::Working);
}

/// Finds the taskbar background rectangles in the tree `from` belongs to.
fn walk_from(from: IDependencyObject) {
    let Some(tree) = Tree::new() else { return };
    let Some(diag) = site() else { return };
    let root = tree.root(from);
    let found = tree.find(root, Part::from_name);
    log(&format!("walk: {} parts found", found.len()));
    if found.is_empty() {
        return;
    }
    WALKED.set(true);
    for (element, part) in found {
        let Some(handle) = xamlom::handle_of(&diag, &element) else {
            continue;
        };
        let added = BARS.with(|b| {
            b.try_borrow_mut()
                .is_ok_and(|mut b| b.add(handle, element.clone(), part))
        });
        if added {
            watch(&element, handle);
        }
    }
}

/// Follows every change of an element's Fill, so a look Explorer replaces
/// (for example when the taskbar is clicked) is put back.
fn watch(element: &IDependencyObject, handle: u64) {
    let watching = with_painter(|p| p.watch(element, handle)).unwrap_or(false);
    log(&format!("watch {handle:#x}: {watching}"));
}

/// XAML says an element's Fill changed. Changes made by this part are
/// ignored; Explorer's are painted over once XAML has finished the change.
pub(crate) fn fill_changed(handle: u64) {
    if APPLYING.get() {
        return;
    }
    PENDING.with(|p| {
        if let Ok(mut p) = p.try_borrow_mut()
            && !p.contains(&handle)
        {
            p.push(handle);
        }
    });
    if !REAPPLY_DUE.replace(true) {
        unsafe { SetTimer(None, 0, 1, Some(reapply)) };
    }
}

unsafe extern "system" fn reapply(_: HWND, _: u32, id: usize, _: u32) {
    let _ = unsafe { KillTimer(None, id) };
    REAPPLY_DUE.set(false);
    let handles = PENDING.with(|p| {
        p.try_borrow_mut()
            .map(|mut p| std::mem::take(&mut *p))
            .unwrap_or_default()
    });
    for handle in handles {
        let now_ms = unsafe { windows::Win32::System::SystemInformation::GetTickCount64() };
        if !FLOOD.with(|f| f.try_borrow_mut().is_ok_and(|mut f| f.allow(now_ms))) {
            log("Explorer keeps changing the taskbar back: no longer putting the look back");
            return;
        }
        let Some(element) = BARS.with(|b| b.try_borrow().ok().and_then(|b| b.element(handle)))
        else {
            continue;
        };
        let Some(now) = with_painter(|p| p.read(&element)).flatten() else {
            continue;
        };
        let step = BARS.with(|b| {
            b.try_borrow_mut()
                .ok()
                .and_then(|mut b| b.explorer_changed(handle, now, last()))
        });
        log(&format!(
            "Explorer changed {handle:#x}; painting over: {}",
            step.is_some()
        ));
        run(step.into_iter().collect());
    }
}

fn report_changed() {
    let changed = BARS.with(|b| b.try_borrow().map(|b| b.changed()).unwrap_or(0));
    report(changed, PartStatus::Working);
}

fn with_painter<T>(f: impl FnOnce(&Painter) -> T) -> Option<T> {
    PAINTER.with(|p| {
        let mut p = p.try_borrow_mut().ok()?;
        if p.is_none() {
            *p = Painter::new();
        }
        p.as_ref().map(f)
    })
}

/// Carries out steps on this thread. No borrow is held during XAML calls,
/// which may call back into this part.
fn run(steps: Vec<Step<IDependencyObject, Original>>) {
    for step in steps {
        match step {
            Step::Paint {
                handle,
                element,
                paint,
                original,
            } => {
                log(&format!("paint {handle:#x} {paint:?}"));
                let original = match original {
                    Some(o) => Some(o),
                    None => with_painter(|p| p.read(&element)).flatten(),
                };
                let Some(original) = original else { continue };
                APPLYING.set(true);
                let done = with_painter(|p| p.paint(&element, paint)).is_some_and(|hr| hr.is_ok());
                APPLYING.set(false);
                if done {
                    set_original(handle, Some(original));
                }
            }
            Step::Restore {
                handle,
                element,
                original,
            } => {
                APPLYING.set(true);
                let done =
                    with_painter(|p| p.restore(&element, &original)).is_some_and(|hr| hr.is_ok());
                APPLYING.set(false);
                if done {
                    set_original(handle, None);
                }
            }
        }
    }
}

fn set_original(handle: u64, original: Option<Original>) {
    BARS.with(|b| {
        if let Ok(mut b) = b.try_borrow_mut() {
            b.set_original(handle, original);
        }
    });
}

/// A change in some XAML tree of Explorer; only taskbar threads matter.
fn on_tree_change(element: &VisualElement, mutation: i32) {
    if !is_taskbar_thread() {
        return;
    }
    if mutation == MUTATION_ADD && !WALKED.get() {
        log(&format!(
            "tree add on taskbar thread: {}",
            text(element.name)
        ));
    }
    match mutation {
        MUTATION_REMOVE => BARS.with(|b| {
            if let Ok(mut b) = b.try_borrow_mut() {
                b.remove(element.handle);
            }
        }),
        MUTATION_ADD => {
            let Some(diag) = site() else { return };
            let Some(object) = xamlom::object(&diag, element.handle)
                .and_then(|o| o.cast::<IDependencyObject>().ok())
            else {
                return;
            };
            let name = text(element.name);
            match Part::from_name(&name) {
                Some(part) => {
                    let added = BARS.with(|b| {
                        b.try_borrow_mut()
                            .is_ok_and(|mut b| b.add(element.handle, object.clone(), part))
                    });
                    if added {
                        watch(&object, element.handle);
                        let step = BARS.with(|b| {
                            b.try_borrow()
                                .ok()
                                .and_then(|b| b.plan_one(element.handle, last()))
                        });
                        run(step.into_iter().collect());
                        report_changed();
                    }
                }
                None if !WALKED.get() => {
                    // The first sign of this taskbar's tree: find its background now.
                    walk_from(object);
                    if WALKED.get() {
                        let steps = BARS
                            .with(|b| b.try_borrow().map(|b| b.plan(last())).unwrap_or_default());
                        run(steps);
                        report_changed();
                    }
                }
                None => {}
            }
        }
        _ => {}
    }
}

fn text(p: *const u16) -> String {
    if p.is_null() {
        return String::new();
    }
    let mut n = 0usize;
    // SAFETY: names from XAML diagnostics are null-terminated; the cap
    // stops a runaway read.
    unsafe {
        while n < 1024 && *p.add(n) != 0 {
            n += 1;
        }
        String::from_utf16_lossy(std::slice::from_raw_parts(p, n))
    }
}

/// When the core ends without saying goodbye, put Windows' own look back.
fn watch_core(pid: u32) {
    let Ok(mut watch) = CORE_WATCH.lock() else {
        return;
    };
    if let Some((wait, process)) = watch.take() {
        unsafe {
            let _ = UnregisterWaitEx(HANDLE(wait as *mut c_void), None);
            let _ = CloseHandle(HANDLE(process as *mut c_void));
        }
    }
    let Ok(process) = (unsafe { OpenProcess(PROCESS_SYNCHRONIZE, false, pid) }) else {
        return;
    };
    let mut wait = HANDLE::default();
    let ok = unsafe {
        RegisterWaitForSingleObject(
            &mut wait,
            process,
            Some(core_ended),
            None,
            INFINITE,
            WT_EXECUTEONLYONCE,
        )
    };
    if ok.is_ok() {
        *watch = Some((wait.0 as usize, process.0 as usize));
    } else {
        let _ = unsafe { CloseHandle(process) };
    }
}

unsafe extern "system" fn core_ended(_: *mut c_void, _: u8) {
    if let Ok(mut l) = LAST.lock() {
        *l = Command::RESTORE;
    }
    post_to_taskbars(Command::RESTORE);
}

#[implement(IObjectWithSite, IVisualTreeServiceCallback)]
struct Tap;

impl IObjectWithSite_Impl for Tap_Impl {
    fn SetSite(&self, site: Ref<IUnknown>) -> windows_core::Result<()> {
        let Some(site) = site.cloned() else {
            return Ok(());
        };
        let diag: IXamlDiagnostics = site.cast()?;
        let data = xamlom::initialization_data(&diag);
        log(&format!("SetSite: init {data:?}"));
        let Some(init) = data.and_then(|d| parse_init(&d)) else {
            return Ok(());
        };
        let pid = init.core_pid;
        let wrong_version = init.version != env!("CARGO_PKG_VERSION");
        if let Ok(mut i) = INIT.lock() {
            *i = Some(init);
        }
        if wrong_version {
            report(0, PartStatus::WrongVersion);
            return Ok(());
        }
        if let Ok(mut s) = SITE.lock()
            && *s == 0
        {
            *s = diag.clone().into_raw() as usize;
        }
        watch_core(pid);
        if !ADVISED.swap(true, Ordering::SeqCst) {
            advise(&diag, self.to_interface());
        }
        hook_taskbars();
        report(0, PartStatus::Ready);
        Ok(())
    }

    fn GetSite(&self, riid: *const GUID, out: *mut *mut c_void) -> windows_core::Result<()> {
        match site() {
            Some(s) => unsafe { s.query(riid, out) }.ok(),
            None => Err(E_FAIL.into()),
        }
    }
}

/// Starts change reports. From another thread: Windows reports the
/// existing tree during the call.
fn advise(diag: &IXamlDiagnostics, callback: IVisualTreeServiceCallback) {
    let Ok(service) = diag.cast::<IVisualTreeService>() else {
        return;
    };
    let service = service.into_raw() as usize;
    let callback = callback.into_raw() as usize;
    let _ = std::thread::Builder::new()
        .name("taskbar-advise".into())
        .spawn(move || {
            // SAFETY: both pointers were handed over with a reference each,
            // which this thread now owns; the callback stays registered (and
            // referenced) for Explorer's life.
            let service = unsafe { IVisualTreeService::from_raw(service as *mut c_void) };
            let _ = xamlom::advise(&service, callback as *mut c_void);
        });
}

impl IVisualTreeServiceCallback_Impl for Tap_Impl {
    unsafe fn OnVisualTreeChange(
        &self,
        _relation: ParentChildRelation,
        element: VisualElement,
        mutation: i32,
    ) -> HRESULT {
        on_tree_change(&element, mutation);
        S_OK
    }
}

#[implement(IClassFactory)]
struct Factory;

impl IClassFactory_Impl for Factory_Impl {
    fn CreateInstance(
        &self,
        outer: Ref<IUnknown>,
        riid: *const GUID,
        out: *mut *mut c_void,
    ) -> windows_core::Result<()> {
        if outer.is_some() {
            return Err(CLASS_E_NOAGGREGATION.into());
        }
        let tap: IObjectWithSite = Tap.into();
        unsafe { tap.query(riid, out) }.ok()
    }

    fn LockServer(&self, _lock: BOOL) -> windows_core::Result<()> {
        Ok(())
    }
}

/// # Safety
/// Called by COM with valid pointers.
#[unsafe(no_mangle)]
pub unsafe extern "system" fn DllGetClassObject(
    clsid: *const GUID,
    riid: *const GUID,
    out: *mut *mut c_void,
) -> HRESULT {
    if clsid.is_null() || unsafe { *clsid } != CLSID {
        return CLASS_E_CLASSNOTAVAILABLE;
    }
    let factory: IClassFactory = Factory.into();
    unsafe { factory.query(riid, out) }
}

/// Never unloaded: hooks and callbacks point into it for Explorer's life.
#[unsafe(no_mangle)]
pub extern "system" fn DllCanUnloadNow() -> HRESULT {
    S_FALSE
}
