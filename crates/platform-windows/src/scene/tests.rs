use std::sync::{Arc, Mutex};

use super::*;
use crate::render::new_device;
use engine::scene::{CalendarOptions, ClockOptions, HillsOptions};
use windows::Win32::Graphics::Direct3D11::D3D11_CREATE_DEVICE_BGRA_SUPPORT;

#[derive(Default)]
struct State {
    ticks: i64,
    cursor: (i32, i32),
}

/// A pretend computer: time starts at `base` and moves only when told.
#[derive(Clone)]
struct Fake {
    base: LocalTime,
    state: Arc<Mutex<State>>,
}

impl Fake {
    fn at(hour: u8, minute: u8, second: u8, millis: u16) -> Fake {
        Fake {
            base: LocalTime {
                year: 2026,
                month: 12,
                day: 22,
                weekday: 1,
                hour,
                minute,
                second,
                millis,
            },
            state: Arc::new(Mutex::new(State {
                cursor: (960, 540),
                ..State::default()
            })),
        }
    }

    fn go_to(&self, ticks: i64) {
        self.state.lock().unwrap().ticks = ticks;
    }

    fn mouse(&self, x: i32, y: i32) {
        self.state.lock().unwrap().cursor = (x, y);
    }
}

impl World for Fake {
    fn elapsed(&self) -> i64 {
        self.state.lock().unwrap().ticks
    }

    fn local(&self, ahead_ms: u64) -> LocalTime {
        let b = self.base;
        let ms = (u64::from(b.hour) * 3600 + u64::from(b.minute) * 60 + u64::from(b.second)) * 1000
            + u64::from(b.millis)
            + (self.elapsed() / MS) as u64
            + ahead_ms;
        let day = b.day + (ms / 86_400_000) as u8;
        let ms = ms % 86_400_000;
        LocalTime {
            hour: (ms / 3_600_000) as u8,
            minute: (ms / 60_000 % 60) as u8,
            second: (ms / 1000 % 60) as u8,
            millis: (ms % 1000) as u16,
            day,
            ..b
        }
    }

    fn cursor(&self) -> (i32, i32) {
        self.state.lock().unwrap().cursor
    }

    fn time_text(&self, t: &LocalTime, _: Option<bool>, seconds: bool) -> String {
        if seconds {
            format!("{:02}:{:02}:{:02}", t.hour, t.minute, t.second)
        } else {
            format!("{:02}:{:02}", t.hour, t.minute)
        }
    }

    fn date_text(&self, t: &LocalTime) -> String {
        format!("{} December", t.day)
    }

    fn month_title(&self, _: &LocalTime) -> String {
        "December 2026".into()
    }

    fn first_day_of_week(&self) -> u8 {
        0
    }

    fn weekday_labels(&self) -> [String; 7] {
        ["M", "T", "W", "T", "F", "S", "S"].map(String::from)
    }
}

const AREA: Area = Area {
    left: 0,
    top: 0,
    right: 1920,
    bottom: 1080,
};

fn source(scene: Scene, world: Fake, reduced_motion: bool) -> SceneSource<Fake> {
    let device = new_device(D3D11_CREATE_DEVICE_BGRA_SUPPORT).unwrap();
    let setup = SceneSetup {
        scene,
        size: (480, 270),
        area: AREA,
        work: Area {
            bottom: 1032,
            ..AREA
        },
        dark: true,
        reduced_motion,
        bare: false,
    };
    SceneSource::new(&device, setup, world).unwrap()
}

fn clock(seconds: bool) -> Scene {
    Scene::Clock(ClockOptions {
        seconds,
        ..ClockOptions::default()
    })
}

/// Takes the next frame and moves the pretend time to when it is due.
fn take(s: &mut SceneSource<Fake>, world: &Fake) -> (i64, bool) {
    let frame = s.next().unwrap().unwrap();
    world.go_to(frame.time);
    (frame.time, frame.repeat)
}

/// Takes frames until one shows something new.
fn take_new(s: &mut SceneSource<Fake>, world: &Fake) -> i64 {
    let mut last = world.elapsed();
    for _ in 0..200 {
        let (due, repeat) = take(s, world);
        assert!(
            due - last <= 1000 * MS,
            "looks at the clock at least once a second"
        );
        last = due;
        if !repeat {
            return due;
        }
    }
    panic!("nothing new in 200 frames");
}

#[test]
fn clock_frames_once_a_second() {
    let world = Fake::at(10, 0, 0, 250);
    let mut s = source(clock(true), world.clone(), false);
    assert_eq!(take(&mut s, &world), (0, false), "the first frame at once");
    assert_eq!(
        take(&mut s, &world),
        (750 * MS, false),
        "then on the second"
    );
    assert_eq!(take(&mut s, &world), (1750 * MS, false));
    assert_eq!(take(&mut s, &world), (2750 * MS, false));
}

#[test]
fn minute_clock_frames_once_a_minute() {
    let world = Fake::at(10, 0, 0, 250);
    let mut s = source(clock(false), world.clone(), false);
    take(&mut s, &world);
    assert_eq!(take_new(&mut s, &world), 59_750 * MS);
    assert_eq!(take_new(&mut s, &world), 119_750 * MS);
}

#[test]
fn the_time_shown_is_the_time_when_due() {
    let world = Fake::at(10, 0, 59, 500);
    let mut s = source(clock(false), world.clone(), false);
    take(&mut s, &world);
    s.next().unwrap().unwrap();
    assert_eq!(
        s.drawn.as_ref().unwrap().texts[0],
        "10:01",
        "drawn ahead for 10:01"
    );
}

#[test]
fn calendar_redraws_at_midnight() {
    let world = Fake::at(23, 59, 0, 0);
    let mut s = source(
        Scene::Calendar(CalendarOptions::default()),
        world.clone(),
        false,
    );
    take(&mut s, &world);
    assert_eq!(take_new(&mut s, &world), 60_000 * MS);
}

#[test]
fn hills_follow_then_settle_and_repeat() {
    let world = Fake::at(10, 0, 0, 0);
    let hills = Scene::Hills(HillsOptions::default());
    let mut s = source(hills, world.clone(), false);
    take(&mut s, &world);
    world.mouse(1800, 200);
    // While the hills catch up: about 30 frames a second, each new.
    let (first, repeat) = take(&mut s, &world);
    assert!(!repeat);
    let (second, _) = take(&mut s, &world);
    assert_eq!(second - first, MOVING_MS * MS);
    // Once settled, a look four times a second, and nothing new to draw.
    let mut last = second;
    let mut repeats = 0;
    for _ in 0..80 {
        let (due, repeat) = take(&mut s, &world);
        if repeat {
            repeats += 1;
            assert_eq!(due - last, LOOK_MS * MS);
        }
        last = due;
    }
    assert!(repeats > 10, "settled: {repeats} repeats");
}

#[test]
fn reduced_motion_keeps_the_hills_still() {
    let world = Fake::at(10, 0, 0, 0);
    let hills = Scene::Hills(HillsOptions::default());
    let mut s = source(hills, world.clone(), true);
    take(&mut s, &world);
    world.mouse(1800, 200);
    for _ in 0..5 {
        assert!(take(&mut s, &world).1, "nothing new to draw");
    }
}

#[test]
fn picture_is_never_larger_than_4k() {
    assert_eq!(picture_size((7680, 4320)), (3840, 2160));
    assert_eq!(picture_size((1920, 1080)), (1920, 1080));
    assert_eq!(picture_size((2160, 4320)), (1920, 3840));
}

#[test]
fn after_a_long_sleep_the_time_is_right_at_once() {
    let world = Fake::at(10, 0, 0, 0);
    let mut s = source(clock(false), world.clone(), false);
    take(&mut s, &world);
    take(&mut s, &world);
    // The computer sleeps for two hours and a bit.
    let woke = (2 * 3600 + 5 * 60 + 7) * 1000 * MS;
    world.go_to(woke);
    let (due, repeat) = take(&mut s, &world);
    assert!(!repeat && due - woke <= 1000 * MS);
    assert_eq!(s.drawn.as_ref().unwrap().texts[0], "12:05");
}

#[test]
fn seeking_goes_on_from_that_time_with_the_present() {
    let world = Fake::at(10, 0, 0, 0);
    let mut s = source(clock(false), world.clone(), false);
    take(&mut s, &world);
    world.go_to(90_000 * MS);
    s.seek(30_000 * MS).unwrap();
    assert_eq!(s.present(), Some(30_000 * MS));
    let frame = s.next().unwrap().unwrap();
    assert_eq!(
        frame.time,
        30_000 * MS,
        "at once, and not before the time asked for"
    );
    assert!(!frame.repeat);
    assert_eq!(s.drawn.as_ref().unwrap().texts[0], "10:01");
}

#[test]
fn a_bare_scene_has_no_time_on_it() {
    let world = Fake::at(10, 0, 0, 0);
    let mut s = source(clock(false), world.clone(), false);
    s.setup.bare = true;
    s.next().unwrap().unwrap();
    assert!(s.drawn.as_ref().unwrap().texts.is_empty());
}
