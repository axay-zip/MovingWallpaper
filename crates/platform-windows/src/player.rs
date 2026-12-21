//! The thread of a session: decides what to decode, draw and wait for.

use std::os::windows::io::{AsRawHandle, FromRawHandle, OwnedHandle};
use std::path::PathBuf;
use std::sync::Arc;
use std::sync::atomic::Ordering;
use std::sync::mpsc::Sender;
use std::time::Instant;

use engine::library::{SPEED_MAX, SPEED_MIN};
use engine::pacing::{Pacer, SoundPacer};
use windows::Win32::Foundation::HANDLE;
use windows::Win32::Graphics::Direct3D11::ID3D11Device;
use windows::Win32::System::Memory::{HeapOptimizeResources, HeapSetInformation};
use windows::Win32::System::SystemServices::{
    HEAP_OPTIMIZE_RESOURCES_CURRENT_VERSION, HEAP_OPTIMIZE_RESOURCES_INFORMATION,
};
use windows::Win32::System::Threading::*;

use crate::Surface;
use crate::render::{Placement, create_device, is_lost};
use crate::screen::create_still_device;
use crate::session::{FrameLimiter, Mode, Open, SessionEvent, Shared, Wanted};
use crate::slot::{Draw, Slot};
use crate::sound::Sound;
use crate::source::{
    FILE_MISSING, Failure, Frame, FrameSource, NO_PICTURES, Result, check_size, log_name,
};
use crate::timeline::Timeline;

/// A new surface waits this long at most for the next frame, in 100-nanosecond
/// units. If that is further away, the current one is fetched again for it.
const SOON: i64 = 1_000_000;

/// What is needed to start the thread.
pub(crate) struct Job {
    pub shared: Arc<Shared>,
    pub events: Sender<SessionEvent>,
    pub path: PathBuf,
    pub open: Open,
    /// False keeps the windows hidden, for tests and measuring.
    pub show: bool,
}

/// Plays until the session ends or fails. Everything is freed before the last
/// event is sent.
pub(crate) fn run(job: Job) {
    let (shared, events) = (job.shared.clone(), job.events.clone());
    let result = Player::new(job).and_then(|mut player| player.play());
    let last = match result {
        // A failure while being released interests nobody.
        Err(failure) if shared.end() => SessionEvent::Failed(failure.text),
        _ => {
            let unanswered = shared.lock().unanswered;
            for _ in 0..unanswered {
                let _ = events.send(SessionEvent::Released);
            }
            SessionEvent::Released
        }
    };
    return_freed_memory();
    // Nobody may be listening any more.
    let _ = events.send(last);
}

enum Next {
    End,
    /// Look at everything again.
    Again,
    /// Sleep until something changes, or at most for this time.
    Wait(Option<i64>),
}

/// Fields are dropped from top to bottom: frames before their decoder, and
/// the device last.
struct Player {
    pending: Option<Frame>,
    source: Option<Box<dyn FrameSource>>,
    slots: Vec<Slot>,
    /// Decodes and plays. Takes much memory, so it is gone in `Mode::Keep`.
    device: Option<ID3D11Device>,
    /// Holds the `Still` pictures, and exists only as long as they do.
    keeper: Option<ID3D11Device>,

    /// The sound, at normal speed with a volume. The picture follows its clock.
    sound: Option<Sound>,
    sound_pacer: Option<SoundPacer>,
    /// Opening the sound was tried for these options; it is not tried again
    /// until they change.
    sound_tried: bool,

    job: Job,
    wanted: Wanted,
    timer: OwnedHandle,
    pacer: Pacer,
    limiter: FrameLimiter,
    /// Time of the last picture shown.
    position: i64,
    /// That time is not in the file, see `Timeline`.
    position_made_up: bool,
    timeline: Timeline,
    /// The next frame from the source, once past `skip_until`, is the one at
    /// `position`.
    at_position: bool,
    /// Frames before this are decoded but not shown, after a seek.
    skip_until: i64,
    /// The pending frame has passed the limiter.
    chosen: bool,
    /// How long the newest decoded frame lasts, if the file says so.
    length: Option<i64>,
    /// Frames since the beginning of the file, if decoding started there.
    /// Without those before time zero, which are never shown.
    since_start: Option<u32>,
    /// The file has a single picture, so there is nothing to play.
    still: bool,
    started: bool,
    first_shown: bool,
    /// The graphics device has been replaced once already.
    rebuilt: bool,
}

impl Player {
    fn new(job: Job) -> Result<Self> {
        // A high-resolution timer gives even frames without raising the
        // timer rate of the whole computer.
        let timer = unsafe {
            let flags = CREATE_WAITABLE_TIMER_HIGH_RESOLUTION;
            let handle = CreateWaitableTimerExW(None, None, flags, TIMER_ALL_ACCESS.0)?;
            OwnedHandle::from_raw_handle(handle.0)
        };
        let mut wanted = job.shared.lock().clone();
        // So that the first look counts as a change.
        wanted.version = 0;
        Ok(Player {
            pending: None,
            source: None,
            slots: Vec::new(),
            device: None,
            keeper: None,
            sound: None,
            sound_pacer: None,
            sound_tried: false,
            limiter: FrameLimiter::new(wanted.options.max_fps),
            position: job.shared.position.load(Ordering::Relaxed),
            job,
            wanted,
            timer,
            pacer: Pacer::new(),
            position_made_up: false,
            timeline: Timeline::default(),
            at_position: true,
            skip_until: 0,
            chosen: false,
            length: None,
            since_start: None,
            still: false,
            started: false,
            first_shown: false,
            rebuilt: false,
        })
    }

    fn play(&mut self) -> Result<()> {
        loop {
            match self.step() {
                Ok(Next::End) => return Ok(()),
                Ok(Next::Again) => {}
                Ok(Next::Wait(ticks)) => self.wait(ticks)?,
                Err(failure) => self.recover(failure)?,
            }
        }
    }

    /// Continues after a driver reset, but only once: a video that crashes
    /// the driver would do it again and again.
    fn recover(&mut self, failure: Failure) -> Result<()> {
        let file = log_name(&self.job.path);
        let cause = &failure.cause;
        let lost = is_lost(self.device.as_ref(), cause.as_ref());
        if !self.rebuilt && (lost || is_lost(self.keeper.as_ref(), None)) {
            tracing::warn!(file, ?cause, "graphics device lost, starting again");
            self.rebuilt = true;
            self.pending = None;
            self.source = None;
            for slot in &mut self.slots {
                slot.screen = None;
                slot.still = None;
                slot.drawn = None;
            }
            self.device = None;
            self.keeper = None;
            return Ok(());
        }
        tracing::error!(file, ?cause, "{}", failure.text);
        // Unplugged drives give all kinds of errors.
        let scene = self.job.path.to_string_lossy().starts_with("scene:");
        if cause.is_some() && !scene && !self.job.path.exists() {
            return Err(Failure::new(FILE_MISSING));
        }
        Err(failure)
    }

    fn step(&mut self) -> Result<Next> {
        if !self.follow_wishes() {
            return Ok(Next::End);
        }
        if !self.started {
            // Even without a surface, so that bad files fail early.
            self.open()?;
            self.started = true;
            let _ = self.job.events.send(SessionEvent::Started);
        }
        // One time for all, or a retry that falls due in between is missed.
        let looked_at = now();
        let missing = self.needs_picture(looked_at);
        let playing = self.wanted.mode == Mode::Play && !self.still;
        let keeping = self.wanted.mode == Mode::Keep;
        // These would lose their picture with the device.
        let mut slots = self.slots.iter();
        let dependent = keeping && slots.any(|s| s.is_ready(looked_at) && s.screen.is_some());
        // When the next surface that failed becomes ready again.
        let retries = self.slots.iter().filter_map(|s| s.retry_in(looked_at));
        let retry = retries.filter(|wait| *wait > 0).min();
        let none_left = self.slots.iter().all(Slot::is_given_up);
        if none_left || !playing && !missing && !dependent {
            if keeping && retry.is_none() {
                self.free_decoder();
            }
            return Ok(Next::Wait(retry));
        }
        if self.source.is_none() {
            self.open()?;
        }
        self.follow_sound(playing);
        if !playing {
            self.show_current(if keeping { Draw::Still } else { Draw::Missing })?;
            return Ok(Next::Again);
        }
        if !self.decode()? {
            return Ok(Next::Again);
        }
        let Some(frame) = &self.pending else {
            return Ok(Next::Again);
        };
        let due = self.on_clock(frame.time);
        let heard = self.sound.as_ref().and_then(Sound::clock);
        let present = self.source.as_ref().and_then(|s| s.present());
        let wait = match (present, heard, &self.sound_pacer) {
            // A clock's frames belong to the real time, whatever was missed.
            (Some(present), ..) => (frame.time - present).max(0),
            (_, Some(clock), Some(pacer)) => pacer.wait_for(frame.time, clock),
            // Without a sound device for a moment, the picture keeps its own time.
            _ => self.pacer.wait_for(due, now()),
        };
        if !self.chosen {
            if !self.limiter.show(due) && !missing {
                self.pending = None;
                self.at_position = false;
                return Ok(Next::Again);
            }
            self.chosen = true;
        }
        if missing && self.first_shown && wait > SOON {
            self.show_current(Draw::Missing)?;
            return Ok(Next::Again);
        }
        if wait > 0 {
            return Ok(Next::Wait(Some(retry.map_or(wait, |r| wait.min(r)))));
        }
        if self.pending.as_ref().is_some_and(|f| f.repeat) && !missing && self.first_shown {
            // Nothing changed: what is on the surfaces stays.
            self.pending = None;
            self.chosen = false;
            return Ok(Next::Again);
        }
        self.show_pending(Draw::All)?;
        Ok(Next::Again)
    }

    /// Takes over what the session's owner asked for. False if it has ended.
    fn follow_wishes(&mut self) -> bool {
        let new = {
            let mut wanted = self.job.shared.lock();
            if wanted.ended {
                return false;
            }
            if wanted.version == self.wanted.version {
                return true;
            }
            if wanted.mode != Mode::Keep {
                // Overtaken by `resume`, so there is nothing to free.
                self.report_released(&mut wanted);
            }
            wanted.clone()
        };
        let mut old: Vec<Slot> = std::mem::take(&mut self.slots);
        for surface in &new.surfaces {
            let known = old.iter().position(|s| s.surface.hwnd == surface.hwnd);
            self.slots.push(match known {
                // The display's id can change while its window stays.
                Some(index) => {
                    let mut slot = old.swap_remove(index);
                    slot.surface = surface.clone();
                    slot
                }
                None => Slot::new(surface.clone()),
            });
        }
        if new.list != self.wanted.list {
            self.slots.iter_mut().for_each(Slot::forget_failures);
        }
        if self.wanted.options.hears() != new.options.hears() {
            self.end_sound();
        } else if let Some(sound) = &self.sound {
            sound.set_volume(new.options.volume);
        }
        let (before, after) = (&self.wanted.options, &new.options);
        if before.speed != after.speed || before.max_fps != after.max_fps {
            self.limiter = FrameLimiter::new(after.max_fps);
            self.pacer.reset();
        }
        if new.mode == Mode::Play && self.wanted.mode != Mode::Play {
            self.pacer.reset();
            // What a clock had ready belongs to the time before the pause.
            if let Some(source) = self.source.as_mut().filter(|s| s.present().is_some()) {
                self.pending = None;
                self.chosen = false;
                let _ = source.seek(self.position);
            }
        }
        self.wanted = new;
        true
    }

    fn placement(&self, surface: &Surface) -> Option<Placement> {
        Some(Placement {
            area: surface.area()?,
            fit: self.wanted.options.fit,
            span: self.wanted.options.span,
        })
    }

    /// Whether any surface lacks the current picture and can be drawn to.
    /// Forgets surfaces whose window is gone.
    fn needs_picture(&mut self, now: i64) -> bool {
        let before = self.slots.len();
        self.slots.retain(|s| s.surface.exists());
        if self.slots.len() < before {
            self.job.shared.forget_vanished();
        }
        let mut ready = self.slots.iter().filter(|s| s.is_ready(now));
        ready.any(|s| {
            let placement = self.placement(&s.surface);
            placement.is_some() && s.drawn != placement
        })
    }

    /// Opens the file at the saved position.
    fn open(&mut self) -> Result<()> {
        let device = match &self.device {
            Some(device) => device.clone(),
            None => self.device.insert(create_device()?).clone(),
        };
        let source = (self.job.open)(&self.job.path, &device)?;
        let (width, height) = source.size();
        check_size(width, height).map_err(Failure::new)?;
        self.source = Some(source);
        self.timeline.restart();
        self.since_start = Some(0);
        self.skip_until = 0;
        self.at_position = true;
        if self.position > 0 {
            self.go_to_position()?;
        }
        Ok(())
    }

    /// Makes the frame at the saved position the next one.
    fn go_to_position(&mut self) -> Result<()> {
        self.pending = None;
        self.chosen = false;
        self.at_position = true;
        let Some(source) = &mut self.source else {
            return Ok(());
        };
        if !self.position_made_up && source.seek(self.position).is_ok() {
            self.timeline.restart();
            self.skip_until = self.position;
            self.since_start = None;
            return Ok(());
        }
        self.start_over(self.position)
    }

    /// Goes on from the beginning of the file, and shows nothing before
    /// `skip_until`.
    fn start_over(&mut self, skip_until: i64) -> Result<()> {
        if let Some(source) = &mut self.source {
            source.seek(0)?;
        }
        self.timeline.restart();
        self.skip_until = skip_until;
        self.since_start = Some(0);
        Ok(())
    }

    /// Makes sure a frame is ready. False if the session has ended meanwhile,
    /// or there turns out to be nothing to play.
    fn decode(&mut self) -> Result<bool> {
        let mut ends = 0;
        while self
            .pending
            .as_ref()
            .is_none_or(|f| f.time < self.skip_until)
        {
            // Finding a position can take a second.
            if self.job.shared.lock().ended {
                return Ok(false);
            }
            // Release the old frame first: the decoder has few to spare.
            self.pending = None;
            self.chosen = false;
            let Some(source) = &mut self.source else {
                return Ok(false);
            };
            self.pending = source.next()?;
            if let Some(frame) = &mut self.pending {
                // A video gives no length here. Where its times are unusable,
                // Windows makes one up from the number of frames.
                if source.present().is_none() {
                    frame.time = self.timeline.next(frame.time, frame.length);
                }
                self.length = frame.length;
                if frame.time >= 0 {
                    self.since_start = self.since_start.map(|count| count.saturating_add(1));
                }
            }
            let made_up = self.timeline.is_made_up();
            let arrived = self
                .pending
                .as_ref()
                .is_none_or(|f| f.time >= self.skip_until);
            if self.since_start.is_none() && arrived && made_up {
                // Where the search ended is unknown in a file without usable
                // times. Only counting from its beginning finds the place.
                self.pending = None;
                self.start_over(self.skip_until)?;
                continue;
            }
            let searching = self.skip_until > 0 && !arrived;
            if self.since_start == Some(3) && searching && !made_up && !self.position_made_up {
                // The times are fine, so the position was not found because
                // the file has been replaced by a shorter one.
                self.pending = None;
                self.start_over(0)?;
                continue;
            }
            if self.pending.is_some() {
                continue;
            }
            ends += 1;
            if ends > 1 || self.since_start == Some(0) {
                return Err(Failure::new(NO_PICTURES));
            }
            if self.since_start == Some(1) && self.first_shown && self.skip_until == 0 {
                self.still = true;
                return Ok(false);
            }
            self.start_over(0)?;
            if let Some(length) = self.length {
                self.pacer
                    .newest_lasts(on_clock(length, self.wanted.options.speed));
            }
            self.pacer.next_loop();
            if let (Some(sound), Some(pacer)) = (&self.sound, &mut self.sound_pacer) {
                pacer.set_length(sound.loop_length());
                pacer.next_loop();
            }
        }
        Ok(true)
    }

    /// Starts, holds or resumes the sound with the picture. It starts at the
    /// position of the picture.
    fn follow_sound(&mut self, playing: bool) {
        if !self.wanted.options.hears() {
            return;
        }
        if self.sound.is_none() && !self.sound_tried && playing {
            self.sound_tried = true;
            let volume = self.wanted.options.volume;
            match Sound::open(&self.job.path, self.position, volume) {
                Ok(Some(sound)) => {
                    self.sound_pacer = Some(SoundPacer::new(sound.loop_length()));
                    self.sound = Some(sound);
                }
                Ok(None) => {}
                Err(failure) => tracing::warn!("no sound: {}", failure.text),
            }
        }
        if let Some(sound) = &self.sound {
            if playing {
                sound.resume();
            } else {
                sound.hold();
            }
        }
    }

    fn end_sound(&mut self) {
        self.sound = None;
        self.sound_pacer = None;
        self.sound_tried = false;
    }

    /// Draws the picture at the saved position once more.
    fn show_current(&mut self, how: Draw) -> Result<()> {
        if !self.at_position {
            self.go_to_position()?;
        }
        if !self.decode()? {
            return Ok(());
        }
        self.show_pending(how)?;
        // If it is playing, this picture now starts its time again.
        self.pacer.reset();
        self.pacer.wait_for(self.on_clock(self.position), now());
        Ok(())
    }

    fn show_pending(&mut self, how: Draw) -> Result<()> {
        let Some(frame) = self.pending.take() else {
            return Ok(());
        };
        self.chosen = false;
        let drawn = self.draw(&frame, how)?;
        self.position = frame.time;
        self.position_made_up = self.timeline.is_made_up();
        self.job
            .shared
            .position
            .store(frame.time, Ordering::Relaxed);
        if drawn && !self.first_shown {
            self.first_shown = true;
            let hardware = self.source.as_ref().is_some_and(|s| s.hardware());
            let _ = self.job.events.send(SessionEvent::FirstFrame { hardware });
        }
        // Finding this frame again for the next try could take a second.
        let retry = how != Draw::All && self.slots.iter().any(|s| s.retry_in(0).is_some());
        self.pending = retry.then_some(frame);
        self.at_position = retry;
        Ok(())
    }

    /// Returns whether any surface got the picture. One that cannot be drawn
    /// to is tried again later, and the others go on.
    fn draw(&mut self, frame: &Frame, how: Draw) -> Result<bool> {
        let Some(device) = self.device.clone() else {
            return Ok(false);
        };
        if how == Draw::Still && self.keeper.is_none() {
            self.keeper = Some(create_still_device()?);
        }
        let keeper = self.keeper.clone().filter(|_| how == Draw::Still);
        let mut drawn = false;
        for index in 0..self.slots.len() {
            let Some(placement) = self.placement(&self.slots[index].surface) else {
                // Gone. The next look at the slots removes it.
                continue;
            };
            let slot = &mut self.slots[index];
            // The surface may belong to another session by now.
            let ours = self.job.shared.owns(&slot.surface);
            let missing = slot.drawn != Some(placement);
            if !ours || !slot.is_ready(now()) || !slot.is_due(how, missing) {
                continue;
            }
            #[cfg(test)]
            let ready = self.job.shared.meet_fault(slot.surface.hwnd);
            #[cfg(not(test))]
            let ready = Ok(());
            let result = ready.and_then(|()| match &keeper {
                Some(keeper) => slot.keep(&device, keeper, frame, placement),
                None => slot.draw(&device, frame, placement),
            });
            match result {
                Ok(()) => {
                    drawn = true;
                    #[cfg(test)]
                    if how == Draw::All || missing {
                        let entry = (slot.surface.hwnd, frame.time);
                        self.job.shared.drawn.lock().unwrap().push(entry);
                    }
                    if self.job.show && !slot.shown {
                        self.job.shared.show(&slot.surface);
                        slot.shown = true;
                    }
                }
                // All slots stay, because `recover` draws to them again.
                Err(e) if is_lost(Some(&device), Some(&e)) || is_lost(keeper.as_ref(), None) => {
                    return Err(e.into());
                }
                // A window on its way out exists for a moment longer.
                Err(e) => {
                    tracing::debug!(error = ?e, "cannot draw to a surface, trying again");
                    if !slot.failed(now()) {
                        tracing::warn!(error = ?e, "cannot draw to a surface, leaving it out");
                        let display = slot.surface.display.clone();
                        let _ = self.job.events.send(SessionEvent::SurfaceFailed(display));
                    }
                }
            }
        }
        if self.slots.iter().all(|s| s.still.is_none()) {
            self.keeper = None;
        }
        Ok(drawn)
    }

    /// Frees everything but the `Still` pictures.
    fn free_decoder(&mut self) {
        self.end_sound();
        self.pending = None;
        self.chosen = false;
        self.source = None;
        self.device = None;
        if self.slots.iter().all(|s| s.still.is_none()) {
            self.keeper = None;
        }
        if self.job.shared.lock().unanswered > 0 {
            return_freed_memory();
        }
        let mut wanted = self.job.shared.lock();
        // Otherwise `follow_wishes` answers.
        if wanted.mode == Mode::Keep {
            self.report_released(&mut wanted);
        }
    }

    /// Answers every `release(true)` so far. Under the lock, so that none
    /// slips in between.
    fn report_released(&self, wanted: &mut Wanted) {
        for _ in 0..std::mem::take(&mut wanted.unanswered) {
            let _ = self.job.events.send(SessionEvent::Released);
        }
    }

    fn on_clock(&self, time: i64) -> i64 {
        on_clock(time, self.wanted.options.speed)
    }

    fn wait(&self, ticks: Option<i64>) -> Result<()> {
        let timer = HANDLE(self.timer.as_raw_handle());
        let wake = self.job.shared.wake();
        unsafe {
            let result = match ticks {
                Some(ticks) => {
                    // Negative means "from now".
                    SetWaitableTimer(timer, &-ticks, 0, None, None, false)?;
                    WaitForMultipleObjects(&[wake, timer], false, INFINITE)
                }
                None => WaitForMultipleObjects(&[wake], false, INFINITE),
            };
            if result == windows::Win32::Foundation::WAIT_FAILED {
                return Err(windows::core::Error::from_thread().into());
            }
        }
        Ok(())
    }
}

/// Asks Windows to take back what has been freed. Otherwise the process keeps
/// up to 40 MB of it, left over from the graphics driver.
fn return_freed_memory() {
    let what = HEAP_OPTIMIZE_RESOURCES_INFORMATION {
        Version: HEAP_OPTIMIZE_RESOURCES_CURRENT_VERSION,
        Flags: 0,
    };
    // Only saves memory, so a failure does not matter.
    let _ = unsafe {
        HeapSetInformation(
            None,
            HeapOptimizeResources,
            Some((&raw const what).cast()),
            size_of_val(&what),
        )
    };
}

/// Converts a time in the video to one on the clock.
fn on_clock(time: i64, speed: f32) -> i64 {
    let speed = if speed.is_finite() && speed > 0.0 {
        speed.clamp(SPEED_MIN, SPEED_MAX)
    } else {
        1.0
    };
    (time as f64 / f64::from(speed)) as i64
}

/// Steady clock in 100-nanosecond units.
fn now() -> i64 {
    static START: std::sync::OnceLock<Instant> = std::sync::OnceLock::new();
    (START.get_or_init(Instant::now).elapsed().as_nanos() / 100) as i64
}
