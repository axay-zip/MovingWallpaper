//! Windows' light or dark app mode.

use windows::Win32::System::Registry::{HKEY_CURRENT_USER, RRF_RT_REG_DWORD, RegGetValueW};
use windows::core::w;

/// Whether Windows' apps are set to dark (Settings > Personalisation >
/// Colours). Light when it cannot be read, as Windows starts out.
pub fn apps_dark() -> bool {
    let mut value = 1u32;
    let mut size = size_of::<u32>() as u32;
    let read = unsafe {
        RegGetValueW(
            HKEY_CURRENT_USER,
            w!(r"Software\Microsoft\Windows\CurrentVersion\Themes\Personalize"),
            w!("AppsUseLightTheme"),
            RRF_RT_REG_DWORD,
            None,
            Some((&mut value as *mut u32).cast()),
            Some(&mut size),
        )
    };
    read.is_ok() && value == 0
}

/// Whether a `WM_SETTINGCHANGE` with this text can be a change of mode.
pub fn is_mode_change(text: &str) -> bool {
    text == "ImmersiveColorSet"
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_mode_can_be_read() {
        // Either answer is right; reading it must not fail or hang.
        let _ = apps_dark();
    }

    #[test]
    fn only_the_colour_set_message_counts() {
        assert!(is_mode_change("ImmersiveColorSet"));
        assert!(!is_mode_change("Environment"));
        assert!(!is_mode_change(""));
    }
}
