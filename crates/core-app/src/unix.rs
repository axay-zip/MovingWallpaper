//! What the programs for macOS and Linux have in common: how they start, how
//! a second copy talks to the running one, and the making of thumbnails.

use std::collections::BTreeMap;
use std::path::{Path, PathBuf};
use std::sync::mpsc::Receiver;
use std::sync::{Arc, Mutex};
use std::time::{Duration, SystemTime, UNIX_EPOCH};

use engine::library::Wallpaper;
use engine::scene::Scene;
use engine::scene::show::SceneSetup;
use engine::settings::{Loaded, Settings};
use protocol::Request;
use protocol::socket::{Incoming, Server, connect};

use crate::shared::{Thumbnails, scene_id, thumbnail_setup, tidy_thumbnails};

pub fn now_epoch_ms() -> u64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|d| d.as_millis() as u64)
        .unwrap_or(0)
}

/// A command for a running copy, as the menu sends them.
pub fn command(args: &[String]) -> Option<Request> {
    args.iter().find_map(|a| match a.as_str() {
        "--quit" => Some(Request::Quit),
        "--pause" => Some(Request::Pause(true)),
        "--resume" => Some(Request::Pause(false)),
        _ => None,
    })
}

pub fn ask_running_copy(channel: &Path, request: Request) {
    match connect(channel, Duration::from_secs(3)) {
        Ok((client, _pushes)) => {
            if let Err(e) = client.request(request, Duration::from_secs(10)) {
                tracing::warn!("the running copy did not answer: {e:?}");
            }
        }
        Err(e) => tracing::warn!("cannot reach the running copy: {e}"),
    }
}

/// The channel for the settings window.
pub enum Channel {
    Ours(Server, Receiver<Incoming>),
    /// Another copy of the app already runs.
    Taken,
    /// The wallpaper plays, but no window can be opened.
    Broken,
}

pub fn serve(channel: &Path) -> Channel {
    match Server::start(channel) {
        Ok((server, inbox)) => Channel::Ours(server, inbox),
        Err(e) if e.kind() == std::io::ErrorKind::AddrInUse => Channel::Taken,
        Err(e) => {
            tracing::error!("the settings window cannot be served: {e}");
            Channel::Broken
        }
    }
}

/// Requests arrive on the channel's threads; this hands them over.
pub fn forward_requests(inbox: Receiver<Incoming>, post: impl Fn(Incoming) + Send + 'static) {
    let spawned = std::thread::Builder::new()
        .name("requests".into())
        .spawn(move || inbox.into_iter().for_each(post));
    if let Err(e) = spawned {
        tracing::error!("cannot start the request thread: {e}");
    }
}

pub fn load_settings(file: &Path) -> Settings {
    match engine::settings::load(file) {
        Ok(Loaded::Fine(settings)) => settings,
        Ok(Loaded::Recovered { settings, .. }) => {
            tracing::warn!("the settings file was damaged; defaults are used and a copy was kept");
            settings
        }
        Err(e) => {
            tracing::error!("the settings cannot be read: {e}");
            Settings::default()
        }
    }
}

/// One thumbnail to make.
pub struct Job {
    pub media: PathBuf,
    /// For a scene, what to draw instead.
    pub scene: Option<SceneSetup>,
    out: PathBuf,
}

/// Makes the library's thumbnails one after another on a thread of its own,
/// which ends when all are there.
#[derive(Default)]
pub struct Thumbnailer {
    list: Thumbnails,
    queue: Arc<Mutex<Vec<Arc<Job>>>>,
    scenes: BTreeMap<u64, Scene>,
}

impl Thumbnailer {
    /// `make` writes one picture; `tell` runs after each.
    pub fn update(
        &mut self,
        folder: &Path,
        library: &[Wallpaper],
        dark: bool,
        make: fn(&Job, &Path) -> Result<(), String>,
        tell: impl Fn() + Send + 'static,
    ) {
        if std::fs::create_dir_all(folder).is_err() {
            tracing::warn!("the folder for thumbnails cannot be made");
            return;
        }
        let scenes = library.iter().filter_map(|w| Some((w.id, w.scene()?)));
        self.scenes = scenes.collect();
        self.list = tidy_thumbnails(folder, library, dark);
        let missing = self.list.values().filter(|(_, out)| !out.is_file());
        let missing: Vec<_> = missing
            .map(|(media, out)| {
                let scene = self.scene(media).map(|s| thumbnail_setup(s, dark));
                let (media, out) = (media.clone(), out.clone());
                Arc::new(Job { media, scene, out })
            })
            .collect();
        if missing.is_empty() {
            return;
        }
        let mut queue = self.queue.lock().unwrap();
        let start = queue.is_empty();
        queue.extend(missing);
        drop(queue);
        if !start {
            return;
        }
        let queue = self.queue.clone();
        let spawned = std::thread::Builder::new()
            .name("thumbnails".into())
            .spawn(move || work(&queue, make, tell));
        if let Err(e) = spawned {
            tracing::warn!("cannot start making thumbnails: {e}");
            self.queue.lock().unwrap().clear();
        }
    }

    /// The scene behind a library path, if it is one.
    pub fn scene(&self, path: &Path) -> Option<Scene> {
        self.scenes.get(&scene_id(path)?).copied()
    }

    /// The pictures that are ready, by wallpaper.
    pub fn ready(&self) -> BTreeMap<u64, String> {
        let ready = self.list.iter().filter(|(_, (_, out))| out.is_file());
        ready
            .map(|(id, (_, out))| (*id, out.to_string_lossy().into_owned()))
            .collect()
    }
}

fn work(
    queue: &Mutex<Vec<Arc<Job>>>,
    make: fn(&Job, &Path) -> Result<(), String>,
    tell: impl Fn(),
) {
    loop {
        let Some(job) = queue.lock().unwrap().first().cloned() else {
            return;
        };
        // Written beside, then renamed: the window never sees half a picture.
        let part = job.out.with_extension("part");
        match make(&job, &part) {
            Ok(()) => {
                let _ = std::fs::rename(&part, &job.out);
            }
            Err(why) => tracing::warn!("no thumbnail: {why}"),
        }
        let _ = std::fs::remove_file(&part);
        let mut waiting = queue.lock().unwrap();
        waiting.retain(|j| j.out != job.out);
        let more = !waiting.is_empty();
        drop(waiting);
        tell();
        if !more {
            return;
        }
    }
}
