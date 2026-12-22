//! Pause rules: what should the wallpaper do now, and when exactly to act.
//! No clock or system calls; the caller passes the time in milliseconds.

use crate::settings::Settings;
use serde::{Deserialize, Serialize};

/// A rectangle in screen pixels, `right` and `bottom` excluded.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, Serialize, Deserialize)]
pub struct Area {
    pub left: i32,
    pub top: i32,
    pub right: i32,
    pub bottom: i32,
}

/// A visible top-level window of some program.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct AppWindow {
    pub area: Area,
    /// Program file name, such as `game.exe`.
    pub program: String,
    pub minimized: bool,
    /// Present but not drawn, such as a suspended Store app.
    pub cloaked: bool,
    /// Click-through overlay, such as a performance counter.
    pub transparent: bool,
    /// One of our own windows.
    pub ours: bool,
}

#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct Computer {
    pub locked: bool,
    pub screen_off: bool,
    pub remote: bool,
    pub on_battery: bool,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub enum Reason {
    User,
    Covered,
    AppOpen,
    ListedApp,
    Battery,
    Locked,
    ScreenOff,
    Remote,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub enum Decision {
    Play,
    /// `visible`: part of the wallpaper can be seen.
    Pause {
        reason: Reason,
        visible: bool,
    },
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub enum Step {
    None,
    Start,
    Hold,
    ReleaseAll,
    ReleaseDecoder,
}

/// The parts of `a` that `b` does not cover.
fn subtract(a: Area, b: Area) -> Vec<Area> {
    let (left, right) = (a.left.max(b.left), a.right.min(b.right));
    let (top, bottom) = (a.top.max(b.top), a.bottom.min(b.bottom));
    if left >= right || top >= bottom {
        return vec![a];
    }
    [
        Area { bottom: top, ..a },
        Area { top: bottom, ..a },
        Area {
            left: a.left,
            right: left,
            top,
            bottom,
        },
        Area {
            left: right,
            right: a.right,
            top,
            bottom,
        },
    ]
    .into_iter()
    .filter(|r| r.left < r.right && r.top < r.bottom)
    .collect()
}

fn overlaps(a: Area, b: Area) -> bool {
    a.left.max(b.left) < a.right.min(b.right) && a.top.max(b.top) < a.bottom.min(b.bottom)
}

/// Works out what the wallpaper on one display should do. Call it once per
/// display, with that display's work area.
pub fn decide(
    work_area: Area,
    windows: &[AppWindow],
    c: &Computer,
    s: &Settings,
    paused_by_user: bool,
) -> Decision {
    // Windows on this display that are really there. Ours never count.
    let present: Vec<&AppWindow> = windows
        .iter()
        .filter(|w| !w.ours && !w.minimized && !w.cloaked)
        .collect();
    // Click-through overlays neither cover the wallpaper nor count as an app.
    let counted: Vec<&&AppWindow> = present.iter().filter(|w| !w.transparent).collect();
    let mut uncovered = vec![work_area];
    for w in &counted {
        uncovered = uncovered
            .into_iter()
            .flat_map(|a| subtract(a, w.area))
            .collect();
    }
    let covered = uncovered.is_empty();
    let visible = !covered;
    let pause = |reason, visible| Decision::Pause { reason, visible };

    if c.locked {
        return pause(Reason::Locked, false);
    }
    if c.screen_off {
        return pause(Reason::ScreenOff, false);
    }
    if c.remote {
        return pause(Reason::Remote, visible);
    }
    if paused_by_user {
        return pause(Reason::User, visible);
    }
    if s.pause_full_screen && covered {
        return pause(Reason::Covered, false);
    }
    if s.pause_any_app && counted.iter().any(|w| overlaps(w.area, work_area)) {
        return pause(Reason::AppOpen, visible);
    }
    let listed = |program: &str| {
        s.always_pause_for
            .iter()
            .any(|name| name.to_lowercase() == program.to_lowercase())
    };
    // A listed program counts even as a click-through window.
    if present
        .iter()
        .any(|w| overlaps(w.area, work_area) && listed(&w.program))
    {
        return pause(Reason::ListedApp, visible);
    }
    if s.pause_on_battery && c.on_battery {
        return pause(Reason::Battery, visible);
    }
    Decision::Play
}

/// Whether part of the display outside its work area (where the taskbar
/// sits) is still uncovered. With a see-through taskbar look, the wallpaper
/// shows there even when windows cover the whole work area.
pub fn taskbar_strip_shows(area: Area, work_area: Area, windows: &[AppWindow]) -> bool {
    let mut strip = subtract(area, work_area);
    for w in windows
        .iter()
        .filter(|w| !w.ours && !w.minimized && !w.cloaked && !w.transparent)
    {
        strip = strip
            .into_iter()
            .flat_map(|a| subtract(a, w.area))
            .collect();
    }
    !strip.is_empty()
}

/// How long a decision must hold before it takes effect.
pub const SETTLE_MS: u64 = 500;
/// Time between holding the last frame and freeing memory.
pub const RELEASE_MS: u64 = 10_000;

/// `None` for Play, otherwise whether the wallpaper can be seen. Only a
/// change of this value restarts the settling time, not a change of reason.
fn key(d: Decision) -> Option<bool> {
    match d {
        Decision::Play => None,
        Decision::Pause { visible, .. } => Some(visible),
    }
}

/// What the player holds right now, as a result of the steps given so far.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Phase {
    Playing,
    /// `Start` was given after a full release; the hold waits for a frame.
    Starting {
        at: u64,
    },
    /// Last frame held. `base` is when `Hold` was due.
    Held {
        base: u64,
    },
    /// Only the decoder is gone; the last frame is still on screen.
    DecoderReleased,
    AllReleased,
}

/// Turns decisions into steps, with delays so that short changes do nothing.
/// Play against Pause and visibility are timed separately: a pause counts
/// after 500 ms of pause whatever `visible` does, and a change of visibility
/// counts only after 500 ms. It has no clock: the caller passes the time and
/// asks `next_check` when to call again.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Machine {
    phase: Phase,
    candidate: Decision,
    /// When the decision last switched between Play and Pause.
    kind_since: u64,
    /// Visibility that has held for `SETTLE_MS` (only meaningful while paused).
    vis_settled: bool,
    vis_candidate: bool,
    vis_since: u64,
    /// When the wallpaper became hidden; short visible blips do not reset it.
    hidden_start: Option<u64>,
}

impl Machine {
    pub fn new() -> Self {
        Machine {
            phase: Phase::Playing,
            candidate: Decision::Play,
            kind_since: 0,
            vis_settled: true,
            vis_candidate: true,
            vis_since: 0,
            hidden_start: None,
        }
    }

    /// Records the visibility candidate once it has held for `SETTLE_MS`.
    fn settle_visibility(&mut self, now: u64) {
        if self.vis_candidate != self.vis_settled && now >= self.vis_since.saturating_add(SETTLE_MS)
        {
            self.vis_settled = self.vis_candidate;
            if self.vis_settled {
                self.hidden_start = None;
            }
        }
    }

    /// Follows visibility while paused, ignoring changes shorter than `SETTLE_MS`.
    fn track_visibility(&mut self, d: Decision, was_paused: bool, now: u64) {
        let Decision::Pause { visible, .. } = d else {
            return;
        };
        // The old value held until now, so it may have settled between calls.
        self.settle_visibility(now);
        if !was_paused && self.phase == Phase::Playing {
            // A fresh pause. After a short Play blip the player still holds
            // the old pause, so there the old visibility state carries on.
            self.vis_settled = visible;
            self.vis_candidate = visible;
            self.vis_since = now;
            self.hidden_start = (!visible).then_some(now);
        } else if visible != self.vis_candidate {
            self.vis_candidate = visible;
            self.vis_since = now;
            // A blip over an already hidden wallpaper keeps the original start.
            if self.vis_settled {
                self.hidden_start = (!visible).then_some(now);
            }
        }
        self.settle_visibility(now);
    }

    /// Gives at most one step. When `next_check` is already due, call again.
    pub fn update(&mut self, d: Decision, now_ms: u64) -> Step {
        let was_paused = key(self.candidate).is_some();
        if was_paused != key(d).is_some() {
            self.kind_since = now_ms;
        }
        self.track_visibility(d, was_paused, now_ms);
        self.candidate = d;
        let settled = self.kind_since.saturating_add(SETTLE_MS);
        if now_ms < settled {
            return Step::None;
        }
        let paused = key(d).is_some();
        match (self.phase, paused) {
            (Phase::Playing, false) => Step::None,
            (Phase::Playing, true) => {
                // Counted from when the pause settled, however late the call.
                self.phase = Phase::Held { base: settled };
                Step::Hold
            }
            (Phase::Starting { .. }, false) => {
                self.phase = Phase::Playing;
                Step::None
            }
            (Phase::Starting { at }, true) => {
                if now_ms < at.saturating_add(SETTLE_MS) {
                    return Step::None;
                }
                self.phase = Phase::Held { base: now_ms };
                Step::Hold
            }
            (Phase::Held { .. } | Phase::DecoderReleased | Phase::AllReleased, false) => {
                self.phase = Phase::Playing;
                Step::Start
            }
            (Phase::Held { base }, true) => {
                if now_ms < base.saturating_add(RELEASE_MS) {
                    return Step::None;
                }
                if self.vis_settled {
                    self.phase = Phase::DecoderReleased;
                    Step::ReleaseDecoder
                } else {
                    self.phase = Phase::AllReleased;
                    Step::ReleaseAll
                }
            }
            (Phase::DecoderReleased, true) => {
                let due = self.hidden_start.map(|h| h.saturating_add(RELEASE_MS));
                match due {
                    Some(due) if !self.vis_settled && now_ms >= due => {
                        self.phase = Phase::AllReleased;
                        Step::ReleaseAll
                    }
                    _ => Step::None,
                }
            }
            (Phase::AllReleased, true) => {
                if !self.vis_settled {
                    return Step::None;
                }
                // Show a frame again before holding it.
                self.phase = Phase::Starting { at: now_ms };
                Step::Start
            }
        }
    }

    /// The next time `update` must be called even if nothing changes, or
    /// `None` when nothing is pending. A time that is not after the caller's
    /// clock is due now.
    pub fn next_check(&self) -> Option<u64> {
        // Every moment something can start to apply; the first that gives a
        // step is the answer. Trying them on a copy keeps this in step with
        // `update`.
        let mut times = vec![
            self.kind_since.saturating_add(SETTLE_MS),
            self.vis_since.saturating_add(SETTLE_MS),
        ];
        match self.phase {
            Phase::Held { base } => times.push(base.saturating_add(RELEASE_MS)),
            Phase::Starting { at } => times.push(at.saturating_add(SETTLE_MS)),
            _ => {}
        }
        if let Some(h) = self.hidden_start {
            times.push(h.saturating_add(RELEASE_MS));
        }
        times.sort_unstable();
        times.dedup();
        times
            .into_iter()
            .find(|&t| self.clone().update(self.candidate, t) != Step::None)
    }
}

impl Default for Machine {
    fn default() -> Self {
        Self::new()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const WORK: Area = Area {
        left: 0,
        top: 0,
        right: 1920,
        bottom: 1040,
    };
    const CALM: Computer = Computer {
        locked: false,
        screen_off: false,
        remote: false,
        on_battery: false,
    };

    fn win(left: i32, top: i32, right: i32, bottom: i32) -> AppWindow {
        AppWindow {
            area: Area {
                left,
                top,
                right,
                bottom,
            },
            program: "app.exe".into(),
            minimized: false,
            cloaked: false,
            transparent: false,
            ours: false,
        }
    }

    const AREA: Area = Area {
        left: 0,
        top: 0,
        right: 1920,
        bottom: 1080,
    };

    #[test]
    fn maximised_window_leaves_the_taskbar_strip() {
        assert!(taskbar_strip_shows(AREA, WORK, &[win(-8, -8, 1928, 1048)]));
        assert!(taskbar_strip_shows(AREA, WORK, &[]));
    }

    #[test]
    fn full_screen_window_covers_the_strip_too() {
        assert!(!taskbar_strip_shows(AREA, WORK, &[win(0, 0, 1920, 1080)]));
    }

    #[test]
    fn no_strip_without_a_taskbar() {
        assert!(
            !taskbar_strip_shows(WORK, WORK, &[]),
            "work area is the whole display"
        );
    }

    #[test]
    fn hidden_windows_do_not_cover_the_strip() {
        let mut full = win(0, 0, 1920, 1080);
        full.minimized = true;
        let mut overlay = win(0, 0, 1920, 1080);
        overlay.transparent = true;
        let mut ours = win(0, 0, 1920, 1080);
        ours.ours = true;
        assert!(taskbar_strip_shows(AREA, WORK, &[full, overlay, ours]));
    }

    #[test]
    fn taskbar_on_the_left() {
        let work = Area { left: 48, ..AREA };
        assert!(taskbar_strip_shows(AREA, work, &[win(48, 0, 1920, 1080)]));
        assert!(!taskbar_strip_shows(
            AREA,
            work,
            &[win(0, 0, 60, 1080), win(48, 0, 1920, 1080)]
        ));
    }

    fn run(windows: &[AppWindow]) -> Decision {
        decide(WORK, windows, &CALM, &Settings::default(), false)
    }

    const COVERED: Decision = Decision::Pause {
        reason: Reason::Covered,
        visible: false,
    };

    // ---- decide: coverage, ported from the prototype ----

    #[test]
    fn empty_desktop() {
        assert_eq!(run(&[]), Decision::Play);
    }

    #[test]
    fn maximized_window() {
        assert_eq!(run(&[win(-8, -8, 1928, 1048)]), COVERED);
    }

    #[test]
    fn full_screen_window() {
        assert_eq!(run(&[win(0, 0, 1920, 1080)]), COVERED);
    }

    #[test]
    fn two_halves() {
        assert_eq!(
            run(&[win(0, 0, 960, 1040), win(960, 0, 1920, 1040)]),
            COVERED
        );
    }

    #[test]
    fn two_halves_with_gap() {
        assert_eq!(
            run(&[win(0, 0, 950, 1040), win(960, 0, 1920, 1040)]),
            Decision::Play
        );
    }

    #[test]
    fn cloaked_minimized_and_transparent_do_not_cover() {
        let full = win(0, 0, 1920, 1040);
        assert_eq!(
            run(&[AppWindow {
                minimized: true,
                ..full.clone()
            }]),
            Decision::Play
        );
        assert_eq!(
            run(&[AppWindow {
                cloaked: true,
                ..full.clone()
            }]),
            Decision::Play
        );
        assert_eq!(
            run(&[AppWindow {
                transparent: true,
                ..full
            }]),
            Decision::Play
        );
    }

    #[test]
    fn our_window_never_pauses() {
        let ours = AppWindow {
            ours: true,
            ..win(0, 0, 1920, 1040)
        };
        assert_eq!(run(std::slice::from_ref(&ours)), Decision::Play);
        let s = Settings {
            pause_any_app: true,
            always_pause_for: vec!["app.exe".into()],
            ..Settings::default()
        };
        assert_eq!(decide(WORK, &[ours], &CALM, &s, false), Decision::Play);
    }

    #[test]
    fn covered_rule_needs_its_switch() {
        let s = Settings {
            pause_full_screen: false,
            ..Settings::default()
        };
        assert_eq!(
            decide(WORK, &[win(0, 0, 1920, 1040)], &CALM, &s, false),
            Decision::Play
        );
    }

    // ---- decide: other rules ----

    #[test]
    fn any_app_rule_needs_its_switch() {
        let small = [win(100, 100, 400, 300)];
        assert_eq!(run(&small), Decision::Play);
        let s = Settings {
            pause_any_app: true,
            ..Settings::default()
        };
        assert_eq!(
            decide(WORK, &small, &CALM, &s, false),
            Decision::Pause {
                reason: Reason::AppOpen,
                visible: true
            }
        );
    }

    #[test]
    fn any_app_rule_counts_only_windows_on_this_display() {
        let s = Settings {
            pause_any_app: true,
            ..Settings::default()
        };
        let elsewhere = [win(2000, 0, 3000, 500)];
        assert_eq!(decide(WORK, &elsewhere, &CALM, &s, false), Decision::Play);
        let minimized = [AppWindow {
            minimized: true,
            ..win(100, 100, 400, 300)
        }];
        assert_eq!(decide(WORK, &minimized, &CALM, &s, false), Decision::Play);
    }

    #[test]
    fn listed_app_pauses_by_name() {
        let s = Settings {
            always_pause_for: vec!["game.exe".into()],
            ..Settings::default()
        };
        let game = AppWindow {
            program: "GAME.EXE".into(),
            ..win(100, 100, 400, 300)
        };
        assert_eq!(
            decide(WORK, &[game], &CALM, &s, false),
            Decision::Pause {
                reason: Reason::ListedApp,
                visible: true
            }
        );
        let other = [win(100, 100, 400, 300)];
        assert_eq!(decide(WORK, &other, &CALM, &s, false), Decision::Play);
        let hidden = AppWindow {
            program: "game.exe".into(),
            cloaked: true,
            ..win(100, 100, 400, 300)
        };
        assert_eq!(decide(WORK, &[hidden], &CALM, &s, false), Decision::Play);
    }

    #[test]
    fn other_display_is_not_affected() {
        let full_on_first = [win(0, 0, 1920, 1040)];
        let second = Area {
            left: 1920,
            top: 0,
            right: 3840,
            bottom: 1040,
        };
        assert_eq!(
            decide(second, &full_on_first, &CALM, &Settings::default(), false),
            Decision::Play
        );
    }

    #[test]
    fn battery_rule() {
        let on_battery = Computer {
            on_battery: true,
            ..CALM
        };
        assert_eq!(
            decide(WORK, &[], &on_battery, &Settings::default(), false),
            Decision::Play
        );
        let s = Settings {
            pause_on_battery: true,
            ..Settings::default()
        };
        assert_eq!(
            decide(WORK, &[], &on_battery, &s, false),
            Decision::Pause {
                reason: Reason::Battery,
                visible: true
            }
        );
        assert_eq!(decide(WORK, &[], &CALM, &s, false), Decision::Play);
    }

    #[test]
    fn user_pause_keeps_the_picture_visible() {
        assert_eq!(
            decide(WORK, &[], &CALM, &Settings::default(), true),
            Decision::Pause {
                reason: Reason::User,
                visible: true
            }
        );
        // Covered as well: the reason stays User, but nobody can see the wallpaper.
        assert_eq!(
            decide(
                WORK,
                &[win(0, 0, 1920, 1040)],
                &CALM,
                &Settings::default(),
                true
            ),
            Decision::Pause {
                reason: Reason::User,
                visible: false
            }
        );
    }

    #[test]
    fn covered_desktop_with_rule_off_is_not_visible_when_another_rule_pauses() {
        let s = Settings {
            pause_full_screen: false,
            pause_on_battery: true,
            ..Settings::default()
        };
        let on_battery = Computer {
            on_battery: true,
            ..CALM
        };
        assert_eq!(
            decide(WORK, &[win(0, 0, 1920, 1040)], &on_battery, &s, false),
            Decision::Pause {
                reason: Reason::Battery,
                visible: false
            }
        );
    }

    #[test]
    fn rules_are_checked_in_order() {
        let s = Settings {
            pause_any_app: true,
            pause_on_battery: true,
            always_pause_for: vec!["app.exe".into()],
            ..Settings::default()
        };
        let on_battery = Computer {
            on_battery: true,
            ..CALM
        };
        let small = [win(100, 100, 400, 300)];
        assert_eq!(
            decide(WORK, &small, &on_battery, &s, true),
            Decision::Pause {
                reason: Reason::User,
                visible: true
            }
        );
        assert_eq!(
            decide(WORK, &small, &on_battery, &s, false),
            Decision::Pause {
                reason: Reason::AppOpen,
                visible: true
            }
        );
        let s2 = Settings {
            pause_any_app: false,
            ..s
        };
        assert_eq!(
            decide(WORK, &small, &on_battery, &s2, false),
            Decision::Pause {
                reason: Reason::ListedApp,
                visible: true
            }
        );
    }

    #[test]
    fn locked_wins_over_everything() {
        let s = Settings {
            pause_any_app: true,
            pause_on_battery: true,
            always_pause_for: vec!["app.exe".into()],
            ..Settings::default()
        };
        let all = Computer {
            locked: true,
            screen_off: true,
            remote: true,
            on_battery: true,
        };
        assert_eq!(
            decide(WORK, &[win(0, 0, 1920, 1040)], &all, &s, true),
            Decision::Pause {
                reason: Reason::Locked,
                visible: false
            }
        );
    }

    #[test]
    fn screen_off_and_remote() {
        let off = Computer {
            screen_off: true,
            remote: true,
            ..CALM
        };
        assert_eq!(
            decide(WORK, &[], &off, &Settings::default(), true),
            Decision::Pause {
                reason: Reason::ScreenOff,
                visible: false
            }
        );
        let remote = Computer {
            remote: true,
            ..CALM
        };
        assert_eq!(
            decide(WORK, &[], &remote, &Settings::default(), true),
            Decision::Pause {
                reason: Reason::Remote,
                visible: true
            }
        );
        assert_eq!(
            decide(
                WORK,
                &[win(0, 0, 1920, 1040)],
                &remote,
                &Settings::default(),
                false
            ),
            Decision::Pause {
                reason: Reason::Remote,
                visible: false
            }
        );
    }

    // ---- Machine ----

    const PEEK: Decision = Decision::Pause {
        reason: Reason::User,
        visible: true,
    };

    /// Covered from 0: Hold at 500, ReleaseAll at 10,500.
    fn released_all() -> Machine {
        let mut m = Machine::new();
        assert_eq!(m.update(COVERED, 0), Step::None);
        assert_eq!(m.update(COVERED, 500), Step::Hold);
        assert_eq!(m.update(COVERED, 10_500), Step::ReleaseAll);
        m
    }

    #[test]
    fn starts_playing_with_nothing_pending() {
        let mut m = Machine::new();
        assert_eq!(m.next_check(), None);
        assert_eq!(m.update(Decision::Play, 0), Step::None);
        assert_eq!(m.update(Decision::Play, 100_000), Step::None);
        assert_eq!(m.next_check(), None);
    }

    #[test]
    fn short_change_is_ignored() {
        let mut m = Machine::new();
        assert_eq!(m.update(COVERED, 0), Step::None);
        assert_eq!(m.next_check(), Some(500));
        assert_eq!(m.update(Decision::Play, 400), Step::None);
        assert_eq!(m.next_check(), None);
        assert_eq!(m.update(Decision::Play, 5_000), Step::None);
    }

    #[test]
    fn hold_then_release() {
        let mut m = Machine::new();
        assert_eq!(m.update(COVERED, 0), Step::None);
        assert_eq!(m.update(COVERED, 499), Step::None);
        assert_eq!(m.update(COVERED, 500), Step::Hold);
        assert_eq!(m.next_check(), Some(10_500));
        assert_eq!(m.update(COVERED, 10_499), Step::None);
        assert_eq!(m.update(COVERED, 10_500), Step::ReleaseAll);
        assert_eq!(m.next_check(), None);
        assert_eq!(m.update(COVERED, 60_000), Step::None);
    }

    #[test]
    fn visible_pause_keeps_last_frame() {
        let mut m = Machine::new();
        assert_eq!(m.update(PEEK, 0), Step::None);
        assert_eq!(m.update(PEEK, 500), Step::Hold);
        assert_eq!(m.update(PEEK, 10_500), Step::ReleaseDecoder);
        assert_eq!(m.next_check(), None);
        assert_eq!(m.update(PEEK, 60_000), Step::None);
        assert_eq!(m.update(PEEK, 120_000), Step::None);
    }

    #[test]
    fn resume_starts() {
        let mut m = released_all();
        assert_eq!(m.update(Decision::Play, 11_000), Step::None);
        assert_eq!(m.next_check(), Some(11_500));
        assert_eq!(m.update(Decision::Play, 11_499), Step::None);
        assert_eq!(m.update(Decision::Play, 11_500), Step::Start);
        assert_eq!(m.next_check(), None);
        assert_eq!(m.update(Decision::Play, 20_000), Step::None);
    }

    #[test]
    fn resume_from_hold_and_from_released_decoder_starts() {
        let mut m = Machine::new();
        m.update(PEEK, 0);
        assert_eq!(m.update(PEEK, 500), Step::Hold);
        m.update(Decision::Play, 1_000);
        assert_eq!(m.update(Decision::Play, 1_500), Step::Start);

        let mut m = Machine::new();
        m.update(PEEK, 0);
        m.update(PEEK, 500);
        assert_eq!(m.update(PEEK, 10_500), Step::ReleaseDecoder);
        m.update(Decision::Play, 20_000);
        assert_eq!(m.update(Decision::Play, 20_500), Step::Start);
    }

    #[test]
    fn reason_change_alone_keeps_the_timers() {
        let mut m = Machine::new();
        m.update(
            Decision::Pause {
                reason: Reason::User,
                visible: false,
            },
            0,
        );
        assert_eq!(m.update(COVERED, 300), Step::None);
        assert_eq!(m.update(COVERED, 500), Step::Hold);
    }

    #[test]
    fn play_pause_flip_restarts_settling() {
        let mut m = Machine::new();
        m.update(COVERED, 0);
        m.update(Decision::Play, 300);
        m.update(COVERED, 400);
        assert_eq!(m.next_check(), Some(900));
        assert_eq!(m.update(COVERED, 900), Step::Hold);
    }

    #[test]
    fn visibility_change_does_not_delay_the_hold() {
        let mut m = Machine::new();
        m.update(PEEK, 0);
        assert_eq!(m.update(COVERED, 300), Step::None);
        assert_eq!(m.update(COVERED, 500), Step::Hold);
        // Hidden since 300, settled long before the release.
        assert_eq!(m.update(COVERED, 10_500), Step::ReleaseAll);
    }

    #[test]
    fn decoder_released_then_fully_covered_releases_all_later() {
        let mut m = Machine::new();
        m.update(PEEK, 0);
        m.update(PEEK, 500);
        assert_eq!(m.update(PEEK, 10_500), Step::ReleaseDecoder);
        assert_eq!(m.update(COVERED, 11_000), Step::None);
        // Counted from when the wallpaper became hidden.
        assert_eq!(m.next_check(), Some(21_000));
        assert_eq!(m.update(COVERED, 21_000), Step::ReleaseAll);
        assert_eq!(m.next_check(), None);
    }

    #[test]
    fn short_cover_after_decoder_release_changes_nothing() {
        let mut m = Machine::new();
        m.update(PEEK, 0);
        m.update(PEEK, 500);
        m.update(PEEK, 10_500);
        assert_eq!(m.update(COVERED, 11_000), Step::None);
        assert_eq!(m.update(PEEK, 11_300), Step::None);
        assert_eq!(m.next_check(), None);
        assert_eq!(m.update(PEEK, 30_000), Step::None);
    }

    #[test]
    fn hold_then_fully_covered_releases_all_at_the_normal_time() {
        let mut m = Machine::new();
        m.update(PEEK, 0);
        assert_eq!(m.update(PEEK, 500), Step::Hold);
        m.update(COVERED, 1_000);
        assert_eq!(m.next_check(), Some(10_500));
        assert_eq!(m.update(COVERED, 10_500), Step::ReleaseAll);
    }

    #[test]
    fn everything_released_then_peek_starts_then_holds() {
        let mut m = released_all();
        assert_eq!(m.update(PEEK, 11_000), Step::None);
        assert_eq!(m.next_check(), Some(11_500));
        assert_eq!(m.update(PEEK, 11_500), Step::Start);
        // A frame must reach the screen before the hold.
        assert_eq!(m.next_check(), Some(12_000));
        assert_eq!(m.update(PEEK, 11_999), Step::None);
        assert_eq!(m.update(PEEK, 12_000), Step::Hold);
        // Then the normal rule: the decoder goes after 10 s.
        assert_eq!(m.next_check(), Some(22_000));
        assert_eq!(m.update(PEEK, 22_000), Step::ReleaseDecoder);
        assert_eq!(m.next_check(), None);
    }

    #[test]
    fn play_while_starting_for_a_peek_needs_no_more_steps() {
        let mut m = released_all();
        m.update(PEEK, 11_000);
        assert_eq!(m.update(PEEK, 11_500), Step::Start);
        assert_eq!(m.update(Decision::Play, 11_600), Step::None);
        assert_eq!(m.update(Decision::Play, 12_100), Step::None);
        assert_eq!(m.next_check(), None);
    }

    #[test]
    fn late_calls_give_one_step_each_in_order() {
        let mut m = Machine::new();
        m.update(COVERED, 0);
        // The caller was away for 30 s.
        assert_eq!(m.update(COVERED, 30_000), Step::Hold);
        // The release was due at 10,500, which is already past.
        assert_eq!(m.next_check(), Some(10_500));
        assert_eq!(m.update(COVERED, 30_000), Step::ReleaseAll);
        assert_eq!(m.next_check(), None);
    }

    #[test]
    fn late_decoder_release_then_cover_counts_from_the_settle_time() {
        let mut m = Machine::new();
        m.update(PEEK, 0);
        m.update(PEEK, 500);
        m.update(PEEK, 10_500);
        m.update(COVERED, 11_000);
        // Settled at 11,500; the caller comes back at 40,000.
        assert_eq!(m.update(COVERED, 40_000), Step::ReleaseAll);
    }

    #[test]
    fn next_check_while_settling() {
        let mut m = Machine::new();
        m.update(PEEK, 100);
        assert_eq!(m.next_check(), Some(600));
        // A change of visibility does not move the settling time.
        m.update(COVERED, 200);
        assert_eq!(m.next_check(), Some(600));
    }

    #[test]
    fn listed_app_with_transparent_window_pauses() {
        let s = Settings {
            always_pause_for: vec!["game.exe".into()],
            pause_any_app: false,
            ..Settings::default()
        };
        let game = AppWindow {
            program: "game.exe".into(),
            transparent: true,
            ..win(100, 100, 400, 300)
        };
        assert_eq!(
            decide(WORK, std::slice::from_ref(&game), &CALM, &s, false),
            Decision::Pause {
                reason: Reason::ListedApp,
                visible: true
            }
        );
        // Transparent windows still neither cover nor count as "any app".
        let full = AppWindow {
            program: "other.exe".into(),
            transparent: true,
            ..win(0, 0, 1920, 1040)
        };
        let any = Settings {
            pause_any_app: true,
            ..Settings::default()
        };
        assert_eq!(decide(WORK, &[full], &CALM, &any, false), Decision::Play);
        // Ours, minimized and cloaked still do not count for the list.
        for w in [
            AppWindow {
                ours: true,
                ..game.clone()
            },
            AppWindow {
                minimized: true,
                ..game.clone()
            },
            AppWindow {
                cloaked: true,
                ..game
            },
        ] {
            assert_eq!(decide(WORK, &[w], &CALM, &s, false), Decision::Play);
        }
    }

    #[test]
    fn blip_after_decoder_release_is_ignored() {
        let mut m = Machine::new();
        m.update(PEEK, 0);
        m.update(PEEK, 500);
        assert_eq!(m.update(PEEK, 10_500), Step::ReleaseDecoder);
        assert_eq!(m.update(COVERED, 11_000), Step::None);
        assert_eq!(m.update(PEEK, 20_000), Step::None);
        assert_eq!(m.update(COVERED, 20_100), Step::None);
        assert_eq!(m.next_check(), Some(21_000));
        assert_eq!(m.update(COVERED, 21_000), Step::ReleaseAll);
    }

    #[test]
    fn blip_while_held_is_ignored() {
        let mut m = Machine::new();
        m.update(PEEK, 0);
        assert_eq!(m.update(PEEK, 500), Step::Hold);
        assert_eq!(m.update(COVERED, 3_000), Step::None);
        assert_eq!(m.update(PEEK, 3_100), Step::None);
        assert_eq!(m.next_check(), Some(10_500));
        assert_eq!(m.update(PEEK, 10_500), Step::ReleaseDecoder);
        // The other way round: a visible blip while hidden still ends in ReleaseAll.
        let mut m = Machine::new();
        m.update(COVERED, 0);
        assert_eq!(m.update(COVERED, 500), Step::Hold);
        m.update(PEEK, 3_000);
        m.update(COVERED, 3_100);
        assert_eq!(m.update(COVERED, 10_500), Step::ReleaseAll);
    }

    #[test]
    fn stale_hidden_start_does_not_release_early() {
        let mut m = Machine::new();
        m.update(PEEK, 0);
        m.update(PEEK, 500);
        m.update(PEEK, 10_500);
        // A hidden blip that never settles must not count towards a later cover.
        m.update(COVERED, 11_000);
        m.update(PEEK, 11_300);
        assert_eq!(m.update(COVERED, 50_000), Step::None);
        assert_eq!(m.next_check(), Some(60_000));
        assert_eq!(m.update(COVERED, 60_000), Step::ReleaseAll);
    }

    #[test]
    fn flipping_visibility_every_400_ms_still_holds_at_500() {
        let inputs: Vec<_> = (0..=30u64)
            .map(|i| (i * 400, if i % 2 == 0 { PEEK } else { COVERED }))
            .collect();
        // No visibility change ever settles, so the first state stays: visible.
        assert_eq!(
            drive(&inputs, 12_000),
            [(500, Step::Hold), (10_500, Step::ReleaseDecoder)]
        );
    }

    #[test]
    fn switching_every_5_s_still_releases_at_10_500() {
        let mut m = Machine::new();
        m.update(PEEK, 0);
        assert_eq!(m.update(PEEK, 500), Step::Hold);
        m.update(COVERED, 5_000);
        m.update(PEEK, 10_000);
        assert_eq!(m.update(PEEK, 10_500), Step::ReleaseDecoder);
    }

    /// Every short sequence of decisions: when `next_check` is None nothing is
    /// due, and following `next_check` always ends where the last decision says.
    #[test]
    fn every_short_sequence_settles_correctly() {
        #[derive(Clone, Copy, PartialEq, Debug)]
        enum Held {
            Playing,
            Frame,
            NoDecoder,
            Nothing,
        }
        fn apply(h: Held, s: Step) -> Held {
            match s {
                Step::None => h,
                Step::Start => Held::Playing,
                Step::Hold => Held::Frame,
                Step::ReleaseDecoder => Held::NoDecoder,
                Step::ReleaseAll => Held::Nothing,
            }
        }
        fn check(m: &Machine, h: Held, d: Decision, now: u64, log: &[(Decision, u64)]) {
            let mut m = m.clone();
            let mut h = h;
            let mut now = now;
            if m.next_check().is_none() {
                assert_eq!(m.clone().update(d, now + 1_000_000), Step::None, "{log:?}");
            }
            for _ in 0..10 {
                let Some(t) = m.next_check() else { break };
                now = now.max(t);
                let s = m.update(d, now);
                assert_ne!(
                    s,
                    Step::None,
                    "next_check was due but gave no step: {log:?}"
                );
                h = apply(h, s);
            }
            assert_eq!(m.next_check(), None, "{log:?}");
            assert_eq!(m.clone().update(d, now + 1_000_000), Step::None, "{log:?}");
            let want = match d {
                Decision::Play => Held::Playing,
                Decision::Pause { visible: true, .. } => Held::NoDecoder,
                Decision::Pause { visible: false, .. } => Held::Nothing,
            };
            assert_eq!(h, want, "{log:?}");
        }
        fn walk(m: &Machine, h: Held, now: u64, depth: u32, log: &mut Vec<(Decision, u64)>) {
            if depth == 0 {
                return;
            }
            for d in [Decision::Play, PEEK, COVERED] {
                for gap in [100u64, 400, 500, 5_000, 10_000] {
                    let t = now + gap;
                    let mut m2 = m.clone();
                    let h2 = apply(h, m2.update(d, t));
                    log.push((d, t));
                    check(&m2, h2, d, t, log);
                    walk(&m2, h2, t, depth - 1, log);
                    log.pop();
                }
            }
        }
        // The first input comes at time 0; later ones follow after each gap.
        let mut log = Vec::new();
        for d in [Decision::Play, PEEK, COVERED] {
            let mut m = Machine::new();
            let h = apply(Held::Playing, m.update(d, 0));
            log.push((d, 0));
            check(&m, h, d, 0, &log);
            walk(&m, h, 0, 4, &mut log);
            log.pop();
        }
    }

    /// Runs a machine the way the real caller does: only when the input
    /// changes and at `next_check`.
    fn drive(inputs: &[(u64, Decision)], until: u64) -> Vec<(u64, Step)> {
        let (mut m, mut steps) = (Machine::new(), Vec::new());
        let (mut next, mut now, mut due, mut current) = (0, 0u64, None::<u64>, Decision::Play);
        for _ in 0..10_000 {
            let input = inputs.get(next).map(|i| i.0);
            let t = match (input, due) {
                (Some(a), Some(b)) => a.min(b),
                (Some(a), None) => a,
                (None, Some(b)) => b,
                (None, None) => return steps,
            };
            if t > until {
                return steps;
            }
            now = now.max(t);
            if input.is_some_and(|a| a <= t) {
                current = inputs[next].1;
                next += 1;
            }
            match m.update(current, now) {
                Step::None => {}
                s => steps.push((now, s)),
            }
            due = m.next_check();
        }
        panic!("next_check kept coming due: {inputs:?}");
    }

    /// Runs a machine that is also called every 100 ms.
    fn drive_often(inputs: &[(u64, Decision)], until: u64) -> Vec<(u64, Step)> {
        let (mut m, mut steps) = (Machine::new(), Vec::new());
        let (mut next, mut current) = (0, Decision::Play);
        for now in (0..=until).step_by(100) {
            if inputs.get(next).is_some_and(|i| i.0 == now) {
                current = inputs[next].1;
                next += 1;
            }
            // One step per call: call again while there is another.
            for _ in 0..10 {
                match m.update(current, now) {
                    Step::None => break,
                    s => steps.push((now, s)),
                }
            }
        }
        steps
    }

    #[test]
    fn blip_is_noticed_when_called_only_at_changes() {
        // Covered from 11,000; a 100 ms visible blip at 20,000 changes nothing.
        let inputs = [
            (0, PEEK),
            (11_000, COVERED),
            (20_000, PEEK),
            (20_100, COVERED),
        ];
        assert_eq!(
            drive(&inputs, 40_000),
            [
                (500, Step::Hold),
                (10_500, Step::ReleaseDecoder),
                (21_000, Step::ReleaseAll)
            ]
        );
    }

    #[test]
    fn visible_for_5_s_then_a_short_cover_is_remembered() {
        // Visible since 5,000 is settled; the 300 ms cover at 10,300 is a blip.
        let inputs = [
            (0, COVERED),
            (5_000, PEEK),
            (10_300, COVERED),
            (10_600, PEEK),
        ];
        assert_eq!(
            drive(&inputs, 30_000),
            [(500, Step::Hold), (10_500, Step::ReleaseDecoder)]
        );
    }

    #[test]
    fn play_blip_does_not_restart_the_hidden_time() {
        let inputs = [
            (0, PEEK),
            (11_000, COVERED),
            (15_000, Decision::Play),
            (15_100, COVERED),
        ];
        assert_eq!(
            drive(&inputs, 40_000),
            [
                (500, Step::Hold),
                (10_500, Step::ReleaseDecoder),
                (21_000, Step::ReleaseAll)
            ]
        );
    }

    /// Calling more often must never change what happens or when.
    #[test]
    fn calling_every_100_ms_changes_nothing() {
        fn walk(inputs: &mut Vec<(u64, Decision)>, left: u32) {
            if let Some(&(last, _)) = inputs.last() {
                let until = last + 25_000;
                assert_eq!(
                    drive(inputs, until),
                    drive_often(inputs, until),
                    "{inputs:?}"
                );
            }
            if left == 0 {
                return;
            }
            let gaps: &[u64] = if inputs.is_empty() {
                &[0]
            } else {
                &[100, 400, 500, 5_000, 10_000]
            };
            for d in [Decision::Play, PEEK, COVERED] {
                for gap in gaps {
                    let t = inputs.last().map_or(0, |i| i.0) + gap;
                    inputs.push((t, d));
                    walk(inputs, left - 1);
                    inputs.pop();
                }
            }
        }
        walk(&mut Vec::new(), 4);
    }
}
