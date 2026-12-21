use super::*;
use crate::render::new_device;
use crate::test_support::{bgra_texture, read_pixels};
use engine::scene::calendar;
use engine::scene::clock::{LocalTime, hands};
use windows::Win32::Graphics::Direct3D11::D3D11_CREATE_DEVICE_BGRA_SUPPORT;

const SIZE: (u32, u32) = (320, 180);

fn draw(picture: &Picture) -> Vec<[u8; 4]> {
    let device = new_device(D3D11_CREATE_DEVICE_BGRA_SUPPORT).unwrap();
    let target = bgra_texture(
        &device,
        SIZE,
        &vec![[200, 0, 200, 255]; (SIZE.0 * SIZE.1) as usize],
    );
    let mut painter = Painter::new(&device).unwrap();
    painter.draw(&target, picture).unwrap();
    read_pixels(&device, &target)
}

fn at(pixels: &[[u8; 4]], x: u32, y: u32) -> [u8; 4] {
    pixels[(y * SIZE.0 + x) as usize]
}

fn plain(content: Content) -> Picture {
    Picture {
        dark: true,
        backdrop: Backdrop::Colour(0x204060),
        content,
        light: None,
    }
}

const BACKDROP: [u8; 4] = [0x60, 0x40, 0x20, 255];

fn area(left: i32, top: i32, right: i32, bottom: i32) -> Area {
    Area {
        left,
        top,
        right,
        bottom,
    }
}

#[test]
fn backdrop_colour_fills() {
    let pixels = draw(&plain(Content::Nothing));
    assert!(pixels.iter().all(|p| *p == BACKDROP));
}

#[test]
fn digital_clock_draws_inside_its_place() {
    let place = area(80, 40, 240, 140);
    let pixels = draw(&plain(Content::Digital {
        place,
        time: "12:34",
        date: Some("Tuesday 22 December"),
    }));
    let mut inside_changed = 0;
    for y in 0..SIZE.1 {
        for x in 0..SIZE.0 {
            let p = at(&pixels, x, y);
            // The shadow may reach two pixels past the place.
            let near = x as i32 >= place.left - 2
                && x as i32 <= place.right + 2
                && y as i32 >= place.top - 2
                && y as i32 <= place.bottom + 2;
            if !near {
                assert_eq!(p, BACKDROP, "changed outside at {x},{y}");
            } else if p != BACKDROP {
                inside_changed += 1;
            }
        }
    }
    assert!(inside_changed > 200, "text was drawn: {inside_changed}");
}

#[test]
fn analogue_hands_point_right_way() {
    let place = area(70, 0, 250, 180);
    let three = LocalTime {
        hour: 3,
        ..LocalTime::default()
    };
    let pixels = draw(&plain(Content::Analogue {
        place,
        hands: hands(&three, false),
        date: None,
    }));
    let (cx, cy, r) = (160u32, 90u32, 90.0f32);
    let bright = |p: [u8; 4]| u32::from(p[0]) + u32::from(p[1]) + u32::from(p[2]) > 600;
    // The hour hand points to 3, the minute hand to 12.
    assert!(
        bright(at(&pixels, cx + (r * 0.35) as u32, cy)),
        "hour hand toward 3"
    );
    assert!(
        bright(at(&pixels, cx, cy - (r * 0.5) as u32)),
        "minute hand toward 12"
    );
    assert!(
        !bright(at(&pixels, cx - (r * 0.35) as u32, cy)),
        "nothing toward 9"
    );
}

#[test]
fn calendar_marks_today() {
    let today = LocalTime {
        year: 2026,
        month: 12,
        day: 22,
        ..LocalTime::default()
    };
    let month = calendar::month(&today, 0);
    let labels = ["M", "T", "W", "T", "F", "S", "S"].map(String::from);
    let pixels = draw(&plain(Content::Calendar {
        place: area(20, 10, 300, 170),
        title: "December 2026",
        labels: &labels,
        month: &month,
        week_numbers: true,
    }));
    // The dark mode accent, a warm peach.
    let accent = pixels
        .iter()
        .filter(|p| p[2] > 0xF0 && p[1] > 0xC0 && p[0] > 0x90 && p[0] < 0xC0)
        .count();
    assert!(accent > 30, "today is marked: {accent}");
}

#[test]
fn hills_dawn_and_dusk_differ() {
    let hills = |dark| Picture {
        dark,
        backdrop: Backdrop::Hills { offset: (0.0, 0.0) },
        content: Content::Nothing,
        light: None,
    };
    let mean = |pixels: &[[u8; 4]]| {
        pixels
            .iter()
            .map(|p| u64::from(p[0]) + u64::from(p[1]) + u64::from(p[2]))
            .sum::<u64>()
            / pixels.len() as u64
    };
    let (dawn, dusk) = (draw(&hills(false)), draw(&hills(true)));
    assert!(mean(&dawn) > mean(&dusk) + 60, "dawn is lighter");
    assert!(
        dawn.iter().all(|p| p[3] == 255),
        "the hills cover everything"
    );
}

#[test]
fn hills_move_with_the_mouse() {
    let hills = |x| Picture {
        dark: true,
        backdrop: Backdrop::Hills { offset: (x, 0.0) },
        content: Content::Nothing,
        light: None,
    };
    let (left, right) = (draw(&hills(-1.0)), draw(&hills(1.0)));
    let differ = left.iter().zip(&right).filter(|(a, b)| a != b).count();
    assert!(differ > 1000, "{differ} pixels moved");
}

#[test]
fn light_follows_the_mouse() {
    let lit = draw(&Picture {
        light: Some((60.0, 60.0)),
        ..plain(Content::Nothing)
    });
    let sum = |p: [u8; 4]| u32::from(p[0]) + u32::from(p[1]) + u32::from(p[2]);
    assert!(
        sum(at(&lit, 60, 60)) > sum(BACKDROP) + 30,
        "bright under the mouse"
    );
    assert_eq!(at(&lit, 300, 170), BACKDROP, "untouched far away");
}

#[test]
fn hill_layers_are_cached_per_size_and_time() {
    let device = new_device(D3D11_CREATE_DEVICE_BGRA_SUPPORT).unwrap();
    let target = bgra_texture(
        &device,
        SIZE,
        &vec![[0, 0, 0, 255]; (SIZE.0 * SIZE.1) as usize],
    );
    let mut painter = Painter::new(&device).unwrap();
    let hills = |dark| Picture {
        dark,
        backdrop: Backdrop::Hills { offset: (0.0, 0.0) },
        content: Content::Nothing,
        light: None,
    };
    painter.draw(&target, &hills(true)).unwrap();
    painter.draw(&target, &hills(true)).unwrap();
    assert_eq!(painter.cached_hills(), 1);
    painter.draw(&target, &hills(false)).unwrap();
    assert_eq!(painter.cached_hills(), 2);
    painter.keep_only(SIZE, false);
    assert_eq!(painter.cached_hills(), 1);
}
