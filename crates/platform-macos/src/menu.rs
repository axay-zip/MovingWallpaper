//! The menu bar item: Open, Pause or resume, Next wallpaper, the switch for
//! the moving wallpaper, and Quit.

use objc2::rc::Retained;
use objc2::runtime::AnyObject;
use objc2::{
    AnyThread, DefinedClass, MainThreadMarker, MainThreadOnly, define_class, msg_send, sel,
};
use objc2_app_kit::{
    NSControlStateValueOff, NSControlStateValueOn, NSImage, NSMenu, NSMenuItem,
    NSSquareStatusItemLength, NSStatusBar, NSStatusItem,
};
use objc2_foundation::{NSData, NSObject, NSObjectProtocol, NSSize, NSString, ns_string};

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Choice {
    Open,
    Pause,
    Next,
    Wallpaper,
    Quit,
}

const CHOICES: [(Choice, &str); 5] = [
    (Choice::Open, "Open"),
    (Choice::Pause, "Pause or resume"),
    (Choice::Next, "Next wallpaper"),
    (Choice::Wallpaper, "Moving wallpaper"),
    (Choice::Quit, "Quit"),
];

/// The logo's outline: macOS colours it to fit the menu bar.
const PICTURE: &[u8] = include_bytes!("../../../assets/logo/menu-bar.png");
/// In points; the picture has twice as many pixels, for sharp displays.
const SIDE: f64 = 18.0;

struct Ivars {
    tell: Box<dyn Fn(Choice)>,
}

define_class!(
    // SAFETY: NSObject has no rules for its subclasses, and this has no Drop.
    #[unsafe(super(NSObject))]
    #[thread_kind = MainThreadOnly]
    #[ivars = Ivars]
    struct Listener;

    // SAFETY: nothing to keep to.
    unsafe impl NSObjectProtocol for Listener {}

    impl Listener {
        #[unsafe(method(chosen:))]
        fn chosen(&self, item: &NSMenuItem) {
            let index = usize::try_from(item.tag()).unwrap_or(usize::MAX);
            if let Some((choice, _)) = CHOICES.get(index) {
                (self.ivars().tell)(*choice);
            }
        }
    }
);

pub struct MenuBarItem {
    item: Retained<NSStatusItem>,
    wallpaper: Retained<NSMenuItem>,
    /// The menu's items point at it without keeping it.
    _listener: Retained<Listener>,
}

impl MenuBarItem {
    /// `tell` runs on the main thread, when an entry is chosen.
    pub fn new(mtm: MainThreadMarker, name: &str, tell: impl Fn(Choice) + 'static) -> MenuBarItem {
        let listener = Listener::alloc(mtm).set_ivars(Ivars {
            tell: Box::new(tell),
        });
        // SAFETY: how every NSObject is made ready.
        let listener: Retained<Listener> = unsafe { msg_send![super(listener), init] };

        let menu = NSMenu::new(mtm);
        let mut wallpaper = None;
        for (index, (choice, title)) in CHOICES.iter().enumerate() {
            if matches!(choice, Choice::Wallpaper | Choice::Quit) {
                menu.addItem(&NSMenuItem::separatorItem(mtm));
            }
            // SAFETY: the listener has a method of this name that takes the
            // item, and this struct keeps both.
            let item = unsafe {
                let item = NSMenuItem::initWithTitle_action_keyEquivalent(
                    NSMenuItem::alloc(mtm),
                    &NSString::from_str(title),
                    Some(sel!(chosen:)),
                    ns_string!(""),
                );
                let target: &AnyObject = &listener;
                item.setTarget(Some(target));
                item
            };
            item.setTag(index as isize);
            menu.addItem(&item);
            if *choice == Choice::Wallpaper {
                wallpaper = Some(item);
            }
        }

        let item = NSStatusBar::systemStatusBar().statusItemWithLength(NSSquareStatusItemLength);
        if let Some(button) = item.button(mtm) {
            let picture = NSImage::initWithData(NSImage::alloc(), &NSData::with_bytes(PICTURE));
            match picture {
                Some(picture) => {
                    picture.setSize(NSSize::new(SIDE, SIDE));
                    picture.setTemplate(true);
                    button.setImage(Some(&picture));
                }
                None => button.setTitle(&NSString::from_str(name)),
            }
            button.setToolTip(Some(&NSString::from_str(name)));
        }
        item.setMenu(Some(&menu));
        MenuBarItem {
            item,
            wallpaper: wallpaper.expect("the list has this entry"),
            _listener: listener,
        }
    }

    /// Shows the switch as the settings have it.
    pub fn set_wallpaper_on(&self, on: bool) {
        self.wallpaper.setState(if on {
            NSControlStateValueOn
        } else {
            NSControlStateValueOff
        });
    }
}

impl Drop for MenuBarItem {
    fn drop(&mut self) {
        NSStatusBar::systemStatusBar().removeStatusItem(&self.item);
    }
}
