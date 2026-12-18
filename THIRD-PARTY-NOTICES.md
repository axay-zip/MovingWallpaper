# Third-party notices

This app is made with the open-source software below. Each keeps its own
licence. Versions are exact.

This list covers the direct dependencies. The indirect ones, and the licence
texts in `licenses/`, are added before the first release (VERIFY).

## In the app

| Name | Version | Licence | Used for | Source |
|---|---|---|---|---|
| windows | 0.101.0 | MIT OR Apache-2.0 | Windows APIs | https://github.com/microsoft/windows-rs |
| gif | 0.14.2 | MIT OR Apache-2.0 | Reading GIFs | https://github.com/image-rs/image-gif |
| serde | 1.0.230 | MIT OR Apache-2.0 | Settings and messages | https://github.com/serde-rs/serde |
| serde_json | 1.0.157 | MIT OR Apache-2.0 | Messages | https://github.com/serde-rs/json |
| toml | 1.2.3 | MIT OR Apache-2.0 | Settings file | https://github.com/toml-rs/toml |
| tray-icon | 0.28.0 | MIT OR Apache-2.0 | Tray icon | https://github.com/tauri-apps/tray-icon |
| tracing | 0.1.45 | MIT | Logs | https://github.com/tokio-rs/tracing |
| tracing-subscriber | 0.3.24 | MIT | Logs | https://github.com/tokio-rs/tracing |
| tauri | 2.13.1 | Apache-2.0 OR MIT | Settings window | https://github.com/tauri-apps/tauri |
| tauri-plugin-dialog | 2.9.0 | MIT OR Apache-2.0 | File picker | https://github.com/tauri-apps/plugins-workspace |
| @tauri-apps/api | 2.13.0 | Apache-2.0 OR MIT | Settings window | https://github.com/tauri-apps/tauri |
| @tauri-apps/plugin-dialog | 2.9.0 | MIT OR Apache-2.0 | File picker | https://github.com/tauri-apps/plugins-workspace |
| svelte | 5.61.1 | MIT | Settings window | https://github.com/sveltejs/svelte |
| @lucide/svelte | 1.93.0 | ISC | Icons | https://github.com/lucide-icons/lucide |

Some indirect dependencies of Tauri are under MPL-2.0: cssparser, cssparser-macros,
dtoa-short, option-ext and selectors. MPL-2.0 applies per file. They are used
unchanged, and their source is available from their projects.

## Used by Windows

The settings window uses Microsoft Edge WebView2, which is part of Windows and is
not open source. It is not included with this app.

## Used to build it

Vite 8.4.4 (MIT), TypeScript 7.1.2 (Apache-2.0), Vitest 5.1.2 (MIT), happy-dom
21.0.4 (MIT), svelte-check 4.8.1 (MIT), the Tauri command-line tools 2.13.1
(Apache-2.0 OR MIT), cargo-deny 0.22.3 (MIT OR Apache-2.0). None of these is
part of the app.
