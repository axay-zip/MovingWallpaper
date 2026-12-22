//! One window per display, behind the desktop icons.

use engine::Display;
use engine::pause::Area;
use objc2::rc::Retained;
use objc2::{MainThreadMarker, MainThreadOnly};
use objc2_app_kit::{
    NSBackingStoreType, NSColor, NSWindow, NSWindowCollectionBehavior, NSWindowStyleMask,
};
use objc2_core_graphics::{CGWindowLevelForKey, CGWindowLevelKey};
use objc2_foundation::{NSPoint, NSRect, NSSize};
use objc2_quartz_core::{CALayer, CATransaction};

use crate::geometry::{picture_in_window, to_appkit};

/// A window that shows the wallpaper on one display. It never takes a click
/// or the keyboard, so the desktop icons work as before.
pub struct Surface {
    window: Retained<NSWindow>,
    /// The engine's id of the display.
    pub display: String,
    area: Area,
    /// What one picture is spread over, when it covers several displays.
    span: Option<Area>,
}

fn frame(area: Area, main_height: f64) -> NSRect {
    let r = to_appkit(area, main_height);
    NSRect::new(NSPoint::new(r.x, r.y), NSSize::new(r.width, r.height))
}

impl Surface {
    /// Made hidden. `main_height`: the height of the main display.
    pub fn new(mtm: MainThreadMarker, display: &Display, main_height: f64) -> Surface {
        // SAFETY: a plain window, made on the main thread.
        let window = unsafe {
            NSWindow::initWithContentRect_styleMask_backing_defer(
                NSWindow::alloc(mtm),
                frame(display.area, main_height),
                NSWindowStyleMask::Borderless,
                NSBackingStoreType::Buffered,
                false,
            )
        };
        // SAFETY: this struct owns the window, so closing must not free it too.
        unsafe { window.setReleasedWhenClosed(false) };
        // The desktop's own level is below the one of its icons.
        let level = CGWindowLevelForKey(CGWindowLevelKey::DesktopWindowLevelKey);
        window.setLevel(level as isize);
        window.setCollectionBehavior(
            NSWindowCollectionBehavior::CanJoinAllSpaces
                | NSWindowCollectionBehavior::Stationary
                | NSWindowCollectionBehavior::IgnoresCycle,
        );
        window.setIgnoresMouseEvents(true);
        window.setExcludedFromWindowsMenu(true);
        window.setHasShadow(false);
        window.setOpaque(true);
        window.setBackgroundColor(Some(&NSColor::blackColor()));
        if let Some(view) = window.contentView() {
            view.setWantsLayer(true);
        }
        Surface {
            window,
            display: display.id.clone(),
            area: display.area,
            span: None,
        }
    }

    /// For the layers shown from now on.
    pub fn set_span(&mut self, span: Option<Area>) {
        self.span = span;
    }

    /// Shows `layer` over the whole window, or the window's part of it when
    /// the picture is spread, in place of what was there.
    pub fn set_layer(&self, layer: &CALayer) {
        let Some(root) = self.window.contentView().and_then(|view| view.layer()) else {
            return;
        };
        // Without this, the change would fade and slide.
        CATransaction::begin();
        CATransaction::setDisableActions(true);
        let r = picture_in_window(self.area, self.span);
        layer.setFrame(NSRect::new(
            NSPoint::new(r.x, r.y),
            NSSize::new(r.width, r.height),
        ));
        // SAFETY: the new list holds only a layer that is alive.
        unsafe {
            root.setSublayers(Some(&objc2_foundation::NSArray::from_slice(&[layer])));
        }
        CATransaction::commit();
    }

    /// Lets go of the picture and its memory.
    pub fn clear(&self) {
        if let Some(root) = self.window.contentView().and_then(|view| view.layer()) {
            // SAFETY: no list at all is allowed.
            unsafe { root.setSublayers(None) };
        }
    }

    pub fn is_shown(&self) -> bool {
        self.window.isVisible()
    }

    /// Behind everything else on its level, without making the app active.
    pub fn show(&self) {
        self.window.orderBack(None);
    }

    pub fn hide(&self) {
        self.window.orderOut(None);
    }

    /// The display moved or changed its size. Its layer must be set again.
    pub fn move_to(&mut self, area: Area, main_height: f64) {
        self.area = area;
        self.window.setFrame_display(frame(area, main_height), true);
    }
}

impl Drop for Surface {
    fn drop(&mut self) {
        self.window.close();
    }
}
