# Third-party notices

This app is made with the open-source software below. Each keeps its own
licence. Versions are exact.

This page lists the direct dependencies. Every library in the app, indirect ones
included, is listed with its licence text in `licenses/rust-crates.md` (made by
cargo-about) and `licenses/npm-packages.md` (made by
license-checker-rseidelsohn).

## In the app

| Name | Version | Licence | Used for | Source |
|---|---|---|---|---|
| windows | 0.101.0 | MIT OR Apache-2.0 | Windows APIs | https://github.com/microsoft/windows-rs |
| objc2 | 0.6.5 | MIT | macOS APIs | https://github.com/madsmtm/objc2 |
| objc2 framework crates | 0.3.2 | Zlib OR Apache-2.0 OR MIT | macOS APIs | https://github.com/madsmtm/objc2 |
| block2 | 0.6.2 | MIT | macOS APIs | https://github.com/madsmtm/objc2 |
| dispatch2 | 0.3.1 | Zlib OR Apache-2.0 OR MIT | macOS APIs | https://github.com/madsmtm/objc2 |
| libc | 0.2.191 | MIT OR Apache-2.0 | macOS and Linux APIs | https://github.com/rust-lang/libc |
| rustix | 1.1.6 | Apache-2.0 WITH LLVM-exception OR Apache-2.0 OR MIT | Linux APIs | https://github.com/bytecodealliance/rustix |
| wayland-client, wayland-backend, wayland-egl | 0.31.15, 0.3.17, 0.32.11 | MIT | Linux desktops | https://github.com/smithay/wayland-rs |
| wayland-protocols, wayland-protocols-wlr | 0.32.13, 0.3.12 | MIT | Linux desktops | https://github.com/smithay/wayland-rs |
| gstreamer, gstreamer-app, gstreamer-pbutils, gstreamer-video | 0.25.4, 0.25.2, 0.25.4, 0.25.4 | MIT OR Apache-2.0 | Playing on Linux | https://gitlab.freedesktop.org/gstreamer/gstreamer-rs |
| khronos-egl | 6.0.0 | MIT OR Apache-2.0 | Scenes on Linux | https://github.com/timothee-haudebourg/khronos-egl |
| glow | 0.18.0 | MIT OR Apache-2.0 OR Zlib | Scenes on Linux | https://github.com/grovesNL/glow |
| glib | 0.22.11 | MIT | Settings window on Linux | https://github.com/gtk-rs/gtk-rs-core |
| pangocairo | 0.22.9 | MIT | Text in scenes on Linux | https://github.com/gtk-rs/gtk-rs-core |
| dbus | 0.9.12 | Apache-2.0 OR MIT | Tray icon, lock and battery on Linux | https://github.com/diwic/dbus-rs |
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
| svelte | 5.61.1 | MIT | Settings window (its runtime is in the page) | https://github.com/sveltejs/svelte |
| @lucide/svelte | 1.93.0 | ISC | Icons | https://github.com/lucide-icons/lucide |

Some indirect dependencies of Tauri are under MPL-2.0: cssparser, cssparser-macros,
dtoa-short, option-ext and selectors. MPL-2.0 applies per file. They are used
unchanged, and their source is available from their projects.

## In the installer

The installer is made with NSIS 3.13 (https://nsis.sourceforge.io), whose code
in the installer is under the zlib/libpng licence.

## Made for this project

The default wallpapers (drawn by `tools/make-defaults`) and the logo
(`assets/logo`) are this project's own work, under its MIT licence.

## Used by Windows

The settings window uses Microsoft Edge WebView2, which is part of Windows and is
not open source. It is not included with this app.

## Used by Linux

On Linux the app uses these libraries of the system, which are not included with
it: GStreamer, GTK 3, WebKitGTK and Pango (LGPL), cairo (LGPL or MPL), D-Bus
(AFL or GPL), and Wayland and the OpenGL libraries (MIT and similar).

## Used to build it

Vite 8.4.4 (MIT), TypeScript 7.1.2 (Apache-2.0), Vitest 5.1.2 (MIT), happy-dom
21.0.4 (MIT), svelte-check 4.8.1 (MIT), @sveltejs/ts-content-mapper 0.2.1 (MIT),
the Tauri command-line tools 2.13.1 (Apache-2.0 OR MIT), cargo-deny 0.22.3 and
cargo-about 0.9.3 (both MIT OR Apache-2.0), license-checker-rseidelsohn 5.0.1
(BSD-3-Clause). None of these is part of the app.
