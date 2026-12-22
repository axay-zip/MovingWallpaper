//! One call later, on the main thread.

use std::ptr::NonNull;

use block2::RcBlock;
use objc2::MainThreadMarker;
use objc2::rc::Retained;
use objc2_foundation::NSTimer;

/// Dropping it cancels the call.
pub struct Timer(Retained<NSTimer>);

impl Timer {
    pub fn once(
        _mtm: MainThreadMarker,
        milliseconds: u64,
        run: impl Fn(MainThreadMarker) + 'static,
    ) -> Timer {
        let seconds = milliseconds as f64 / 1000.0;
        let block = RcBlock::new(move |_: NonNull<NSTimer>| {
            if let Some(mtm) = MainThreadMarker::new() {
                run(mtm);
            }
        });
        // SAFETY: made on the main thread, so the block runs there too.
        let timer = unsafe {
            NSTimer::scheduledTimerWithTimeInterval_repeats_block(seconds, false, &block)
        };
        // Lets macOS do it together with other work, which saves energy.
        timer.setTolerance(seconds / 10.0);
        Timer(timer)
    }
}

impl Drop for Timer {
    fn drop(&mut self) {
        self.0.invalidate();
    }
}
