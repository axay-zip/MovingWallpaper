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

## By hand

The tests that need a person or other hardware, and which have been run, are
in `manualtests.md`.

## Measuring

See `benchmark.md` and `tools/bench/measure.ps1`.
