//! The controller's actions, done on a Wayland desktop. All of it on the main
//! thread; thumbnails are made on a thread of their own.

use std::collections::BTreeMap;
use std::path::{Path, PathBuf};
use std::time::{Duration, Instant};

use engine::Display;
use engine::estimate::{self, Limits, Screen};
use engine::fit::Shape;
use engine::library::Wallpaper;
use engine::pause::{AppWindow, Computer};
use engine::scene::show::{SceneSetup, picture_size};
use engine::settings::{Quality, Settings};
use engine::taskbar::{Appearance, Command, Special};
use platform_linux::gif::Gif;
use platform_linux::scene::ScenePlayer;
use platform_linux::tray::notify;
use platform_linux::video::{Video, VideoOptions};
use platform_linux::watcher::Watcher;
use platform_linux::wayland::{Problem, Wayland};
use platform_linux::{Targets, VideoEvent, heads, probe, startup};
use protocol::socket::Server;
use protocol::{Inspection, Push, State, Usage};

use super::{Mailbox, News, thumbnail};
use crate::controller::{Key, Platform, Play};
use crate::shared::{default_name, default_twin, scene_id, scene_inspection};
use crate::unix::Thumbnailer;

/// Where the app keeps its things.
pub struct Places {
    pub settings: PathBuf,
    /// The app's own folder for logs and the crash guard.
    pub data: PathBuf,
    /// What can be made again: thumbnails.
    pub cache: PathBuf,
    /// The person's settings of all programs, with the autostart folder.
    pub config: PathBuf,
    /// This program's file.
    pub program: PathBuf,
}

enum Player {
    Video(Video),
    Gif(Gif),
    Scene(ScenePlayer),
}

struct Session {
    player: Player,
    on: Targets,
}

pub struct Real {
    pub w: Wayland,
    pub watcher: Watcher,
    /// The connection broke during a call that cannot say so.
    pub problem: Option<Problem>,
    /// The app's name and identifier.
    app: (String, String),
    places: Places,
    started: Instant,
    sessions: BTreeMap<Key, Session>,
    thumbnailer: Thumbnailer,
    server: Option<Server>,
    /// The settings window's process.
    window: Option<u32>,
    mailbox: Mailbox,
}

fn options(play: &Play) -> VideoOptions {
    VideoOptions {
        speed: play.speed,
        fit: play.fit,
        volume: play.volume,
        max_fps: play.max_fps,
    }
}

impl Real {
    pub fn new(
        w: Wayland,
        watcher: Watcher,
        app: (String, String),
        places: Places,
        server: Option<Server>,
        mailbox: Mailbox,
    ) -> Real {
        Real {
            w,
            watcher,
            problem: None,
            app,
            places,
            started: Instant::now(),
            sessions: BTreeMap::new(),
            thumbnailer: Thumbnailer::default(),
            server,
            window: None,
            mailbox,
        }
    }

    /// The displays, with the room their bars leave.
    pub fn displays(&self) -> Vec<Display> {
        let mut displays = self.w.displays();
        for d in &mut displays {
            d.work_area = self.watcher.work_area(d.area);
        }
        displays
    }

    /// Keeps a broken connection for the loop, which then ends.
    fn note<T>(&mut self, result: Result<T, Problem>) -> Option<T> {
        result.map_err(|e| self.problem.get_or_insert(e)).ok()
    }

    /// Shows what is due on every display.
    pub fn step(&mut self) -> Vec<(Key, VideoEvent)> {
        let (mut news, mut problem) = (Vec::new(), None);
        for (key, session) in &mut self.sessions {
            let events = match &mut session.player {
                Player::Video(video) => video.look(&mut self.w),
                Player::Gif(gif) => gif.step(&mut self.w).map(Vec::from_iter),
                Player::Scene(scene) => scene.step(&mut self.w).map(Vec::from_iter),
            };
            match events {
                Ok(events) => news.extend(events.into_iter().map(|e| (*key, e))),
                Err(e) => problem = Some(e),
            }
        }
        self.problem = self.problem.take().or(problem);
        news
    }

    /// How long until [`Real::step`] has something to do. Videos wake the
    /// loop by themselves.
    pub fn wait(&self) -> Option<Duration> {
        let waits = self.sessions.values().filter_map(|s| match &s.player {
            Player::Video(_) => None,
            Player::Gif(gif) => gif.wait(),
            Player::Scene(scene) => scene.wait(),
        });
        waits.min()
    }

    /// Displays came, went or changed: every player draws for the new ones.
    pub fn follow_displays(&mut self) {
        for key in self.sessions.keys().copied().collect::<Vec<_>>() {
            self.draw_on_targets(key);
        }
    }

    fn draw_on_targets(&mut self, key: Key) {
        let Some(session) = self.sessions.get_mut(&key) else {
            return;
        };
        let (w, on) = (&mut self.w, session.on.clone());
        let result = match &mut session.player {
            Player::Video(video) => video.set_targets(w, on).map(|()| None),
            Player::Gif(gif) => gif.set_targets(w, on).map(|()| None),
            Player::Scene(scene) => scene.set_targets(w, on),
        };
        self.tell(key, result);
    }

    fn tell(&mut self, key: Key, result: Result<Option<VideoEvent>, Problem>) {
        if let Some(Some(event)) = self.note(result) {
            self.mailbox.post(News::Played(key, event));
        }
    }

    /// The settings window was closed.
    pub fn window_ended(&mut self, pid: u32) {
        if self.window == Some(pid) {
            self.window = None;
            self.watcher.set_ours(Vec::new());
        }
    }

    fn defaults_folder(&self) -> PathBuf {
        self.places.program.with_file_name("defaults")
    }
}

impl Platform for Real {
    fn now_ms(&self) -> u64 {
        self.started.elapsed().as_millis() as u64
    }

    fn exists(&self, path: &Path) -> bool {
        path.is_file()
    }

    fn app_windows(&self) -> Vec<AppWindow> {
        self.watcher.seen().windows.clone()
    }

    fn shows_through(&self, d: &Display) -> bool {
        // Terminals and others are often a little see-through, and nobody
        // tells which.
        !self.watcher.is_unseen(d.area)
    }

    fn keeps_last_picture(&self) -> bool {
        true
    }

    fn computer(&self) -> Computer {
        self.watcher.computer()
    }

    fn pixels(&self, d: &Display) -> (u32, u32) {
        heads::pixels(d)
    }

    fn bars_see_through(&self) -> bool {
        true
    }

    fn usage(&self) -> Usage {
        probe::usage()
    }

    fn limits(&self) -> Limits {
        probe::limits()
    }

    fn inspect(&mut self, path: &Path, screens: &[Screen], _: Quality) -> Option<Inspection> {
        if scene_id(path).is_some() {
            return Some(scene_inspection(screens, probe::limits()));
        }
        let media = match probe::describe(path) {
            Ok(media) => media,
            Err(why) => {
                tracing::warn!("{why}: the file is tried when it plays");
                return None;
            }
        };
        let estimate = estimate::estimate(&media, screens, None);
        let limits = probe::limits();
        // GIFs are drawn by the program, so whether the card decodes says nothing.
        let hardware = match media.kind.as_str() {
            "gif" => None,
            _ => probe::hardware(&media.codec),
        };
        let verdict = estimate::verdict(&estimate, &limits, hardware);
        Some(Inspection {
            media,
            estimate,
            limits,
            hardware,
            verdict,
            can_optimize: false,
        })
    }

    fn default_wallpaper(&self, shape: Shape, dark: bool) -> Option<PathBuf> {
        let path = self.defaults_folder().join(default_name(shape, dark));
        path.is_file().then_some(path)
    }

    fn windows_dark(&self) -> bool {
        self.watcher.seen().dark
    }

    fn default_twin(&self, path: &Path, dark: bool) -> Option<PathBuf> {
        default_twin(&self.defaults_folder(), path, dark)
    }

    fn start(&mut self, key: Key, play: &Play, displays: &[String], at: i64) {
        let on = Targets {
            displays: displays.to_vec(),
            span: play.span,
        };
        let w = &mut self.w;
        let player = if let Some(shown) = &play.scene {
            // The engine counts in the desktop's units; the picture needs pixels.
            let on_these = w.displays().into_iter();
            let on_these = on_these.filter(|d| displays.contains(&d.id));
            let scale = on_these.map(|d| d.scale).fold(1.0, f32::max);
            let all = Display {
                id: String::new(),
                name: String::new(),
                area: shown.area,
                work_area: shown.work,
                refresh: 0,
                scale,
                primary: false,
            };
            let seen = self.watcher.seen();
            let setup = SceneSetup {
                scene: shown.scene,
                size: picture_size(heads::pixels(&all)),
                area: shown.area,
                work: shown.work,
                dark: seen.dark,
                reduced_motion: seen.reduced_motion,
                bare: false,
            };
            ScenePlayer::start(w, setup, on.clone()).map(Player::Scene)
        } else if play.gif {
            Gif::start(w, &play.path, on.clone(), (play.fit, play.speed), at).map(Player::Gif)
        } else {
            let waker = self.mailbox.waker.clone();
            Video::start(&play.path, on.clone(), options(play), at, waker).map(Player::Video)
        };
        match player {
            Ok(player) => {
                self.sessions.insert(key, Session { player, on });
            }
            Err(why) => {
                let event = VideoEvent::Failed(why);
                self.mailbox.post(News::Played(key, event));
            }
        }
    }

    fn set_displays(&mut self, key: Key, displays: &[String]) {
        if let Some(session) = self.sessions.get_mut(&key) {
            session.on.displays = displays.to_vec();
        }
        self.draw_on_targets(key);
    }

    fn set_volume(&mut self, key: Key, play: &Play) {
        // Only videos have sound.
        if let Some(Player::Video(video)) = self.sessions.get_mut(&key).map(|s| &mut s.player) {
            let result = video.set_options(&mut self.w, options(play));
            self.note(result);
        }
    }

    fn hold(&mut self, key: Key) {
        match self.sessions.get_mut(&key).map(|s| &mut s.player) {
            Some(Player::Video(video)) => video.hold(),
            Some(Player::Gif(gif)) => gif.hold(),
            Some(Player::Scene(scene)) => scene.hold(),
            None => {}
        }
    }

    fn resume(&mut self, key: Key) {
        match self.sessions.get_mut(&key).map(|s| &mut s.player) {
            Some(Player::Video(video)) => video.resume(),
            Some(Player::Gif(gif)) => gif.resume(),
            Some(Player::Scene(scene)) => {
                let result = scene.resume(&mut self.w);
                self.tell(key, result);
            }
            None => {}
        }
    }

    fn end(&mut self, key: Key) -> i64 {
        match self.sessions.remove(&key).map(|s| s.player) {
            Some(Player::Video(video)) => video.position(),
            Some(Player::Gif(gif)) => gif.position(),
            Some(Player::Scene(_)) | None => 0,
        }
    }

    fn hide(&mut self, display: &str) {
        let result = self.w.hide(display);
        self.note(result);
    }

    fn rest(&mut self, display: &str, visible: bool) {
        if !visible {
            let result = self.w.rest(display);
            self.note(result);
            return;
        }
        // Videos and GIFs leave their picture by themselves.
        let mut sessions = self.sessions.values_mut();
        let shows = |s: &&mut Session| s.on.displays.iter().any(|d| d == display);
        if let Some(Player::Scene(scene)) = sessions.find(shows).map(|s| &mut s.player)
            && let Err(e) = scene.leave_picture(&mut self.w, display)
        {
            tracing::warn!("the scene's last picture was not kept: {e}");
        }
    }

    // The wallpaper covers the person's own background without changing it, so
    // there is nothing to give a still to, and nothing to put back.
    fn set_still(&mut self, _: &str, _: u64, _: &Path) {}
    fn restore_background(&mut self) {}
    fn set_same_everywhere(&mut self, _: bool) {}

    fn open_window(&mut self, page: &str) {
        // A window that is already open shows the page instead.
        if let Some(server) = &self.server
            && server.windows() > 0
        {
            server.push(&Push::ShowPage(page.to_string()));
            return;
        }
        if self.window.is_some() {
            // Started a moment ago and not connected yet.
            return;
        }
        let program = self.places.program.with_file_name("settings-window");
        let started = std::process::Command::new(&program)
            .arg("--page")
            .arg(page)
            .spawn();
        let mut child = match started {
            Ok(child) => child,
            Err(e) => {
                tracing::warn!("cannot open the settings window: {e}");
                let name = self.app.0.clone();
                // Waits for the desktop's answer, so not on this thread.
                std::thread::spawn(move || {
                    notify(&name, "The settings window could not be opened.");
                });
                return;
            }
        };
        let (pid, mailbox) = (child.id(), self.mailbox.clone());
        // Somebody has to wait for it, or the ended process stays listed.
        let waiting = std::thread::Builder::new()
            .name("settings window".into())
            .spawn(move || {
                let _ = child.wait();
                mailbox.post(News::WindowEnded(pid));
            });
        match waiting {
            Ok(_) => {
                self.window = Some(pid);
                // It does not count as an open app.
                self.watcher
                    .set_ours(i32::try_from(pid).into_iter().collect());
            }
            Err(e) => tracing::warn!("cannot follow the settings window: {e}"),
        }
    }

    fn push(&mut self, state: &State) {
        if let Some(server) = &self.server {
            server.push(&Push::State(Box::new(state.clone())));
        }
    }

    fn save(&mut self, settings: &Settings) {
        if let Err(e) = engine::settings::save(&self.places.settings, settings) {
            tracing::warn!("the settings could not be saved: {e}");
        }
    }

    fn set_start_with_computer(&mut self, on: bool) {
        let app = (self.app.0.as_str(), self.app.1.as_str());
        let (config, program) = (&self.places.config, &self.places.program);
        if let Err(e) = startup::set_start_with_computer(config, app, program, on) {
            tracing::warn!("cannot change starting with the computer: {e}");
        }
    }

    fn quit(&mut self) {
        self.mailbox.post(News::Quit);
    }

    fn start_optimize(&mut self, _: u64, _: &Path, _: Screen, _: Quality) -> Result<(), String> {
        Err("Smaller copies cannot be made on Linux yet.".into())
    }

    fn cancel_optimize(&mut self) {}

    fn push_progress(&mut self, id: u64, percent: u8) {
        if let Some(server) = &self.server {
            server.push(&Push::OptimizeProgress { id, percent });
        }
    }

    fn make_thumbnails(&mut self, library: &[Wallpaper]) {
        let folder = self.places.cache.join("thumbnails");
        let (dark, mailbox) = (self.windows_dark(), self.mailbox.clone());
        let tell = move || mailbox.post(News::Thumbnails);
        self.thumbnailer
            .update(&folder, library, dark, thumbnail::ask, tell);
    }

    fn thumbnails(&self) -> BTreeMap<u64, String> {
        self.thumbnailer.ready()
    }

    // The taskbar look is for Windows only; the window does not offer it here.
    fn windows_build(&self) -> u32 {
        0
    }
    fn front_special(&self) -> Option<Special> {
        None
    }
    fn taskbar_accent(&mut self, _: Option<Appearance>) {}
    fn explorer_attach(&mut self) -> Result<(), String> {
        Err("There is no Windows taskbar here.".into())
    }
    fn taskbar_command(&mut self, _: Command) {}
    fn nudge_taskbar(&mut self) {}
}
