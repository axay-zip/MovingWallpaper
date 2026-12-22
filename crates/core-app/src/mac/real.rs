//! The controller's actions, done on a Mac. All of it on the main thread;
//! pictures for stills and thumbnails are made on threads of their own.

use std::collections::BTreeMap;
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex};
use std::time::Instant;

use engine::Display;
use engine::estimate::{self, Limits, Screen};
use engine::fit::Shape;
use engine::library::Wallpaper;
use engine::pause::{AppWindow, Area, Computer};
use engine::scene::Scene;
use engine::scene::show::{SceneSetup, picture_size};
use engine::settings::{Quality, Settings};
use engine::taskbar::{Appearance, Command, Special};
use platform_macos::app::MainThreadMarker;
use platform_macos::background::{Background, MacBackend};
use platform_macos::channel::Server;
use platform_macos::desktop::Surface;
use platform_macos::geometry::pixels;
use platform_macos::gif::Gif;
use platform_macos::rules::VideoEvent;
use platform_macos::scene::{ScenePlayer, reduced_motion};
use platform_macos::timer::Timer;
use platform_macos::video::{Video, VideoOptions};
use platform_macos::watcher::Watcher;
use platform_macos::{probe, startup, still, theme};
use protocol::{Inspection, Push, State, Usage};

use super::{News, post};
use crate::controller::{Key, Platform, Play};
use crate::shared::{
    THUMBNAIL_SIDE, Thumbnails, default_name, default_twin, scene_id, scene_inspection,
    thumbnail_setup, tidy_thumbnails,
};

/// How often a starting video is looked at.
const START_LOOK_MS: u64 = 100;
/// After this many looks the window is shown whatever the layer says, and
/// the looks become rare.
const START_LOOKS: u32 = 50;
/// How often a playing one is: a file can still fail later.
const PLAY_LOOK_MS: u64 = 10_000;

/// Where the app keeps its things.
pub struct Places {
    pub settings: PathBuf,
    /// The app's own folder for the background, logs and the crash guard.
    pub data: PathBuf,
    /// What can be made again: thumbnails.
    pub cache: PathBuf,
    /// The folder of the program file.
    pub program_dir: PathBuf,
}

enum Player {
    Video(Video),
    Gif(Gif),
    Scene(ScenePlayer),
}

struct Session {
    player: Player,
    displays: Vec<String>,
    span: Option<Area>,
    held: bool,
    /// Looks since the start or the last change of displays.
    looks: u32,
    next_look: Option<Timer>,
}

pub struct Real {
    mtm: MainThreadMarker,
    places: Places,
    started: Instant,
    surfaces: BTreeMap<String, Surface>,
    displays: Vec<Display>,
    sessions: BTreeMap<Key, Session>,
    pub watcher: Option<Watcher>,
    background: Background<MacBackend>,
    still_count: u64,
    thumbnail_list: Thumbnails,
    /// Thumbnails waiting to be made: media file, picture file.
    thumbnail_queue: Arc<Mutex<Vec<(PathBuf, PathBuf)>>>,
    /// The scenes of the library by id, for their pictures.
    scenes: Arc<Mutex<BTreeMap<u64, Scene>>>,
    server: Option<Server>,
    /// The settings window's process.
    window: Option<u32>,
}

impl Real {
    pub fn new(mtm: MainThreadMarker, places: Places, server: Option<Server>) -> Real {
        let folder = places.data.join("background");
        Real {
            mtm,
            background: Background::new(MacBackend::new(mtm, &folder), &folder),
            places,
            started: Instant::now(),
            surfaces: BTreeMap::new(),
            displays: Vec::new(),
            sessions: BTreeMap::new(),
            watcher: None,
            still_count: 0,
            thumbnail_list: BTreeMap::new(),
            thumbnail_queue: Arc::default(),
            scenes: Arc::default(),
            server,
            window: None,
        }
    }

    /// One wallpaper window per display, made, moved or closed.
    pub fn sync(&mut self, displays: &[Display]) {
        let main_height = displays.iter().find(|d| d.primary).map_or(0.0, |d| {
            // The main display starts at the top left corner of everything.
            f64::from(d.area.bottom)
        });
        self.surfaces
            .retain(|id, _| displays.iter().any(|d| d.id == *id));
        for d in displays {
            match self.surfaces.get_mut(&d.id) {
                Some(surface) => surface.move_to(d.area, main_height),
                None => {
                    let surface = Surface::new(self.mtm, d, main_height);
                    self.surfaces.insert(d.id.clone(), surface);
                }
            }
        }
        self.displays = displays.to_vec();
        // Layers follow the windows' new sizes.
        for key in self.sessions.keys().copied().collect::<Vec<_>>() {
            self.draw_on_surfaces(key);
        }
    }

    /// Tells a session's player which windows are its own, and shows them as
    /// soon as they have a picture.
    fn draw_on_surfaces(&mut self, key: Key) {
        let Some(session) = self.sessions.get_mut(&key) else {
            return;
        };
        for d in &session.displays {
            if let Some(surface) = self.surfaces.get_mut(d) {
                surface.set_span(session.span);
            }
        }
        let surfaces = chosen(&self.surfaces, &session.displays);
        match &mut session.player {
            Player::Video(video) => {
                video.set_surfaces(&surfaces);
                session.looks = 0;
                plan_look(self.mtm, key, session, START_LOOK_MS);
            }
            // These have drawn when the call returns.
            Player::Gif(gif) => {
                gif.set_surfaces(&surfaces);
                show_all(&surfaces);
            }
            Player::Scene(scene) => {
                scene.set_surfaces(&surfaces);
                show_all(&surfaces);
            }
        }
    }

    /// Sees how a video is getting on, shows windows whose picture is ready,
    /// and plans the next look.
    pub fn look(&mut self, key: Key) -> Vec<VideoEvent> {
        let Some(session) = self.sessions.get_mut(&key) else {
            return Vec::new();
        };
        let Player::Video(video) = &mut session.player else {
            return Vec::new();
        };
        let news = video.look();
        let given_up = session.looks >= START_LOOKS;
        let mut waiting = !video.settled();
        for surface in chosen(&self.surfaces, &session.displays) {
            if surface.is_shown() {
                continue;
            }
            if given_up || video.is_ready_on(&surface.display) {
                surface.show();
            } else {
                waiting = true;
            }
        }
        session.looks = session.looks.saturating_add(1);
        if waiting && !given_up {
            plan_look(self.mtm, key, session, START_LOOK_MS);
        } else if session.held {
            session.next_look = None;
        } else {
            plan_look(self.mtm, key, session, PLAY_LOOK_MS);
        }
        news
    }

    fn display(&self, id: &str) -> Option<&Display> {
        self.displays.iter().find(|d| d.id == id)
    }

    /// What a still of a scene entry is drawn from, at a display's size.
    fn scene_still(&self, media: &Path, display: &str) -> Option<SceneSetup> {
        let scene = *self.scenes.lock().unwrap().get(&scene_id(media)?)?;
        let size = self
            .display(display)
            .map_or((1920, 1080), |d| pixels(d.area, d.scale));
        let size = picture_size(size);
        let area = Area {
            left: 0,
            top: 0,
            right: size.0 as i32,
            bottom: size.1 as i32,
        };
        Some(SceneSetup {
            scene,
            size,
            area,
            work: area,
            dark: theme::dark(),
            reduced_motion: true,
            bare: true,
        })
    }

    /// Makes a picture that was made on another thread the background.
    pub fn put_still(
        &mut self,
        display: &str,
        made: Result<PathBuf, String>,
    ) -> Result<(), String> {
        let file = made?;
        let result = self.background.set_still(display, &file).map_err(|e| {
            tracing::warn!("the still was not set: {e:?}");
            e.sentence()
        });
        let _ = std::fs::remove_file(&file);
        result
    }

    /// In the app bundle, or beside the program in a development build.
    fn defaults_folder(&self) -> PathBuf {
        let bundled = self.places.program_dir.join("../Resources/defaults");
        // Paths in the library must stay the same, so without the "..".
        std::fs::canonicalize(bundled).unwrap_or_else(|_| self.places.program_dir.join("defaults"))
    }

    fn window_program(&self) -> Option<PathBuf> {
        [
            "../Helpers/Settings.app/Contents/MacOS/settings-window",
            "settings-window",
        ]
        .into_iter()
        .map(|p| self.places.program_dir.join(p))
        .find(|p| p.is_file())
    }

    /// The settings window was closed.
    pub fn window_ended(&mut self, pid: u32) {
        if self.window == Some(pid) {
            self.window = None;
            self.tell_watcher();
        }
    }

    /// The settings window does not count as an open app.
    fn tell_watcher(&self) {
        if let Some(watcher) = &self.watcher {
            let ours = self.window.and_then(|pid| i32::try_from(pid).ok());
            watcher.set_ours(ours.into_iter().collect());
        }
    }

    /// Makes the queued thumbnails one after another, then ends.
    fn start_thumbnail_worker(&self) {
        let (queue, scenes) = (self.thumbnail_queue.clone(), self.scenes.clone());
        let spawned = std::thread::Builder::new()
            .name("thumbnails".into())
            .spawn(move || {
                loop {
                    let Some((media, out)) = queue.lock().unwrap().first().cloned() else {
                        return;
                    };
                    let scene =
                        scene_id(&media).and_then(|id| scenes.lock().unwrap().get(&id).copied());
                    // Written beside, then renamed: the window never sees half a picture.
                    let part = out.with_extension("part");
                    let made = match scene {
                        Some(scene) => still::make_scene_picture(
                            thumbnail_setup(scene, theme::dark()),
                            &part,
                            THUMBNAIL_SIDE,
                        ),
                        None => still::make_thumbnail(&media, &part, THUMBNAIL_SIDE),
                    };
                    match made {
                        Ok(()) => {
                            let _ = std::fs::rename(&part, &out);
                        }
                        Err(why) => tracing::warn!("no thumbnail: {why}"),
                    }
                    let _ = std::fs::remove_file(&part);
                    let mut waiting = queue.lock().unwrap();
                    waiting.retain(|(_, o)| *o != out);
                    let more = !waiting.is_empty();
                    drop(waiting);
                    post(News::Thumbnails);
                    if !more {
                        return;
                    }
                }
            });
        if let Err(e) = spawned {
            tracing::warn!("cannot start making thumbnails: {e}");
            self.thumbnail_queue.lock().unwrap().clear();
        }
    }

    /// Restores the own background; used on quitting and by hand.
    pub fn restore_now(&mut self) {
        if let Err(e) = self.background.restore() {
            tracing::warn!("the own background could not be put back yet: {e:?}");
        }
    }
}

fn chosen<'a>(surfaces: &'a BTreeMap<String, Surface>, displays: &[String]) -> Vec<&'a Surface> {
    displays.iter().filter_map(|d| surfaces.get(d)).collect()
}

fn show_all(surfaces: &[&Surface]) {
    for surface in surfaces {
        surface.show();
    }
}

fn plan_look(mtm: MainThreadMarker, key: Key, session: &mut Session, wait: u64) {
    session.next_look = Some(Timer::once(mtm, wait, move |mtm| {
        super::handle(mtm, News::Look(key));
    }));
}

fn options(play: &Play) -> VideoOptions {
    VideoOptions {
        speed: play.speed,
        fit: play.fit,
        volume: play.volume,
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
        self.watcher
            .as_ref()
            .map_or_else(Vec::new, |w| w.seen().windows)
    }

    fn computer(&self) -> Computer {
        self.watcher
            .as_ref()
            .map(Watcher::computer)
            .unwrap_or_default()
    }

    fn pixels(&self, d: &Display) -> (u32, u32) {
        pixels(d.area, d.scale)
    }

    fn bars_see_through(&self) -> bool {
        // The menu bar and the Dock always show some of the desktop.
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
        // GIFs are drawn by the program, so whether the chip decodes says nothing.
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
        theme::dark()
    }

    fn default_twin(&self, path: &Path, dark: bool) -> Option<PathBuf> {
        default_twin(&self.defaults_folder(), path, dark)
    }

    fn start(&mut self, key: Key, play: &Play, displays: &[String], at: i64) {
        for d in displays {
            if let Some(surface) = self.surfaces.get_mut(d) {
                surface.set_span(play.span);
            }
        }
        let surfaces = chosen(&self.surfaces, displays);
        let tell = move |event| post(News::Played(key, event));
        let player = if let Some(shown) = &play.scene {
            // The engine counts in points here; the picture needs pixels.
            let scale = self
                .displays
                .iter()
                .filter(|d| displays.contains(&d.id))
                .map(|d| d.scale)
                .fold(1.0, f32::max);
            let setup = SceneSetup {
                scene: shown.scene,
                size: picture_size(pixels(shown.area, scale)),
                area: shown.area,
                work: shown.work,
                dark: theme::dark(),
                reduced_motion: reduced_motion(),
                bare: false,
            };
            ScenePlayer::start(self.mtm, setup, &surfaces, tell).map(Player::Scene)
        } else if play.gif {
            let how = (play.fit, play.speed);
            Gif::start(self.mtm, &play.path, &surfaces, how, at, tell)
                .map(Player::Gif)
                .map_err(|e| e.text)
        } else {
            let video = Video::start(self.mtm, &play.path, &surfaces, options(play), at);
            Ok(Player::Video(video))
        };
        let player = match player {
            Ok(player) => player,
            Err(why) => return post(News::Played(key, VideoEvent::Failed(why))),
        };
        let mut session = Session {
            player,
            displays: displays.to_vec(),
            span: play.span,
            held: false,
            looks: 0,
            next_look: None,
        };
        match session.player {
            Player::Video(_) => plan_look(self.mtm, key, &mut session, START_LOOK_MS),
            Player::Gif(_) | Player::Scene(_) => show_all(&surfaces),
        }
        self.sessions.insert(key, session);
    }

    fn set_displays(&mut self, key: Key, displays: &[String]) {
        if let Some(session) = self.sessions.get_mut(&key) {
            session.displays = displays.to_vec();
        }
        self.draw_on_surfaces(key);
    }

    fn set_volume(&mut self, key: Key, play: &Play) {
        // Only videos have sound.
        if let Some(Player::Video(video)) = self.sessions.get_mut(&key).map(|s| &mut s.player) {
            video.set_options(options(play));
        }
    }

    fn hold(&mut self, key: Key) {
        if let Some(session) = self.sessions.get_mut(&key) {
            session.held = true;
            match &mut session.player {
                Player::Video(video) => video.hold(),
                Player::Gif(gif) => gif.hold(),
                Player::Scene(scene) => scene.hold(),
            }
        }
    }

    fn resume(&mut self, key: Key) {
        if let Some(session) = self.sessions.get_mut(&key) {
            session.held = false;
            match &mut session.player {
                Player::Video(video) => {
                    video.resume();
                    plan_look(self.mtm, key, session, START_LOOK_MS);
                }
                Player::Gif(gif) => gif.resume(),
                Player::Scene(scene) => scene.resume(),
            }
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
        if let Some(surface) = self.surfaces.get(display) {
            surface.hide();
            surface.clear();
        }
    }

    fn set_still(&mut self, display: &str, wallpaper: u64, media: &Path) {
        // Making one takes up to a few seconds: done on a thread of its own.
        self.still_count += 1;
        let name = format!("still-{}-{}.jpg", std::process::id(), self.still_count);
        let made = self.places.data.join("made").join(name);
        let scene = self.scene_still(media, display);
        let (shown_on, media) = (display.to_string(), media.to_path_buf());
        let spawned = std::thread::Builder::new()
            .name("still".into())
            .spawn(move || {
                let _ = std::fs::create_dir_all(made.parent().unwrap_or(Path::new(".")));
                let picture = match scene {
                    Some(setup) => still::make_scene_picture(setup, &made, 3840),
                    None => still::make_still(&media, &made),
                };
                let result = picture.map(|()| made).map_err(|e| {
                    tracing::warn!("no still could be made: {e}");
                    format!("{}.", e.trim_end_matches('.'))
                });
                post(News::Still(shown_on, wallpaper, result));
            });
        if let Err(e) = spawned {
            tracing::warn!("cannot start making a still: {e}");
            let why = Err("The still could not be made.".into());
            post(News::Still(display.to_string(), wallpaper, why));
        }
    }

    fn restore_background(&mut self) {
        self.restore_now();
    }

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
        let Some(program) = self.window_program() else {
            tracing::warn!("the settings window is not installed yet");
            return;
        };
        let started = std::process::Command::new(&program)
            .arg("--page")
            .arg(page)
            .spawn();
        let mut child = match started {
            Ok(child) => child,
            Err(e) => {
                tracing::warn!("cannot open the settings window: {e}");
                return;
            }
        };
        let pid = child.id();
        // Somebody has to wait for it, or the ended process stays listed.
        let waiting = std::thread::Builder::new()
            .name("settings window".into())
            .spawn(move || {
                let _ = child.wait();
                post(News::WindowEnded(pid));
            });
        match waiting {
            Ok(_) => {
                self.window = Some(pid);
                self.tell_watcher();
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
        if let Err(e) = startup::set_start_with_computer(on) {
            tracing::warn!("cannot change starting with the computer: {e}");
        }
    }

    fn quit(&mut self) {
        post(News::Quit);
    }

    fn start_optimize(&mut self, _: u64, _: &Path, _: Screen, _: Quality) -> Result<(), String> {
        Err("Smaller copies cannot be made on a Mac yet.".into())
    }

    fn cancel_optimize(&mut self) {}

    fn push_progress(&mut self, id: u64, percent: u8) {
        if let Some(server) = &self.server {
            server.push(&Push::OptimizeProgress { id, percent });
        }
    }

    fn make_thumbnails(&mut self, library: &[Wallpaper]) {
        let folder = self.places.cache.join("thumbnails");
        if std::fs::create_dir_all(&folder).is_err() {
            tracing::warn!("the folder for thumbnails cannot be made");
            return;
        }
        *self.scenes.lock().unwrap() = library
            .iter()
            .filter_map(|w| Some((w.id, w.scene()?)))
            .collect();
        self.thumbnail_list = tidy_thumbnails(&folder, library, theme::dark());
        let all = self.thumbnail_list.values();
        let missing: Vec<_> = all.filter(|(_, t)| !t.is_file()).cloned().collect();
        if missing.is_empty() {
            return;
        }
        let mut queue = self.thumbnail_queue.lock().unwrap();
        let start = queue.is_empty();
        queue.extend(missing);
        drop(queue);
        if start {
            self.start_thumbnail_worker();
        }
    }

    fn thumbnails(&self) -> BTreeMap<u64, String> {
        self.thumbnail_list
            .iter()
            .filter(|(_, (_, thumb))| thumb.is_file())
            .map(|(id, (_, thumb))| (*id, thumb.to_string_lossy().into_owned()))
            .collect()
    }

    fn set_same_everywhere(&mut self, on: bool) {
        self.background.set_same_everywhere(on);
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
        Err("There is no taskbar on a Mac.".into())
    }
    fn taskbar_command(&mut self, _: Command) {}
    fn nudge_taskbar(&mut self) {}
}
