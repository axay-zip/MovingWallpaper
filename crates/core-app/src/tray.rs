//! The tray icon and its menu: Open, Pause or Resume, Next wallpaper, Quit.
//! Clicks are posted to the program's window, which handles them on its own
//! thread.

use tray_icon::menu::{Menu, MenuEvent, MenuItem, PredefinedMenuItem};
use tray_icon::{Icon, MouseButton, MouseButtonState, TrayIcon, TrayIconBuilder, TrayIconEvent};
use windows::Win32::Foundation::{HWND, LPARAM, WPARAM};
use windows::Win32::UI::WindowsAndMessaging::PostMessageW;

use crate::WM_TRAY;

pub const OPEN: usize = 1;
pub const PAUSE: usize = 2;
pub const NEXT: usize = 3;
pub const QUIT: usize = 4;

pub struct Tray {
    _icon: TrayIcon,
}

impl Tray {
    pub fn new(name: &str, hwnd: isize) -> Result<Tray, String> {
        let open = MenuItem::with_id("open", "Open", true, None);
        let pause = MenuItem::with_id("pause", "Pause or resume", true, None);
        let next = MenuItem::with_id("next", "Next wallpaper", true, None);
        let quit = MenuItem::with_id("quit", "Quit", true, None);
        let menu = Menu::new();
        menu.append_items(&[
            &open,
            &pause,
            &next,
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
            .with_icon(placeholder_icon()?)
            .build()
            .map_err(|e| e.to_string())?;
        Ok(Tray { _icon: icon })
    }
}

/// A plain icon until the real logo exists: a rounded square with a wave.
fn placeholder_icon() -> Result<Icon, String> {
    const SIZE: u32 = 32;
    let mut rgba = Vec::with_capacity((SIZE * SIZE * 4) as usize);
    for y in 0..SIZE {
        for x in 0..SIZE {
            let (fx, fy) = (x as f32, y as f32);
            let corner = |cx: f32, cy: f32| ((fx - cx).powi(2) + (fy - cy).powi(2)).sqrt() > 6.0;
            let outside = (fx < 6.0 && fy < 6.0 && corner(6.0, 6.0))
                || (fx > 25.0 && fy < 6.0 && corner(25.0, 6.0))
                || (fx < 6.0 && fy > 25.0 && corner(6.0, 25.0))
                || (fx > 25.0 && fy > 25.0 && corner(25.0, 25.0));
            let wave = 18.0 + 4.0 * (fx / 5.0).sin();
            let (r, g, b, a) = if outside {
                (0, 0, 0, 0)
            } else if fy > wave {
                (0x1D, 0x9E, 0x75, 255)
            } else {
                (0x53, 0x4A, 0xB7, 255)
            };
            rgba.extend_from_slice(&[r, g, b, a]);
        }
    }
    Icon::from_rgba(rgba, SIZE, SIZE).map_err(|e| e.to_string())
}
