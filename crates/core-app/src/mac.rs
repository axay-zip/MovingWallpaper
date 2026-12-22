//! The program on macOS: its start, menu bar item, timer and channel.
//! Everything happens on the main thread, one piece of news at a time.

mod real;

use std::cell::RefCell;
use std::path::PathBuf;
use std::sync::mpsc::Receiver;
use std::time::{Duration, SystemTime, UNIX_EPOCH};

use crate::controller::{Controller, Key, Launch, Platform, Played};
use crate::crash_guard::{CrashGuard, Start};
use crate::shared::{brand, next_wallpaper};
use engine::settings::{Loaded, Settings, config_dir};
use platform_macos::app::{self, MainThreadMarker, Moment};
use platform_macos::channel::{Incoming, Server, channel_path, connect};
use platform_macos::displays::displays;
use platform_macos::menu::{Choice, MenuBarItem};
use platform_macos::rules::VideoEvent;
use platform_macos::timer::Timer;
use platform_macos::watch::Event;
use platform_macos::watcher::Watcher;
use protocol::{Reply, Request, SettingsPatch};
use real::{Places, Real};

/// What happened, from any thread or callback.
enum News {
    Watched(Event),
    Played(Key, VideoEvent),
    /// Time to see how a video is getting on.
    Look(Key),
    Request(Incoming),
    /// A picture for a still is made, or not: display, wallpaper, file.
    Still(String, u64, Result<PathBuf, String>),
    Thumbnails,
    WindowEnded(u32),
    Chosen(Choice),
    Reopened,
    Tick,
    Quit,
}

struct App {
    ctl: Controller<Real>,
    guard: CrashGuard,
    menu: MenuBarItem,
    /// The controller's next look; made again after every piece of news.
    tick: Option<Timer>,
}

thread_local! {
    static APP: RefCell<Option<App>> = const { RefCell::new(None) };
}

/// Hands news to the main thread. Never handled before this returns, so
/// callbacks may use it while the app is busy.
fn post(news: News) {
    app::soon(move |mtm| handle(mtm, news));
}

fn now_epoch_ms() -> u64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|d| d.as_millis() as u64)
        .unwrap_or(0)
}

/// What is ready before macOS says that the program has started.
struct Prepared {
    name: String,
    places: Places,
    server: Option<Server>,
    inbox: Option<Receiver<Incoming>>,
    background: bool,
}

pub fn run() {
    let Some(mtm) = app::main_thread() else {
        return;
    };
    let args: Vec<String> = std::env::args().skip(1).collect();
    let has = |flag: &str| args.iter().any(|a| a == flag);
    let background = has("--background");

    let (name, identifier) = brand();
    let Some(places) = places(&name) else {
        return;
    };
    crate::logfile::start(&places.data.join("logs"));

    if has("--restore-background") {
        Real::new(mtm, places, None).restore_now();
        return;
    }
    let channel = match channel_path(&identifier) {
        Ok(path) => path,
        Err(e) => {
            tracing::error!("there is no safe place for the channel: {e}");
            return;
        }
    };
    // Commands for a running copy, as the menu sends them.
    let command = if has("--quit") {
        Some(Request::Quit)
    } else if has("--pause") {
        Some(Request::Pause(true))
    } else if has("--resume") {
        Some(Request::Pause(false))
    } else {
        None
    };
    if let Some(request) = command {
        ask_running_copy(&channel, request);
        return;
    }
    let (server, inbox) = match Server::start(&channel) {
        Ok((server, inbox)) => (Some(server), Some(inbox)),
        Err(e) if e.kind() == std::io::ErrorKind::AddrInUse => {
            // Already running: ask that copy to open its window, then end.
            if !background {
                ask_running_copy(&channel, Request::OpenWindow);
            }
            return;
        }
        Err(e) => {
            tracing::error!("the settings window cannot be served: {e}");
            (None, None)
        }
    };
    let prepared = RefCell::new(Some(Prepared {
        name,
        places,
        server,
        inbox,
        background,
    }));
    app::run(mtm, move |mtm, moment| match moment {
        Moment::Started { at_login } => {
            if let Some(prepared) = prepared.take() {
                started(mtm, prepared, at_login);
            }
        }
        Moment::Reopened => post(News::Reopened),
        Moment::Ending => ending(),
    });
}

fn started(mtm: MainThreadMarker, prepared: Prepared, at_login: bool) {
    let Prepared {
        name,
        places,
        server,
        inbox,
        background,
    } = prepared;
    let (settings, damaged) = match engine::settings::load(&places.settings) {
        Ok(Loaded::Fine(s)) => (s, false),
        Ok(Loaded::Recovered { settings, .. }) => (settings, true),
        Err(e) => {
            tracing::error!("the settings cannot be read: {e}");
            (Settings::default(), true)
        }
    };
    if damaged {
        tracing::warn!("the settings file was damaged; defaults are used and a copy was kept");
    }
    let (guard, start) = CrashGuard::begin(&places.data, now_epoch_ms());
    let crashed = match start {
        Start::Normal => None,
        Start::Paused { reason } => Some(reason),
    };

    let mut real = Real::new(mtm, places, server);
    let shown = displays(mtm);
    real.sync(&shown);
    let watcher = Watcher::start(mtm, Vec::new(), |event| post(News::Watched(event)));
    let computer = watcher.computer();
    real.watcher = Some(watcher);
    if let Some(inbox) = inbox {
        forward_requests(inbox);
    }
    let menu = MenuBarItem::new(mtm, &name, |choice| post(News::Chosen(choice)));

    let mut ctl = Controller::new(real, settings, shown);
    ctl.computer_changed(computer);
    let how = if background || at_login {
        Launch::Background
    } else {
        Launch::Normal
    };
    ctl.launch(how, crashed);
    let mut app = App {
        ctl,
        guard,
        menu,
        tick: None,
    };
    app.settle(mtm);
    APP.with(|cell| *cell.borrow_mut() = Some(app));
}

/// Puts everything back. Comes for quitting, logging out and shutting down.
fn ending() {
    // Busy only if macOS ends the program from inside one of our own calls.
    let app = APP.with(|cell| cell.try_borrow_mut().ok().and_then(|mut app| app.take()));
    if let Some(mut app) = app {
        app.ctl.quit();
        app.guard.clean_exit();
    }
}

fn places(name: &str) -> Option<Places> {
    let exe = std::env::current_exe().ok()?;
    let program_dir = exe.parent()?.to_path_buf();
    let library = PathBuf::from(std::env::var_os("HOME")?).join("Library");
    let own = std::env::var_os("MW_CONFIG_DIR");
    // Tests keep everything in one folder.
    let folder = |of: &str| config_dir(own.as_deref(), Some(library.join(of).as_os_str()), name);
    let data = folder("Application Support")?;
    Some(Places {
        settings: data.join("settings.toml"),
        data,
        cache: folder("Caches")?,
        program_dir,
    })
}

fn ask_running_copy(channel: &std::path::Path, request: Request) {
    match connect(channel, Duration::from_secs(3)) {
        Ok((client, _pushes)) => {
            if let Err(e) = client.request(request, Duration::from_secs(10)) {
                tracing::warn!("the running copy did not answer: {e:?}");
            }
        }
        Err(e) => tracing::warn!("cannot reach the running copy: {e}"),
    }
}

/// Requests arrive on the channel's threads; this hands them over.
fn forward_requests(inbox: Receiver<Incoming>) {
    let spawned = std::thread::Builder::new()
        .name("requests".into())
        .spawn(move || {
            while let Ok(incoming) = inbox.recv() {
                post(News::Request(incoming));
            }
        });
    if let Err(e) = spawned {
        tracing::error!("cannot start the request thread: {e}");
    }
}

fn handle(mtm: MainThreadMarker, news: News) {
    if matches!(news, News::Quit) {
        // `Moment::Ending` follows and needs the app, so it is not held here.
        app::quit(mtm);
        return;
    }
    let busy = APP.with(|cell| match cell.try_borrow_mut() {
        Ok(mut app) => {
            // Without an app the program is ending: nothing matters any more.
            if let Some(app) = app.as_mut() {
                app.take(mtm, news);
                app.settle(mtm);
            }
            None
        }
        Err(_) => Some(news),
    });
    // macOS may run other work inside a call of ours: come back after it.
    if let Some(news) = busy {
        app::later(Duration::from_millis(20), move |mtm| handle(mtm, news));
    }
}

impl App {
    fn take(&mut self, mtm: MainThreadMarker, news: News) {
        let ctl = &mut self.ctl;
        match news {
            News::Watched(Event::WindowsChanged) => ctl.windows_changed(),
            News::Watched(Event::DisplaysChanged) => {
                let shown = displays(mtm);
                ctl.platform.sync(&shown);
                ctl.displays_changed(shown);
            }
            News::Watched(Event::ComputerChanged(computer)) => ctl.computer_changed(computer),
            News::Watched(Event::LookChanged) => ctl.windows_theme_changed(),
            News::Played(key, event) => self.played(key, event),
            News::Look(key) => {
                for event in self.ctl.platform.look(key) {
                    self.played(key, event);
                }
            }
            News::Request(Incoming {
                request, responder, ..
            }) => {
                let reply = ctl.request(request);
                // A window that left in the meantime simply gets no answer.
                let _ = responder.reply(reply);
            }
            News::Still(display, wallpaper, made) => {
                let result = ctl.platform.put_still(&display, made);
                ctl.still_done(&display, wallpaper, result);
            }
            News::Thumbnails => ctl.thumbnails_ready(),
            News::WindowEnded(pid) => ctl.platform.window_ended(pid),
            News::Chosen(choice) => self.chosen(choice),
            News::Reopened => self.ask(Request::OpenWindow),
            News::Tick => ctl.tick(),
            News::Quit => {}
        }
    }

    fn played(&mut self, key: Key, event: VideoEvent) {
        let played = match event {
            VideoEvent::Started => return,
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
        self.ask(request);
    }

    fn ask(&mut self, request: Request) {
        if let Reply::Error { message, .. } = self.ctl.request(request) {
            tracing::warn!("menu: {message}");
        }
    }

    /// After every piece of news: the menu's switch and the next look.
    fn settle(&mut self, mtm: MainThreadMarker) {
        self.menu.set_wallpaper_on(self.ctl.settings().wallpaper_on);
        self.tick = self.ctl.next_wake().map(|at| {
            let wait = at.saturating_sub(self.ctl.platform.now_ms()).max(1);
            Timer::once(mtm, wait, |mtm| handle(mtm, News::Tick))
        });
    }
}
