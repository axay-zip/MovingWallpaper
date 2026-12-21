//! The controller's actions, done on the real computer.

use std::collections::BTreeMap;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::mpsc;
use std::sync::{Arc, Mutex};
use std::time::Instant;

use engine::Display;
use engine::estimate::{self, Limits, Screen};
use engine::fit::Shape;
use engine::library::Wallpaper;
use engine::pause::{AppWindow, Computer};
use engine::scene::Scene;
use engine::settings::{Quality, Settings};
use platform_windows::background::{Background, WindowsBackend};
use platform_windows::pipe::Server;
use platform_windows::scene::SceneSetup;
use platform_windows::{DesktopLayer, Session, SessionEvent, SessionOptions, Surface};
use platform_windows::{optimize, probe};
use protocol::{Inspection, Push, State, Usage};
use windows::Win32::Foundation::{HWND, LPARAM, WPARAM};
use windows::Win32::UI::WindowsAndMessaging::{PostMessageW, SW_HIDE, ShowWindow};

use super::{WM_OPTIMIZE, WM_SESSION, WM_STILL, WM_THUMBNAILS};
use crate::controller::{Key, Platform, Play};
use engine::taskbar::{Appearance, Command, PartInit, Special};

/// Where the app keeps its things and what it is called.
pub struct Places {
    pub name: String,
    pub settings: PathBuf,
    /// The app's own folder for the background, logs and the crash guard.
    pub data: PathBuf,
    /// The folder of the program file: the window program and the defaults.
    pub program_dir: PathBuf,
    pub exe: PathBuf,
    /// The app's folder on this computer only: smaller copies go here.
    pub local: PathBuf,
}

/// A still that was made and set, or why not: display, wallpaper, outcome.
pub type StillResult = (String, u64, Result<(), String>);

/// News of a smaller copy, for the window thread.
pub enum OptimizeEvent {
    Progress(u64, u8),
    Done(u64, Result<PathBuf, String>),
}

const NOT_LARGER: &str = "This video is not larger than your screen needs";
/// The longer side of a thumbnail: sharp on a tile at 200% scaling.
const THUMBNAIL_SIDE: u32 = 480;

pub struct Real {
    pub places: Places,
    hwnd: isize,
    started: Instant,
    pub layer: Option<DesktopLayer>,
    surfaces: BTreeMap<String, Surface>,
    sessions: BTreeMap<Key, Session>,
    /// The displays each session draws to, so that they can be given again.
    session_displays: BTreeMap<Key, Vec<String>>,
    /// Session messages, gathered for the window thread.
    pub session_events: Arc<Mutex<Vec<(Key, SessionEvent)>>>,
    /// Results of stills: display, wallpaper, and whether it is set.
    pub still_events: Arc<Mutex<Vec<StillResult>>>,
    background: Arc<Mutex<Background<WindowsBackend>>>,
    still_count: u64,
    pub optimize_events: Arc<Mutex<Vec<OptimizeEvent>>>,
    cancel_copy: Arc<AtomicBool>,
    copying: bool,
    can_encode: Option<bool>,
    /// Wallpaper id to its file and its thumbnail, for the library as last given.
    thumbnail_list: Mutex<BTreeMap<u64, (PathBuf, PathBuf)>>,
    /// Thumbnails waiting to be made: media file, picture file.
    thumbnail_queue: Arc<Mutex<Vec<(PathBuf, PathBuf)>>>,
    pub server: Option<Server>,
    pub quit_requested: bool,
    build: u32,
    /// The scenes of the library by id, for their pictures.
    scenes: Arc<Mutex<BTreeMap<u64, Scene>>>,
    /// Explorer's process id and the connection number it accepted.
    endpoint: Option<(u32, u32)>,
}

/// File name of the Explorer part as installed: versioned, because Explorer
/// keeps an older one loaded until it restarts.
pub fn explorer_part_name() -> String {
    format!("explorer-part-{}.dll", env!("CARGO_PKG_VERSION"))
}

impl Real {
    pub fn new(places: Places, hwnd: isize, server: Option<Server>) -> Real {
        let background = Background::new(WindowsBackend, &places.data.join("background"));
        Real {
            places,
            hwnd,
            started: Instant::now(),
            layer: None,
            surfaces: BTreeMap::new(),
            sessions: BTreeMap::new(),
            session_displays: BTreeMap::new(),
            session_events: Arc::new(Mutex::new(Vec::new())),
            still_events: Arc::new(Mutex::new(Vec::new())),
            background: Arc::new(Mutex::new(background)),
            still_count: 0,
            optimize_events: Arc::new(Mutex::new(Vec::new())),
            cancel_copy: Arc::new(AtomicBool::new(false)),
            copying: false,
            can_encode: None,
            thumbnail_list: Mutex::new(BTreeMap::new()),
            thumbnail_queue: Arc::new(Mutex::new(Vec::new())),
            server,
            quit_requested: false,
            build: platform_windows::taskbar::windows_build(),
            scenes: Arc::new(Mutex::new(BTreeMap::new())),
            endpoint: None,
        }
    }

    /// The size of a display's wallpaper window, if it has one.
    fn surface_size(&self, display: &str) -> Option<(u32, u32)> {
        let a = self.surfaces.get(display)?.area()?;
        Some((
            (a.right - a.left).max(1) as u32,
            (a.bottom - a.top).max(1) as u32,
        ))
    }

    /// What a still of a scene entry is drawn from, at a display's size.
    fn scene_setup(&self, media: &Path, size: Option<(u32, u32)>) -> Option<SceneSetup> {
        let scene = *self.scenes.lock().unwrap().get(&scene_id(media)?)?;
        let size = size.unwrap_or((1920, 1080));
        let area = engine::pause::Area {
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
            dark: platform_windows::theme::apps_dark(),
            reduced_motion: true,
            bare: true,
        })
    }

    /// The Explorer part next to the program: installed name first, then
    /// the name a development build has.
    fn explorer_part(&self) -> Option<PathBuf> {
        [explorer_part_name(), "explorer_part.dll".to_string()]
            .into_iter()
            .map(|n| self.places.program_dir.join(n))
            .find(|p| p.is_file())
    }

    /// Makes one wallpaper window per display, or updates them.
    pub fn sync(&mut self, displays: &[Display]) {
        let Some(layer) = self.layer.as_mut() else {
            return;
        };
        match layer.sync(displays) {
            Ok(list) => {
                self.surfaces = list.into_iter().map(|s| (s.display.clone(), s)).collect();
                // A held picture is redrawn for a moved or resized window only
                // when its session is told again, so every sync tells them all.
                for (key, displays) in &self.session_displays {
                    if let Some(session) = self.sessions.get(key) {
                        session.set_surfaces(self.surfaces_for(displays));
                    }
                }
            }
            Err(e) => tracing::warn!("cannot place the wallpaper windows: {e}"),
        }
    }

    pub fn needs_sync(&self) -> bool {
        self.layer.as_ref().is_some_and(|l| l.needs_sync())
    }

    pub fn layer_alive(&self) -> bool {
        self.layer.as_ref().is_some_and(|l| l.is_alive())
    }

    fn surfaces_for(&self, displays: &[String]) -> Vec<Surface> {
        displays
            .iter()
            .filter_map(|d| self.surfaces.get(d).cloned())
            .collect()
    }

    fn post(&self, message: u32) {
        let _ = unsafe {
            PostMessageW(
                Some(HWND(self.hwnd as *mut _)),
                message,
                WPARAM(0),
                LPARAM(0),
            )
        };
    }

    /// Whether smaller copies can be made here; asked once.
    fn can_encode(&mut self) -> bool {
        *self.can_encode.get_or_insert_with(optimize::can_encode)
    }

    /// The copy has been reported to the controller.
    pub fn copy_done(&mut self) {
        self.copying = false;
    }

    /// Where the installer puts the default wallpapers, beside the program.
    fn defaults_folder(&self) -> PathBuf {
        self.places.program_dir.join("defaults")
    }

    fn thumbnail_folder(&self) -> PathBuf {
        self.places.local.join("thumbnails")
    }

    /// Makes the queued thumbnails one after another, then ends.
    fn start_thumbnail_worker(&self) {
        let (queue, hwnd) = (self.thumbnail_queue.clone(), self.hwnd);
        let scenes = self.scenes.clone();
        let spawned = std::thread::Builder::new()
            .name("thumbnails".into())
            .spawn(move || {
                loop {
                    let Some((media, out)) = queue.lock().unwrap().first().cloned() else {
                        return;
                    };
                    // Written beside, then renamed: the window never sees half a picture.
                    let part = out.with_extension("part");
                    let made = match scene_id(&media)
                        .and_then(|id| scenes.lock().unwrap().get(&id).copied())
                    {
                        Some(scene) => platform_windows::make_scene_picture(
                            thumbnail_setup(scene),
                            &part,
                            THUMBNAIL_SIDE,
                        ),
                        None => platform_windows::make_thumbnail(&media, &part, THUMBNAIL_SIDE),
                    };
                    if made.is_ok() {
                        let _ = std::fs::rename(&part, &out);
                    }
                    let _ = std::fs::remove_file(&part);
                    let mut q = queue.lock().unwrap();
                    q.retain(|(_, o)| *o != out);
                    let more = !q.is_empty();
                    drop(q);
                    let _ = unsafe {
                        PostMessageW(
                            Some(HWND(hwnd as *mut _)),
                            WM_THUMBNAILS,
                            WPARAM(0),
                            LPARAM(0),
                        )
                    };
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

    fn copies_folder(&self) -> PathBuf {
        self.places.local.join("optimized")
    }

    /// Restores the own background; used on quitting and by the uninstaller.
    pub fn restore_now(&mut self) {
        if let Err(e) = self.background.lock().unwrap().restore() {
            tracing::warn!("the own background could not be put back yet: {e:?}");
        }
    }
}

fn options(play: &Play) -> SessionOptions {
    SessionOptions {
        max_fps: play.max_fps,
        speed: play.speed,
        fit: play.fit,
        span: play.span,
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
        platform_windows::watcher::app_windows()
    }

    fn computer(&self) -> Computer {
        platform_windows::watcher::computer_now()
    }

    fn usage(&self) -> Usage {
        probe::usage()
    }

    fn limits(&self) -> Limits {
        // The largest size shown in general is the one for the commonest codec.
        probe::limits("h264")
    }

    fn inspect(&mut self, path: &Path, screens: &[Screen], quality: Quality) -> Option<Inspection> {
        if scene_id(path).is_some() {
            return Some(scene_inspection(screens));
        }
        let media = match probe::describe(path) {
            Ok(media) => media,
            Err(why) => {
                tracing::warn!("{why}: the file is tried when it plays");
                return None;
            }
        };
        let trial = probe::trial(path)
            .inspect_err(|why| tracing::warn!("no trial, so a formula is used: {why}"))
            .ok();
        let estimate = estimate::estimate(&media, screens, trial.as_ref());
        let limits = probe::limits(&media.codec);
        // GIFs are drawn by the program, so whether the card decodes says nothing.
        let hardware = trial
            .as_ref()
            .filter(|_| media.kind != "gif")
            .map(|t| t.hardware);
        let verdict = estimate::verdict(&estimate, &limits, hardware);
        let largest = screens
            .iter()
            .max_by_key(|s| u64::from(s.width) * u64::from(s.height));
        let can_optimize = largest.is_some_and(|s| optimize::target(&media, s, quality).is_some())
            && self.can_encode();
        Some(Inspection {
            media,
            estimate,
            limits,
            hardware,
            verdict,
            can_optimize,
        })
    }

    fn default_wallpaper(&self, shape: Shape, dark: bool) -> Option<PathBuf> {
        let path = self.defaults_folder().join(default_name(shape, dark));
        path.is_file().then_some(path)
    }

    fn windows_dark(&self) -> bool {
        platform_windows::theme::apps_dark()
    }

    fn default_twin(&self, path: &Path, dark: bool) -> Option<PathBuf> {
        if path.parent()? != self.defaults_folder() {
            return None;
        }
        let name = path.file_name()?.to_str()?;
        let shape = [Shape::Wide16x9, Shape::Ultra21x9, Shape::Tall9x16]
            .into_iter()
            .find(|s| [false, true].iter().any(|d| default_name(*s, *d) == name))?;
        let twin = self.defaults_folder().join(default_name(shape, dark));
        twin.is_file().then_some(twin)
    }

    fn start(&mut self, key: Key, play: &Play, displays: &[String], at: i64) {
        let (tx, rx) = mpsc::channel::<SessionEvent>();
        let events = self.session_events.clone();
        let hwnd = self.hwnd;
        // Session messages come on a channel; this hands them to the window
        // thread and wakes it. It ends with the session.
        let forward = std::thread::Builder::new()
            .name("session-events".into())
            .spawn(move || {
                while let Ok(event) = rx.recv() {
                    events.lock().unwrap().push((key, event));
                    let _ = unsafe {
                        PostMessageW(Some(HWND(hwnd as *mut _)), WM_SESSION, WPARAM(0), LPARAM(0))
                    };
                }
            });
        if let Err(e) = forward {
            tracing::error!("cannot start a thread for playback messages: {e}");
            return;
        }
        let surfaces = self.surfaces_for(displays);
        let session = match &play.scene {
            Some(shown) => Session::start_scene(
                SceneSetup {
                    scene: shown.scene,
                    size: shown.size,
                    area: shown.area,
                    work: shown.work,
                    dark: platform_windows::theme::apps_dark(),
                    reduced_motion: platform_windows::scene::world::reduced_motion(),
                    bare: false,
                },
                surfaces,
                options(play),
                tx,
            ),
            None => Session::start(&play.path, surfaces, options(play), at, tx),
        };
        self.sessions.insert(key, session);
        self.session_displays.insert(key, displays.to_vec());
    }

    fn set_displays(&mut self, key: Key, displays: &[String]) {
        let surfaces = self.surfaces_for(displays);
        if let Some(s) = self.sessions.get(&key) {
            s.set_surfaces(surfaces);
        }
        self.session_displays.insert(key, displays.to_vec());
    }

    fn set_volume(&mut self, key: Key, play: &Play) {
        if let Some(s) = self.sessions.get(&key) {
            s.set_options(options(play));
        }
    }

    fn hold(&mut self, key: Key) {
        if let Some(s) = self.sessions.get(&key) {
            s.hold();
        }
    }

    fn resume(&mut self, key: Key) {
        if let Some(s) = self.sessions.get(&key) {
            s.resume();
        }
    }

    fn end(&mut self, key: Key) -> i64 {
        self.session_displays.remove(&key);
        match self.sessions.remove(&key) {
            Some(mut s) => s.release(false),
            None => 0,
        }
    }

    fn hide(&mut self, display: &str) {
        if let Some(s) = self.surfaces.get(display) {
            let _ = unsafe { ShowWindow(HWND(s.hwnd as *mut _), SW_HIDE) };
        }
    }

    fn set_still(&mut self, display: &str, wallpaper: u64, media: &Path) {
        // Making a still takes up to a few seconds: done on a worker thread.
        self.still_count += 1;
        let made = self.places.data.join("made").join(format!(
            "still-{}-{}.jpg",
            std::process::id(),
            self.still_count
        ));
        let display_name = display.to_string();
        let scene = self.scene_setup(media, self.surface_size(display));
        let (display, media, background) = (
            display.to_string(),
            media.to_path_buf(),
            self.background.clone(),
        );
        let hwnd = self.hwnd;
        let results = self.still_events.clone();
        let spawned = std::thread::Builder::new()
            .name("still".into())
            .spawn(move || {
                let _ = std::fs::create_dir_all(made.parent().unwrap_or(Path::new(".")));
                let picture = match &scene {
                    Some(setup) => platform_windows::make_scene_picture(*setup, &made, 3840),
                    None => platform_windows::make_still(&media, &made),
                };
                let result = match picture {
                    Ok(()) => match background.lock().unwrap().set_still(&display, &made) {
                        Ok(_) => Ok(()),
                        Err(e) => {
                            tracing::warn!("the still was not set: {e:?}");
                            Err(e.sentence())
                        }
                    },
                    Err(e) => {
                        tracing::warn!("no still could be made: {e}");
                        Err(format!("{}.", e.trim_end_matches('.')))
                    }
                };
                let _ = std::fs::remove_file(&made);
                results.lock().unwrap().push((display, wallpaper, result));
                let _ = unsafe {
                    PostMessageW(Some(HWND(hwnd as *mut _)), WM_STILL, WPARAM(0), LPARAM(0))
                };
            });
        if let Err(e) = spawned {
            tracing::warn!("cannot start making a still: {e}");
            self.still_events.lock().unwrap().push((
                display_name,
                wallpaper,
                Err("The still could not be made.".into()),
            ));
            self.post(WM_STILL);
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
        let program = self.places.program_dir.join("settings-window.exe");
        if !program.is_file() {
            tracing::warn!("the settings window is not installed yet");
            return;
        }
        if let Err(e) = std::process::Command::new(&program)
            .arg("--page")
            .arg(page)
            .spawn()
        {
            tracing::warn!("cannot open the settings window: {e}");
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
        if let Err(e) = platform_windows::startup::set_start_with_computer(
            &self.places.name,
            &self.places.exe,
            on,
        ) {
            tracing::warn!("cannot change starting with the computer: {e}");
        }
    }

    fn start_optimize(
        &mut self,
        id: u64,
        path: &Path,
        screen: Screen,
        quality: Quality,
    ) -> Result<(), String> {
        if self.copying {
            return Err("A smaller copy is already being made.".into());
        }
        let media = probe::describe(path)?;
        let t = optimize::target(&media, &screen, quality).ok_or(NOT_LARGER)?;
        if !self.can_encode() {
            return Err(optimize::NO_ENCODER.into());
        }
        let folder = self.copies_folder();
        std::fs::create_dir_all(&folder)
            .map_err(|_| "The folder for smaller copies cannot be made")?;
        remove_leftovers(&folder);
        let dst = free_name(&folder, path, (t.0, t.1));
        self.cancel_copy.store(false, Ordering::Relaxed);
        let (src, events, cancel, hwnd) = (
            path.to_path_buf(),
            self.optimize_events.clone(),
            self.cancel_copy.clone(),
            self.hwnd,
        );
        let tell = move |events: &Mutex<Vec<OptimizeEvent>>, e| {
            events.lock().unwrap().push(e);
            let _ = unsafe {
                PostMessageW(
                    Some(HWND(hwnd as *mut _)),
                    WM_OPTIMIZE,
                    WPARAM(0),
                    LPARAM(0),
                )
            };
        };
        std::thread::Builder::new()
            .name("smaller copy".into())
            .spawn(move || {
                let progress = |p| tell(&events, OptimizeEvent::Progress(id, p));
                let result = optimize::optimize(&src, &dst, t, progress, &cancel).map(|()| dst);
                if let Err(why) = &result {
                    tracing::warn!("no smaller copy: {why}");
                }
                tell(&events, OptimizeEvent::Done(id, result));
            })
            .map_err(|_| "The smaller copy could not be started")?;
        self.copying = true;
        Ok(())
    }

    fn cancel_optimize(&mut self) {
        self.cancel_copy.store(true, Ordering::Relaxed);
    }

    fn make_thumbnails(&mut self, library: &[Wallpaper]) {
        let folder = self.thumbnail_folder();
        if std::fs::create_dir_all(&folder).is_err() {
            tracing::warn!("the folder for thumbnails cannot be made");
            return;
        }
        *self.scenes.lock().unwrap() = library
            .iter()
            .filter_map(|w| Some((w.id, w.scene()?)))
            .collect();
        let dark = platform_windows::theme::apps_dark();
        let wanted: BTreeMap<u64, (PathBuf, PathBuf)> = library
            .iter()
            .filter(|w| w.is_supported())
            .map(|w| (w.id, (w.path.clone(), folder.join(thumbnail_name(w, dark)))))
            .collect();
        // Pictures of wallpapers that are gone, or whose file changed.
        let keep: Vec<&PathBuf> = wanted.values().map(|(_, t)| t).collect();
        if let Ok(entries) = std::fs::read_dir(&folder) {
            for entry in entries.flatten() {
                // A picture being written is the worker's to finish.
                let writing = entry.path().extension().is_some_and(|e| e == "part");
                if !writing && !keep.contains(&&entry.path()) {
                    let _ = std::fs::remove_file(entry.path());
                }
            }
        }
        *self.thumbnail_list.lock().unwrap() = wanted.clone();
        let missing: Vec<(PathBuf, PathBuf)> =
            wanted.into_values().filter(|(_, t)| !t.is_file()).collect();
        if missing.is_empty() {
            return;
        }
        let mut queue = self.thumbnail_queue.lock().unwrap();
        let start = queue.is_empty();
        queue.extend(missing);
        if start {
            drop(queue);
            self.start_thumbnail_worker();
        }
    }

    fn thumbnails(&self) -> BTreeMap<u64, String> {
        self.thumbnail_list
            .lock()
            .unwrap()
            .iter()
            .filter(|(_, (_, thumb))| thumb.is_file())
            .map(|(id, (_, thumb))| (*id, thumb.to_string_lossy().into_owned()))
            .collect()
    }

    fn push_progress(&mut self, id: u64, percent: u8) {
        if let Some(server) = &self.server {
            server.push(&Push::OptimizeProgress { id, percent });
        }
    }

    fn quit(&mut self) {
        // A copy being made is left unfinished; its part is removed next time.
        self.cancel_copy.store(true, Ordering::Relaxed);
        self.quit_requested = true;
        self.post(super::WM_QUIT_APP);
    }

    fn windows_build(&self) -> u32 {
        self.build
    }

    fn front_special(&self) -> Option<Special> {
        platform_windows::taskbar::front_special()
    }

    fn taskbar_accent(&mut self, look: Option<Appearance>) {
        for bar in platform_windows::taskbar::bars() {
            let result = match &look {
                Some(a) => platform_windows::taskbar::accent_apply(bar, a),
                None => {
                    platform_windows::taskbar::accent_reset(bar);
                    Ok(())
                }
            };
            if let Err(e) = result {
                tracing::warn!("taskbar look not applied: {e}");
            }
        }
    }

    fn explorer_attach(&mut self) -> Result<(), String> {
        let dll = self
            .explorer_part()
            .ok_or("The part that works inside Explorer is not installed.")?;
        let pid = platform_windows::taskbar::explorer_pid().ok_or("Explorer is not running.")?;
        let known = self.endpoint.filter(|(p, _)| *p == pid).map(|(_, n)| n);
        let init = PartInit {
            version: env!("CARGO_PKG_VERSION").into(),
            core_pid: std::process::id(),
            core_window: self.hwnd,
        };
        let n = platform_windows::taskbar::explorer_attach(&dll, &init, known)?;
        tracing::info!("connected to Explorer {pid} as {n}");
        self.endpoint = Some((pid, n));
        Ok(())
    }

    fn taskbar_command(&mut self, c: Command) {
        platform_windows::taskbar::send_command(c);
    }

    fn set_same_everywhere(&mut self, on: bool) {
        if let Ok(mut b) = self.background.lock() {
            b.set_same_everywhere(on);
        }
    }

    fn nudge_taskbar(&mut self) {
        if let Err(e) = platform_windows::taskbar::nudge(self.hwnd) {
            tracing::warn!("could not nudge the taskbar: {e}");
        }
    }
}

/// Parts of copies that were never finished, as the app was ended meanwhile.
fn remove_leftovers(folder: &Path) {
    let Ok(entries) = std::fs::read_dir(folder) else {
        return;
    };
    for entry in entries.flatten() {
        if entry.path().extension().is_some_and(|e| e == "partial") {
            let _ = std::fs::remove_file(entry.path());
        }
    }
}

/// `name 1920x1080.mp4` after the original, with a number if that is taken.
fn free_name(folder: &Path, original: &Path, size: (u32, u32)) -> PathBuf {
    let stem = original
        .file_stem()
        .map_or_else(|| "video".into(), |s| s.to_string_lossy().into_owned());
    let base = format!("{stem} {}x{}", size.0, size.1);
    (1..)
        .map(|n| {
            let name = if n == 1 {
                format!("{base}.mp4")
            } else {
                format!("{base} ({n}).mp4")
            };
            folder.join(name)
        })
        .find(|p| !p.exists())
        .expect("some number is free")
}

/// `<id>-<hash of the file name>.jpg`: a changed file gets a new picture.
/// A scene's thumbnail changes with its options and with light or dark.
fn thumbnail_name(w: &Wallpaper, dark: bool) -> String {
    let mut key = w.path.to_string_lossy().to_lowercase();
    if let Some(scene) = w.scene() {
        key.push_str(&format!("{scene:?}{dark}"));
    }
    // FNV-1a: stable across versions, unlike the standard hasher.
    let mut hash: u64 = 0xcbf2_9ce4_8422_2325;
    for byte in key.bytes() {
        hash ^= u64::from(byte);
        hash = hash.wrapping_mul(0x0100_0000_01b3);
    }
    format!("{}-{hash:016x}.jpg", w.id)
}

/// The library id of a scene entry, from its path `scene:<word>-<id>`.
fn scene_id(path: &Path) -> Option<u64> {
    let text = path.to_str()?.strip_prefix("scene:")?;
    text.rsplit_once('-')?.1.parse().ok()
}

/// A scene as a 16:9 tile shows it.
fn thumbnail_setup(scene: Scene) -> SceneSetup {
    let area = engine::pause::Area {
        left: 0,
        top: 0,
        right: 1920,
        bottom: 1080,
    };
    SceneSetup {
        scene,
        size: (1920, 1080),
        area,
        work: area,
        dark: platform_windows::theme::apps_dark(),
        reduced_motion: true,
        bare: false,
    }
}

fn scene_inspection(screens: &[Screen]) -> Inspection {
    let estimate = estimate::scene_estimate(screens);
    let limits = probe::limits("scene");
    let verdict = estimate::verdict(&estimate, &limits, Some(true));
    Inspection {
        media: engine::estimate::Media {
            width: estimate.size.0,
            height: estimate.size.1,
            fps: 1.0,
            codec: "scene".into(),
            ten_bit: false,
            file_bytes: 0,
            kind: "scene".into(),
        },
        estimate,
        limits,
        hardware: Some(true),
        verdict,
        can_optimize: false,
    }
}

/// `default-16x9-dawn.mp4` and so on, as `make-defaults` writes them.
fn default_name(shape: Shape, dark: bool) -> String {
    let tag = match shape {
        Shape::Wide16x9 => "16x9",
        Shape::Ultra21x9 => "21x9",
        Shape::Tall9x16 => "9x16",
    };
    format!("default-{tag}-{}.mp4", if dark { "dusk" } else { "dawn" })
}

#[cfg(test)]
mod tests {
    use super::*;
    use engine::library::Fit;
    use engine::scene::{ClockOptions, Face};

    fn entry(kind: &str, path: &str, scene: Option<Scene>) -> Wallpaper {
        Wallpaper {
            id: 3,
            kind: kind.into(),
            path: path.into(),
            fit: Fit::default(),
            speed: 1.0,
            volume: 0.0,
            scene,
        }
    }

    #[test]
    fn scene_ids_from_paths() {
        assert_eq!(scene_id(Path::new("scene:clock-3")), Some(3));
        assert_eq!(scene_id(Path::new("scene:calendar-12")), Some(12));
        assert_eq!(scene_id(Path::new("C:\\videos\\clock-3.mp4")), None);
        assert_eq!(scene_id(Path::new("scene:clock")), None);
    }

    #[test]
    fn scene_thumbnails_follow_options_and_mode() {
        let clock = Scene::Clock(ClockOptions::default());
        let analogue = Scene::Clock(ClockOptions {
            face: Face::Analogue,
            ..ClockOptions::default()
        });
        let a = entry("scene", "scene:clock-3", Some(clock));
        let b = entry("scene", "scene:clock-3", Some(analogue));
        assert_ne!(thumbnail_name(&a, false), thumbnail_name(&b, false));
        assert_ne!(thumbnail_name(&a, false), thumbnail_name(&a, true));
        let video = entry("video", "C:\\v.mp4", None);
        assert_eq!(thumbnail_name(&video, false), thumbnail_name(&video, true));
    }
}
