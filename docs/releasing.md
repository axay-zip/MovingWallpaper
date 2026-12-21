# Releasing a version

The app never goes online, so a new version reaches people only as an
installer on the project's GitHub releases page. Running it replaces the
installed app, also while it runs, and keeps the settings.

## Version numbers

`major.minor.patch`:

- patch: fixes only;
- minor: something new;
- major: settings from the version before can no longer be read.

The number is in three files, which must match (a test checks it):
`Cargo.toml`, `settings-ui/package.json` and
`settings-ui/src-tauri/tauri.conf.json`.

## Steps

1. Set the new number in the three files.
2. Add a `## <version>` section at the top of `CHANGES.md`: one plain line for
   each change. The settings window shows it once after an update.
3. Run every check in `testing.md`, and build everything and the installer.
4. Keep the installer of the version before, and test the update with it:
   install the old one, change some settings, start it, then run the new
   installer while the app runs. The first page says "updates from ... to
   ...", the settings are kept, and the settings window shows the note once.
5. Run the old installer again: it asks before going back, with No as the
   default. With `/S` it changes nothing.
6. Work through `manualtests.md`.
7. Commit, tag it `v<version>` and push.
8. Make a GitHub release from the tag with the installer attached, the
   section from `CHANGES.md` as its text, and the installer's SHA-256:

   ```powershell
   Get-FileHash "target\installer\Moving Wallpaper <version> setup.exe"
   ```

The installer is not signed, so Windows may warn about an unknown publisher.
