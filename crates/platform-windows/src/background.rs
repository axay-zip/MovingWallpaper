//! Shows a still from the wallpaper as the normal desktop background, and
//! brings the person's own background back.
//!
//! The one rule that everything here follows: what the person had is on disk,
//! with a copy of the picture, before anything is changed. It is forgotten
//! only after a fresh look shows that no display and no virtual desktop still
//! shows a still of ours, see `Saved::forget`. In doubt it is kept, and the
//! person is told.
//!
//! The person can change the background at any time. So there is a fresh look
//! right before every change, and only a choice made between the two can be
//! lost: Windows has no way to compare and set in one step.

use std::collections::BTreeMap;
use std::ffi::OsStr;
use std::fs;
use std::io;
use std::path::{Path, PathBuf};

mod files;
mod saved;
#[cfg(test)]
mod steps;
mod system;

use files::*;
use saved::{Behind, Doubt, Own, Saved};
pub use system::WindowsBackend;

/// The position that covers the display without distortion, as a
/// `DESKTOP_WALLPAPER_POSITION`.
const FILL: i32 = 4;

const SAVED: &str = "background.json";
/// Tries to set a still while the person keeps changing the background.
const TRIES: u32 = 5;

const UNREADABLE: &str = "The saved copy of your own background could not be read";
const NOT_CONNECTED: &str = "Windows does not know this display";
const NO_ORIGINAL: &str = "Your own background is not known any more. Please choose it again in the Windows settings. Copies of your pictures may be in the folder \"originals\" among the files of this app";
const NOT_SAVED: &str = "Your own background could not be saved, so it was left as it is";
const NOT_FORGOTTEN: &str = "The saved copy of your own background could not be updated";
const NO_PICTURE: &str = "The picture of your own background could not be found";
const NOT_COPIED: &str = "The still could not be copied";
const NOT_SHOWN: &str = "Windows does not show the still";
const NOT_BACK: &str = "Windows did not put your own background back. It is still saved";
const NO_FIT: &str = "Windows did not put the fit of your own background back. It is still saved";
const KEEPS_CHANGING: &str = "The background keeps changing, so the still was not set completely";
const KEEPS_CHANGING_BACK: &str =
    "The background keeps changing, so your own was not put back. It is still saved";
const ELSEWHERE: &str = "Another virtual desktop still shows a still of the wallpaper. Switch to it, so that your own background can be put back there";
const DESKTOPS_UNKNOWN: &str = "Windows does not tell what the other virtual desktops show, so your own background stays saved";
const OTHERS_CHANGED: &str = "Your own background is back, but Windows also changed it on another virtual desktop. Please choose the background of that desktop again";
const UNSURE: &str = "A display that had a plain colour shows a picture. If you did not choose it, please choose the colour again";

/// The background of every connected display. `None` is a plain colour.
#[derive(Debug, Clone, PartialEq)]
pub struct Original {
    /// By display id.
    pub per_display: BTreeMap<String, Option<PathBuf>>,
    /// A `DESKTOP_WALLPAPER_POSITION`, the same for all displays.
    pub position: i32,
    /// A `COLORREF`, the same for all displays.
    pub colour: u32,
}

/// Why no still can be set, or the own background not be put back.
#[derive(Debug, Clone, PartialEq)]
pub enum StillError {
    /// The background is a slideshow, which could not be restored exactly.
    Slideshow,
    /// The same for Windows Spotlight.
    Spotlight,
    /// The virtual desktops have different backgrounds, or it cannot be told
    /// whether they have. Setting a still might change all of them. Only from
    /// `set_still`.
    VirtualDesktops,
    /// A plain sentence for the person using the app.
    System(String),
}

impl StillError {
    /// Why no still was set, for the settings window.
    pub fn sentence(&self) -> String {
        match self {
            StillError::Slideshow => "Your background is a slideshow. The app could not put it \
                back exactly afterwards, so it leaves it alone."
                .into(),
            StillError::Spotlight => "Your background is Windows Spotlight. The app could not \
                put it back exactly afterwards, so it leaves it alone."
                .into(),
            StillError::VirtualDesktops => "You have virtual desktops with their own \
                backgrounds. Windows might change all of them, so the app leaves them alone."
                .into(),
            StillError::System(text) => format!("{}.", text.trim_end_matches('.')),
        }
    }
}

fn system(text: &str) -> StillError {
    StillError::System(text.into())
}

/// Logs the reason, which must not contain a path, and returns the sentence.
fn failed(text: &str, why: impl std::fmt::Display) -> StillError {
    tracing::warn!(%why, "{text}");
    system(text)
}

/// What `Backend::read` finds.
#[derive(Debug, Clone, PartialEq)]
pub struct Reading {
    pub now: Original,
    /// `Slideshow` or `Spotlight`, if there is any sign of them.
    pub refusal: Option<StillError>,
}

/// How Windows shows the desktop background. Tests use a pretended one.
pub trait Backend {
    fn read(&self) -> Result<Reading, StillError>;
    /// `None` shows the plain colour. Windows does that for all displays at
    /// once, so it is only asked for when no display is to show a picture.
    fn set(&mut self, display: &str, image: Option<&Path>) -> Result<(), StillError>;
    fn set_look(&mut self, position: i32, colour: u32) -> Result<(), StillError>;
    /// The picture of every virtual desktop, the one in front included. An
    /// empty path is the plain colour, and `None` one that cannot be read.
    /// `None` altogether means that not even their number is known.
    fn desktops(&self) -> Option<Vec<Option<PathBuf>>>;
}

/// All that can be seen at one moment.
#[derive(Debug, Clone, PartialEq)]
struct Seen {
    now: Original,
    refusal: Option<StillError>,
    desktops: Option<Vec<Option<PathBuf>>>,
}

impl Seen {
    fn current(&self, display: &str) -> Option<&Path> {
        self.now.per_display.get(display)?.as_deref()
    }

    /// Each connected display with its picture.
    fn displays(&self) -> impl Iterator<Item = (&str, Option<&Path>)> {
        let displays = self.now.per_display.iter();
        displays.map(|(display, current)| (display.as_str(), current.as_deref()))
    }

    /// What the virtual desktops show. Empty if there is only one, as the
    /// displays tell that better.
    fn desktops(&self) -> &[Option<PathBuf>] {
        let desktops = self.desktops.as_deref().unwrap_or_default();
        if desktops.len() < 2 { &[] } else { desktops }
    }

    fn knows_all_desktops(&self) -> bool {
        self.desktops.is_some() && self.desktops().iter().all(Option::is_some)
    }

    /// All pictures, on displays and virtual desktops.
    fn pictures(&self) -> impl Iterator<Item = &PathBuf> {
        let displays = self.now.per_display.values();
        displays.chain(self.desktops()).flatten()
    }

    /// Stills of ours that are shown anywhere.
    fn stills(&self) -> impl Iterator<Item = &PathBuf> {
        self.pictures().filter(|path| is_still(path))
    }

    fn still_on_a_display(&self) -> bool {
        self.displays()
            .any(|(_, current)| current.is_some_and(is_still))
    }

    fn still_on_a_desktop(&self) -> bool {
        self.desktops().iter().flatten().any(|path| is_still(path))
    }
}

/// Use one at a time, and only one per folder.
pub struct Background<B: Backend> {
    backend: B,
    dir: PathBuf,
    /// `None` if there is a saved file that cannot be read.
    saved: Option<Saved>,
    /// The person said every virtual desktop shows the same background, so
    /// desktops are not compared before a still.
    same_everywhere: bool,
}

impl<B: Backend> Background<B> {
    /// Reads a saved original, if there is one. `dir` is the app's own folder
    /// and has to be the same every time.
    pub fn new(backend: B, dir: &Path) -> Self {
        // Windows needs full paths.
        let dir = std::path::absolute(dir).unwrap_or_else(|_| dir.to_owned());
        let saved = Saved::load(&dir.join(SAVED)).unwrap_or_else(|e| {
            tracing::warn!(reason = %e.kind(), "cannot open the saved background");
            None
        });
        Background {
            backend,
            dir,
            saved,
            same_everywhere: false,
        }
    }

    /// The person's choice that all virtual desktops show the same background.
    pub fn set_same_everywhere(&mut self, on: bool) {
        self.same_everywhere = on;
    }

    /// Looks at everything anew. The displays come last, because what they
    /// show is about to be changed.
    fn look(&self) -> Result<Seen, StillError> {
        let desktops = self.backend.desktops();
        let Reading { now, refusal } = self.backend.read()?;
        Ok(Seen {
            now,
            refusal,
            desktops,
        })
    }

    fn store(&mut self, next: Saved) -> io::Result<()> {
        next.store(&self.dir.join(SAVED))?;
        self.saved = Some(next);
        Ok(())
    }

    /// Shows a copy of the picture `still` on this display. The own background
    /// is saved first, and if that fails nothing is changed.
    ///
    /// After an error the still may be up all the same, for instance if only
    /// the fit could not be changed. So `restore` is needed after an error,
    /// too.
    pub fn set_still(&mut self, display: &str, still: &Path) -> Result<(), StillError> {
        let result = self.show_still(display, still);
        self.tidy();
        result
    }

    fn show_still(&mut self, display: &str, still: &Path) -> Result<(), StillError> {
        // Every try starts from what was known before, as nothing is changed
        // until the last one.
        let known = self.saved.clone().ok_or_else(|| system(UNREADABLE))?;
        let mut file = None;
        for _ in 0..TRIES {
            let seen = self.look()?;
            let mut next = known.clone();
            if next.settle_doubts(&seen) {
                // Written now, as the check below may stop all else.
                self.store(next.clone())
                    .map_err(|e| failed(NOT_SAVED, e.kind()))?;
            }
            self.check(&next, &seen, display)?;
            let mut own = self.cover(&mut next, &seen, display)?;
            let file = match &file {
                Some(file) => file,
                // Windows caches by name, so every still gets a new one.
                None => file.insert(
                    copy(&self.dir, still, STILLS).map_err(|e| failed(NOT_COPIED, e.kind()))?,
                ),
            };
            own.stills.push(file.clone());
            doubt_plain_displays(&mut next, &seen, display);
            next.originals.push(own);
            // A crash right after the change must not make what Windows shows
            // look like the person's choice.
            // An older doubt stays: this may not be changed after all.
            next.doubts.retain(|d| !(d.pending && d.display == display));
            next.doubts.push(Doubt {
                display: display.into(),
                shown: None,
                pending: true,
            });
            self.store(next).map_err(|e| failed(NOT_SAVED, e.kind()))?;

            let again = self.look();
            if again.as_ref().is_ok_and(|again| *again == seen) {
                if let Err(e) = self.backend.set(display, Some(file)) {
                    self.drop_pending(display);
                    return Err(e);
                }
                return self.finish_still(display, file, seen.now.position == FILL);
            }
            // Nothing was changed: what the display shows later is not in doubt.
            self.drop_pending(display);
            again?;
            // The person has changed something, so what was saved is old.
        }
        Err(system(KEEPS_CHANGING))
    }

    /// Windows said that nothing was changed, so what the display shows later
    /// is not in doubt.
    fn drop_pending(&mut self, display: &str) {
        let mut next = self.saved.clone().unwrap_or_default();
        next.doubts.retain(|d| !(d.pending && d.display == display));
        if let Err(e) = self.store(next) {
            tracing::warn!(reason = %e.kind(), "{NOT_FORGOTTEN}");
        }
    }

    fn check(&self, saved: &Saved, seen: &Seen, display: &str) -> Result<(), StillError> {
        if let Some(refusal) = &seen.refusal {
            return Err(refusal.clone());
        }
        if !seen.now.per_display.contains_key(display) {
            return Err(system(NOT_CONNECTED));
        }
        if saved.behind(display, seen.current(display)) == Behind::Unknown {
            return Err(system(NO_ORIGINAL));
        }
        // What would be there without our stills. Asked at every still, as
        // virtual desktops come and go.
        let own: Vec<_> = seen
            .displays()
            .map(|(display, current)| match saved.behind(display, current) {
                Behind::Known(own) => own.picture.clone(),
                _ => current.map(Path::to_owned),
            })
            .collect();
        let without_still = |desktop: &Option<PathBuf>| match desktop {
            Some(path) if is_still(path) => {
                let own = saved.under(path)?;
                Some(own.picture.clone().unwrap_or_default())
            }
            other => other.clone(),
        };
        let desktops = seen.desktops.as_ref();
        let desktops: Option<Vec<_>> =
            desktops.map(|list| list.iter().map(without_still).collect());
        if self.same_everywhere || desktops_agree(desktops.as_deref(), &own) {
            Ok(())
        } else {
            Err(StillError::VirtualDesktops)
        }
    }

    /// The original that a still on this display is going to cover, taken out
    /// of `next` or new. Makes copies, but changes nothing that can be seen.
    /// Older originals stay: their stills may still be shown somewhere.
    fn cover(&self, next: &mut Saved, seen: &Seen, display: &str) -> Result<Own, StillError> {
        next.note_handed(&seen.now);
        let current = seen.current(display);

        // Ours is the position only while a still is up, or if it could not be
        // put back.
        let ours = seen.now.position == FILL
            && (next.is_up(seen) || next.position_failed)
            && !next.is_changed(display, current);
        if !ours || next.position.is_none() {
            next.position = Some(seen.now.position);
        }
        next.incomplete |= seen.stills().any(|still| next.under(still).is_none());

        let known = match next.behind(display, current) {
            Behind::Known(own) => Some(own),
            _ => next.newest(display).filter(|o| o.is_unchanged(current)),
        };
        match known.cloned() {
            Some(own) if own.display == display => {
                next.originals.retain(|o| *o != own);
                Ok(own)
            }
            // The display has got a new id. The old one may come back.
            Some(own) => Ok(Own {
                display: display.into(),
                stills: current.map(Path::to_owned).into_iter().collect(),
                side_effect: None,
                unsure: false,
                ..own
            }),
            None => self.record(next, display, current),
        }
    }

    /// Notes what a display shows, and makes sure there is a copy of it.
    fn record(
        &self,
        saved: &Saved,
        display: &str,
        current: Option<&Path>,
    ) -> Result<Own, StillError> {
        let copy_of = |picture: &Path| {
            // Handed back to Windows earlier: it is the copy.
            let ours = is_in(picture, ORIGINALS) && picture.starts_with(&self.dir);
            if ours && picture.is_file() {
                return Ok(picture.to_owned());
            }
            // Displays often show the same picture.
            let mut copies = saved.originals.iter().filter_map(|own| own.copy.as_ref());
            match copies.find(|copy| same_content(picture, copy)) {
                Some(copy) => Ok(copy.clone()),
                None => copy(&self.dir, picture, ORIGINALS),
            }
        };
        let copy = current.map(copy_of).transpose();
        Ok(Own {
            display: display.into(),
            picture: current.map(Path::to_owned),
            copy: copy.map_err(|e| failed(NOT_SAVED, e.kind()))?,
            ..Own::default()
        })
    }

    /// Checks that the still is up, notes what else has changed with it, and
    /// changes the fit. `was_fill`: the position was the right one already.
    fn finish_still(
        &mut self,
        display: &str,
        file: &Path,
        was_fill: bool,
    ) -> Result<(), StillError> {
        let mut after = self.look()?;
        let mut next = self.saved.clone().unwrap_or_default();
        let current = after.current(display);
        next.doubts.retain(|d| d.display != display);
        if !same(current, Some(file)) {
            // VERIFY: whether Windows ever names our still by a path of its
            // own. Anything else is the person's choice, or was there before.
            let ours = current.filter(|path| same_content(path, file));
            let Some(ours) = ours else {
                // On the disk before the error is told: the next `restore`
                // must not take this for the person's own choice. If the
                // own background is shown, there is nothing to doubt.
                let own = next.newest(display);
                if !own.is_some_and(|own| own.is(current)) {
                    next.doubts.push(Doubt {
                        display: display.into(),
                        shown: current.map(Path::to_owned),
                        pending: false,
                    });
                }
                self.store(next)
                    .map_err(|e| failed(NOT_FORGOTTEN, e.kind()))?;
                return Err(system(NOT_SHOWN));
            };
            if let Some(own) = next.newest_mut(display) {
                own.side_effect = Some(ours.to_owned());
            }
        }
        settle_plain_displays(&mut next, &after);
        next.position_failed = false;
        for _ in 0..TRIES {
            // Nobody but the person can have changed it since.
            if !was_fill || after.now.position != FILL {
                next.position = Some(after.now.position);
            }
            self.store(next.clone())
                .map_err(|e| failed(NOT_FORGOTTEN, e.kind()))?;
            if after.now.position == FILL {
                return Ok(());
            }
            let before = after;
            after = self.look()?;
            let look = |seen: &Seen| (seen.now.position, seen.now.colour);
            if look(&after) == look(&before) {
                return self.backend.set_look(FILL, after.now.colour);
            }
        }
        Err(system(KEEPS_CHANGING))
    }

    /// Puts back the own background on every connected display that shows our
    /// still, whatever else Windows says about the background. A display that
    /// shows something else was changed by the person and stays as it is, and
    /// so does a fit or colour that the person has chosen. What could not be
    /// done is kept for the next call.
    ///
    /// Virtual desktops do not stop this, even if they differ by now. While a
    /// still remains on one that is not in front, the original is kept and an
    /// error asks to switch to it. If Windows can only change all of them at
    /// once, one that the person has changed meanwhile loses that; an error
    /// tells so, once, although everything else is done.
    pub fn restore(&mut self) -> Result<(), StillError> {
        if self.saved.is_none() {
            self.read_again()?;
        }
        let result = self.put_all_back();
        self.tidy();
        result
    }

    fn put_all_back(&mut self) -> Result<(), StillError> {
        let before = self.look()?;
        let mut settled = self.saved.clone().unwrap_or_default();
        if settled.settle_doubts(&before)
            && let Err(e) = self.store(settled)
        {
            tracing::warn!(reason = %e.kind(), "{NOT_FORGOTTEN}");
        }
        let mut problem = self.put_back_position(&before).err();
        let saved = self.saved.clone().unwrap_or_default();
        for (display, _) in before.displays() {
            if let Err(e) = self.put_back(&saved, display) {
                problem = Some(e);
            }
        }

        // Only what is seen now counts, and not what Windows has answered.
        let after = self.look()?;
        let mut next = saved;
        next.note_handed(&after.now);
        let unsure = after.displays().any(|(display, current)| {
            let own = next.newest(display);
            own.is_some_and(|own| own.unsure && !own.is(current))
        });
        let nothing = next.originals.is_empty() && after.stills().next().is_none();
        if next.forget(&after, self.same_everywhere) {
            if others_changed(&before, &after) {
                problem.get_or_insert(system(OTHERS_CHANGED));
            }
            if unsure {
                problem.get_or_insert(system(UNSURE));
            }
        } else if !nothing {
            problem.get_or_insert(system(if after.still_on_a_display() {
                NOT_BACK
            } else if after.still_on_a_desktop() {
                ELSEWHERE
            } else {
                DESKTOPS_UNKNOWN
            }));
        }
        if let Err(e) = self.store(next) {
            problem.get_or_insert(failed(NOT_FORGOTTEN, e.kind()));
        }
        problem.map_or(Ok(()), Err)
    }

    /// Before the pictures. If this is cut short later, a still is up and
    /// tells that the position may still have to be put back. Without one, it
    /// is the person's by now.
    fn put_back_position(&mut self, seen: &Seen) -> Result<(), StillError> {
        let mut next = self.saved.clone().unwrap_or_default();
        let Some(position) = next.position else {
            return Ok(());
        };
        let changed = seen
            .displays()
            .any(|(d, current)| next.is_changed(d, current));
        if changed && seen.still_on_a_desktop() {
            // Another virtual desktop with a background of its own is in front.
            // The position is put back together with the first one's.
            return Ok(());
        }
        let ours =
            seen.now.position == FILL && !changed && (next.is_up(seen) || next.position_failed);
        let mut result = Ok(());
        if ours && position != FILL {
            result = self.backend.set_look(position, seen.now.colour);
            if result.is_ok() && self.look()?.now.position == FILL {
                // Windows may refuse without saying so.
                result = Err(system(NO_FIT));
            }
        }
        next.position_failed = result.is_err();
        if next.position_failed {
            // On the disk before the stills go, as they would tell it otherwise.
            if let Err(e) = next.store(&self.dir.join(SAVED)) {
                tracing::warn!(reason = %e.kind(), "{NOT_FORGOTTEN}");
            }
        } else {
            next.position = None;
        }
        // Written with the rest at the end.
        self.saved = Some(next);
        result
    }

    /// Tries the original file first, and our copy if that does not work.
    fn put_back(&mut self, saved: &Saved, display: &str) -> Result<(), StillError> {
        let mut problem = None;
        // At most two files, or twice the colour.
        for attempt in 0..2 {
            let seen = self.look()?;
            let own = match saved.behind(display, seen.current(display)) {
                // It is back, or the person has just chosen something.
                Behind::Nothing => return Ok(()),
                Behind::Unknown => return Err(system(NO_ORIGINAL)),
                Behind::Known(own) => own,
            };
            let image = if own.picture.is_some() {
                let files = files_of(own);
                let Some(file) = files.get(attempt).or(files.last()) else {
                    return Err(system(NO_PICTURE));
                };
                Some(file.clone())
            } else if only_plain(saved, &seen) {
                None
            } else {
                // Windows has no plain colour for a single display, but a
                // picture in that colour looks the same.
                let content = bitmap(seen.now.colour);
                let bmp = Some(OsStr::new("bmp"));
                let file = write_new(&self.dir, ORIGINALS, bmp, &mut &content[..]);
                Some(file.map_err(|e| failed(NO_PICTURE, e.kind()))?)
            };
            // Comparing and writing files has taken a moment.
            if self.look()? != seen {
                problem = Some(system(KEEPS_CHANGING_BACK));
                continue;
            }
            problem = self.backend.set(display, image.as_deref()).err();
        }
        let seen = self.look()?;
        match saved.behind(display, seen.current(display)) {
            Behind::Nothing => Ok(()),
            _ => Err(problem.unwrap_or_else(|| system(NOT_BACK))),
        }
    }

    /// Tries a saved file again that could not be read, and puts it aside if
    /// its content makes no sense.
    fn read_again(&mut self) -> Result<(), StillError> {
        let file = self.dir.join(SAVED);
        self.saved = Saved::load(&file).map_err(|e| failed(UNREADABLE, e.kind()))?;
        if self.saved.is_none() {
            let backup = (0u32..)
                .map(|n| match n {
                    0 => self.dir.join(format!("{SAVED}.broken")),
                    n => self.dir.join(format!("{SAVED}.broken.{n}")),
                })
                .find(|path| !path.exists())
                .expect("the numbers do not run out");
            fs::rename(&file, backup).map_err(|e| failed(UNREADABLE, e.kind()))?;
            self.saved = Some(Saved::default());
        }
        Ok(())
    }

    /// Deletes our files that nobody needs. Keeps them all if in doubt.
    fn tidy(&self) {
        let (Some(saved), Ok(seen)) = (&self.saved, self.look()) else {
            return;
        };
        if !seen.knows_all_desktops() {
            return;
        }
        // A display that is not connected may show any still it ever had.
        let away = |own: &&Own| !seen.now.per_display.contains_key(&own.display);
        let originals = saved.originals.iter();
        let needed: Vec<&PathBuf> = originals
            .clone()
            .filter_map(|own| own.copy.as_ref())
            .chain(originals.filter(away).flat_map(|own| &own.stills))
            .chain(saved.handed.values())
            .chain(seen.pictures())
            .collect();
        // Without knowing what a still covers, any copy may be the one that
        // the person misses. A saved file that was put aside may know it.
        let put_aside = format!("{SAVED}.broken");
        let in_doubt = seen.stills().any(|still| saved.under(still).is_none())
            || list(&self.dir)
                .iter()
                .any(|path| name_starts_with(path, &put_aside));
        for kind in [STILLS, ORIGINALS] {
            if in_doubt && kind == ORIGINALS {
                continue;
            }
            for path in list(&self.dir.join(kind.0)) {
                if is_in(&path, kind) && !needed.iter().any(|n| same_name(n, &path)) {
                    let _ = delete(&path);
                }
            }
        }
    }
}

/// The files that show an own background, the best first.
fn files_of(own: &Own) -> Vec<PathBuf> {
    let copy = own.copy.as_ref().filter(|path| path.is_file());
    let picture = own.picture.as_ref().filter(|path| path.is_file());
    // Not if the person has put something else there meanwhile.
    let picture = picture.filter(|p| copy.is_none_or(|copy| same_content(p, copy)));
    picture.into_iter().chain(copy).cloned().collect()
}

/// Setting a picture on one display turns pictures on for all (remarks of
/// `IDesktopWallpaper::Enable`). VERIFY: whether a display with the plain
/// colour then gets an old picture back. This notes beforehand that it may, in
/// case there is no time to do so afterwards.
///
/// Only here, a choice of the person can also be lost between the change and
/// the look right after it: a picture that replaces the plain colour on
/// another display at that very moment looks the same.
fn doubt_plain_displays(next: &mut Saved, seen: &Seen, display: &str) {
    for (other, current) in seen.displays() {
        if other == display {
            continue;
        }
        if current.is_some() {
            // Left over from a still that was cut short. The picture has been
            // there before this one, so it counts as chosen.
            if let Some(own) = next.newest_mut(other) {
                own.unsure = false;
            }
            continue;
        }
        match next.newest_mut(other) {
            Some(own) if own.picture.is_none() => own.unsure = true,
            _ => next.originals.push(Own {
                display: other.into(),
                unsure: true,
                ..Own::default()
            }),
        }
    }
}

/// Right after a still was set: a picture that appeared on another display is
/// our doing.
fn settle_plain_displays(next: &mut Saved, after: &Seen) {
    for own in next.originals.iter_mut().filter(|own| own.unsure) {
        if let Some(now) = after.now.per_display.get(&own.display) {
            own.unsure = false;
            own.side_effect = now.clone().filter(|path| !is_still(path));
        }
    }
    // Nothing has happened to these.
    next.originals.retain(|own| {
        own.unsure || own.picture.is_some() || own.side_effect.is_some() || !own.stills.is_empty()
    });
}

/// Whether nothing but the colour would be seen without our stills. Only then
/// can pictures be turned off.
fn only_plain(saved: &Saved, seen: &Seen) -> bool {
    let mut displays = seen.displays();
    displays.all(|(display, current)| match saved.behind(display, current) {
        Behind::Known(own) => own.picture.is_none(),
        Behind::Unknown => false,
        Behind::Nothing => current.is_none(),
    })
}

/// Whether a virtual desktop without a still has changed.
fn others_changed(before: &Seen, after: &Seen) -> bool {
    let (before, after) = (before.desktops(), after.desktops());
    let mut pairs = before.iter().zip(after);
    before.len() == after.len()
        && pairs.any(|(before, after)| {
            let before = before.as_deref();
            !before.is_some_and(is_still) && !same(before, after.as_deref())
        })
}

/// Whether all virtual desktops certainly have the same background, so that a
/// still can be taken back on all of them, whichever Windows changes.
///
/// Both are the own backgrounds, also where a still covers them: `desktops`
/// those of the virtual desktops, with an empty path for the plain colour and
/// `None` for an unknown one, and `own` those of the connected displays.
fn desktops_agree(desktops: Option<&[Option<PathBuf>]>, own: &[Option<PathBuf>]) -> bool {
    let Some(desktops) = desktops else {
        return false;
    };
    if desktops.len() < 2 {
        return true;
    }
    // Windows names one picture per desktop, which cannot tell about displays
    // that differ.
    let Some((common, others)) = own.split_first() else {
        return false;
    };
    let is_common = |picture: Option<&Path>| same(picture, common.as_deref());
    others.iter().all(|o| is_common(o.as_deref()))
        && desktops.iter().flatten().count() == desktops.len()
        && desktops.iter().flatten().all(|desktop| {
            let picture = Some(desktop.as_path()).filter(|p| !p.as_os_str().is_empty());
            is_common(picture)
        })
}

/// Darker than this counts as black.
const DARK: f32 = 0.06;

/// Chooses the time of the first frame that is not almost black, from times
/// and mean brightnesses (0 to 1). If all are dark, the first one.
pub fn pick_still(frames: impl Iterator<Item = (i64, f32)>) -> i64 {
    let mut first = None;
    for (time, brightness) in frames {
        if brightness > DARK {
            return time;
        }
        first.get_or_insert(time);
    }
    first.unwrap_or(0)
}

#[cfg(test)]
mod tests;
