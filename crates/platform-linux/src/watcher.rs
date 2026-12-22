//! Watches the other windows and the computer, and passes on what is new.

use std::os::fd::BorrowedFd;
use std::time::{Duration, Instant};

use engine::pause::{Area, Computer};
use engine::watch::{Event, Notice, Seen, Watch};

use crate::bus::Buses;
use crate::desktop::Desktop;
use crate::wayland::{Problem, Wayland};
use crate::windows::{Look, Space, cover};

/// Changes come in groups; one look is enough for all of them.
const GATHER: Duration = Duration::from_millis(50);
/// Some programs change their titles many times a second.
const BETWEEN: Duration = Duration::from_millis(250);
/// Desktops do not say when a floating window moves.
const FLOATING: Duration = Duration::from_secs(2);
/// Where the battery is not announced either.
const POWER: Duration = Duration::from_secs(60);

pub struct Watcher {
    watch: Watch,
    desktop: Option<Desktop>,
    buses: Buses,
    ours: Vec<i32>,
    look: Look,
    rooms: Vec<Space>,
    unseen: Vec<Area>,
    looked: Instant,
    next_look: Option<Instant>,
    next_power: Option<Instant>,
}

impl Watcher {
    /// `ours`: the processes of this app. The first news comes with
    /// [`Watcher::read`].
    pub fn start(ours: Vec<i32>) -> Watcher {
        let desktop = Desktop::find();
        if desktop.is_none() {
            tracing::info!("This desktop does not tell about windows");
        }
        let now = Instant::now();
        Watcher {
            watch: Watch::default(),
            desktop,
            buses: Buses::open(),
            ours,
            look: Look::default(),
            rooms: Vec::new(),
            unseen: Vec::new(),
            looked: now,
            next_look: Some(now),
            next_power: None,
        }
    }

    /// When one of these is readable, [`Watcher::read`] has something to do.
    pub fn fds(&self) -> Vec<BorrowedFd<'_>> {
        let desktop = self.desktop.as_ref().and_then(Desktop::fd);
        self.buses.fds().chain(desktop).collect()
    }

    /// How long until [`Watcher::read`] has something to do anyway.
    pub fn wait(&self, w: &Wayland) -> Option<Duration> {
        let times = [self.next_look, self.next_power].into_iter().flatten();
        let times = times.map(|t| t.saturating_duration_since(Instant::now()));
        times.chain(w.unseen_wait()).min()
    }

    /// Whether everything asked at the start has been answered.
    pub fn is_ready(&self) -> bool {
        self.next_look.is_none_or(|t| t > self.looked) && !self.buses.waits()
    }

    fn look_soon(&mut self) {
        let soon = (Instant::now() + GATHER).max(self.looked + BETWEEN);
        self.next_look = Some(self.next_look.map_or(soon, |t| t.min(soon)));
    }

    /// Takes in what has changed, without waiting. To be called after
    /// [`Wayland::read`].
    pub fn read(&mut self, w: &mut Wayland) -> Result<Vec<Event>, Problem> {
        let now = Instant::now();
        let mut news = Vec::new();
        let told = self.buses.read();
        if told {
            let f = self.buses.facts;
            for (is, yes, no) in [
                (f.locked, Notice::Locked, Notice::Unlocked),
                (f.away, Notice::SwitchedAway, Notice::SwitchedBack),
                (f.asleep, Notice::Sleeping, Notice::Woke),
            ] {
                news.extend(self.watch.notice(if is { yes } else { no }));
            }
        }
        if !self.buses.ask_power_again {
            self.next_power = None;
        } else if self.next_power.is_none_or(|t| t <= now) {
            if self.next_power.is_some() {
                self.buses.ask_power();
            }
            self.next_power = Some(now + POWER);
        }

        let unseen = w.unseen();
        let mut changed = told || unseen != self.unseen;
        if let Some(desktop) = &mut self.desktop {
            let mut again = desktop.changed() || changed;
            if desktop.needs_rooms() {
                let rooms = w.rooms()?;
                again |= rooms != self.rooms;
                self.rooms = rooms;
            }
            if again {
                self.look_soon();
            }
        }
        self.unseen = unseen;
        if self.next_look.is_some_and(|t| t <= now) {
            changed = true;
            self.look_now(&mut news);
        }
        if changed {
            let mut windows = self.look.windows.clone();
            windows.extend(self.unseen.iter().map(|area| cover(*area)));
            news.extend(self.watch.look(Seen {
                windows,
                on_battery: self.buses.facts.on_battery,
                dark: self.buses.facts.dark,
                reduced_motion: self.buses.facts.reduced_motion,
            }));
        }
        Ok(news)
    }

    fn look_now(&mut self, news: &mut Vec<Event>) {
        self.looked = Instant::now();
        self.next_look = None;
        let Some(desktop) = &self.desktop else { return };
        // Without an answer, what was known stays.
        if let Some(look) = desktop.look(&self.ours, &self.rooms) {
            let old = std::mem::replace(&mut self.look, look);
            if old.works != self.look.works {
                news.push(Event::DisplaysChanged);
            }
            news.extend(self.watch.notice(if self.look.screens_off {
                Notice::ScreensOff
            } else {
                Notice::ScreensOn
            }));
        }
        // While the computer sleeps or is locked, its end brings a new look.
        let c = self.buses.facts;
        let nobody = c.locked || c.away || c.asleep;
        if (self.look.floating || self.look.screens_off) && !nobody {
            self.next_look = Some(self.looked + FLOATING);
        }
    }

    /// The settings window was opened or closed.
    pub fn set_ours(&mut self, ours: Vec<i32>) {
        self.ours = ours;
        self.look_soon();
    }

    pub fn seen(&self) -> &Seen {
        self.watch.seen()
    }

    pub fn computer(&self) -> Computer {
        self.watch.computer()
    }

    /// A display's area without its bars.
    pub fn work_area(&self, display: Area) -> Area {
        let mut works = self.look.works.iter();
        let found = works.find(|(area, _)| *area == display);
        found.map_or(display, |(_, work)| *work)
    }

    /// Whether the desktop itself says that nobody sees the wallpaper there.
    /// Windows alone do not prove that, as many are a little see-through.
    pub fn is_unseen(&self, display: Area) -> bool {
        self.unseen.contains(&display)
    }
}
