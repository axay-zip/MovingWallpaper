//! What counts as a window, what counts as news, and how often to look.
//!
//! macOS tells an app when others start, hide or come to the front, but not
//! when a window moves, opens or closes. So the window list is looked at
//! again now and then, and only a difference is passed on.

use engine::pause::{AppWindow, Area, Computer};

use crate::geometry::Rect;

/// How often to look while other windows are on the screen.
pub const BUSY_S: f64 = 1.0;
/// How often to look at an empty desktop: only a new window can come.
pub const EMPTY_S: f64 = 5.0;

/// One entry of the window list. Titles are not asked for: reading them needs
/// the person's permission to record the screen.
#[derive(Debug, Clone, PartialEq)]
pub struct Listed {
    pub pid: i32,
    /// The program's name.
    pub owner: String,
    /// 0 is an ordinary window, also a full-screen one. The desktop is below;
    /// the Dock, menus and the menu bar are above.
    pub layer: i64,
    pub alpha: f64,
    /// In points, from the top left of the main display.
    pub bounds: Rect,
}

/// The windows that can cover the wallpaper or count as an open app.
/// `ours`: the processes of this app.
pub fn app_windows(list: &[Listed], ours: &[i32]) -> Vec<AppWindow> {
    list.iter()
        .filter(|w| w.layer == 0 && w.bounds.width > 0.0 && w.bounds.height > 0.0)
        .map(|w| {
            let b = w.bounds;
            AppWindow {
                area: Area {
                    left: b.x.round() as i32,
                    top: b.y.round() as i32,
                    right: (b.x + b.width).round() as i32,
                    bottom: (b.y + b.height).round() as i32,
                },
                program: w.owner.clone(),
                // The list holds only what is on the screen.
                minimized: false,
                cloaked: false,
                transparent: w.alpha <= 0.0,
                ours: ours.contains(&w.pid),
            }
        })
        .collect()
}

/// `source`: what macOS says gives the power now.
pub fn on_battery(source: Option<&str>) -> bool {
    source == Some("Battery Power")
}

/// What macOS announces about the computer.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Notice {
    Locked,
    Unlocked,
    /// Another person's session is in front, or this one again.
    SwitchedAway,
    SwitchedBack,
    ScreensOff,
    ScreensOn,
    Sleeping,
    Woke,
}

/// What a look finds.
#[derive(Debug, Clone, PartialEq, Default)]
pub struct Seen {
    pub windows: Vec<AppWindow>,
    pub on_battery: bool,
    pub dark: bool,
    pub reduced_motion: bool,
}

#[derive(Debug, Clone, Copy, PartialEq)]
pub enum Event {
    WindowsChanged,
    DisplaysChanged,
    ComputerChanged(Computer),
    /// Dark mode or reduced motion.
    LookChanged,
}

/// Remembers the last look and gives only what is new.
#[derive(Debug, Default)]
pub struct Watch {
    seen: Seen,
    locked: bool,
    away: bool,
    screens_off: bool,
    asleep: bool,
}

impl Watch {
    pub fn seen(&self) -> &Seen {
        &self.seen
    }

    pub fn computer(&self) -> Computer {
        Computer {
            locked: self.locked || self.away,
            screen_off: self.screens_off || self.asleep,
            // Screen sharing shows the same desktop the person sees here.
            remote: false,
            on_battery: self.seen.on_battery,
        }
    }

    pub fn look(&mut self, now: Seen) -> Vec<Event> {
        let before = std::mem::replace(&mut self.seen, now);
        let now = &self.seen;
        let mut news = Vec::new();
        if before.on_battery != now.on_battery {
            news.push(Event::ComputerChanged(self.computer()));
        }
        if (before.dark, before.reduced_motion) != (now.dark, now.reduced_motion) {
            news.push(Event::LookChanged);
        }
        if before.windows != now.windows {
            news.push(Event::WindowsChanged);
        }
        news
    }

    pub fn notice(&mut self, n: Notice) -> Vec<Event> {
        let before = self.computer();
        match n {
            Notice::Locked => self.locked = true,
            Notice::Unlocked => self.locked = false,
            Notice::SwitchedAway => self.away = true,
            Notice::SwitchedBack => self.away = false,
            Notice::ScreensOff => self.screens_off = true,
            Notice::ScreensOn => self.screens_off = false,
            Notice::Sleeping => self.asleep = true,
            Notice::Woke => self.asleep = false,
        }
        let now = self.computer();
        if now == before {
            Vec::new()
        } else {
            vec![Event::ComputerChanged(now)]
        }
    }

    /// Seconds until the next look; `None` while nobody can see the desktop.
    pub fn next_look(&self) -> Option<f64> {
        let c = self.computer();
        if c.locked || c.screen_off {
            None
        } else if self.seen.windows.iter().any(|w| !w.ours) {
            Some(BUSY_S)
        } else {
            Some(EMPTY_S)
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn listed(owner: &str, layer: i64) -> Listed {
        Listed {
            pid: 100,
            owner: owner.into(),
            layer,
            alpha: 1.0,
            bounds: Rect {
                x: 10.0,
                y: 38.0,
                width: 800.5,
                height: 600.0,
            },
        }
    }

    fn seen(windows: usize) -> Seen {
        let list = vec![listed("Notes", 0); windows];
        Seen {
            windows: app_windows(&list, &[]),
            ..Seen::default()
        }
    }

    #[test]
    fn an_ordinary_window_counts() {
        let windows = app_windows(&[listed("Notes", 0)], &[]);
        assert_eq!(
            windows,
            vec![AppWindow {
                area: Area {
                    left: 10,
                    top: 38,
                    right: 811,
                    bottom: 638
                },
                program: "Notes".into(),
                minimized: false,
                cloaked: false,
                transparent: false,
                ours: false,
            }]
        );
    }

    #[test]
    fn system_windows_do_not_count() {
        let list = [
            listed("Dock", 20),
            listed("Window Server", 24),
            listed("Control Center", 25),
            // The desktop picture and the desktop icons.
            listed("Dock", -2_147_483_624),
            listed("Finder", -2_147_483_603),
        ];
        assert_eq!(app_windows(&list, &[]), vec![]);
    }

    #[test]
    fn own_windows_are_marked() {
        let windows = app_windows(&[listed("Settings", 0)], &[7, 100]);
        assert!(windows[0].ours);
    }

    #[test]
    fn an_invisible_window_covers_nothing() {
        let mut ghost = listed("Overlay", 0);
        ghost.alpha = 0.0;
        assert!(app_windows(&[ghost], &[])[0].transparent);
    }

    #[test]
    fn a_window_without_size_is_left_out() {
        let mut flat = listed("Helper", 0);
        flat.bounds.height = 0.0;
        assert_eq!(app_windows(&[flat], &[]), vec![]);
    }

    #[test]
    fn battery_needs_no_mains() {
        assert!(on_battery(Some("Battery Power")));
        assert!(!on_battery(Some("AC Power")));
        // A desktop computer on its emergency supply is not a laptop.
        assert!(!on_battery(Some("UPS Power")));
        assert!(!on_battery(None));
    }

    #[test]
    fn only_a_difference_is_news() {
        let mut w = Watch::default();
        assert_eq!(w.look(seen(1)), vec![Event::WindowsChanged]);
        assert_eq!(w.look(seen(1)), vec![]);
        let mut dark = seen(1);
        dark.dark = true;
        assert_eq!(w.look(dark.clone()), vec![Event::LookChanged]);
        dark.on_battery = true;
        let on_battery = w.look(dark);
        assert_eq!(on_battery, vec![Event::ComputerChanged(w.computer())]);
        assert!(w.computer().on_battery);
    }

    #[test]
    fn lock_and_unlock() {
        let mut w = Watch::default();
        let news = w.notice(Notice::Locked);
        assert_eq!(news, vec![Event::ComputerChanged(w.computer())]);
        assert!(w.computer().locked);
        assert_eq!(w.notice(Notice::Locked), vec![]);
        w.notice(Notice::Unlocked);
        assert!(!w.computer().locked);
    }

    #[test]
    fn another_persons_session_counts_as_locked() {
        let mut w = Watch::default();
        w.notice(Notice::Locked);
        w.notice(Notice::SwitchedAway);
        w.notice(Notice::Unlocked);
        assert!(w.computer().locked);
        w.notice(Notice::SwitchedBack);
        assert!(!w.computer().locked);
    }

    #[test]
    fn waking_with_the_screens_on_plays_again() {
        let mut w = Watch::default();
        w.notice(Notice::ScreensOff);
        w.notice(Notice::Sleeping);
        assert!(w.computer().screen_off);
        // A Mac can wake for a moment in the night with its screens off.
        assert_eq!(w.notice(Notice::Woke), vec![]);
        assert!(w.computer().screen_off);
        w.notice(Notice::ScreensOn);
        assert!(!w.computer().screen_off);
    }

    #[test]
    fn no_look_while_nobody_can_see() {
        let mut w = Watch::default();
        assert_eq!(w.next_look(), Some(EMPTY_S));
        w.look(seen(1));
        assert_eq!(w.next_look(), Some(BUSY_S));
        w.notice(Notice::ScreensOff);
        assert_eq!(w.next_look(), None);
        w.notice(Notice::ScreensOn);
        w.notice(Notice::Locked);
        assert_eq!(w.next_look(), None);
        w.notice(Notice::Unlocked);
        assert_eq!(w.next_look(), Some(BUSY_S));
    }

    #[test]
    fn own_windows_alone_are_an_empty_desktop() {
        let mut w = Watch::default();
        w.look(Seen {
            windows: app_windows(&[listed("Settings", 0)], &[100]),
            ..Seen::default()
        });
        assert_eq!(w.next_look(), Some(EMPTY_S));
    }
}
