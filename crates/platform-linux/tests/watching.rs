//! What the watcher sees of windows, bars, a lock screen and the computer.
//! Needs `sway`, `grim` and `dbus-daemon`:
//! `cargo test -p platform-linux -- --ignored`
#![cfg(target_os = "linux")]

mod common;

use std::collections::HashMap;
use std::io::{Read, Write};
use std::os::unix::net::UnixListener;
use std::path::Path;
use std::process::{Child, Command, Stdio};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

use common::{RED, Sway};
use dbus::arg::{PropMap, Variant};
use dbus::channel::Channel;
use dbus::{Message, MessageType};
use engine::Fit;
use engine::pause::Area;
use engine::watch::Event;
use platform_linux::watcher::Watcher;
use platform_linux::wayland::{Picture, Wayland};
use wayland_client::protocol::{wl_buffer, wl_compositor, wl_output, wl_registry, wl_surface};
use wayland_client::{Connection, Dispatch, EventQueue, Proxy, QueueHandle, delegate_noop};
use wayland_protocols::ext::session_lock::v1::client::{
    ext_session_lock_manager_v1::ExtSessionLockManagerV1,
    ext_session_lock_surface_v1::{self, ExtSessionLockSurfaceV1},
    ext_session_lock_v1::{self, ExtSessionLockV1},
};
use wayland_protocols::wp::single_pixel_buffer::v1::client::wp_single_pixel_buffer_manager_v1::WpSinglePixelBufferManagerV1;
use wayland_protocols::wp::viewporter::client::{
    wp_viewport::WpViewport, wp_viewporter::WpViewporter,
};
use wayland_protocols::xdg::shell::client::{
    xdg_surface::{self, XdgSurface},
    xdg_toplevel::{self, XdgToplevel},
    xdg_wm_base::{self, XdgWmBase},
};
use wayland_protocols_wlr::layer_shell::v1::client::{
    zwlr_layer_shell_v1::{Layer, ZwlrLayerShellV1},
    zwlr_layer_surface_v1::{self, Anchor, ZwlrLayerSurfaceV1},
};

/// Another program: windows, a bar and a lock screen.
struct Others {
    queue: EventQueue<Desk>,
    desk: Desk,
}

/// One surface in plain green that takes whatever size it is given.
struct Plain {
    surface: wl_surface::WlSurface,
    port: WpViewport,
    size: (i32, i32),
}

#[derive(Default)]
struct Desk {
    compositor: Option<wl_compositor::WlCompositor>,
    colours: Option<WpSinglePixelBufferManagerV1>,
    ports: Option<WpViewporter>,
    shell: Option<XdgWmBase>,
    layers: Option<ZwlrLayerShellV1>,
    locks: Option<ExtSessionLockManagerV1>,
    outputs: Vec<wl_output::WlOutput>,
    plains: Vec<Plain>,
    locked: bool,
}

impl Others {
    fn new() -> Others {
        let connection = Connection::connect_to_env().unwrap();
        let mut queue = connection.new_event_queue();
        let mut desk = Desk::default();
        connection.display().get_registry(&queue.handle(), ());
        queue.roundtrip(&mut desk).unwrap();
        Others { queue, desk }
    }

    fn turn(&mut self) {
        self.queue.roundtrip(&mut self.desk).unwrap();
    }

    fn plain(&mut self) -> (wl_surface::WlSurface, usize) {
        let q = self.queue.handle();
        let d = &mut self.desk;
        let surface = d.compositor.as_ref().unwrap().create_surface(&q, ());
        let port = d.ports.as_ref().unwrap().get_viewport(&surface, &q, ());
        d.plains.push(Plain {
            surface: surface.clone(),
            port,
            size: (200, 150),
        });
        (surface, d.plains.len() - 1)
    }

    fn window(&mut self, app: &str) -> Window {
        let (surface, n) = self.plain();
        let q = self.queue.handle();
        let shell = self.desk.shell.as_ref().unwrap();
        let xdg = shell.get_xdg_surface(&surface, &q, n);
        let top = xdg.get_toplevel(&q, n);
        top.set_app_id(app.into());
        top.set_title("a title".into());
        surface.commit();
        self.turn();
        self.turn();
        Window { top, xdg, surface }
    }

    fn bar(&mut self, height: i32) -> (ZwlrLayerSurfaceV1, wl_surface::WlSurface) {
        let (surface, n) = self.plain();
        let q = self.queue.handle();
        let layers = self.desk.layers.as_ref().unwrap();
        let output = Some(&self.desk.outputs[0]);
        let name = "bar".into();
        let bar = layers.get_layer_surface(&surface, output, Layer::Top, name, &q, n);
        bar.set_anchor(Anchor::Top | Anchor::Left | Anchor::Right);
        bar.set_size(0, height as u32);
        bar.set_exclusive_zone(height);
        surface.commit();
        self.turn();
        self.turn();
        (bar, surface)
    }

    fn lock(&mut self) -> ExtSessionLockV1 {
        let q = self.queue.handle();
        let lock = self.desk.locks.as_ref().unwrap().lock(&q, ());
        for output in self.desk.outputs.clone() {
            let (surface, n) = self.plain();
            lock.get_lock_surface(&surface, &output, &q, n);
        }
        let start = Instant::now();
        while !self.desk.locked {
            self.turn();
            assert!(start.elapsed() < Duration::from_secs(5), "not locked");
        }
        lock
    }
}

struct Window {
    top: XdgToplevel,
    xdg: XdgSurface,
    surface: wl_surface::WlSurface,
}

impl Drop for Window {
    fn drop(&mut self) {
        self.top.destroy();
        self.xdg.destroy();
        self.surface.destroy();
    }
}

impl Desk {
    fn sized(&mut self, n: usize, width: i32, height: i32) {
        if width > 0 && height > 0 {
            self.plains[n].size = (width, height);
        }
    }

    fn paint(&self, n: usize, q: &QueueHandle<Desk>) {
        let p = &self.plains[n];
        let colours = self.colours.as_ref().unwrap();
        let buffer = colours.create_u32_rgba_buffer(0, u32::MAX, 0, u32::MAX, q, ());
        p.port.set_destination(p.size.0, p.size.1);
        p.surface.attach(Some(&buffer), 0, 0);
        p.surface.damage_buffer(0, 0, 1, 1);
        p.surface.commit();
    }
}

impl Dispatch<wl_registry::WlRegistry, ()> for Desk {
    fn event(
        d: &mut Self,
        r: &wl_registry::WlRegistry,
        event: wl_registry::Event,
        _: &(),
        _: &Connection,
        q: &QueueHandle<Self>,
    ) {
        let wl_registry::Event::Global {
            name, interface, ..
        } = event
        else {
            return;
        };
        match interface.as_str() {
            "wl_compositor" => d.compositor = Some(r.bind(name, 4, q, ())),
            "wp_single_pixel_buffer_manager_v1" => d.colours = Some(r.bind(name, 1, q, ())),
            "wp_viewporter" => d.ports = Some(r.bind(name, 1, q, ())),
            "xdg_wm_base" => d.shell = Some(r.bind(name, 1, q, ())),
            "zwlr_layer_shell_v1" => d.layers = Some(r.bind(name, 1, q, ())),
            "ext_session_lock_manager_v1" => d.locks = Some(r.bind(name, 1, q, ())),
            "wl_output" => d.outputs.push(r.bind(name, 1, q, ())),
            _ => {}
        }
    }
}

/// An object whose configure event is answered with a picture.
macro_rules! sized {
    ($kind:ty, $event:pat => ($serial:expr, $width:expr, $height:expr)) => {
        impl Dispatch<$kind, usize> for Desk {
            fn event(
                d: &mut Self,
                o: &$kind,
                event: <$kind as Proxy>::Event,
                n: &usize,
                _: &Connection,
                q: &QueueHandle<Self>,
            ) {
                #[allow(irrefutable_let_patterns)]
                if let $event = event {
                    d.sized(*n, $width as i32, $height as i32);
                    o.ack_configure($serial);
                    d.paint(*n, q);
                }
            }
        }
    };
}

sized!(XdgSurface, xdg_surface::Event::Configure { serial } => (serial, 0, 0));
sized!(ZwlrLayerSurfaceV1,
    zwlr_layer_surface_v1::Event::Configure { serial, width, height } => (serial, width, height));
sized!(ExtSessionLockSurfaceV1,
    ext_session_lock_surface_v1::Event::Configure { serial, width, height }
    => (serial, width, height));

impl Dispatch<XdgToplevel, usize> for Desk {
    fn event(
        d: &mut Self,
        _: &XdgToplevel,
        event: xdg_toplevel::Event,
        n: &usize,
        _: &Connection,
        _: &QueueHandle<Self>,
    ) {
        if let xdg_toplevel::Event::Configure { width, height, .. } = event {
            d.sized(*n, width, height);
        }
    }
}

impl Dispatch<XdgWmBase, ()> for Desk {
    fn event(
        _: &mut Self,
        shell: &XdgWmBase,
        event: xdg_wm_base::Event,
        _: &(),
        _: &Connection,
        _: &QueueHandle<Self>,
    ) {
        if let xdg_wm_base::Event::Ping { serial } = event {
            shell.pong(serial);
        }
    }
}

impl Dispatch<ExtSessionLockV1, ()> for Desk {
    fn event(
        d: &mut Self,
        _: &ExtSessionLockV1,
        event: ext_session_lock_v1::Event,
        _: &(),
        _: &Connection,
        _: &QueueHandle<Self>,
    ) {
        d.locked = matches!(event, ext_session_lock_v1::Event::Locked);
    }
}

delegate_noop!(Desk: ignore wl_buffer::WlBuffer);
delegate_noop!(Desk: ignore wl_compositor::WlCompositor);
delegate_noop!(Desk: ignore wl_output::WlOutput);
delegate_noop!(Desk: ignore wl_surface::WlSurface);
delegate_noop!(Desk: ignore WpSinglePixelBufferManagerV1);
delegate_noop!(Desk: ignore WpViewport);
delegate_noop!(Desk: ignore WpViewporter);
delegate_noop!(Desk: ignore ZwlrLayerShellV1);
delegate_noop!(Desk: ignore ExtSessionLockManagerV1);

/// The answers of the login service, the battery service and the portal.
#[derive(Clone, Copy)]
struct Computer {
    locked: bool,
    active: bool,
    battery: bool,
    dark: u32,
    animations: bool,
}

/// D-Bus with pretend services, for both buses.
struct Bus {
    daemon: Child,
    computer: Arc<Mutex<Computer>>,
    address: String,
    services: Channel,
}

impl Bus {
    fn start(folder: &Path, computer: Computer) -> Bus {
        let config = folder.join("bus.conf");
        let socket = folder.join("bus");
        let text = format!(
            r#"<!DOCTYPE busconfig PUBLIC "-//freedesktop//DTD D-Bus Bus Configuration 1.0//EN"
            "http://www.freedesktop.org/standards/dbus/1.0/busconfig.dtd"><busconfig>
            <type>session</type><listen>unix:path={}</listen><policy context="default">
            <allow send_destination="*" eavesdrop="true"/><allow eavesdrop="true"/>
            <allow own="*"/></policy></busconfig>"#,
            socket.display()
        );
        std::fs::write(&config, text).unwrap();
        let daemon = Command::new("dbus-daemon")
            .arg(format!("--config-file={}", config.display()))
            .arg("--nofork")
            .stderr(Stdio::null())
            .spawn()
            .expect("dbus-daemon is not installed");
        let start = Instant::now();
        while !socket.exists() {
            assert!(start.elapsed() < Duration::from_secs(5), "no bus");
            std::thread::sleep(Duration::from_millis(10));
        }
        let address = format!("unix:path={}", socket.display());
        let services = Bus::join(&address);
        let bus = Bus {
            daemon,
            computer: Arc::new(Mutex::new(computer)),
            address,
            services,
        };
        for name in ["login1", "portal.Desktop", "UPower"] {
            bus.call("RequestName", &format!("org.freedesktop.{name}"));
        }
        bus
    }

    /// Takes a name or gives it up.
    fn call(&self, what: &str, name: &str) {
        const DBUS: &str = "org.freedesktop.DBus";
        let mut m = Message::call_with_args(DBUS, "/", DBUS, what, (name,));
        if what == "RequestName" {
            m = m.append1(0u32);
        }
        let patience = Duration::from_secs(5);
        self.services
            .send_with_reply_and_block(m, patience)
            .unwrap();
    }

    fn join(address: &str) -> Channel {
        let mut channel = Channel::open_private(address).unwrap();
        channel.register().unwrap();
        channel
    }

    fn set(&self, change: impl FnOnce(&mut Computer)) {
        change(&mut self.computer.lock().unwrap());
    }

    fn signal(&self, interface: &str, member: &str, fill: impl FnOnce(Message) -> Message) {
        let m = Message::new_signal("/some/path", interface, member).unwrap();
        self.services.send(fill(m)).unwrap();
        self.services.flush();
    }

    fn changed(&self, interface: &str) {
        const PROPERTIES: &str = "org.freedesktop.DBus.Properties";
        self.signal(PROPERTIES, "PropertiesChanged", |m| {
            m.append3(interface, PropMap::new(), Vec::<String>::new())
        });
    }

    /// Answers what has been asked.
    fn turn(&self) {
        let c = *self.computer.lock().unwrap();
        let _ = self.services.read_write(Some(Duration::ZERO));
        while let Some(m) = self.services.pop_message() {
            if m.msg_type() != MessageType::MethodCall {
                continue;
            }
            let flag = |v: bool| Variant(Box::new(v) as Box<dyn dbus::arg::RefArg>);
            let answer = match (m.member().as_deref(), m.get2::<&str, &str>()) {
                (Some("GetAll"), _) => {
                    let mut all = PropMap::new();
                    all.insert("LockedHint".into(), flag(c.locked));
                    all.insert("Active".into(), flag(c.active));
                    m.method_return().append1(all)
                }
                (Some("Get"), (_, Some("OnBattery"))) => {
                    m.method_return().append1(Variant(c.battery))
                }
                (Some("Get"), (_, Some("OnExternalPower"))) => {
                    m.method_return().append1(Variant(!c.battery))
                }
                (Some("ReadAll"), _) => {
                    let mut look = PropMap::new();
                    look.insert("color-scheme".into(), Variant(Box::new(c.dark)));
                    let mut gnome = PropMap::new();
                    gnome.insert("enable-animations".into(), flag(c.animations));
                    let all = HashMap::from([
                        ("org.freedesktop.appearance", look),
                        ("org.gnome.desktop.interface", gnome),
                    ]);
                    m.method_return().append1(all)
                }
                other => panic!("asked for {other:?}"),
            };
            self.services.send(answer).unwrap();
        }
        self.services.flush();
    }
}

impl Drop for Bus {
    fn drop(&mut self) {
        let _ = self.daemon.kill();
        let _ = self.daemon.wait();
    }
}

fn area(left: i32, top: i32, right: i32, bottom: i32) -> Area {
    Area {
        left,
        top,
        right,
        bottom,
    }
}

const FIRST: Area = Area {
    left: 0,
    top: 0,
    right: 800,
    bottom: 600,
};

/// Everything together, as in the program.
struct All {
    w: Wayland,
    watcher: Watcher,
    others: Others,
    bus: Bus,
    playing: bool,
    red: Picture,
    display: String,
    news: Vec<Event>,
}

impl All {
    fn turn(&mut self) {
        self.others.turn();
        self.bus.turn();
        if self.playing {
            self.w.show(&self.display, self.red.clone()).unwrap();
        }
        self.w.read().unwrap();
        self.news.extend(self.watcher.read(&mut self.w).unwrap());
        std::thread::sleep(Duration::from_millis(10));
    }

    fn run(&mut self, time: Duration) {
        let start = Instant::now();
        while start.elapsed() < time {
            self.turn();
        }
    }

    #[track_caller]
    fn until(&mut self, what: &str, done: impl Fn(&All) -> bool) {
        let start = Instant::now();
        while !done(self) {
            self.turn();
            let late = start.elapsed() > Duration::from_secs(6);
            assert!(!late, "{what}: {:#?}", self.watcher.seen());
        }
    }

    fn areas(&self) -> Vec<Area> {
        let windows = &self.watcher.seen().windows;
        windows.iter().map(|w| w.area).collect()
    }

    /// Whether windows leave nothing of the first display's work area.
    fn covered(&self) -> bool {
        use engine::pause::{Computer, Decision, Reason, decide};
        let work = self.watcher.work_area(FIRST);
        let windows = &self.watcher.seen().windows;
        let settings = engine::Settings {
            pause_full_screen: true,
            ..engine::Settings::default()
        };
        let decision = decide(work, windows, &Computer::default(), &settings, false);
        matches!(
            decision,
            Decision::Pause {
                reason: Reason::Covered,
                ..
            }
        )
    }
}

/// One test, because the addresses of desktop and buses are environment
/// variables and those belong to the whole program.
#[test]
#[ignore = "needs sway, grim and dbus-daemon"]
fn watching_a_real_desktop() {
    let sway = Sway::start();
    let computer = Computer {
        locked: false,
        active: true,
        battery: false,
        dark: 1,
        animations: true,
    };
    let bus = Bus::start(sway.path(), computer);
    let files = std::fs::read_dir(sway.path()).unwrap();
    let mut names = files.map(|f| f.unwrap().path());
    let socket = names.find(|p| p.to_string_lossy().contains("sway-ipc"));
    // SAFETY: the only test in this program, before it starts any thread.
    unsafe {
        std::env::set_var("XDG_RUNTIME_DIR", sway.path());
        std::env::set_var("WAYLAND_DISPLAY", "wayland-1");
        std::env::set_var("SWAYSOCK", socket.unwrap());
        std::env::set_var("DBUS_SYSTEM_BUS_ADDRESS", &bus.address);
        std::env::set_var("DBUS_SESSION_BUS_ADDRESS", &bus.address);
        std::env::remove_var("HYPRLAND_INSTANCE_SIGNATURE");
    }
    let w = Wayland::connect().unwrap();
    let display = w.displays().into_iter().find(|d| d.area == FIRST).unwrap();
    let red = Picture {
        buffer: w.colour(RED).unwrap(),
        size: (1, 1),
        fit: Fit::Fill,
        span: None,
    };
    let mut a = All {
        watcher: Watcher::start(vec![]),
        others: Others::new(),
        w,
        bus,
        playing: true,
        red,
        display: display.id,
        news: Vec::new(),
    };
    sway.tell("focus output HEADLESS-1");
    the_computer(&mut a);
    windows_and_bars(&sway, &mut a);
    nobody_sees_it(&sway, &mut a);
    // Not part of Sway, but of the same variables.
    let All { bus, .. } = a;
    a_battery_without_its_service(bus);
    hyprland(sway.path());
}

fn the_computer(a: &mut All) {
    a.until("dark mode", |a| a.watcher.seen().dark);
    assert!(a.news.contains(&Event::LookChanged));
    assert!(!a.watcher.seen().reduced_motion);
    // As the settings window asks, once.
    let once = std::thread::spawn(platform_linux::bus::is_dark);
    a.until("an answer", |_| once.is_finished());
    assert!(once.join().unwrap());
    assert_eq!(a.watcher.computer(), engine::pause::Computer::default());
    a.bus.set(|c| c.battery = true);
    a.bus.changed("org.freedesktop.UPower");
    a.until("on battery", |a| a.watcher.computer().on_battery);
    a.bus.set(|c| c.locked = true);
    a.bus.changed("org.freedesktop.login1.Session");
    a.until("locked", |a| a.watcher.computer().locked);
    a.bus.set(|c| (c.locked, c.active) = (false, false));
    a.bus.changed("org.freedesktop.login1.Session");
    a.run(Duration::from_millis(300));
    assert!(a.watcher.computer().locked, "another session is in front");
    a.bus.set(|c| c.active = true);
    a.bus.changed("org.freedesktop.login1.Session");
    a.until("unlocked", |a| !a.watcher.computer().locked);
    const MANAGER: &str = "org.freedesktop.login1.Manager";
    a.bus
        .signal(MANAGER, "PrepareForSleep", |m| m.append1(true));
    a.until("asleep", |a| a.watcher.computer().screen_off);
    a.bus.set(|c| c.battery = false);
    a.bus
        .signal(MANAGER, "PrepareForSleep", |m| m.append1(false));
    a.until("awake", |a| !a.watcher.computer().screen_off);
    a.until("on mains", |a| !a.watcher.computer().on_battery);
    a.bus.set(|c| c.animations = false);
    const SETTINGS: &str = "org.freedesktop.portal.Settings";
    a.bus.signal(SETTINGS, "SettingChanged", |m| {
        let (space, key) = ("org.gnome.desktop.interface", "enable-animations");
        m.append3(space, key, Variant(false))
    });
    a.until("reduced motion", |a| a.watcher.seen().reduced_motion);
}

fn windows_and_bars(sway: &Sway, a: &mut All) {
    a.run(Duration::from_millis(400));
    assert_eq!(a.areas(), []);
    a.news.clear();
    // Sway gives windows a title and a border by default.
    let one = a.others.window("one");
    a.until("one window covers", |a| a.areas() == [FIRST] && a.covered());
    assert_eq!(a.watcher.seen().windows[0].program, "one");
    assert!(a.news.contains(&Event::WindowsChanged));
    let two = a.others.window("two");
    a.until("two windows cover", |a| a.areas().len() == 2 && a.covered());
    for layout in ["tabbed", "stacking", "splitv", "toggle split"] {
        sway.tell(&format!("layout {layout}"));
        a.run(Duration::from_millis(500));
        assert!(a.covered(), "{layout}: {:?}", a.areas());
    }

    let bar = a.others.bar(30);
    let work = area(0, 30, 800, 600);
    a.until("a bar", |a| {
        a.watcher.work_area(FIRST) == work && a.covered()
    });
    assert!(a.news.contains(&Event::DisplaysChanged));
    for gaps in ["outer", "inner"] {
        // Sway says nothing about gaps, so they count from the next event on.
        sway.tell(&format!("gaps {gaps} current set 10; mark --toggle a"));
        a.until("gaps", |a| !a.covered());
        sway.tell(&format!("gaps {gaps} current set 0; mark --toggle a"));
        a.until("no gaps", All::covered);
    }
    bar.0.destroy();
    bar.1.destroy();
    a.until("no bar", |a| {
        a.watcher.work_area(FIRST) == FIRST && a.covered()
    });

    drop(two);
    a.until("the other is gone", |a| a.areas() == [FIRST]);
    sway.tell("fullscreen enable");
    a.run(Duration::from_millis(400));
    assert_eq!(a.areas(), [FIRST]);
    sway.tell("fullscreen disable, floating enable, resize set 300 200, move position 50 60");
    a.until("a floating window", |a| {
        let list = a.areas();
        !a.covered() && list.len() == 1 && list[0].right - list[0].left < 400
    });
    let before = a.areas();
    // Nothing is said about this.
    sway.tell("move position 150 160");
    a.until("it moved", |a| a.areas() != before);
    sway.tell("workspace 7");
    a.until("an empty workspace", |a| a.areas().is_empty());
    sway.tell("workspace back_and_forth");
    a.until("and back", |a| a.areas().len() == 1);
    drop(one);
    a.until("nothing", |a| a.areas().is_empty());
    // An unmoving desktop is left alone.
    a.playing = false;
    a.run(Duration::from_millis(1500));
    assert_eq!(a.watcher.wait(&a.w), None);
    a.playing = true;
}

fn nobody_sees_it(sway: &Sway, a: &mut All) {
    a.run(Duration::from_millis(2500));
    assert!(!a.watcher.is_unseen(FIRST));
    let lock = a.others.lock();
    a.until("behind the lock screen", |a| a.watcher.is_unseen(FIRST));
    assert!(a.covered());
    // As the program does: the memory is freed, and the end is still seen.
    a.playing = false;
    a.w.rest(&a.display.clone()).unwrap();
    a.run(Duration::from_millis(1500));
    assert!(a.watcher.is_unseen(FIRST));
    lock.unlock_and_destroy();
    a.others.desk.locked = false;
    a.until("unlocked", |a| !a.watcher.is_unseen(FIRST));
    assert!(!a.covered());
    a.playing = true;
    a.turn();
    a.w.settle().unwrap();
    sway.until("HEADLESS-1", (400, 300), RED, None);

    sway.tell("output HEADLESS-1 power off");
    a.until("one screen off", All::covered);
    assert!(!a.watcher.computer().screen_off);
    sway.tell("output HEADLESS-2 power off");
    a.until("both off", |a| a.watcher.computer().screen_off);
    sway.tell("output * power on");
    a.until("on again", |a| {
        !a.watcher.computer().screen_off && !a.covered() && !a.watcher.is_unseen(FIRST)
    });
}

fn a_battery_without_its_service(bus: Bus) {
    bus.call("ReleaseName", "org.freedesktop.UPower");
    bus.set(|c| (c.battery, c.dark) = (true, 2));
    let mut w = Wayland::connect().unwrap();
    let mut watcher = Watcher::start(vec![]);
    let start = Instant::now();
    while !watcher.computer().on_battery {
        bus.turn();
        w.read().unwrap();
        watcher.read(&mut w).unwrap();
        assert!(start.elapsed() < Duration::from_secs(5), "no battery");
        std::thread::sleep(Duration::from_millis(5));
    }
    assert!(!watcher.seen().dark);
    // The bus ends; the wallpaper does not.
    drop(bus);
    for _ in 0..20 {
        watcher.read(&mut w).unwrap();
        std::thread::sleep(Duration::from_millis(5));
    }
    assert_eq!(watcher.fds().len(), 1, "only the desktop is left");
}

/// Answers like Hyprland's, without Hyprland.
fn hyprland(folder: &Path) {
    let sockets = folder.join("hypr/test");
    std::fs::create_dir_all(&sockets).unwrap();
    let asked = UnixListener::bind(sockets.join(".socket.sock")).unwrap();
    let events = UnixListener::bind(sockets.join(".socket2.sock")).unwrap();
    // SAFETY: no other thread of this program is running.
    unsafe {
        std::env::set_var("HYPRLAND_INSTANCE_SIGNATURE", "test");
        std::env::set_var("XDG_CURRENT_DESKTOP", "Hyprland");
    }
    let answer = Arc::new(Mutex::new(String::from("[]")));
    let clients = answer.clone();
    std::thread::spawn(move || {
        for stream in asked.incoming() {
            let mut stream = stream.unwrap();
            let mut question = [0; 100];
            let n = stream.read(&mut question).unwrap();
            let text = match &question[..n] {
                b"j/monitors" => r#"[{"id":0,"name":"DP-1","width":800,"height":600,"x":0,"y":0,
                    "activeWorkspace":{"id":1,"name":"1"},"specialWorkspace":{"id":0,"name":""},
                    "reserved":[0,20,0,0],"scale":1.00,"transform":0,"dpmsStatus":true,
                    "disabled":false}]"#
                    .to_string(),
                b"j/clients" => clients.lock().unwrap().clone(),
                b"j/getoption general:border_size" => {
                    r#"{"option": "general:border_size", "int": 2, "set": true}"#.to_string()
                }
                other => panic!("asked for {:?}", String::from_utf8_lossy(other)),
            };
            stream.write_all(text.as_bytes()).unwrap();
        }
    });
    let mut w = Wayland::connect().unwrap();
    let mut watcher = Watcher::start(vec![]);
    let (mut events, _) = events.accept().unwrap();
    let mut run = |watcher: &mut Watcher| {
        for _ in 0..60 {
            w.read().unwrap();
            watcher.read(&mut w).unwrap();
            std::thread::sleep(Duration::from_millis(10));
        }
    };
    run(&mut watcher);
    assert_eq!(watcher.work_area(FIRST), area(0, 20, 800, 600));
    let client = r#"[{"mapped":true,"hidden":false,"at":[2,22],"size":[796,576],
        "workspace":{"id":1,"name":"1"},"floating":false,"class":"kitty","pid":1,
        "fullscreen":0,"title":"x"}]"#;
    *answer.lock().unwrap() = client.into();
    events.write_all(b"openwindow>>1,1,kitty,x\n").unwrap();
    run(&mut watcher);
    let windows = watcher.seen().windows.clone();
    assert_eq!(windows[0].area, area(0, 20, 800, 600));
    assert_eq!(windows[0].program, "kitty");
    // An answer that breaks off changes nothing.
    *answer.lock().unwrap() = client[..90].into();
    events.write_all(b"windowtitle>>1\n").unwrap();
    run(&mut watcher);
    assert_eq!(watcher.seen().windows, windows);
}
