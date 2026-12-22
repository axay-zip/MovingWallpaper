use std::sync::mpsc::{Receiver, RecvTimeoutError, channel};
use std::time::{Duration, Instant};

use windows::Win32::Foundation::E_FAIL;
use windows::Win32::Graphics::Direct3D::ID3DDestructionNotifier;
use windows::Win32::Graphics::Dxgi::DXGI_ERROR_DEVICE_REMOVED;
use windows::core::{Error, HRESULT, Interface};

use super::*;
use crate::screen::history;
use crate::source::{Colours, Failure, Frame, Look, NO_PICTURES, Turn};
use crate::test_support::*;
use crate::timeline::SHORTEST;
use crate::video::MediaRuntime;

mod trouble;

const LONG: Duration = Duration::from_secs(10);
const MS: i64 = 10_000;

fn options() -> SessionOptions {
    SessionOptions {
        volume: 0.0,
        max_fps: None,
        speed: 1.0,
        fit: Fit::Fill,
        span: None,
    }
}

/// How many of `count` frames the limiter shows.
fn count_shown(fps: i64, limit: f32, count: i64) -> usize {
    let mut limiter = FrameLimiter::new(Some(limit));
    (0..count)
        .filter(|i| limiter.show(i * 10_000_000 / fps))
        .count()
}

#[test]
fn limiter_60_to_30_shows_half() {
    assert_eq!(count_shown(60, 30.0, 600), 300);
}

#[test]
fn limiter_25_at_30_shows_all() {
    assert_eq!(count_shown(25, 30.0, 500), 500);
}

#[test]
fn limiter_30_to_24_shows_24_per_second() {
    assert_eq!(count_shown(30, 24.0, 300), 240);
}

#[test]
fn limiter_allows_for_rounded_times() {
    // Many files store whole milliseconds.
    let mut limiter = FrameLimiter::new(Some(30.0));
    let count = (0..600)
        .filter(|i| limiter.show(i * 1000 / 60 * MS))
        .count();
    assert_eq!(count, 300);
}

#[test]
fn limiter_without_a_sensible_limit_shows_all() {
    for limit in [None, Some(0.0), Some(-5.0), Some(f32::NAN)] {
        let mut limiter = FrameLimiter::new(limit);
        assert!((0..50).all(|i| limiter.show(i)), "{limit:?}");
    }
}

#[test]
fn limiter_shows_the_first_frame_of_each_loop() {
    let mut limiter = FrameLimiter::new(Some(10.0));
    for _ in 0..3 {
        assert!(limiter.show(0));
        assert!(!limiter.show(50 * MS));
        assert!(limiter.show(100 * MS));
    }
}

/// What happened to the made-up sources of one session.
#[derive(Default)]
struct Log {
    opened: u32,
    closed: u32,
    decoded: u32,
    /// Graphics devices made for decoding that still exist.
    devices: Arc<AtomicI64>,
}

/// Counts a device until Windows really destroys it, which is when the last
/// reference is gone, whoever held it.
fn count_device(device: &ID3D11Device, count: &Arc<AtomicI64>) {
    unsafe extern "system" fn destroyed(count: *mut core::ffi::c_void) {
        // SAFETY: the pointer comes from `into_raw` below and is used once.
        let count = unsafe { Arc::from_raw(count.cast::<AtomicI64>().cast_const()) };
        count.fetch_sub(1, Ordering::SeqCst);
    }
    count.fetch_add(1, Ordering::SeqCst);
    let data = Arc::into_raw(count.clone()).cast();
    let notifier: ID3DDestructionNotifier = device.cast().unwrap();
    unsafe { notifier.RegisterDestructionCallback(Some(destroyed), data) }.unwrap();
}

/// Differs from frame to frame and from place to place.
fn picture(frame: i64) -> Vec<[u8; 4]> {
    (0..256)
        .map(|i| {
            [
                (frame * 40 % 256) as u8,
                (i % 16 * 16) as u8,
                (i / 16 * 16) as u8,
                255,
            ]
        })
        .collect()
}

struct Fake {
    device: ID3D11Device,
    log: Arc<Mutex<Log>>,
    frames: i64,
    spacing: i64,
    next: i64,
    fail_at: Option<(i64, Error)>,
    lengths: Vec<i64>,
    early: i64,
    repeats: Vec<i64>,
}

impl FrameSource for Fake {
    fn size(&self) -> (u32, u32) {
        (16, 16)
    }

    fn next(&mut self) -> Result<Option<Frame>> {
        if let Some((frame, error)) = &self.fail_at
            && *frame == self.next
        {
            return Err(Failure::from(error.clone()));
        }
        if self.next == self.frames {
            return Ok(None);
        }
        self.log.lock().unwrap().decoded += 1;
        let look = Look {
            visible: area(0, 0, 16, 16),
            turn: Turn::None,
            colours: Colours::Rgb,
        };
        let texture = bgra_texture(&self.device, (16, 16), &picture(self.next));
        let (mut time, mut length) = ((self.next - self.early) * self.spacing, None);
        if let Some(own) = self.lengths.get(self.next as usize) {
            time = self.lengths[..self.next as usize].iter().sum();
            length = Some(*own);
        }
        let mut frame = Frame::new(texture, time, length, look);
        frame.repeat = self.repeats.contains(&self.next);
        self.next += 1;
        Ok(Some(frame))
    }

    /// Like a video, goes back further than asked.
    fn seek(&mut self, t: i64) -> Result<()> {
        if t > self.frames * self.spacing {
            return Err(Failure::new("past the end"));
        }
        self.next = (t / self.spacing.max(1) - 2).max(0);
        Ok(())
    }

    fn hardware(&self) -> bool {
        true
    }
}

impl Drop for Fake {
    fn drop(&mut self) {
        self.log.lock().unwrap().closed += 1;
    }
}

struct Test {
    windows: HiddenWindows,
    session: Session,
    events: Receiver<SessionEvent>,
    log: Arc<Mutex<Log>>,
    spacing: i64,
}

/// A made-up film to play.
struct Film {
    frames: i64,
    spacing: i64,
    at: i64,
    opening_takes: Duration,
    /// For each opening, the frame at which it fails, and how.
    failures: Vec<Option<(i64, Error)>>,
    surfaces: i32,
    options: SessionOptions,
    /// How long each frame lasts, in place of `spacing`, as GIFs have it.
    lengths: Vec<i64>,
    /// How many frames come before time zero.
    early: i64,
    /// The file the session is given; only its sound is ever read.
    path: Option<std::path::PathBuf>,
    /// Frames that repeat the one before, as a scene marks them.
    repeats: Vec<i64>,
}

/// 1000 frames of 10 ms.
fn film() -> Film {
    Film {
        frames: 1000,
        spacing: 10 * MS,
        at: 0,
        opening_takes: Duration::ZERO,
        failures: Vec::new(),
        surfaces: 1,
        options: options(),
        lengths: Vec::new(),
        early: 0,
        path: None,
        repeats: Vec::new(),
    }
}

impl Film {
    fn play(self) -> Test {
        let windows = HiddenWindows::row(self.surfaces);
        let log = Arc::new(Mutex::new(Log::default()));
        let (sender, events) = channel();
        let mut failures = self.failures.into_iter();
        let source_log = log.clone();
        let open: Open = Box::new(move |_, device| {
            std::thread::sleep(self.opening_takes);
            {
                let mut log = source_log.lock().unwrap();
                log.opened += 1;
                count_device(device, &log.devices);
            }
            Ok(Box::new(Fake {
                device: device.clone(),
                log: source_log.clone(),
                frames: self.frames,
                spacing: self.spacing,
                next: 0,
                fail_at: failures.next().flatten(),
                lengths: self.lengths.clone(),
                early: self.early,
                repeats: self.repeats.clone(),
            }))
        });
        // It exists, so failures are not taken for a missing file.
        let path = self.path.clone().unwrap_or_else(std::env::temp_dir);
        let surfaces = windows.surfaces.clone();
        let session =
            Session::start_with(open, &path, surfaces, self.options, self.at, sender, true);
        Test {
            windows,
            session,
            events,
            log,
            // Frames without usable times are 1/30 s apart.
            spacing: if self.spacing < SHORTEST {
                333_333
            } else {
                self.spacing
            },
        }
    }
}

#[track_caller]
fn until(what: &str, mut condition: impl FnMut() -> bool) {
    let end = Instant::now() + LONG;
    while !condition() {
        assert!(Instant::now() < end, "never happened: {what}");
        std::thread::sleep(Duration::from_millis(2));
    }
}

/// Long enough for a session to do anything it is going to do.
fn settle() {
    std::thread::sleep(Duration::from_millis(200));
}

impl Test {
    /// Numbers of the frames drawn on one surface.
    fn drawn(&self, surface: usize) -> Vec<i64> {
        let hwnd = self.windows.surfaces[surface].hwnd;
        let drawn = self.session.shared.drawn.lock().unwrap();
        let times = drawn.iter().filter(|d| d.0 == hwnd).map(|d| d.1);
        times.map(|t| t / self.spacing).collect()
    }

    #[track_caller]
    fn event(&self) -> SessionEvent {
        self.events.recv_timeout(LONG).expect("an event")
    }

    #[track_caller]
    fn play_until(&self, frames: usize) {
        until("frames", || self.drawn(0).len() >= frames);
    }

    #[track_caller]
    fn until_opened_and_closed(&self, times: (u32, u32)) {
        until("opened and closed", || self.opened_and_closed() == times);
    }

    fn decoded(&self) -> u32 {
        self.log.lock().unwrap().decoded
    }

    fn opened_and_closed(&self) -> (u32, u32) {
        let log = self.log.lock().unwrap();
        (log.opened, log.closed)
    }

    fn devices(&self) -> i64 {
        self.log.lock().unwrap().devices.load(Ordering::SeqCst)
    }

    /// Waits until only the last pictures are kept.
    #[track_caller]
    fn until_kept(&self) {
        until("no device for decoding", || self.devices() == 0);
        assert_eq!(self.opened_and_closed().0, self.opened_and_closed().1);
    }

    fn history(&self, surface: usize) -> history::Window {
        history::of(self.windows.surfaces[surface].hwnd)
    }

    fn add_surface(&mut self) {
        self.windows.add(area(100, 0, 164, 36));
        self.session.set_surfaces(self.windows.surfaces.clone());
    }

    /// Makes drawing to a surface fail from now on.
    fn fail(&self, surface: usize, error: HRESULT, times: u32) {
        self.session.shared.faults.lock().unwrap().push(Fault {
            window: self.windows.surfaces[surface].hwnd,
            error,
            left: times,
            met: 0,
        });
    }

    fn faults_met(&self) -> u32 {
        let faults = self.session.shared.faults.lock().unwrap();
        faults.iter().map(|f| f.met).sum()
    }

    /// Waits until a surface has been drawn to some more.
    #[track_caller]
    fn goes_on(&self, surface: usize) {
        let before = self.drawn(surface).len();
        until("more frames", || self.drawn(surface).len() > before + 5);
    }

    /// The events so far.
    fn events(&self) -> Vec<SessionEvent> {
        self.events.try_iter().collect()
    }

    #[track_caller]
    fn assert_rests(&self) {
        let before = (self.decoded(), self.drawn(0).len());
        settle();
        assert_eq!((self.decoded(), self.drawn(0).len()), before);
    }
}

/// Everything that still comes until the thread has ended.
#[track_caller]
fn rest(events: &Receiver<SessionEvent>) -> Vec<SessionEvent> {
    let mut all = Vec::new();
    loop {
        match events.recv_timeout(LONG) {
            Ok(event) => all.push(event),
            Err(RecvTimeoutError::Disconnected) => return all,
            Err(RecvTimeoutError::Timeout) => panic!("the thread did not end: {all:?}"),
        }
    }
}

fn fails_once(path: &Path) -> String {
    let windows = HiddenWindows::row(1);
    let (sender, events) = channel();
    let _session = Session::start(path, windows.surfaces.clone(), options(), 0, sender);
    let all = rest(&events);
    assert!(!windows.is_shown(0));
    match &all[..] {
        [SessionEvent::Failed(text)] => text.clone(),
        other => panic!("{other:?}"),
    }
}

#[test]
fn missing_file_fails_once() {
    let folder = tempfile::tempdir().unwrap();
    let text = fails_once(&folder.path().join("gone.mp4"));
    assert_eq!(text, "The file was not found");
}

#[test]
fn text_file_fails_once() {
    let folder = tempfile::tempdir().unwrap();
    let path = folder.path().join("notes.mp4");
    std::fs::write(&path, "This is not a video.").unwrap();
    let text = fails_once(&path);
    assert_eq!(text, "This file is not a video that Windows can play");
}

#[test]
fn bad_file_fails_even_without_a_surface() {
    let (sender, events) = channel();
    let path = Path::new("does-not-exist.mp4");
    let _session = Session::start(path, Vec::new(), options(), 0, sender);
    let all = rest(&events);
    assert!(matches!(all[..], [SessionEvent::Failed(_)]), "{all:?}");
}

#[test]
fn events_come_in_order() {
    let mut t = film().play();
    assert_eq!(t.event(), SessionEvent::Started);
    assert_eq!(t.event(), SessionEvent::FirstFrame { hardware: true });
    t.play_until(5);
    t.session.release(false);
    assert_eq!(rest(&t.events), [SessionEvent::Released]);
}

#[test]
fn release_returns_position() {
    let mut t = film().play();
    t.play_until(5);
    t.session.hold();
    settle();
    let last = *t.drawn(0).last().unwrap();
    assert!(last >= 4);
    assert_eq!(t.session.release(true), last * 10 * MS);
    assert_eq!(t.session.release(false), last * 10 * MS);
    rest(&t.events);
    assert_eq!(t.session.release(false), last * 10 * MS);
}

#[test]
fn release_before_the_first_frame_returns_the_start() {
    let film = Film {
        at: 70 * MS,
        opening_takes: Duration::from_millis(100),
        ..film()
    };
    assert_eq!(film.play().session.release(false), 70 * MS);
}

#[test]
fn starts_at_the_given_position() {
    let at = 5000 * MS;
    let t = Film { at, ..film() }.play();
    t.play_until(3);
    assert_eq!(t.drawn(0)[..3], [500, 501, 502]);
}

#[test]
fn a_position_past_the_end_starts_from_the_beginning() {
    let at = 99_000 * MS;
    let t = Film { at, ..film() }.play();
    t.play_until(2);
    assert_eq!(t.drawn(0)[..2], [0, 1]);
}

#[test]
fn loops_without_gaps() {
    let frames = 4;
    let t = Film { frames, ..film() }.play();
    t.play_until(10);
    assert_eq!(t.drawn(0)[..10], [0, 1, 2, 3, 0, 1, 2, 3, 0, 1]);
    assert_eq!(t.opened_and_closed(), (1, 0));
}

#[test]
fn hold_before_the_first_frame_shows_one() {
    let t = Film {
        opening_takes: Duration::from_millis(100),
        ..film()
    }
    .play();
    t.session.hold();
    assert_eq!(t.event(), SessionEvent::Started);
    assert!(matches!(t.event(), SessionEvent::FirstFrame { .. }));
    settle();
    assert_eq!(t.drawn(0), [0]);
    assert!(t.windows.is_shown(0));
    t.assert_rests();
}

#[test]
fn hold_stops_decoding_and_resume_goes_on() {
    let t = film().play();
    t.play_until(3);
    t.session.hold();
    settle();
    t.assert_rests();
    assert!(t.windows.is_shown(0));
    let held = t.drawn(0).len();
    t.session.resume();
    t.play_until(held + 3);
    let drawn = t.drawn(0);
    let in_order = drawn.iter().enumerate().all(|(i, n)| *n == i as i64);
    assert!(in_order, "{drawn:?}");
    assert_eq!(t.opened_and_closed(), (1, 0));
}

#[test]
fn keeping_the_last_frame_frees_the_decoder_only() {
    let mut t = film().play();
    t.play_until(5);
    assert!(t.windows.is_shown(0));
    t.session.release(true);
    t.until_opened_and_closed((1, 1));
    settle();
    t.assert_rests();
    assert!(t.windows.is_shown(0));
    let last = *t.drawn(0).last().unwrap();
    let before = t.drawn(0).len();

    // Holding changes nothing, as there is nothing left to hold.
    t.session.hold();
    settle();
    assert_eq!(t.opened_and_closed(), (1, 1));

    t.session.resume();
    t.play_until(before + 2);
    assert_eq!(t.drawn(0)[before..before + 2], [last, last + 1]);
    assert_eq!(t.opened_and_closed(), (2, 1));
    t.session.release(false);
    let all = rest(&t.events);
    let released = all.iter().filter(|e| **e == SessionEvent::Released);
    assert_eq!(released.count(), 2);
}

#[test]
fn keeping_before_the_first_frame_shows_one() {
    let mut t = Film {
        opening_takes: Duration::from_millis(100),
        ..film()
    }
    .play();
    t.session.release(true);
    t.until_opened_and_closed((1, 1));
    settle();
    assert_eq!(t.drawn(0), [0]);
}

#[test]
fn full_release_hides_the_windows_and_frees_everything() {
    let mut t = film().play();
    t.play_until(3);
    assert!(t.windows.is_shown(0));
    t.session.release(false);
    // Hidden at once, so a new session can show the same window right after.
    assert!(!t.windows.is_shown(0));
    rest(&t.events);
    assert_eq!(t.opened_and_closed(), (1, 1));
    // Nothing brings a finished session back.
    t.session.resume();
    t.session.set_surfaces(t.windows.surfaces.clone());
    settle();
    assert_eq!(t.opened_and_closed(), (1, 1));
    assert!(!t.windows.is_shown(0));
}

#[test]
fn dropping_releases_everything() {
    let t = film().play();
    t.play_until(3);
    let Test {
        session,
        windows,
        events,
        log,
        ..
    } = t;
    drop(session);
    assert_eq!(rest(&events).last(), Some(&SessionEvent::Released));
    assert!(!windows.is_shown(0));
    assert_eq!(log.lock().unwrap().closed, 1);
}

#[test]
fn several_surfaces_share_one_decoder() {
    let surfaces = 3;
    let t = Film { surfaces, ..film() }.play();
    t.play_until(5);
    t.session.hold();
    settle();
    assert_eq!(t.drawn(0), t.drawn(1));
    assert_eq!(t.drawn(0), t.drawn(2));
    assert_eq!(t.opened_and_closed(), (1, 0));
    assert!(t.decoded() as usize <= t.drawn(0).len() + 1);
}

#[test]
fn surface_added_while_held_gets_the_same_picture() {
    let mut t = film().play();
    t.play_until(5);
    t.session.hold();
    settle();
    let before = t.drawn(0);
    t.add_surface();
    until("a picture", || !t.drawn(1).is_empty());
    settle();
    assert_eq!(t.drawn(1), before[before.len() - 1..]);
    assert_eq!(t.drawn(0), before);
    assert!(t.windows.is_shown(1));
    t.assert_rests();
    // Both go on with the next picture.
    t.session.resume();
    t.play_until(before.len() + 1);
    assert_eq!(t.drawn(0)[before.len()], before.len() as i64);
}

#[test]
fn surface_added_without_a_decoder_gets_the_same_picture() {
    let mut t = film().play();
    t.play_until(5);
    t.session.release(true);
    t.until_opened_and_closed((1, 1));
    let last = *t.drawn(0).last().unwrap();
    t.add_surface();
    until("a picture", || !t.drawn(1).is_empty());
    assert_eq!(t.drawn(1), [last]);
    // The memory is given back again.
    t.until_opened_and_closed((2, 2));
}

#[test]
fn surface_added_during_a_long_frame_gets_it_at_once() {
    // Frames of 100 s. Slow GIFs come close to this.
    let spacing = 100_000 * MS;
    let mut t = Film { spacing, ..film() }.play();
    t.play_until(1);
    settle();
    t.add_surface();
    until("a picture", || !t.drawn(1).is_empty());
    assert_eq!(t.drawn(1), [0]);
    assert_eq!(t.drawn(0), [0]);
}

#[test]
fn vanished_surface_does_not_stop_the_others() {
    let surfaces = 2;
    let t = Film { surfaces, ..film() }.play();
    t.play_until(5);
    t.windows.destroy(1);
    let before = t.drawn(0).len();
    t.play_until(before + 10);
    let gone = t.drawn(1).len();
    t.play_until(before + 20);
    assert_eq!(t.drawn(1).len(), gone);
}

#[test]
fn without_surfaces_nothing_is_decoded() {
    let mut t = film().play();
    t.play_until(5);
    t.windows.destroy(0);
    settle();
    t.assert_rests();
    let decoded = t.decoded();
    t.add_surface();
    until("frames", || t.drawn(1).len() >= 3);
    assert!(t.decoded() > decoded);
    // The list can become empty, too.
    t.session.set_surfaces(Vec::new());
    settle();
    t.assert_rests();
}

/// Windows can give a display another id while its window stays.
#[test]
fn window_under_another_display_name_goes_on() {
    let mut t = film().play();
    t.play_until(3);
    t.windows.surfaces[0].display = "other".into();
    t.session.set_surfaces(t.windows.surfaces.clone());
    let before = t.drawn(0).len();
    t.play_until(before + 5);
}

#[test]
fn resized_surface_is_drawn_again_while_held() {
    let t = film().play();
    t.play_until(3);
    t.session.hold();
    settle();
    let before = t.drawn(0);
    t.windows.place(0, area(0, 0, 128, 72));
    t.session.set_surfaces(t.windows.surfaces.clone());
    until("redrawn", || t.drawn(0).len() > before.len());
    settle();
    assert_eq!(t.drawn(0).len(), before.len() + 1);
    assert_eq!(t.drawn(0).last(), before.last());
}

#[test]
fn new_layout_is_applied_while_held() {
    let t = film().play();
    t.play_until(3);
    t.session.hold();
    settle();
    let before = t.drawn(0).len();
    let fit = Fit::Contain;
    t.session.set_options(SessionOptions { fit, ..options() });
    until("redrawn", || t.drawn(0).len() == before + 1);
    let span = Some(area(0, 0, 500, 500));
    t.session.set_options(SessionOptions { span, ..options() });
    until("redrawn", || t.drawn(0).len() == before + 2);
    // Timing does not change the picture.
    t.session.set_options(SessionOptions {
        span,
        speed: 2.0,
        max_fps: Some(5.0),
        ..options()
    });
    t.assert_rests();
}

#[test]
fn frame_limit_skips_drawing_not_decoding() {
    let mut film = film();
    film.options.max_fps = Some(20.0);
    let t = film.play();
    t.play_until(4);
    assert_eq!(t.drawn(0)[..4], [0, 5, 10, 15]);
    assert!(t.decoded() >= 16);
}

#[test]
fn speed_changes_timing_only() {
    let mut film = film();
    film.spacing = 100 * MS;
    film.options.speed = 4.0;
    let t = film.play();
    t.play_until(1);
    let start = Instant::now();
    t.play_until(9);
    // Eight frames of 100 ms at four times the speed.
    let took = start.elapsed().as_millis();
    assert!((150..500).contains(&took), "{took} ms");
    assert_eq!(t.drawn(0)[..9], [0, 1, 2, 3, 4, 5, 6, 7, 8]);
}

#[test]
fn senseless_speed_is_treated_as_normal() {
    for speed in [0.0, -1.0, f32::NAN, f32::INFINITY] {
        let mut film = film();
        film.options.speed = speed;
        let t = film.play();
        t.play_until(5);
        assert_eq!(t.drawn(0)[..5], [0, 1, 2, 3, 4], "{speed}");
    }
}

#[test]
fn single_picture_is_not_decoded_again_and_again() {
    let frames = 1;
    let mut t = Film { frames, ..film() }.play();
    t.play_until(1);
    settle();
    assert_eq!(t.drawn(0), [0]);
    assert_eq!(t.decoded(), 1);
    t.add_surface();
    until("a picture", || !t.drawn(1).is_empty());
    settle();
    assert_eq!(t.decoded(), 2);
}

#[test]
fn file_without_pictures_fails() {
    let frames = 0;
    let t = Film { frames, ..film() }.play();
    let failed = SessionEvent::Failed(NO_PICTURES.into());
    assert_eq!(rest(&t.events), [SessionEvent::Started, failed]);
}

#[test]
fn driver_reset_is_survived_once() {
    let reset = |frame| Some((frame, Error::from_hresult(DXGI_ERROR_DEVICE_REMOVED)));
    let failures = vec![reset(5), None];
    let t = Film { failures, ..film() }.play();
    t.play_until(8);
    // The last picture is drawn again, because the new device has none.
    assert_eq!(t.drawn(0)[..8], [0, 1, 2, 3, 4, 4, 5, 6]);
    assert_eq!(t.opened_and_closed(), (2, 1));

    let failures = vec![reset(5), reset(6)];
    let t = Film { failures, ..film() }.play();
    let all = rest(&t.events);
    let failed = all.iter().filter(|e| matches!(e, SessionEvent::Failed(_)));
    assert_eq!(failed.count(), 1);
    assert!(matches!(all.last(), Some(SessionEvent::Failed(_))));
    assert_eq!(t.opened_and_closed(), (2, 2));
}

#[test]
fn failure_while_playing_hides_the_windows() {
    let failures = vec![Some((5, Error::from_hresult(E_FAIL)))];
    let t = Film { failures, ..film() }.play();
    let all = rest(&t.events);
    assert!(matches!(all.last(), Some(SessionEvent::Failed(_))));
    assert!(!t.windows.is_shown(0));
}

#[test]
fn real_video_plays_and_comes_back() {
    let _media = MediaRuntime::start().unwrap();
    let folder = tempfile::tempdir().unwrap();
    let path = folder.path().join("a.mp4");
    Clip::h264((320, 180), 60).write(&path).unwrap();
    let windows = HiddenWindows::row(2);
    let (sender, events) = channel();
    let surfaces = windows.surfaces.clone();
    let devices = Arc::new(AtomicI64::new(0));
    let count = devices.clone();
    let open: Open = Box::new(move |path, device| {
        count_device(device, &count);
        open_file(path, device)
    });
    let mut session = Session::start_with(open, &path, surfaces, options(), 0, sender, true);
    assert_eq!(events.recv_timeout(LONG), Ok(SessionEvent::Started));
    let first = events.recv_timeout(LONG);
    assert!(matches!(first, Ok(SessionEvent::FirstFrame { .. })));
    let drawn = |session: &Session| session.shared.drawn.lock().unwrap().clone();
    until("frames", || drawn(&session).len() >= 40);
    session.release(true);
    assert_eq!(events.recv_timeout(LONG), Ok(SessionEvent::Released));
    // Media Foundation holds on to it for a moment.
    until("no device", || devices.load(Ordering::SeqCst) == 0);
    let before = drawn(&session);
    let last = before.last().unwrap().1;
    session.resume();
    until("frames", || drawn(&session).len() >= before.len() + 4);
    // Goes on from the picture that stayed, not from a key frame before it.
    assert_eq!(drawn(&session)[before.len()].1, last);
    session.release(false);
    assert_eq!(rest(&events), [SessionEvent::Released]);
}

/// A GIF of 4x4 pictures, each lasting 50 ms.
fn write_gif(path: &std::path::Path, pictures: u8) {
    let file = std::fs::File::create(path).unwrap();
    let palette = [255, 0, 0, 0, 255, 0, 0, 0, 255];
    let mut encoder = ::gif::Encoder::new(file, 4, 4, &palette).unwrap();
    for i in 0..pictures {
        let mut picture = ::gif::Frame::from_indexed_pixels(4, 4, vec![i % 3; 16], None);
        picture.delay = 5;
        encoder.write_frame(&picture).unwrap();
    }
}

#[test]
fn a_gif_plays_in_a_loop_by_its_own_delays() {
    let folder = tempfile::tempdir().unwrap();
    // Not named like a GIF: what the file starts with decides.
    let path = folder.path().join("a.mp4");
    write_gif(&path, 3);
    let windows = HiddenWindows::row(1);
    let (sender, events) = channel();
    let open: Open = Box::new(open_file);
    let surfaces = windows.surfaces.clone();
    let mut session = Session::start_with(open, &path, surfaces, options(), 0, sender, true);
    assert_eq!(events.recv_timeout(LONG), Ok(SessionEvent::Started));
    let first = events.recv_timeout(LONG);
    assert_eq!(first, Ok(SessionEvent::FirstFrame { hardware: false }));
    let drawn = |session: &Session| session.shared.drawn.lock().unwrap().clone();
    until("two rounds", || drawn(&session).len() >= 7);
    // Every round takes 150 ms, the last picture as long as the others.
    let times: Vec<i64> = drawn(&session).iter().take(7).map(|d| d.1).collect();
    assert_eq!(times, [0, 50, 100, 0, 50, 100, 0].map(|t| t * MS));
    // Stopping and going on continues at the picture that was on screen.
    let at = session.release(true);
    assert_eq!(events.recv_timeout(LONG), Ok(SessionEvent::Released));
    session.resume();
    let before = drawn(&session).len();
    until("frames", || drawn(&session).len() >= before + 3);
    assert_eq!(drawn(&session)[before].1, at);
    session.release(false);
    assert_eq!(rest(&events), [SessionEvent::Released]);
}

#[test]
fn a_gif_with_one_picture_is_shown_once_and_rests() {
    let folder = tempfile::tempdir().unwrap();
    let path = folder.path().join("a.gif");
    write_gif(&path, 1);
    let windows = HiddenWindows::row(1);
    let (sender, events) = channel();
    let open: Open = Box::new(open_file);
    let surfaces = windows.surfaces.clone();
    let mut session = Session::start_with(open, &path, surfaces, options(), 0, sender, true);
    assert_eq!(events.recv_timeout(LONG), Ok(SessionEvent::Started));
    let first = events.recv_timeout(LONG);
    assert_eq!(first, Ok(SessionEvent::FirstFrame { hardware: false }));
    // Several times its length of 50 ms.
    std::thread::sleep(Duration::from_millis(600));
    assert_eq!(session.shared.drawn.lock().unwrap().len(), 1);
    session.release(false);
    assert_eq!(rest(&events), [SessionEvent::Released]);
}

#[test]
fn a_gif_that_is_damaged_from_the_start_fails_in_plain_words() {
    let folder = tempfile::tempdir().unwrap();
    let path = folder.path().join("a.gif");
    write_gif(&path, 2);
    let bytes = std::fs::read(&path).unwrap();
    std::fs::write(&path, &bytes[..bytes.len().min(40)]).unwrap();
    let windows = HiddenWindows::row(1);
    let (sender, events) = channel();
    let open: Open = Box::new(open_file);
    let surfaces = windows.surfaces.clone();
    let _session = Session::start_with(open, &path, surfaces, options(), 0, sender, true);
    let all = rest(&events);
    let Some(SessionEvent::Failed(text)) = all.last() else {
        panic!("should fail: {all:?}");
    };
    assert!(text.contains("GIF"), "{text}");
    assert!(!windows.is_shown(0));
}

#[test]
fn keeping_the_last_frame_frees_the_video_device() {
    let surfaces = 2;
    let mut t = Film { surfaces, ..film() }.play();
    t.play_until(5);
    assert_eq!(t.devices(), 1);
    assert_eq!(t.event(), SessionEvent::Started);
    assert!(matches!(t.event(), SessionEvent::FirstFrame { .. }));
    for _ in 0..4 {
        t.session.release(true);
        // The event comes only when the memory is free.
        assert_eq!(t.event(), SessionEvent::Released);
        assert_eq!(t.devices(), 0);
        t.session.resume();
        t.play_until(t.drawn(0).len() + 3);
        assert_eq!(t.devices(), 1);
    }
}

#[test]
fn kept_picture_is_the_one_that_was_shown() {
    let mut film = Film {
        surfaces: 2,
        ..film()
    };
    // Each surface has its own part.
    film.options.span = Some(area(0, 0, 128, 36));
    let mut t = film.play();
    t.play_until(5);
    t.session.hold();
    settle();
    let before = [t.history(0), t.history(1)];
    assert_ne!(before[0].picture, before[1].picture);
    t.session.release(true);
    t.until_kept();
    for (i, before) in before.iter().enumerate() {
        let after = t.history(i);
        assert_ne!(after.seen, before.seen, "still the old swap chain");
        assert_eq!(after.picture, before.picture);
        assert_eq!(after.alive, 1);
    }
    t.assert_rests();
}

#[test]
fn windows_always_have_a_picture() {
    let surfaces = 2;
    let mut t = Film { surfaces, ..film() }.play();
    t.play_until(5);
    let mut seen = t.history(0).seen;
    for _ in 0..3 {
        t.session.release(true);
        t.until_kept();
        assert_ne!(t.history(0).seen, seen);
        t.session.resume();
        t.play_until(t.drawn(0).len() + 3);
        seen = t.history(0).seen;
    }
    for i in 0..2 {
        let history = t.history(i);
        assert!(!history.was_empty);
        // The kept one is not held on to.
        assert_eq!(history.alive, 1);
    }
}

#[test]
fn surfaces_may_change_while_only_the_picture_is_kept() {
    let mut t = Film {
        surfaces: 2,
        ..film()
    }
    .play();
    t.play_until(5);
    t.session.release(true);
    t.until_kept();
    let last = *t.drawn(0).last().unwrap();
    let before = t.history(0);

    // One vanishes, one changes size, one is new.
    t.windows.destroy(1);
    t.windows.place(0, area(0, 0, 128, 72));
    t.add_surface();
    until("pictures", || !t.drawn(2).is_empty());
    t.until_kept();
    assert_eq!(t.drawn(2), [last]);
    assert_eq!(t.drawn(0).last(), Some(&last));
    let resized = t.history(0);
    assert_eq!(resized.picture.len(), 128 * 72);
    assert!(!resized.was_empty);
    assert_eq!(resized.alive, 1);
    // Same frame, same size.
    assert_eq!(t.history(2).picture, before.picture);
    assert!(t.windows.is_shown(2));
    assert_eq!(t.devices(), 0);
    t.assert_rests();

    t.session.resume();
    until("frames", || t.drawn(2).len() >= 4);
    assert_eq!(t.drawn(2)[1..4], [last, last + 1, last + 2]);
}

#[test]
fn sound_is_heard_only_at_normal_speed() {
    let hears = |volume, speed| {
        SessionOptions {
            volume,
            speed,
            ..options()
        }
        .hears()
    };
    assert!(hears(0.5, 1.0));
    assert!(!hears(0.0, 1.0));
    assert!(!hears(0.5, 2.0));
    assert!(!hears(0.5, 0.5));
    assert!(!hears(f32::NAN, 1.0));
}

#[test]
fn a_file_without_sound_plays_as_before() {
    let mut film = film();
    film.spacing = 100 * MS;
    film.options.volume = 0.5;
    let t = film.play();
    t.play_until(1);
    let start = Instant::now();
    t.play_until(9);
    let took = start.elapsed().as_millis();
    assert!((650..1300).contains(&took), "{took} ms");
}

#[test]
fn each_loop_of_the_picture_lasts_one_loop_of_the_sound() {
    let folder = tempfile::tempdir().unwrap();
    let tone = folder.path().join("tone.mp4");
    {
        let _media = MediaRuntime::start().unwrap();
        write_tone(&tone, 1.0, 0.0).unwrap();
    }
    // A picture of 0.8 s with a sound of 1 s: the picture waits at each seam.
    let mut film = film();
    film.frames = 8;
    film.spacing = 100 * MS;
    film.options.volume = 0.5;
    film.path = Some(tone.clone());
    let t = film.play();
    t.play_until(1);
    let start = Instant::now();
    // The first frame of the fourth loop.
    t.play_until(25);
    let took = start.elapsed().as_millis();
    if took < 2_600 {
        // Without a sound device the picture keeps its own time: 2.4 s.
        let devices = crate::sound::Sound::open(&tone, 0, 0.5).unwrap();
        assert!(devices.is_none(), "followed its own clock: {took} ms");
        return;
    }
    assert!((2_850..3_500).contains(&took), "{took} ms");
}

#[test]
fn repeated_frames_are_not_drawn_again() {
    let t = Film {
        frames: 10,
        repeats: vec![3, 4, 5],
        ..film()
    }
    .play();
    until("the last frame", || t.drawn(0).contains(&9));
    assert_eq!(t.drawn(0), vec![0, 1, 2, 6, 7, 8, 9]);
}

#[test]
fn a_scene_plays_through_a_session() {
    use engine::scene::{Backdrop, ClockOptions, PondOptions, Scene};
    let clock = Scene::Clock(ClockOptions {
        seconds: true,
        backdrop: Backdrop::Colour { color: 0 },
        ..ClockOptions::default()
    });
    let drawn = frames_of(clock);
    assert!(
        (2..=5).contains(&drawn),
        "about one frame a second: {drawn}"
    );
    let drawn = frames_of(Scene::Pond(PondOptions::default()));
    assert!((25..=80).contains(&drawn), "it moves smoothly: {drawn}");
}

/// How many frames a scene draws in 2.3 seconds.
fn frames_of(scene: engine::scene::Scene) -> usize {
    let windows = HiddenWindows::row(1);
    let (sender, events) = channel();
    let setup = crate::scene::SceneSetup {
        scene,
        size: (320, 180),
        area: area(0, 0, 320, 180),
        work: area(0, 0, 320, 180),
        dark: true,
        reduced_motion: false,
        bare: false,
    };
    let session = Session::start_scene(setup, windows.surfaces.clone(), options(), sender);
    assert_eq!(events.recv_timeout(LONG), Ok(SessionEvent::Started));
    assert!(matches!(
        events.recv_timeout(LONG),
        Ok(SessionEvent::FirstFrame { .. })
    ));
    std::thread::sleep(Duration::from_millis(2_300));
    let drawn = session.shared.drawn.lock().unwrap().len();
    drop(session);
    drawn
}

#[test]
fn a_clock_goes_on_with_the_present_after_a_pause() {
    use engine::scene::{Backdrop, ClockOptions, Scene};
    let windows = HiddenWindows::row(1);
    let (sender, events) = channel();
    let setup = crate::scene::SceneSetup {
        scene: Scene::Clock(ClockOptions {
            seconds: true,
            backdrop: Backdrop::Colour { color: 0 },
            ..ClockOptions::default()
        }),
        size: (320, 180),
        area: area(0, 0, 320, 180),
        work: area(0, 0, 320, 180),
        dark: true,
        reduced_motion: false,
        bare: false,
    };
    let session = Session::start_scene(setup, windows.surfaces.clone(), options(), sender);
    assert_eq!(events.recv_timeout(LONG), Ok(SessionEvent::Started));
    assert!(matches!(
        events.recv_timeout(LONG),
        Ok(SessionEvent::FirstFrame { .. })
    ));
    session.hold();
    std::thread::sleep(Duration::from_secs(4));
    let held = session.shared.drawn.lock().unwrap().len();
    session.resume();
    std::thread::sleep(Duration::from_millis(300));
    let resumed = session.shared.drawn.lock().unwrap().len();
    assert!(resumed > held, "the present time at once");
    std::thread::sleep(Duration::from_millis(2_300));
    let later = session.shared.drawn.lock().unwrap().len();
    assert!(
        later >= resumed + 2,
        "and then every second: {held}, {resumed}, {later}"
    );
}

/// Measures what scenes cost: run by hand, in release mode,
/// `cargo test --release -p platform-windows scene_cost -- --ignored --nocapture`.
#[test]
#[ignore = "takes a minute; a measurement, not a check"]
fn scene_cost() {
    use engine::scene::{Backdrop, CalendarOptions, ClockOptions, PondOptions, Scene};
    use windows::Win32::Foundation::FILETIME;
    use windows::Win32::System::Threading::{GetCurrentProcess, GetProcessTimes};
    let cpu = || {
        let (mut a, mut b, mut kernel, mut user) = (
            FILETIME::default(),
            FILETIME::default(),
            FILETIME::default(),
            FILETIME::default(),
        );
        unsafe { GetProcessTimes(GetCurrentProcess(), &mut a, &mut b, &mut kernel, &mut user) }
            .unwrap();
        let ticks = |f: FILETIME| (u64::from(f.dwHighDateTime) << 32) | u64::from(f.dwLowDateTime);
        ticks(kernel) + ticks(user)
    };
    for (name, scene) in [
        (
            "clock with seconds on lanterns",
            Scene::Clock(ClockOptions {
                seconds: true,
                ..ClockOptions::default()
            }),
        ),
        (
            "clock on a colour",
            Scene::Clock(ClockOptions {
                backdrop: Backdrop::Colour { color: 0x204060 },
                ..ClockOptions::default()
            }),
        ),
        (
            "calendar at sea",
            Scene::Calendar(CalendarOptions::default()),
        ),
        ("pond", Scene::Pond(PondOptions::default())),
    ] {
        let windows = HiddenWindows::row(1);
        let (sender, events) = channel();
        let setup = crate::scene::SceneSetup {
            scene,
            size: (1920, 1080),
            area: area(0, 0, 1920, 1080),
            work: area(0, 0, 1920, 1040),
            dark: true,
            reduced_motion: false,
            bare: false,
        };
        let session = Session::start_scene(setup, windows.surfaces.clone(), options(), sender);
        assert!(matches!(
            events.recv_timeout(LONG),
            Ok(SessionEvent::Started)
        ));
        assert!(matches!(
            events.recv_timeout(LONG),
            Ok(SessionEvent::FirstFrame { .. })
        ));
        // Past the first drawing.
        std::thread::sleep(Duration::from_secs(3));
        let (before, frames_before) = (cpu(), session.shared.drawn.lock().unwrap().len());
        let seconds = 15;
        std::thread::sleep(Duration::from_secs(seconds));
        let used = cpu() - before;
        let frames = session.shared.drawn.lock().unwrap().len() - frames_before;
        let share = used as f64 / (seconds as f64 * 10_000_000.0) * 100.0;
        println!("{name}: {frames} frames drawn in {seconds} s, processor {share:.3}% of one core");
        drop(session);
    }
}
