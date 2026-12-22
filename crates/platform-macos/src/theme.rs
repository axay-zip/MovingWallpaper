//! Light or dark, for programs and threads without a window.

use objc2_foundation::{NSUserDefaults, ns_string};

/// Whether macOS is in dark mode. Any thread may ask.
pub fn dark() -> bool {
    NSUserDefaults::standardUserDefaults()
        .stringForKey(ns_string!("AppleInterfaceStyle"))
        .is_some_and(|style| style.to_string().eq_ignore_ascii_case("dark"))
}
