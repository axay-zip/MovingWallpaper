//! The connected displays.

use std::ptr::NonNull;

use engine::Display;
use objc2::MainThreadMarker;
use objc2::rc::Retained;
use objc2_app_kit::NSScreen;
use objc2_core_foundation::{CFRetained, CFUUID};
use objc2_foundation::{NSNumber, NSRect, ns_string};

use crate::geometry::{Rect, from_appkit};

#[link(name = "ColorSync", kind = "framework")]
unsafe extern "C" {
    /// In ColorSync's `ColorSyncDevice.h`, which the objc2 crates leave out.
    fn CGDisplayCreateUUIDFromDisplayID(display: u32) -> Option<NonNull<CFUUID>>;
}

fn rect(r: NSRect) -> Rect {
    Rect {
        x: r.origin.x,
        y: r.origin.y,
        width: r.size.width,
        height: r.size.height,
    }
}

/// The number macOS gives a display while it is connected.
fn number(screen: &NSScreen) -> Option<u32> {
    let facts = screen.deviceDescription();
    let value = facts.objectForKey(ns_string!("NSScreenNumber"))?;
    Some(value.downcast::<NSNumber>().ok()?.as_u32())
}

/// The display's own id, the same after a restart or on another port.
fn uuid(number: u32) -> Option<String> {
    // SAFETY: takes any number, and gives a new object or nothing.
    let raw = unsafe { CGDisplayCreateUUIDFromDisplayID(number) }?;
    // SAFETY: a function with "Create" in its name hands over its reference.
    let uuid = unsafe { CFRetained::from_raw(raw) };
    CFUUID::new_string(None, Some(&uuid)).map(|text| text.to_string())
}

/// Every display, the main one (with the menu bar) first. Areas are in
/// points from the main display's top left corner; `scale` turns them into
/// pixels.
pub fn displays(mtm: MainThreadMarker) -> Vec<Display> {
    let screens: Vec<Retained<NSScreen>> = NSScreen::screens(mtm).to_vec();
    let Some(main) = screens.first() else {
        return Vec::new();
    };
    let main_height = main.frame().size.height;
    screens
        .iter()
        .enumerate()
        .filter_map(|(i, screen)| {
            let number = number(screen)?;
            Some(Display {
                id: uuid(number).unwrap_or_else(|| format!("display-{number}")),
                name: screen.localizedName().to_string(),
                area: from_appkit(rect(screen.frame()), main_height),
                work_area: from_appkit(rect(screen.visibleFrame()), main_height),
                refresh: u32::try_from(screen.maximumFramesPerSecond()).unwrap_or(0),
                scale: screen.backingScaleFactor() as f32,
                primary: i == 0,
            })
        })
        .collect()
}
