# Manual tests

Tests that need a person, or hardware a build machine does not have. Run them
before a release, with the installed app unless a step says otherwise. The
automated tests and how to build are in `testing.md`.

Write down the Windows version, the graphics card and the displays used.

## Not yet tested

These have not been run by a person yet.

### Displays

- [ ] Two or more displays, one wallpaper on each: each display shows its own,
      the right way up, with no gap or stretch.
- [ ] The same wallpaper on all displays.
- [ ] One picture across all displays, as they are arranged, including a
      display to the left of or above the main one.
- [ ] Displays with different scaling (for example 100% and 150%): each fills
      its screen exactly.
- [ ] A portrait display: the 9:16 default is used and fills it.
- [ ] Plug a display in while a wallpaper plays: it gets its wallpaper within a
      few seconds.
- [ ] Unplug a display while a wallpaper plays: the others keep playing; plug
      it back in and it returns.
- [ ] Sound from a second display: only that display's wallpaper is heard.

### Pausing

- [ ] A full-screen game: the wallpaper pauses while it runs and resumes after
      it closes. Note the game.
- [ ] A borderless full-screen window (such as a video player): the same.
- [ ] A program on the "always pause for" list: the wallpaper pauses while it
      is open, even when it does not fill the screen.
- [ ] On a laptop with "Pause on battery" on: unplug the charger, it pauses;
      plug it in, it resumes.

### Files

- [ ] A video Windows has no codec for (for example HEVC without the HEVC
      extension, or AV1 on an older computer): the panel and the tile say so
      plainly, and nothing crashes.
- [ ] A file renamed or moved while it plays: the tile says it cannot be
      found, and the normal background shows; put it back and it plays again.
- [ ] A large GIF: it plays smoothly and its memory stays steady.

### Settings window

- [ ] Use every page with the keyboard only: Tab reaches every control, the
      focus is always visible, Enter and Space work.
- [ ] Windows set to reduce motion (Settings > Accessibility > Visual effects
      > Animation effects off): the welcome page has no splash, hover previews
      do not play.
- [ ] Windows text size at 150% and 200%: the welcome page switches layout,
      nothing is cut off, both buttons can be reached.
- [ ] The title bar follows the chosen theme (with "Show accent colour on
      title bars" off in Windows).
- [ ] With a screen reader (Narrator): the pages, buttons and switches are
      named sensibly.

### Installer

- [ ] Uninstall by hand (not silently): the question about deleting settings
      appears, No is chosen by default, Yes removes the settings, thumbnails
      and smaller copies, and your own videos stay either way.
- [ ] Upgrade to a newer version while the app runs: it quits first, the new
      version starts, settings and library are kept.
- [ ] On a computer without WebView2: the installer says where to get it, and
      the wallpaper still plays.
- [ ] Windows 10 22H2: install, first opening, playback, uninstall.

### Taskbar look

- [ ] Windows 11 22H2 or later: allow working inside Explorer, turn the look
      on: the taskbar turns clear within a few seconds; the status says it is
      on.
- [ ] Each look on the desktop (clear, solid colour, frosted) and the line
      above the taskbar on and off.
- [ ] A different look while a window is maximised, Start is open, search is
      open, Task View is open: it changes when they open and back when they
      close.
- [ ] Switch Windows between light and dark with the look on: the look stays;
      turn the look off: Windows' own taskbar in the new colours.
- [ ] Restart Explorer with the look on: it comes back within a few seconds.
- [ ] End the app in Task Manager with the look on: the taskbar returns to
      Windows' own within a second.
- [ ] Stop Explorer and wait: the app starts it again within about 10 seconds.
- [ ] A second display: its taskbar gets the look too.
- [ ] Moving wallpaper off, taskbar look on, and the other way round; both
      from the tray as well.
- [ ] Windows 10: the look works without working inside Explorer, and turning
      it off brings Windows' own taskbar back.
- [ ] Upgrade with the look on, then uninstall: no error about a file in use;
      the old part is gone after Windows restarts.
- [ ] Windows Security: nothing flagged.

### Living with it

- [ ] Use the computer for a day with the app running: no slowdown, no
      flicker, no wrong background after sleep, restart or sign-out.
- [ ] Restart the computer: the app starts quietly with Windows and the
      wallpaper plays.

## Already tested

On Windows 11 Pro (build 26300), AMD Radeon RX 9060 XT, one 3840 × 2160
display at 150%, on 2026-12-18:

- [x] First opening after installing: the dawn default in light mode, the
      welcome page with the live preview; Keep, and closing the window, both
      keep it.
- [x] Playback over many loops, smooth, no jump at the loop.
- [x] Pause and resume from the tray; the still background after 10 seconds
      with the desktop partly visible; no flicker.
- [x] Lock and unlock, sleep and wake: it plays again within a second or two.
- [x] Explorer restart: the wallpaper comes back by itself.
- [x] Virtual desktops: a still changes only the desktop in front, and the own
      background comes back exactly.
- [x] Sound in step with the picture over several loops, no click at the loop.
- [x] Both themes of the settings window; changes saved by the app.
- [x] Install, upgrade while running, silent uninstall: nothing left running
      or starting with Windows, the own background as before.
- [x] 20 pause cycles: the compositor's graphics memory stayed flat.

On Windows 11 build 26300, development build, 2026-12-19:

- [x] Taskbar look with the part inside Explorer: clear, frosted and solid
      colour show; the line above the taskbar can be hidden.
- [x] A maximised window switches to its own look.
- [x] Explorer stopped with the look on: the app started it again after about
      10 seconds and connected to the new Explorer.
- [x] The app ended in Task Manager style: Windows' own taskbar back within a
      second.
