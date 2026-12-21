//! Scenes the app draws itself, handed to a session as frames.
//!
//! A scene draws only when something changed: the clock's second or minute,
//! the day, or the mouse. Each frame carries the time it is due, so the
//! session waits as for a video and stays free to pause or end meanwhile.

pub mod draw;
pub mod world;

use engine::pause::Area;
use engine::scene::calendar::{self, Month};
use engine::scene::clock::{LocalTime, hands, next_redraw_ms, unit_for};
use engine::scene::layout::{Follow, place};
use engine::scene::{Backdrop as SceneBackdrop, Face, Scene};
use windows::Win32::Graphics::Direct3D11::*;
use windows::Win32::Graphics::Dxgi::Common::{DXGI_FORMAT_B8G8R8A8_UNORM, DXGI_SAMPLE_DESC};

use crate::source::{Colours, Frame, FrameSource, Look, Result, Turn};
use draw::{Backdrop, Content, Painter, Picture};
pub use world::{RealWorld, World};

/// 100-nanosecond ticks per millisecond.
const MS: i64 = 10_000;
/// Frames while the mouse moves the hills.
const MOVING_MS: i64 = 33;
/// How often a settled mouse scene looks whether the mouse moved.
const LOOK_MS: i64 = 250;
/// How often any other scene looks at the clock, though it may change only
/// once a day: the computer can sleep, or its time can be set.
const CHECK_MS: i64 = 1000;
/// Largest side a scene is drawn at.
const MAX_SIDE: u32 = 3840;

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
    /// Windows is in dark mode.
    pub dark: bool,
    /// Windows' animation effects are off: nothing follows the mouse.
    pub reduced_motion: bool,
    /// Without the clock or calendar: a still would soon show a wrong time.
    pub bare: bool,
}

/// What was last drawn, to tell whether a new frame would look the same.
#[derive(Debug, Clone, PartialEq)]
struct Drawn {
    texts: Vec<String>,
    hands: Option<(i32, i32, Option<i32>)>,
    offset: (i32, i32),
    light: Option<(i32, i32)>,
}

pub struct SceneSource<W: World> {
    device: ID3D11Device,
    painter: Painter,
    targets: [ID3D11Texture2D; 2],
    which: usize,
    setup: SceneSetup,
    world: W,
    follow: Follow,
    /// When the last frame was due, in ticks from the start.
    last_due: Option<i64>,
    /// Added to the world's time to give the frames' time, see `seek`.
    offset: i64,
    drawn: Option<Drawn>,
}

fn target(device: &ID3D11Device, size: (u32, u32)) -> Result<ID3D11Texture2D> {
    let desc = D3D11_TEXTURE2D_DESC {
        Width: size.0,
        Height: size.1,
        MipLevels: 1,
        ArraySize: 1,
        Format: DXGI_FORMAT_B8G8R8A8_UNORM,
        SampleDesc: DXGI_SAMPLE_DESC {
            Count: 1,
            Quality: 0,
        },
        Usage: D3D11_USAGE_DEFAULT,
        BindFlags: (D3D11_BIND_RENDER_TARGET.0 | D3D11_BIND_SHADER_RESOURCE.0) as u32,
        CPUAccessFlags: 0,
        MiscFlags: 0,
    };
    let mut texture = None;
    unsafe { device.CreateTexture2D(&desc, None, Some(&mut texture)) }?;
    texture.ok_or_else(|| windows::core::Error::from_thread().into())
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

impl<W: World> SceneSource<W> {
    pub fn new(device: &ID3D11Device, setup: SceneSetup, world: W) -> Result<Self> {
        let size = picture_size(setup.size);
        let setup = SceneSetup { size, ..setup };
        Ok(SceneSource {
            device: device.clone(),
            painter: Painter::new(device)?,
            targets: [target(device, size)?, target(device, size)?],
            which: 0,
            setup,
            world,
            follow: Follow::default(),
            last_due: None,
            offset: 0,
            drawn: None,
        })
    }

    /// Whether this scene follows the mouse at all.
    fn uses_mouse(&self) -> bool {
        match self.setup.scene {
            Scene::Hills(h) => !self.setup.reduced_motion && (h.follow_mouse || h.light),
            _ => false,
        }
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
        if self.uses_mouse() {
            return if self.follow.settled() {
                now + LOOK_MS * MS
            } else {
                (last + MOVING_MS * MS).max(now)
            };
        }
        let unit = unit_for(&self.setup.scene);
        now + (next_redraw_ms(local, unit) as i64).min(CHECK_MS) * MS
    }

    fn time_now(&self) -> i64 {
        self.world.elapsed() + self.offset
    }

    fn backdrop(&self, b: SceneBackdrop) -> Backdrop {
        match b {
            SceneBackdrop::Hills => Backdrop::Hills { offset: (0.0, 0.0) },
            SceneBackdrop::Colour { color } => Backdrop::Colour(color),
        }
    }
}

impl<W: World> FrameSource for SceneSource<W> {
    fn size(&self) -> (u32, u32) {
        self.setup.size
    }

    fn next(&mut self) -> Result<Option<Frame>> {
        let now = self.time_now();
        let local_now = self.world.local(0);
        let due = self.next_due(now, &local_now);
        let ahead_ms = ((due - now) / MS).max(0) as u64;
        // What the picture shows when it is due.
        let at = self.world.local(ahead_ms);
        let step_ms = self
            .last_due
            .map_or(0, |last| ((due - last) / MS).clamp(0, 1000) as u32);
        self.last_due = Some(due);

        let size = self.setup.size;
        let main = self.to_picture(self.setup.work);
        let work = Area {
            left: main.left,
            top: main.top,
            right: main.right,
            bottom: main.bottom,
        };
        let whole = Area {
            left: 0,
            top: 0,
            right: size.0 as i32,
            bottom: size.1 as i32,
        };
        let mut texts: Vec<String> = Vec::new();
        let mut hand_key = None;
        let month: Month;
        let labels: [String; 7];
        let (backdrop, content, light) = match self.setup.scene {
            Scene::Clock(c) => {
                texts.push(self.world.time_text(&at, c.hours24, c.seconds));
                if c.date {
                    texts.push(self.world.date_text(&at));
                }
                let date = texts.get(1).map(String::as_str);
                let content = match c.face {
                    Face::Digital => Content::Digital {
                        place: place(work, whole, c.place, c.size, 2.4),
                        time: &texts[0],
                        date,
                    },
                    Face::Analogue => {
                        let h = hands(&at, c.seconds);
                        hand_key = Some((
                            (h.hour * 10.0) as i32,
                            (h.minute * 10.0) as i32,
                            h.second.map(|s| s as i32),
                        ));
                        Content::Analogue {
                            place: place(work, whole, c.place, c.size, 1.0),
                            hands: h,
                            date,
                        }
                    }
                };
                (self.backdrop(c.backdrop), content, None)
            }
            Scene::Calendar(c) => {
                month = calendar::month(&at, self.world.first_day_of_week());
                labels = self.world.weekday_labels();
                texts.push(self.world.month_title(&at));
                texts.push(format!("{}-{}-{}", at.year, at.month, at.day));
                let columns = if c.week_numbers { 8.0 } else { 7.0 };
                let aspect = columns * 1.35 / 8.4;
                let content = Content::Calendar {
                    place: place(work, whole, c.place, c.size, aspect),
                    title: &texts[0],
                    labels: &labels,
                    month: &month,
                    week_numbers: c.week_numbers,
                };
                (self.backdrop(c.backdrop), content, None)
            }
            Scene::Hills(h) => {
                let mouse = !self.setup.reduced_motion;
                let cursor = self.world.cursor();
                let offset = if mouse && h.follow_mouse {
                    self.follow.update(cursor, self.setup.area, step_ms)
                } else {
                    (0.0, 0.0)
                };
                let a = self.setup.area;
                let inside = cursor.0 >= a.left
                    && cursor.0 < a.right
                    && cursor.1 >= a.top
                    && cursor.1 < a.bottom;
                let (sx, sy) = self.scale();
                let light = (mouse && h.light && inside).then(|| {
                    (
                        (cursor.0 - a.left) as f32 * sx,
                        (cursor.1 - a.top) as f32 * sy,
                    )
                });
                (Backdrop::Hills { offset }, Content::Nothing, light)
            }
        };
        let (content, light) = if self.setup.bare {
            texts.clear();
            hand_key = None;
            (Content::Nothing, None)
        } else {
            (content, light)
        };
        let (offset, dark) = match backdrop {
            Backdrop::Hills { offset } => (offset, self.setup.dark),
            Backdrop::Colour(_) => ((0.0, 0.0), self.setup.dark),
        };
        let key = Drawn {
            texts: texts.clone(),
            hands: hand_key,
            offset: ((offset.0 * 1000.0) as i32, (offset.1 * 1000.0) as i32),
            light: light.map(|(x, y)| (x as i32, y as i32)),
        };
        let look = Look {
            visible: whole,
            turn: Turn::None,
            colours: Colours::Rgb,
        };
        if self.drawn.as_ref() == Some(&key) {
            let mut frame = Frame::new(self.targets[self.which].clone(), due, None, look);
            frame.repeat = true;
            return Ok(Some(frame));
        }
        self.which = 1 - self.which;
        let texture = self.targets[self.which].clone();
        self.painter.draw(
            &texture,
            &Picture {
                dark,
                backdrop,
                content,
                light,
            },
        )?;
        self.drawn = Some(key);
        Ok(Some(Frame::new(texture, due, None, look)))
    }

    /// A scene always shows the present. Its frames only go on from `t`, so
    /// that the session's time never goes back.
    fn seek(&mut self, t: i64) -> Result<()> {
        self.offset = t - self.world.elapsed();
        self.last_due = None;
        self.drawn = None;
        Ok(())
    }

    fn present(&self) -> Option<i64> {
        Some(self.time_now())
    }

    fn hardware(&self) -> bool {
        true
    }
}

impl<W: World> Drop for SceneSource<W> {
    fn drop(&mut self) {
        let _ = &self.device;
    }
}

#[cfg(test)]
mod tests;
