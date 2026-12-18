//! Lists the connected displays.

use engine::Display;
use engine::pause::Area;
use windows::Win32::Devices::Display::*;
use windows::Win32::Foundation::*;
use windows::Win32::Graphics::Gdi::*;
use windows::Win32::UI::HiDpi::*;
use windows::Win32::UI::WindowsAndMessaging::MONITORINFOF_PRIMARY;
use windows::core::{BOOL, Error, PCWSTR, Result};

/// Makes Windows report and accept real pixels on every display.
///
/// Call this once at program start, before any window exists: Windows fixes
/// the setting with the first window. Without it, `displays` returns scaled
/// sizes and surfaces get the wrong size. Calling it again is harmless.
pub fn enable_dpi_awareness() -> Result<()> {
    let wanted = DPI_AWARENESS_CONTEXT_PER_MONITOR_AWARE_V2;
    unsafe {
        SetProcessDpiAwarenessContext(wanted).or_else(|e| {
            // Refused when already set, which is fine if it was set to this.
            let same = AreDpiAwarenessContextsEqual(GetThreadDpiAwarenessContext(), wanted);
            if same.as_bool() { Ok(()) } else { Err(e) }
        })
    }
}

/// All displays of the desktop. Empty when none is connected.
///
/// Fails if Windows cannot tell right now, which can happen while displays are
/// changing. Keep the previous list then, and ask again a little later.
pub fn displays() -> Result<Vec<Display>> {
    let names = monitor_names()?;
    let list = monitors()?
        .into_iter()
        .filter_map(|m| read_display(m, &names).transpose())
        .collect::<Result<_>>()?;
    Ok(without_mirrors(list))
}

fn monitors() -> Result<Vec<HMONITOR>> {
    unsafe extern "system" fn collect(m: HMONITOR, _: HDC, _: *mut RECT, list: LPARAM) -> BOOL {
        // `list` points to the vector below, which outlives the enumeration.
        unsafe { (*(list.0 as *mut Vec<HMONITOR>)).push(m) };
        true.into()
    }
    let mut list: Vec<HMONITOR> = Vec::new();
    let data = LPARAM(&raw mut list as isize);
    unsafe { EnumDisplayMonitors(None, None, Some(collect), data).ok()? };
    Ok(list)
}

/// A connected monitor, and the adapter output that feeds it.
#[derive(Debug)]
struct MonitorName {
    adapter: String,
    path: String,
    name: String,
}

/// Empty where Windows never tells, as in remote sessions. `identify` then uses
/// its fallback.
fn monitor_names() -> Result<Vec<MonitorName>> {
    let paths = paths_or_fallback(ask_again_if_grown(active_paths))?;
    Ok(paths.iter().filter_map(monitor_name).collect())
}

/// A failure must not look like "no monitor paths": every display would change
/// its id, and all wallpapers would seem to be removed.
fn paths_or_fallback<T>(answer: std::result::Result<Vec<T>, WIN32_ERROR>) -> Result<Vec<T>> {
    match answer {
        Ok(paths) => Ok(paths),
        Err(ERROR_NOT_SUPPORTED | ERROR_ACCESS_DENIED) => Ok(Vec::new()),
        Err(code) => Err(Error::from_hresult(code.to_hresult())),
    }
}

/// A display connected between asking for the size and asking for the list makes
/// the buffer too small. Limited, so that a faulty driver cannot hang the app.
fn ask_again_if_grown<T>(
    mut ask: impl FnMut() -> std::result::Result<T, WIN32_ERROR>,
) -> std::result::Result<T, WIN32_ERROR> {
    let mut answer = ask();
    for _ in 1..5 {
        if !matches!(answer, Err(ERROR_INSUFFICIENT_BUFFER)) {
            break;
        }
        answer = ask();
    }
    answer
}

fn active_paths() -> std::result::Result<Vec<DISPLAYCONFIG_PATH_INFO>, WIN32_ERROR> {
    let check = |code| {
        if code == ERROR_SUCCESS {
            Ok(())
        } else {
            Err(code)
        }
    };
    let (mut path_count, mut mode_count) = (0, 0);
    let flags = QDC_ONLY_ACTIVE_PATHS;
    check(unsafe { GetDisplayConfigBufferSizes(flags, &mut path_count, &mut mode_count) })?;
    let mut paths = vec![DISPLAYCONFIG_PATH_INFO::default(); path_count as usize];
    let mut modes = vec![DISPLAYCONFIG_MODE_INFO::default(); mode_count as usize];
    check(unsafe {
        QueryDisplayConfig(
            flags,
            &mut path_count,
            paths.as_mut_ptr(),
            &mut mode_count,
            modes.as_mut_ptr(),
            None,
        )
    })?;
    paths.truncate(path_count as usize);
    Ok(paths)
}

fn monitor_name(path: &DISPLAYCONFIG_PATH_INFO) -> Option<MonitorName> {
    let mut source = DISPLAYCONFIG_SOURCE_DEVICE_NAME {
        header: DISPLAYCONFIG_DEVICE_INFO_HEADER {
            r#type: DISPLAYCONFIG_DEVICE_INFO_GET_SOURCE_NAME,
            size: size_of::<DISPLAYCONFIG_SOURCE_DEVICE_NAME>() as u32,
            adapterId: path.sourceInfo.adapterId,
            id: path.sourceInfo.id,
        },
        ..Default::default()
    };
    let mut target = DISPLAYCONFIG_TARGET_DEVICE_NAME {
        header: DISPLAYCONFIG_DEVICE_INFO_HEADER {
            r#type: DISPLAYCONFIG_DEVICE_INFO_GET_TARGET_NAME,
            size: size_of::<DISPLAYCONFIG_TARGET_DEVICE_NAME>() as u32,
            adapterId: path.targetInfo.adapterId,
            id: path.targetInfo.id,
        },
        ..Default::default()
    };
    // Windows writes the whole structure, so the pointers must cover all of it
    // and not just the header.
    let ok = unsafe {
        DisplayConfigGetDeviceInfo((&raw mut source).cast()) == 0
            && DisplayConfigGetDeviceInfo((&raw mut target).cast()) == 0
    };
    ok.then(|| MonitorName {
        adapter: text(&source.viewGdiDeviceName),
        path: text(&target.monitorDevicePath),
        name: text(&target.monitorFriendlyDeviceName),
    })
}

/// `None` if the monitor has gone since it was listed.
fn read_display(monitor: HMONITOR, names: &[MonitorName]) -> Result<Option<Display>> {
    let mut info = MONITORINFOEXW::default();
    info.monitorInfo.cbSize = size_of::<MONITORINFOEXW>() as u32;
    let (mut dpi, mut dpi_y) = (0, 0);
    unsafe {
        if let Err(e) = GetMonitorInfoW(monitor, (&raw mut info).cast()).ok() {
            let gone = e.code() == ERROR_INVALID_MONITOR_HANDLE.to_hresult();
            return if gone { Ok(None) } else { Err(e) };
        }
        GetDpiForMonitor(monitor, MDT_EFFECTIVE_DPI, &mut dpi, &mut dpi_y)?;
    }
    let (id, name) = identify(&text(&info.szDevice), names);
    let area = |r: RECT| Area {
        left: r.left,
        top: r.top,
        right: r.right,
        bottom: r.bottom,
    };
    Ok(Some(Display {
        id,
        name,
        area: area(info.monitorInfo.rcMonitor),
        work_area: area(info.monitorInfo.rcWork),
        refresh: refresh_rate(reported_refresh(&info.szDevice)),
        scale: dpi as f32 / 96.0,
        primary: info.monitorInfo.dwFlags & MONITORINFOF_PRIMARY != 0,
    }))
}

/// The id and readable name of the monitor on this adapter output.
fn identify(adapter: &str, monitors: &[MonitorName]) -> (String, String) {
    // Mirrored monitors share one output. The first one stands for all.
    let found = monitors
        .iter()
        .find(|m| m.adapter == adapter && !m.path.is_empty());
    // Without a monitor path, the adapter's device name has to do. It names the
    // output and not the monitor, so it may change after a reboot.
    let id = found.map_or(adapter, |m| &m.path).to_string();
    let name = match found {
        Some(m) if !m.name.is_empty() => m.name.clone(),
        // Built-in laptop panels have no name. `\\.\DISPLAY1` gives "Display 1".
        _ => format!(
            "Display {}",
            adapter.trim_start_matches(|c: char| !c.is_ascii_digit())
        ),
    };
    (id, name)
}

/// What Windows says about an adapter output, or 0 if it does not answer.
fn reported_refresh(device: &[u16; 32]) -> u32 {
    let mut mode = DEVMODEW {
        dmSize: size_of::<DEVMODEW>() as u16,
        ..Default::default()
    };
    let device = PCWSTR(device.as_ptr());
    let known = unsafe { EnumDisplaySettingsW(device, ENUM_CURRENT_SETTINGS, &mut mode) };
    if known.as_bool() {
        mode.dmDisplayFrequency
    } else {
        0
    }
}

/// Windows uses 0 and 1 for "the hardware's default".
fn refresh_rate(reported: u32) -> u32 {
    if reported > 1 { reported } else { 60 }
}

/// Mirrored screens show the same area, so one entry stands for them all.
fn without_mirrors(list: Vec<Display>) -> Vec<Display> {
    let mut kept: Vec<Display> = Vec::with_capacity(list.len());
    for display in list {
        if !kept.iter().any(|k| k.area == display.area) {
            kept.push(display);
        }
    }
    kept
}

/// Reads a fixed buffer up to its terminating zero.
fn text(buffer: &[u16]) -> String {
    let end = buffer.iter().position(|&c| c == 0).unwrap_or(buffer.len());
    String::from_utf16_lossy(&buffer[..end])
}

#[cfg(test)]
mod tests {
    use super::*;

    fn monitor(adapter: &str, path: &str, name: &str) -> MonitorName {
        MonitorName {
            adapter: adapter.into(),
            path: path.into(),
            name: name.into(),
        }
    }

    fn at(id: &str, left: i32) -> Display {
        let area = Area {
            left,
            top: 0,
            right: left + 1920,
            bottom: 1080,
        };
        Display {
            id: id.into(),
            name: id.into(),
            area,
            work_area: area,
            refresh: 60,
            scale: 1.0,
            primary: left == 0,
        }
    }

    #[test]
    fn monitor_path_is_the_id() {
        let monitors = [
            monitor(r"\\.\DISPLAY1", r"\\?\DISPLAY#AAA", "Left"),
            monitor(r"\\.\DISPLAY2", r"\\?\DISPLAY#BBB", "Right"),
        ];
        let found = identify(r"\\.\DISPLAY2", &monitors);
        assert_eq!(found, (r"\\?\DISPLAY#BBB".into(), "Right".into()));
    }

    #[test]
    fn missing_path_falls_back_to_the_adapter() {
        let fallback = (r"\\.\DISPLAY2".to_string(), "Display 2".to_string());
        assert_eq!(identify(r"\\.\DISPLAY2", &[]), fallback);
        let nameless = [monitor(r"\\.\DISPLAY2", "", "")];
        assert_eq!(identify(r"\\.\DISPLAY2", &nameless), fallback);
    }

    #[test]
    fn built_in_panels_without_a_name_get_one() {
        let monitors = [monitor(r"\\.\DISPLAY1", r"\\?\DISPLAY#AAA", "")];
        let found = identify(r"\\.\DISPLAY1", &monitors);
        assert_eq!(found, (r"\\?\DISPLAY#AAA".into(), "Display 1".into()));
    }

    #[test]
    fn default_refresh_rate_is_taken_as_60() {
        assert_eq!([0, 1, 59, 144].map(refresh_rate), [60, 60, 59, 144]);
    }

    #[test]
    fn mirrored_displays_give_one_entry() {
        let list = without_mirrors(vec![at("a", 0), at("b", 0), at("c", 1920)]);
        assert_eq!(list, vec![at("a", 0), at("c", 1920)]);
    }

    #[test]
    fn text_stops_at_the_first_zero() {
        assert_eq!(text(&[0x41, 0x42, 0, 0x43]), "AB");
        assert_eq!(text(&[0x41, 0x42]), "AB");
    }

    #[test]
    fn only_an_unavailable_query_falls_back() {
        for code in [ERROR_NOT_SUPPORTED, ERROR_ACCESS_DENIED] {
            assert_eq!(paths_or_fallback::<u8>(Err(code)), Ok(vec![]));
        }
        for code in [
            ERROR_GEN_FAILURE,
            ERROR_INVALID_PARAMETER,
            ERROR_INSUFFICIENT_BUFFER,
        ] {
            let error = paths_or_fallback::<u8>(Err(code)).map_err(|e| e.code());
            assert_eq!(error, Err(code.to_hresult()));
        }
        assert_eq!(paths_or_fallback(Ok(vec![1, 2])), Ok(vec![1, 2]));
    }

    #[test]
    fn growing_list_is_asked_for_at_most_five_times() {
        let mut tries = 0;
        let answer = ask_again_if_grown(|| -> std::result::Result<(), _> {
            tries += 1;
            Err(ERROR_INSUFFICIENT_BUFFER)
        });
        assert_eq!((answer, tries), (Err(ERROR_INSUFFICIENT_BUFFER), 5));
    }

    #[test]
    fn only_a_short_buffer_is_asked_for_again() {
        let mut answers = [Err(ERROR_INSUFFICIENT_BUFFER), Ok(7)].into_iter();
        assert_eq!(ask_again_if_grown(|| answers.next().unwrap()), Ok(7));
        let mut answers = [Err(ERROR_GEN_FAILURE), Ok(7)].into_iter();
        let answer = ask_again_if_grown(|| answers.next().unwrap());
        assert_eq!(answer, Err(ERROR_GEN_FAILURE));
    }

    #[test]
    fn monitor_that_has_gone_is_skipped() {
        let gone = HMONITOR(usize::MAX as *mut _);
        let read = read_display(gone, &[]);
        assert!(matches!(read, Ok(None)), "{read:?}");
    }

    #[test]
    fn unreadable_refresh_rate_becomes_the_default() {
        let mut device = [0; 32];
        for (to, from) in device.iter_mut().zip(r"\\.\NO-SUCH-DISPLAY".encode_utf16()) {
            *to = from;
        }
        assert_eq!(refresh_rate(reported_refresh(&device)), 60);
    }

    /// Holds on any PC, also on one without a display.
    #[test]
    fn real_displays_make_sense() {
        enable_dpi_awareness().unwrap();
        // A second call must not fail.
        enable_dpi_awareness().unwrap();
        let connected =
            !unsafe { MonitorFromPoint(Default::default(), MONITOR_DEFAULTTONULL) }.is_invalid();
        let list = displays().unwrap();
        assert_eq!(!list.is_empty(), connected);
        assert_eq!(list.iter().filter(|d| d.primary).count(), list.len().min(1));
        for d in &list {
            assert!(!d.id.is_empty() && !d.name.is_empty());
            assert!(d.area.right > d.area.left && d.area.bottom > d.area.top);
            assert!(d.work_area.left >= d.area.left && d.work_area.right <= d.area.right);
            assert!(d.work_area.top >= d.area.top && d.work_area.bottom <= d.area.bottom);
            assert!(d.scale >= 1.0 && d.refresh > 1);
            assert_eq!(list.iter().filter(|other| other.id == d.id).count(), 1);
        }
    }
}
