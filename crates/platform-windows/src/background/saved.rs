//! What is remembered about the person's own backgrounds.

use std::collections::BTreeMap;
use std::fs;
use std::io;
use std::path::{Path, PathBuf};

use serde::{Deserialize, Serialize};

use super::files::*;
use super::{Original, Seen};

/// What one display showed before a still of ours.
#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
pub struct Own {
    pub display: String,
    /// `None` is the plain colour.
    pub picture: Option<PathBuf>,
    /// Our copy of that picture.
    pub copy: Option<PathBuf>,
    /// Every still that has covered it. Windows may go on showing an old one
    /// where nobody looks, such as on a display that is not connected.
    pub stills: Vec<PathBuf>,
    /// A picture that is neither the person's nor our still, but appeared when
    /// a still was set. So it is our doing.
    pub side_effect: Option<PathBuf>,
    /// A still has been set on another display, and it is not known yet
    /// whether that changed this one, which had the plain colour.
    pub unsure: bool,
}

impl Own {
    /// Whether this is the person's own background.
    pub fn is(&self, current: Option<&Path>) -> bool {
        let is = |path: &Option<PathBuf>| same(path.as_deref(), current);
        is(&self.picture) || (current.is_some() && is(&self.copy))
    }

    /// The same, but not if the file has another content by now.
    pub fn is_unchanged(&self, current: Option<&Path>) -> bool {
        self.is(current)
            && match (current, &self.copy) {
                (Some(current), Some(copy)) => same_content(current, copy),
                (current, _) => current.is_none(),
            }
    }

    fn equals(&self, other: &Own) -> bool {
        same(self.picture.as_deref(), other.picture.as_deref())
            && same(self.copy.as_deref(), other.copy.as_deref())
    }
}

/// A picture that Windows may show after a still of ours, although it is not
/// the still: it has another path and another content. Nobody knows whose it
/// is, so it is taken for ours until the display shows something else.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct Doubt {
    pub display: String,
    /// What the display showed after the change. `None` is nothing at all.
    /// Not known yet if `pending`.
    pub shown: Option<PathBuf>,
    /// Written before the still is set, in case nothing is written after it:
    /// then any picture that is not the own background is the doubtful one.
    pub pending: bool,
}

/// What is behind the background of a display.
#[derive(Debug, PartialEq)]
pub enum Behind<'a> {
    /// What is shown is not our doing.
    Nothing,
    /// The person's own background.
    Known(&'a Own),
    /// A still of ours is shown, and nobody knows over what.
    Unknown,
}

/// The saved file.
#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
pub struct Saved {
    /// The newest last. A display can have several: one for each background
    /// that the person has chosen while this was in use.
    pub originals: Vec<Own>,
    /// The person's `DESKTOP_WALLPAPER_POSITION`, while ours is in use.
    pub position: Option<i32>,
    /// Putting back the position has failed, so it is still ours although no
    /// still is up.
    pub position_failed: bool,
    /// A still was up when nobody knew any more what it covers, so the
    /// originals here say nothing about it.
    pub incomplete: bool,
    /// Files in our folder that are the person's background now, by display.
    /// Windows needs them for as long as it shows them.
    pub handed: BTreeMap<String, PathBuf>,
    /// Displays where a still was set, but Windows then showed something that
    /// is not the still. While a display still shows that, it is taken for
    /// ours. Missing in older files.
    #[serde(default)]
    pub doubts: Vec<Doubt>,
}

impl Saved {
    /// What the display showed before the last still.
    pub fn newest(&self, display: &str) -> Option<&Own> {
        self.originals.iter().rev().find(|o| o.display == display)
    }

    pub fn newest_mut(&mut self, display: &str) -> Option<&mut Own> {
        let mut originals = self.originals.iter_mut().rev();
        originals.find(|o| o.display == display)
    }

    /// What this still covers. Its name decides and not the display, which may
    /// have got another id, as on another port. An unknown still is taken to
    /// cover the one background that there is, unless one is known to be lost.
    pub fn under(&self, still: &Path) -> Option<&Own> {
        let named = |own: &&Own| own.stills.iter().any(|s| same_name(s, still));
        self.originals.iter().rev().find(named).or_else(|| {
            let (first, others) = self.originals.split_first()?;
            let one = !self.incomplete && others.iter().all(|o| o.equals(first));
            one.then_some(first)
        })
    }

    /// Whether the display still shows what it showed after a doubtful still.
    fn is_doubted(&self, display: &str, current: Option<&Path>) -> bool {
        let own = self.newest(display);
        let doubted = |d: &&Doubt| {
            d.display == display
                && if d.pending {
                    // What we handed back to Windows is not in doubt.
                    let handed = current.is_some_and(|path| is_in(path, ORIGINALS));
                    current.is_some() && !handed && !own.is_some_and(|own| own.is(current))
                } else {
                    same(d.shown.as_deref(), current)
                }
        };
        self.doubts.iter().any(|d| doubted(&d))
    }

    pub fn behind(&self, display: &str, current: Option<&Path>) -> Behind<'_> {
        let doubted = self.is_doubted(display, current);
        let Some(current) = current else {
            // Nothing at all shown instead of a picture: only that is doubtful.
            let own = self
                .newest(display)
                .filter(|o| doubted && o.picture.is_some());
            return own.map_or(Behind::Nothing, Behind::Known);
        };
        if is_still(current) {
            return self.under(current).map_or(Behind::Unknown, Behind::Known);
        }
        match self.newest(display) {
            Some(own) if doubted || same(own.side_effect.as_deref(), Some(current)) => {
                Behind::Known(own)
            }
            _ => Behind::Nothing,
        }
    }

    /// Whether something of ours is shown on a display or virtual desktop.
    pub fn is_up(&self, seen: &Seen) -> bool {
        seen.still_on_a_desktop()
            || seen
                .displays()
                .any(|(display, current)| self.behind(display, current) != Behind::Nothing)
    }

    /// Whether the person has chosen another background for this display.
    pub fn is_changed(&self, display: &str, current: Option<&Path>) -> bool {
        self.behind(display, current) == Behind::Nothing
            && self
                .newest(display)
                .is_some_and(|own| !own.is(current) && !own.unsure)
    }

    /// Learns from what Windows shows which of our copies it needs.
    pub fn note_handed(&mut self, now: &Original) {
        for (display, current) in &now.per_display {
            match current {
                Some(path) if is_in(path, ORIGINALS) => {
                    self.handed.insert(display.clone(), path.clone());
                }
                _ => {
                    self.handed.remove(display);
                }
            }
        }
    }

    /// Settles each pending doubt of a connected display at a fresh look. A
    /// display that shows one of our stills, or its own background, was not
    /// changed in doubt. One that shows an unknown picture gets a doubt about
    /// exactly that picture. Returns whether anything changed.
    pub fn settle_doubts(&mut self, seen: &Seen) -> bool {
        let before = self.doubts.clone();
        let doubts = std::mem::take(&mut self.doubts);
        for doubt in doubts {
            let Some(current) = seen.now.per_display.get(&doubt.display) else {
                // Not connected: it may show something when it comes back.
                self.doubts.push(doubt);
                continue;
            };
            let current = current.as_deref();
            if !doubt.pending {
                self.doubts.push(doubt);
                continue;
            }
            let ours = current.is_some_and(|path| is_still(path) || is_in(path, ORIGINALS));
            let own = self.newest(&doubt.display);
            if !ours && !own.is_some_and(|own| own.is(current)) {
                self.doubts.push(Doubt {
                    shown: current.map(Path::to_owned),
                    pending: false,
                    ..doubt
                });
            }
        }
        self.doubts != before
    }

    /// The one place where originals are forgotten. `seen` must be fresh.
    ///
    /// They are only forgotten if it is certain that no display and no virtual
    /// desktop shows a still of ours, and otherwise this returns false. The
    /// displays that are not connected may show one, so they keep theirs.
    /// `same_everywhere`: the person said every desktop shows the same
    /// background, so a desktop without its own follows the main one.
    pub fn forget(&mut self, seen: &Seen, same_everywhere: bool) -> bool {
        let certain = (same_everywhere || seen.knows_all_desktops()) && !self.is_up(seen);
        if certain && !self.position_failed {
            let now = &seen.now.per_display;
            self.originals.retain(|o| !now.contains_key(&o.display));
            self.doubts.retain(|d| !now.contains_key(&d.display));
            self.incomplete &= !self.originals.is_empty();
        }
        certain
    }

    /// `None` if the content makes no sense. A missing file is an empty one.
    pub fn load(file: &Path) -> io::Result<Option<Saved>> {
        match fs::read(file) {
            Ok(bytes) => Ok(serde_json::from_slice(&bytes).ok()),
            Err(e) if e.kind() == io::ErrorKind::NotFound => Ok(Some(Saved::default())),
            Err(e) => Err(e),
        }
    }

    /// Deletes the file if there is nothing to remember.
    pub fn store(&self, file: &Path) -> io::Result<()> {
        if self.originals.is_empty() && self.handed.is_empty() {
            delete(file)
        } else {
            replace(file, &serde_json::to_vec_pretty(self)?)
        }
    }
}
