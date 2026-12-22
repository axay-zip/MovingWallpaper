//! Plays a scene the app draws itself. The engine says when a picture is due
//! and what is on it.

mod draw;
mod text;
mod world;

use std::rc::Rc;
use std::sync::Mutex;
use std::time::Duration;

use engine::Fit;
use engine::scene::Scene;
use engine::scene::art::Op;
use engine::scene::show::{SceneSetup, Show};

use crate::gl::Gl;
use crate::wayland::{Mouse, Picture, Problem, Wayland};
use crate::{Targets, VideoEvent};
use draw::Painter;
use world::RealWorld;

/// The scene as it looks now, as plain pixels of `setup.size`, blue first.
/// Works on any thread.
pub fn pixels(setup: SceneSetup) -> Result<Vec<u8>, String> {
    // Ending OpenGL on one thread would end it for the others too.
    static ONE: Mutex<()> = Mutex::new(());
    let _one = ONE.lock().unwrap_or_else(|e| e.into_inner());
    let mut show = Show::new(setup, RealWorld::new(Mouse::default()));
    show.seek(show.time_now());
    let back = show.next_picture().back.unwrap_or_default();
    Painter::new(Rc::new(Gl::new(None)?))?.pixels(show.size(), &back, show.front())
}

/// One scene on any number of displays. Dropping it frees its memory.
pub struct ScenePlayer {
    show: Show<RealWorld>,
    painter: Painter,
    on: Targets,
    follows_mouse: bool,
    /// Made ahead for the next time, `None` if it looks the same as now.
    waiting: Option<Vec<Op>>,
    /// In ticks of the show.
    due: i64,
    held: bool,
    failed: bool,
}

/// A lost desktop ends everything; anything else only this scene.
enum Trouble {
    Desktop(Problem),
    Scene(String),
}

impl From<Problem> for Trouble {
    fn from(problem: Problem) -> Self {
        Trouble::Desktop(problem)
    }
}

impl From<String> for Trouble {
    fn from(why: String) -> Self {
        Trouble::Scene(why)
    }
}

impl ScenePlayer {
    /// `setup.size` is in pixels, its areas in the desktop's units.
    pub fn start(w: &mut Wayland, setup: SceneSetup, on: Targets) -> Result<ScenePlayer, String> {
        let follows_mouse = matches!(setup.scene, Scene::Pond(p) if p.follow_mouse);
        let mut player = ScenePlayer {
            show: Show::new(setup, RealWorld::new(w.mouse())),
            painter: Painter::new(w.gl()?)?,
            on,
            follows_mouse: follows_mouse && !setup.reduced_motion,
            waiting: None,
            due: 0,
            held: false,
            failed: false,
        };
        match player.draw_now(w) {
            Ok(()) => Ok(player),
            Err(Trouble::Desktop(problem)) => Err(problem.to_string()),
            Err(Trouble::Scene(why)) => Err(why),
        }
    }

    fn plan(&mut self) {
        let next = self.show.next_picture();
        (self.waiting, self.due) = (next.back, next.due);
    }

    fn draw(&mut self, w: &mut Wayland) -> Result<(), Trouble> {
        let Some(back) = self.waiting.take() else {
            return Ok(());
        };
        let size = self.show.size();
        self.painter.prepare(size, &back, self.show.front())?;
        for display in &self.on.displays {
            let Some(window) = w.window(display, size, self.on.span)? else {
                continue;
            };
            let gl = self.painter.context();
            window.draw(|| self.painter.paint(gl.functions(), size, false))?;
            w.drawn(display)?;
        }
        Ok(())
    }

    /// Draws the present at once: at the start, after a pause, or on other
    /// displays.
    fn draw_now(&mut self, w: &mut Wayland) -> Result<(), Trouble> {
        self.show.seek(self.show.time_now());
        self.plan();
        self.draw(w)?;
        for display in &self.on.displays {
            w.listen(display, self.follows_mouse)?;
        }
        if !self.held {
            self.plan();
        }
        Ok(())
    }

    fn told(&mut self, result: Result<(), Trouble>) -> Result<Option<VideoEvent>, Problem> {
        match result {
            Ok(()) => Ok(None),
            Err(Trouble::Desktop(problem)) => Err(problem),
            Err(Trouble::Scene(why)) => {
                self.failed = true;
                Ok(Some(VideoEvent::Failed(why)))
            }
        }
    }

    /// How long until [`ScenePlayer::step`] has something to do; `None` while
    /// held.
    pub fn wait(&self) -> Option<Duration> {
        let ticks = (self.due - self.show.time_now()).max(0);
        let waits = !self.held && !self.failed;
        waits.then(|| Duration::from_nanos(ticks as u64 * 100))
    }

    /// Shows the next picture if it is due.
    pub fn step(&mut self, w: &mut Wayland) -> Result<Option<VideoEvent>, Problem> {
        if self.held || self.failed || self.show.time_now() < self.due {
            return Ok(None);
        }
        let result = self.draw(w);
        if result.is_ok() {
            self.plan();
        }
        self.told(result)
    }

    /// Draws on these from now on.
    pub fn set_targets(
        &mut self,
        w: &mut Wayland,
        on: Targets,
    ) -> Result<Option<VideoEvent>, Problem> {
        if self.failed {
            return Ok(None);
        }
        self.on = on;
        let result = self.draw_now(w);
        self.told(result)
    }

    /// Leaves the picture it shows on a display, in plain memory, so that this
    /// player and OpenGL can be freed.
    pub fn leave_picture(&mut self, w: &mut Wayland, display: &str) -> Result<(), String> {
        let size = self.show.size();
        let pixels = self.painter.read(size)?;
        let picture = Picture {
            buffer: w.pixels(size, &pixels).map_err(|p| p.to_string())?,
            size,
            fit: Fit::Fill,
            span: self.on.span,
        };
        w.show(display, picture).map_err(|p| p.to_string())?;
        Ok(())
    }

    /// Stops on the picture it shows.
    pub fn hold(&mut self) {
        self.held = true;
    }

    /// Goes on with the present: a clock is right at once.
    pub fn resume(&mut self, w: &mut Wayland) -> Result<Option<VideoEvent>, Problem> {
        if self.failed {
            return Ok(None);
        }
        self.held = false;
        let result = self.draw_now(w);
        self.told(result)
    }
}
