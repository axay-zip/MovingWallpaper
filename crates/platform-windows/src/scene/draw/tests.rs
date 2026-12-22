use super::*;
use crate::render::new_device;
use crate::test_support::{bgra_texture, read_pixels};
use engine::scene::art::Paint;
use engine::scene::clock::{LocalTime, hands};
use engine::scene::{Moment, Scene, Stage, calendar, face};
use windows::Win32::Graphics::Direct3D11::D3D11_CREATE_DEVICE_BGRA_SUPPORT;

const SIZE: (u32, u32) = (320, 180);
const PLAIN: u32 = 0x204060;
const PLAIN_PIXEL: [u8; 4] = [0x60, 0x40, 0x20, 255];

fn draw(back: &[Op], front: &Front) -> Vec<[u8; 4]> {
    let device = new_device(D3D11_CREATE_DEVICE_BGRA_SUPPORT).unwrap();
    let target = bgra_texture(
        &device,
        SIZE,
        &vec![[200, 0, 200, 255]; (SIZE.0 * SIZE.1) as usize],
    );
    let mut painter = Painter::new(&device).unwrap();
    painter.draw(&target, back, front).unwrap();
    read_pixels(&device, &target)
}

fn plain() -> Vec<Op> {
    vec![Op::Sky(vec![(0.0, PLAIN), (1.0, PLAIN)])]
}

fn at(pixels: &[[u8; 4]], x: u32, y: u32) -> [u8; 4] {
    pixels[(y * SIZE.0 + x) as usize]
}

fn area(left: i32, top: i32, right: i32, bottom: i32) -> Area {
    Area {
        left,
        top,
        right,
        bottom,
    }
}

#[test]
fn a_plain_colour_fills_the_picture() {
    let pixels = draw(&plain(), &Front::default());
    assert!(pixels.iter().all(|p| *p == PLAIN_PIXEL));
}

#[test]
fn a_glow_fades_to_nothing_at_its_edge() {
    let mut back = plain();
    back.push(Op::Glow {
        at: (160.0, 90.0),
        radius: (60.0, 60.0),
        paint: Paint {
            rgb: 0xFFFFFF,
            alpha: 1.0,
        },
    });
    let pixels = draw(&back, &Front::default());
    let light = |x| at(&pixels, x, 90)[1];
    assert!(light(160) > 240);
    assert!(light(160) > light(180) && light(180) > light(200) && light(200) > 0x40);
    assert_eq!(at(&pixels, 224, 90), PLAIN_PIXEL);
}

#[test]
fn a_path_is_filled() {
    let mut back = plain();
    let white = Paint {
        rgb: 0xFFFFFF,
        alpha: 1.0,
    };
    let square = [(100.0, 50.0), (200.0, 50.0), (200.0, 150.0), (100.0, 150.0)];
    back.push(engine::scene::art::straight(&square, white));
    let pixels = draw(&back, &Front::default());
    assert_eq!(at(&pixels, 150, 100), [255; 4]);
    assert_eq!(at(&pixels, 95, 100), PLAIN_PIXEL);
}

#[test]
fn a_clock_stays_inside_its_area() {
    let place = area(80, 40, 240, 140);
    let front = Front {
        area: place,
        ops: face::digital(
            place,
            "12:34",
            Some("Tuesday 22 December"),
            face::ink(false),
        ),
    };
    let pixels = draw(&plain(), &front);
    let mut changed = 0;
    for y in 0..SIZE.1 {
        for x in 0..SIZE.0 {
            let (px, py) = (x as i32, y as i32);
            let inside =
                px >= place.left && px < place.right && py >= place.top && py < place.bottom;
            let different = at(&pixels, x, y) != PLAIN_PIXEL;
            assert!(inside || !different, "changed outside at {x},{y}");
            changed += usize::from(different);
        }
    }
    assert!(changed > 200, "text was drawn: {changed}");
}

#[test]
fn hands_point_the_right_way() {
    let three = LocalTime {
        hour: 3,
        ..LocalTime::default()
    };
    let place = area(70, 0, 250, 180);
    let front = Front {
        area: place,
        ops: face::analogue(place, hands(&three, false), None, face::ink(false)),
    };
    let pixels = draw(&plain(), &front);
    let bright = |x, y| at(&pixels, x, y).iter().take(3).all(|c| *c > 200);
    assert!(bright(191, 90), "hour hand toward 3");
    assert!(bright(160, 45), "minute hand toward 12");
    assert!(!bright(128, 90), "nothing toward 9");
}

#[test]
fn a_calendar_marks_today() {
    let today = LocalTime {
        year: 2026,
        month: 12,
        day: 22,
        ..LocalTime::default()
    };
    let labels = ["M", "T", "W", "T", "F", "S", "S"].map(String::from);
    let place = area(20, 10, 300, 170);
    let month = calendar::month(&today, 0);
    let ops = face::calendar(place, "December", &labels, &month, true, face::ink(false));
    let pixels = draw(&plain(), &Front { area: place, ops });
    let accent = pixels
        .iter()
        .filter(|p| **p == [0x5C, 0xB4, 0xFF, 255])
        .count();
    assert!(accent > 30, "today is marked: {accent}");
}

#[test]
fn the_clock_is_drawn_again_only_when_it_changes() {
    let device = new_device(D3D11_CREATE_DEVICE_BGRA_SUPPORT).unwrap();
    let pixels = vec![[0; 4]; (SIZE.0 * SIZE.1) as usize];
    let target = bgra_texture(&device, SIZE, &pixels);
    let mut painter = Painter::new(&device).unwrap();
    let place = area(80, 40, 240, 140);
    let clock = |time| Front {
        area: place,
        ops: face::digital(place, time, None, face::ink(false)),
    };
    painter.draw(&target, &plain(), &clock("12:34")).unwrap();
    let first = read_pixels(&device, &target);
    painter.draw(&target, &plain(), &clock("12:34")).unwrap();
    assert_eq!(read_pixels(&device, &target), first);
    painter.draw(&target, &plain(), &clock("12:35")).unwrap();
    assert_ne!(read_pixels(&device, &target), first);
    painter.draw(&target, &plain(), &Front::default()).unwrap();
    assert!(painter.front.is_none(), "its memory is free again");
}

#[test]
fn light_mode_is_lighter_in_every_scene() {
    let now = LocalTime {
        year: 2026,
        month: 12,
        day: 22,
        ..LocalTime::default()
    };
    for scene in Scene::all() {
        let mean = |dark| {
            let back = Stage::default().draw(
                &scene,
                &Moment {
                    size: SIZE,
                    dark,
                    t: 20.0,
                    now: &now,
                    mouse: None,
                },
            );
            let pixels = draw(&back, &Front::default());
            let sum: u64 = pixels
                .iter()
                .map(|p| u64::from(p[0]) + u64::from(p[1]) + u64::from(p[2]))
                .sum();
            sum / pixels.len() as u64
        };
        let (light, dark) = (mean(false), mean(true));
        assert!(light > dark + 60, "{scene:?}: {light} and {dark}");
    }
}
