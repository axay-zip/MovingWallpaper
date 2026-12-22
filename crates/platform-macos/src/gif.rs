//! Plays a GIF: the engine reads each frame when it is due, and it becomes
//! the picture of the wallpaper windows' layers.

use std::cell::RefCell;
use std::path::Path;
use std::ptr::{NonNull, null};
use std::rc::Rc;
use std::time::Instant;

use block2::RcBlock;
use engine::Fit;
use engine::gif::{Reader, Result, Shown};
use objc2::MainThreadMarker;
use objc2::rc::Retained;
use objc2::runtime::AnyObject;
use objc2_core_foundation::{CFData, CFRetained};
use objc2_core_graphics::{
    CGBitmapInfo, CGColorRenderingIntent, CGColorSpace, CGDataProvider, CGImage, CGImageAlphaInfo,
    CGImageByteOrderInfo, kCGColorSpaceSRGB,
};
use objc2_foundation::NSTimer;
use objc2_quartz_core::{
    CALayer, CATransaction, kCAGravityResize, kCAGravityResizeAspect, kCAGravityResizeAspectFill,
};

use crate::desktop::Surface;
use crate::rules::{Gravity, VideoEvent, gravity, next_due};

/// A picture of its own, so the reader can go on with its memory.
pub(crate) fn image(size: (u32, u32), bgra: &[u8]) -> Option<CFRetained<CGImage>> {
    let (width, height) = (size.0 as usize, size.1 as usize);
    let provider = CGDataProvider::with_cf_data(Some(&CFData::from_bytes(bgra)))?;
    // SAFETY: a name that CoreGraphics defines for as long as it is loaded.
    let colours = CGColorSpace::with_name(Some(unsafe { kCGColorSpaceSRGB }))?;
    let layout =
        CGBitmapInfo(CGImageByteOrderInfo::Order32Little.0 | CGImageAlphaInfo::NoneSkipFirst.0);
    // SAFETY: the data has `height` rows of `width` pixels of four bytes, and
    // no decode table is given.
    unsafe {
        CGImage::new(
            width,
            height,
            8,
            32,
            width * 4,
            Some(&colours),
            layout,
            Some(&provider),
            null(),
            true,
            CGColorRenderingIntent::RenderingIntentDefault,
        )
    }
}

struct Playing {
    reader: Reader,
    /// The picture that is up. Kept for displays that come later.
    image: Option<CFRetained<CGImage>>,
    layers: Vec<Retained<CALayer>>,
    timer: Option<Retained<NSTimer>>,
    speed: f32,
    fit: Fit,
    held: bool,
    /// What the layers show, and when it was due.
    shown: Shown,
    due: f64,
    first: bool,
}

struct Inner {
    clock: Instant,
    playing: RefCell<Playing>,
    tell: Box<dyn Fn(VideoEvent)>,
}

/// One GIF on any number of displays. Dropping it frees its memory.
pub struct Gif {
    inner: Rc<Inner>,
}

/// The next frame, from the start again after the last one. A file whose
/// every pass is empty is a failure of the reader.
fn next_frame(reader: &mut Reader) -> Result<Shown> {
    loop {
        if let Some(shown) = reader.next()? {
            return Ok(shown);
        }
        reader.rewind()?;
    }
}

/// The frame that is up at `at`, or the first one if the file is shorter.
fn frame_at(reader: &mut Reader, at: i64) -> Result<Shown> {
    while let Some(shown) = reader.next()? {
        if shown.time.saturating_add(shown.length) > at {
            return Ok(shown);
        }
    }
    reader.rewind()?;
    next_frame(reader)
}

fn set_gravity(layer: &CALayer, fit: Fit) {
    // SAFETY: names that QuartzCore defines for as long as it is loaded.
    let name = unsafe {
        match gravity(fit) {
            Gravity::AspectFill => kCAGravityResizeAspectFill,
            Gravity::Aspect => kCAGravityResizeAspect,
            Gravity::Stretch => kCAGravityResize,
        }
    };
    layer.setContentsGravity(name);
}

impl Playing {
    /// Gives the layers the picture as it is now.
    fn show(&mut self) {
        if self.reader.take_changed().is_some()
            && let Some(image) = image(self.reader.size(), self.reader.pixels())
        {
            self.image = Some(image);
        }
        let contents = self.image.as_deref().map(|i| -> &AnyObject { i.as_ref() });
        // Without this, each frame would fade into the next.
        CATransaction::begin();
        CATransaction::setDisableActions(true);
        for layer in &self.layers {
            // SAFETY: an image is what a layer takes.
            unsafe { layer.setContents(contents) };
        }
        CATransaction::commit();
    }

    fn stop_timer(&mut self) {
        if let Some(timer) = self.timer.take() {
            timer.invalidate();
        }
    }
}

impl Inner {
    fn now(&self) -> f64 {
        self.clock.elapsed().as_secs_f64()
    }

    /// Sets the timer for the frame after the one that is shown.
    fn plan(self: &Rc<Self>) {
        let now = self.now();
        let mut playing = self.playing.borrow_mut();
        playing.stop_timer();
        if playing.held {
            return;
        }
        let due = next_due(playing.due, playing.shown.length, playing.speed, now);
        let inner = Rc::downgrade(self);
        let block = RcBlock::new(move |_: NonNull<NSTimer>| {
            if let Some(inner) = inner.upgrade() {
                inner.step(due);
            }
        });
        // SAFETY: made on the main thread, so the block runs there too.
        playing.timer = Some(unsafe {
            NSTimer::scheduledTimerWithTimeInterval_repeats_block(due - now, false, &block)
        });
    }

    fn step(self: &Rc<Self>, due: f64) {
        let result = {
            let mut playing = self.playing.borrow_mut();
            let result = next_frame(&mut playing.reader);
            if let Ok(shown) = result {
                playing.shown = shown;
                playing.due = due;
                playing.show();
            }
            result
        };
        match result {
            Ok(_) => self.plan(),
            Err(problem) => {
                self.playing.borrow_mut().stop_timer();
                (self.tell)(VideoEvent::Failed(problem.text));
            }
        }
    }
}

impl Gif {
    /// Shows the frame at `at` (100-nanosecond units) and goes on from there.
    /// `tell` runs on the main thread, never before this returns.
    pub fn start(
        _mtm: MainThreadMarker,
        path: &Path,
        surfaces: &[&Surface],
        (fit, speed): (Fit, f32),
        at: i64,
        tell: impl Fn(VideoEvent) + 'static,
    ) -> Result<Gif> {
        let mut reader = Reader::open(path)?;
        let shown = frame_at(&mut reader, at)?;
        let gif = Gif {
            inner: Rc::new(Inner {
                clock: Instant::now(),
                playing: RefCell::new(Playing {
                    reader,
                    image: None,
                    layers: Vec::new(),
                    timer: None,
                    speed,
                    fit,
                    held: false,
                    shown,
                    due: 0.0,
                    first: true,
                }),
                tell: Box::new(tell),
            }),
        };
        gif.set_surfaces(surfaces);
        gif.inner.plan();
        Ok(gif)
    }

    /// Draws on these from now on.
    pub fn set_surfaces(&self, surfaces: &[&Surface]) {
        let mut playing = self.inner.playing.borrow_mut();
        let fit = playing.fit;
        playing.layers = surfaces
            .iter()
            .map(|surface| {
                let layer = CALayer::new();
                layer.setMasksToBounds(true);
                set_gravity(&layer, fit);
                surface.set_layer(&layer);
                layer
            })
            .collect();
        playing.show();
    }

    pub fn set_options(&self, fit: Fit, speed: f32) {
        {
            let mut playing = self.inner.playing.borrow_mut();
            playing.fit = fit;
            playing.speed = speed;
            for layer in &playing.layers {
                set_gravity(layer, fit);
            }
        }
        self.inner.plan();
    }

    /// Stops on the picture it shows.
    pub fn hold(&self) {
        let mut playing = self.inner.playing.borrow_mut();
        playing.held = true;
        playing.stop_timer();
    }

    pub fn resume(&self) {
        {
            let now = self.inner.now();
            let mut playing = self.inner.playing.borrow_mut();
            playing.held = false;
            // The picture stays for its whole length again.
            playing.due = now;
        }
        self.inner.plan();
    }

    /// Where it is, in 100-nanosecond units from the start of the file.
    pub fn position(&self) -> i64 {
        self.inner.playing.borrow().shown.time
    }

    /// `true` once: the first picture is on the displays.
    pub fn take_first(&self) -> bool {
        std::mem::take(&mut self.inner.playing.borrow_mut().first)
    }
}

impl Drop for Gif {
    fn drop(&mut self) {
        self.inner.playing.borrow_mut().stop_timer();
    }
}
