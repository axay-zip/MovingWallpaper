//! Decides what the wallpaper does. Settings, window events, playback events
//! and requests from the settings window go in; actions on a `Platform` come
//! out. Nothing here touches Windows directly, so all of it can be tested with
//! a fake platform.

use std::collections::{BTreeMap, BTreeSet};
use std::path::{Path, PathBuf};

use engine::estimate::{Limits, Screen, Verdict};
use engine::explorer::{Guard, GuardStep};
use engine::fit::{Shape, nearest_shape};
use engine::library::{Fit, Wallpaper};
use engine::pause::{
    AppWindow, Area, Computer, Decision, Machine, Reason, Step, decide, taskbar_strip_shows,
};
use engine::scene::{Scene, ScenePlay, scene_path, showing};
use engine::settings::{Quality, Settings, Spread};
use engine::taskbar::{
    Appearance, Command, Look, Method, PartStatus, Special, appearance_for, combined, method_for,
    situation, tested, usable,
};
use engine::{Display, plan_changes};
use protocol::{
    ErrorCode, Inspection, Reply, Request, SettingsPatch, State, TaskbarState, TaskbarStatus, Usage,
};

/// Identifies one playback session for the platform.
pub type Key = u64;

/// How a session should play, as far as the controller decides it.
#[derive(Debug, Clone, PartialEq)]
pub struct Play {
    pub path: PathBuf,
    pub gif: bool,
    pub max_fps: Option<f32>,
    pub speed: f32,
    pub fit: Fit,
    /// The whole area one picture is spread over, when spanning displays.
    pub span: Option<Area>,
    /// 0 for every session but the one of the display that is heard.
    pub volume: f32,
    /// For a scene the app draws itself: what and where.
    pub scene: Option<ScenePlay>,
}

/// What the controller needs from the computer. One method per action.
pub trait Platform {
    fn now_ms(&self) -> u64;
    fn exists(&self, path: &Path) -> bool;
    fn app_windows(&self) -> Vec<AppWindow>;
    /// A display's size in pixels. Areas are in pixels too, except on a Mac.
    fn pixels(&self, d: &Display) -> (u32, u32) {
        area_size(d.area)
    }
    /// Whether the wallpaper shows through the system's own bars whatever the
    /// settings say, as it does on a Mac.
    fn bars_see_through(&self) -> bool {
        false
    }
    /// Whether the wallpaper may still show on a display that windows cover,
    /// because many windows there are a little see-through.
    fn shows_through(&self, _: &Display) -> bool {
        false
    }
    /// Whether a paused display keeps its last picture by itself when the
    /// player is freed. Then no still is needed for that.
    fn keeps_last_picture(&self) -> bool {
        false
    }
    fn computer(&self) -> Computer;
    fn usage(&self) -> Usage;
    fn limits(&self) -> Limits;
    /// Costs of a file, or `None` while this version cannot work them out.
    fn inspect(&mut self, path: &Path, screens: &[Screen], quality: Quality) -> Option<Inspection>;
    /// The default wallpaper for a screen of this shape, if it is installed.
    /// The default wallpaper for a screen of this shape, if it is installed:
    /// dawn for Windows' light mode, dusk for its dark mode.
    fn default_wallpaper(&self, shape: Shape, dark: bool) -> Option<PathBuf>;
    /// Whether Windows' apps are set to dark.
    fn windows_dark(&self) -> bool;
    /// If `path` is one of the default wallpapers, the one of them for this
    /// mode (which may be `path` itself).
    fn default_twin(&self, path: &Path, dark: bool) -> Option<PathBuf>;

    /// Starts playing on these displays from `at` (100 ns units).
    fn start(&mut self, key: Key, play: &Play, displays: &[String], at: i64);
    fn set_displays(&mut self, key: Key, displays: &[String]);
    /// Changes only the volume of a playing session.
    fn set_volume(&mut self, key: Key, play: &Play);
    fn hold(&mut self, key: Key);
    fn resume(&mut self, key: Key);
    /// Frees everything, hides the session's windows and returns the position.
    fn end(&mut self, key: Key) -> i64;
    /// Hides the wallpaper window of a display that nothing draws to.
    fn hide(&mut self, display: &str);
    /// The same for a display that is paused for long, which will play again.
    /// `visible`: part of it can be seen, so it keeps its last picture if it
    /// can. Called before the player is freed.
    fn rest(&mut self, display: &str, _visible: bool) {
        self.hide(display);
    }

    /// Makes a still of `wallpaper` the background of `display`; the result
    /// comes back through [`Controller::still_done`].
    fn set_still(&mut self, display: &str, wallpaper: u64, media: &Path);
    fn restore_background(&mut self);
    fn open_window(&mut self, page: &str);
    fn push(&mut self, state: &State);
    fn save(&mut self, settings: &Settings);
    fn set_start_with_computer(&mut self, on: bool);
    fn quit(&mut self);

    /// Starts making a smaller copy of wallpaper `id` for this screen; the
    /// result comes back through [`Controller::optimized`]. An error says
    /// plainly why it cannot start.
    fn start_optimize(
        &mut self,
        id: u64,
        path: &Path,
        screen: Screen,
        quality: Quality,
    ) -> Result<(), String>;
    fn cancel_optimize(&mut self);
    fn push_progress(&mut self, id: u64, percent: u8);

    /// Makes the small pictures of these wallpapers that do not exist yet, in
    /// the background, and removes those of wallpapers no longer listed.
    /// [`Controller::thumbnails_ready`] follows when some are done.
    fn make_thumbnails(&mut self, library: &[Wallpaper]);
    /// The thumbnails made so far, by wallpaper id.
    fn thumbnails(&self) -> BTreeMap<u64, String>;

    /// The Windows build, which decides how the taskbar look is applied.
    fn windows_build(&self) -> u32;
    /// Start, search or Task View, if one is in front.
    fn front_special(&self) -> Option<Special>;
    /// Accent method: the look of every taskbar, `None` for Windows' own.
    fn taskbar_accent(&mut self, look: Option<Appearance>);
    /// Explorer part: asks Windows to load it into the running Explorer.
    fn explorer_attach(&mut self) -> Result<(), String>;
    /// Explorer part: the look every taskbar should show.
    fn taskbar_command(&mut self, c: Command);
    /// Makes the taskbar change once, so the Explorer part can find it.
    fn nudge_taskbar(&mut self);
    /// The person's choice that every virtual desktop shows the same background.
    fn set_same_everywhere(&mut self, on: bool);
}

const NEEDS_TWO_LOSSES: &str = "Explorer stopped twice soon after the app connected to it, \
so the app stopped working inside Explorer. Turn it on again to retry.";
const WRONG_VERSION: &str = "An older version of the app is still inside Explorer. \
Restart Explorer or sign out and in again to use this version.";

/// How the program was started.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Launch {
    /// Opened by the person: shows a window.
    Normal,
    /// Started with the computer: shows nothing.
    Background,
}

/// One message from a session, by its key.
#[derive(Debug, Clone, PartialEq)]
pub enum Played {
    FirstFrame { hardware: bool },
    SurfaceFailed(String),
    Failed(String),
}

/// What each display's wallpaper is doing.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Phase {
    Play,
    Held,
    DecoderReleased,
    AllReleased,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Mode {
    Play,
    Hold,
}

/// The still a display's background shows, or is being given.
struct Still {
    wallpaper: u64,
    /// Set once the still is on the background.
    ready: bool,
    /// When Windows last refused it; it is asked for again a while later,
    /// as the reason (such as a second virtual desktop) may have gone.
    refused_at: Option<u64>,
}

/// How long after a refused still it is asked for again.
const STILL_RETRY_MS: u64 = 60_000;

struct Running {
    key: Key,
    wallpaper: u64,
    play: Play,
    mode: Mode,
    displays: Vec<String>,
}

/// How long the window watcher waits before listing windows, and how often a
/// missing file is looked for.
const MISSING_EVERY_MS: u64 = 30_000;
/// Two failures within this time stop retrying a wallpaper.
const FAILURE_WINDOW_MS: u64 = 60_000;

pub struct Controller<P: Platform> {
    pub platform: P,
    settings: Settings,
    displays: Vec<Display>,
    machines: BTreeMap<String, Machine>,
    phases: BTreeMap<String, Phase>,
    reasons: BTreeMap<String, Reason>,
    paused_by_user: bool,
    computer: Computer,
    sessions: Vec<Running>,
    next_key: Key,
    /// Saved playback positions, by wallpaper id.
    positions: BTreeMap<u64, i64>,
    problems: BTreeMap<u64, String>,
    failures: BTreeMap<u64, Vec<u64>>,
    stopped: BTreeSet<u64>,
    missing: BTreeSet<u64>,
    next_missing_check: Option<u64>,
    /// The still each display's background was given last.
    stills: BTreeMap<String, Still>,
    hidden: BTreeSet<String>,
    /// Of those, the ones that only rest, and whether they are in view.
    resting: BTreeMap<String, bool>,
    /// After repeated crashes no file is opened until the person resumes, in
    /// case a file is what crashes the app.
    safe_mode: bool,
    quitting: bool,
    /// The wallpaper a smaller copy is being made of.
    optimizing: Option<u64>,
    /// Why the last still could not be set.
    still_note: Option<String>,
    taskbar_status: TaskbarStatus,
    /// The accent method has changed the taskbars.
    accent_on: bool,
    /// The Explorer part is loaded in the running Explorer.
    attached: bool,
    /// The last command sent to the Explorer part.
    sent: Option<Command>,
    explorer_guard: Guard,
    /// The version the app was updated from, until the person saw the note.
    updated_from: Option<String>,
    /// The taskbar was nudged for the current connection.
    nudged: bool,
    /// The Explorer part has shown the look since connecting.
    shown: bool,
}

impl<P: Platform> Controller<P> {
    pub fn new(platform: P, settings: Settings, displays: Vec<Display>) -> Self {
        let computer = platform.computer();
        Controller {
            platform,
            settings,
            displays,
            machines: BTreeMap::new(),
            phases: BTreeMap::new(),
            reasons: BTreeMap::new(),
            paused_by_user: false,
            computer,
            sessions: Vec::new(),
            next_key: 1,
            positions: BTreeMap::new(),
            problems: BTreeMap::new(),
            failures: BTreeMap::new(),
            stopped: BTreeSet::new(),
            missing: BTreeSet::new(),
            next_missing_check: None,
            stills: BTreeMap::new(),
            hidden: BTreeSet::new(),
            resting: BTreeMap::new(),
            safe_mode: false,
            quitting: false,
            optimizing: None,
            still_note: None,
            taskbar_status: TaskbarStatus::Off,
            accent_on: false,
            attached: false,
            sent: None,
            explorer_guard: Guard::new(),
            nudged: false,
            shown: false,
            updated_from: None,
        }
    }

    /// A still asked for with `set_still` is on the background (`ok`), or
    /// could not be made or set. A display paused with part of it in view
    /// then rests on the still and frees the player.
    pub fn still_done(&mut self, display: &str, wallpaper: u64, result: Result<(), String>) {
        let ok = result.is_ok();
        match self.stills.get_mut(display) {
            Some(s) if s.wallpaper == wallpaper => {
                s.ready = ok;
                s.refused_at = (!ok).then(|| self.platform.now_ms());
            }
            // An answer for a still that was replaced since.
            _ => return,
        }
        self.still_note = result.err();
        if ok {
            self.refresh();
        } else {
            let state = self.state();
            self.platform.push(&state);
        }
    }

    /// Some thumbnails are done: the window shows them.
    pub fn thumbnails_ready(&mut self) {
        let state = self.state();
        self.platform.push(&state);
    }

    pub fn optimize_progress(&mut self, id: u64, percent: u8) {
        self.platform.push_progress(id, percent);
    }

    /// A smaller copy of `id` is done, failed or was stopped. A finished one
    /// joins the library as its own entry, with the original's choices; it
    /// is not applied, so the person decides.
    pub fn optimized(&mut self, id: u64, result: Result<PathBuf, String>) {
        self.optimizing = None;
        match result {
            Ok(path) => {
                let original = self.wallpaper(id).cloned();
                let copy = self.add_wallpaper(path);
                if let Some(o) = original
                    && let Some(w) = self.settings.library.iter_mut().find(|w| w.id == copy)
                {
                    w.kind = "video".into();
                    w.fit = o.fit;
                    w.speed = o.speed;
                    w.volume = o.volume;
                }
                self.platform.save(&self.settings);
                self.platform.make_thumbnails(&self.settings.library);
            }
            Err(why) if why == engine::library::COPY_STOPPED => {}
            Err(why) => {
                self.problems.insert(id, why);
            }
        }
        let state = self.state();
        self.platform.push(&state);
    }

    fn start_optimize(&mut self, id: u64) -> Reply {
        if self.optimizing.is_some() {
            return Reply::error(ErrorCode::Busy, "A smaller copy is already being made.");
        }
        let Some(w) = self.wallpaper(id).cloned() else {
            return Reply::error(ErrorCode::NotFound, "That wallpaper is not in the library.");
        };
        if !self.present(&w) {
            return Reply::error(
                ErrorCode::NotFound,
                "The file of this wallpaper cannot be found.",
            );
        }
        // The largest display showing it, or the largest of all.
        let showing: Vec<&Display> = self
            .displays
            .iter()
            .filter(|d| self.settings.assigned.get(&d.id) == Some(&id))
            .collect();
        let candidates = if showing.is_empty() {
            self.displays.iter().collect()
        } else {
            showing
        };
        let Some(screen) = candidates
            .into_iter()
            .map(|d| {
                let (width, height) = self.platform.pixels(d);
                Screen { width, height }
            })
            .max_by_key(|s| u64::from(s.width) * u64::from(s.height))
        else {
            return Reply::error(ErrorCode::Failed, "No display was found.");
        };
        let quality = self.settings.quality;
        match self.platform.start_optimize(id, &w.path, screen, quality) {
            Ok(()) => {
                self.optimizing = Some(id);
                self.problems.remove(&id);
                Reply::Done
            }
            Err(why) => Reply::error(ErrorCode::Failed, &why),
        }
    }

    pub fn settings(&self) -> &Settings {
        &self.settings
    }

    /// Starts up. `crashed` holds a reason when earlier runs kept crashing:
    /// then nothing plays until the person resumes.
    pub fn launch(&mut self, how: Launch, crashed: Option<String>) {
        let version = env!("CARGO_PKG_VERSION");
        if self.settings.last_version != version {
            let before = std::mem::replace(&mut self.settings.last_version, version.into());
            // An empty one is a first start, or a version from before this note.
            self.updated_from = (!before.is_empty()).then_some(before);
            self.platform.save(&self.settings);
        }
        self.platform
            .set_start_with_computer(self.settings.start_with_computer);
        self.platform
            .set_same_everywhere(self.settings.same_background_everywhere);
        if let Some(reason) = crashed {
            self.paused_by_user = true;
            self.safe_mode = true;
            self.problems.insert(0, reason);
        }
        if how == Launch::Normal {
            if self.settings.welcome_done {
                self.platform.open_window("library");
            } else {
                self.apply_default();
                self.platform.open_window("welcome");
            }
        }
        if self.place_scenes() {
            self.platform.save(&self.settings);
        }
        // Windows may have changed between light and dark while it was quit.
        self.follow_windows_mode();
        // Only those missing are made, so this is cheap on later starts.
        self.platform.make_thumbnails(&self.settings.library);
        self.refresh();
    }

    /// Windows changed between light and dark: a default wallpaper turns
    /// from dawn to dusk or back. Wallpapers the person chose stay.
    pub fn windows_theme_changed(&mut self) {
        if self.follow_windows_mode() {
            self.platform.make_thumbnails(&self.settings.library);
            self.refresh();
        }
        // Scenes are drawn again in the new colours.
        let scenes: Vec<usize> = (0..self.sessions.len())
            .rev()
            .filter(|i| {
                self.wallpaper(self.sessions[*i].wallpaper)
                    .is_some_and(Wallpaper::is_scene)
            })
            .collect();
        if !scenes.is_empty() {
            for i in scenes {
                let s = self.sessions.remove(i);
                self.stills
                    .retain(|_, still| still.wallpaper != s.wallpaper);
                self.end_session(s);
            }
            self.platform.make_thumbnails(&self.settings.library);
            self.refresh();
        }
        // Windows 10 redraws its taskbar with the new colours.
        if self.accent_on {
            self.update_taskbar(true);
        }
    }

    /// Swaps each default wallpaper for its twin of the current mode. True
    /// if anything changed.
    fn follow_windows_mode(&mut self) -> bool {
        let dark = self.platform.windows_dark();
        let mut changed = false;
        for w in &mut self.settings.library {
            if let Some(twin) = self.platform.default_twin(&w.path, dark)
                && twin != w.path
            {
                w.path = twin;
                changed = true;
            }
        }
        if changed {
            self.platform.save(&self.settings);
        }
        changed
    }

    /// First opening: the default wallpaper on every display, if nothing is
    /// chosen yet and the default is installed.
    fn apply_default(&mut self) {
        if !self.settings.assigned.is_empty() {
            return;
        }
        let Some(primary) = self
            .displays
            .iter()
            .find(|d| d.primary)
            .or(self.displays.first())
        else {
            return;
        };
        let size = area_size(primary.area);
        let dark = self.platform.windows_dark();
        let Some(path) = self.platform.default_wallpaper(nearest_shape(size), dark) else {
            tracing::warn!("the default wallpaper is not installed");
            return;
        };
        let id = self.add_wallpaper(path);
        for d in &self.displays {
            self.settings.assigned.insert(d.id.clone(), id);
        }
        self.platform.save(&self.settings);
    }

    fn next_id(&self) -> u64 {
        self.settings
            .library
            .iter()
            .map(|w| w.id)
            .max()
            .unwrap_or(0)
            + 1
    }

    /// The only clock, calendar or pond: the next start would bring it back.
    fn is_last_scene(&self, id: u64) -> bool {
        let word = |w: &Wallpaper| w.scene().map(|s| s.word());
        let library = &self.settings.library;
        library.iter().find(|w| w.id == id).is_some_and(|own| {
            own.is_scene()
                && !library
                    .iter()
                    .any(|w| w.id != id && w.is_scene() && word(w) == word(own))
        })
    }

    /// The app's own scenes are always in the library, right after the
    /// default wallpaper. Says whether that changed anything.
    fn place_scenes(&mut self) -> bool {
        let before = self.settings.library.clone();
        for scene in Scene::all() {
            let there = |w: &Wallpaper| w.scene().is_some_and(|s| s.word() == scene.word());
            if !self.settings.library.iter().any(there) {
                let id = self.next_id();
                self.settings.library.push(Wallpaper {
                    id,
                    kind: "scene".into(),
                    path: PathBuf::from(scene_path(&scene, id)),
                    fit: Fit::default(),
                    speed: 1.0,
                    volume: 0.0,
                    scene: Some(scene),
                });
            }
        }
        let ours = |w: &Wallpaper| self.platform.default_twin(&w.path, false).is_some();
        // A stable sort: everything else keeps its order.
        let mut library = std::mem::take(&mut self.settings.library);
        library.sort_by_key(|w| match w {
            w if ours(w) => 0,
            w if w.is_scene() => 1,
            _ => 2,
        });
        self.settings.library = library;
        self.settings.library != before
    }

    fn add_wallpaper(&mut self, path: PathBuf) -> u64 {
        if let Some(w) = self.settings.library.iter().find(|w| w.path == path) {
            return w.id;
        }
        let id = self.next_id();
        let gif = path
            .extension()
            .is_some_and(|e| e.eq_ignore_ascii_case("gif"));
        self.settings.library.push(Wallpaper {
            id,
            kind: if gif { "gif" } else { "video" }.into(),
            path,
            fit: Fit::default(),
            speed: 1.0,
            volume: 0.0,
            scene: None,
        });
        id
    }

    /// Other windows changed.
    pub fn windows_changed(&mut self) {
        self.check_missing();
        self.refresh();
    }

    /// The display list changed. Unplugged displays stop, returned ones start.
    pub fn displays_changed(&mut self, displays: Vec<Display>) {
        let changes = plan_changes(&self.displays, &displays);
        for id in changes.removed {
            self.machines.remove(&id);
            self.phases.remove(&id);
            self.reasons.remove(&id);
            self.hidden.remove(&id);
            self.resting.remove(&id);
        }
        self.displays = displays;
        self.check_missing();
        self.refresh();
    }

    pub fn computer_changed(&mut self, computer: Computer) {
        self.computer = computer;
        self.refresh();
    }

    /// Explorer restarted: every wallpaper window is new.
    pub fn desktop_rebuilt(&mut self) {
        for key in self.sessions.drain(..).map(|s| s.key).collect::<Vec<_>>() {
            self.platform.end(key);
        }
        self.hidden.clear();
        self.refresh();
    }

    /// When `tick` must be called next, if at all.
    pub fn next_wake(&self) -> Option<u64> {
        self.machines
            .values()
            .filter_map(Machine::next_check)
            .chain(self.next_missing_check)
            .min()
    }

    pub fn tick(&mut self) {
        let now = self.platform.now_ms();
        if self.next_missing_check.is_some_and(|t| t <= now) {
            self.check_missing();
        }
        self.refresh();
    }

    fn check_missing(&mut self) {
        let now = self.platform.now_ms();
        let back: Vec<u64> = self
            .missing
            .iter()
            .copied()
            .filter(|id| self.wallpaper(*id).is_some_and(|w| self.present(w)))
            .collect();
        for id in back {
            self.missing.remove(&id);
            self.problems.remove(&id);
        }
        self.next_missing_check = (!self.missing.is_empty()).then_some(now + MISSING_EVERY_MS);
    }

    /// A wallpaper's file is there; a scene has none and is always there.
    fn present(&self, w: &Wallpaper) -> bool {
        w.is_scene() || self.platform.exists(&w.path)
    }

    fn wallpaper(&self, id: u64) -> Option<&Wallpaper> {
        self.settings.library.iter().find(|w| w.id == id)
    }

    /// A message from a playing session.
    pub fn played(&mut self, key: Key, event: Played) {
        let Some(index) = self.sessions.iter().position(|s| s.key == key) else {
            return;
        };
        match event {
            Played::FirstFrame { .. } => {}
            Played::SurfaceFailed(display) => {
                // Others go on; with no other surface the session is useless.
                if self.sessions[index].displays.len() > 1 {
                    tracing::warn!("one display cannot show the wallpaper");
                    return;
                }
                let message = format!("The wallpaper cannot be shown on {display}.");
                self.session_failed(index, message);
            }
            Played::Failed(message) => self.session_failed(index, message),
        }
    }

    fn session_failed(&mut self, index: usize, message: String) {
        let s = self.sessions.remove(index);
        for d in &s.displays {
            self.platform.hide(d);
            self.hidden.insert(d.clone());
            self.resting.remove(d);
        }
        let now = self.platform.now_ms();
        let times = self.failures.entry(s.wallpaper).or_default();
        times.retain(|t| now.saturating_sub(*t) < FAILURE_WINDOW_MS);
        times.push(now);
        let repeated = times.len() >= 2;
        let file_gone = self
            .wallpaper(s.wallpaper)
            .is_some_and(|w| !self.present(w));
        if file_gone {
            self.mark_missing(s.wallpaper);
        } else {
            if repeated {
                self.stopped.insert(s.wallpaper);
            }
            self.problems.insert(s.wallpaper, message);
        }
        self.refresh();
    }

    fn mark_missing(&mut self, id: u64) {
        self.missing.insert(id);
        self.problems
            .insert(id, "The file of this wallpaper cannot be found.".into());
        if self.next_missing_check.is_none() {
            self.next_missing_check = Some(self.platform.now_ms() + MISSING_EVERY_MS);
        }
    }

    /// Works out what every display should do now, and makes it so.
    fn refresh(&mut self) {
        if self.quitting {
            return;
        }
        let now = self.platform.now_ms();
        let windows = self.platform.app_windows();
        let see_through = self.taskbar_see_through(&windows);
        for d in &self.displays {
            let mut decision = decide(
                d.work_area,
                &windows,
                &self.computer,
                &self.settings,
                self.paused_by_user,
            );
            // Under a see-through taskbar the wallpaper still shows: keep
            // its picture (the decoder is freed) instead of letting it go.
            if decision
                == (Decision::Pause {
                    reason: Reason::Covered,
                    visible: false,
                })
                && (self.platform.shows_through(d)
                    || see_through && taskbar_strip_shows(d.area, d.work_area, &windows))
            {
                decision = Decision::Pause {
                    reason: Reason::Covered,
                    visible: true,
                };
            }
            match decision {
                Decision::Pause { reason, .. } => {
                    self.reasons.insert(d.id.clone(), reason);
                }
                Decision::Play => {
                    self.reasons.remove(&d.id);
                }
            }
            let machine = self.machines.entry(d.id.clone()).or_default();
            let phase = self.phases.entry(d.id.clone()).or_insert(Phase::Play);
            // A late call may owe several steps; they come one per call.
            for _ in 0..4 {
                match machine.update(decision, now) {
                    Step::None => {}
                    Step::Start => *phase = Phase::Play,
                    Step::Hold => *phase = Phase::Held,
                    Step::ReleaseDecoder => *phase = Phase::DecoderReleased,
                    Step::ReleaseAll => *phase = Phase::AllReleased,
                }
                if machine.next_check().is_none_or(|t| t > now) {
                    break;
                }
            }
        }
        self.arrange();
        self.update_taskbar(false);
        let state = self.state();
        self.platform.push(&state);
    }

    /// The look the taskbar should have for these windows, and the method.
    fn taskbar_look(&self, windows: &[AppWindow]) -> (Method, Appearance) {
        let t = self.settings.taskbar;
        let method = method_for(self.platform.windows_build(), t.explorer_part);
        let front = self.platform.front_special();
        let each: Vec<_> = self
            .displays
            .iter()
            .map(|d| situation(d.work_area, windows, front))
            .collect();
        let mut look = appearance_for(&t, &combined(&each));
        look.look = usable(look.look, method);
        (method, look)
    }

    /// The taskbar shows the desktop behind it now.
    fn taskbar_see_through(&self, windows: &[AppWindow]) -> bool {
        // Off is fine here: the first refresh decides before the look is applied.
        let not_applied = matches!(
            self.taskbar_status,
            TaskbarStatus::NeedsExplorerPart
                | TaskbarStatus::Untested
                | TaskbarStatus::TurnedOff(_)
                | TaskbarStatus::Failed(_)
        );
        if self.platform.bars_see_through() {
            return true;
        }
        if !self.settings.taskbar.on || not_applied {
            return false;
        }
        let (_, look) = self.taskbar_look(windows);
        match look.look {
            Look::Acrylic | Look::Blur => true,
            Look::Clear => look.color >> 24 < 0xFF,
            Look::Normal | Look::Opaque => false,
        }
    }

    /// Works out the taskbar look for what is open now and applies it.
    fn update_taskbar(&mut self, force: bool) {
        let t = self.settings.taskbar;
        if !t.on {
            self.reset_taskbar();
            self.taskbar_status = TaskbarStatus::Off;
            return;
        }
        let windows = self.platform.app_windows();
        let (method, look) = self.taskbar_look(&windows);
        let build = self.platform.windows_build();
        match method {
            Method::Accent => {
                let wanted = (look.look != Look::Normal).then_some(look);
                if wanted.is_some() || self.accent_on || force {
                    self.platform.taskbar_accent(wanted);
                }
                self.accent_on = wanted.is_some();
                self.taskbar_status = TaskbarStatus::On;
            }
            Method::NotHere => {
                self.reset_taskbar();
                if !matches!(self.taskbar_status, TaskbarStatus::TurnedOff(_)) {
                    self.taskbar_status = TaskbarStatus::NeedsExplorerPart;
                }
            }
            Method::ExplorerPart => {
                if !tested(build) && !t.untested_ok {
                    self.reset_taskbar();
                    self.taskbar_status = TaskbarStatus::Untested;
                    return;
                }
                if !self.attached {
                    match self.platform.explorer_attach() {
                        Ok(()) => {
                            self.attached = true;
                            self.sent = None;
                            self.nudged = false;
                            self.shown = false;
                            self.explorer_guard.attached(self.platform.now_ms());
                            self.taskbar_status = TaskbarStatus::Waiting;
                        }
                        Err(e) => {
                            self.taskbar_status = TaskbarStatus::Failed(e);
                            return;
                        }
                    }
                }
                let c = Command::from_appearance(look);
                if force || self.sent != Some(c) {
                    self.platform.taskbar_command(c);
                    self.sent = Some(c);
                }
            }
        }
    }

    /// Puts Windows' own taskbar back, once.
    fn reset_taskbar(&mut self) {
        if self.accent_on {
            self.platform.taskbar_accent(None);
            self.accent_on = false;
        }
        if self.attached && self.sent.is_some_and(|c| c != Command::RESTORE) {
            self.platform.taskbar_command(Command::RESTORE);
            self.sent = Some(Command::RESTORE);
        }
    }

    /// The Explorer part reported: how many taskbar parts show our look.
    pub fn part_status(&mut self, changed: usize, status: isize) {
        if !self.attached {
            return;
        }
        self.shown |= changed > 0;
        if status == PartStatus::Ready as isize {
            // Commands sent before its hook was in place were lost.
            self.update_taskbar(true);
        }
        if !self.shown && !self.nudged && self.settings.taskbar.on {
            self.nudged = true;
            self.platform.nudge_taskbar();
        }
        self.taskbar_status = if status == PartStatus::WrongVersion as isize {
            TaskbarStatus::Failed(WRONG_VERSION.into())
        } else if !self.settings.taskbar.on || self.sent == Some(Command::RESTORE) {
            TaskbarStatus::Off
        } else if changed > 0 {
            TaskbarStatus::On
        } else {
            TaskbarStatus::Waiting
        };
        let state = self.state();
        self.platform.push(&state);
    }

    /// Explorer ended. The part in it is gone; two quick losses after
    /// connecting turn the Explorer part off.
    pub fn explorer_lost(&mut self) {
        if !self.attached {
            return;
        }
        self.attached = false;
        self.sent = None;
        let now = self.platform.now_ms();
        if self.explorer_guard.explorer_lost(now) == GuardStep::TurnOff {
            self.settings.taskbar.explorer_part = false;
            self.platform.save(&self.settings);
            self.taskbar_status = TaskbarStatus::TurnedOff(NEEDS_TWO_LOSSES.into());
        }
    }

    /// Explorer is back: connect again if the look is on.
    pub fn explorer_back(&mut self) {
        self.refresh();
    }

    /// Which wallpaper each group of displays shows.
    fn groups(&self) -> Vec<(u64, Vec<String>)> {
        let mut groups: BTreeMap<u64, Vec<String>> = BTreeMap::new();
        if !self.settings.wallpaper_on {
            return Vec::new();
        }
        if self.settings.spread == Spread::Span {
            let first = self
                .displays
                .iter()
                .find(|d| d.primary)
                .or(self.displays.first())
                .and_then(|d| self.settings.assigned.get(&d.id));
            if let Some(id) = first {
                groups.insert(*id, self.displays.iter().map(|d| d.id.clone()).collect());
            }
        } else {
            for d in &self.displays {
                if let Some(id) = self.settings.assigned.get(&d.id) {
                    groups.entry(*id).or_default().push(d.id.clone());
                }
            }
        }
        groups.into_iter().collect()
    }

    fn arrange(&mut self) {
        let groups = self.groups();
        let wanted: BTreeSet<u64> = groups.iter().map(|g| g.0).collect();
        // Sessions of wallpapers no display shows any more.
        let gone: Vec<usize> = (0..self.sessions.len())
            .rev()
            .filter(|i| !wanted.contains(&self.sessions[*i].wallpaper))
            .collect();
        for i in gone {
            let s = self.sessions.remove(i);
            self.end_session(s);
        }
        let shown: BTreeSet<String> = groups.iter().flat_map(|g| g.1.clone()).collect();
        for d in self
            .displays
            .iter()
            .map(|d| d.id.clone())
            .collect::<Vec<_>>()
        {
            if !shown.contains(&d) {
                self.hide_once(&d);
            }
        }
        for (id, displays) in groups {
            self.arrange_group(id, displays);
        }
    }

    fn hide_once(&mut self, display: &str) {
        let rested = self.resting.remove(display).is_some();
        if self.hidden.insert(display.to_string()) || rested && self.platform.keeps_last_picture() {
            self.platform.hide(display);
        }
    }

    fn rest_once(&mut self, display: &str, visible: bool) {
        let before = self.resting.insert(display.to_string(), visible);
        let new = self.hidden.insert(display.to_string());
        if new || self.platform.keeps_last_picture() && before != Some(visible) {
            self.platform.rest(display, visible);
        }
    }

    fn end_session(&mut self, s: Running) {
        let at = self.platform.end(s.key);
        // A GIF starts again from its first picture: nobody saw where it
        // stopped, and catching up costs seconds.
        self.positions
            .insert(s.wallpaper, if s.play.gif { 0 } else { at });
    }

    fn arrange_group(&mut self, id: u64, displays: Vec<String>) {
        let index = self.sessions.iter().position(|s| s.wallpaper == id);
        let Some(w) = self.wallpaper(id).cloned() else {
            return;
        };
        let blocked = self.safe_mode
            || !w.is_supported()
            || self.stopped.contains(&id)
            || self.missing.contains(&id);
        let phases = self.phases.clone();
        let phase = |d: &String| phases.get(d).copied().unwrap_or(Phase::Play);
        // A display paused long with part of it in view shows its still
        // instead of the last picture: holding that picture costs graphics
        // memory, and keeping it apart from the player leaked.
        // A clock's still has no time on it, so a paused clock is kept.
        let tells_time = w.scene().is_some_and(|s| s.tells_time());
        let keeps = self.platform.keeps_last_picture();
        let on_still = |d: &String| {
            phase(d) == Phase::DecoderReleased
                && !tells_time
                && (keeps
                    || self
                        .stills
                        .get(d)
                        .is_some_and(|s| s.wallpaper == id && s.ready))
        };
        let gone = |d: &String| phase(d) == Phase::AllReleased || on_still(d);
        let live: Vec<String> = displays.iter().filter(|d| !gone(d)).cloned().collect();
        let playing: Vec<String> = live
            .iter()
            .filter(|d| phase(d) == Phase::Play)
            .cloned()
            .collect();
        // Fully released displays show nothing, whether or not the others play on.
        let hide: Vec<String> = displays
            .iter()
            .filter(|d| gone(d) || blocked)
            .cloned()
            .collect();
        for d in &hide {
            if blocked {
                self.hide_once(d);
            } else {
                self.rest_once(d, phase(d) != Phase::AllReleased);
            }
        }
        if blocked || live.is_empty() {
            if let Some(i) = index {
                let s = self.sessions.remove(i);
                for d in &s.displays {
                    if !displays.contains(d) {
                        self.hide_once(d);
                    }
                }
                self.end_session(s);
            }
            if !w.is_supported() && !self.safe_mode {
                self.problems.insert(
                    id,
                    "This kind of wallpaper is not supported by this version.".into(),
                );
            }
            return;
        }
        if index.is_none() && !self.present(&w) {
            self.mark_missing(id);
            for d in &displays {
                self.hide_once(d);
            }
            return;
        }
        let play = self.play_for(&w, &displays);
        let (surfaces, mode) = if playing.is_empty() {
            // Without a still to rest on, the paused player stays loaded.
            (live.clone(), Mode::Hold)
        } else {
            // Paused displays leave the session and keep their last picture.
            (playing, Mode::Play)
        };
        for d in &surfaces {
            self.hidden.remove(d);
            self.resting.remove(d);
        }
        match index {
            None => {
                let key = self.next_key;
                self.next_key += 1;
                let at = self.positions.get(&id).copied().unwrap_or(0);
                self.platform.start(key, &play, &surfaces, at);
                if mode == Mode::Hold {
                    self.platform.hold(key);
                }
                self.sessions.push(Running {
                    key,
                    wallpaper: id,
                    play: play.clone(),
                    mode,
                    displays: surfaces.clone(),
                });
                self.give_stills(id, &w.path, &surfaces);
            }
            Some(i) => {
                let key = self.sessions[i].key;
                let old = &self.sessions[i].play;
                let same_but_volume = Play {
                    volume: play.volume,
                    ..old.clone()
                } == play;
                if !same_but_volume {
                    // Another file, fit or speed: start afresh.
                    let s = self.sessions.remove(i);
                    self.end_session(s);
                    return self.arrange_group(id, displays);
                }
                if old.volume != play.volume {
                    self.platform.set_volume(key, &play);
                    self.sessions[i].play.volume = play.volume;
                }
                if self.sessions[i].displays != surfaces {
                    self.platform.set_displays(key, &surfaces);
                    self.sessions[i].displays = surfaces.clone();
                }
                if self.sessions[i].mode != mode {
                    match mode {
                        Mode::Play => self.platform.resume(key),
                        Mode::Hold => self.platform.hold(key),
                    }
                    self.sessions[i].mode = mode;
                }
                self.give_stills(id, &w.path, &surfaces);
            }
        }
    }

    fn give_stills(&mut self, id: u64, path: &Path, displays: &[String]) {
        if !self.settings.set_still || self.platform.keeps_last_picture() {
            return;
        }
        let now = self.platform.now_ms();
        for d in displays {
            let due = self.stills.get(d).is_none_or(|s| {
                s.wallpaper != id
                    || s.refused_at
                        .is_some_and(|t| now.saturating_sub(t) >= STILL_RETRY_MS)
            });
            if due {
                self.stills.insert(
                    d.clone(),
                    Still {
                        wallpaper: id,
                        ready: false,
                        refused_at: None,
                    },
                );
                self.platform.set_still(d, id, path);
            }
        }
    }

    fn play_for(&self, w: &Wallpaper, displays: &[String]) -> Play {
        let slowest = self
            .displays
            .iter()
            .filter(|d| displays.contains(&d.id))
            .map(|d| d.refresh)
            .filter(|r| *r > 0)
            .min();
        let max_fps = match self.settings.quality {
            Quality::Saver => Some(24.0),
            Quality::Balanced => Some(30.0),
            Quality::Smooth => slowest.map(|r| r as f32),
        };
        let span = (self.settings.spread == Spread::Span)
            .then(|| union(self.displays.iter().map(|d| d.area)))
            .flatten();
        let group: Vec<&Display> = self
            .displays
            .iter()
            .filter(|d| displays.contains(&d.id))
            .collect();
        Play {
            path: w.path.clone(),
            gif: w.kind == "gif",
            max_fps,
            speed: w.speed,
            fit: w.fit,
            span,
            volume: self.volume_for(w, displays),
            scene: w.scene().and_then(|scene| showing(scene, &group, span)),
        }
    }

    /// The wallpaper's volume if it shows on the display that is heard and
    /// that display plays; otherwise 0.
    fn volume_for(&self, w: &Wallpaper, displays: &[String]) -> f32 {
        let Some(heard) = engine::sound::choose_sound(&self.displays, &self.settings) else {
            return 0.0;
        };
        let playing = self.phases.get(&heard).is_none_or(|p| *p == Phase::Play);
        if displays.contains(&heard) && playing {
            w.volume
        } else {
            0.0
        }
    }

    pub fn state(&self) -> State {
        State {
            system: protocol::System::HERE,
            settings: self.settings.clone(),
            displays: self.displays.clone(),
            usage: self.platform.usage(),
            limits: self.platform.limits(),
            paused: self.reasons.clone(),
            problems: self.problems.clone(),
            thumbnails: self.platform.thumbnails(),
            still_note: self.still_note.clone(),
            updated_from: self.updated_from.clone(),
            taskbar: TaskbarState {
                method: method_for(
                    self.platform.windows_build(),
                    self.settings.taskbar.explorer_part,
                ),
                status: self.taskbar_status.clone(),
                build: self.platform.windows_build(),
            },
        }
    }

    /// Answers a request from the settings window.
    pub fn request(&mut self, request: Request) -> Reply {
        match request {
            Request::Hello { .. } | Request::GetState => self.state_reply(),
            Request::AddFiles(paths) => {
                for p in paths {
                    self.add_wallpaper(p);
                }
                self.platform.save(&self.settings);
                self.platform.make_thumbnails(&self.settings.library);
                self.state_reply()
            }
            Request::SeenUpdate => {
                self.updated_from = None;
                self.state_reply()
            }
            Request::Remove(id) => {
                if self.is_last_scene(id) {
                    return Reply::error(
                        ErrorCode::Failed,
                        "This wallpaper comes with the app and stays in the library.",
                    );
                }
                self.settings.library.retain(|w| w.id != id);
                self.settings.assigned.retain(|_, w| *w != id);
                self.forget(id);
                self.platform.save(&self.settings);
                self.platform.make_thumbnails(&self.settings.library);
                self.refresh();
                self.state_reply()
            }
            Request::Inspect { id, displays } => match self.inspect(id, &displays) {
                Ok(Some(i)) => Reply::Inspection(i),
                Ok(None) => not_yet(),
                Err(reply) => *reply,
            },
            Request::Apply {
                id,
                displays,
                confirmed,
            } => self.apply(id, displays, confirmed),
            Request::Clear(displays) => {
                let all = displays.is_empty();
                self.settings
                    .assigned
                    .retain(|d, _| !all && !displays.contains(d));
                self.platform.save(&self.settings);
                self.refresh();
                self.state_reply()
            }
            Request::SetWallpaper(w) => {
                let Some(old) = self.settings.library.iter_mut().find(|o| o.id == w.id) else {
                    return Reply::error(
                        ErrorCode::NotFound,
                        "That wallpaper is not in the library.",
                    );
                };
                // The file and kind stay; only how it plays can change.
                old.fit = w.fit;
                old.speed = w.speed.clamp(0.25, 4.0);
                old.volume = w.volume.clamp(0.0, 1.0);
                // A scene's path names its kind, so only its options change.
                let new = w
                    .scene
                    .filter(|new| old.scene().is_some_and(|o| o.word() == new.word()));
                if let Some(mut new) = new
                    && old.scene != Some(new)
                {
                    new.clamp_values();
                    old.scene = Some(new);
                    self.stills.retain(|_, s| s.wallpaper != w.id);
                    self.platform.make_thumbnails(&self.settings.library);
                }
                self.platform.save(&self.settings);
                self.refresh();
                self.state_reply()
            }
            Request::SetSettings(patch) => {
                self.patch(patch);
                self.platform.save(&self.settings);
                self.refresh();
                self.state_reply()
            }
            Request::Pause(on) => {
                self.paused_by_user = on;
                if !on {
                    self.safe_mode = false;
                    self.problems.remove(&0);
                }
                self.refresh();
                self.state_reply()
            }
            Request::Optimize(id) => self.start_optimize(id),
            Request::CancelOptimize => {
                self.platform.cancel_optimize();
                Reply::Done
            }
            Request::FinishWelcome => {
                self.settings.welcome_done = true;
                self.platform.save(&self.settings);
                Reply::Done
            }
            Request::OpenWindow => {
                self.platform.open_window("library");
                Reply::Done
            }
            Request::Quit => {
                self.quit();
                Reply::Done
            }
        }
    }

    fn state_reply(&self) -> Reply {
        Reply::State(Box::new(self.state()))
    }

    /// Clears what is remembered about a wallpaper that left the library.
    fn forget(&mut self, id: u64) {
        self.problems.remove(&id);
        self.failures.remove(&id);
        self.stopped.remove(&id);
        self.missing.remove(&id);
        self.positions.remove(&id);
        self.stills.retain(|_, s| s.wallpaper != id);
    }

    fn screens(&self, displays: &[String]) -> Vec<Screen> {
        self.displays
            .iter()
            .filter(|d| displays.is_empty() || displays.contains(&d.id))
            .map(|d| {
                let (width, height) = self.platform.pixels(d);
                Screen { width, height }
            })
            .collect()
    }

    fn inspect(&mut self, id: u64, displays: &[String]) -> Result<Option<Inspection>, Box<Reply>> {
        let Some(w) = self.wallpaper(id).cloned() else {
            return Err(Box::new(Reply::error(
                ErrorCode::NotFound,
                "That wallpaper is not in the library.",
            )));
        };
        if !self.present(&w) {
            return Err(Box::new(Reply::error(
                ErrorCode::NotFound,
                "The file of this wallpaper cannot be found.",
            )));
        }
        let screens = self.screens(displays);
        let quality = self.settings.quality;
        Ok(self.platform.inspect(&w.path, &screens, quality))
    }

    fn apply(&mut self, id: u64, displays: Vec<String>, confirmed: bool) -> Reply {
        let inspection = match self.inspect(id, &displays) {
            Ok(i) => i,
            Err(reply) => return *reply,
        };
        // The core checks the verdict itself and does not rely on the window.
        if let Some(i) = inspection {
            match &i.verdict {
                Verdict::CannotRun(why) => return Reply::error(ErrorCode::Failed, why),
                // Answering with the inspection asks the window to confirm.
                Verdict::Heavy(_) if !confirmed => return Reply::Inspection(i),
                _ => {}
            }
        }
        let targets: Vec<String> = if displays.is_empty() {
            self.displays.iter().map(|d| d.id.clone()).collect()
        } else {
            displays
        };
        for d in targets {
            self.settings.assigned.insert(d, id);
        }
        // A fresh choice gets a fresh chance.
        self.stopped.remove(&id);
        self.failures.remove(&id);
        self.problems.remove(&id);
        self.platform.save(&self.settings);
        self.refresh();
        self.state_reply()
    }

    fn patch(&mut self, p: SettingsPatch) {
        let s = &mut self.settings;
        if let Some(v) = p.theme {
            s.theme = v;
        }
        if let Some(v) = p.quality {
            s.quality = v;
        }
        if let Some(v) = p.spread {
            s.spread = v;
        }
        if let Some(v) = p.start_with_computer {
            s.start_with_computer = v;
            self.platform.set_start_with_computer(v);
        }
        if let Some(v) = p.welcome_done {
            s.welcome_done = v;
        }
        if let Some(v) = p.set_still {
            s.set_still = v;
            if !v {
                self.platform.restore_background();
                self.stills.clear();
            }
        }
        if let Some(v) = p.pause_full_screen {
            s.pause_full_screen = v;
        }
        if let Some(v) = p.pause_any_app {
            s.pause_any_app = v;
        }
        if let Some(v) = p.pause_on_battery {
            s.pause_on_battery = v;
        }
        if let Some(v) = p.always_pause_for {
            s.always_pause_for = v.into_iter().map(|n| n.to_lowercase()).collect();
        }
        if let Some(v) = p.sound_display {
            s.sound_display = v;
        }
        if let Some(v) = p.taskbar {
            if v.explorer_part && !s.taskbar.explorer_part {
                // Turned on again by the person: a fresh start for the guard.
                self.explorer_guard = Guard::new();
                if matches!(self.taskbar_status, TaskbarStatus::TurnedOff(_)) {
                    self.taskbar_status = TaskbarStatus::Off;
                }
            }
            s.taskbar = v;
        }
        if let Some(v) = p.same_background_everywhere {
            s.same_background_everywhere = v;
            self.platform.set_same_everywhere(v);
            if v {
                // Stills refused because of the desktops may be set now.
                self.stills.retain(|_, still| still.refused_at.is_none());
            }
        }
        if let Some(v) = p.wallpaper_on {
            s.wallpaper_on = v;
            if !v {
                self.platform.restore_background();
                self.stills.clear();
            }
        }
    }

    /// Stops everything, puts the person's own background back and ends.
    pub fn quit(&mut self) {
        if self.quitting {
            return;
        }
        self.quitting = true;
        self.reset_taskbar();
        for s in std::mem::take(&mut self.sessions) {
            self.platform.end(s.key);
        }
        self.platform.restore_background();
        self.platform.quit();
    }
}

fn not_yet() -> Reply {
    Reply::error(ErrorCode::Unsupported, "This version cannot do that yet.")
}

fn area_size(a: Area) -> (u32, u32) {
    (
        (a.right - a.left).max(0) as u32,
        (a.bottom - a.top).max(0) as u32,
    )
}

fn union(areas: impl Iterator<Item = Area>) -> Option<Area> {
    areas.reduce(|a, b| Area {
        left: a.left.min(b.left),
        top: a.top.min(b.top),
        right: a.right.max(b.right),
        bottom: a.bottom.max(b.bottom),
    })
}

#[cfg(test)]
mod tests;
