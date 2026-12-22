//! Plays a GIF: the engine reads each frame when it is due.

use std::path::Path;
use std::time::{Duration, Instant};

use engine::Fit;
use engine::gif::{Reader, Shown, next_due};

use crate::frames::Frames;
use crate::wayland::{Problem, Wayland};
use crate::{Targets, VideoEvent};

/// One GIF on any number of displays. Dropping it frees its memory.
pub struct Gif {
    clock: Instant,
    reader: Reader,
    frames: Frames,
    on: Targets,
    fit: Fit,
    speed: f32,
    held: bool,
    /// What is up, and when it was due.
    shown: Shown,
    due: f64,
    /// When the next one is.
    next: f64,
    failed: bool,
}

impl Gif {
    /// Shows the frame at `at` (100-nanosecond units) and goes on from there.
    pub fn start(
        w: &mut Wayland,
        path: &Path,
        on: Targets,
        (fit, speed): (Fit, f32),
        at: i64,
    ) -> Result<Gif, String> {
        let mut reader = Reader::open(path).map_err(|p| p.text)?;
        let shown = reader.frame_at(at).map_err(|p| p.text)?;
        let frames = Frames::new(w, reader.size()).map_err(|p| p.to_string())?;
        let mut gif = Gif {
            clock: Instant::now(),
            reader,
            frames,
            on,
            fit,
            speed,
            held: false,
            shown,
            due: 0.0,
            next: 0.0,
            failed: false,
        };
        gif.draw(w).map_err(|p| p.to_string())?;
        gif.plan();
        Ok(gif)
    }

    fn now(&self) -> f64 {
        self.clock.elapsed().as_secs_f64()
    }

    fn plan(&mut self) {
        self.next = next_due(self.due, self.shown.length, self.speed, self.now());
    }

    fn draw(&mut self, w: &mut Wayland) -> Result<(), Problem> {
        let pixels = self.reader.pixels();
        if self.frames.write(|to| to.copy_from_slice(pixels)) {
            self.frames.show(w, &self.on, self.fit)?;
        }
        Ok(())
    }

    /// How long until [`Gif::step`] has something to do; `None` while held.
    pub fn wait(&self) -> Option<Duration> {
        let waits = !self.held && !self.failed;
        waits.then(|| Duration::from_secs_f64((self.next - self.now()).max(0.0)))
    }

    /// Shows the next frame if it is due.
    pub fn step(&mut self, w: &mut Wayland) -> Result<Option<VideoEvent>, Problem> {
        if self.held || self.failed || self.now() < self.next {
            return Ok(None);
        }
        match self.reader.next_looped() {
            Ok(shown) => {
                self.shown = shown;
                self.due = self.next;
                self.draw(w)?;
                self.plan();
                Ok(None)
            }
            Err(problem) => {
                self.failed = true;
                Ok(Some(VideoEvent::Failed(problem.text)))
            }
        }
    }

    /// Draws on these from now on.
    pub fn set_targets(&mut self, w: &mut Wayland, on: Targets) -> Result<(), Problem> {
        self.on = on;
        self.frames.show(w, &self.on, self.fit)?;
        Ok(())
    }

    pub fn set_options(&mut self, w: &mut Wayland, fit: Fit, speed: f32) -> Result<(), Problem> {
        (self.fit, self.speed) = (fit, speed);
        self.plan();
        self.frames.show(w, &self.on, self.fit)?;
        Ok(())
    }

    /// Stops on the picture it shows.
    pub fn hold(&mut self) {
        self.held = true;
    }

    pub fn resume(&mut self) {
        self.held = false;
        // The picture stays for its whole length again.
        self.due = self.now();
        self.plan();
    }

    /// Where it is, in 100-nanosecond units from the start of the file.
    pub fn position(&self) -> i64 {
        self.shown.time
    }
}
