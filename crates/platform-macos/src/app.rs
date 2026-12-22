//! The program's life as macOS sees it: started, opened again, ending. And
//! the way for other threads to hand work to the main thread.

use std::time::Duration;

use dispatch2::{DispatchQueue, DispatchTime};
pub use objc2::MainThreadMarker;
use objc2::rc::Retained;
use objc2::runtime::ProtocolObject;
use objc2::{DefinedClass, MainThreadOnly, define_class, msg_send};
use objc2_app_kit::{NSApplication, NSApplicationActivationPolicy, NSApplicationDelegate};
use objc2_foundation::{
    NSAppleEventDescriptor, NSAppleEventManager, NSNotification, NSObject, NSObjectProtocol,
};

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Moment {
    /// `at_login`: macOS started it as a login item, not the person.
    Started { at_login: bool },
    /// The person opened the app while it was running.
    Reopened,
    /// The last chance to put things back: quitting, logging out or
    /// shutting down.
    Ending,
}

struct Ivars {
    tell: Box<dyn Fn(MainThreadMarker, Moment)>,
}

define_class!(
    // SAFETY: NSObject has no rules for its subclasses, and this has no Drop.
    #[unsafe(super(NSObject))]
    #[thread_kind = MainThreadOnly]
    #[ivars = Ivars]
    struct Delegate;

    // SAFETY: nothing to keep to.
    unsafe impl NSObjectProtocol for Delegate {}

    // SAFETY: the signatures are those of the protocol.
    unsafe impl NSApplicationDelegate for Delegate {
        #[unsafe(method(applicationDidFinishLaunching:))]
        fn did_finish_launching(&self, _: &NSNotification) {
            let at_login = started_at_login();
            (self.ivars().tell)(self.mtm(), Moment::Started { at_login });
        }

        #[unsafe(method(applicationShouldHandleReopen:hasVisibleWindows:))]
        fn should_handle_reopen(&self, _: &NSApplication, _visible: bool) -> bool {
            (self.ivars().tell)(self.mtm(), Moment::Reopened);
            false
        }

        #[unsafe(method(applicationWillTerminate:))]
        fn will_terminate(&self, _: &NSNotification) {
            (self.ivars().tell)(self.mtm(), Moment::Ending);
        }
    }
);

/// A login item is started without arguments; the event that opens it says so.
///
/// VERIFY on a Mac: that it does for items registered with `SMAppService`.
fn started_at_login() -> bool {
    // From AppleEvents' `AERegistry.h`.
    const PROPERTY_DATA: u32 = u32::from_be_bytes(*b"prdt");
    const LOGIN_ITEM: u32 = u32::from_be_bytes(*b"lgit");
    let manager = NSAppleEventManager::sharedAppleEventManager();
    let Some(event) = manager.currentAppleEvent() else {
        return false;
    };
    // SAFETY: both methods take and give what is written here; the bindings
    // hide them behind another crate only for the name of the number's type.
    unsafe {
        let data: Option<Retained<NSAppleEventDescriptor>> =
            msg_send![&*event, paramDescriptorForKeyword: PROPERTY_DATA];
        data.is_some_and(|data| {
            let code: u32 = msg_send![&*data, enumCodeValue];
            code == LOGIN_ITEM
        })
    }
}

/// The proof of being on the main thread, which `main` is.
pub fn main_thread() -> Option<MainThreadMarker> {
    MainThreadMarker::new()
}

/// Runs the program without an icon in the Dock. Ends with the process.
pub fn run(mtm: MainThreadMarker, tell: impl Fn(MainThreadMarker, Moment) + 'static) {
    let app = NSApplication::sharedApplication(mtm);
    app.setActivationPolicy(NSApplicationActivationPolicy::Accessory);
    let delegate = Delegate::alloc(mtm).set_ivars(Ivars {
        tell: Box::new(tell),
    });
    // SAFETY: how every NSObject is made ready.
    let delegate: Retained<Delegate> = unsafe { msg_send![super(delegate), init] };
    // The app keeps no hold on it; `delegate` lives until `run` returns.
    app.setDelegate(Some(ProtocolObject::from_ref(&*delegate)));
    app.run();
}

/// Ends the program; [`Moment::Ending`] comes first.
pub fn quit(mtm: MainThreadMarker) {
    NSApplication::sharedApplication(mtm).terminate(None);
}

fn on_main(work: impl FnOnce(MainThreadMarker) + Send + 'static) -> impl FnOnce() + Send {
    move || {
        if let Some(mtm) = MainThreadMarker::new() {
            work(mtm);
        }
    }
}

/// Runs `work` on the main thread, never before this returns.
pub fn soon(work: impl FnOnce(MainThreadMarker) + Send + 'static) {
    DispatchQueue::main().exec_async(on_main(work));
}

/// The same, after a pause.
pub fn later(pause: Duration, work: impl FnOnce(MainThreadMarker) + Send + 'static) {
    let when = DispatchTime::try_from(pause).unwrap_or(DispatchTime::NOW);
    let _ = DispatchQueue::main().after(when, on_main(work));
}
