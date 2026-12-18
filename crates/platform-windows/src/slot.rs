//! One surface of a session and the picture on it.

use windows::Win32::Graphics::Direct3D11::ID3D11Device;
use windows::core::Result;

use crate::Surface;
use crate::render::{Placement, size_of};
use crate::screen::{Screen, Still};
use crate::source::Frame;

/// Drawing to a surface is tried this often in a row.
const TRIES: u32 = 10;
/// Time between two tries, in 100-nanosecond units. Together they bridge about
/// two seconds. A change of the displays can take that long.
const PAUSE: i64 = 2_000_000;

/// One surface and what is on it.
pub(crate) struct Slot {
    pub surface: Surface,
    /// The playing picture, on the device that decodes.
    pub screen: Option<Screen>,
    /// The last picture without that device, for `Mode::Keep`. When playing
    /// goes on, it stays until the first new picture is presented.
    pub still: Option<Still>,
    /// Where and how the picture on it was drawn. If that is out of date, the
    /// surface needs the picture again.
    pub drawn: Option<Placement>,
    pub shown: bool,
    /// How often in a row drawing has failed, and when to try again.
    failures: u32,
    again_at: i64,
}

/// Which surfaces get a frame, and how.
#[derive(Clone, Copy, PartialEq)]
pub(crate) enum Draw {
    All,
    /// Those that lack the current picture.
    Missing,
    /// Those that lack it or still need the decoding device for it. They get
    /// one that does without.
    Still,
}

impl Slot {
    pub fn new(surface: Surface) -> Self {
        Slot {
            surface,
            screen: None,
            still: None,
            drawn: None,
            shown: false,
            failures: 0,
            again_at: 0,
        }
    }

    /// Notes that drawing failed at the time `now`. False if that was the last
    /// try. The surface is then left alone and holds no memory.
    pub fn failed(&mut self, now: i64) -> bool {
        self.failures += 1;
        self.again_at = now + PAUSE;
        self.drawn = None;
        if self.is_given_up() {
            self.screen = None;
            self.still = None;
        }
        !self.is_given_up()
    }

    pub fn is_given_up(&self) -> bool {
        self.failures >= TRIES
    }

    /// How long to wait before the next try, if drawing has failed and is to
    /// be tried again.
    pub fn retry_in(&self, now: i64) -> Option<i64> {
        (self.failures > 0 && !self.is_given_up()).then(|| (self.again_at - now).max(0))
    }

    /// Whether it can be drawn to now.
    pub fn is_ready(&self, now: i64) -> bool {
        !self.is_given_up() && self.retry_in(now).is_none_or(|wait| wait == 0)
    }

    pub fn forget_failures(&mut self) {
        self.failures = 0;
    }

    /// `missing`: the surface lacks the current picture.
    pub fn is_due(&self, how: Draw, missing: bool) -> bool {
        match how {
            Draw::All => true,
            Draw::Missing => missing,
            Draw::Still => missing || self.screen.is_some(),
        }
    }

    pub fn draw(
        &mut self,
        device: &ID3D11Device,
        frame: &Frame,
        placement: Placement,
    ) -> Result<()> {
        let size = size_of(placement.area);
        // A second failure in a row may be the fault of the swap chain.
        if self.failures > 1 || self.screen.as_ref().is_some_and(|s| !s.fits(size)) {
            self.screen = None;
        }
        let screen = match &mut self.screen {
            Some(screen) => screen,
            none => none.insert(Screen::new(device, self.surface.window(), size)?),
        };
        screen.draw(device, frame, &placement)?;
        self.still = None;
        self.drawn = Some(placement);
        self.forget_failures();
        Ok(())
    }

    /// Like `draw`, with a picture that outlives the decoding device.
    pub fn keep(
        &mut self,
        device: &ID3D11Device,
        keeper: &ID3D11Device,
        frame: &Frame,
        placement: Placement,
    ) -> Result<()> {
        // Presents before the old picture goes.
        let window = self.surface.window();
        self.still = Some(Still::new(device, keeper, window, frame, &placement)?);
        self.screen = None;
        self.drawn = Some(placement);
        self.forget_failures();
        Ok(())
    }
}
