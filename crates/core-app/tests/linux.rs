//! The whole program under a real Sway without a screen, with a pretend bar
//! for its icon. Needs `sway`, `grim`, `dbus-daemon` and GStreamer's encoders:
//! `cargo test -p core-app -- --ignored`
#![cfg(target_os = "linux")]

#[path = "../../platform-linux/tests/common/mod.rs"]
mod common;

use std::path::{Path, PathBuf};
use std::process::{Child, Command, Stdio};
use std::time::{Duration, Instant};

use common::{BLUE, GREEN, RED, Sway, near};
use dbus::arg::{PropMap, RefArg, Variant, prop_cast};
use dbus::channel::Channel;
use dbus::{Message, MessageType};
use gstreamer::prelude::*;
use protocol::link::{Client, PushReceiver};
use protocol::socket::{channel_path, connect};
use protocol::{Push, Reply, Request, SettingsPatch, State, System};

const FIRST: &str = "HEADLESS-1";
const SECOND: &str = "HEADLESS-2";
const MIDDLE: (usize, usize) = (300, 200);
const PATIENCE: Duration = Duration::from_secs(5);
const DBUS: &str = "org.freedesktop.DBus";
const WATCHER: &str = "org.kde.StatusNotifierWatcher";

/// Two seconds of one colour.
fn video(folder: &Path, name: &str, colour: &str) -> PathBuf {
    gstreamer::init().unwrap();
    let file = folder.join(name);
    let text = format!(
        "videotestsrc num-buffers=60 pattern=solid-color foreground-color={colour} \
         ! video/x-raw,format=I420,width=640,height=480,framerate=30/1 \
         ! openh264enc ! h264parse ! mp4mux ! filesink location=\"{}\"",
        file.display()
    );
    let pipeline = gstreamer::parse::launch(&text).unwrap();
    pipeline.set_state(gstreamer::State::Playing).unwrap();
    let kinds = [gstreamer::MessageType::Eos, gstreamer::MessageType::Error];
    let time = gstreamer::ClockTime::from_seconds(20);
    let end = pipeline.bus().unwrap().timed_pop_filtered(time, &kinds);
    pipeline.set_state(gstreamer::State::Null).unwrap();
    assert_eq!(end.unwrap().type_(), gstreamer::MessageType::Eos);
    file
}

#[track_caller]
fn until<T>(what: &str, mut look: impl FnMut() -> Option<T>) -> T {
    let start = Instant::now();
    loop {
        if let Some(found) = look() {
            return found;
        }
        assert!(start.elapsed() < PATIENCE, "{what}");
        std::thread::sleep(Duration::from_millis(20));
    }
}

/// A bus with a bar and a place for messages on it.
struct Bar {
    daemon: Child,
    channel: Channel,
    address: String,
    messages: Vec<Message>,
}

impl Bar {
    fn start(folder: &Path) -> Bar {
        let socket = folder.join("bus");
        let address = format!("unix:path={}", socket.display());
        let daemon = Command::new("dbus-daemon")
            .args(["--session", "--nofork", "--address"])
            .arg(&address)
            .stderr(Stdio::null())
            .spawn()
            .expect("dbus-daemon is not installed");
        until("no bus", || socket.exists().then_some(()));
        let mut channel = Channel::open_private(&address).unwrap();
        channel.register().unwrap();
        let mut bar = Bar {
            daemon,
            channel,
            address,
            messages: Vec::new(),
        };
        for name in [WATCHER, "org.freedesktop.Notifications"] {
            let m = Message::call_with_args(DBUS, "/", DBUS, "RequestName", (name, 0u32));
            bar.ask(m);
        }
        let rule = "type='signal',interface='com.canonical.dbusmenu'";
        bar.ask(Message::call_with_args(
            DBUS,
            "/",
            DBUS,
            "AddMatch",
            (rule,),
        ));
        bar
    }

    /// Keeps other messages for [`Bar::told`].
    #[track_caller]
    fn ask(&mut self, m: Message) -> Message {
        let serial = self.channel.send(m).unwrap();
        self.channel.flush();
        let mut answer = until("no answer", || {
            self.collect();
            let mut all = self.messages.iter();
            let at = all.position(|m| m.get_reply_serial() == Some(serial))?;
            Some(self.messages.remove(at))
        });
        answer.as_result().unwrap();
        answer
    }

    fn collect(&mut self) {
        let _ = self.channel.read_write(Some(Duration::ZERO));
        while let Some(m) = self.channel.pop_message() {
            if m.msg_type() == MessageType::MethodCall && !m.get_no_reply() {
                self.channel.send(m.method_return().append1(1u32)).unwrap();
            }
            self.messages.push(m);
        }
        self.channel.flush();
    }

    #[track_caller]
    fn told(&mut self, member: &str) -> Message {
        until(member, || {
            self.collect();
            let mut all = self.messages.iter();
            let at = all.position(|m| m.member().as_deref() == Some(member))?;
            Some(self.messages.remove(at))
        })
    }

    #[track_caller]
    fn click(&mut self, item: &str, number: i32) {
        let menu = "com.canonical.dbusmenu";
        let m = Message::call_with_args(item, "/MenuBar", menu, "Event", (number, "clicked"));
        self.ask(m.append2(Variant(0i32), 0u32));
    }
}

impl Drop for Bar {
    fn drop(&mut self) {
        let _ = self.daemon.kill();
        let _ = self.daemon.wait();
    }
}

struct Program {
    process: Child,
    /// Counts as an open settings window.
    client: Option<(Client, PushReceiver)>,
}

impl Program {
    fn command(sway: &Sway, bar: &Bar, args: &[&str]) -> Command {
        // On its own, so that no settings window is found beside it.
        let program = sway.path().join("app/core-app");
        if !program.exists() {
            std::fs::create_dir_all(program.parent().unwrap()).unwrap();
            std::fs::copy(env!("CARGO_BIN_EXE_core-app"), &program).unwrap();
        }
        let mut c = Command::new(program);
        c.args(args)
            .env("XDG_RUNTIME_DIR", sway.path())
            .env("WAYLAND_DISPLAY", "wayland-1")
            .env("MW_CONFIG_DIR", sway.path().join("own"))
            .env("DBUS_SESSION_BUS_ADDRESS", &bar.address)
            .env("DBUS_SYSTEM_BUS_ADDRESS", &bar.address)
            // Desktops without X11 have none.
            .env_remove("DISPLAY")
            .env_remove("SWAYSOCK")
            .env_remove("HYPRLAND_INSTANCE_SIGNATURE");
        c
    }

    fn start(sway: &Sway, bar: &Bar) -> Program {
        let process = Program::command(sway, bar, &["--background"])
            .spawn()
            .unwrap();
        let brand = include_str!("../../../branding.toml");
        let mut lines = brand.lines();
        let line = lines.find_map(|l| l.strip_prefix("identifier = "));
        let identifier = line.unwrap().trim_matches('"');
        let name = channel_path(identifier).unwrap();
        let socket = sway.path().join(name.file_name().unwrap());
        let client = Some(connect(&socket, PATIENCE).unwrap());
        Program { process, client }
    }

    #[track_caller]
    fn ask(&self, request: Request) -> Reply {
        let (client, _) = self.client.as_ref().unwrap();
        let reply = client.request(request, PATIENCE).unwrap();
        assert!(!matches!(reply, Reply::Error { .. }), "{reply:?}");
        reply
    }

    #[track_caller]
    fn state(&self) -> State {
        match self.ask(Request::GetState) {
            Reply::State(state) => *state,
            other => panic!("{other:?}"),
        }
    }

    #[track_caller]
    fn apply(&self, id: u64, display: &str) {
        let displays = vec![display.to_string()];
        self.ask(Request::Apply {
            id,
            displays,
            confirmed: true,
        });
    }
}

impl Drop for Program {
    fn drop(&mut self) {
        let _ = self.process.kill();
        let _ = self.process.wait();
    }
}

fn ended(process: &mut Child) -> i32 {
    until("it does not end", || process.try_wait().unwrap())
        .code()
        .expect("it crashed")
}

#[test]
#[ignore = "starts Sway"]
fn the_whole_program() {
    let sway = Sway::start();
    let mut bar = Bar::start(sway.path());
    let files = vec![
        video(sway.path(), "red.mp4", "0xffc80000"),
        video(sway.path(), "green.mp4", "0xff00c800"),
    ];
    let mut program = Program::start(&sway, &bar);

    // Nothing is chosen yet, so the person's own background stays.
    let state = program.state();
    assert_eq!(state.system, System::Linux);
    assert_eq!(state.displays.len(), 2);
    let autostart = sway.path().join("own/autostart");
    let entries = || std::fs::read_dir(&autostart).unwrap().count();
    assert_eq!(entries(), 1, "it starts with the computer");
    sway.until(FIRST, MIDDLE, BLUE, None);

    // Videos, as the settings window asks for them.
    program.ask(Request::AddFiles(files.clone()));
    let library = program.state().settings.library;
    let id = |file: &PathBuf| library.iter().find(|w| w.path == *file).unwrap().id;
    let (red, green) = (id(&files[0]), id(&files[1]));
    let pond = library.iter().find(|w| w.path.ends_with("scene:pond-3"));
    let pond = pond.or(library
        .iter()
        .find(|w| w.path.to_string_lossy().starts_with("scene:pond")));
    let pond = pond.expect("scenes are in the library").id;
    let displays: Vec<String> = state.displays.iter().map(|d| d.id.clone()).collect();
    program.apply(red, &displays[0]);
    program.apply(green, &displays[1]);
    sway.until(FIRST, MIDDLE, RED, None);
    sway.until(SECOND, MIDDLE, GREEN, None);
    match program.ask(Request::Inspect {
        id: red,
        displays: displays.clone(),
    }) {
        Reply::Inspection(i) => {
            let m = i.media;
            assert_eq!((m.width, m.height, m.codec.as_str()), (640, 480, "h264"));
            assert!((m.fps - 30.0).abs() < 0.1 && !m.ten_bit, "{m:?}");
        }
        other => panic!("{other:?}"),
    }
    let count = library.len();
    let made = until("no thumbnails", || {
        let made = program.state().thumbnails;
        (made.len() == count).then_some(made)
    });
    for file in made.values() {
        let bytes = std::fs::read(file).unwrap();
        assert!(bytes.starts_with(&[0xFF, 0xD8]), "{file} is no JPEG");
    }

    // The icon and its menu.
    let item: String = bar.told("RegisterStatusNotifierItem").read1().unwrap();
    let properties = "org.freedesktop.DBus.Properties";
    let m = Message::call_with_args(
        item.as_str(),
        "/StatusNotifierItem",
        properties,
        "GetAll",
        ("org.kde.StatusNotifierItem",),
    );
    let facts: PropMap = bar.ask(m).read1().unwrap();
    assert_eq!(prop_cast::<String>(&facts, "Status").unwrap(), "Active");
    assert_eq!(facts["IconPixmap"].0.signature().to_string(), "a(iiay)");
    let menu = "com.canonical.dbusmenu";
    let wanted = (0i32, -1i32, Vec::<String>::new());
    let m = Message::call_with_args(item.as_str(), "/MenuBar", menu, "GetLayout", wanted);
    let layout = bar.ask(m);
    type Entry = (i32, PropMap, Vec<Variant<Box<dyn RefArg>>>);
    let (_, (number, _, entries_shown)): (u32, Entry) = layout.read2().unwrap();
    assert_eq!((number, entries_shown.len()), (0, 7));

    // Paused for long: the players go, their pictures stay.
    program.apply(pond, &displays[1]);
    let not = |got: [u8; 3], colour| !near(got, colour);
    until("no pond", || {
        let got = sway.pixel(SECOND, MIDDLE)?;
        (not(got, GREEN) && not(got, BLUE)).then_some(())
    });
    bar.click(&item, 2);
    until("not paused", || {
        (program.state().paused.len() == 2).then_some(())
    });
    std::thread::sleep(Duration::from_secs(1));
    let held = sway.pixel(SECOND, MIDDLE).unwrap();
    let threads = |p: &Program| {
        let tasks = format!("/proc/{}/task", p.process.id());
        std::fs::read_dir(tasks).unwrap().count()
    };
    let playing = threads(&program);
    std::thread::sleep(Duration::from_secs(11));
    assert!(threads(&program) < playing, "the decoder is still there");
    assert!(near(sway.pixel(SECOND, MIDDLE).unwrap(), held));
    sway.until(FIRST, MIDDLE, RED, None);
    bar.click(&item, 2);
    until("still paused", || {
        program.state().paused.is_empty().then_some(())
    });
    program.apply(green, &displays[0]);
    sway.until(FIRST, MIDDLE, GREEN, None);

    // The switch in the menu.
    bar.click(&item, 5);
    sway.until(FIRST, MIDDLE, BLUE, None);
    bar.told("ItemsPropertiesUpdated");
    bar.click(&item, 5);
    sway.until(FIRST, MIDDLE, GREEN, None);

    // A second copy asks the first for its window, which is open.
    let again = || {
        let mut second = Program::command(&sway, &bar, &[]).spawn().unwrap();
        assert_eq!(ended(&mut second), 0);
    };
    again();
    let (_, pushes) = program.client.as_ref().unwrap();
    until("no page is shown", || {
        let push = pushes.recv_timeout(PATIENCE).unwrap();
        matches!(push, Push::ShowPage(_)).then_some(())
    });

    program.ask(Request::SetSettings(SettingsPatch {
        start_with_computer: Some(false),
        ..SettingsPatch::default()
    }));
    assert_eq!(entries(), 0);

    // Closed, and none is installed here: the person is told.
    program.client = None;
    std::thread::sleep(Duration::from_millis(200));
    again();
    bar.told("Notify");

    // The system asks it to end, as at logout.
    let id = program.process.id().to_string();
    Command::new("kill").arg(id).status().unwrap();
    assert_eq!(ended(&mut program.process), 0);
    sway.until(FIRST, MIDDLE, BLUE, None);
}
