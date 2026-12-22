//! Scenes the app draws itself, handed to a session as frames.
//!
//! A moving scene gives a frame about 30 times a second. One on a plain colour
//! draws only when its clock or day changes. Each frame carries the time it is
//! due, so the session waits as for a video and stays free to pause or end.

pub mod draw;
pub mod world;

use engine::pause::Area;
use engine::scene::calendar;
use engine::scene::clock::{LocalTime, hands, next_redraw_ms, unit_for};
use engine::scene::face::{self, ink};
use engine::scene::layout::place;
use engine::scene::{Face, Moment, Scene, Stage};
use windows::Win32::Graphics::Direct3D11::*;
use windows::Win32::Graphics::Dxgi::Common::{DXGI_FORMAT_B8G8R8A8_UNORM, DXGI_SAMPLE_DESC};

use crate::source::{Colours, Frame, FrameSource, Look, Result, Turn};
use draw::{Front, Painter};
pub use world::{RealWorld, World};

/// 100-nanosecond ticks per millisecond.
const MS: i64 = 10_000;
/// From one frame of a moving scene to the next.
const MOVING_MS: i64 = 33;
/// How often a scene that stands still looks at the clock, though it may change only
/// once a day: the computer can sleep, or its time can be set.
const CHECK_MS: i64 = 1000;
/// The moment, in seconds, a scene shows that stands still. At its very start
/// the lanterns are not lit yet.
const STILL_S: f64 = 20.0;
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
    /// Windows' animation effects are off: the picture stands still.
    pub reduced_motion: bool,
    /// Without the clock or calendar: a still would soon show a wrong time.
    pub bare: bool,
}

pub struct SceneSource<W: World> {
    device: ID3D11Device,
    painter: Painter,
    targets: [ID3D11Texture2D; 2],
    which: usize,
    setup: SceneSetup,
    world: W,
    stage: Stage,
    /// When the last frame was due, in ticks from the start.
    last_due: Option<i64>,
    /// Added to the world's time to give the frames' time, see `seek`.
    offset: i64,
    /// The clock or calendar last drawn, to tell whether a scene that stands
    /// still would look the same.
    drawn: Option<Front>,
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
            stage: Stage::default(),
            last_due: None,
            offset: 0,
            drawn: None,
        })
    }

    fn moves(&self) -> bool {
        self.setup.scene.moves() && !self.setup.reduced_motion
    }

    /// The clock or calendar at a time.
    fn front(&self, at: &LocalTime) -> Front {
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

    fn time_now(&self) -> i64 {
        self.world.elapsed() + self.offset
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
        self.last_due = Some(due);

        let front = self.front(&at);
        let look = Look {
            visible: Area {
                left: 0,
                top: 0,
                right: self.setup.size.0 as i32,
                bottom: self.setup.size.1 as i32,
            },
            turn: Turn::None,
            colours: Colours::Rgb,
        };
        if !self.moves() && self.drawn.as_ref() == Some(&front) {
            let mut frame = Frame::new(self.targets[self.which].clone(), due, None, look);
            frame.repeat = true;
            return Ok(Some(frame));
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
        self.which = 1 - self.which;
        let texture = self.targets[self.which].clone();
        self.painter.draw(&texture, &back, &front)?;
        self.drawn = Some(front);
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
