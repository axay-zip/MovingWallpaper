//! The taskbar look on Windows: finding the taskbars, the accent method for
//! Windows 10 and Windows 11 21H2, and connecting the Explorer part on newer
//! Windows 11 (design notes, section 16).

use std::ffi::c_void;
use std::path::Path;

use engine::taskbar::{
    Appearance, COMMAND_MESSAGE, Command, ENDPOINT_PREFIX, EXPLORER_PART_CLSID, Look, PartInit,
    Special, encode, init_data, special,
};
use windows::Win32::Foundation::*;
use windows::Win32::System::LibraryLoader::{GetProcAddress, LoadLibraryW};
use windows::Win32::UI::WindowsAndMessaging::*;
use windows::core::{BOOL, GUID, HRESULT, HSTRING, PCWSTR, s, w};

use crate::watcher;

/// One taskbar window.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Bar {
    pub hwnd: isize,
}

/// The main taskbar and the one on each other display.
pub fn bars() -> Vec<Bar> {
    let mut found = Vec::new();
    unsafe {
        if let Ok(h) = FindWindowW(w!("Shell_TrayWnd"), PCWSTR::null()) {
            found.push(Bar { hwnd: h.0 as isize });
        }
        let mut after = HWND::default();
        while let Ok(h) = FindWindowExW(
            None,
            Some(after),
            w!("Shell_SecondaryTrayWnd"),
            PCWSTR::null(),
        ) {
            found.push(Bar { hwnd: h.0 as isize });
            after = h;
            if found.len() > 32 {
                break;
            }
        }
    }
    found
}

/// Start, search or Task View, if one is in front.
pub fn front_special() -> Option<Special> {
    let (program, class) = watcher::foreground()?;
    special(&program, &class)
}

/// The Windows build number, such as 26100.
pub fn windows_build() -> u32 {
    use windows::Win32::System::SystemInformation::OSVERSIONINFOW;
    #[link(name = "ntdll")]
    unsafe extern "system" {
        fn RtlGetVersion(info: *mut OSVERSIONINFOW) -> i32;
    }
    let mut info = OSVERSIONINFOW {
        dwOSVersionInfoSize: size_of::<OSVERSIONINFOW>() as u32,
        ..Default::default()
    };
    // RtlGetVersion is not subject to the compatibility shims GetVersionEx has.
    if unsafe { RtlGetVersion(&mut info) } == 0 {
        info.dwBuildNumber
    } else {
        0
    }
}

// --- Accent method ---------------------------------------------------------

/// `ACCENT_STATE` numbers and the colour in Windows' 0xAABBGGRR order.
/// `None` means Windows' own look.
pub fn accent_policy(a: &Appearance) -> Option<(u32, u32)> {
    let state = match a.look {
        Look::Normal => return None,
        Look::Opaque => 1,
        Look::Clear => 2,
        Look::Blur => 3,
        Look::Acrylic => 4,
    };
    let argb = if a.look == Look::Opaque {
        a.color | 0xFF00_0000
    } else {
        a.color
    };
    Some((state, abgr(argb)))
}

/// 0xAARRGGBB to 0xAABBGGRR.
pub fn abgr(argb: u32) -> u32 {
    (argb & 0xFF00_FF00) | ((argb >> 16) & 0xFF) | ((argb & 0xFF) << 16)
}

#[repr(C)]
struct AccentPolicy {
    state: u32,
    flags: u32,
    color: u32,
    animation: u32,
}

#[repr(C)]
struct CompositionData {
    attribute: u32,
    data: *mut c_void,
    size: usize,
}

type SetComposition = unsafe extern "system" fn(HWND, *mut CompositionData) -> BOOL;
const WCA_ACCENT_POLICY: u32 = 19;
/// Use the colour given.
const ACCENT_FLAG_COLOR: u32 = 2;

fn set_composition() -> Option<SetComposition> {
    unsafe {
        let user32 = LoadLibraryW(w!("user32.dll")).ok()?;
        let f = GetProcAddress(user32, s!("SetWindowCompositionAttribute"))?;
        Some(std::mem::transmute::<
            unsafe extern "system" fn() -> isize,
            SetComposition,
        >(f))
    }
}

fn accent(bar: Bar, state: u32, color: u32) -> windows::core::Result<()> {
    let set = set_composition().ok_or_else(windows::core::Error::from_thread)?;
    let mut policy = AccentPolicy {
        state,
        flags: ACCENT_FLAG_COLOR,
        color,
        animation: 0,
    };
    let mut data = CompositionData {
        attribute: WCA_ACCENT_POLICY,
        data: &raw mut policy as *mut c_void,
        size: size_of::<AccentPolicy>(),
    };
    unsafe { set(HWND(bar.hwnd as *mut c_void), &mut data) }.ok()
}

/// Applies a look with the accent method. Explorer on Windows 10 resets the
/// accent on some of its own events, so the core calls this again after each
/// situation or colour change.
pub fn accent_apply(bar: Bar, a: &Appearance) -> windows::core::Result<()> {
    match accent_policy(a) {
        Some((state, color)) => accent(bar, state, color),
        None => {
            accent_reset(bar);
            Ok(())
        }
    }
}

/// Windows' own look: the accent off, then Explorer is told the colours
/// changed so it draws its own again (VERIFY on Windows 10).
pub fn accent_reset(bar: Bar) {
    let _ = accent(bar, 0, 0);
    let text = w!("ImmersiveColorSet");
    let _ = unsafe {
        SendMessageTimeoutW(
            HWND(bar.hwnd as *mut c_void),
            WM_SETTINGCHANGE,
            WPARAM(0),
            LPARAM(text.as_ptr() as isize),
            SMTO_ABORTIFHUNG,
            500,
            None,
        )
    };
}

// --- Explorer part ---------------------------------------------------------

type Initialize = unsafe extern "system" fn(PCWSTR, u32, PCWSTR, PCWSTR, GUID, PCWSTR) -> HRESULT;

const ERROR_NOT_FOUND_HR: HRESULT = HRESULT(0x8007_0490_u32 as i32);

/// The process id of the Explorer that owns the taskbar.
pub fn explorer_pid() -> Option<u32> {
    crate::shell::shell_pid()
}

/// Asks Windows to load the Explorer part into Explorer. Explorer accepts one
/// connection name, so `known` (the number that worked before for this
/// Explorer) is tried first, then 1 to 16. Returns the number that worked.
pub fn explorer_attach(dll: &Path, init: &PartInit, known: Option<u32>) -> Result<u32, String> {
    let pid = explorer_pid().ok_or("Explorer is not running")?;
    let initialize: Initialize = unsafe {
        let xaml = LoadLibraryW(w!("Windows.UI.Xaml.dll")).map_err(|e| e.message())?;
        let f = GetProcAddress(xaml, s!("InitializeXamlDiagnosticsEx"))
            .ok_or("This Windows has no XAML diagnostics")?;
        std::mem::transmute::<unsafe extern "system" fn() -> isize, Initialize>(f)
    };
    let dll = HSTRING::from(dll.as_os_str());
    let data = HSTRING::from(init_data(init));
    let numbers = known
        .into_iter()
        .chain((1..=16).filter(|n| Some(*n) != known));
    for n in numbers {
        let endpoint = HSTRING::from(format!("{ENDPOINT_PREFIX}{n}"));
        let hr = unsafe {
            initialize(
                PCWSTR(endpoint.as_ptr()),
                pid,
                PCWSTR::null(),
                PCWSTR(dll.as_ptr()),
                GUID::from_u128(EXPLORER_PART_CLSID),
                PCWSTR(data.as_ptr()),
            )
        };
        if hr.is_ok() {
            return Ok(n);
        }
        if hr != ERROR_NOT_FOUND_HR {
            return Err(windows::core::Error::from_hresult(hr).message());
        }
    }
    Err("Explorer did not accept the connection".into())
}

fn command_message() -> u32 {
    unsafe { RegisterWindowMessageW(&HSTRING::from(COMMAND_MESSAGE)) }
}

/// Sends a look to the Explorer part on every taskbar's thread.
pub fn send_command(c: Command) {
    let (wp, lp) = encode(c);
    let message = command_message();
    for bar in bars() {
        let _ = unsafe {
            PostMessageW(
                Some(HWND(bar.hwnd as *mut c_void)),
                message,
                WPARAM(wp),
                LPARAM(lp),
            )
        };
    }
}

/// Adds a taskbar button for our hidden window and takes it away again, with
/// Windows' documented taskbar list. The taskbar's tree changes, which lets
/// the Explorer part find it (design notes, section 16).
pub fn nudge(hwnd: isize) -> windows::core::Result<()> {
    use windows::Win32::System::Com::{
        CLSCTX_INPROC_SERVER, COINIT_APARTMENTTHREADED, CoCreateInstance, CoInitializeEx,
        CoUninitialize,
    };
    use windows::Win32::UI::Shell::{ITaskbarList, TaskbarList};
    // The window thread may not have COM yet; balance only our own start.
    let started = unsafe { CoInitializeEx(None, COINIT_APARTMENTTHREADED) }.is_ok();
    let result = (|| unsafe {
        let list: ITaskbarList = CoCreateInstance(&TaskbarList, None, CLSCTX_INPROC_SERVER)?;
        let window = HWND(hwnd as *mut c_void);
        list.HrInit()?;
        list.AddTab(window)?;
        list.DeleteTab(window)
    })();
    if started {
        unsafe { CoUninitialize() };
    }
    result
}

/// The message the Explorer part reports with.
pub fn status_message() -> u32 {
    unsafe { RegisterWindowMessageW(&HSTRING::from(engine::taskbar::STATUS_MESSAGE)) }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn look(look: Look, color: u32) -> Appearance {
        Appearance {
            look,
            color,
            line: true,
        }
    }

    #[test]
    fn accent_color_is_abgr() {
        assert_eq!(abgr(0x80FF_0000), 0x8000_00FF);
        assert_eq!(abgr(0x1122_3344), 0x1144_3322);
    }

    #[test]
    fn accent_state_numbers() {
        assert_eq!(accent_policy(&look(Look::Normal, 0)), None);
        assert_eq!(
            accent_policy(&look(Look::Opaque, 0x0011_2233)),
            Some((1, 0xFF33_2211))
        );
        assert_eq!(accent_policy(&look(Look::Clear, 0)), Some((2, 0)));
        assert_eq!(accent_policy(&look(Look::Blur, 0)), Some((3, 0)));
        assert_eq!(
            accent_policy(&look(Look::Acrylic, 0x10FF_FFFF)),
            Some((4, 0x10FF_FFFF))
        );
    }

    #[test]
    #[ignore = "adds and removes a taskbar button for a moment"]
    fn nudge_works_without_com_set_up() {
        // Any top-level window of this process will do; make one.
        let class = w!("STATIC");
        let window = unsafe {
            CreateWindowExW(
                WINDOW_EX_STYLE(0),
                class,
                w!("nudge test"),
                WS_OVERLAPPED,
                0,
                0,
                10,
                10,
                None,
                None,
                None,
                None,
            )
        }
        .unwrap();
        nudge(window.0 as isize).unwrap();
        unsafe { DestroyWindow(window).unwrap() };
    }

    #[test]
    #[ignore = "needs a signed-in desktop"]
    fn taskbars_found_here() {
        assert!(!bars().is_empty());
        assert!(windows_build() >= 19041);
    }
}
