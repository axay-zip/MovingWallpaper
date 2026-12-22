//! Scenes under a real Sway without a screen. Needs `sway` and `grim`:
//! `cargo test -p platform-linux -- --ignored`. With `PICTURES` set to a
//! folder, it leaves a picture of each scene there.
#![cfg(target_os = "linux")]

mod common;

use std::time::{Duration, Instant};

use common::{BLUE, GREEN, RED, Sway, near};
use engine::Fit;
use engine::pause::Area;
use engine::scene::show::SceneSetup;
use engine::scene::{Backdrop, CalendarOptions, ClockOptions, Face, PondOptions, Scene};
use platform_linux::Targets;
use platform_linux::scene::{ScenePlayer, pixels};
use platform_linux::wayland::{Picture, Wayland};
use wayland_client::protocol::{wl_registry, wl_seat};
use wayland_client::{Connection, Dispatch, EventQueue, QueueHandle, delegate_noop};
use wayland_protocols_wlr::virtual_pointer::v1::client::{
    zwlr_virtual_pointer_manager_v1::ZwlrVirtualPointerManagerV1,
    zwlr_virtual_pointer_v1::ZwlrVirtualPointerV1,
};

const FIRST: &str = "HEADLESS-1";
const SECOND: &str = "HEADLESS-2";

fn area(right: i32, bottom: i32) -> Area {
    Area {
        left: 0,
        top: 0,
        right,
        bottom,
    }
}

fn setup(scene: Scene, size: (u32, u32)) -> SceneSetup {
    let area = area(size.0 as i32, size.1 as i32);
    SceneSetup {
        scene,
        size,
        area,
        work: area,
        dark: true,
        reduced_motion: false,
        bare: false,
    }
}

/// A clock on one plain colour.
fn clock([r, g, b]: [u8; 3]) -> Scene {
    let color = u32::from_be_bytes([0, r, g, b]);
    Scene::Clock(ClockOptions {
        backdrop: Backdrop::Colour { color },
        seconds: true,
        ..ClockOptions::default()
    })
}

/// Goes on like the program does.
fn run(w: &mut Wayland, scene: &mut ScenePlayer, time: Duration) -> u32 {
    let (start, mut steps) = (Instant::now(), 0);
    while start.elapsed() < time {
        let due = scene.wait() == Some(Duration::ZERO);
        assert_eq!(scene.step(w).unwrap(), None);
        w.read().unwrap();
        steps += u32::from(due);
        std::thread::sleep(Duration::from_millis(2));
    }
    steps
}

/// A mouse that only this test moves.
struct Mouse {
    queue: EventQueue<Seen>,
    seen: Seen,
    pointer: ZwlrVirtualPointerV1,
}

#[derive(Default)]
struct Seen(Option<ZwlrVirtualPointerManagerV1>);

impl Mouse {
    fn new() -> Mouse {
        let connection = Connection::connect_to_env().unwrap();
        let mut queue = connection.new_event_queue();
        let mut seen = Seen::default();
        connection.display().get_registry(&queue.handle(), ());
        queue.roundtrip(&mut seen).unwrap();
        let manager = seen.0.as_ref().unwrap();
        let pointer = manager.create_virtual_pointer(None, &queue.handle(), ());
        Mouse {
            queue,
            seen,
            pointer,
        }
    }

    /// Both displays together are 1440 by 600.
    fn to(&mut self, x: u32, y: u32) {
        self.pointer.motion_absolute(0, x, y, 1440, 600);
        self.pointer.frame();
        self.queue.roundtrip(&mut self.seen).unwrap();
    }
}

impl Dispatch<wl_registry::WlRegistry, ()> for Seen {
    fn event(
        s: &mut Self,
        registry: &wl_registry::WlRegistry,
        event: wl_registry::Event,
        _: &(),
        _: &Connection,
        q: &QueueHandle<Self>,
    ) {
        if let wl_registry::Event::Global {
            name, interface, ..
        } = event
            && interface == "zwlr_virtual_pointer_manager_v1"
        {
            s.0 = Some(registry.bind(name, 1, q, ()));
        }
    }
}

delegate_noop!(Seen: ignore wl_seat::WlSeat);
delegate_noop!(Seen: ignore ZwlrVirtualPointerManagerV1);
delegate_noop!(Seen: ignore ZwlrVirtualPointerV1);

/// One test, because the address of the desktop is an environment variable
/// and those belong to the whole program.
#[test]
#[ignore = "needs sway and grim"]
fn scenes_on_a_real_desktop() {
    let sway = Sway::start();
    // SAFETY: the only test in this program, before it starts any thread.
    unsafe {
        std::env::set_var("XDG_RUNTIME_DIR", sway.path());
        std::env::set_var("WAYLAND_DISPLAY", "wayland-1");
    }
    every_scene_in_memory();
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
    a_clock_on_both(&sway, &mut w, &one, &both);
    a_moving_scene(&sway, &mut w, &one);
    scene_picture_scene(&sway, &mut w, &one);
    spread_over_both(&sway, &mut w, &both);
    the_pond_follows_the_mouse(&mut w, &one);
    a_display_goes(&sway, &mut w, &both);
}

fn every_scene_in_memory() {
    let moving = CalendarOptions {
        week_numbers: true,
        ..CalendarOptions::default()
    };
    let analogue = ClockOptions {
        face: Face::Analogue,
        ..ClockOptions::default()
    };
    let size = (1280, 720);
    for (name, scene) in [
        ("clock", Scene::Clock(ClockOptions::default())),
        ("analogue", Scene::Clock(analogue)),
        ("plain", clock(BLUE)),
        ("calendar", Scene::Calendar(moving)),
        ("pond", Scene::Pond(PondOptions::default())),
    ] {
        for dark in [true, false] {
            let still = SceneSetup {
                dark,
                reduced_motion: true,
                ..setup(scene, size)
            };
            let picture = pixels(still).unwrap();
            assert_eq!(picture.len(), 1280 * 720 * 4);
            let dots = picture.as_chunks::<4>().0;
            let varied = dots.iter().filter(|p| p[..3] != dots[0][..3]).count();
            assert!(varied > 5000, "{name}: {varied} dots differ");
            assert!(dots.iter().all(|p| p[3] == 255), "{name} is see-through");
            // Without the clock there is nothing left but the colour.
            if name == "plain" {
                let bare = pixels(SceneSetup {
                    bare: true,
                    ..still
                })
                .unwrap();
                let blue = [BLUE[2], BLUE[1], BLUE[0], 255];
                assert!(bare.as_chunks::<4>().0.iter().all(|p| *p == blue));
            }
            if let Ok(folder) = std::env::var("PICTURES") {
                let file = format!(
                    "{folder}/{name}-{}.ppm",
                    if dark { "dark" } else { "light" }
                );
                let mut out = b"P6\n1280 720\n255\n".to_vec();
                out.extend(dots.iter().flat_map(|p| [p[2], p[1], p[0]]));
                std::fs::write(file, out).unwrap();
            }
        }
    }
}

fn a_clock_on_both(sway: &Sway, w: &mut Wayland, one: &Targets, both: &Targets) {
    let mut scene = ScenePlayer::start(w, setup(clock(GREEN), (800, 600)), one.clone()).unwrap();
    sway.colour(FIRST, (5, 5), GREEN, || {
        run(w, &mut scene, Duration::from_millis(30));
    });
    // A clock with seconds is drawn once a second and not more.
    let steps = run(w, &mut scene, Duration::from_millis(3000));
    assert!((2..=4).contains(&steps), "{steps}");
    assert_eq!(scene.set_targets(w, both.clone()).unwrap(), None);
    for at in [(5, 5), (9999, 9999)] {
        sway.colour(SECOND, at, GREEN, || {
            run(w, &mut scene, Duration::from_millis(30));
        });
    }
    drop(scene);
}

/// Some dots in the picture, to see whether anything moves.
fn dots(sway: &Sway) -> Vec<Option<[u8; 3]>> {
    (0..12)
        .map(|i| sway.pixel(FIRST, (60 + i * 60, 420 + (i % 4) * 40)))
        .collect()
}

fn a_moving_scene(sway: &Sway, w: &mut Wayland, one: &Targets) {
    let scene = Scene::Clock(ClockOptions::default());
    let mut scene = ScenePlayer::start(w, setup(scene, (800, 600)), one.clone()).unwrap();
    let steps = run(w, &mut scene, Duration::from_secs(2));
    // Up to 30 a second; a processor doing a graphics card's work is slower.
    assert!((12..=62).contains(&steps), "{steps}");
    scene.hold();
    assert_eq!(scene.wait(), None);
    w.settle().unwrap();
    let held = dots(sway);
    run(w, &mut scene, Duration::from_millis(500));
    assert_eq!(dots(sway), held);
    assert_eq!(scene.resume(w).unwrap(), None);
    let start = Instant::now();
    while dots(sway) == held {
        run(w, &mut scene, Duration::from_millis(100));
        assert!(
            start.elapsed() < Duration::from_secs(5),
            "it does not go on"
        );
    }
}

fn scene_picture_scene(sway: &Sway, w: &mut Wayland, one: &Targets) {
    for colour in [GREEN, BLUE] {
        let mut scene =
            ScenePlayer::start(w, setup(clock(colour), (800, 600)), one.clone()).unwrap();
        sway.colour(FIRST, (5, 5), colour, || {
            run(w, &mut scene, Duration::from_millis(30));
        });
        let red = Picture {
            buffer: w
                .pixels((800, 600), &[0, 0, 200, 255].repeat(800 * 600))
                .unwrap(),
            size: (800, 600),
            fit: Fit::Fill,
            span: None,
        };
        w.show(&one.displays[0], red).unwrap();
        sway.until(FIRST, (5, 5), RED, Some(w));
        drop(scene);
        sway.until(FIRST, (5, 5), RED, Some(w));
    }
}

fn spread_over_both(sway: &Sway, w: &mut Wayland, both: &Targets) {
    let whole = area(1440, 600);
    let on = Targets {
        span: Some(whole),
        ..both.clone()
    };
    let centre = ClockOptions {
        face: Face::Digital,
        size: 0.5,
        backdrop: Backdrop::Colour { color: 0x0000_c800 },
        ..ClockOptions::default()
    };
    let scene = setup(Scene::Clock(centre), (1440, 600));
    let mut scene = ScenePlayer::start(w, scene, on).unwrap();
    for display in [FIRST, SECOND] {
        sway.colour(display, (5, 5), GREEN, || {
            run(w, &mut scene, Duration::from_millis(30));
        });
    }
    // The clock is in the middle of both, so at 720: near the first one's right
    // side, and at most a little of it on the second one's left.
    let written = |output: &str, from: usize, to: usize| {
        (from..to)
            .step_by(4)
            .filter(|x| !near(sway.pixel(output, (*x, 280)).unwrap(), GREEN))
            .count()
    };
    assert_eq!(written(FIRST, 0, 200), 0);
    assert!(written(FIRST, 500, 800) > 5);
    assert_eq!(written(SECOND, 440, 640), 0);
}

fn the_pond_follows_the_mouse(w: &mut Wayland, one: &Targets) {
    let mut mouse = Mouse::new();
    let still = setup(clock(GREEN), (800, 600));
    let mut scene = ScenePlayer::start(w, still, one.clone()).unwrap();
    run(w, &mut scene, Duration::from_millis(200));
    mouse.to(300, 200);
    run(w, &mut scene, Duration::from_millis(200));
    // Any other wallpaper lets the mouse through.
    assert_eq!(w.mouse().get(), None);
    drop(scene);

    let pond = Scene::Pond(PondOptions::default());
    let mut scene = ScenePlayer::start(w, setup(pond, (800, 600)), one.clone()).unwrap();
    run(w, &mut scene, Duration::from_millis(300));
    mouse.to(400, 300);
    run(w, &mut scene, Duration::from_millis(300));
    let at = w.mouse().get().expect("the pond does not see the mouse");
    assert!((at.0 - 400).abs() <= 1 && (at.1 - 300).abs() <= 1, "{at:?}");
    // Onto the other display, where no pond is.
    mouse.to(1200, 300);
    run(w, &mut scene, Duration::from_millis(300));
    assert_eq!(w.mouse().get(), None);
}

fn a_display_goes(sway: &Sway, w: &mut Wayland, both: &Targets) {
    let mut scene = ScenePlayer::start(w, setup(clock(GREEN), (800, 600)), both.clone()).unwrap();
    run(w, &mut scene, Duration::from_millis(200));
    sway.tell("output HEADLESS-2 unplug");
    run(w, &mut scene, Duration::from_millis(1500));
    assert_eq!(w.displays().len(), 1);
    sway.colour(FIRST, (5, 5), GREEN, || {
        run(w, &mut scene, Duration::from_millis(30));
    });
}
