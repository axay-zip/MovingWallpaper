use std::cell::Cell;

use super::*;
use engine::estimate::{Estimate, Media};
use engine::taskbar::{Appearance, Command, Look, Method, PartStatus, Special, TaskbarSettings};
use protocol::TaskbarStatus;

/// What the fake platform was asked to do, in order.
#[derive(Debug, Clone, PartialEq)]
enum Call {
    Start(Key, PathBuf, Vec<String>, i64),
    SetDisplays(Key, Vec<String>),
    Hold(Key),
    Resume(Key),
    End(Key),
    Hide(String),
    Still(String),
    Restore,
    Open(String),
    Save,
    StartWithComputer(bool),
    Quit,
    Optimize(u64, PathBuf, Screen, Quality),
    CancelOptimize,
    Progress(u64, u8),
    Volume(Key, f32),
    Thumbnails(Vec<u64>),
    Accent(Option<Appearance>),
    Attach,
    Command(Command),
    Nudge,
    SameEverywhere(bool),
    Rest(String, bool),
}

struct Fake {
    now: Cell<u64>,
    calls: Vec<Call>,
    files: BTreeSet<PathBuf>,
    windows: Vec<AppWindow>,
    verdict: Option<Verdict>,
    /// Whether the defaults are installed: `d-dawn.mp4` and `d-dusk.mp4`.
    default: Option<PathBuf>,
    /// Windows is in dark mode.
    dark: Cell<bool>,
    pushes: usize,
    /// What starting a copy answers.
    optimize: Result<(), String>,
    inspected_with: Option<Quality>,
    /// The volume each session plays at now.
    volumes: BTreeMap<Key, f32>,
    /// Thumbnails that are made.
    thumbs: BTreeMap<u64, String>,
    build: u32,
    front: Option<Special>,
    last_play: Option<Play>,
    attach: Result<(), String>,
    /// As on a Mac: areas in points, and bars the wallpaper shows through.
    mac: bool,
    /// As on Linux: pictures stay by themselves, and show through windows.
    linux: bool,
    /// There, the desktop says that nobody sees the wallpaper.
    unseen: bool,
}

impl Fake {
    fn new() -> Self {
        Fake {
            now: Cell::new(1_000),
            calls: Vec::new(),
            files: [
                PathBuf::from("a.mp4"),
                PathBuf::from("b.mp4"),
                PathBuf::from("d-dawn.mp4"),
                PathBuf::from("d-dusk.mp4"),
            ]
            .into(),
            windows: Vec::new(),
            verdict: None,
            default: Some(PathBuf::from("d")),
            dark: Cell::new(false),
            pushes: 0,
            optimize: Ok(()),
            inspected_with: None,
            volumes: BTreeMap::new(),
            thumbs: BTreeMap::new(),
            build: 19045,
            front: None,
            last_play: None,
            attach: Ok(()),
            mac: false,
            linux: false,
            unseen: false,
        }
    }

    fn taskbar_calls(&self) -> Vec<&Call> {
        self.calls
            .iter()
            .filter(|c| {
                matches!(
                    c,
                    Call::Accent(_) | Call::Attach | Call::Command(_) | Call::Nudge
                )
            })
            .collect()
    }

    fn starts(&self) -> Vec<&Call> {
        self.calls
            .iter()
            .filter(|c| matches!(c, Call::Start(..)))
            .collect()
    }
}

impl Platform for Fake {
    fn pixels(&self, d: &Display) -> (u32, u32) {
        let (w, h) = area_size(d.area);
        if self.mac {
            ((w as f32 * d.scale) as u32, (h as f32 * d.scale) as u32)
        } else {
            (w, h)
        }
    }
    fn bars_see_through(&self) -> bool {
        self.mac
    }
    fn shows_through(&self, _: &Display) -> bool {
        self.linux && !self.unseen
    }
    fn keeps_last_picture(&self) -> bool {
        self.linux
    }
    fn rest(&mut self, display: &str, visible: bool) {
        if self.linux {
            self.calls.push(Call::Rest(display.into(), visible));
        } else {
            self.hide(display);
        }
    }
    fn now_ms(&self) -> u64 {
        self.now.get()
    }
    fn exists(&self, path: &Path) -> bool {
        self.files.contains(path)
    }
    fn app_windows(&self) -> Vec<AppWindow> {
        self.windows.clone()
    }
    fn computer(&self) -> Computer {
        Computer {
            locked: false,
            screen_off: false,
            remote: false,
            on_battery: false,
        }
    }
    fn usage(&self) -> Usage {
        Usage {
            ram: 0,
            graphics: 0,
            cpu: 0.0,
        }
    }
    fn limits(&self) -> Limits {
        limits()
    }
    fn inspect(&mut self, _: &Path, _: &[Screen], quality: Quality) -> Option<Inspection> {
        self.inspected_with = Some(quality);
        self.verdict.clone().map(|verdict| Inspection {
            media: Media {
                width: 3840,
                height: 2160,
                fps: 30.0,
                codec: "h264".into(),
                ten_bit: false,
                file_bytes: 1,
                kind: "video".into(),
            },
            estimate: Estimate {
                ram: 1,
                graphics: 1,
                measured: false,
                size: (3840, 2160),
                decoded_by_card: true,
            },
            limits: limits(),
            hardware: Some(true),
            verdict,
            can_optimize: false,
        })
    }
    fn default_wallpaper(&self, _: Shape, dark: bool) -> Option<PathBuf> {
        let time = if dark { "dusk" } else { "dawn" };
        self.default
            .as_ref()
            .map(|_| PathBuf::from(format!("d-{time}.mp4")))
    }
    fn windows_dark(&self) -> bool {
        self.dark.get()
    }
    fn default_twin(&self, path: &Path, dark: bool) -> Option<PathBuf> {
        let name = path.to_str()?;
        name.starts_with("d-")
            .then(|| PathBuf::from(if dark { "d-dusk.mp4" } else { "d-dawn.mp4" }))
    }
    fn set_volume(&mut self, key: Key, play: &Play) {
        self.calls.push(Call::Volume(key, play.volume));
        self.volumes.insert(key, play.volume);
    }
    fn start(&mut self, key: Key, play: &Play, displays: &[String], at: i64) {
        self.last_play = Some(play.clone());
        self.volumes.insert(key, play.volume);
        self.calls
            .push(Call::Start(key, play.path.clone(), displays.to_vec(), at));
    }
    fn set_displays(&mut self, key: Key, displays: &[String]) {
        self.calls.push(Call::SetDisplays(key, displays.to_vec()));
    }
    fn hold(&mut self, key: Key) {
        self.calls.push(Call::Hold(key));
    }
    fn resume(&mut self, key: Key) {
        self.calls.push(Call::Resume(key));
    }
    fn end(&mut self, key: Key) -> i64 {
        self.calls.push(Call::End(key));
        5_000
    }
    fn hide(&mut self, display: &str) {
        self.calls.push(Call::Hide(display.into()));
    }
    fn set_still(&mut self, display: &str, _: u64, _: &Path) {
        self.calls.push(Call::Still(display.into()));
    }
    fn restore_background(&mut self) {
        self.calls.push(Call::Restore);
    }
    fn open_window(&mut self, page: &str) {
        self.calls.push(Call::Open(page.into()));
    }
    fn push(&mut self, _: &State) {
        self.pushes += 1;
    }
    fn save(&mut self, _: &Settings) {
        self.calls.push(Call::Save);
    }
    fn set_start_with_computer(&mut self, on: bool) {
        self.calls.push(Call::StartWithComputer(on));
    }
    fn quit(&mut self) {
        self.calls.push(Call::Quit);
    }
    fn start_optimize(
        &mut self,
        id: u64,
        path: &Path,
        screen: Screen,
        quality: Quality,
    ) -> Result<(), String> {
        self.calls
            .push(Call::Optimize(id, path.to_path_buf(), screen, quality));
        self.optimize.clone()
    }
    fn cancel_optimize(&mut self) {
        self.calls.push(Call::CancelOptimize);
    }
    fn make_thumbnails(&mut self, library: &[Wallpaper]) {
        self.calls
            .push(Call::Thumbnails(library.iter().map(|w| w.id).collect()));
    }
    fn thumbnails(&self) -> BTreeMap<u64, String> {
        self.thumbs.clone()
    }
    fn push_progress(&mut self, id: u64, percent: u8) {
        self.calls.push(Call::Progress(id, percent));
    }
    fn windows_build(&self) -> u32 {
        self.build
    }
    fn front_special(&self) -> Option<Special> {
        self.front
    }
    fn taskbar_accent(&mut self, look: Option<Appearance>) {
        self.calls.push(Call::Accent(look));
    }
    fn explorer_attach(&mut self) -> Result<(), String> {
        self.calls.push(Call::Attach);
        self.attach.clone()
    }
    fn taskbar_command(&mut self, c: Command) {
        self.calls.push(Call::Command(c));
    }
    fn nudge_taskbar(&mut self) {
        self.calls.push(Call::Nudge);
    }
    fn set_same_everywhere(&mut self, on: bool) {
        self.calls.push(Call::SameEverywhere(on));
    }
}

fn limits() -> Limits {
    Limits {
        ram_total: 32 << 30,
        ram_free: 16 << 30,
        graphics_total: None,
        graphics_free: None,
        shared_memory: false,
        max_size: None,
    }
}

fn area(left: i32, width: i32) -> Area {
    Area {
        left,
        top: 0,
        right: left + width,
        bottom: 1080,
    }
}

fn display(id: &str, left: i32, primary: bool) -> Display {
    Display {
        id: id.into(),
        name: id.into(),
        area: area(left, 1920),
        work_area: area(left, 1920),
        refresh: 60,
        scale: 1.0,
        primary,
    }
}

fn two() -> Vec<Display> {
    vec![display("A", 0, true), display("B", 1920, false)]
}

fn library(settings: &mut Settings, paths: &[&str]) {
    for (i, p) in paths.iter().enumerate() {
        settings.library.push(Wallpaper {
            id: i as u64 + 1,
            kind: "video".into(),
            path: PathBuf::from(p),
            fit: Fit::default(),
            speed: 1.0,
            volume: 0.0,
            scene: None,
        });
    }
}

/// Settings after the welcome, with `a.mp4` (id 1) on every display.
fn playing_settings(displays: &[Display]) -> Settings {
    let mut s = Settings {
        welcome_done: true,
        ..Settings::default()
    };
    library(&mut s, &["a.mp4", "b.mp4"]);
    for d in displays {
        s.assigned.insert(d.id.clone(), 1);
    }
    s
}

fn controller(settings: Settings, displays: Vec<Display>) -> Controller<Fake> {
    Controller::new(Fake::new(), settings, displays)
}

fn full(on: &Display) -> AppWindow {
    AppWindow {
        area: on.work_area,
        program: "editor.exe".into(),
        minimized: false,
        cloaked: false,
        transparent: false,
        ours: false,
    }
}

/// Moves the clock on and lets every timer that is due run.
fn advance(c: &mut Controller<Fake>, ms: u64) {
    let end = c.platform.now.get() + ms;
    while let Some(t) = c.next_wake().filter(|t| *t <= end) {
        c.platform.now.set(t.max(c.platform.now.get()));
        c.tick();
    }
    c.platform.now.set(end);
}

#[test]
fn first_opening_applies_default_and_opens_welcome() {
    let mut c = controller(Settings::default(), two());
    c.launch(Launch::Normal, None);
    let calls = &c.platform.calls;
    assert!(calls.contains(&Call::Open("welcome".into())));
    assert_eq!(
        c.platform.starts(),
        vec![&Call::Start(
            1,
            "d-dawn.mp4".into(),
            vec!["A".into(), "B".into()],
            0
        )]
    );
    assert_eq!(c.settings().assigned.len(), 2);
    assert!(calls.contains(&Call::Save));
}

#[test]
fn first_opening_without_a_default_still_opens_welcome() {
    let mut fake = Fake::new();
    fake.default = None;
    let mut c = Controller::new(fake, Settings::default(), two());
    c.launch(Launch::Normal, None);
    assert!(c.platform.calls.contains(&Call::Open("welcome".into())));
    assert!(c.platform.starts().is_empty());
}

#[test]
fn later_opening_shows_library() {
    let mut c = controller(playing_settings(&two()), two());
    c.launch(Launch::Normal, None);
    assert!(c.platform.calls.contains(&Call::Open("library".into())));
    assert!(!c.platform.calls.contains(&Call::Open("welcome".into())));
    assert_eq!(c.platform.starts().len(), 1);
}

#[test]
fn background_start_is_silent() {
    let mut c = controller(playing_settings(&two()), two());
    c.launch(Launch::Background, None);
    assert!(!c.platform.calls.iter().any(|x| matches!(x, Call::Open(_))));
    assert_eq!(c.platform.starts().len(), 1);
}

#[test]
fn start_with_computer_follows_the_setting() {
    let mut c = controller(playing_settings(&two()), two());
    c.launch(Launch::Background, None);
    assert!(c.platform.calls.contains(&Call::StartWithComputer(true)));
    c.request(Request::SetSettings(SettingsPatch {
        start_with_computer: Some(false),
        ..SettingsPatch::default()
    }));
    assert!(c.platform.calls.contains(&Call::StartWithComputer(false)));
}

#[test]
fn second_copy_asks_the_first_to_open() {
    // The second copy sends OpenWindow through the pipe; the first opens it.
    let mut c = controller(playing_settings(&two()), two());
    c.launch(Launch::Background, None);
    assert_eq!(c.request(Request::OpenWindow), Reply::Done);
    assert!(c.platform.calls.contains(&Call::Open("library".into())));
}

#[test]
fn missing_file_clears_surface_and_reports() {
    let mut c = controller(playing_settings(&two()), two());
    c.platform.files.remove(Path::new("a.mp4"));
    c.launch(Launch::Background, None);
    assert!(c.platform.starts().is_empty());
    assert!(c.platform.calls.contains(&Call::Hide("A".into())));
    assert!(c.platform.calls.contains(&Call::Hide("B".into())));
    assert!(c.state().problems[&1].contains("cannot be found"));
}

#[test]
fn file_returning_resumes() {
    let mut c = controller(playing_settings(&two()), two());
    c.platform.files.remove(Path::new("a.mp4"));
    c.launch(Launch::Background, None);
    // Checked every 30 s while missing; nothing earlier without an event.
    let first = c.next_wake().unwrap();
    assert_eq!(first, 1_000 + MISSING_EVERY_MS);
    c.platform.files.insert("a.mp4".into());
    advance(&mut c, 29_000);
    assert!(c.platform.starts().is_empty());
    advance(&mut c, 2_000);
    assert_eq!(c.platform.starts().len(), 1);
    assert!(!c.state().problems.contains_key(&1));
    // Nothing missing: no more checks.
    assert_eq!(c.next_wake(), None);
}

#[test]
fn file_returning_is_noticed_on_a_window_change() {
    let mut c = controller(playing_settings(&two()), two());
    c.platform.files.remove(Path::new("a.mp4"));
    c.launch(Launch::Background, None);
    c.platform.files.insert("a.mp4".into());
    c.windows_changed();
    assert_eq!(c.platform.starts().len(), 1);
}

#[test]
fn a_file_lost_while_playing_is_missing_not_broken() {
    let mut c = controller(playing_settings(&two()), two());
    c.launch(Launch::Background, None);
    c.platform.files.remove(Path::new("a.mp4"));
    c.played(1, Played::Failed("The file cannot be found.".into()));
    assert!(c.state().problems[&1].contains("cannot be found"));
    c.platform.files.insert("a.mp4".into());
    advance(&mut c, MISSING_EVERY_MS + 1);
    assert_eq!(c.platform.starts().len(), 2);
}

#[test]
fn two_failures_in_a_minute_stop_retrying() {
    let mut c = controller(playing_settings(&two()), two());
    c.launch(Launch::Background, None);
    c.played(1, Played::Failed("The video is damaged.".into()));
    // One failure: tried again at once.
    assert_eq!(c.platform.starts().len(), 2);
    advance(&mut c, 10_000);
    c.played(2, Played::Failed("The video is damaged.".into()));
    assert_eq!(c.platform.starts().len(), 2);
    assert_eq!(c.state().problems[&1], "The video is damaged.");
    c.windows_changed();
    advance(&mut c, 120_000);
    assert_eq!(c.platform.starts().len(), 2);
}

#[test]
fn failures_far_apart_keep_retrying() {
    let mut c = controller(playing_settings(&two()), two());
    c.launch(Launch::Background, None);
    c.played(1, Played::Failed("x".into()));
    advance(&mut c, 61_000);
    c.played(2, Played::Failed("x".into()));
    assert_eq!(c.platform.starts().len(), 3);
}

#[test]
fn applying_again_gives_a_stopped_wallpaper_a_new_chance() {
    let mut c = controller(playing_settings(&two()), two());
    c.launch(Launch::Background, None);
    c.played(1, Played::Failed("x".into()));
    c.played(2, Played::Failed("x".into()));
    c.request(Request::Apply {
        id: 1,
        displays: vec![],
        confirmed: false,
    });
    assert_eq!(c.platform.starts().len(), 3);
}

#[test]
fn two_crashes_start_paused() {
    let mut c = controller(playing_settings(&two()), two());
    c.launch(
        Launch::Background,
        Some("The app stopped unexpectedly twice.".into()),
    );
    assert!(c.platform.starts().is_empty());
    assert_eq!(c.state().paused.get("A"), Some(&Reason::User));
    assert!(c.state().problems[&0].contains("twice"));
    c.request(Request::Pause(false));
    assert_eq!(c.platform.starts().len(), 1);
    assert!(!c.state().problems.contains_key(&0));
}

#[test]
fn quit_restores_background() {
    let mut c = controller(playing_settings(&two()), two());
    c.launch(Launch::Background, None);
    assert_eq!(c.request(Request::Quit), Reply::Done);
    let calls = &c.platform.calls;
    let end = calls.iter().position(|x| *x == Call::End(1)).unwrap();
    let restore = calls.iter().position(|x| *x == Call::Restore).unwrap();
    let quit = calls.iter().position(|x| *x == Call::Quit).unwrap();
    assert!(end < restore && restore < quit);
    // Nothing starts again while quitting.
    c.windows_changed();
    assert_eq!(c.platform.starts().len(), 1);
}

#[test]
fn one_display_pauses_alone() {
    let displays = two();
    let mut c = controller(playing_settings(&displays), displays.clone());
    c.launch(Launch::Background, None);
    c.platform.windows = vec![full(&displays[0])];
    c.windows_changed();
    advance(&mut c, 600);
    // A leaves the session and keeps its picture; B plays on.
    assert!(
        c.platform
            .calls
            .contains(&Call::SetDisplays(1, vec!["B".into()]))
    );
    assert!(!c.platform.calls.contains(&Call::Hold(1)));
    assert_eq!(c.state().paused.get("A"), Some(&Reason::Covered));
    assert_eq!(c.state().paused.get("B"), None);
    // After 10 s A is released fully and hidden; the session goes on.
    advance(&mut c, 10_500);
    assert!(c.platform.calls.contains(&Call::Hide("A".into())));
    assert!(!c.platform.calls.contains(&Call::End(1)));
}

#[test]
fn everything_covered_holds_then_ends() {
    let displays = two();
    let mut c = controller(playing_settings(&displays), displays.clone());
    c.launch(Launch::Background, None);
    c.platform.windows = displays.iter().map(full).collect();
    c.windows_changed();
    advance(&mut c, 600);
    assert!(c.platform.calls.contains(&Call::Hold(1)));
    advance(&mut c, 10_500);
    assert!(c.platform.calls.contains(&Call::End(1)));
    // Uncovered: starts again where it stopped.
    c.platform.windows.clear();
    c.windows_changed();
    advance(&mut c, 600);
    assert_eq!(
        c.platform.starts().last(),
        Some(&&Call::Start(
            2,
            "a.mp4".into(),
            vec!["A".into(), "B".into()],
            5_000
        ))
    );
}

#[test]
fn a_gif_starts_from_its_first_picture_after_a_full_release() {
    let displays = two();
    let mut s = playing_settings(&displays);
    s.library[0].kind = "gif".into();
    let mut c = controller(s, displays.clone());
    c.launch(Launch::Background, None);
    c.platform.windows = displays.iter().map(full).collect();
    c.windows_changed();
    advance(&mut c, 11_100);
    c.platform.windows.clear();
    c.windows_changed();
    advance(&mut c, 600);
    assert!(matches!(
        c.platform.starts().last(),
        Some(Call::Start(2, _, _, 0))
    ));
}

/// Both displays paused by small windows, so part of each wallpaper shows.
fn peek(c: &mut Controller<Fake>, displays: &[Display]) {
    let mut small = full(&displays[0]);
    small.area.right = 500;
    let mut small_b = full(&displays[1]);
    small_b.area.right = small_b.area.left + 500;
    c.platform.windows = vec![small, small_b];
    c.windows_changed();
}

fn peeking() -> (Controller<Fake>, Vec<Display>) {
    let displays = two();
    let mut s = playing_settings(&displays);
    s.pause_any_app = true;
    let mut c = controller(s, displays.clone());
    c.launch(Launch::Background, None);
    (c, displays)
}

#[test]
fn a_visible_pause_rests_on_the_still() {
    let (mut c, displays) = peeking();
    c.still_done("A", 1, Ok(()));
    c.still_done("B", 1, Ok(()));
    peek(&mut c, &displays);
    advance(&mut c, 600);
    assert!(c.platform.calls.contains(&Call::Hold(1)));
    // After 10 s the windows go and the still underneath shows instead.
    advance(&mut c, 10_500);
    assert!(c.platform.calls.contains(&Call::Hide("A".into())));
    assert!(c.platform.calls.contains(&Call::Hide("B".into())));
    assert!(c.platform.calls.contains(&Call::End(1)));
    // Playing again starts where it stopped.
    c.platform.windows.clear();
    c.windows_changed();
    advance(&mut c, 600);
    assert_eq!(
        c.platform.starts().last(),
        Some(&&Call::Start(
            2,
            "a.mp4".into(),
            vec!["A".into(), "B".into()],
            5_000
        ))
    );
}

#[test]
fn a_visible_pause_without_a_still_keeps_the_player() {
    let (mut c, displays) = peeking();
    c.still_done("A", 1, Err("no".into()));
    peek(&mut c, &displays);
    advance(&mut c, 11_100);
    assert!(c.platform.calls.contains(&Call::Hold(1)));
    assert!(!c.platform.calls.contains(&Call::End(1)));
    assert!(!c.platform.calls.contains(&Call::Hide("A".into())));
}

#[test]
fn a_still_that_arrives_late_still_frees_the_player() {
    let (mut c, displays) = peeking();
    peek(&mut c, &displays);
    advance(&mut c, 11_100);
    assert!(!c.platform.calls.contains(&Call::End(1)));
    c.still_done("A", 1, Ok(()));
    // B has no still yet: A goes, B keeps the paused player.
    assert!(c.platform.calls.contains(&Call::Hide("A".into())));
    assert!(
        c.platform
            .calls
            .contains(&Call::SetDisplays(1, vec!["B".into()]))
    );
    assert!(!c.platform.calls.contains(&Call::End(1)));
    c.still_done("B", 1, Ok(()));
    assert!(c.platform.calls.contains(&Call::End(1)));
}

#[test]
fn a_still_of_an_earlier_wallpaper_does_not_count() {
    let (mut c, displays) = peeking();
    c.still_done("A", 1, Ok(()));
    c.still_done("B", 1, Ok(()));
    // Wallpaper 2 on both displays; its still is not ready yet.
    c.request(Request::Apply {
        id: 2,
        displays: vec![],
        confirmed: true,
    });
    c.still_done("A", 1, Ok(()));
    peek(&mut c, &displays);
    advance(&mut c, 11_100);
    assert!(!c.platform.calls.contains(&Call::End(2)));
    assert!(!c.platform.calls.contains(&Call::Hide("A".into())));
}

#[test]
fn a_new_wallpaper_during_a_long_pause_waits_for_its_own_still() {
    let (mut c, displays) = peeking();
    c.still_done("A", 1, Ok(()));
    c.still_done("B", 1, Ok(()));
    peek(&mut c, &displays);
    advance(&mut c, 11_100);
    c.request(Request::Apply {
        id: 2,
        displays: vec!["A".into()],
        confirmed: true,
    });
    // The background still shows wallpaper 1, so A shows the new one, paused.
    assert!(
        c.platform
            .calls
            .contains(&Call::Start(2, "b.mp4".into(), vec!["A".into()], 0))
    );
    assert!(c.platform.calls.contains(&Call::Hold(2)));
    assert!(!c.platform.calls.contains(&Call::End(2)));
    c.still_done("A", 2, Ok(()));
    assert!(c.platform.calls.contains(&Call::End(2)));
}

#[test]
fn going_back_to_a_wallpaper_sets_its_still_again() {
    let mut c = controller(playing_settings(&two()), two());
    c.launch(Launch::Background, None);
    for id in [2, 1] {
        c.request(Request::Apply {
            id,
            displays: vec!["A".into()],
            confirmed: true,
        });
    }
    let on_a = c
        .platform
        .calls
        .iter()
        .filter(|x| **x == Call::Still("A".into()))
        .count();
    assert_eq!(on_a, 3);
}

#[test]
fn span_uses_one_session() {
    let displays = two();
    let mut s = playing_settings(&displays);
    s.spread = Spread::Span;
    s.assigned.insert("B".into(), 2);
    let mut c = controller(s, displays);
    c.launch(Launch::Background, None);
    assert_eq!(
        c.platform.starts(),
        vec![&Call::Start(
            1,
            "a.mp4".into(),
            vec!["A".into(), "B".into()],
            0
        )]
    );
}

#[test]
fn separate_wallpapers_get_separate_sessions() {
    let displays = two();
    let mut s = playing_settings(&displays);
    s.assigned.insert("B".into(), 2);
    let mut c = controller(s, displays);
    c.launch(Launch::Background, None);
    assert_eq!(c.platform.starts().len(), 2);
}

#[test]
fn closing_window_keeps_playing() {
    // Closing the settings window sends nothing; playback is untouched.
    let mut c = controller(playing_settings(&two()), two());
    c.launch(Launch::Normal, None);
    let before = c.platform.calls.len();
    c.windows_changed();
    let after: Vec<_> = c.platform.calls[before..].to_vec();
    assert!(
        after
            .iter()
            .all(|x| !matches!(x, Call::End(_) | Call::Hold(_)))
    );
}

#[test]
fn heavy_needs_confirmation() {
    let mut c = controller(playing_settings(&two()), two());
    c.launch(Launch::Background, None);
    c.platform.verdict = Some(Verdict::Heavy(vec!["It uses a lot of memory.".into()]));
    let first = c.request(Request::Apply {
        id: 2,
        displays: vec!["A".into()],
        confirmed: false,
    });
    assert!(matches!(first, Reply::Inspection(_)));
    assert_eq!(c.settings().assigned["A"], 1);
    let second = c.request(Request::Apply {
        id: 2,
        displays: vec!["A".into()],
        confirmed: true,
    });
    assert!(matches!(second, Reply::State(_)));
    assert_eq!(c.settings().assigned["A"], 2);
}

#[test]
fn cannot_run_is_refused() {
    let mut c = controller(playing_settings(&two()), two());
    c.launch(Launch::Background, None);
    c.platform.verdict = Some(Verdict::CannotRun(
        "It needs more memory than is free.".into(),
    ));
    let reply = c.request(Request::Apply {
        id: 2,
        displays: vec![],
        confirmed: true,
    });
    assert_eq!(
        reply,
        Reply::error(ErrorCode::Failed, "It needs more memory than is free.")
    );
    assert_eq!(c.settings().assigned["A"], 1);
}

#[test]
fn applying_a_missing_file_is_refused() {
    let mut c = controller(playing_settings(&two()), two());
    c.launch(Launch::Background, None);
    c.platform.files.remove(Path::new("b.mp4"));
    let reply = c.request(Request::Apply {
        id: 2,
        displays: vec![],
        confirmed: true,
    });
    assert!(matches!(
        reply,
        Reply::Error {
            code: ErrorCode::NotFound,
            ..
        }
    ));
}

#[test]
fn a_still_is_set_once_per_display_and_wallpaper() {
    let mut c = controller(playing_settings(&two()), two());
    c.launch(Launch::Background, None);
    c.windows_changed();
    let stills: Vec<_> = c
        .platform
        .calls
        .iter()
        .filter(|x| matches!(x, Call::Still(_)))
        .collect();
    assert_eq!(
        stills,
        vec![&Call::Still("A".into()), &Call::Still("B".into())]
    );
}

#[test]
fn turning_stills_off_restores_the_background() {
    let mut c = controller(playing_settings(&two()), two());
    c.launch(Launch::Background, None);
    c.request(Request::SetSettings(SettingsPatch {
        set_still: Some(false),
        ..SettingsPatch::default()
    }));
    assert!(c.platform.calls.contains(&Call::Restore));
}

#[test]
fn an_unplugged_display_stops_and_returns() {
    let displays = two();
    let mut s = playing_settings(&displays);
    s.assigned.insert("B".into(), 2);
    let mut c = controller(s, displays.clone());
    c.launch(Launch::Background, None);
    c.displays_changed(vec![displays[0].clone()]);
    assert!(c.platform.calls.contains(&Call::End(2)));
    c.displays_changed(displays);
    assert_eq!(c.platform.starts().len(), 3);
}

#[test]
fn the_only_surface_failing_ends_the_session() {
    let displays = vec![display("A", 0, true)];
    let mut c = controller(playing_settings(&displays), displays);
    c.launch(Launch::Background, None);
    c.played(1, Played::SurfaceFailed("A".into()));
    assert!(c.platform.calls.contains(&Call::Hide("A".into())));
    assert!(c.state().problems.contains_key(&1));
}

#[test]
fn a_changed_fit_restarts_the_session() {
    let mut c = controller(playing_settings(&two()), two());
    c.launch(Launch::Background, None);
    let mut w = entry(&c, 1);
    w.fit = Fit::Contain;
    c.request(Request::SetWallpaper(w));
    assert!(c.platform.calls.contains(&Call::End(1)));
    assert_eq!(c.platform.starts().len(), 2);
}

#[test]
fn inspect_without_figures_says_not_yet() {
    let mut c = controller(playing_settings(&two()), two());
    c.launch(Launch::Background, None);
    let reply = c.request(Request::Inspect {
        id: 1,
        displays: vec![],
    });
    assert!(matches!(
        reply,
        Reply::Error {
            code: ErrorCode::Unsupported,
            ..
        }
    ));
}

#[test]
fn removing_a_wallpaper_ends_its_session() {
    let mut c = controller(playing_settings(&two()), two());
    c.launch(Launch::Background, None);
    c.request(Request::Remove(1));
    assert!(c.platform.calls.contains(&Call::End(1)));
    assert!(c.settings().assigned.is_empty());
}

#[test]
fn explorer_restart_starts_sessions_again() {
    let mut c = controller(playing_settings(&two()), two());
    c.launch(Launch::Background, None);
    c.desktop_rebuilt();
    assert!(c.platform.calls.contains(&Call::End(1)));
    assert_eq!(c.platform.starts().len(), 2);
}

fn optimize(c: &mut Controller<Fake>, id: u64) -> Reply {
    c.request(Request::Optimize(id))
}

#[test]
fn optimize_makes_a_copy_for_the_largest_display() {
    let mut displays = two();
    displays[1].area = Area {
        left: 1920,
        top: 0,
        right: 1920 + 3840,
        bottom: 2160,
    };
    let mut s = playing_settings(&displays);
    s.quality = Quality::Saver;
    let mut c = controller(s, displays);
    c.launch(Launch::Background, None);
    assert_eq!(optimize(&mut c, 1), Reply::Done);
    assert!(c.platform.calls.contains(&Call::Optimize(
        1,
        "a.mp4".into(),
        Screen {
            width: 3840,
            height: 2160
        },
        Quality::Saver
    )));
    // One at a time.
    assert!(matches!(
        optimize(&mut c, 2),
        Reply::Error {
            code: ErrorCode::Busy,
            ..
        }
    ));
    c.optimize_progress(1, 40);
    assert!(c.platform.calls.contains(&Call::Progress(1, 40)));
    c.request(Request::CancelOptimize);
    assert!(c.platform.calls.contains(&Call::CancelOptimize));
}

#[test]
fn a_finished_copy_joins_the_library_without_being_applied() {
    let mut s = playing_settings(&two());
    s.library[0].fit = Fit::Contain;
    s.library[0].speed = 0.5;
    let mut c = controller(s, two());
    c.launch(Launch::Background, None);
    optimize(&mut c, 1);
    let saves = c
        .platform
        .calls
        .iter()
        .filter(|x| **x == Call::Save)
        .count();
    c.optimized(1, Ok(PathBuf::from("copies/a 1920x1080.mp4")));
    let copy = c.settings().library.last().unwrap().clone();
    assert_eq!(copy.id, 6, "after two videos and three scenes");
    assert_eq!(copy.path, PathBuf::from("copies/a 1920x1080.mp4"));
    assert_eq!(
        (copy.kind.as_str(), copy.fit, copy.speed),
        ("video", Fit::Contain, 0.5)
    );
    assert_eq!(c.settings().assigned["A"], 1);
    let saved = c
        .platform
        .calls
        .iter()
        .filter(|x| **x == Call::Save)
        .count();
    assert_eq!(saved, saves + 1);
    // The next one may start.
    assert_eq!(optimize(&mut c, 2), Reply::Done);
}

#[test]
fn a_failed_copy_is_told_and_a_stopped_one_is_not() {
    let mut c = controller(playing_settings(&two()), two());
    c.launch(Launch::Background, None);
    optimize(&mut c, 1);
    c.optimized(1, Err(engine::library::COPY_STOPPED.into()));
    assert_eq!(c.state().problems.get(&1), None);
    optimize(&mut c, 1);
    c.optimized(
        1,
        Err("There is not enough free disk space for the smaller copy".into()),
    );
    assert_eq!(
        c.state().problems.get(&1).map(String::as_str),
        Some("There is not enough free disk space for the smaller copy")
    );
    assert_eq!(c.settings().library.len(), 5, "no copy joined");
}

#[test]
fn a_copy_that_cannot_start_says_why() {
    let mut c = controller(playing_settings(&two()), two());
    c.launch(Launch::Background, None);
    c.platform.optimize = Err("This video is not larger than your screen needs".into());
    assert_eq!(
        optimize(&mut c, 1),
        Reply::error(
            ErrorCode::Failed,
            "This video is not larger than your screen needs"
        )
    );
    // Not busy afterwards.
    c.platform.optimize = Ok(());
    assert_eq!(optimize(&mut c, 1), Reply::Done);
    assert!(matches!(
        optimize(&mut c, 9),
        Reply::Error {
            code: ErrorCode::Busy,
            ..
        }
    ));
}

#[test]
fn optimizing_an_unknown_or_missing_file_is_refused() {
    let mut c = controller(playing_settings(&two()), two());
    c.launch(Launch::Background, None);
    assert!(matches!(
        optimize(&mut c, 9),
        Reply::Error {
            code: ErrorCode::NotFound,
            ..
        }
    ));
    c.platform.files.remove(Path::new("b.mp4"));
    assert!(matches!(
        optimize(&mut c, 2),
        Reply::Error {
            code: ErrorCode::NotFound,
            ..
        }
    ));
}

#[test]
fn inspecting_passes_the_quality() {
    let mut s = playing_settings(&two());
    s.quality = Quality::Smooth;
    let mut c = controller(s, two());
    c.launch(Launch::Background, None);
    c.request(Request::Inspect {
        id: 1,
        displays: vec![],
    });
    assert_eq!(c.platform.inspected_with, Some(Quality::Smooth));
}

/// Wallpaper 1 (half volume) on A, the primary display; 2 (loud) on B.
fn with_sound() -> Controller<Fake> {
    let displays = two();
    let mut s = playing_settings(&displays);
    s.assigned.insert("B".into(), 2);
    s.library[0].volume = 0.5;
    s.library[1].volume = 0.8;
    let mut c = controller(s, displays);
    c.launch(Launch::Background, None);
    c
}

fn volume(c: &Controller<Fake>, wallpaper: u64) -> Option<f32> {
    let key = c.sessions.iter().find(|s| s.wallpaper == wallpaper)?.key;
    c.platform.volumes.get(&key).copied()
}

#[test]
fn only_the_sound_display_is_heard() {
    let c = with_sound();
    assert_eq!(volume(&c, 1), Some(0.5));
    assert_eq!(volume(&c, 2), Some(0.0));
}

#[test]
fn a_new_volume_does_not_restart_the_picture() {
    let mut c = with_sound();
    let starts = c.platform.starts().len();
    let mut w = entry(&c, 1);
    w.volume = 0.3;
    c.request(Request::SetWallpaper(w));
    assert_eq!(c.platform.starts().len(), starts);
    assert_eq!(volume(&c, 1), Some(0.3));
}

#[test]
fn another_sound_display_moves_the_sound() {
    let mut c = with_sound();
    let starts = c.platform.starts().len();
    c.request(Request::SetSettings(SettingsPatch {
        sound_display: Some(Some("B".into())),
        ..SettingsPatch::default()
    }));
    assert_eq!(c.platform.starts().len(), starts);
    assert_eq!(volume(&c, 1), Some(0.0));
    assert_eq!(volume(&c, 2), Some(0.8));
}

#[test]
fn a_paused_sound_display_is_not_heard() {
    // One wallpaper on both displays; A, the sound display, gets covered.
    let displays = two();
    let mut s = playing_settings(&displays);
    s.library[0].volume = 0.5;
    let mut c = controller(s, displays.clone());
    c.launch(Launch::Background, None);
    assert_eq!(volume(&c, 1), Some(0.5));
    c.platform.windows = vec![full(&displays[0])];
    c.windows_changed();
    advance(&mut c, 600);
    // B plays on, silently.
    assert_eq!(volume(&c, 1), Some(0.0));
    c.platform.windows.clear();
    c.windows_changed();
    advance(&mut c, 600);
    assert_eq!(volume(&c, 1), Some(0.5));
}

fn thumbnail_calls(c: &Controller<Fake>) -> Vec<Vec<u64>> {
    c.platform
        .calls
        .iter()
        .filter_map(|x| match x {
            Call::Thumbnails(ids) => Some(ids.clone()),
            _ => None,
        })
        .collect()
}

#[test]
fn thumbnails_follow_the_library() {
    let mut c = controller(playing_settings(&two()), two());
    c.launch(Launch::Background, None);
    assert_eq!(thumbnail_calls(&c).last(), Some(&vec![3, 4, 5, 1, 2]));
    c.request(Request::AddFiles(vec!["c.mp4".into()]));
    assert_eq!(thumbnail_calls(&c).last(), Some(&vec![3, 4, 5, 1, 2, 6]));
    c.request(Request::Remove(2));
    assert_eq!(thumbnail_calls(&c).last(), Some(&vec![3, 4, 5, 1, 6]));
    c.optimized(1, Ok(PathBuf::from("copies/a 1920x1080.mp4")));
    assert_eq!(thumbnail_calls(&c).last(), Some(&vec![3, 4, 5, 1, 6, 7]));
}

#[test]
fn finished_thumbnails_reach_the_window() {
    let mut c = controller(playing_settings(&two()), two());
    c.launch(Launch::Background, None);
    let pushes = c.platform.pushes;
    c.platform.thumbs.insert(1, "thumbnails\\1.jpg".into());
    c.thumbnails_ready();
    assert_eq!(c.platform.pushes, pushes + 1);
    assert_eq!(
        c.state().thumbnails.get(&1).map(String::as_str),
        Some("thumbnails\\1.jpg")
    );
}

#[test]
fn the_reason_for_no_still_reaches_the_window() {
    let mut c = controller(playing_settings(&two()), two());
    c.launch(Launch::Background, None);
    assert_eq!(c.state().still_note, None);
    let why = "Your background is a slideshow, so the app leaves it alone.";
    c.still_done("A", 1, Err(why.into()));
    assert_eq!(c.state().still_note.as_deref(), Some(why));
    // A still that works later clears it.
    c.still_done("B", 1, Ok(()));
    assert_eq!(c.state().still_note, None);
}

#[test]
fn the_default_is_dusk_in_dark_mode() {
    let fake = Fake::new();
    fake.dark.set(true);
    let mut c = Controller::new(fake, Settings::default(), two());
    c.launch(Launch::Normal, None);
    assert_eq!(c.settings().library[0].path, PathBuf::from("d-dusk.mp4"));
}

#[test]
fn a_default_follows_windows_light_or_dark() {
    let mut c = controller(Settings::default(), two());
    c.launch(Launch::Normal, None);
    assert_eq!(c.settings().library[0].path, PathBuf::from("d-dawn.mp4"));
    c.platform.dark.set(true);
    c.windows_theme_changed();
    assert_eq!(c.settings().library[0].path, PathBuf::from("d-dusk.mp4"));
    assert!(
        matches!(c.platform.starts().last(), Some(Call::Start(_, p, _, _)) if p == Path::new("d-dusk.mp4"))
    );
    assert!(c.platform.calls.contains(&Call::Save));
    // Nothing changes when the mode stays.
    let calls = c.platform.calls.len();
    c.windows_theme_changed();
    assert_eq!(c.platform.calls.len(), calls);
}

#[test]
fn a_wallpaper_the_person_chose_is_not_swapped() {
    let mut c = controller(playing_settings(&two()), two());
    c.launch(Launch::Background, None);
    c.platform.dark.set(true);
    c.windows_theme_changed();
    assert_eq!(entry(&c, 1).path, PathBuf::from("a.mp4"));
}

#[test]
fn a_mode_changed_while_quit_is_followed_at_start() {
    let mut s = playing_settings(&two());
    s.library[0].path = PathBuf::from("d-dawn.mp4");
    let fake = Fake::new();
    fake.dark.set(true);
    let mut c = Controller::new(fake, s, two());
    c.launch(Launch::Background, None);
    assert_eq!(c.settings().library[0].path, PathBuf::from("d-dusk.mp4"));
    // It starts with the right one, not the old one first.
    assert!(
        c.platform
            .starts()
            .iter()
            .all(|x| !matches!(x, Call::Start(_, p, _, _) if p == Path::new("d-dawn.mp4")))
    );
}

// --- Taskbar look ----------------------------------------------------------

const CLEAR: Appearance = Appearance {
    look: Look::Clear,
    color: 0,
    line: true,
};

fn taskbar_settings(explorer_part: bool) -> Settings {
    let mut s = playing_settings(&[display("A", 0, true)]);
    s.taskbar = TaskbarSettings {
        on: true,
        explorer_part,
        desktop: CLEAR,
        ..TaskbarSettings::default()
    };
    s
}

fn taskbar_controller(build: u32, explorer_part: bool) -> Controller<Fake> {
    let mut c = controller(taskbar_settings(explorer_part), vec![display("A", 0, true)]);
    c.platform.build = build;
    c.launch(Launch::Background, None);
    c
}

#[test]
fn accent_method_applies_the_look() {
    let c = taskbar_controller(19045, false);
    assert_eq!(
        c.platform.taskbar_calls().last(),
        Some(&&Call::Accent(Some(CLEAR)))
    );
    assert_eq!(c.state().taskbar.status, TaskbarStatus::On);
    assert_eq!(c.state().taskbar.method, Method::Accent);
}

#[test]
fn taskbar_off_resets_bars() {
    let mut c = taskbar_controller(19045, false);
    let mut t = c.settings().taskbar;
    t.on = false;
    c.request(Request::SetSettings(SettingsPatch {
        taskbar: Some(t),
        ..SettingsPatch::default()
    }));
    assert_eq!(
        c.platform.taskbar_calls().last(),
        Some(&&Call::Accent(None))
    );
    assert_eq!(c.state().taskbar.status, TaskbarStatus::Off);
    let n = c.platform.taskbar_calls().len();
    c.windows_changed();
    assert_eq!(
        c.platform.taskbar_calls().len(),
        n,
        "reset once, not on every change"
    );
}

#[test]
fn taskbar_look_off_by_default_touches_nothing() {
    let mut c = controller(playing_settings(&two()), two());
    c.launch(Launch::Background, None);
    assert!(c.platform.taskbar_calls().is_empty());
}

#[test]
fn wallpaper_off_keeps_taskbar_look() {
    let mut c = taskbar_controller(19045, false);
    assert_eq!(c.platform.starts().len(), 1);
    c.request(Request::SetSettings(SettingsPatch {
        wallpaper_on: Some(false),
        ..SettingsPatch::default()
    }));
    assert!(c.platform.calls.contains(&Call::End(1)));
    assert!(c.platform.calls.contains(&Call::Restore));
    assert_eq!(
        c.platform.taskbar_calls().last(),
        Some(&&Call::Accent(Some(CLEAR)))
    );
    c.windows_changed();
    assert_eq!(c.platform.starts().len(), 1, "no wallpaper starts again");
}

#[test]
fn situation_chooses_the_look() {
    let mut s = taskbar_settings(false);
    s.taskbar.maximised_window = Some(Appearance::NORMAL);
    let d = display("A", 0, true);
    let mut c = controller(s, vec![d.clone()]);
    c.launch(Launch::Background, None);
    c.platform.windows = vec![full(&d)];
    c.windows_changed();
    assert_eq!(
        c.platform.taskbar_calls().last(),
        Some(&&Call::Accent(None))
    );
    c.platform.windows.clear();
    c.platform.front = Some(Special::Start);
    c.windows_changed();
    assert_eq!(
        c.platform.taskbar_calls().last(),
        Some(&&Call::Accent(Some(CLEAR)))
    );
}

#[test]
fn newer_windows_needs_the_explorer_part() {
    let c = taskbar_controller(26300, false);
    assert!(c.platform.taskbar_calls().is_empty());
    assert_eq!(c.state().taskbar.status, TaskbarStatus::NeedsExplorerPart);
}

#[test]
fn explorer_part_attaches_once_and_sends_changes_only() {
    let mut c = taskbar_controller(26300, true);
    assert_eq!(
        c.platform.taskbar_calls(),
        vec![
            &Call::Attach,
            &Call::Command(Command::from_appearance(CLEAR))
        ]
    );
    assert_eq!(c.state().taskbar.status, TaskbarStatus::Waiting);
    c.windows_changed();
    assert_eq!(
        c.platform.taskbar_calls().len(),
        2,
        "same look is not sent again"
    );
    c.part_status(2, PartStatus::Working as isize);
    assert_eq!(c.state().taskbar.status, TaskbarStatus::On);
}

#[test]
fn wrong_part_version_is_reported() {
    let mut c = taskbar_controller(26300, true);
    c.part_status(0, PartStatus::WrongVersion as isize);
    assert!(matches!(c.state().taskbar.status, TaskbarStatus::Failed(_)));
}

#[test]
fn attach_failure_is_reported() {
    let mut c = controller(taskbar_settings(true), vec![display("A", 0, true)]);
    c.platform.build = 26300;
    c.platform.attach = Err("Explorer is not running".into());
    c.launch(Launch::Background, None);
    assert_eq!(
        c.state().taskbar.status,
        TaskbarStatus::Failed("Explorer is not running".into())
    );
}

#[test]
fn untested_build_waits_for_consent() {
    let mut c = taskbar_controller(26100, true);
    assert!(c.platform.taskbar_calls().is_empty());
    assert_eq!(c.state().taskbar.status, TaskbarStatus::Untested);
    let mut t = c.settings().taskbar;
    t.untested_ok = true;
    c.request(Request::SetSettings(SettingsPatch {
        taskbar: Some(t),
        ..SettingsPatch::default()
    }));
    assert_eq!(c.platform.taskbar_calls().first(), Some(&&Call::Attach));
}

#[test]
fn explorer_back_reattaches_and_reapplies() {
    let mut c = taskbar_controller(26300, true);
    c.platform.now.set(c.platform.now.get() + 120_000);
    c.explorer_lost();
    c.explorer_back();
    let calls = c.platform.taskbar_calls();
    assert_eq!(
        calls[2..],
        [
            &Call::Attach,
            &Call::Command(Command::from_appearance(CLEAR))
        ]
    );
    assert!(c.settings().taskbar.explorer_part, "one loss is not enough");
}

#[test]
fn two_quick_explorer_losses_turn_explorer_part_off() {
    let mut c = taskbar_controller(26300, true);
    c.explorer_lost();
    c.explorer_back();
    c.explorer_lost();
    assert!(!c.settings().taskbar.explorer_part);
    assert!(c.platform.calls.contains(&Call::Save));
    assert!(matches!(
        c.state().taskbar.status,
        TaskbarStatus::TurnedOff(_)
    ));
    let n = c.platform.taskbar_calls().len();
    c.explorer_back();
    assert_eq!(c.platform.taskbar_calls().len(), n, "no new attach");
}

#[test]
fn quit_resets_taskbar_first() {
    let mut c = taskbar_controller(26300, true);
    c.quit();
    let first_after: Vec<&Call> = c
        .platform
        .calls
        .iter()
        .skip_while(|x| !matches!(x, Call::Command(cmd) if *cmd == Command::RESTORE))
        .collect();
    assert!(!first_after.is_empty(), "restore was sent");
    assert!(
        first_after.contains(&&Call::End(1)),
        "and the wallpaper ended after it"
    );
}

#[test]
fn theme_change_reapplies_the_accent() {
    let mut c = taskbar_controller(19045, false);
    let n = c.platform.taskbar_calls().len();
    c.windows_theme_changed();
    assert_eq!(c.platform.taskbar_calls().len(), n + 1);
}

#[test]
fn ready_part_gets_the_look_again_and_a_nudge() {
    let mut c = taskbar_controller(26300, true);
    let look = Call::Command(Command::from_appearance(CLEAR));
    c.part_status(0, PartStatus::Ready as isize);
    let calls = c.platform.taskbar_calls();
    assert_eq!(
        calls[2..],
        [&look, &Call::Nudge],
        "command sent again, then the nudge"
    );
    assert_eq!(c.state().taskbar.status, TaskbarStatus::Waiting);
}

#[test]
fn nudge_once_per_connection() {
    let mut c = taskbar_controller(26300, true);
    c.part_status(0, PartStatus::Ready as isize);
    c.part_status(0, PartStatus::Working as isize);
    c.part_status(0, PartStatus::Ready as isize);
    let nudges = c
        .platform
        .taskbar_calls()
        .iter()
        .filter(|x| ***x == Call::Nudge)
        .count();
    assert_eq!(nudges, 1);
    c.explorer_lost();
    c.explorer_back();
    c.part_status(0, PartStatus::Ready as isize);
    let nudges = c
        .platform
        .taskbar_calls()
        .iter()
        .filter(|x| ***x == Call::Nudge)
        .count();
    assert_eq!(nudges, 2, "a new Explorer gets its own nudge");
}

#[test]
fn no_nudge_once_the_look_shows() {
    let mut c = taskbar_controller(26300, true);
    c.part_status(2, PartStatus::Working as isize);
    c.part_status(0, PartStatus::Ready as isize);
    assert!(!c.platform.taskbar_calls().contains(&&Call::Nudge));
}

// --- Wallpaper under a see-through taskbar ----------------------------------

/// A display whose taskbar takes the bottom 40 pixels.
fn display_with_taskbar() -> Display {
    let mut d = display("A", 0, true);
    d.work_area.bottom = 1040;
    d
}

fn covered_with_taskbar(look: Look, color: u32) -> Controller<Fake> {
    let d = display_with_taskbar();
    let mut s = playing_settings(std::slice::from_ref(&d));
    s.taskbar = TaskbarSettings {
        on: true,
        desktop: Appearance {
            look,
            color,
            line: true,
        },
        ..TaskbarSettings::default()
    };
    let mut c = controller(s, vec![d.clone()]);
    c.launch(Launch::Background, None);
    c.platform.windows = vec![full(&d)];
    c.windows_changed();
    advance(&mut c, 11_100);
    c
}

#[test]
fn see_through_taskbar_keeps_a_covered_wallpaper_showing() {
    let c = covered_with_taskbar(Look::Clear, 0);
    assert!(c.platform.calls.contains(&Call::Hold(1)), "paused");
    assert!(
        !c.platform.calls.contains(&Call::End(1)),
        "but its picture stays under the taskbar"
    );
    assert!(!c.platform.calls.contains(&Call::Hide("A".into())));
    assert_eq!(c.state().paused.get("A"), Some(&Reason::Covered));
}

#[test]
fn frosted_taskbar_counts_as_see_through() {
    let c = covered_with_taskbar(Look::Acrylic, 0x4000_0000);
    assert!(!c.platform.calls.contains(&Call::End(1)));
}

#[test]
fn solid_taskbar_lets_a_covered_wallpaper_go() {
    let c = covered_with_taskbar(Look::Opaque, 0xFF20_50A0);
    assert!(c.platform.calls.contains(&Call::End(1)));
    let c = covered_with_taskbar(Look::Clear, 0xFF20_50A0);
    assert!(
        c.platform.calls.contains(&Call::End(1)),
        "a fully coloured clear look hides the desktop"
    );
}

#[test]
fn full_screen_app_covers_the_taskbar_too() {
    let d = display_with_taskbar();
    let mut c = covered_with_taskbar(Look::Clear, 0);
    let mut game = full(&d);
    game.area = d.area;
    c.platform.windows = vec![game];
    c.windows_changed();
    advance(&mut c, 11_100);
    assert!(c.platform.calls.contains(&Call::End(1)));
}

#[test]
fn taskbar_look_off_lets_a_covered_wallpaper_go() {
    let d = display_with_taskbar();
    let mut c = controller(playing_settings(std::slice::from_ref(&d)), vec![d.clone()]);
    c.launch(Launch::Background, None);
    c.platform.windows = vec![full(&d)];
    c.windows_changed();
    advance(&mut c, 11_100);
    assert!(c.platform.calls.contains(&Call::End(1)));
}

fn still_asks(c: &Controller<Fake>, display: &str) -> usize {
    c.platform
        .calls
        .iter()
        .filter(|x| **x == Call::Still(display.into()))
        .count()
}

#[test]
fn a_refused_still_is_asked_for_again_a_minute_later() {
    let d = display("A", 0, true);
    let mut c = controller(playing_settings(std::slice::from_ref(&d)), vec![d]);
    c.launch(Launch::Background, None);
    assert_eq!(still_asks(&c, "A"), 1);
    c.still_done("A", 1, Err("Windows has virtual desktops".into()));
    c.platform.now.set(c.platform.now.get() + 30_000);
    c.windows_changed();
    assert_eq!(still_asks(&c, "A"), 1, "not before a minute");
    c.platform.now.set(c.platform.now.get() + 31_000);
    c.windows_changed();
    assert_eq!(still_asks(&c, "A"), 2, "after a minute, at the next change");
    c.still_done("A", 1, Ok(()));
    c.platform.now.set(c.platform.now.get() + 120_000);
    c.windows_changed();
    assert_eq!(
        still_asks(&c, "A"),
        2,
        "a still that is set is not asked for again"
    );
}

#[test]
fn same_background_everywhere_reaches_the_platform_at_launch() {
    let d = display("A", 0, true);
    let mut s = playing_settings(std::slice::from_ref(&d));
    s.same_background_everywhere = true;
    let mut c = controller(s, vec![d]);
    c.launch(Launch::Background, None);
    assert!(c.platform.calls.contains(&Call::SameEverywhere(true)));
}

#[test]
fn turning_same_background_on_asks_for_a_refused_still_at_once() {
    let d = display("A", 0, true);
    let mut c = controller(playing_settings(std::slice::from_ref(&d)), vec![d]);
    c.launch(Launch::Background, None);
    c.still_done("A", 1, Err("virtual desktops".into()));
    c.request(Request::SetSettings(SettingsPatch {
        same_background_everywhere: Some(true),
        ..SettingsPatch::default()
    }));
    assert!(c.platform.calls.contains(&Call::SameEverywhere(true)));
    assert_eq!(
        still_asks(&c, "A"),
        2,
        "no minute's wait after the person's choice"
    );
}

// --- Scenes ----------------------------------------------------------------

/// The scene joins the library with the next id, as one from an earlier run.
fn add_scene(c: &mut Controller<Fake>, scene: engine::scene::Scene) -> u64 {
    let id = c.next_id();
    c.settings.library.push(Wallpaper {
        id,
        kind: "scene".into(),
        path: engine::scene::scene_path(&scene, id).into(),
        fit: Fit::default(),
        speed: 1.0,
        volume: 0.0,
        scene: Some(scene),
    });
    id
}

fn entry(c: &Controller<Fake>, id: u64) -> Wallpaper {
    let library = &c.settings().library;
    library.iter().find(|w| w.id == id).unwrap().clone()
}

fn words(c: &Controller<Fake>) -> Vec<String> {
    c.settings()
        .library
        .iter()
        .map(|w| match w.scene() {
            Some(s) => s.word().into(),
            None => w.path.display().to_string(),
        })
        .collect()
}

#[test]
fn the_apps_scenes_stand_after_the_default() {
    use engine::scene::{ClockOptions, Scene};
    let mut c = controller(playing_settings(&two()), two());
    c.settings.library[1].path = "d-dawn.mp4".into();
    let video = c.settings.library[0].path.display().to_string();
    // A clock of the person's own keeps its options and gets no second one.
    let mine = Scene::Clock(ClockOptions {
        seconds: true,
        ..ClockOptions::default()
    });
    add_scene(&mut c, mine);
    c.launch(Launch::Background, None);
    let order = ["d-dawn.mp4", "clock", "calendar", "pond", &video];
    assert_eq!(words(&c), order);
    assert_eq!(c.settings().library[1].scene, Some(mine));
    assert_eq!(c.settings().assigned["A"], 1, "what plays stays the same");
    let mut ids: Vec<u64> = c.settings().library.iter().map(|w| w.id).collect();
    ids.sort_unstable();
    ids.dedup();
    assert_eq!(ids.len(), 5);
    // The next start finds everything in place.
    assert!(!c.place_scenes());
}

#[test]
fn the_last_scene_of_a_kind_cannot_be_removed() {
    use engine::scene::{ClockOptions, Scene};
    let mut c = controller(playing_settings(&two()), two());
    c.launch(Launch::Background, None);
    let first = c.settings().library[0].id;
    assert_eq!(words(&c)[0], "clock");
    assert!(matches!(
        c.request(Request::Remove(first)),
        Reply::Error { .. }
    ));
    assert_eq!(words(&c)[0], "clock");
    // A second one of the same kind can go.
    let second = add_scene(&mut c, Scene::Clock(ClockOptions::default()));
    assert!(matches!(
        c.request(Request::Remove(second)),
        Reply::State(_)
    ));
    assert!(c.settings().library.iter().all(|w| w.id != second));
}

#[test]
fn scene_never_missing() {
    use engine::scene::{CalendarOptions, Scene};
    let d = display("A", 0, true);
    let mut c = controller(playing_settings(std::slice::from_ref(&d)), vec![d]);
    add_scene(&mut c, Scene::Calendar(CalendarOptions::default()));
    c.launch(Launch::Background, None);
    c.request(Request::Apply {
        id: 3,
        displays: vec![],
        confirmed: true,
    });
    assert!(
        c.platform.starts().iter().any(
            |x| matches!(x, Call::Start(_, p, _, _) if p.as_path() == Path::new("scene:calendar-3"))
        ),
        "the scene starts like any wallpaper"
    );
    c.platform.now.set(c.platform.now.get() + 61_000);
    c.windows_changed();
    advance(&mut c, 31_000);
    assert!(
        !c.state().problems.contains_key(&3),
        "{:?}",
        c.state().problems
    );
}

#[test]
fn a_scene_session_knows_where_it_shows() {
    use engine::scene::{ClockOptions, Scene};
    let d = display_with_taskbar();
    let mut c = controller(playing_settings(std::slice::from_ref(&d)), vec![d.clone()]);
    let clock = Scene::Clock(ClockOptions::default());
    add_scene(&mut c, clock);
    c.launch(Launch::Background, None);
    c.request(Request::Apply {
        id: 3,
        displays: vec![],
        confirmed: true,
    });
    let play = c.platform.last_play.clone().unwrap();
    let shown = play.scene.expect("a scene session");
    assert_eq!(shown.scene, clock);
    assert_eq!(shown.size, (1920, 1080));
    assert_eq!(shown.work, d.work_area);
}

#[test]
fn a_video_session_has_no_scene() {
    let mut c = controller(playing_settings(&two()), two());
    c.launch(Launch::Background, None);
    assert_eq!(c.platform.last_play.clone().unwrap().scene, None);
}

#[test]
fn theme_change_restarts_scene_sessions() {
    use engine::scene::{PondOptions, Scene};
    let d = display("A", 0, true);
    let mut c = controller(playing_settings(std::slice::from_ref(&d)), vec![d]);
    add_scene(&mut c, Scene::Pond(PondOptions::default()));
    c.launch(Launch::Background, None);
    c.request(Request::Apply {
        id: 3,
        displays: vec![],
        confirmed: true,
    });
    let starts = c.platform.starts().len();
    c.windows_theme_changed();
    assert_eq!(
        c.platform.starts().len(),
        starts + 1,
        "drawn again in the new colours"
    );
}

#[test]
fn theme_change_leaves_video_sessions_alone() {
    let mut c = controller(playing_settings(&two()), two());
    c.launch(Launch::Background, None);
    let starts = c.platform.starts().len();
    c.windows_theme_changed();
    assert_eq!(c.platform.starts().len(), starts);
}

// --- Version notes ---------------------------------------------------------

#[test]
fn an_update_is_noted_once() {
    let mut s = playing_settings(&two());
    s.last_version = "0.0.9".into();
    let mut c = controller(s, two());
    c.launch(Launch::Background, None);
    assert_eq!(c.state().updated_from, Some("0.0.9".into()));
    assert_eq!(c.settings().last_version, env!("CARGO_PKG_VERSION"));
    assert!(c.platform.calls.contains(&Call::Save));
    c.request(Request::SeenUpdate);
    assert_eq!(c.state().updated_from, None);
}

#[test]
fn a_first_start_has_no_update_note() {
    let mut c = controller(playing_settings(&two()), two());
    c.launch(Launch::Background, None);
    assert_eq!(c.state().updated_from, None);
    assert_eq!(c.settings().last_version, env!("CARGO_PKG_VERSION"));
}

#[test]
fn the_same_version_has_no_update_note() {
    let mut s = playing_settings(&two());
    s.last_version = env!("CARGO_PKG_VERSION").into();
    let mut c = controller(s, two());
    c.launch(Launch::Background, None);
    assert_eq!(c.state().updated_from, None);
}

// --- Scenes: options, pauses and stills --------------------------------------

/// One display showing a scene (id 3) that has been started.
fn showing_scene(scene: engine::scene::Scene) -> Controller<Fake> {
    let d = display("A", 0, true);
    let mut c = controller(playing_settings(std::slice::from_ref(&d)), vec![d]);
    add_scene(&mut c, scene);
    c.launch(Launch::Background, None);
    c.request(Request::Apply {
        id: 3,
        displays: vec![],
        confirmed: true,
    });
    c
}

#[test]
fn changing_scene_options_takes_effect() {
    use engine::scene::{ClockOptions, PondOptions, Scene};
    let mut c = showing_scene(Scene::Clock(ClockOptions::default()));
    let (starts, asks) = (c.platform.starts().len(), still_asks(&c, "A"));
    let wanted = Scene::Clock(ClockOptions {
        seconds: true,
        ..ClockOptions::default()
    });
    let mut changed = entry(&c, 3);
    changed.scene = Some(wanted);
    c.request(Request::SetWallpaper(changed.clone()));
    assert_eq!(entry(&c, 3).scene, Some(wanted));
    assert_eq!(
        c.platform.starts().len(),
        starts + 1,
        "drawn with the new options"
    );
    let shown = c.platform.last_play.clone().unwrap().scene.unwrap();
    assert_eq!(shown.scene, wanted);
    assert_eq!(still_asks(&c, "A"), asks + 1, "and a new still");
    assert!(
        matches!(c.platform.calls.iter().rev().find(|x| matches!(x, Call::Thumbnails(_))), Some(Call::Thumbnails(ids)) if ids.contains(&3))
    );
    // Its path names a clock, so it cannot become something else.
    changed.scene = Some(Scene::Pond(PondOptions::default()));
    c.request(Request::SetWallpaper(changed));
    assert_eq!(entry(&c, 3).scene, Some(wanted));
}

#[test]
fn a_paused_clock_does_not_rest_on_a_still() {
    use engine::scene::{ClockOptions, PondOptions, Scene};
    let ended = |scene| {
        let mut c = showing_scene(scene);
        c.still_done("A", 3, Ok(()));
        let ends = |c: &Controller<Fake>| {
            c.platform
                .calls
                .iter()
                .filter(|x| matches!(x, Call::End(_)))
                .count()
        };
        let before = ends(&c);
        c.request(Request::Pause(true));
        advance(&mut c, 11_100);
        ends(&c) > before
    };
    assert!(
        !ended(Scene::Clock(ClockOptions::default())),
        "it keeps the time it stopped at"
    );
    assert!(
        ended(Scene::Pond(PondOptions::default())),
        "a pond looks the same on a still"
    );
}

#[test]
fn theme_change_asks_for_a_new_scene_still() {
    use engine::scene::{PondOptions, Scene};
    let mut c = showing_scene(Scene::Pond(PondOptions::default()));
    let asks = still_asks(&c, "A");
    c.windows_theme_changed();
    assert_eq!(still_asks(&c, "A"), asks + 1);
}

#[test]
fn on_a_mac_the_picture_stays_under_the_menu_bar_and_dock() {
    let d = display_with_taskbar();
    let covered = |mac: bool| {
        let s = playing_settings(std::slice::from_ref(&d));
        let mut c = controller(s, vec![d.clone()]);
        c.platform.mac = mac;
        c.launch(Launch::Background, None);
        c.platform.windows = vec![full(&d)];
        c.windows_changed();
        advance(&mut c, 11_100);
        c
    };
    assert!(covered(false).platform.calls.contains(&Call::End(1)));
    let c = covered(true);
    assert!(c.platform.calls.contains(&Call::Hold(1)));
    assert!(!c.platform.calls.contains(&Call::End(1)));
}

#[test]
fn a_smaller_copy_is_made_for_the_pixels_of_the_screen() {
    let mut d = display("A", 0, true);
    d.scale = 2.0;
    let mut c = controller(playing_settings(std::slice::from_ref(&d)), vec![d]);
    c.platform.mac = true;
    c.launch(Launch::Background, None);
    let id = c.settings().library[0].id;
    c.request(Request::Optimize(id));
    let asked = c.platform.calls.iter().find_map(|call| match call {
        Call::Optimize(_, _, screen, _) => Some((screen.width, screen.height)),
        _ => None,
    });
    assert_eq!(asked, Some((3840, 2160)));
}

fn covered_on_linux(unseen: bool) -> Controller<Fake> {
    let d = display("A", 0, true);
    let mut c = controller(playing_settings(std::slice::from_ref(&d)), vec![d.clone()]);
    c.platform.linux = true;
    c.platform.unseen = unseen;
    c.launch(Launch::Background, None);
    c.platform.windows = vec![full(&d)];
    c.windows_changed();
    advance(&mut c, 11_100);
    c
}

fn rests(c: &Controller<Fake>) -> Vec<bool> {
    let calls = c.platform.calls.iter();
    let rests = calls.filter_map(|call| match call {
        Call::Rest(_, visible) => Some(*visible),
        _ => None,
    });
    rests.collect()
}

#[test]
fn on_linux_a_covered_wallpaper_keeps_its_picture_without_the_player() {
    let mut c = covered_on_linux(false);
    let calls = &c.platform.calls;
    let at = |call: &Call| calls.iter().position(|c| c == call);
    let rest = at(&Call::Rest("A".into(), true));
    assert!(rest.is_some() && rest < at(&Call::End(1)), "{calls:?}");
    assert!(!calls.iter().any(|c| matches!(c, Call::Still(..))));
    assert!(!calls.contains(&Call::Hide("A".into())));
    // The screen is locked: now the picture goes too, once.
    c.computer_changed(Computer {
        locked: true,
        ..Computer::default()
    });
    advance(&mut c, 11_100);
    advance(&mut c, 1_000);
    assert_eq!(rests(&c), [true, false]);
    // Turned off while it rests: the person's own background comes back.
    c.request(Request::SetSettings(SettingsPatch {
        wallpaper_on: Some(false),
        ..SettingsPatch::default()
    }));
    let hides = c.platform.calls.iter();
    assert_eq!(hides.filter(|c| matches!(c, Call::Hide(_))).count(), 1);
}

#[test]
fn on_linux_an_unseen_wallpaper_is_freed_and_comes_back() {
    let mut c = covered_on_linux(true);
    assert_eq!(rests(&c), [false]);
    assert!(c.platform.calls.contains(&Call::End(1)));
    c.platform.unseen = false;
    c.platform.windows.clear();
    c.windows_changed();
    advance(&mut c, 1_000);
    assert_eq!(c.platform.starts().len(), 2);
}
