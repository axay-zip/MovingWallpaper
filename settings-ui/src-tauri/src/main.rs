//! The settings window. It starts on demand, talks to the core over its pipe,
//! and ends fully when closed, so it costs nothing afterwards.
//!
//! The page gets exactly one command, `bridge`, which carries a request to the
//! core and its reply back; what the core sends unasked comes as `push`
//! events, and `lost` says the core went away.
#![cfg_attr(not(test), windows_subsystem = "windows")]

mod window_size;

use std::path::PathBuf;
use std::sync::Mutex;
use std::sync::mpsc::RecvTimeoutError;
use std::time::Duration;

use engine::settings::Theme;
use platform_windows::pipe::{Client, ClientError, PushReceiver, pipe_name};
use protocol::{Push, Reply, Request};
use tauri::webview::PageLoadEvent;
use tauri::window::Color;
use tauri::{AppHandle, Emitter, Manager, WebviewUrl, WebviewWindowBuilder};

const CONNECT: Duration = Duration::from_secs(2);
/// Inspecting a file runs a trial of up to 2 s on top of reading it.
const ANSWER: Duration = Duration::from_secs(15);
/// The window's colours before the page has loaded, as in `app.css`.
const LIGHT: Color = Color(0xf6, 0xf6, 0xf8, 0xff);
const DARK: Color = Color(0x1b, 0x1b, 0x1f, 0xff);
const PAGES: [&str; 5] = ["library", "displays", "performance", "settings", "welcome"];

/// The app's name and identifier, kept only in branding.toml.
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

/// The page asked for with `--page`, if it is one the window has.
fn page_from(args: impl IntoIterator<Item = String>) -> String {
    let mut args = args.into_iter();
    while let Some(arg) = args.next() {
        if arg == "--page"
            && let Some(page) = args.next()
            && PAGES.contains(&page.as_str())
        {
            return page;
        }
    }
    "library".into()
}

/// Whether the window is dark: the person's choice, or Windows' app setting.
fn is_dark(choice: Theme, windows_dark: bool) -> bool {
    match choice {
        Theme::Dark => true,
        Theme::Light => false,
        Theme::System => windows_dark,
    }
}

/// Windows' "app mode": 0 in `AppsUseLightTheme` means dark.
fn windows_is_dark() -> bool {
    use windows::Win32::System::Registry::{HKEY_CURRENT_USER, RRF_RT_REG_DWORD, RegGetValueW};
    use windows::core::w;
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

/// Windows' text size (Settings > Accessibility > Text size), 1 for 100%.
fn text_scale() -> f64 {
    use windows::Win32::System::Registry::{HKEY_CURRENT_USER, RRF_RT_REG_DWORD, RegGetValueW};
    use windows::core::w;
    let mut value = 100u32;
    let mut size = size_of::<u32>() as u32;
    let read = unsafe {
        RegGetValueW(
            HKEY_CURRENT_USER,
            w!(r"Software\Microsoft\Accessibility"),
            w!("TextScaleFactor"),
            RRF_RT_REG_DWORD,
            None,
            Some((&mut value as *mut u32).cast()),
            Some(&mut size),
        )
    };
    if read.is_ok() && (100..=225).contains(&value) {
        f64::from(value) / 100.0
    } else {
        1.0
    }
}

/// The window's size in scaled pixels: the welcome page fits the main
/// display's work area; the other pages get the usual size.
fn window_size(app: &tauri::App, page: &str) -> (f64, f64) {
    if page != "welcome" {
        return (960.0, 640.0);
    }
    let Ok(Some(monitor)) = app.primary_monitor() else {
        return window_size::welcome_size(1920.0, 1032.0);
    };
    let work = monitor
        .work_area()
        .size
        .to_logical::<f64>(monitor.scale_factor());
    window_size::welcome_size(work.width, work.height)
}

/// What the page reads before it starts, as a script. JSON keeps any text
/// in the name from being taken for code.
fn boot_script(name: &str, dark: bool, page: &str, text_scale: f64) -> String {
    let boot = serde_json::json!({
        "name": name,
        "theme": if dark { "dark" } else { "light" },
        "page": page,
        "textScale": text_scale,
    });
    format!("window.__BOOT__ = Object.freeze({boot});")
}

/// The connection to the core, made again when it was lost.
struct Link {
    pipe: Option<String>,
    core: PathBuf,
    client: Mutex<Option<Client>>,
}

impl Link {
    /// Connects if not connected. Pushes go to the page from then on.
    fn connected(&self, app: &AppHandle) -> Option<std::sync::MutexGuard<'_, Option<Client>>> {
        let mut client = self.client.lock().unwrap_or_else(|e| e.into_inner());
        if client.is_none() {
            let (c, pushes) = Client::connect(self.pipe.as_deref()?, CONNECT, &self.core).ok()?;
            forward_pushes(app.clone(), pushes);
            *client = Some(c);
        }
        Some(client)
    }

    fn forget(&self) {
        *self.client.lock().unwrap_or_else(|e| e.into_inner()) = None;
    }
}

/// Takes what the window needs from a new state: the files it may show, and
/// the look of its own frame, which the page cannot change.
fn take_state(app: &AppHandle, state: &protocol::State) {
    allow_files(app, state);
    if let Some(window) = app.get_webview_window("main") {
        let dark = is_dark(state.settings.theme, windows_is_dark());
        let theme = if dark {
            tauri::Theme::Dark
        } else {
            tauri::Theme::Light
        };
        if window.theme().ok() != Some(theme) {
            let _ = window.set_theme(Some(theme));
            let _ = window.set_background_color(Some(if dark { DARK } else { LIGHT }));
        }
    }
}

/// Lets the page load the wallpapers and thumbnails the core lists, and no
/// other file on the computer.
fn allow_files(app: &AppHandle, state: &protocol::State) {
    let scope = app.asset_protocol_scope();
    let library = state.settings.library.iter().map(|w| w.path.clone());
    let thumbnails = state.thumbnails.values().map(PathBuf::from);
    for file in library.chain(thumbnails) {
        if let Err(e) = scope.allow_file(&file) {
            tracing::warn!("a file cannot be shown in the window: {e}");
        }
    }
}

/// Hands the core's pushes to the page until the connection ends.
fn forward_pushes(app: AppHandle, pushes: PushReceiver) {
    let spawned = std::thread::Builder::new()
        .name("pushes".into())
        .spawn(move || {
            loop {
                match pushes.recv_timeout(Duration::from_secs(60)) {
                    Ok(push) => {
                        if let Push::State(state) = &push {
                            take_state(&app, state);
                        }
                        if let Push::ShowPage(_) = &push
                            && let Some(window) = app.get_webview_window("main")
                        {
                            let _ = window.unminimize();
                            let _ = window.set_focus();
                        }
                        if let Ok(text) = serde_json::to_string(&push) {
                            let _ = app.emit("push", text);
                        }
                    }
                    Err(RecvTimeoutError::Timeout) => {}
                    Err(RecvTimeoutError::Disconnected) => {
                        app.state::<Link>().forget();
                        let _ = app.emit("lost", ());
                        return;
                    }
                }
            }
        });
    if let Err(e) = spawned {
        tracing::warn!("cannot pass on what the core sends: {e}");
    }
}

/// The page's one command: a request to the core, its reply back. Errors
/// are "lost" when the core cannot be reached, else a plain sentence.
#[tauri::command]
async fn bridge(app: AppHandle, message: String) -> Result<String, String> {
    let request: Request = serde_json::from_str(&message)
        .map_err(|_| "The window sent a request the core does not know.".to_string())?;
    tauri::async_runtime::spawn_blocking(move || {
        let link = app.state::<Link>();
        let answer = {
            let Some(client) = link.connected(&app) else {
                return Err("lost".to_string());
            };
            let client = client.as_ref().expect("connected above");
            client.request(request, ANSWER)
        };
        match answer {
            Ok(reply) => {
                if let Reply::State(state) = &reply {
                    take_state(&app, state);
                }
                serde_json::to_string(&reply).map_err(|_| "The reply could not be read.".into())
            }
            Err(ClientError::Timeout) => {
                Err("The background program took too long to answer.".into())
            }
            Err(ClientError::Disconnected | ClientError::Io(_)) => {
                link.forget();
                let _ = app.emit("lost", ());
                Err("lost".into())
            }
        }
    })
    .await
    .map_err(|_| "The request could not be sent.".to_string())?
}

fn main() {
    let (name, identifier) = brand();
    let page = page_from(std::env::args().skip(1));
    let program_dir = std::env::current_exe()
        .ok()
        .and_then(|p| p.parent().map(PathBuf::from))
        .unwrap_or_default();
    let link = Link {
        pipe: pipe_name(&identifier).ok(),
        core: program_dir.join("core-app.exe"),
        client: Mutex::new(None),
    };

    let mut context = tauri::generate_context!();
    // The identifier names the window's data folder; it lives in branding.toml.
    context.config_mut().identifier = format!("{identifier}.settings");

    let welcome = page == "welcome";
    let result = tauri::Builder::default()
        .plugin(tauri_plugin_dialog::init())
        .manage(link)
        .invoke_handler(tauri::generate_handler![bridge])
        .on_window_event(move |window, event| {
            // Closing the welcome window counts as keeping the wallpaper.
            if welcome && let tauri::WindowEvent::CloseRequested { .. } = event {
                let app = window.app_handle();
                let link = app.state::<Link>();
                if let Some(client) = link.connected(app)
                    && let Some(client) = client.as_ref()
                {
                    let _ = client.request(Request::FinishWelcome, CONNECT);
                }
            }
        })
        .setup(move |app| {
            let handle = app.handle().clone();
            // The theme is known before the window exists, so it never
            // flashes the wrong colours.
            let theme = handle
                .state::<Link>()
                .connected(&handle)
                .and_then(|client| client.as_ref()?.request(Request::GetState, CONNECT).ok())
                .and_then(|reply| match reply {
                    Reply::State(state) => Some(state.settings.theme),
                    _ => None,
                })
                .unwrap_or(Theme::System);
            let dark = is_dark(theme, windows_is_dark());
            let (width, height) = window_size(app, &page);
            WebviewWindowBuilder::new(app, "main", WebviewUrl::default())
                .title(&name)
                .inner_size(width, height)
                .min_inner_size(width.min(640.0), height.min(440.0))
                .center()
                .background_color(if dark { DARK } else { LIGHT })
                .theme(Some(if dark {
                    tauri::Theme::Dark
                } else {
                    tauri::Theme::Light
                }))
                .initialization_script(boot_script(&name, dark, &page, text_scale()))
                .visible(false)
                .on_page_load(|window, load| {
                    if load.event() == PageLoadEvent::Finished {
                        let _ = window.show();
                        let _ = window.set_focus();
                    }
                })
                .build()?;
            Ok(())
        })
        .run(context);
    if let Err(e) = result {
        tracing::error!("the settings window could not start: {e}");
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_page_comes_from_the_command_line() {
        let args = |a: &[&str]| a.iter().map(|s| s.to_string()).collect::<Vec<_>>();
        assert_eq!(page_from(args(&["--page", "settings"])), "settings");
        assert_eq!(page_from(args(&[])), "library");
        // Anything else opens the library.
        assert_eq!(page_from(args(&["--page", "../etc"])), "library");
        assert_eq!(page_from(args(&["--page"])), "library");
    }

    #[test]
    fn the_choice_wins_over_windows() {
        assert!(is_dark(Theme::Dark, false));
        assert!(!is_dark(Theme::Light, true));
        assert!(is_dark(Theme::System, true));
        assert!(!is_dark(Theme::System, false));
    }

    #[test]
    fn the_boot_script_cannot_be_broken_by_the_name() {
        let script = boot_script("A\"; alert(1); \"</script>", true, "library", 1.5);
        let json = script
            .strip_prefix("window.__BOOT__ = Object.freeze(")
            .and_then(|s| s.strip_suffix(");"))
            .unwrap();
        let value: serde_json::Value = serde_json::from_str(json).unwrap();
        assert_eq!(value["name"], "A\"; alert(1); \"</script>");
        assert_eq!(value["theme"], "dark");
        assert_eq!(value["textScale"], 1.5);
    }

    #[test]
    fn the_name_comes_from_branding() {
        let (name, identifier) = brand();
        assert!(!name.is_empty());
        assert!(!identifier.is_empty());
    }
}
