//! Plays a scene the app draws itself. The engine says when a picture is due
//! and what is on it.

mod draw;
mod text;
mod world;

use std::cell::RefCell;
use std::ptr::NonNull;
use std::rc::Rc;

use block2::RcBlock;
use engine::scene::art::Op;
use engine::scene::show::{MS, SceneSetup, Show};
use objc2::MainThreadMarker;
use objc2::rc::Retained;
use objc2_foundation::NSTimer;
use objc2_quartz_core::CAMetalLayer;

use crate::desktop::Surface;
use crate::rules::VideoEvent;
use draw::Painter;
use world::RealWorld;
pub use world::reduced_motion;

struct Playing {
    show: Show<RealWorld>,
    painter: Painter,
    layers: Vec<Retained<CAMetalLayer>>,
    /// Made ahead for the next time, `None` if it looks the same as now.
    waiting: Option<Vec<Op>>,
    timer: Option<Retained<NSTimer>>,
    held: bool,
    first: bool,
}

struct Inner {
    playing: RefCell<Playing>,
    tell: Box<dyn Fn(VideoEvent)>,
}

/// The scene as it looks now, as plain pixels of `setup.size`, blue first.
/// Works on any thread.
pub(crate) fn pixels(setup: SceneSetup) -> Result<Vec<u8>, String> {
    let mut show = Show::new(setup, RealWorld::new(None));
    show.seek(show.time_now());
    let back = show.next_picture().back.unwrap_or_default();
    Painter::new()?.pixels(show.size(), &back, show.front())
}

/// One scene on any number of displays. Dropping it frees its memory.
pub struct ScenePlayer {
    inner: Rc<Inner>,
}

impl Playing {
    fn stop_timer(&mut self) {
        if let Some(timer) = self.timer.take() {
            timer.invalidate();
        }
    }

    fn draw(&mut self) -> Result<(), String> {
        let Some(back) = self.waiting.take() else {
            return Ok(());
        };
        let size = self.show.size();
        self.painter
            .draw(&self.layers, size, &back, self.show.front())
    }

    /// Draws the present at once: at the start, after a pause, or on other
    /// displays.
    fn draw_now(&mut self) -> Result<(), String> {
        self.show.seek(self.show.time_now());
        self.waiting = self.show.next_picture().back;
        self.draw()
    }
}

impl Inner {
    /// Makes the next picture and sets the timer for when it is due.
    fn plan(self: &Rc<Self>) {
        let mut playing = self.playing.borrow_mut();
        playing.stop_timer();
        if playing.held {
            return;
        }
        let next = playing.show.next_picture();
        playing.waiting = next.back;
        let ticks = (next.due - playing.show.time_now()).max(0);
        let inner = Rc::downgrade(self);
        let block = RcBlock::new(move |_: NonNull<NSTimer>| {
            if let Some(inner) = inner.upgrade() {
                inner.step();
            }
        });
        // SAFETY: made on the main thread, so the block runs there too.
        playing.timer = Some(unsafe {
            NSTimer::scheduledTimerWithTimeInterval_repeats_block(
                ticks as f64 / (1000 * MS) as f64,
                false,
                &block,
            )
        });
    }

    fn step(self: &Rc<Self>) {
        let drawn = self.playing.borrow_mut().draw();
        match drawn {
            Ok(()) => self.plan(),
            Err(problem) => self.fail(problem),
        }
    }

    fn fail(&self, problem: String) {
        self.playing.borrow_mut().stop_timer();
        (self.tell)(VideoEvent::Failed(problem));
    }
}

impl ScenePlayer {
    /// `setup.size` is in pixels, its areas in points. `tell` runs on the main
    /// thread, never before this returns.
    pub fn start(
        mtm: MainThreadMarker,
        setup: SceneSetup,
        surfaces: &[&Surface],
        tell: impl Fn(VideoEvent) + 'static,
    ) -> Result<ScenePlayer, String> {
        let player = ScenePlayer {
            inner: Rc::new(Inner {
                playing: RefCell::new(Playing {
                    show: Show::new(setup, RealWorld::new(Some(mtm))),
                    painter: Painter::new()?,
                    layers: Vec::new(),
                    waiting: None,
                    timer: None,
                    held: false,
                    first: true,
                }),
                tell: Box::new(tell),
            }),
        };
        player.put_on(surfaces)?;
        player.inner.plan();
        Ok(player)
    }

    fn put_on(&self, surfaces: &[&Surface]) -> Result<(), String> {
        let mut playing = self.inner.playing.borrow_mut();
        let size = playing.show.size();
        playing.layers = surfaces
            .iter()
            .map(|surface| {
                let layer = playing.painter.layer(size);
                surface.set_layer(&layer);
                layer
            })
            .collect();
        playing.draw_now()
    }

    /// Draws on these from now on.
    pub fn set_surfaces(&self, surfaces: &[&Surface]) {
        match self.put_on(surfaces) {
            Ok(()) => self.inner.plan(),
            Err(problem) => self.inner.fail(problem),
        }
    }

    /// Stops on the picture it shows.
    pub fn hold(&self) {
        let mut playing = self.inner.playing.borrow_mut();
        playing.held = true;
        playing.stop_timer();
    }

    /// Goes on with the present: a clock is right at once.
    pub fn resume(&self) {
        let drawn = {
            let mut playing = self.inner.playing.borrow_mut();
            playing.held = false;
            playing.draw_now()
        };
        match drawn {
            Ok(()) => self.inner.plan(),
            Err(problem) => self.inner.fail(problem),
        }
    }

    /// `true` once: the first picture is on the displays.
    pub fn take_first(&self) -> bool {
        std::mem::take(&mut self.inner.playing.borrow_mut().first)
    }
}

impl Drop for ScenePlayer {
    fn drop(&mut self) {
        self.inner.playing.borrow_mut().stop_timer();
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use engine::pause::Area;
    use engine::scene::{CalendarOptions, ClockOptions, PondOptions, Scene};

    /// Needs Metal, so it runs on a Mac only. The first place where the
    /// shader is compiled.
    #[test]
    fn every_scene_is_drawn() {
        let area = Area {
            left: 0,
            top: 0,
            right: 640,
            bottom: 360,
        };
        let scenes = [
            Scene::Clock(ClockOptions::default()),
            Scene::Calendar(CalendarOptions::default()),
            Scene::Pond(PondOptions::default()),
        ];
        for scene in scenes {
            let setup = SceneSetup {
                scene,
                size: (640, 360),
                area,
                work: area,
                dark: true,
                reduced_motion: true,
                bare: false,
            };
            let picture = pixels(setup).unwrap();
            assert_eq!(picture.len(), 640 * 360 * 4);
            let first = &picture[..3];
            let varied = picture.as_chunks::<4>().0.iter().any(|p| p[..3] != *first);
            assert!(varied, "one flat colour for {scene:?}");
        }
    }
}
