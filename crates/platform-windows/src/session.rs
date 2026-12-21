//! Plays one file on any number of surfaces, on a thread of its own.
//!
//! Nothing here waits for that thread, and it never waits for the thread of a
//! window. So a session can be used from the window thread.

use std::os::windows::io::{AsRawHandle, FromRawHandle, OwnedHandle};
use std::path::Path;
use std::sync::atomic::{AtomicI64, Ordering};
use std::sync::mpsc::Sender;
use std::sync::{Arc, Mutex, MutexGuard, PoisonError};

use engine::Fit;
use engine::pause::Area;
use windows::Win32::Foundation::HANDLE;
use windows::Win32::Graphics::Direct3D11::ID3D11Device;
use windows::Win32::System::Threading::{CreateEventW, SetEvent};
use windows::Win32::UI::WindowsAndMessaging::{SW_HIDE, SW_SHOWNA, ShowWindowAsync};

use crate::Surface;
use crate::gif::{Gif, is_gif};
use crate::player::{Job, run};
use crate::source::{FrameSource, Result};
use crate::video::Video;

#[derive(Debug, Clone, Copy, PartialEq)]
pub struct SessionOptions {
    /// Shows at most this many frames per second.
    pub max_fps: Option<f32>,
    /// 1.0 is the normal speed.
    pub speed: f32,
    pub fit: Fit,
    /// The area, in screen pixels, that one picture is spread over. Each
    /// surface then draws its own part. `None` gives each the whole picture.
    pub span: Option<Area>,
    /// From 0 (silent, no sound is opened) to 1. Heard only at normal speed.
    pub volume: f32,
}

impl SessionOptions {
    /// Whether the sound is played: a volume above 0, at normal speed. At
    /// other speeds it would sound wrong, so it is left out.
    pub fn hears(&self) -> bool {
        self.volume > 0.0 && self.volume.is_finite() && self.speed == 1.0
    }
}

#[derive(Debug, Clone, PartialEq)]
pub enum SessionEvent {
    /// The file is open. Comes once.
    Started,
    /// The first picture is on a surface. Comes once. `hardware`: the graphics
    /// card decodes the video.
    FirstFrame { hardware: bool },
    /// A surface, named by its display id, cannot be drawn to although its
    /// window exists, even after several tries. The others go on. It is left
    /// alone until the next `set_surfaces`.
    SurfaceFailed(String),
    /// Playback has ended for good and the windows are hidden. The text is a
    /// plain sentence for the person using the app. Nothing comes after it.
    Failed(String),
    /// The memory that `release` was asked to free is free. Comes once for
    /// every call, unless `Failed` comes first. A call overtaken by `resume`
    /// is answered as well, although the memory is in use again. After a full
    /// release nothing comes after it.
    Released,
}

#[derive(Debug, Clone, Copy, PartialEq)]
pub(crate) enum Mode {
    Play,
    /// The last picture stays and the decoder waits.
    Hold,
    /// The last picture stays without the decoder and its graphics device.
    Keep,
}

/// What the session should be doing.
#[derive(Debug, Clone)]
pub(crate) struct Wanted {
    pub surfaces: Vec<Surface>,
    pub options: SessionOptions,
    pub mode: Mode,
    pub ended: bool,
    /// Calls of `release(true)` that have not been answered yet.
    pub unanswered: u32,
    /// Grows with every call of `set_surfaces`.
    pub list: u64,
    /// Grows with every change.
    pub version: u64,
}

/// Seen by both the session's owner and its thread.
pub(crate) struct Shared {
    wanted: Mutex<Wanted>,
    /// Time of the last picture shown.
    pub position: AtomicI64,
    /// Wakes the thread after a change.
    wake: Option<OwnedHandle>,
    /// Every picture drawn, as window and time.
    #[cfg(test)]
    pub drawn: Mutex<Vec<(isize, i64)>>,
    /// Errors that drawing is to meet with.
    #[cfg(test)]
    pub faults: Mutex<Vec<Fault>>,
}

#[cfg(test)]
pub(crate) struct Fault {
    pub window: isize,
    pub error: windows::core::HRESULT,
    /// How often it still happens, and how often it has happened.
    pub left: u32,
    pub met: u32,
}

#[cfg(test)]
impl Shared {
    pub fn meet_fault(&self, window: isize) -> windows::core::Result<()> {
        let mut faults = self.faults.lock().unwrap();
        match faults.iter_mut().find(|f| f.window == window && f.left > 0) {
            Some(fault) => {
                fault.left -= 1;
                fault.met += 1;
                Err(windows::core::Error::from_hresult(fault.error))
            }
            None => Ok(()),
        }
    }
}

impl Shared {
    pub fn lock(&self) -> MutexGuard<'_, Wanted> {
        self.wanted.lock().unwrap_or_else(PoisonError::into_inner)
    }

    /// Signalled after every change. An event that could not be created gives
    /// an invalid handle, and waiting for that fails.
    pub fn wake(&self) -> HANDLE {
        let wake = self.wake.as_ref();
        wake.map_or(HANDLE::default(), |w| HANDLE(w.as_raw_handle()))
    }

    /// Applies a change and tells the thread. False if the session has ended.
    fn change(&self, change: impl FnOnce(&mut Wanted)) -> bool {
        let mut wanted = self.lock();
        if wanted.ended {
            return false;
        }
        change(&mut wanted);
        wanted.version += 1;
        drop(wanted);
        let _ = unsafe { SetEvent(self.wake()) };
        true
    }

    /// Ends the session and hides its windows. False if it had ended already.
    ///
    /// The windows are hidden here and not by the thread, which may be busy:
    /// it could otherwise hide a window that a newer session has just shown.
    pub fn end(&self) -> bool {
        self.change(|wanted| {
            wanted.ended = true;
            for surface in wanted.surfaces.iter().filter(|s| s.exists()) {
                // Does not wait for the window's thread.
                let _ = unsafe { ShowWindowAsync(surface.window(), SW_HIDE) };
            }
        })
    }

    /// Whether the surface is still this session's to draw on.
    pub fn owns(&self, surface: &Surface) -> bool {
        let wanted = self.lock();
        !wanted.ended && wanted.surfaces.contains(surface)
    }

    /// Forgets surfaces whose windows are gone, as their numbers may come to
    /// belong to others.
    pub fn forget_vanished(&self) {
        self.lock().surfaces.retain(Surface::exists);
    }

    /// Shows the window without activating it, unless it was taken away.
    pub fn show(&self, surface: &Surface) {
        let wanted = self.lock();
        if !wanted.ended && wanted.surfaces.contains(surface) && surface.exists() {
            // Does not wait for the window's thread.
            let _ = unsafe { ShowWindowAsync(surface.window(), SW_SHOWNA) };
        }
    }
}

pub(crate) type Open = Box<dyn FnMut(&Path, &ID3D11Device) -> Result<Box<dyn FrameSource>> + Send>;

/// GIFs are told by their first bytes, whatever the file is called.
pub(crate) fn open_file(path: &Path, device: &ID3D11Device) -> Result<Box<dyn FrameSource>> {
    if is_gif(path) {
        return Ok(Box::new(Gif::open(path, device)?));
    }
    Ok(Box::new(Video::open(path, device)?))
}

/// One file, decoded once and drawn to any number of surfaces.
/// Dropping it frees everything, as `release(false)` does.
pub struct Session {
    shared: Arc<Shared>,
}

impl Session {
    pub fn start(
        path: &Path,
        surfaces: Vec<Surface>,
        o: SessionOptions,
        at: i64,
        events: Sender<SessionEvent>,
    ) -> Session {
        Self::start_with(Box::new(open_file), path, surfaces, o, at, events, true)
    }

    /// Plays a scene the app draws itself. Its "path" only names it in logs.
    pub fn start_scene(
        setup: crate::scene::SceneSetup,
        surfaces: Vec<Surface>,
        o: SessionOptions,
        events: Sender<SessionEvent>,
    ) -> Session {
        let name = format!("scene:{}", setup.scene.word());
        let open: Open = Box::new(move |_, device| {
            let world = crate::scene::RealWorld::default();
            Ok(Box::new(crate::scene::SceneSource::new(
                device, setup, world,
            )?))
        });
        Self::start_with(open, Path::new(&name), surfaces, o, 0, events, true)
    }

    /// Like `start`, but never shows the windows. Only for tests and measuring.
    #[doc(hidden)]
    pub fn start_hidden(
        path: &Path,
        surfaces: Vec<Surface>,
        o: SessionOptions,
        at: i64,
        events: Sender<SessionEvent>,
    ) -> Session {
        Self::start_with(Box::new(open_file), path, surfaces, o, at, events, false)
    }

    fn start_with(
        open: Open,
        path: &Path,
        surfaces: Vec<Surface>,
        options: SessionOptions,
        at: i64,
        events: Sender<SessionEvent>,
        show: bool,
    ) -> Session {
        let wanted = Wanted {
            surfaces,
            options,
            mode: Mode::Play,
            ended: false,
            unanswered: 0,
            list: 0,
            version: 1,
        };
        let wake = unsafe { CreateEventW(None, false, false, None) };
        let shared = Arc::new(Shared {
            wanted: Mutex::new(wanted),
            position: AtomicI64::new(at.max(0)),
            // SAFETY: the new handle has no other owner.
            wake: wake
                .ok()
                .map(|h| unsafe { OwnedHandle::from_raw_handle(h.0) }),
            #[cfg(test)]
            drawn: Mutex::new(Vec::new()),
            #[cfg(test)]
            faults: Mutex::new(Vec::new()),
        });
        let job = Job {
            shared: shared.clone(),
            events: events.clone(),
            path: path.to_owned(),
            open,
            show,
        };
        let thread = std::thread::Builder::new().name("session".into());
        if let Err(e) = thread.spawn(move || run(job)) {
            tracing::error!(error = %e, "cannot start a thread");
            shared.end();
            let _ = events.send(SessionEvent::Failed(
                "This video could not be played".into(),
            ));
        }
        Session { shared }
    }

    /// Draws to these surfaces from now on. Call it after every change of the
    /// displays, even with the same list: while held, a surface that moved or
    /// changed size is only drawn again after this.
    ///
    /// A surface left out keeps its last picture and stays visible. Hide it if
    /// nothing else is going to draw there.
    pub fn set_surfaces(&self, s: Vec<Surface>) {
        self.shared.change(|wanted| {
            wanted.surfaces = s;
            wanted.list += 1;
        });
    }

    pub fn set_options(&self, o: SessionOptions) {
        self.shared.change(|wanted| wanted.options = o);
    }

    /// Stops at the picture on screen, ready to go on at once. If there is
    /// none yet, the first one still appears. Does nothing after
    /// `release(true)`, which already stopped it.
    pub fn hold(&self) {
        self.shared.change(|wanted| {
            if wanted.mode == Mode::Play {
                wanted.mode = Mode::Hold;
            }
        });
    }

    /// Goes on after `hold` or `release(true)`. After the latter the file is
    /// opened again, which can take a second, and the last picture stays up
    /// meanwhile.
    pub fn resume(&self) {
        self.shared.change(|wanted| wanted.mode = Mode::Play);
    }

    /// Frees the decoder and its frames, and returns the position for `start`.
    ///
    /// With `keep_last_frame` the last picture stays and `resume` continues.
    /// The file is needed for a moment to make the copy that stays.
    /// Without it everything is freed, the windows are hidden, and the session
    /// is over. Both return at once. `SessionEvent::Released` tells when the
    /// memory is free.
    pub fn release(&mut self, keep_last_frame: bool) -> i64 {
        if keep_last_frame {
            self.shared.change(|wanted| {
                wanted.mode = Mode::Keep;
                wanted.unanswered += 1;
            });
        } else {
            self.shared.end();
        }
        self.shared.position.load(Ordering::Relaxed)
    }
}

impl Drop for Session {
    fn drop(&mut self) {
        self.release(false);
    }
}

/// Two frames a little closer than the limit still count as far enough apart,
/// because files round their times. In 100-nanosecond units.
const ROUNDING: i64 = 20_000;

/// Chooses the frames to show so that there are at most `max_fps` per second.
#[derive(Debug, Clone, PartialEq)]
pub struct FrameLimiter {
    /// Time between frames, or `None` to show all.
    interval: Option<f64>,
    /// When the next frame may be shown.
    due: f64,
    last: Option<i64>,
}

impl FrameLimiter {
    /// A limit that is not above zero counts as none.
    pub fn new(max_fps: Option<f32>) -> Self {
        let fps = max_fps.filter(|fps| *fps > 0.0);
        FrameLimiter {
            interval: fps.map(|fps| 10_000_000.0 / f64::from(fps)),
            due: 0.0,
            last: None,
        }
    }

    /// Whether to show the frame that is due at `time`, in 100-nanosecond
    /// units. Ask once per frame.
    pub fn show(&mut self, time: i64) -> bool {
        let Some(interval) = self.interval else {
            return true;
        };
        // Time going back means the video has looped.
        let fresh = self.last.is_none_or(|last| time < last);
        self.last = Some(time);
        let time = time as f64;
        if !fresh && time + (ROUNDING as f64) < self.due {
            return false;
        }
        // Counting from when it was due keeps the average right. A slow video
        // must not save up for a burst later.
        self.due = if fresh {
            time + interval
        } else {
            (self.due + interval).max(time)
        };
        true
    }
}

#[cfg(test)]
mod tests;
