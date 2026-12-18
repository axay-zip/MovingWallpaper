# Testing

## Build everything

```powershell
cargo build --release -p core-app -p make-defaults
.\target\release\make-defaults.exe target\release\defaults
cd settings-ui
npm ci
npx tauri build --no-bundle
cd ..
& "$env:LOCALAPPDATA\tauri\NSIS-3.13\makensis.exe" installer\installer.nsi
```

`make-defaults` takes several minutes: it draws and encodes six 12-second
videos. The installer is written to `target\installer\`. NSIS 3 is needed;
the Tauri tools install a copy as shown, or use your own `makensis`.

## Automated tests

```powershell
cargo test --workspace
cargo clippy --workspace --all-targets -- -D warnings
cargo fmt --all --check
cargo deny check
cd settings-ui
npm test
npm run check
```

Many tests of `platform-windows` play real video through the graphics card and
open hidden windows. They need a Windows computer with a graphics card; a
machine without one (such as most build servers) can run `engine`, `protocol`,
the settings window's tests and the checks above.

Some tests measure time. On a very busy computer they can fail once and pass
when run again.

## Running the app with test settings

`MW_CONFIG_DIR` keeps a test run's settings, logs and thumbnails apart from your
own:

```powershell
$env:MW_CONFIG_DIR = "$PWD\test-settings"
.\target\release\core-app.exe --background
.\target\release\core-app.exe --quit
```

Quitting puts your own background back.

## By hand, before a release

Each with the settings window closed unless it says otherwise.

- [ ] First opening: the welcome page shows the live wallpaper (dawn in light
      mode, dusk in dark mode), Keep this wallpaper closes it, closing it any
      other way does the same.
- [ ] Two minutes of playback, including several loops: smooth, no jump at the
      loop.
- [ ] Pause and resume from the tray; with part of the desktop visible, the
      still background shows after 10 seconds.
- [ ] A full-screen app pauses the wallpaper; closing it resumes.
- [ ] Lock and unlock; sleep and wake: it plays again within a second or two.
- [ ] Restart Explorer: the wallpaper comes back by itself.
- [ ] Several displays, with different scaling: each shows its own wallpaper;
      the same on all; one picture across all.
- [ ] Plug and unplug a display while it plays.
- [ ] A video Windows has no codec for: the tile says so, nothing crashes.
- [ ] Sound from one display, in step with the picture over several loops.
- [ ] Switch Windows between light and dark: a default wallpaper follows.
- [ ] Both themes of the settings window, with keyboard only, and with Windows
      set to reduce motion.
- [ ] Install, upgrade while it runs, uninstall: your own background returns,
      and no process or start-up entry is left.
- [ ] Quit: your own background returns.

## Measuring

See `benchmark.md` and `tools/bench/measure.ps1`.
