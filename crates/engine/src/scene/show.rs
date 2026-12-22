//! When a scene is drawn again, and what is on it: the same on every system.
//! A moving scene is drawn about 30 times a second. One on a plain colour is
//! drawn only when its clock or day changes.

use super::art::Op;
use super::calendar;
use super::clock::{LocalTime, hands, next_redraw_ms, unit_for};
use super::face::{self, ink};
use super::layout::place;
use super::{Face, Moment, Scene, Stage};
use crate::pause::Area;

/// What a scene asks of the computer: the time, the mouse, and the system's
/// own way of writing times, dates and weekday names. A trait, so tests can
/// pretend.
pub trait World {
    /// 100-nanosecond ticks since the scene started.
    fn elapsed(&self) -> i64;
    /// The local time `ahead_ms` from now.
    fn local(&self, ahead_ms: u64) -> LocalTime;
    /// The mouse, in screen pixels.
    fn cursor(&self) -> (i32, i32);
    /// `hours24`: `None` as the system writes the time.
    fn time_text(&self, t: &LocalTime, hours24: Option<bool>, seconds: bool) -> String;
    /// Weekday, day and month, as the system writes them.
    fn date_text(&self, t: &LocalTime) -> String;
    /// Month and year, as the system writes them.
    fn month_title(&self, t: &LocalTime) -> String;
    /// 0 Monday to 6 Sunday.
    fn first_day_of_week(&self) -> u8;
    /// Short weekday names, starting with the first day of the week.
    fn weekday_labels(&self) -> [String; 7];
}

/// 100-nanosecond ticks per millisecond.
pub const MS: i64 = 10_000;
/// From one frame of a moving scene to the next.
pub const MOVING_MS: i64 = 33;
/// How often a scene that stands still looks at the clock, though it may change only
/// once a day: the computer can sleep, or its time can be set.
const CHECK_MS: i64 = 1000;
/// The moment, in seconds, a scene shows that stands still. At its very start
/// the lanterns are not lit yet.
const STILL_S: f64 = 20.0;
/// Largest side a scene is drawn at.
const MAX_SIDE: u32 = 3840;

/// The clock or calendar on top. It changes at most once a second, so it is
/// kept as a picture of its own and not drawn again for every frame.
#[derive(Debug, Clone, PartialEq, Default)]
pub struct Front {
    /// Everything of it lies in here.
    pub area: Area,
    pub ops: Vec<Op>,
}

impl Front {
    /// `ops` drawn in `place`, with room for rims and shadows that reach a
    /// little further, but not past the picture `whole`.
    pub fn new(place: Area, whole: Area, ops: Vec<Op>) -> Front {
        let edge = (place.bottom - place.top) / 40 + 2;
        let area = Area {
            left: (place.left - edge).max(whole.left),
            top: (place.top - edge).max(whole.top),
            right: (place.right + edge).min(whole.right),
            bottom: (place.bottom + edge).min(whole.bottom),
        };
        Front { area, ops }
    }
}

/// What a scene needs to know about where it is shown.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct SceneSetup {
    pub scene: Scene,
    /// The picture's size: the display's own, so text is sharp.
    pub size: (u32, u32),
    /// The display (or the spread of displays) the picture covers, in screen pixels.
    pub area: Area,
    /// The main display's work area: clocks and calendars stay inside it.
    pub work: Area,
    /// The system is in dark mode.
    pub dark: bool,
    /// The person asked the system for less motion: the picture stands still.
    pub reduced_motion: bool,
    /// Without the clock or calendar: a still would soon show a wrong time.
    pub bare: bool,
}

/// The picture size for a display size: as large, up to 4K per side.
pub fn picture_size(display: (u32, u32)) -> (u32, u32) {
    let (w, h) = (display.0.max(1), display.1.max(1));
    let scale = (MAX_SIDE as f32 / w.max(h) as f32).min(1.0);
    (
        ((w as f32 * scale) as u32).max(1),
        ((h as f32 * scale) as u32).max(1),
    )
}

/// The next picture of a scene.
#[derive(Debug, Clone, PartialEq)]
pub struct Next {
    /// When to show it, in ticks from the start.
    pub due: i64,
    /// What moves; the clock or calendar on top is [`Show::front`]. `None` if
    /// the picture looks the same as the one before.
    pub back: Option<Vec<Op>>,
}

/// One scene that is being shown.
pub struct Show<W> {
    setup: SceneSetup,
    world: W,
    stage: Stage,
    /// When the last frame was due, in ticks from the start.
    last_due: Option<i64>,
    /// Added to the world's time to give the frames' time, see `seek`.
    offset: i64,
    /// The clock or calendar as it is now.
    front: Option<Front>,
    /// The second it was written for: writing a date takes the system longer
    /// than drawing a frame, and nothing on it changes in between.
    written: LocalTime,
    /// It has been drawn as it is, so a scene that stands still would look
    /// the same again.
    drawn: bool,
}

impl<W: World> Show<W> {
    pub fn new(setup: SceneSetup, world: W) -> Self {
        let size = picture_size(setup.size);
        Show {
            setup: SceneSetup { size, ..setup },
            world,
            stage: Stage::default(),
            last_due: None,
            offset: 0,
            front: None,
            written: LocalTime::default(),
            drawn: false,
        }
    }

    /// The size the pictures are drawn at.
    pub fn size(&self) -> (u32, u32) {
        self.setup.size
    }

    /// The clock or calendar of the last picture.
    pub fn front(&self) -> &Front {
        const NONE: &Front = &Front {
            area: Area {
                left: 0,
                top: 0,
                right: 0,
                bottom: 0,
            },
            ops: Vec::new(),
        };
        self.front.as_ref().unwrap_or(NONE)
    }

    pub fn next_picture(&mut self) -> Next {
        let now = self.time_now();
        let local_now = self.world.local(0);
        let due = self.next_due(now, &local_now);
        let ahead_ms = ((due - now) / MS).max(0) as u64;
        // What the picture shows when it is due.
        let at = self.world.local(ahead_ms);
        self.last_due = Some(due);

        let second = LocalTime { millis: 0, ..at };
        if self.front.is_none() || self.written != second {
            let front = self.front_at(&at);
            self.written = second;
            if self.front.as_ref() != Some(&front) {
                self.front = Some(front);
                self.drawn = false;
            }
        }
        if !self.moves() && self.drawn {
            return Next { due, back: None };
        }
        let back = self.stage.draw(
            &self.setup.scene,
            &Moment {
                size: self.setup.size,
                dark: self.setup.dark,
                t: if self.moves() {
                    due as f64 / (1000 * MS) as f64
                } else {
                    STILL_S
                },
                now: &at,
                mouse: self.mouse(),
            },
        );
        self.drawn = true;
        Next {
            due,
            back: Some(back),
        }
    }

    /// A scene always shows the present. Its frames only go on from `t`, so
    /// that the time of whoever plays it never goes back.
    pub fn seek(&mut self, t: i64) {
        self.offset = t - self.world.elapsed();
        self.last_due = None;
        self.front = None;
        self.drawn = false;
    }

    /// Now, in ticks from the start.
    pub fn time_now(&self) -> i64 {
        self.world.elapsed() + self.offset
    }

    fn moves(&self) -> bool {
        self.setup.scene.moves() && !self.setup.reduced_motion
    }

    /// The clock or calendar at a time.
    fn front_at(&self, at: &LocalTime) -> Front {
        let (w, h) = self.setup.size;
        let whole = Area {
            left: 0,
            top: 0,
            right: w as i32,
            bottom: h as i32,
        };
        let work = self.to_picture(self.setup.work);
        let ink = ink(self.setup.scene.light_behind(self.setup.dark));
        let (area, ops) = match self.setup.scene {
            _ if self.setup.bare => return Front::default(),
            Scene::Pond(_) => return Front::default(),
            Scene::Clock(c) => {
                let date = c.date.then(|| self.world.date_text(at));
                let date = date.as_deref();
                match c.face {
                    Face::Digital => {
                        let area = place(work, whole, c.place, c.size, 2.4);
                        let time = self.world.time_text(at, c.hours24, c.seconds);
                        (area, face::digital(area, &time, date, ink))
                    }
                    Face::Analogue => {
                        let area = place(work, whole, c.place, c.size, 1.0);
                        (area, face::analogue(area, hands(at, c.seconds), date, ink))
                    }
                }
            }
            Scene::Calendar(c) => {
                let columns = if c.week_numbers { 8.0 } else { 7.0 };
                let area = place(work, whole, c.place, c.size, columns * 1.35 / 8.4);
                let month = calendar::month(at, self.world.first_day_of_week());
                let ops = face::calendar(
                    area,
                    &self.world.month_title(at),
                    &self.world.weekday_labels(),
                    &month,
                    c.week_numbers,
                    ink,
                );
                (area, ops)
            }
        };
        Front::new(area, whole, ops)
    }

    /// The mouse in the picture, if it is over it.
    fn mouse(&self) -> Option<(f32, f32)> {
        let (x, y) = self.world.cursor();
        let a = self.setup.area;
        let (sx, sy) = self.scale();
        (x >= a.left && x < a.right && y >= a.top && y < a.bottom)
            .then(|| ((x - a.left) as f32 * sx, (y - a.top) as f32 * sy))
    }

    /// The area in the picture's pixels, scaled from the screen's.
    fn to_picture(&self, a: Area) -> Area {
        let (sx, sy) = self.scale();
        Area {
            left: ((a.left - self.setup.area.left) as f32 * sx) as i32,
            top: ((a.top - self.setup.area.top) as f32 * sy) as i32,
            right: ((a.right - self.setup.area.left) as f32 * sx) as i32,
            bottom: ((a.bottom - self.setup.area.top) as f32 * sy) as i32,
        }
    }

    fn scale(&self) -> (f32, f32) {
        let a = self.setup.area;
        (
            self.setup.size.0 as f32 / (a.right - a.left).max(1) as f32,
            self.setup.size.1 as f32 / (a.bottom - a.top).max(1) as f32,
        )
    }

    /// When the next frame is due, in ticks from the start.
    fn next_due(&self, now: i64, local: &LocalTime) -> i64 {
        let Some(last) = self.last_due else {
            return now;
        };
        if self.moves() {
            return (last + MOVING_MS * MS).max(now);
        }
        let unit = unit_for(&self.setup.scene);
        now + (next_redraw_ms(local, unit) as i64).min(CHECK_MS) * MS
    }
}

#[cfg(test)]
mod tests;
