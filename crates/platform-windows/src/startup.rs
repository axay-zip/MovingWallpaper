//! Starting with the computer, through the current user's Run key. No
//! administrator rights are needed, and the person can see and turn it off in
//! Windows' own list of start-up apps.

use std::path::Path;

use windows::Win32::Foundation::{ERROR_FILE_NOT_FOUND, WIN32_ERROR};
use windows::Win32::System::Registry::*;
use windows::core::{HSTRING, Result};

const RUN: &str = r"Software\Microsoft\Windows\CurrentVersion\Run";

/// The command Windows runs: the program, quoted, started quietly.
pub fn start_command(exe: &Path) -> String {
    format!("\"{}\" --background", exe.display())
}

/// Adds or removes the app's entry. `name` is the app's name from branding.
pub fn set_start_with_computer(name: &str, exe: &Path, on: bool) -> Result<()> {
    set_run_value(RUN, name, &start_command(exe), on)
}

/// Whether the entry exists and points at this program.
pub fn starts_with_computer(name: &str, exe: &Path) -> bool {
    run_value(RUN, name).is_some_and(|v| v == start_command(exe))
}

fn ok(code: WIN32_ERROR) -> Result<()> {
    code.ok()
}

pub(crate) fn set_run_value(key: &str, name: &str, command: &str, on: bool) -> Result<()> {
    unsafe {
        let mut hkey = HKEY::default();
        ok(RegCreateKeyExW(
            HKEY_CURRENT_USER,
            &HSTRING::from(key),
            None,
            None,
            REG_OPTION_NON_VOLATILE,
            KEY_SET_VALUE,
            None,
            &mut hkey,
            None,
        ))?;
        let result = if on {
            let wide: Vec<u16> = command.encode_utf16().chain([0]).collect();
            let bytes = std::slice::from_raw_parts(wide.as_ptr().cast::<u8>(), wide.len() * 2);
            ok(RegSetValueExW(
                hkey,
                &HSTRING::from(name),
                None,
                REG_SZ,
                Some(bytes),
            ))
        } else {
            match RegDeleteValueW(hkey, &HSTRING::from(name)) {
                // Already off.
                e if e == ERROR_FILE_NOT_FOUND => Ok(()),
                e => ok(e),
            }
        };
        let _ = RegCloseKey(hkey);
        result
    }
}

pub(crate) fn run_value(key: &str, name: &str) -> Option<String> {
    unsafe {
        let mut size = 0u32;
        let (key, name) = (HSTRING::from(key), HSTRING::from(name));
        RegGetValueW(
            HKEY_CURRENT_USER,
            &key,
            &name,
            RRF_RT_REG_SZ,
            None,
            None,
            Some(&mut size),
        )
        .ok()
        .ok()?;
        let mut buf = vec![0u16; (size as usize).div_ceil(2)];
        RegGetValueW(
            HKEY_CURRENT_USER,
            &key,
            &name,
            RRF_RT_REG_SZ,
            None,
            Some(buf.as_mut_ptr().cast()),
            Some(&mut size),
        )
        .ok()
        .ok()?;
        let end = buf.iter().position(|c| *c == 0).unwrap_or(buf.len());
        Some(String::from_utf16_lossy(&buf[..end]))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// A key of its own under the user's software, deleted afterwards. The
    /// real Run key is never touched by tests.
    struct TestKey(String);

    impl TestKey {
        fn new() -> Self {
            TestKey(format!(
                r"Software\WallpaperAppTests\startup-{}-{}",
                std::process::id(),
                std::time::SystemTime::now()
                    .duration_since(std::time::UNIX_EPOCH)
                    .unwrap()
                    .as_nanos()
            ))
        }
    }

    impl Drop for TestKey {
        fn drop(&mut self) {
            unsafe {
                let _ = RegDeleteTreeW(HKEY_CURRENT_USER, &HSTRING::from(&self.0));
                let _ = RegDeleteKeyW(
                    HKEY_CURRENT_USER,
                    &HSTRING::from(r"Software\WallpaperAppTests"),
                );
            }
        }
    }

    #[test]
    fn the_command_is_quoted_and_quiet() {
        let exe = Path::new(r"C:\Program Files\Example App\example.exe");
        assert_eq!(
            start_command(exe),
            "\"C:\\Program Files\\Example App\\example.exe\" --background"
        );
    }

    #[test]
    fn turning_on_and_off() {
        let key = TestKey::new();
        let cmd = start_command(Path::new(r"C:\Apps\example.exe"));
        set_run_value(&key.0, "Example App", &cmd, true).unwrap();
        assert_eq!(
            run_value(&key.0, "Example App").as_deref(),
            Some(cmd.as_str())
        );
        set_run_value(&key.0, "Example App", &cmd, false).unwrap();
        assert_eq!(run_value(&key.0, "Example App"), None);
    }

    #[test]
    fn turning_off_twice_is_harmless() {
        let key = TestKey::new();
        set_run_value(&key.0, "Example App", "x", false).unwrap();
        set_run_value(&key.0, "Example App", "x", false).unwrap();
    }

    #[test]
    fn other_entries_are_left_alone() {
        let key = TestKey::new();
        set_run_value(&key.0, "Someone Else", "other", true).unwrap();
        set_run_value(&key.0, "Example App", "ours", true).unwrap();
        set_run_value(&key.0, "Example App", "ours", false).unwrap();
        assert_eq!(run_value(&key.0, "Someone Else").as_deref(), Some("other"));
    }
}
