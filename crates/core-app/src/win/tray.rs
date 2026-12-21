//! The tray icon and its menu: Open, Pause or Resume, Next wallpaper, the
//! two switches (moving wallpaper, taskbar look), Quit.
//! Clicks are posted to the program's window, which handles them on its own
//! thread.

use tray_icon::menu::{CheckMenuItem, Menu, MenuEvent, MenuItem, PredefinedMenuItem};
use tray_icon::{Icon, MouseButton, MouseButtonState, TrayIcon, TrayIconBuilder, TrayIconEvent};
use windows::Win32::Foundation::{HWND, LPARAM, WPARAM};
use windows::Win32::UI::WindowsAndMessaging::PostMessageW;

use super::WM_TRAY;

pub const OPEN: usize = 1;
pub const PAUSE: usize = 2;
pub const NEXT: usize = 3;
pub const QUIT: usize = 4;
pub const WALLPAPER: usize = 5;
pub const TASKBAR: usize = 6;

pub struct Tray {
    _icon: TrayIcon,
    wallpaper: CheckMenuItem,
    taskbar: CheckMenuItem,
}

impl Tray {
    pub fn new(name: &str, hwnd: isize) -> Result<Tray, String> {
        let open = MenuItem::with_id("open", "Open", true, None);
        let pause = MenuItem::with_id("pause", "Pause or resume", true, None);
        let next = MenuItem::with_id("next", "Next wallpaper", true, None);
        let wallpaper = CheckMenuItem::with_id("wallpaper", "Moving wallpaper", true, true, None);
        let taskbar = CheckMenuItem::with_id("taskbar", "Taskbar look", true, false, None);
        let quit = MenuItem::with_id("quit", "Quit", true, None);
        let menu = Menu::new();
        menu.append_items(&[
            &open,
            &pause,
            &next,
            &PredefinedMenuItem::separator(),
            &wallpaper,
            &taskbar,
            &PredefinedMenuItem::separator(),
            &quit,
        ])
        .map_err(|e| e.to_string())?;

        let post = move |command: usize| {
            let _ = unsafe {
                PostMessageW(
                    Some(HWND(hwnd as *mut _)),
                    WM_TRAY,
                    WPARAM(command),
                    LPARAM(0),
                )
            };
        };
        MenuEvent::set_event_handler(Some(std::sync::Arc::new(move |event: MenuEvent| {
            let command = match event.id.as_ref() {
                "open" => OPEN,
                "pause" => PAUSE,
                "next" => NEXT,
                "quit" => QUIT,
                "wallpaper" => WALLPAPER,
                "taskbar" => TASKBAR,
                _ => return,
            };
            post(command);
        })));
        TrayIconEvent::set_event_handler(Some(move |event: TrayIconEvent| {
            // A left click opens the window, as people expect.
            if let TrayIconEvent::Click {
                button: MouseButton::Left,
                button_state: MouseButtonState::Up,
                ..
            } = event
            {
                post(OPEN);
            }
        }));

        let icon = TrayIconBuilder::new()
            .with_tooltip(name)
            .with_menu(Box::new(menu))
            .with_menu_on_left_click(false)
            .with_icon(logo_icon()?)
            .build()
            .map_err(|e| e.to_string())?;
        Ok(Tray {
            _icon: icon,
            wallpaper,
            taskbar,
        })
    }

    /// Shows the two switches as the settings have them.
    pub fn set_checks(&self, wallpaper: bool, taskbar: bool) {
        self.wallpaper.set_checked(wallpaper);
        self.taskbar.set_checked(taskbar);
    }
}

/// The logo's small version, 32 x 32 RGBA, made with the rest of the
/// artwork in `assets/logo`.
const TRAY_RGBA: &[u8] = include_bytes!("../../../../assets/logo/tray-32.rgba");

fn logo_icon() -> Result<Icon, String> {
    Icon::from_rgba(TRAY_RGBA.to_vec(), 32, 32).map_err(|e| e.to_string())
}

#[cfg(test)]
mod tests {
    #[test]
    fn the_tray_picture_is_32_by_32() {
        assert_eq!(super::TRAY_RGBA.len(), 32 * 32 * 4);
        assert!(super::logo_icon().is_ok());
    }
}
