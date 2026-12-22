//! The real desktop background, through `NSWorkspace`.
//!
//! The rules for keeping the person's own picture are the engine's. The Mac
//! keeps a fit and a colour for each display, so those are remembered here.

use std::collections::BTreeMap;
use std::path::{Path, PathBuf};

pub use engine::background::*;
use objc2::MainThreadMarker;
use objc2::rc::Retained;
use objc2::runtime::AnyObject;
use objc2_app_kit::*;
use objc2_foundation::{NSDictionary, NSNumber, NSString, NSURL};
use serde::{Deserialize, Serialize};

use crate::displays::screens;
use crate::rules::refusal;

const LOOKS: &str = "background-looks.json";
const NOT_SET: &str = "The Mac did not change the desktop background";
const GONE: &str = "This display is not known any more";
const NOT_SAVED: &str =
    "The fit of your own background could not be saved, so it was left as it is";

type Options = Retained<NSDictionary<NSWorkspaceDesktopImageOptionKey, AnyObject>>;

/// How a display shows its picture.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
struct Look {
    /// An `NSImageScaling`.
    scaling: usize,
    clipping: bool,
    /// Red, green, blue and opacity, seen beside a small picture.
    colour: Option<[f64; 4]>,
}

impl Look {
    /// Covers the display without distortion. Also what the Mac does when it
    /// names no fit.
    fn fill() -> Look {
        Look {
            scaling: NSImageScaling::ScaleProportionallyUpOrDown.0,
            clipping: true,
            colour: None,
        }
    }

    fn read(options: Option<Options>) -> Look {
        let Some(options) = options else {
            return Look::fill();
        };
        let fill = Look::fill();
        // SAFETY: names that AppKit defines for as long as it is loaded.
        let (scaling, clipping, colour) = unsafe {
            (
                NSWorkspaceDesktopImageScalingKey,
                NSWorkspaceDesktopImageAllowClippingKey,
                NSWorkspaceDesktopImageFillColorKey,
            )
        };
        let number = |key: &NSString| options.objectForKey(key)?.downcast::<NSNumber>().ok();
        let colour = options
            .objectForKey(colour)
            .and_then(|c| c.downcast::<NSColor>().ok())
            .and_then(|c| c.colorUsingColorSpace(&NSColorSpace::sRGBColorSpace()));
        Look {
            scaling: number(scaling).map_or(fill.scaling, |n| n.as_usize()),
            clipping: number(clipping).map_or(fill.clipping, |n| n.as_bool()),
            colour: colour.map(|c| {
                [
                    c.redComponent(),
                    c.greenComponent(),
                    c.blueComponent(),
                    c.alphaComponent(),
                ]
            }),
        }
    }

    fn options(&self) -> Options {
        // SAFETY: names that AppKit defines for as long as it is loaded.
        let (scaling, clipping, colour) = unsafe {
            (
                NSWorkspaceDesktopImageScalingKey,
                NSWorkspaceDesktopImageAllowClippingKey,
                NSWorkspaceDesktopImageFillColorKey,
            )
        };
        let mut names = vec![scaling, clipping];
        let mut values: Vec<Retained<AnyObject>> = vec![
            NSNumber::new_usize(self.scaling).into(),
            NSNumber::new_bool(self.clipping).into(),
        ];
        if let Some([red, green, blue, alpha]) = self.colour {
            names.push(colour);
            values.push(NSColor::colorWithSRGBRed_green_blue_alpha(red, green, blue, alpha).into());
        }
        NSDictionary::from_retained_objects(&names, &values)
    }
}

/// Asks the Mac anew each time.
pub struct MacBackend {
    mtm: MainThreadMarker,
    /// How each display showed the person's own picture.
    looks: PathBuf,
}

impl MacBackend {
    /// `dir` is the same folder as the one of `Background`.
    pub fn new(mtm: MainThreadMarker, dir: &Path) -> MacBackend {
        MacBackend {
            mtm,
            looks: dir.join(LOOKS),
        }
    }

    fn screen(&self, display: &str) -> Result<Retained<NSScreen>, StillError> {
        let found = screens(self.mtm).into_iter().find(|(id, _)| id == display);
        found.map(|(_, s)| s).ok_or_else(|| system(GONE))
    }

    fn looks(&self) -> BTreeMap<String, Look> {
        let bytes = std::fs::read(&self.looks).unwrap_or_default();
        serde_json::from_slice(&bytes).unwrap_or_default()
    }
}

/// The file of a screen's background, if the Mac names one.
fn picture(screen: &NSScreen) -> Option<PathBuf> {
    let url = NSWorkspace::sharedWorkspace().desktopImageURLForScreen(screen)?;
    Some(PathBuf::from(url.path()?.to_string()))
}

impl Backend for MacBackend {
    fn read(&self) -> Result<Reading, StillError> {
        let per_display: BTreeMap<_, _> = screens(self.mtm)
            .into_iter()
            .map(|(id, screen)| (id, picture(&screen)))
            .collect();
        let refusal = per_display
            .values()
            .find_map(|p| refusal(p.as_deref(), p.as_ref().is_some_and(|p| p.is_dir())));
        Ok(Reading {
            now: Original {
                per_display,
                // Kept for each display instead, see `Look`.
                position: FILL,
                colour: 0,
            },
            refusal,
        })
    }

    fn set(&mut self, display: &str, image: Option<&Path>) -> Result<(), StillError> {
        // The Mac shows a plain colour as a picture as well, so this is not
        // asked for.
        let image = image.ok_or_else(|| system(NOT_SET))?;
        let screen = self.screen(display)?;
        let workspace = NSWorkspace::sharedWorkspace();
        let look = if is_still(image) {
            if !picture(&screen).is_some_and(|now| is_still(&now)) {
                let mut looks = self.looks();
                let now = Look::read(workspace.desktopImageOptionsForScreen(&screen));
                looks.insert(display.into(), now);
                serde_json::to_vec_pretty(&looks)
                    .map_err(std::io::Error::from)
                    .and_then(|text| replace(&self.looks, &text))
                    .map_err(|e| failed(NOT_SAVED, e.kind()))?;
            }
            Look::fill()
        } else {
            self.looks().remove(display).unwrap_or_else(Look::fill)
        };
        let url = NSURL::fileURLWithPath(&NSString::from_str(&image.to_string_lossy()));
        // SAFETY: numbers and a colour under the names for them.
        unsafe {
            workspace.setDesktopImageURL_forScreen_options_error(&url, &screen, &look.options())
        }
        .map_err(|e| failed(NOT_SET, e.code()))
    }

    fn set_look(&mut self, _position: i32, _colour: u32) -> Result<(), StillError> {
        Ok(())
    }

    /// The Mac does not tell about Spaces that are not in front. Without the
    /// person's word that all are the same, no still is set.
    fn desktops(&self) -> Option<Vec<Option<PathBuf>>> {
        None
    }
}
