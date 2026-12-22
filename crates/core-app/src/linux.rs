//! The program on Linux: its start, tray icon and channel, and the loop that
//! everything happens in, one piece of news at a time.

mod real;
mod thumbnail;

use std::path::{Path, PathBuf};
use std::sync::mpsc::{Receiver, Sender, channel};
use std::time::{Duration, Instant};

use engine::settings::config_dir;
use engine::watch::Event;
use platform_linux::VideoEvent;
use platform_linux::ending::Ending;
use platform_linux::tray::{Choice, Tray, notify};
use platform_linux::waker::Waker;
use platform_linux::watcher::Watcher;
use platform_linux::wayland::{Problem, Wayland};
use protocol::socket::{Incoming, channel_path};
use protocol::{Reply, Request, SettingsPatch};

use crate::controller::{Controller, Key, Launch, Platform, Played};
use crate::crash_guard::{CrashGuard, Start};
use crate::shared::{brand, next_wallpaper};
use crate::unix::{
    Channel, ask_running_copy, command, forward_requests, load_settings, now_epoch_ms, serve,
};
use real::{Places, Real};

/// How long the desktop and the system get to describe themselves at the
/// start, so that nothing plays behind a window only to be stopped again.
const FIRST_LOOK: Duration = Duration::from_millis(500);

/// What other threads have to say, and what has to wait for its turn.
enum News {
    Played(Key, VideoEvent),
    Request(Incoming),
    Thumbnails,
    WindowEnded(u32),
    Quit,
}

/// Hands news to the loop, from any thread.
#[derive(Clone)]
struct Mailbox {
    to: Sender<News>,
    waker: Waker,
}

impl Mailbox {
    fn post(&self, news: News) {
        // Without a loop the program is ending: nothing matters any more.
        if self.to.send(news).is_ok() {
            self.waker.wake();
        }
    }
}

struct App {
    ctl: Controller<Real>,
    inbox: Receiver<News>,
    waker: Waker,
    ending: Ending,
    tray: Option<Tray>,
    quit: bool,
}

pub fn run() {
    platform_linux::probe::keep_memory_small();
    let args: Vec<String> = std::env::args().skip(1).collect();
    if args.first().is_some_and(|a| a == thumbnail::FLAG) {
        return thumbnail::make(&args[1..]);
    }
    let has = |flag: &str| args.iter().any(|a| a == flag);
    let background = has("--background");
    if has("--restore-background") {
        // The person's own background was never touched.
        return;
    }
    let (name, identifier) = brand();
    let Some(places) = places(&name) else {
        eprintln!("There is no home folder.");
        std::process::exit(1);
    };
    crate::logfile::start(&places.data.join("logs"));

    let socket = match channel_path(&identifier) {
        Ok(path) => path,
        Err(e) => {
            tracing::error!("there is no safe place for the channel: {e}");
            give_up(
                &name,
                "The app could not start: XDG_RUNTIME_DIR is not set.",
            );
        }
    };
    if let Some(request) = command(&args) {
        return ask_running_copy(&socket, request);
    }
    let (server, requests) = match serve(&socket) {
        Channel::Ours(server, requests) => (Some(server), Some(requests)),
        Channel::Taken => {
            // Ask that copy to open its window, then end.
            if !background {
                ask_running_copy(&socket, Request::OpenWindow);
            }
            return;
        }
        Channel::Broken => (None, None),
    };

    let w = match Wayland::connect() {
        Ok(w) => w,
        Err(e) => {
            tracing::error!("{e}");
            drop(server);
            give_up(&name, &e.to_string());
        }
    };
    let (ending, waker) = match (Ending::watch(), Waker::new()) {
        (Ok(ending), Ok(waker)) => (ending, waker),
        (Err(e), _) | (_, Err(e)) => {
            tracing::error!("the program cannot wait for news: {e}");
            return;
        }
    };
    let (to, inbox) = channel();
    let waker_for_loop = waker.clone();
    let mailbox = Mailbox { to, waker };
    if let Some(requests) = requests {
        let mailbox = mailbox.clone();
        forward_requests(requests, move |r| mailbox.post(News::Request(r)));
    }

    let settings = load_settings(&places.settings);
    let (guard, start) = CrashGuard::begin(&places.data, now_epoch_ms());
    let crashed = match start {
        Start::Normal => None,
        Start::Paused { reason } => Some(reason),
    };
    let tray = Tray::open(&name, &identifier, settings.wallpaper_on);
    let app = (name.clone(), identifier);
    let mut real = Real::new(w, Watcher::start(Vec::new()), app, places, server, mailbox);
    if let Err(e) = first_look(&mut real) {
        tracing::error!("{e}");
        return;
    }
    let (shown, computer) = (real.displays(), real.watcher.computer());
    let mut ctl = Controller::new(real, settings, shown);
    ctl.computer_changed(computer);
    let how = if background {
        Launch::Background
    } else {
        Launch::Normal
    };
    ctl.launch(how, crashed);

    let mut app = App {
        ctl,
        inbox,
        waker: waker_for_loop,
        ending,
        tray,
        quit: false,
    };
    let ended = app.run();
    if let Err(e) = &ended {
        tracing::error!("{e}");
    }
    // A desktop that ends is no crash, unless it threw this program out.
    let thrown_out = ended.is_err() && app.ctl.platform.w.is_thrown_out();
    app.ctl.quit();
    if thrown_out {
        std::process::exit(1);
    }
    guard.clean_exit();
}

/// Says why on the desktop, as nobody may see a terminal.
fn give_up(name: &str, why: &str) -> ! {
    eprintln!("{why}");
    notify(name, why);
    std::process::exit(1);
}

/// Waits until windows, bars, lock and battery are known, but not for long.
fn first_look(real: &mut Real) -> Result<(), Problem> {
    let end = Instant::now() + FIRST_LOOK;
    loop {
        real.w.read()?;
        // Nobody follows the news yet; the state is asked for afterwards.
        real.watcher.read(&mut real.w)?;
        let left = end.saturating_duration_since(Instant::now());
        if real.watcher.is_ready() || left.is_zero() {
            return Ok(());
        }
        let wait = real.watcher.wait(&real.w).map_or(left, |t| t.min(left));
        let mut fds = real.watcher.fds();
        fds.push(real.w.fd());
        platform_linux::wait(&fds, Some(wait));
    }
}

/// The person's folder of one kind: from the environment, or below home.
fn folder(variable: &str, usual: &str) -> Option<PathBuf> {
    let set = std::env::var_os(variable).map(PathBuf::from);
    // A path that is not whole is to be ignored, says the standard.
    let set = set.filter(|p| p.is_absolute());
    set.or_else(|| Some(Path::new(&std::env::var_os("HOME")?).join(usual)))
}

fn places(name: &str) -> Option<Places> {
    let program = std::env::current_exe().ok()?;
    let own_name = name.to_lowercase().replace(' ', "-");
    // Tests keep everything in one folder.
    let test = std::env::var_os("MW_CONFIG_DIR");
    let own = |base: &Path| config_dir(test.as_deref(), Some(base.as_os_str()), &own_name);
    let config = folder("XDG_CONFIG_HOME", ".config")?;
    Some(Places {
        settings: own(&config)?.join("settings.toml"),
        data: own(&folder("XDG_DATA_HOME", ".local/share")?)?,
        cache: own(&folder("XDG_CACHE_HOME", ".cache")?)?,
        config: test.map_or(config, PathBuf::from),
        program,
    })
}

impl App {
    /// Until the person quits, the system asks for it, or the desktop ends.
    fn run(&mut self) -> Result<(), Problem> {
        loop {
            while let Ok(news) = self.inbox.try_recv() {
                self.take(news);
            }
            let chosen = self.tray.as_mut().map(Tray::read).unwrap_or_default();
            for choice in chosen {
                self.chosen(choice);
            }
            let now = self.ctl.platform.now_ms();
            if self.ctl.next_wake().is_some_and(|t| t <= now) {
                self.ctl.tick();
            }
            for (key, event) in self.ctl.platform.step() {
                self.played(key, event);
            }
            if self.quit {
                return Ok(());
            }
            // Drawing takes in messages of the desktop, so this comes last.
            if self.look_around()? {
                continue;
            }
            if let Some(tray) = &mut self.tray {
                tray.set_wallpaper_on(self.ctl.settings().wallpaper_on);
            }
            self.wait();
        }
    }

    /// What the desktop and the system say. True if something was new.
    fn look_around(&mut self) -> Result<bool, Problem> {
        let real = &mut self.ctl.platform;
        if let Some(problem) = real.problem.take() {
            return Err(problem);
        }
        let displays = real.w.read()?;
        let mut events = real.watcher.read(&mut real.w)?;
        if displays && !events.contains(&Event::DisplaysChanged) {
            events.insert(0, Event::DisplaysChanged);
        }
        for event in &events {
            match event {
                Event::WindowsChanged => self.ctl.windows_changed(),
                Event::DisplaysChanged => {
                    self.ctl.platform.follow_displays();
                    let shown = self.ctl.platform.displays();
                    self.ctl.displays_changed(shown);
                }
                Event::ComputerChanged(computer) => self.ctl.computer_changed(*computer),
                Event::LookChanged => self.ctl.windows_theme_changed(),
            }
        }
        Ok(!events.is_empty())
    }

    fn wait(&mut self) {
        let real = &self.ctl.platform;
        let next = self.ctl.next_wake();
        let next = next.map(|t| Duration::from_millis(t.saturating_sub(real.now_ms())));
        let times = [next, real.wait(), real.watcher.wait(&real.w)];
        let time = times.into_iter().flatten().min();
        let mut fds = vec![self.waker.fd(), self.ending.fd(), real.w.fd()];
        fds.extend(real.watcher.fds());
        fds.extend(self.tray.as_ref().and_then(Tray::fd));
        let ready = platform_linux::wait(&fds, time);
        if ready.first() == Some(&true) {
            self.waker.clear();
        }
        if ready.get(1) == Some(&true) {
            self.ending.clear();
            self.quit = true;
        }
    }

    fn take(&mut self, news: News) {
        match news {
            News::Played(key, event) => self.played(key, event),
            News::Request(Incoming {
                request, responder, ..
            }) => {
                let reply = self.ctl.request(request);
                // A window that left in the meantime simply gets no answer.
                let _ = responder.reply(reply);
            }
            News::Thumbnails => self.ctl.thumbnails_ready(),
            News::WindowEnded(pid) => self.ctl.platform.window_ended(pid),
            News::Quit => self.quit = true,
        }
    }

    fn played(&mut self, key: Key, event: VideoEvent) {
        let played = match event {
            VideoEvent::FirstFrame => Played::FirstFrame { hardware: true },
            VideoEvent::Failed(why) => Played::Failed(why),
        };
        self.ctl.played(key, played);
    }

    fn chosen(&mut self, choice: Choice) {
        let request = match choice {
            Choice::Open => Request::OpenWindow,
            Choice::Pause => {
                let mut reasons = self.ctl.state().paused.into_values();
                Request::Pause(!reasons.any(|r| r == engine::pause::Reason::User))
            }
            Choice::Next => match next_wallpaper(self.ctl.settings()) {
                Some(request) => request,
                None => return,
            },
            Choice::Wallpaper => Request::SetSettings(SettingsPatch {
                wallpaper_on: Some(!self.ctl.settings().wallpaper_on),
                ..SettingsPatch::default()
            }),
            Choice::Quit => Request::Quit,
        };
        if let Reply::Error { message, .. } = self.ctl.request(request) {
            tracing::warn!("tray: {message}");
        }
    }
}
