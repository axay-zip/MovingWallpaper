//! Videos and GIFs under a real Sway without a screen. Needs `sway`, `grim`
//! and GStreamer's encoders: `cargo test -p platform-linux -- --ignored`
#![cfg(target_os = "linux")]

mod common;

use std::path::{Path, PathBuf};
use std::time::{Duration, Instant};

use common::{BLUE, GREEN, RED, Sway, near};
use engine::Fit;
use engine::pause::Area;
use gstreamer::prelude::*;
use platform_linux::gif::Gif;
use platform_linux::video::{Video, VideoOptions};
use platform_linux::waker::Waker;
use platform_linux::wayland::Wayland;
use platform_linux::{Targets, VideoEvent};
use rustix::event::{PollFd, PollFlags, Timespec, poll};

const FIRST: &str = "HEADLESS-1";
const SECOND: &str = "HEADLESS-2";
const MIDDLE: (usize, usize) = (300, 200);
/// 100-nanosecond units.
const SECOND_LONG: i64 = 10_000_000;

const PLAIN: VideoOptions = VideoOptions {
    speed: 1.0,
    fit: Fit::Fill,
    volume: 0.0,
    max_fps: None,
};

/// Makes a file with GStreamer.
fn make(description: &str, file: &Path) {
    let text = description.replace("FILE", &format!("\"{}\"", file.display()));
    let pipeline = gstreamer::parse::launch(&text).unwrap();
    pipeline.set_state(gstreamer::State::Playing).unwrap();
    let bus = pipeline.bus().unwrap();
    let kinds = [gstreamer::MessageType::Eos, gstreamer::MessageType::Error];
    let end = bus.timed_pop_filtered(gstreamer::ClockTime::from_seconds(20), &kinds);
    pipeline.set_state(gstreamer::State::Null).unwrap();
    let end = end.expect("took too long");
    assert_eq!(end.type_(), gstreamer::MessageType::Eos, "{end:?}");
}

/// A second of red, then a second of green, 30 pictures each.
fn red_then_green(encoder: &str) -> String {
    let part = |colour: &str| {
        format!(
            "videotestsrc num-buffers=30 pattern=solid-color foreground-color={colour} \
             ! video/x-raw,format=I420,width=640,height=480,framerate=30/1 ! c. "
        )
    };
    let parts = part("0xffc80000") + &part("0xff00c800");
    format!("concat name=c ! {encoder} ! filesink location=FILE {parts}")
}

fn write_gif(file: &Path, size: (u16, u16), frames: &[&dyn Fn(u16) -> u8]) {
    let palette = [200, 0, 0, 0, 200, 0];
    let mut out = std::fs::File::create(file).unwrap();
    let mut encoder = gif::Encoder::new(&mut out, size.0, size.1, &palette).unwrap();
    for colour_at in frames {
        let row: Vec<u8> = (0..size.0).map(colour_at).collect();
        let frame = gif::Frame {
            width: size.0,
            height: size.1,
            // Half a second.
            delay: 50,
            buffer: row.repeat(size.1.into()).into(),
            ..Default::default()
        };
        encoder.write_frame(&frame).unwrap();
    }
}

/// Waits for news like the program does, at most this long.
fn wait(w: &Wayland, waker: &Waker, time: Duration) {
    let time = Timespec {
        tv_sec: time.as_secs() as i64,
        tv_nsec: time.subsec_nanos().into(),
    };
    let mut fds = [
        PollFd::from_borrowed_fd(w.fd(), PollFlags::IN),
        PollFd::from_borrowed_fd(waker.fd(), PollFlags::IN),
    ];
    poll(&mut fds, Some(&time)).unwrap();
    if fds[1].revents().contains(PollFlags::IN) {
        waker.clear();
    }
}

/// One video and what is needed to keep it going.
struct Show<'a> {
    w: &'a mut Wayland,
    waker: Waker,
    video: Video,
    news: Vec<VideoEvent>,
}

impl Show<'_> {
    fn start<'a>(
        w: &'a mut Wayland,
        file: &Path,
        on: &Targets,
        o: VideoOptions,
        at: i64,
    ) -> Show<'a> {
        let waker = Waker::new().unwrap();
        let video = Video::start(file, on.clone(), o, at, waker.clone()).unwrap();
        Show {
            w,
            waker,
            video,
            news: Vec::new(),
        }
    }

    fn step(&mut self) {
        wait(self.w, &self.waker, Duration::from_millis(20));
        self.w.read().unwrap();
        self.news.extend(self.video.look(self.w).unwrap());
    }

    /// Goes on until there is news.
    fn until_news(&mut self) -> VideoEvent {
        let start = Instant::now();
        while self.news.is_empty() {
            self.step();
            assert!(start.elapsed() < Duration::from_secs(5), "nothing happens");
        }
        self.news.remove(0)
    }

    /// The positions of the pictures shown in this time.
    fn run(&mut self, time: Duration) -> Vec<i64> {
        let (start, mut seen) = (Instant::now(), vec![self.video.position()]);
        while start.elapsed() < time {
            self.step();
            if *seen.last().unwrap() != self.video.position() {
                seen.push(self.video.position());
            }
        }
        assert_eq!(self.news, []);
        seen.remove(0);
        seen
    }

    fn colour(&mut self, sway: &Sway, output: &str, want: [u8; 3]) {
        // A picture takes several steps, so it goes on in between.
        sway.colour(output, MIDDLE, want, || {
            for _ in 0..3 {
                self.step();
            }
        });
    }
}

/// How often it went back to the start.
fn rounds(seen: &[i64]) -> usize {
    seen.windows(2).filter(|p| p[1] < p[0]).count()
}

/// One test, because the address of the desktop is an environment variable
/// and those belong to the whole program.
#[test]
#[ignore = "needs sway, grim and GStreamer's encoders"]
fn videos_and_gifs_on_a_real_desktop() {
    gstreamer::init().unwrap();
    let folder = tempfile::tempdir().unwrap();
    let file = |name: &str| -> PathBuf { folder.path().join(name) };
    let sway = Sway::start();
    // SAFETY: the only test in this program. GStreamer has started, but none
    // of its threads run yet.
    unsafe {
        std::env::set_var("XDG_RUNTIME_DIR", sway.path());
        std::env::set_var("WAYLAND_DISPLAY", "wayland-1");
    }
    let mut w = Wayland::connect().unwrap();
    let list = w.displays();
    let id = |left: i32| {
        list.iter()
            .find(|d| d.area.left == left)
            .unwrap()
            .id
            .clone()
    };
    let one = Targets {
        displays: vec![id(0)],
        span: None,
    };
    let both = Targets {
        displays: vec![id(0), id(800)],
        span: None,
    };

    let mp4 = file("two colours #1.mp4");
    make(
        &red_then_green("videoconvert ! openh264enc ! h264parse ! mp4mux"),
        &mp4,
    );
    loops(&sway, &mut w, &mp4, &both);
    holds_and_starts_inside(&sway, &mut w, &mp4, &one);
    speed_and_fewer_frames(&mut w, &mp4, &one);
    moves_to_other_displays(&sway, &mut w, &mp4, &one, &both);

    let webm = file("a.webm");
    make(&red_then_green("vp8enc deadline=1 ! webmmux"), &webm);
    let mut show = Show::start(&mut w, &webm, &one, PLAIN, 0);
    assert_eq!(show.until_news(), VideoEvent::FirstFrame);
    assert!(rounds(&show.run(Duration::from_millis(4500))) >= 2);
    drop(show);

    sound(&mut w, &file("sound.mkv"), &one);
    bad_files(&mut w, &file("bad.mp4"), &file("only sound.mkv"), &one);
    gifs(&sway, &mut w, &file("a.gif"), &both);
}

fn loops(sway: &Sway, w: &mut Wayland, mp4: &Path, both: &Targets) {
    let mut show = Show::start(w, mp4, both, PLAIN, 0);
    assert_eq!(show.until_news(), VideoEvent::FirstFrame);
    for colour in [RED, GREEN, RED, GREEN] {
        show.colour(sway, FIRST, colour);
        show.colour(sway, SECOND, colour);
    }
    let seen = show.run(Duration::from_secs(4));
    // 30 pictures a second, over the seams too.
    assert!((112..=123).contains(&seen.len()), "{}", seen.len());
    assert_eq!(rounds(&seen), 2);
    assert!(!show.video.is_heard());
}

fn holds_and_starts_inside(sway: &Sway, w: &mut Wayland, mp4: &Path, one: &Targets) {
    let start = SECOND_LONG * 12 / 10;
    let mut show = Show::start(w, mp4, one, PLAIN, start);
    show.until_news();
    // The first picture shown is the one asked for.
    let at = show.video.position();
    assert!((at - start).abs() < SECOND_LONG / 10, "{at}");
    show.video.hold();
    show.run(Duration::from_millis(300));
    let held = show.video.position();
    let moved = show.run(Duration::from_millis(1500));
    assert!(moved.is_empty(), "{held} {moved:?}");
    show.colour(sway, FIRST, GREEN);
    show.video.resume();
    let seen = show.run(Duration::from_millis(300));
    assert!(
        seen[0] >= held && seen[0] - held < SECOND_LONG / 5,
        "{seen:?}"
    );
    drop(show);

    // Past the end, it starts at the beginning. Held before it is open, it
    // still shows a picture.
    let mut show = Show::start(w, mp4, one, PLAIN, SECOND_LONG * 60);
    show.video.hold();
    assert_eq!(show.until_news(), VideoEvent::FirstFrame);
    assert!(show.run(Duration::from_millis(500)).is_empty());
    assert!(show.video.position() < SECOND_LONG / 10);
}

fn speed_and_fewer_frames(w: &mut Wayland, mp4: &Path, one: &Targets) {
    let mut show = Show::start(w, mp4, one, PLAIN, 0);
    show.until_news();
    let slow = VideoOptions {
        max_fps: Some(15.0),
        ..PLAIN
    };
    show.video.set_options(show.w, slow).unwrap();
    show.run(Duration::from_millis(200));
    let seen = show.run(Duration::from_secs(4)).len();
    assert!((55..=63).contains(&seen), "{seen}");
    let fast = VideoOptions {
        speed: 2.0,
        ..PLAIN
    };
    show.video.set_options(show.w, fast).unwrap();
    show.run(Duration::from_millis(300));
    // A round of two seconds now takes one.
    let seen = show.run(Duration::from_secs(4));
    assert!((3..=5).contains(&rounds(&seen)), "{}", rounds(&seen));
}

fn moves_to_other_displays(
    sway: &Sway,
    w: &mut Wayland,
    mp4: &Path,
    one: &Targets,
    both: &Targets,
) {
    let mut show = Show::start(w, mp4, one, PLAIN, 0);
    show.until_news();
    show.video.hold();
    show.run(Duration::from_millis(200));
    show.w.hide(&both.displays[1]).unwrap();
    show.colour(sway, SECOND, BLUE);
    // Held, the new display gets the same picture at once.
    show.video.set_targets(show.w, both.clone()).unwrap();
    show.colour(sway, SECOND, RED);
}

fn sound(w: &mut Wayland, file: &Path, one: &Targets) {
    // Half a second longer than the picture, as many files are.
    let made = "matroskamux name=m ! filesink location=FILE \
                videotestsrc num-buffers=60 ! video/x-raw,width=320,height=240,framerate=30/1 \
                ! vp8enc deadline=1 ! m. \
                audiotestsrc wave=silence samplesperbuffer=480 num-buffers=250 \
                ! audio/x-raw,rate=48000 ! vorbisenc ! m.";
    make(made, file);
    let heard = VideoOptions {
        volume: 0.5,
        ..PLAIN
    };
    let mut show = Show::start(w, file, one, heard, 0);
    assert_eq!(show.until_news(), VideoEvent::FirstFrame);
    assert!(show.video.is_heard());
    let seen = show.run(Duration::from_secs(7));
    // The first round waits for the longer sound; later ones do not.
    assert!(rounds(&seen) >= 3, "{}", rounds(&seen));
    // Turned off and on while it plays.
    let before = show.video.position();
    show.video.set_options(show.w, PLAIN).unwrap();
    let seen = show.run(Duration::from_millis(700));
    assert!(!show.video.is_heard());
    let step = (seen[0] - before).rem_euclid(2 * SECOND_LONG);
    assert!(step < SECOND_LONG / 2, "{before} {seen:?}");
    show.video.set_options(show.w, heard).unwrap();
    assert!(!show.run(Duration::from_secs(1)).is_empty());
    assert!(show.video.is_heard());
}

fn bad_files(w: &mut Wayland, text: &Path, only_sound: &Path, one: &Targets) {
    let why = Video::start(text, one.clone(), PLAIN, 0, Waker::new().unwrap()).err();
    assert_eq!(why.as_deref(), Some("The file is missing"));
    let fails = |w: &mut Wayland, file: &Path, why: &str| {
        let mut show = Show::start(w, file, one, PLAIN, 0);
        assert_eq!(show.until_news(), VideoEvent::Failed(why.into()));
        assert!(show.run(Duration::from_millis(100)).is_empty());
    };
    std::fs::write(text, "This is not a video. ".repeat(500)).unwrap();
    fails(w, text, "This file is not a video GStreamer can read");
    std::fs::write(text, "").unwrap();
    let mut show = Show::start(w, text, one, PLAIN, 0);
    assert!(matches!(show.until_news(), VideoEvent::Failed(_)));
    drop(show);
    make(
        "audiotestsrc wave=silence num-buffers=50 ! vorbisenc ! matroskamux ! filesink location=FILE",
        only_sound,
    );
    fails(w, only_sound, "This file has no picture");
    let heard = VideoOptions {
        volume: 0.5,
        ..PLAIN
    };
    let mut show = Show::start(w, only_sound, one, heard, 0);
    assert_eq!(
        show.until_news(),
        VideoEvent::Failed("This file has no picture".into())
    );
}

fn gifs(sway: &Sway, w: &mut Wayland, file: &Path, both: &Targets) {
    let (red, green) = (&|_: u16| 0u8, &|_: u16| 1u8);
    write_gif(file, (640, 480), &[red, green]);
    let mut gif = Gif::start(w, file, both.clone(), (Fit::Fill, 1.0), 0).unwrap();
    let play = |gif: &mut Gif, w: &mut Wayland| {
        w.read().unwrap();
        assert_eq!(gif.step(w).unwrap(), None);
    };
    for colour in [RED, GREEN, RED] {
        for display in [FIRST, SECOND] {
            sway.colour(display, MIDDLE, colour, || play(&mut gif, w));
        }
    }
    gif.hold();
    assert_eq!(gif.wait(), None);
    std::thread::sleep(Duration::from_millis(600));
    assert_eq!(gif.step(w).unwrap(), None);
    let got = sway.pixel(FIRST, MIDDLE).unwrap();
    assert!(near(got, RED), "{got:?}");
    gif.resume();
    let next = gif.wait().unwrap();
    assert!(next > Duration::from_millis(450) && next <= Duration::from_millis(500));
    drop(gif);

    // One picture over both: red up to 720 of 1440, so into the second half
    // of the first display and not beyond.
    let halves = &|x: u16| u8::from(x >= 720);
    write_gif(file, (1440, 600), &[halves]);
    let span = Targets {
        displays: both.displays.clone(),
        span: Some(Area {
            left: 0,
            top: 0,
            right: 1440,
            bottom: 600,
        }),
    };
    let _gif = Gif::start(w, file, span, (Fit::Fill, 1.0), 0).unwrap();
    for (display, x, colour) in [
        (FIRST, 0, RED),
        (FIRST, 700, RED),
        (FIRST, 740, GREEN),
        (SECOND, 0, GREEN),
        (SECOND, 639, GREEN),
    ] {
        sway.until(display, (x, 100), colour, Some(w));
    }
}
