//! Plays one looping video and frees its memory when nobody can see it.

use std::path::PathBuf;
use std::sync::atomic::{AtomicU32, Ordering};
use std::time::Instant;
use windows::Win32::Foundation::{HANDLE, HWND, LPARAM, WPARAM};
use windows::Win32::System::Console::SetConsoleCtrlHandler;
use windows::Win32::System::Threading::*;
use windows::Win32::UI::WindowsAndMessaging::*;
use windows::core::{BOOL, Result};

use crate::cover;
use crate::pacing::Pacer;
use crate::render::{PresentMode, Renderer, create_device};
use crate::video::{Frame, Video};

/// Waits for window changes to settle before checking coverage.
const SETTLE_TIMER: usize = 1;
const SETTLE_MS: u32 = 500;
/// Frees memory after a longer pause.
const RELEASE_TIMER: usize = 2;
const RELEASE_MS: u32 = 10_000;

/// Everything that uses real memory. Dropping it frees the decoder, the
/// frames, the screen buffers and the graphics device.
pub struct Media {
    pending: Option<Frame>,
    renderer: Option<Renderer>,
    video: Video,
    device: windows::Win32::Graphics::Direct3D11::ID3D11Device,
}

impl Media {
    /// Opens the file. No window is needed yet, so bad files fail early.
    pub fn open(path: &std::path::Path) -> Result<Self> {
        let device = create_device()?;
        let mut video = Video::open(path, &device)?;
        // Decoding one frame proves that the decoder really works.
        let pending = video.next()?;
        Ok(Media { pending, renderer: None, video, device })
    }
}

#[derive(Clone, Copy, PartialEq, Debug)]
enum State {
    Playing,
    Paused,
    Released,
}

pub struct Player {
    pub path: PathBuf,
    pub hwnd: HWND,
    pub mode: PresentMode,
    /// False for hidden test runs.
    pub show: bool,
    pub pause_when_covered: bool,
    pub stop_after: Option<u64>,
    media: Option<Media>,
    pacer: Pacer,
    state: State,
    /// Time of the last frame shown, for resuming.
    position: i64,
    /// Frames before this are decoded but not shown, after a seek.
    skip_until: i64,
    frames: u64,
    resumed_at: Option<Instant>,
}

/// The message loop's thread, for Ctrl+C.
static MAIN_THREAD: AtomicU32 = AtomicU32::new(0);

unsafe extern "system" fn on_console_event(_: u32) -> BOOL {
    let thread = MAIN_THREAD.load(Ordering::Relaxed);
    unsafe { PostThreadMessageW(thread, WM_QUIT, WPARAM(0), LPARAM(0)) }.is_ok().into()
}

impl Player {
    pub fn new(path: PathBuf, hwnd: HWND, mode: PresentMode, media: Media) -> Self {
        Player {
            path,
            hwnd,
            mode,
            show: true,
            pause_when_covered: true,
            stop_after: None,
            media: Some(media),
            pacer: Pacer::new(),
            state: State::Playing,
            position: 0,
            skip_until: 0,
            frames: 0,
            resumed_at: None,
        }
    }

    /// Runs until Ctrl+C, the time limit, or the window is destroyed.
    /// Returns false if the window disappeared without being asked to.
    pub fn run(&mut self) -> Result<bool> {
        unsafe {
            MAIN_THREAD.store(GetCurrentThreadId(), Ordering::Relaxed);
            SetConsoleCtrlHandler(Some(on_console_event), true)?;
        }
        let watcher = if self.pause_when_covered { Some(cover::watch(self.hwnd)?) } else { None };
        if watcher.is_some() {
            self.check_cover()?;
        }
        // A high-resolution timer gives even frames without raising the
        // timer rate of the whole computer.
        let timer = unsafe {
            CreateWaitableTimerExW(None, None, CREATE_WAITABLE_TIMER_HIGH_RESOLUTION, TIMER_ALL_ACCESS.0)?
        };
        let result = self.message_loop(timer);
        unsafe { windows::Win32::Foundation::CloseHandle(timer)? };
        result
    }

    fn message_loop(&mut self, timer: HANDLE) -> Result<bool> {
        let started = Instant::now();
        loop {
            let mut message = MSG::default();
            while unsafe { PeekMessageW(&mut message, None, 0, 0, PM_REMOVE) }.as_bool() {
                match message.message {
                    WM_QUIT => return Ok(unsafe { IsWindow(Some(self.hwnd)) }.as_bool()),
                    cover::WINDOWS_CHANGED => unsafe {
                        // Setting a running timer would restart it, so a busy
                        // window could postpone the check forever.
                        if !std::mem::replace(&mut SETTLING.lock().unwrap(), true) {
                            SetTimer(Some(self.hwnd), SETTLE_TIMER, SETTLE_MS, None);
                        }
                    },
                    WM_TIMER if message.wParam.0 == SETTLE_TIMER => {
                        *SETTLING.lock().unwrap() = false;
                        unsafe { KillTimer(Some(self.hwnd), SETTLE_TIMER)? };
                        self.check_cover()?;
                    }
                    WM_TIMER if message.wParam.0 == RELEASE_TIMER => self.release(),
                    _ => unsafe {
                        DispatchMessageW(&message);
                    },
                }
            }
            if !unsafe { IsWindow(Some(self.hwnd)) }.as_bool() {
                return Ok(false);
            }
            let left = self.stop_after.map(|s| (s * 1000).saturating_sub(started.elapsed().as_millis() as u64));
            if left == Some(0) {
                return Ok(true);
            }
            let limit = left.map_or(INFINITE, |ms| ms as u32);

            let wait = if self.state == State::Playing { self.next_wait()? } else { None };
            match wait {
                Some(0) => self.show_pending()?,
                Some(ticks) => unsafe {
                    // Negative means "from now".
                    SetWaitableTimer(timer, &-ticks, 0, None, None, false)?;
                    MsgWaitForMultipleObjectsEx(Some(&[timer]), limit, QS_ALLINPUT, MWMO_INPUTAVAILABLE);
                },
                None => unsafe {
                    MsgWaitForMultipleObjectsEx(None, limit, QS_ALLINPUT, MWMO_INPUTAVAILABLE);
                },
            }
        }
    }

    /// Makes sure a frame is ready and returns how long until it is due.
    fn next_wait(&mut self) -> Result<Option<i64>> {
        let Some(media) = &mut self.media else { return Ok(None) };
        let mut loops = 0;
        while media.pending.as_ref().is_none_or(|f| f.time < self.skip_until) {
            // Release the old frame first: the decoder has few to spare.
            media.pending = None;
            media.pending = media.video.next()?;
            if media.pending.is_none() {
                loops += 1;
                if loops > 1 {
                    return Err(windows::core::Error::new(
                        windows::Win32::Foundation::E_FAIL,
                        "the video has no frames",
                    ));
                }
                media.video.seek(0)?;
                self.skip_until = 0;
                self.pacer.next_loop();
            }
        }
        let time = media.pending.as_ref().map_or(0, |f| f.time);
        let wait = self.pacer.wait_for(time, now());
        if loops > 0 {
            // Zero would mean the seek was too slow and the loop point stutters.
            println!("looped with {} ms to spare", wait / 10_000);
        }
        Ok(Some(wait))
    }

    fn show_pending(&mut self) -> Result<()> {
        let Some(media) = &mut self.media else { return Ok(()) };
        let Some(frame) = media.pending.take() else { return Ok(()) };
        let first = media.renderer.is_none();
        if first {
            let renderer = Renderer::new(&media.device, self.hwnd, media.video.size(), self.mode)?;
            media.renderer = Some(renderer);
        }
        media.renderer.as_mut().expect("created above").draw(&frame)?;
        self.frames += 1;
        self.position = frame.time;
        if first && self.show {
            let _ = unsafe { ShowWindow(self.hwnd, SW_SHOWNOACTIVATE) };
        }
        if let Some(at) = self.resumed_at.take() {
            println!("resumed in {} ms", at.elapsed().as_millis());
        }
        Ok(())
    }

    fn check_cover(&mut self) -> Result<()> {
        let covered = cover::is_covered(cover::work_area()?, &cover::visible_windows());
        match (covered, self.state) {
            (true, State::Playing) => {
                self.set_state(State::Paused);
                unsafe { SetTimer(Some(self.hwnd), RELEASE_TIMER, RELEASE_MS, None) };
            }
            (false, State::Paused | State::Released) => {
                let _ = unsafe { KillTimer(Some(self.hwnd), RELEASE_TIMER) };
                self.resumed_at = Some(Instant::now());
                if self.media.is_none() {
                    let mut media = Media::open(&self.path)?;
                    media.pending = None;
                    media.video.seek(self.position)?;
                    self.skip_until = self.position;
                    self.media = Some(media);
                }
                self.pacer.reset();
                self.set_state(State::Playing);
            }
            _ => {}
        }
        Ok(())
    }

    fn release(&mut self) {
        let _ = unsafe { KillTimer(Some(self.hwnd), RELEASE_TIMER) };
        if self.state == State::Paused {
            let _ = unsafe { ShowWindow(self.hwnd, SW_HIDE) };
            self.media = None;
            self.set_state(State::Released);
        }
    }

    fn set_state(&mut self, state: State) {
        self.state = state;
        println!("{} at frame {}", format!("{state:?}").to_lowercase(), self.frames);
    }
}

/// Whether the settle timer is running.
static SETTLING: std::sync::Mutex<bool> = std::sync::Mutex::new(false);

/// Steady clock in 100-nanosecond units.
fn now() -> i64 {
    static START: std::sync::OnceLock<Instant> = std::sync::OnceLock::new();
    (START.get_or_init(Instant::now).elapsed().as_nanos() / 100) as i64
}
