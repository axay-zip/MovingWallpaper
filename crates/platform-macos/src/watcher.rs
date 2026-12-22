//! Watches the other windows, the displays and the computer. The rules are in
//! `watch`; this asks macOS and passes the news on.

use std::cell::RefCell;
use std::ptr::NonNull;
use std::rc::{Rc, Weak};

use block2::RcBlock;
use objc2::rc::Retained;
use objc2::runtime::{NSObjectProtocol, ProtocolObject};
use objc2::{MainThreadMarker, Message};
use objc2_app_kit::{
    NSAppearanceNameAqua, NSAppearanceNameDarkAqua, NSApplication,
    NSApplicationDidChangeScreenParametersNotification, NSWorkspace,
    NSWorkspaceAccessibilityDisplayOptionsDidChangeNotification,
    NSWorkspaceActiveSpaceDidChangeNotification, NSWorkspaceDidActivateApplicationNotification,
    NSWorkspaceDidHideApplicationNotification, NSWorkspaceDidLaunchApplicationNotification,
    NSWorkspaceDidTerminateApplicationNotification, NSWorkspaceDidUnhideApplicationNotification,
    NSWorkspaceDidWakeNotification, NSWorkspaceScreensDidSleepNotification,
    NSWorkspaceScreensDidWakeNotification, NSWorkspaceSessionDidBecomeActiveNotification,
    NSWorkspaceSessionDidResignActiveNotification, NSWorkspaceWillSleepNotification,
};
use objc2_core_foundation::{CFDictionary, CFNumber, CFRetained, CFString, CFType, CGRect};
use objc2_core_graphics::{
    CGRectMakeWithDictionaryRepresentation, CGWindowListCopyWindowInfo, CGWindowListOption,
    kCGNullWindowID, kCGWindowAlpha, kCGWindowBounds, kCGWindowLayer, kCGWindowOwnerName,
    kCGWindowOwnerPID,
};
use objc2_foundation::{
    NSArray, NSDistributedNotificationCenter, NSNotification, NSNotificationCenter,
    NSNotificationName, NSTimer, ns_string,
};
use objc2_io_kit::{IOPSCopyPowerSourcesInfo, IOPSGetProvidingPowerSourceType};

use crate::geometry::Rect;
use crate::watch::{self, Event, Listed, Notice, Seen, Watch};

type Entry = CFDictionary<CFString, CFType>;

fn whole(entry: &Entry, key: &CFString) -> Option<i64> {
    entry.get(key)?.downcast_ref::<CFNumber>()?.as_i64()
}

fn describe(entry: &Entry) -> Option<Listed> {
    // SAFETY: names that CoreGraphics defines for as long as it is loaded.
    let (pid, owner, layer, alpha, bounds) = unsafe {
        (
            kCGWindowOwnerPID,
            kCGWindowOwnerName,
            kCGWindowLayer,
            kCGWindowAlpha,
            kCGWindowBounds,
        )
    };
    let frame = entry.get(bounds)?;
    let mut rect = CGRect::default();
    // SAFETY: a dictionary, checked, and a place for the answer.
    let read = unsafe {
        CGRectMakeWithDictionaryRepresentation(frame.downcast_ref::<CFDictionary>(), &mut rect)
    };
    if !read {
        return None;
    }
    let owner = entry.get(owner);
    Some(Listed {
        pid: i32::try_from(whole(entry, pid)?).ok()?,
        owner: owner
            .as_ref()
            .and_then(|o| o.downcast_ref::<CFString>())
            .map(ToString::to_string)
            .unwrap_or_default(),
        layer: whole(entry, layer)?,
        alpha: entry
            .get(alpha)
            .and_then(|a| a.downcast_ref::<CFNumber>()?.as_f64())
            .unwrap_or(1.0),
        bounds: Rect {
            x: rect.origin.x,
            y: rect.origin.y,
            width: rect.size.width,
            height: rect.size.height,
        },
    })
}

/// The windows on the screen now, on the Space in front.
pub fn listed() -> Vec<Listed> {
    let options =
        CGWindowListOption::OptionOnScreenOnly | CGWindowListOption::ExcludeDesktopElements;
    let Some(list) = CGWindowListCopyWindowInfo(options, kCGNullWindowID) else {
        return Vec::new();
    };
    // SAFETY: documented as a list of dictionaries with text keys.
    let list = unsafe { list.cast_unchecked::<Entry>() };
    list.iter().filter_map(|entry| describe(&entry)).collect()
}

fn battery_now() -> bool {
    let Some(sources) = IOPSCopyPowerSourcesInfo() else {
        return false;
    };
    // SAFETY: what the call above gave.
    let source: Option<CFRetained<CFString>> =
        unsafe { IOPSGetProvidingPowerSourceType(Some(&sources)) };
    watch::on_battery(source.map(|s| s.to_string()).as_deref())
}

/// Whether macOS is in dark mode.
pub fn dark(mtm: MainThreadMarker) -> bool {
    // SAFETY: names that AppKit defines for as long as it is loaded.
    let (light, dark) = unsafe { (NSAppearanceNameAqua, NSAppearanceNameDarkAqua) };
    NSApplication::sharedApplication(mtm)
        .effectiveAppearance()
        .bestMatchFromAppearancesWithNames(&NSArray::from_slice(&[light, dark]))
        .is_some_and(|name| *name == *dark)
}

/// Whether the person asked for less movement.
pub fn reduced_motion() -> bool {
    NSWorkspace::sharedWorkspace().accessibilityDisplayShouldReduceMotion()
}

struct Inner {
    mtm: MainThreadMarker,
    watch: RefCell<Watch>,
    timer: RefCell<Option<Retained<NSTimer>>>,
    ours: RefCell<Vec<i32>>,
    tell: Box<dyn Fn(Event)>,
}

impl Inner {
    fn look(self: &Rc<Self>) {
        let now = Seen {
            windows: watch::app_windows(&listed(), &self.ours.borrow()),
            on_battery: battery_now(),
            dark: dark(self.mtm),
            reduced_motion: reduced_motion(),
        };
        let news = self.watch.borrow_mut().look(now);
        self.pass_on(news);
    }

    fn notice(self: &Rc<Self>, n: Notice) {
        let news = self.watch.borrow_mut().notice(n);
        self.pass_on(news);
        // Whatever changed in the meantime is seen at once.
        if watch::next_look(&self.watch.borrow()).is_some() {
            self.look();
        }
    }

    /// Nothing is borrowed here, so the listener may ask the watcher things.
    fn pass_on(self: &Rc<Self>, news: Vec<Event>) {
        for event in news {
            (self.tell)(event);
        }
        self.plan();
    }

    /// Sets the timer for the next look, in place of the one before.
    fn plan(self: &Rc<Self>) {
        if let Some(old) = self.timer.borrow_mut().take() {
            old.invalidate();
        }
        let Some(seconds) = watch::next_look(&self.watch.borrow()) else {
            return;
        };
        let inner = Rc::downgrade(self);
        let block = RcBlock::new(move |_: NonNull<NSTimer>| {
            if let Some(inner) = inner.upgrade() {
                inner.look();
            }
        });
        // SAFETY: made on the main thread, so the block runs there too.
        let timer = unsafe {
            NSTimer::scheduledTimerWithTimeInterval_repeats_block(seconds, false, &block)
        };
        // Lets macOS do it together with other work, which saves energy.
        timer.setTolerance(seconds / 4.0);
        *self.timer.borrow_mut() = Some(timer);
    }
}

type Token = Retained<ProtocolObject<dyn NSObjectProtocol>>;

/// Watches until it is dropped.
pub struct Watcher {
    inner: Rc<Inner>,
    tokens: Vec<(Retained<NSNotificationCenter>, Token)>,
}

impl Watcher {
    /// `ours`: the processes of this app. `tell` runs on the main thread.
    pub fn start(mtm: MainThreadMarker, ours: Vec<i32>, tell: impl Fn(Event) + 'static) -> Watcher {
        let inner = Rc::new(Inner {
            mtm,
            watch: RefCell::default(),
            timer: RefCell::default(),
            ours: RefCell::new(ours),
            tell: Box::new(tell),
        });
        let mut watcher = Watcher {
            inner: inner.clone(),
            tokens: Vec::new(),
        };
        watcher.listen();
        inner.look();
        watcher
    }

    fn on(
        &mut self,
        center: &NSNotificationCenter,
        name: &NSNotificationName,
        run: impl Fn(&Rc<Inner>) + 'static,
    ) {
        let inner: Weak<Inner> = Rc::downgrade(&self.inner);
        let block = RcBlock::new(move |_: NonNull<NSNotification>| {
            if let Some(inner) = inner.upgrade() {
                run(&inner);
            }
        });
        // SAFETY: without a queue the block runs where the notification is
        // posted; all of these are posted on the main thread.
        let token = unsafe {
            center.addObserverForName_object_queue_usingBlock(Some(name), None, None, &block)
        };
        self.tokens.push((center.retain(), token));
    }

    fn listen(&mut self) {
        let workspace = NSWorkspace::sharedWorkspace().notificationCenter();
        // SAFETY: names that AppKit defines for as long as it is loaded.
        let (looks, notices, screens) = unsafe {
            (
                [
                    NSWorkspaceDidActivateApplicationNotification,
                    NSWorkspaceDidHideApplicationNotification,
                    NSWorkspaceDidUnhideApplicationNotification,
                    NSWorkspaceDidLaunchApplicationNotification,
                    NSWorkspaceDidTerminateApplicationNotification,
                    NSWorkspaceActiveSpaceDidChangeNotification,
                    NSWorkspaceAccessibilityDisplayOptionsDidChangeNotification,
                ],
                [
                    (NSWorkspaceScreensDidSleepNotification, Notice::ScreensOff),
                    (NSWorkspaceScreensDidWakeNotification, Notice::ScreensOn),
                    (NSWorkspaceWillSleepNotification, Notice::Sleeping),
                    (NSWorkspaceDidWakeNotification, Notice::Woke),
                    (
                        NSWorkspaceSessionDidResignActiveNotification,
                        Notice::SwitchedAway,
                    ),
                    (
                        NSWorkspaceSessionDidBecomeActiveNotification,
                        Notice::SwitchedBack,
                    ),
                ],
                NSApplicationDidChangeScreenParametersNotification,
            )
        };
        for name in looks {
            self.on(&workspace, name, |inner| {
                // While locked or asleep there is nothing to look for.
                if watch::next_look(&inner.watch.borrow()).is_some() {
                    inner.look();
                }
            });
        }
        for (name, notice) in notices {
            self.on(&workspace, name, move |inner| inner.notice(notice));
        }
        // Also comes when the Dock or the menu bar changes the work area.
        self.on(&NSNotificationCenter::defaultCenter(), screens, |inner| {
            (inner.tell)(Event::DisplaysChanged);
        });
        // macOS has no documented call for the lock screen; these names have
        // been the same for many versions. Without them, a locked Mac still
        // stops the wallpaper when its screens go off.
        let everyone = NSDistributedNotificationCenter::defaultCenter();
        for (name, notice) in [
            (ns_string!("com.apple.screenIsLocked"), Notice::Locked),
            (ns_string!("com.apple.screenIsUnlocked"), Notice::Unlocked),
        ] {
            self.on(&everyone, name, move |inner| inner.notice(notice));
        }
    }

    /// The settings window was opened or closed.
    pub fn set_ours(&self, ours: Vec<i32>) {
        *self.inner.ours.borrow_mut() = ours;
    }

    /// What the last look found.
    pub fn seen(&self) -> Seen {
        self.inner.watch.borrow().seen().clone()
    }

    pub fn computer(&self) -> engine::pause::Computer {
        self.inner.watch.borrow().computer()
    }
}

impl Drop for Watcher {
    fn drop(&mut self) {
        for (center, token) in &self.tokens {
            // SAFETY: what this center gave for the observer.
            unsafe { center.removeObserver(token.as_ref()) };
        }
        if let Some(timer) = self.inner.timer.borrow_mut().take() {
            timer.invalidate();
        }
    }
}
