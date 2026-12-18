//! Lets a test do something after every call of the fake backend and every
//! change of a file: stop there, or change the background as a person would.

use std::cell::RefCell;

type Hook = Box<dyn FnMut(&'static str)>;

thread_local! {
    static HOOK: RefCell<Option<Hook>> = const { RefCell::new(None) };
}

/// Something has just been done: "read", "desktops", "set", "look" or "file".
pub fn step(what: &'static str) {
    // Taken out, so that the hook is gone if it stops everything.
    if let Some(mut hook) = HOOK.take() {
        hook(what);
        HOOK.set(Some(hook));
    }
}

pub fn set_hook(hook: impl FnMut(&'static str) + 'static) {
    HOOK.set(Some(Box::new(hook)));
}

pub fn remove_hook() {
    HOOK.set(None);
}
