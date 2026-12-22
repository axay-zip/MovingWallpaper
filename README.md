# Moving Wallpaper

A light Windows app that plays a video or GIF as your desktop wallpaper, behind
the icons, and gets out of the way when you work.

It is still being built and has no release yet. You can build it, and its
installer, from source.

## What it does

- Plays MP4 and MOV videos (H.264, and HEVC, VP9 or AV1 where Windows has the
  codec) and GIFs as the wallpaper, decoded by the graphics card where possible.
- A different wallpaper on each display, the same on all, or one picture spread
  across all of them.
- Before you apply a wallpaper, it tells you how much memory and graphics memory
  it will need, against what your computer has free, from a short trial of the
  file.
- Pauses when an app is full screen (and optionally when any app is open, on
  battery, or for programs you list), and frees its memory after 10 seconds
  paused.
- Sets a still picture from the wallpaper as the Windows background, so the
  desktop looks right while the video is paused, and puts your own background
  back when you quit.
- Makes a smaller copy of a video that is larger than your screen needs.
- Optional sound from one display, kept in step with the picture.
- A settings window in light or dark, which starts only when you open it and
  costs nothing once closed.
- Comes with its own wallpaper of drifting hills: dawn when Windows is in light
  mode, dusk in dark mode.
- Also comes with three scenes, drawn live instead of played from a file: floating
  lanterns with a clock, a moonlit sea with a calendar, and a koi pond whose fish
  come to the mouse. Each has its own options.
- Can also change how the taskbar looks: clear, a solid colour or frosted, with
  a different look while a window is maximised or Start, search or Task View is
  open. The moving wallpaper and the taskbar look each have their own switch.

### The taskbar look on newer Windows 11

Windows 10 and Windows 11 21H2 let a program change the taskbar directly. From
Windows 11 22H2 the taskbar is drawn inside Explorer, so the app has to place a
small part of itself there, through Windows' own XAML diagnostics interface.
This is off until you allow it on the Taskbar page. The app turns it off by
itself if Explorer stops twice soon after it connected, and puts Windows' own
taskbar back when you turn the look off or quit. Some antivirus programs may
warn about a program working inside Explorer. It has been checked on Windows 11
build 26300; on other builds the app asks first.

## Requirements

- Windows 10 22H2 or Windows 11, 64-bit (x64).
- Microsoft Edge WebView2, which Windows 11 includes, for the settings window.

To build it:

- Rust, the version in `rust-toolchain.toml`.
- Node.js and npm (tested with Node.js 26).

## Build and run

```powershell
cargo build --release -p core-app -p make-defaults
.\target\release\make-defaults.exe target\release\defaults
cd settings-ui
npm ci
npx tauri build --no-bundle
cd ..
.\target\release\core-app.exe
```

`make-defaults` draws the default wallpapers, which takes several minutes. The
first run applies one and shows a welcome page. Open the app again, or use its
tray icon, to show the settings window.

To build the installer, see `docs/testing.md`. It installs for the current user
only and needs no administrator rights.

## Usage

```powershell
.\target\release\core-app.exe                # start, or open the settings window if running
.\target\release\core-app.exe --background   # start without a window, as at sign-in
.\target\release\core-app.exe --pause        # pause the running app
.\target\release\core-app.exe --resume       # resume it
.\target\release\core-app.exe --quit         # quit and put your own background back
```

## Configuration

Both are optional. See `.env.example`.

| Variable | Default | Meaning |
|---|---|---|
| `MW_LOG` | `info` | How much goes into the log: `error`, `warn`, `info`, `debug` or `trace`. |
| `MW_CONFIG_DIR` | `%APPDATA%\Moving Wallpaper` | Folder for settings and logs. When set, everything the app keeps goes there. |

Logs stay on your computer and leave out full file paths. The app makes no
network requests.

## Development

```powershell
cargo test --workspace
cargo clippy --workspace --all-targets -- -D warnings
cargo deny check
cd settings-ui
npm test
npm run check
```

## Licence

MIT, see `LICENSE`. The open-source software it uses is listed in
`THIRD-PARTY-NOTICES.md`, with every licence text in `licenses/`.

## Acknowledgements

- [Tauri](https://tauri.app) for the settings window
- [Svelte](https://svelte.dev) for its pages
- [windows-rs](https://github.com/microsoft/windows-rs) for the Windows APIs
- [Media Foundation](https://learn.microsoft.com/windows/win32/medfound/microsoft-media-foundation-sdk)
  and [Direct3D 11](https://learn.microsoft.com/windows/win32/direct3d11/atoc-dx-graphics-direct3d-11),
  part of Windows, for decoding and drawing
- [Lucide](https://lucide.dev) for the icons
