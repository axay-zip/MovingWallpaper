//! A real Sway without a screen, for the tests that need a desktop.
// Not every test uses all of it.
#![allow(dead_code)]

use std::os::unix::fs::PermissionsExt;
use std::path::Path;
use std::process::{Child, Command, Stdio};
use std::time::{Duration, Instant};

use platform_linux::wayland::Wayland;

pub const RED: [u8; 3] = [200, 0, 0];
pub const GREEN: [u8; 3] = [0, 200, 0];
pub const BLUE: [u8; 3] = [0, 0, 200];
pub const BLACK: [u8; 3] = [0, 0, 0];

/// Sway with two displays and its own blue background.
pub struct Sway {
    process: Child,
    folder: tempfile::TempDir,
}

impl Sway {
    pub fn start() -> Sway {
        // As private as a real one.
        let mode = std::fs::Permissions::from_mode(0o700);
        let folder = tempfile::Builder::new()
            .permissions(mode)
            .tempdir()
            .unwrap();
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

    pub fn path(&self) -> &Path {
        self.folder.path()
    }

    pub fn tell(&self, command: &str) {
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
    pub fn pixel(&self, output: &str, at: (usize, usize)) -> Option<[u8; 3]> {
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
    pub fn until(&self, output: &str, at: (usize, usize), want: [u8; 3], w: Option<&mut Wayland>) {
        match w {
            Some(w) => self.colour(output, at, want, || w.settle().unwrap()),
            None => self.colour(output, at, want, || {}),
        }
    }

    /// The same, with something to do meanwhile.
    #[track_caller]
    pub fn colour(
        &self,
        output: &str,
        at: (usize, usize),
        want: [u8; 3],
        mut meanwhile: impl FnMut(),
    ) {
        let start = Instant::now();
        loop {
            meanwhile();
            let got = self.pixel(output, at);
            if got.is_some_and(|got| near(got, want)) {
                return;
            }
            let waited = start.elapsed() > Duration::from_secs(5);
            assert!(!waited, "{output} at {at:?}: {got:?}, not {want:?}");
            std::thread::sleep(Duration::from_millis(20));
        }
    }
}

/// Scaling and video coding round; a gap would differ by far more.
pub fn near(got: [u8; 3], want: [u8; 3]) -> bool {
    (0..3).all(|i| got[i].abs_diff(want[i]) <= 8)
}

impl Drop for Sway {
    fn drop(&mut self) {
        let _ = self.process.kill();
        let _ = self.process.wait();
    }
}
