//! What a system reports about other windows and the computer, and what of it
//! is news. Shared by the systems that are looked at rather than hooked into.

use crate::pause::{AppWindow, Computer};

/// What the system announces about the computer.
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

    /// Whether nobody can see the desktop now.
    pub fn hidden(&self) -> bool {
        let c = self.computer();
        c.locked || c.screen_off
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::pause::Area;

    fn seen(windows: usize) -> Seen {
        let window = AppWindow {
            area: Area {
                left: 0,
                top: 0,
                right: 800,
                bottom: 600,
            },
            program: "Notes".into(),
            minimized: false,
            cloaked: false,
            transparent: false,
            ours: false,
        };
        Seen {
            windows: vec![window; windows],
            ..Seen::default()
        }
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
    fn hidden_while_locked_or_dark() {
        let mut w = Watch::default();
        assert!(!w.hidden());
        w.notice(Notice::Sleeping);
        assert!(w.hidden());
        w.notice(Notice::Woke);
        w.notice(Notice::Locked);
        assert!(w.hidden());
        w.notice(Notice::Unlocked);
        assert!(!w.hidden());
    }
}
