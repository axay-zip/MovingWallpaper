//! Runs under a real Sway without a screen. Needs `sway` and `grim`:
//! `cargo test -p platform-linux -- --ignored`
#![cfg(target_os = "linux")]

mod common;

use std::time::{Duration, Instant};

use common::{BLACK, BLUE, GREEN, RED, Sway};
use engine::{Display, Fit};
use platform_linux::wayland::{Picture, Wayland};

/// As large as a real frame: Sway without a graphics card fades the edges of
/// anything it enlarges much.
fn plain(w: &Wayland, [r, g, b]: [u8; 3], size: (u32, u32), fit: Fit) -> Picture {
    let pixels = [b, g, r, 255].repeat((size.0 * size.1) as usize);
    Picture {
        buffer: w.pixels(size, &pixels).unwrap(),
        size,
        fit,
        span: None,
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
        span: None,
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

    // Turned on its side. The picture has the new shape: without a graphics
    // card, Sway 1.9 crops along the wrong side of a turned display.
    let tall = plain(&w, RED, (600, 800), Fit::Fill);
    w.show(&one, tall).unwrap();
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
