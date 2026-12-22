//! The real desktop background, through `IDesktopWallpaper`.

use std::collections::BTreeMap;
use std::ffi::OsString;
use std::marker::PhantomData;
use std::os::windows::ffi::OsStringExt;

use windows::Win32::Foundation::{
    COLORREF, E_ACCESSDENIED, ERROR_FILE_NOT_FOUND, ERROR_PATH_NOT_FOUND, ERROR_SUCCESS,
    WIN32_ERROR,
};
use windows::Win32::System::Com::*;
use windows::Win32::System::Registry::*;
use windows::Win32::UI::Shell::*;
use windows::core::{Error, GUID, HSTRING, PWSTR};

use std::path::{Path, PathBuf};

pub use engine::background::*;

const NOT_READ: &str = "Windows does not tell what the desktop background is";
const NOT_SET: &str = "Windows did not change the desktop background";
const FORBIDDEN: &str = "The settings of this computer do not allow changing the background";

const BACKGROUND_KEY: &str = r"Software\Microsoft\Windows\CurrentVersion\Explorer\Wallpapers";
const SPOTLIGHT_KEY: &str = r"Software\Microsoft\Windows\CurrentVersion\DesktopSpotlight\Settings";
const VIRTUAL_DESKTOPS_KEY: &str =
    r"Software\Microsoft\Windows\CurrentVersion\Explorer\VirtualDesktops";
const POLICIES_KEY: &str = r"Software\Microsoft\Windows\CurrentVersion\Policies";

/// Asks Windows anew each time, as Explorer may have been restarted.
#[derive(Debug, Clone, Copy, Default)]
pub struct WindowsBackend;

impl Backend for WindowsBackend {
    fn read(&self) -> Result<Reading, StillError> {
        let wallpaper = Wallpaper::open().map_err(|e| from_windows(NOT_READ, e))?;
        let (now, status) = wallpaper.read().map_err(|e| from_windows(NOT_READ, e))?;
        let signs = judge(&Signs {
            status,
            background_type: read_number(HKEY_CURRENT_USER, BACKGROUND_KEY, "BackgroundType"),
            desktop_spotlight: read_number(HKEY_CURRENT_USER, SPOTLIGHT_KEY, "EnabledState"),
            pictures: now.per_display.values().flatten().cloned().collect(),
        });
        let refusal = signs.err();
        Ok(Reading { now, refusal })
    }

    fn set(&mut self, display: &str, image: Option<&Path>) -> Result<(), StillError> {
        refuse_if_forbidden()?;
        let set = || unsafe {
            let wallpaper = Wallpaper::open()?;
            match image {
                Some(image) => wallpaper
                    .object
                    .SetWallpaper(&HSTRING::from(display), &HSTRING::from(image)),
                // The documented way to a plain colour: "When the desktop
                // background is disabled, a solid color is shown in its place."
                // VERIFY: that `GetWallpaper` gives nothing afterwards, and
                // that the settings then say "Solid color".
                None => wallpaper.object.Enable(false),
            }
        };
        set().map_err(|e| from_windows(NOT_SET, e))
    }

    fn set_look(&mut self, position: i32, colour: u32) -> Result<(), StillError> {
        refuse_if_forbidden()?;
        let set = || unsafe {
            let wallpaper = Wallpaper::open()?;
            let object = &wallpaper.object;
            if object.GetBackgroundColor()?.0 != colour {
                object.SetBackgroundColor(COLORREF(colour))?;
            }
            if object.GetPosition()?.0 != position {
                object.SetPosition(DESKTOP_WALLPAPER_POSITION(position))?;
            }
            Ok(())
        };
        set().map_err(|e| from_windows(NOT_SET, e))
    }

    /// VERIFY: Windows 11 keeps a background per virtual desktop in the
    /// registry. Nothing of this is documented, nor whether `IDesktopWallpaper`
    /// changes only the desktop in front.
    fn desktops(&self) -> Option<Vec<Option<PathBuf>>> {
        let keys = format!(r"{VIRTUAL_DESKTOPS_KEY}\Desktops");
        let ids = read_bytes(HKEY_CURRENT_USER, VIRTUAL_DESKTOPS_KEY, "VirtualDesktopIDs").ok()?;
        let any_keys = !subkeys(HKEY_CURRENT_USER, &keys).is_empty();
        let names = desktop_names(ids.as_deref(), any_keys)?;
        let picture = |name: &String| {
            let key = format!(r"{keys}\{name}");
            read_text(HKEY_CURRENT_USER, &key, "Wallpaper").map(PathBuf::from)
        };
        Some(names.iter().map(picture).collect())
    }
}

/// The names of the keys of all virtual desktops that exist, from the list of
/// their ids. `None` if it makes no sense.
///
/// The keys themselves cannot be counted: those of closed desktops stay.
fn desktop_names(ids: Option<&[u8]>, any_keys: bool) -> Option<Vec<String>> {
    let Some(ids) = ids else {
        // Virtual desktops were never used, so there is only the one.
        return (!any_keys).then(|| vec![String::new()]);
    };
    let (ids, rest) = ids.as_chunks::<16>();
    if ids.is_empty() || !rest.is_empty() {
        return None;
    }
    let name = |id: &[u8; 16]| {
        let [a, b, c, d, e, f, g, h, last @ ..] = *id;
        let id = GUID::from_values(
            u32::from_le_bytes([a, b, c, d]),
            u16::from_le_bytes([e, f]),
            u16::from_le_bytes([g, h]),
            last,
        );
        format!("{{{id:?}}}")
    };
    Some(ids.iter().map(name).collect())
}

/// What tells whether the background can be restored.
#[derive(Debug)]
struct Signs {
    /// `DESKTOP_SLIDESHOW_STATE` flags.
    status: i32,
    background_type: Option<u32>,
    desktop_spotlight: Option<u32>,
    pictures: Vec<PathBuf>,
}

/// Refuses everything that is not certainly a picture or a colour.
///
/// A slideshow is known from the documented `GetStatus`. There is no official
/// way to ask for Spotlight, so any one of these signs is enough:
/// - `BackgroundType` in the registry: 0 is a picture, 1 a colour, 2 a
///   slideshow, 3 Spotlight. Another value is taken for Spotlight. None at
///   all is fine without any other sign: new accounts may not have it yet.
/// - `EnabledState` of the desktop Spotlight is there and not 0.
/// - A picture lies in a folder that Spotlight downloads to.
///
/// VERIFY: all three, with Spotlight switched on, on Windows 10 and 11.
fn judge(signs: &Signs) -> Result<(), StillError> {
    const FOLDERS: [&str; 2] = [
        r"\microsoft\irisservice\",
        r"\microsoft.windows.contentdeliverymanager_",
    ];
    if signs.status & DSS_SLIDESHOW.0 != 0 || signs.background_type == Some(2) {
        return Err(StillError::Slideshow);
    }
    let downloaded = |path: &PathBuf| {
        FOLDERS
            .iter()
            .any(|f| path.to_string_lossy().to_lowercase().contains(f))
    };
    let spotlight = !matches!(signs.background_type, None | Some(0 | 1))
        || signs.desktop_spotlight.is_some_and(|state| state != 0)
        || signs.pictures.iter().any(downloaded);
    if spotlight {
        return Err(StillError::Spotlight);
    }
    Ok(())
}

/// COM on this thread, for as long as this exists.
struct Com {
    entered: bool,
    /// COM has to be left on the thread that entered it.
    one_thread: PhantomData<*const ()>,
}

impl Com {
    fn enter() -> Self {
        Com {
            // Fails if the thread uses COM in another way, which works as well.
            entered: unsafe { CoInitializeEx(None, COINIT_MULTITHREADED) }.is_ok(),
            one_thread: PhantomData,
        }
    }
}

impl Drop for Com {
    fn drop(&mut self) {
        if self.entered {
            unsafe { CoUninitialize() };
        }
    }
}

struct Wallpaper {
    // Dropped before COM is left.
    object: IDesktopWallpaper,
    _com: Com,
}

impl Wallpaper {
    fn open() -> windows::core::Result<Self> {
        let com = Com::enter();
        Ok(Wallpaper {
            object: unsafe { CoCreateInstance(&DesktopWallpaper, None, CLSCTX_ALL)? },
            _com: com,
        })
    }

    /// The background of the connected displays, and the slideshow's state.
    fn read(&self) -> windows::core::Result<(Original, i32)> {
        let mut per_display = BTreeMap::new();
        unsafe {
            for index in 0..self.object.GetMonitorDevicePathCount()? {
                let id = take(self.object.GetMonitorDevicePathAt(index)?);
                let name = HSTRING::from(&*id);
                // Windows also lists displays that are not connected. For
                // those the area is empty.
                let connected = self
                    .object
                    .GetMonitorRECT(&name)
                    .is_ok_and(|area| area.right > area.left);
                if id.is_empty() || !connected {
                    continue;
                }
                let picture = take(self.object.GetWallpaper(&name)?);
                let picture = (!picture.is_empty()).then(|| picture.into());
                per_display.insert(id.to_string_lossy().into_owned(), picture);
            }
            let now = Original {
                per_display,
                position: self.object.GetPosition()?.0,
                colour: self.object.GetBackgroundColor()?.0,
            };
            Ok((now, self.object.GetStatus()?.0))
        }
    }
}

/// Takes over a text that COM has allocated.
fn take(text: PWSTR) -> OsString {
    if text.is_null() {
        return OsString::new();
    }
    // SAFETY: a text from COM ends with a zero, and is ours to free.
    unsafe {
        let owned = OsString::from_wide(text.as_wide());
        CoTaskMemFree(Some(text.0.cast()));
        owned
    }
}

fn from_windows(text: &str, e: Error) -> StillError {
    let text = if e.code() == E_ACCESSDENIED {
        FORBIDDEN
    } else {
        text
    };
    failed(text, e.code())
}

/// Group policies that fix the background: "Prevent changing desktop
/// background" and "Desktop Wallpaper". VERIFY: Windows may refuse by itself,
/// but says so nowhere.
fn refuse_if_forbidden() -> Result<(), StillError> {
    let locked = format!(r"{POLICIES_KEY}\ActiveDesktop");
    let fixed = format!(r"{POLICIES_KEY}\System");
    let forbidden = [HKEY_CURRENT_USER, HKEY_LOCAL_MACHINE]
        .into_iter()
        .any(|root| {
            read_number(root, &locked, "NoChangingWallPaper").is_some_and(|n| n != 0)
                || read_text(root, &fixed, "Wallpaper").is_some_and(|t| !t.is_empty())
        });
    if forbidden {
        return Err(system(FORBIDDEN));
    }
    Ok(())
}

fn read_number(root: HKEY, key: &str, name: &str) -> Option<u32> {
    let (mut value, mut size) = (0u32, 4u32);
    let result = unsafe {
        RegGetValueW(
            root,
            &HSTRING::from(key),
            &HSTRING::from(name),
            RRF_RT_REG_DWORD,
            None,
            Some((&raw mut value).cast()),
            Some(&mut size),
        )
    };
    (result == ERROR_SUCCESS).then_some(value)
}

/// A text of at most 1023 characters. Longer ones count as missing.
fn read_text(root: HKEY, key: &str, name: &str) -> Option<OsString> {
    let mut text = [0u16; 1024];
    let mut size = size_of_val(&text) as u32;
    let result = unsafe {
        RegGetValueW(
            root,
            &HSTRING::from(key),
            &HSTRING::from(name),
            RRF_RT_REG_SZ,
            None,
            Some(text.as_mut_ptr().cast()),
            Some(&mut size),
        )
    };
    (result == ERROR_SUCCESS).then(|| until_zero(&text))
}

/// `Ok(None)` if the value does not exist.
fn read_bytes(root: HKEY, key: &str, name: &str) -> Result<Option<Vec<u8>>, WIN32_ERROR> {
    // Room for 256 virtual desktops.
    let mut bytes = vec![0u8; 4096];
    let mut size = bytes.len() as u32;
    let result = unsafe {
        RegGetValueW(
            root,
            &HSTRING::from(key),
            &HSTRING::from(name),
            RRF_RT_REG_BINARY,
            None,
            Some(bytes.as_mut_ptr().cast()),
            Some(&mut size),
        )
    };
    match result {
        ERROR_SUCCESS => {
            bytes.truncate(size as usize);
            Ok(Some(bytes))
        }
        ERROR_FILE_NOT_FOUND | ERROR_PATH_NOT_FOUND => Ok(None),
        code => Err(code),
    }
}

fn until_zero(text: &[u16]) -> OsString {
    let end = text.iter().position(|c| *c == 0).unwrap_or(text.len());
    OsString::from_wide(&text[..end])
}

fn subkeys(root: HKEY, key: &str) -> Vec<OsString> {
    let mut names = Vec::new();
    let mut open = HKEY::default();
    unsafe {
        if RegOpenKeyExW(root, &HSTRING::from(key), None, KEY_READ, &mut open) != ERROR_SUCCESS {
            return names;
        }
        loop {
            // Names have at most 255 characters.
            let mut name = [0u16; 256];
            let mut length = name.len() as u32;
            let result = RegEnumKeyExW(
                open,
                names.len() as u32,
                Some(PWSTR(name.as_mut_ptr())),
                &mut length,
                None,
                None,
                None,
                None,
            );
            if result != ERROR_SUCCESS {
                break;
            }
            names.push(until_zero(&name));
        }
        let _ = RegCloseKey(open);
    }
    names
}

#[cfg(test)]
mod tests;
