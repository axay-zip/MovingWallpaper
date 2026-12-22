//! Runs under a real Sway without a screen. Needs `sway` and `grim`:
//! `cargo test -p platform-linux -- --ignored`
#![cfg(target_os = "linux")]

use std::path::Path;
use std::process::{Child, Command, Stdio};
use std::time::{Duration, Instant};

use engine::{Display, Fit};
use platform_linux::wayland::{Picture, Wayland};

const RED: [u8; 3] = [200, 0, 0];
const GREEN: [u8; 3] = [0, 200, 0];
const BLUE: [u8; 3] = [0, 0, 200];
const BLACK: [u8; 3] = [0, 0, 0];

/// Sway with two displays and its own blue background.
struct Sway {
    process: Child,
    folder: tempfile::TempDir,
}

impl Sway {
    fn start() -> Sway {
        let folder = tempfile::tempdir().unwrap();
        let config = folder.path().join("config");
        let text = "output HEADLESS-1 resolution 800x600 position 0 0\n\
                    output HEADLESS-2 resolution 640x480 position 800 0\n\
                    output * bg #0000c8 solid_color\n";
        std::fs::write(&config, text).unwrap();
        let log = std::fs::File::create(folder.path().join("log")).unwrap();
        let process = Command::new("sway")
            .arg("-c")
            .arg(&config)
            .env_remove("WAYLAND_DISPLAY")
            .env_remove("DISPLAY")
            .env("XDG_RUNTIME_DIR", folder.path())
            .env("WLR_BACKENDS", "headless")
            .env("WLR_HEADLESS_OUTPUTS", "2")
            .env("WLR_LIBINPUT_NO_DEVICES", "1")
            .env("WLR_RENDERER", "pixman")
            .stdout(Stdio::null())
            .stderr(log)
            .spawn()
            .expect("sway is not installed");
        let sway = Sway { process, folder };
        // Its own background shows once it is fully up.
        sway.until("HEADLESS-2", (5, 5), BLUE, None);
        sway
    }

    fn path(&self) -> &Path {
        self.folder.path()
    }

    fn tell(&self, command: &str) {
        let files = std::fs::read_dir(self.path()).unwrap();
        let mut names = files.map(|f| f.unwrap().path());
        let socket = names
            .find(|p| p.to_string_lossy().contains("sway-ipc"))
            .unwrap();
        let mut c = Command::new("swaymsg");
        let done = c.arg("-s").arg(socket).arg(command).output().unwrap();
        assert!(done.status.success(), "{command}: {done:?}");
    }

    /// The colour of one pixel of a display, if it can be photographed.
    fn pixel(&self, output: &str, at: (usize, usize)) -> Option<[u8; 3]> {
        let done = Command::new("grim")
            .args(["-t", "ppm", "-o", output, "-"])
            .env("XDG_RUNTIME_DIR", self.path())
            .env("WAYLAND_DISPLAY", "wayland-1")
            .output()
            .expect("grim is not installed");
        let data = done.stdout;
        // "P6", width and height, 255, each on a line, then the pixels.
        let ends: Vec<usize> = (0..data.len().min(40))
            .filter(|i| data[*i] == b'\n')
            .collect();
        let head = std::str::from_utf8(data.get(..*ends.get(2)?)?).ok()?;
        let mut words = head.split_ascii_whitespace().skip(1);
        let (w, h): (usize, usize) = (words.next()?.parse().ok()?, words.next()?.parse().ok()?);
        // Counted from the far corner when it lies outside.
        let (x, y) = (at.0.min(w - 1), at.1.min(h - 1));
        let from = ends[2] + 1 + (y * w + x) * 3;
        data.get(from..from + 3)?.try_into().ok()
    }

    /// Waits up to five seconds for a pixel to get a colour.
    #[track_caller]
    fn until(&self, output: &str, at: (usize, usize), want: [u8; 3], mut w: Option<&mut Wayland>) {
        let start = Instant::now();
        loop {
            if let Some(w) = w.as_deref_mut() {
                w.settle().unwrap();
            }
            let got = self.pixel(output, at);
            // Scaling rounds; a gap would differ by far more.
            let near = |g: [u8; 3]| (0..3).all(|i| g[i].abs_diff(want[i]) <= 8);
            if got.is_some_and(near) {
                return;
            }
            let waited = start.elapsed() > Duration::from_secs(5);
            assert!(!waited, "{output} at {at:?}: {got:?}, not {want:?}");
            std::thread::sleep(Duration::from_millis(50));
        }
    }
}

impl Drop for Sway {
    fn drop(&mut self) {
        let _ = self.process.kill();
        let _ = self.process.wait();
    }
}

/// As large as a real frame: Sway without a graphics card fades the edges of
/// anything it enlarges much.
fn plain(w: &Wayland, [r, g, b]: [u8; 3], size: (u32, u32), fit: Fit) -> Picture {
    let pixels = [b, g, r, 255].repeat((size.0 * size.1) as usize);
    Picture {
        buffer: w.pixels(size, &pixels).unwrap(),
        size,
        fit,
    }
}

fn on(list: &[Display], left: i32) -> &Display {
    list.iter().find(|d| d.area.left == left).unwrap()
}

/// Waits until this many displays are connected.
fn wait_for(w: &mut Wayland, count: usize) -> Vec<Display> {
    let start = Instant::now();
    loop {
        w.settle().unwrap();
        let list = w.displays();
        if list.len() == count {
            return list;
        }
        assert!(start.elapsed() < Duration::from_secs(5), "{list:?}");
        std::thread::sleep(Duration::from_millis(20));
    }
}

/// One test, because the address of the desktop is an environment variable
/// and those belong to the whole program.
#[test]
#[ignore = "needs sway and grim"]
fn wallpapers_on_a_real_desktop() {
    let sway = Sway::start();
    // SAFETY: the only test in this program, before it starts any thread.
    unsafe {
        std::env::set_var("XDG_RUNTIME_DIR", sway.path());
        std::env::set_var("WAYLAND_DISPLAY", "wayland-1");
    }
    let mut w = Wayland::connect().unwrap();
    let list = w.displays();
    assert_eq!(list.len(), 2, "{list:?}");
    let (one, two) = (on(&list, 0).id.clone(), on(&list, 800).id.clone());
    assert_ne!(one, two);
    let (first, second) = ("HEADLESS-1", "HEADLESS-2");
    let far = (9999, 9999);

    // A colour on each display, over the desktop's own background, to the
    // last corner.
    let red = plain(&w, RED, (800, 600), Fit::Fill);
    let green = plain(&w, GREEN, (640, 480), Fit::Stretch);
    assert!(w.show(&one, red.clone()).unwrap());
    assert!(w.show(&two, green.clone()).unwrap());
    for at in [(0, 0), (400, 300), far] {
        sway.until(first, at, RED, Some(&mut w));
        sway.until(second, at, GREEN, Some(&mut w));
    }

    // A square in the middle of black.
    let square = plain(&w, RED, (600, 600), Fit::Contain);
    w.show(&one, square).unwrap();
    for (at, want) in [((5, 300), BLACK), ((400, 300), RED), ((795, 300), BLACK)] {
        sway.until(first, at, want, Some(&mut w));
    }

    // One colour of the desktop's own making.
    let dot = Picture {
        buffer: w.colour(GREEN).unwrap(),
        size: (1, 1),
        fit: Fit::Fill,
    };
    w.show(&one, dot).unwrap();
    sway.until(first, (0, 0), GREEN, Some(&mut w));

    // 150%: no gap at the edges, and the size in pixels is still right.
    w.show(&one, red.clone()).unwrap();
    sway.tell("output HEADLESS-1 scale 1.5");
    std::thread::sleep(Duration::from_millis(300));
    for at in [(0, 0), far] {
        sway.until(first, at, RED, Some(&mut w));
    }
    let list = w.displays();
    let d = on(&list, 0);
    let (across, down) = platform_linux::heads::pixels(d);
    assert!((d.scale - 1.5).abs() < 0.01, "{d:?}");
    assert!(
        across.abs_diff(800) <= 1 && down.abs_diff(600) <= 1,
        "{across}x{down}"
    );
    sway.tell("output HEADLESS-1 scale 1");

    // Turned on its side.
    sway.tell("output HEADLESS-1 transform 90");
    std::thread::sleep(Duration::from_millis(300));
    for at in [(0, 0), far] {
        sway.until(first, at, RED, Some(&mut w));
    }
    let list = w.displays();
    assert_eq!(platform_linux::heads::pixels(on(&list, 0)), (600, 800));
    assert_eq!(on(&list, 0).scale, 1.0);
    sway.tell("output HEADLESS-1 transform normal");

    // The desktop's own background is back when ours goes.
    w.hide(&one).unwrap();
    sway.until(first, (400, 300), BLUE, Some(&mut w));
    sway.until(second, (400, 300), GREEN, Some(&mut w));

    // Unplugged while showing, and plugged in again.
    sway.tell("output HEADLESS-2 unplug");
    let left = wait_for(&mut w, 1);
    assert_eq!(left[0].id, one);
    assert!(!w.show(&two, green.clone()).unwrap());
    sway.tell("create_output");
    let back = wait_for(&mut w, 2);
    let new = back.iter().find(|d| d.id != one).unwrap();
    assert!(w.show(&new.id, green).unwrap());
    sway.until("HEADLESS-3", (5, 5), GREEN, Some(&mut w));
}
