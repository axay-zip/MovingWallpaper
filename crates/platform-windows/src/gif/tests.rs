use std::path::PathBuf;

use ::gif::{DisposalMethod, Encoder, Frame as Picture};
use tempfile::TempDir;
use windows::Win32::Graphics::Direct3D11::ID3D11Device;

use super::*;
use crate::render::{Placement, create_device};
use crate::test_support::*;

const MS: i64 = 10_000;

const RED: u8 = 0;
const GREEN: u8 = 1;
const BLUE: u8 = 2;
const YELLOW: u8 = 3;
const WHITE: u8 = 4;
const BLACK: u8 = 5;
/// Only ever transparent, so its colour must never show.
const CLEAR: u8 = 6;

const PALETTE: [u8; 21] = [
    255, 0, 0, 0, 255, 0, 0, 0, 255, 255, 255, 0, 255, 255, 255, 0, 0, 0, 77, 77, 77,
];

/// A pixel as the texture holds it.
fn pixel(index: u8) -> [u8; 4] {
    let at = usize::from(index) * 3;
    [PALETTE[at + 2], PALETTE[at + 1], PALETTE[at], 255]
}

/// One picture of a test file.
#[derive(Clone)]
struct Part {
    left: u16,
    top: u16,
    width: u16,
    height: u16,
    /// Row by row, or one colour for all.
    pixels: Vec<u8>,
    /// In hundredths of a second.
    delay: u16,
    dispose: DisposalMethod,
    transparent: Option<u8>,
}

fn part(left: u16, top: u16, width: u16, height: u16, colour: u8) -> Part {
    Part {
        left,
        top,
        width,
        height,
        pixels: vec![colour; usize::from(width) * usize::from(height)],
        delay: 10,
        dispose: DisposalMethod::Keep,
        transparent: None,
    }
}

impl Part {
    fn lasting(mut self, delay: u16) -> Self {
        self.delay = delay;
        self
    }

    fn then(mut self, dispose: DisposalMethod) -> Self {
        self.dispose = dispose;
        self
    }
}

fn encode(size: (u16, u16), parts: &[Part]) -> Vec<u8> {
    let mut bytes = Vec::new();
    {
        let mut encoder = Encoder::new(&mut bytes, size.0, size.1, &PALETTE).unwrap();
        for part in parts {
            let mut picture = Picture::from_indexed_pixels(
                part.width,
                part.height,
                part.pixels.clone(),
                part.transparent,
            );
            picture.left = part.left;
            picture.top = part.top;
            picture.delay = part.delay;
            picture.dispose = part.dispose;
            encoder.write_frame(&picture).unwrap();
        }
    }
    bytes
}

/// A GIF that says it has this size and nothing else.
fn header_only(width: u16, height: u16) -> Vec<u8> {
    let mut bytes = b"GIF89a".to_vec();
    bytes.extend(width.to_le_bytes());
    bytes.extend(height.to_le_bytes());
    bytes.extend([0, 0, 0, 0x3B]);
    bytes
}

struct Setup {
    folder: TempDir,
    device: ID3D11Device,
}

impl Setup {
    fn new() -> Self {
        Setup {
            folder: tempfile::tempdir().unwrap(),
            device: create_device().unwrap(),
        }
    }

    fn write(&self, name: &str, bytes: &[u8]) -> PathBuf {
        let path = self.folder.path().join(name);
        std::fs::write(&path, bytes).unwrap();
        path
    }

    fn open(&self, bytes: &[u8]) -> Gif {
        Gif::open(&self.write("a.gif", bytes), &self.device).unwrap()
    }

    fn try_open(&self, bytes: &[u8]) -> Result<Gif> {
        Gif::open(&self.write("a.gif", bytes), &self.device)
    }

    fn pixels(&self, frame: &Frame) -> Vec<[u8; 4]> {
        read_pixels(&self.device, &frame.texture)
    }
}

/// The next frame, which has to exist.
#[track_caller]
fn frame(gif: &mut Gif) -> Frame {
    gif.next().unwrap().expect("a frame")
}

/// A picture of one colour.
fn plain(size: (u16, u16), colour: u8) -> Vec<[u8; 4]> {
    vec![pixel(colour); usize::from(size.0) * usize::from(size.1)]
}

/// A picture made by a function of the position.
fn picture(size: (u16, u16), at: impl Fn(u16, u16) -> u8) -> Vec<[u8; 4]> {
    let all = (0..size.1).flat_map(|y| (0..size.0).map(move |x| (x, y)));
    all.map(|(x, y)| pixel(at(x, y))).collect()
}

/// Whether the pixel is in the rectangle of x and y ranges.
fn within(x: u16, y: u16, area: (u16, u16, u16, u16)) -> bool {
    (area.0..area.2).contains(&x) && (area.1..area.3).contains(&y)
}

#[track_caller]
fn refusal(result: Result<Gif>) -> String {
    result.err().expect("should be refused").text
}

#[test]
fn frames_and_delays() {
    let setup = Setup::new();
    let parts = [
        part(0, 0, 4, 4, RED).lasting(5),
        part(0, 0, 4, 4, GREEN).lasting(20),
        part(0, 0, 4, 4, BLUE).lasting(30),
    ];
    let mut gif = setup.open(&encode((4, 4), &parts));
    assert_eq!(gif.size(), (4, 4));
    assert!(!gif.hardware());
    let expected = [
        (0, 50 * MS, RED),
        (50 * MS, 200 * MS, GREEN),
        (250 * MS, 300 * MS, BLUE),
    ];
    for (time, length, colour) in expected {
        let frame = frame(&mut gif);
        assert_eq!((frame.time, frame.length), (time, Some(length)));
        assert_eq!(frame.look.visible, area(0, 0, 4, 4));
        assert_eq!(frame.look.size(), (4, 4));
        assert_eq!(setup.pixels(&frame), plain((4, 4), colour));
    }
    assert!(gif.next().unwrap().is_none());
    // Asking again after the end gives the end again.
    assert!(gif.next().unwrap().is_none());
}

#[test]
fn zero_delay_becomes_100_ms() {
    let setup = Setup::new();
    // 0 and 10 ms are what browsers show as 100 ms. 20 ms stays.
    let delays = [0, 1, 2, 11];
    let parts = delays.map(|delay| part(0, 0, 2, 2, RED).lasting(delay));
    let mut gif = setup.open(&encode((2, 2), &parts));
    let lengths = [100 * MS, 100 * MS, 20 * MS, 110 * MS];
    let mut time = 0;
    for length in lengths {
        let frame = frame(&mut gif);
        assert_eq!((frame.time, frame.length), (time, Some(length)));
        time += length;
    }
}

/// Five frames on a 4x4 canvas, the second of which is cleared and the
/// fourth undone.
fn disposal_parts() -> Vec<Part> {
    vec![
        part(0, 0, 4, 4, RED),
        part(1, 1, 2, 2, GREEN).then(DisposalMethod::Background),
        part(0, 0, 1, 1, BLUE),
        part(2, 2, 2, 2, YELLOW).then(DisposalMethod::Previous),
        part(0, 3, 1, 1, WHITE),
    ]
}

#[test]
fn disposal_background_and_previous() {
    let setup = Setup::new();
    let mut gif = setup.open(&encode((4, 4), &disposal_parts()));
    let size = (4, 4);
    let shows = [
        // The first one on its own.
        picture(size, |_, _| RED),
        picture(size, |x, y| {
            if within(x, y, (1, 1, 3, 3)) {
                GREEN
            } else {
                RED
            }
        }),
        // Cleared to transparent, which is black, and the blue corner.
        picture(size, |x, y| match (x, y) {
            (0, 0) => BLUE,
            _ if within(x, y, (1, 1, 3, 3)) => BLACK,
            _ => RED,
        }),
        picture(size, |x, y| match (x, y) {
            (0, 0) => BLUE,
            _ if within(x, y, (2, 2, 4, 4)) => YELLOW,
            _ if within(x, y, (1, 1, 3, 3)) => BLACK,
            _ => RED,
        }),
        // The yellow is gone as if it had never been there.
        picture(size, |x, y| match (x, y) {
            (0, 0) => BLUE,
            (0, 3) => WHITE,
            _ if within(x, y, (1, 1, 3, 3)) => BLACK,
            _ => RED,
        }),
    ];
    for (number, expected) in shows.iter().enumerate() {
        let frame = frame(&mut gif);
        assert_eq!(&setup.pixels(&frame), expected, "frame {number}");
        // The second canvas is only made for the frame that needs it.
        assert_eq!(gif.canvas.previous.is_some(), number >= 3, "frame {number}");
    }
    assert!(gif.next().unwrap().is_none());
}

#[test]
fn transparent_pixels_keep_canvas() {
    let setup = Setup::new();
    let mut first = part(0, 0, 2, 1, RED);
    first.pixels = vec![CLEAR, RED];
    first.transparent = Some(CLEAR);
    let mut second = part(0, 0, 2, 1, RED);
    second.pixels = vec![GREEN, CLEAR];
    second.transparent = Some(CLEAR);
    let mut gif = setup.open(&encode((2, 1), &[first, second]));
    // With nothing behind it, transparent is black.
    let one = frame(&mut gif);
    assert_eq!(setup.pixels(&one), [pixel(BLACK), pixel(RED)]);
    // With the first picture behind it, the first picture shows through.
    let two = frame(&mut gif);
    assert_eq!(setup.pixels(&two), [pixel(GREEN), pixel(RED)]);
}

#[test]
fn pictures_beyond_the_canvas_are_clipped() {
    let setup = Setup::new();
    let size = (4, 4);
    let parts = [
        part(0, 0, 4, 4, RED),
        part(3, 3, 4, 4, BLUE).then(DisposalMethod::Background),
        // Entirely outside, and with a position that would overflow.
        part(10, 10, 2, 2, GREEN),
        part(65_535, 65_535, 2, 2, GREEN),
        // Larger than the canvas.
        part(0, 0, 6, 6, YELLOW),
    ];
    let mut gif = setup.open(&encode(size, &parts));
    let one = frame(&mut gif);
    assert_eq!(setup.pixels(&one), plain(size, RED));
    let two = frame(&mut gif);
    let corner = picture(size, |x, y| if (x, y) == (3, 3) { BLUE } else { RED });
    assert_eq!(setup.pixels(&two), corner);
    let cleared = picture(size, |x, y| if (x, y) == (3, 3) { BLACK } else { RED });
    for _ in 0..2 {
        let frame = frame(&mut gif);
        assert_eq!(setup.pixels(&frame), cleared);
    }
    let last = frame(&mut gif);
    assert_eq!(setup.pixels(&last), plain(size, YELLOW));
    assert!(gif.next().unwrap().is_none());
}

#[test]
fn seek_returns_to_start() {
    let setup = Setup::new();
    let mut gif = setup.open(&encode((4, 4), &disposal_parts()));
    let mut first_time = Vec::new();
    while let Some(frame) = gif.next().unwrap() {
        first_time.push((frame.time, setup.pixels(&frame)));
    }
    assert_eq!(first_time.len(), 5);
    // Whatever the time, it starts from the beginning: the player skips
    // forward, as it does for a video.
    for t in [0, 3 * 100 * MS, 900_000_000] {
        gif.seek(t).unwrap();
        let mut again = Vec::new();
        while let Some(frame) = gif.next().unwrap() {
            again.push((frame.time, setup.pixels(&frame)));
        }
        // The canvas started afresh, so the last picture's leftovers are
        // gone from the first. The ones before `t` are not sent to the card.
        assert_eq!(again.len(), first_time.len());
        for (new, old) in again.iter().zip(&first_time) {
            assert_eq!(new.0, old.0, "seek to {t}");
            if new.0 >= t {
                assert_eq!(new.1, old.1, "seek to {t}");
            }
        }
    }
    // Also in the middle of a pass.
    gif.seek(0).unwrap();
    frame(&mut gif);
    frame(&mut gif);
    gif.seek(0).unwrap();
    let start = frame(&mut gif);
    assert_eq!(start.time, 0);
    assert_eq!(setup.pixels(&start), first_time[0].1);
}

#[test]
fn oversized_header_is_refused() {
    let setup = Setup::new();
    // The canvas of the last two would take gigabytes or 130 MB. Neither is
    // made: the answer is the size, not a lack of memory.
    for (width, height) in [(65_535, 65_535), (7_681, 4_320), (20_000, 10)] {
        let text = refusal(setup.try_open(&header_only(width, height)));
        assert!(text.contains("too large"), "{width}x{height}: {text}");
        assert!(text.contains("GIF") && !text.contains("video"), "{text}");
    }
    for (width, height) in [(0, 0), (0, 10), (10, 0)] {
        let text = refusal(setup.try_open(&header_only(width, height)));
        assert!(text.contains("no pictures"), "{text}");
    }
}

#[test]
fn the_size_limit_has_its_edge_at_4k_uhd_times_four() {
    assert_eq!(check_gif_size(7_680, 4_320), Ok(()));
    assert!(check_gif_size(7_681, 4_320).is_err());
    assert!(check_gif_size(4_320, 7_681).is_err());
    assert_eq!(check_gif_size(1, 1), Ok(()));
    assert_eq!(check_gif_size(16_384, 2_025), Ok(()));
    assert!(check_gif_size(16_384, 2_026).is_err());
}

#[test]
fn truncated_file_plays_what_it_has() {
    let setup = Setup::new();
    // Noise, so that the data of a frame is long enough to be cut in two.
    let mut parts = Vec::new();
    for i in 0..3u32 {
        let mut part = part(0, 0, 16, 16, RED).lasting(7);
        part.pixels = (0..256u32)
            .map(|p| (p.wrapping_mul(2_654_435_761).wrapping_add(i * 40_503) >> 7) as u8 % 6)
            .collect();
        parts.push(part);
    }
    let all = encode((16, 16), &parts);
    let two = encode((16, 16), &parts[..2]).len();
    let none = encode((16, 16), &[]).len();

    let count = |gif: &mut Gif| {
        let mut times = Vec::new();
        while let Some(frame) = gif.next().unwrap() {
            times.push(frame.time);
        }
        times
    };
    // Without the end mark, or in the middle of the third picture.
    for (cut, frames) in [(all.len() - 1, 3), (two - 1 + 30, 2), (two - 1, 2)] {
        let mut gif = setup.open(&all[..cut]);
        let times = count(&mut gif);
        assert_eq!(times.len(), frames, "cut at {cut}");
        assert!(gif.next().unwrap().is_none());
        // It loops over what it has.
        gif.seek(0).unwrap();
        assert_eq!(count(&mut gif), times);
    }

    // Not even one picture.
    for cut in [none + 25, none + 5, none] {
        let failure = setup.try_open(&all[..cut]).and_then(|mut gif| gif.next());
        let text = failure.expect_err("nothing to play").text;
        assert!(
            text.contains(' ') && text.len() < 60 && !text.contains("0x"),
            "{text}"
        );
        assert!(text.contains("GIF"), "{text}");
    }
    let mut garbage = b"GIF89a".to_vec();
    garbage.extend([
        4, 0, 4, 0, 0, 0, 0, 0x2C, 1, 2, 3, 4, 5, 6, 7, 8, 9, 10, 11, 12,
    ]);
    let result = setup.try_open(&garbage).and_then(|mut gif| gif.next());
    assert!(result.is_err());
}

#[test]
fn a_file_that_vanished_is_not_called_damaged() {
    let setup = Setup::new();
    let path = setup.write("a.gif", &encode((2, 2), &[part(0, 0, 2, 2, RED)]));
    let mut gif = Gif::open(&path, &setup.device).unwrap();
    frame(&mut gif);
    std::fs::remove_file(&path).unwrap();
    // The failure has a cause, which is how the player recognises it.
    let failure = gif.seek(0).expect_err("gone");
    assert!(failure.cause.is_some());
    let missing = Gif::open(&path, &setup.device).err().expect("gone");
    assert_eq!(missing.text, crate::source::FILE_MISSING);
}

#[test]
fn only_files_that_start_like_a_gif_are_gifs() {
    let setup = Setup::new();
    let bytes = encode((2, 2), &[part(0, 0, 2, 2, RED)]);
    for (name, content, expected) in [
        ("plain.gif", &bytes[..], true),
        // The name does not matter.
        ("wrong.mp4", &bytes[..], true),
        ("old.bin", &b"GIF87a\x01\0\x01\0"[..], true),
        ("video.gif", &b"\0\0\0\x18ftypmp42"[..], false),
        ("short.gif", &b"GIF"[..], false),
        ("empty.gif", &b""[..], false),
    ] {
        assert_eq!(is_gif(&setup.write(name, content)), expected, "{name}");
    }
    assert!(!is_gif(&setup.folder.path().join("missing.gif")));
    assert!(!is_gif(setup.folder.path()));
}

#[test]
fn frames_can_be_drawn() {
    let setup = Setup::new();
    let mut gif = setup.open(&encode((8, 8), &[part(0, 0, 8, 8, RED)]));
    let frame = frame(&mut gif);
    let placement = Placement {
        area: area(0, 0, 32, 32),
        fit: engine::Fit::Stretch,
        span: None,
    };
    let drawn = crate::render::tests::draw(&setup.device, &frame, &placement);
    // Blue, green, red.
    assert!(
        drawn.iter().all(|p| p[2] > 240 && p[1] < 16 && p[0] < 16),
        "{:?}",
        drawn[0]
    );
}

// ---- Review fixes ----

/// The order in which the GIF89a specification stores the rows of an
/// interlaced picture: every 8th row from 0, every 8th from 4, every 4th
/// from 2, every 2nd from 1.
fn stored_order(height: usize) -> Vec<usize> {
    let mut rows = Vec::new();
    for (start, step) in [(0, 8), (4, 8), (2, 4), (1, 2)] {
        rows.extend((start..height).step_by(step));
    }
    rows
}

/// A picture in which every pixel differs from its neighbours.
fn pattern(width: u16, height: u16) -> Vec<u8> {
    let at = |x: u16, y: u16| ((u32::from(x) * 7 + u32::from(y) * 3 + u32::from(x * y)) % 6) as u8;
    (0..height)
        .flat_map(|y| (0..width).map(move |x| at(x, y)))
        .collect()
}

#[test]
fn interlaced_frames_come_out_in_order() {
    let setup = Setup::new();
    let sizes = [
        (3, 8),
        (3, 9),
        (3, 50),
        (15, 50),
        (3, 20),
        (3, 101),
        (1, 1),
        (1, 2),
        (4, 5),
        (7, 3),
        (5, 4),
        (6, 17),
    ];
    for (width, height) in sizes {
        let straight = pattern(width, height);
        let stored: Vec<u8> = stored_order(usize::from(height))
            .into_iter()
            .flat_map(|row| straight[row * usize::from(width)..][..usize::from(width)].to_vec())
            .collect();
        let mut plain = part(0, 0, width, height, RED);
        plain.pixels = straight.clone();
        let canvas = (width, height);
        let expected = {
            let mut gif = setup.open(&encode(canvas, &[plain.clone()]));
            setup.pixels(&frame(&mut gif))
        };
        assert_eq!(expected.len(), usize::from(width) * usize::from(height));
        let mut bytes = encode(canvas, &[plain]);
        mark_interlaced(&mut bytes, &stored);
        let mut gif = setup.open(&bytes);
        let shown = setup.pixels(&frame(&mut gif));
        assert_eq!(shown, expected, "{width}x{height}");
    }
}

/// Stores the pixels of the only frame in the order of an interlaced one and
/// sets the flag. The bytes are those of `encode` for a file with one frame
/// of the size given.
fn mark_interlaced(bytes: &mut Vec<u8>, stored: &[u8]) {
    let (width, height) = (
        u16::from_le_bytes([bytes[6], bytes[7]]),
        u16::from_le_bytes([bytes[8], bytes[9]]),
    );
    let part = Part {
        pixels: stored.to_vec(),
        ..part(0, 0, width, height, RED)
    };
    let mut interlaced = Vec::new();
    {
        let mut encoder = Encoder::new(&mut interlaced, width, height, &PALETTE).unwrap();
        let mut picture = Picture::from_indexed_pixels(width, height, part.pixels.clone(), None);
        picture.interlaced = true;
        picture.delay = part.delay;
        encoder.write_frame(&picture).unwrap();
    }
    *bytes = interlaced;
}

#[test]
fn interlaced_frames_with_an_offset_are_placed_right() {
    let setup = Setup::new();
    let (width, height) = (3, 9);
    let straight = pattern(width, height);
    let stored: Vec<u8> = stored_order(9)
        .into_iter()
        .flat_map(|row| straight[row * 3..][..3].to_vec())
        .collect();
    let build = |interlaced: bool, pixels: Vec<u8>| {
        let mut bytes = Vec::new();
        {
            let mut encoder = Encoder::new(&mut bytes, 6, 12, &PALETTE).unwrap();
            let mut picture = Picture::from_indexed_pixels(width, height, pixels, None);
            picture.left = 2;
            picture.top = 1;
            picture.interlaced = interlaced;
            encoder.write_frame(&picture).unwrap();
        }
        bytes
    };
    let mut plain = setup.open(&build(false, straight));
    let mut woven = setup.open(&build(true, stored));
    assert_eq!(
        setup.pixels(&frame(&mut woven)),
        setup.pixels(&frame(&mut plain))
    );
}

#[test]
fn previous_is_saved_after_the_old_disposal() {
    let setup = Setup::new();
    let size = (4, 4);
    let parts = [
        part(0, 0, 4, 4, RED).then(DisposalMethod::Background),
        part(1, 1, 2, 2, GREEN).then(DisposalMethod::Previous),
        part(0, 0, 1, 1, BLUE),
    ];
    let mut gif = setup.open(&encode(size, &parts));
    let one = frame(&mut gif);
    assert_eq!(setup.pixels(&one), plain(size, RED));
    let two = frame(&mut gif);
    let green = picture(size, |x, y| {
        if within(x, y, (1, 1, 3, 3)) {
            GREEN
        } else {
            BLACK
        }
    });
    assert_eq!(setup.pixels(&two), green);
    // Back to what was there before the green: black, and not red.
    let three = frame(&mut gif);
    let blue = picture(size, |x, y| if (x, y) == (0, 0) { BLUE } else { BLACK });
    assert_eq!(setup.pixels(&three), blue);
}

#[test]
fn seeking_clears_the_canvas() {
    let setup = Setup::new();
    let size = (4, 4);
    let parts = [part(0, 0, 1, 1, RED), part(0, 0, 4, 4, BLUE)];
    let mut gif = setup.open(&encode(size, &parts));
    let first = setup.pixels(&frame(&mut gif));
    frame(&mut gif);
    gif.seek(0).unwrap();
    // Not the blue of the last pass around the red corner.
    assert_eq!(setup.pixels(&frame(&mut gif)), first);
    assert_eq!(
        first,
        picture(size, |x, y| if (x, y) == (0, 0) { RED } else { BLACK })
    );
}

#[test]
fn the_last_disposal_is_forgotten_on_a_loop() {
    let setup = Setup::new();
    let size = (4, 4);
    for last in [DisposalMethod::Previous, DisposalMethod::Background] {
        let parts = [
            part(0, 0, 1, 1, RED),
            part(1, 1, 1, 1, BLUE),
            part(0, 0, 2, 2, GREEN).then(last),
        ];
        let mut gif = setup.open(&encode(size, &parts));
        let mut first_pass = Vec::new();
        while let Some(frame) = gif.next().unwrap() {
            first_pass.push(setup.pixels(&frame));
        }
        for round in 0..3 {
            gif.seek(0).unwrap();
            let mut again = Vec::new();
            while let Some(frame) = gif.next().unwrap() {
                again.push(setup.pixels(&frame));
            }
            assert_eq!(again, first_pass, "{last:?}, round {round}");
        }
    }
}

#[test]
fn every_frame_can_have_its_own_palette() {
    let setup = Setup::new();
    let mut bytes = Vec::new();
    {
        let mut encoder = Encoder::new(&mut bytes, 2, 1, &[]).unwrap();
        let reds = [255, 0, 0, 0, 0, 0];
        let greens = [0, 0, 0, 0, 255, 0];
        let blues = [0, 0, 255, 255, 255, 255];
        for palette in [&reds[..], &greens[..], &blues[..]] {
            let picture = Picture::from_palette_pixels(2, 1, vec![0, 1], palette, None);
            encoder.write_frame(&picture).unwrap();
        }
    }
    let mut gif = setup.open(&bytes);
    let mut seen = Vec::new();
    while let Some(frame) = gif.next().unwrap() {
        seen.push(setup.pixels(&frame));
    }
    let colour = |r, g, b| [b, g, r, 255];
    assert_eq!(
        seen,
        [
            vec![colour(255, 0, 0), colour(0, 0, 0)],
            vec![colour(0, 0, 0), colour(0, 255, 0)],
            vec![colour(0, 0, 255), colour(255, 255, 255)],
        ]
    );
}

/// A GIF made by hand, for what the encoder refuses to write: frames without
/// a palette, of no size, or with broken data. Each pixel is stored as a
/// literal after a clear code, which every decoder accepts.
fn raw_gif(size: (u16, u16), frames: &[RawFrame]) -> Vec<u8> {
    let mut bytes = b"GIF89a".to_vec();
    bytes.extend(size.0.to_le_bytes());
    bytes.extend(size.1.to_le_bytes());
    bytes.extend([0, 0, 0]);
    for frame in frames {
        bytes.push(0x2C);
        for value in [frame.left, frame.top, frame.width, frame.height] {
            bytes.extend(value.to_le_bytes());
        }
        match frame.palette {
            Some(palette) => {
                // Four entries.
                bytes.push(0x80 | 1);
                bytes.extend(palette);
            }
            None => bytes.push(0),
        }
        bytes.push(2);
        let mut data = Vec::new();
        let (mut bits, mut count) = (0u32, 0u32);
        let mut put = |code: u32, data: &mut Vec<u8>| {
            bits |= code << count;
            count += 3;
            while count >= 8 {
                data.push(bits as u8);
                bits >>= 8;
                count -= 8;
            }
        };
        for pixel in &frame.pixels {
            put(4, &mut data);
            put(u32::from(*pixel), &mut data);
        }
        // Code 7 is not in the table yet.
        put(if frame.broken { 7 } else { 4 }, &mut data);
        put(if frame.broken { 7 } else { 5 }, &mut data);
        if count > 0 {
            data.push(bits as u8);
        }
        for block in data.chunks(255) {
            bytes.push(block.len() as u8);
            bytes.extend(block);
        }
        bytes.push(0);
    }
    bytes.push(0x3B);
    bytes
}

struct RawFrame {
    left: u16,
    top: u16,
    width: u16,
    height: u16,
    palette: Option<[u8; 12]>,
    pixels: Vec<u8>,
    broken: bool,
}

const RAW_PALETTE: [u8; 12] = [255, 0, 0, 0, 255, 0, 0, 0, 255, 255, 255, 255];

fn raw(width: u16, height: u16, pixel: u8) -> RawFrame {
    RawFrame {
        left: 0,
        top: 0,
        width,
        height,
        palette: Some(RAW_PALETTE),
        pixels: vec![pixel; usize::from(width) * usize::from(height)],
        broken: false,
    }
}

#[test]
fn frames_of_no_size_or_without_a_palette_are_skipped() {
    let setup = Setup::new();
    let no_palette = RawFrame {
        palette: None,
        ..raw(2, 2, 1)
    };
    let nothing = raw(0, 0, 0);
    let flat = raw(0, 3, 0);
    let frames = [raw(2, 2, 0), no_palette, nothing, flat, raw(2, 2, 2)];
    let mut gif = setup.open(&raw_gif((2, 2), &frames));
    let one = frame(&mut gif);
    assert_eq!(setup.pixels(&one), plain((2, 2), RED));
    // The ones in between neither end the animation nor take any time.
    let two = frame(&mut gif);
    assert_eq!(setup.pixels(&two), plain((2, 2), BLUE));
    assert_eq!(two.time, one.length.unwrap());
    assert!(gif.next().unwrap().is_none());
    gif.seek(0).unwrap();
    assert_eq!(frame(&mut gif).time, 0);
}

#[test]
fn a_file_that_shows_nothing_in_a_whole_pass_fails() {
    let setup = Setup::new();
    let no_palette = RawFrame {
        palette: None,
        ..raw(2, 2, 1)
    };
    let frames = [raw(0, 0, 0), no_palette];
    let result = setup
        .try_open(&raw_gif((2, 2), &frames))
        .and_then(|mut gif| gif.next());
    let text = result.expect_err("nothing to show").text;
    assert!(text.contains("GIF") && text.len() < 60, "{text}");
}

#[test]
fn a_damaged_middle_frame_ends_every_pass_at_the_same_place() {
    let setup = Setup::new();
    let broken = RawFrame {
        broken: true,
        ..raw(2, 2, 1)
    };
    let frames = [raw(2, 2, 0), broken, raw(2, 2, 2)];
    let mut gif = setup.open(&raw_gif((2, 2), &frames));
    for round in 0..3 {
        let one = frame(&mut gif);
        assert_eq!(
            (one.time, setup.pixels(&one)),
            (0, plain((2, 2), RED)),
            "round {round}"
        );
        assert!(gif.next().unwrap().is_none(), "round {round}");
        assert!(gif.next().unwrap().is_none(), "round {round}");
        gif.seek(0).unwrap();
    }
}

/// A picture for the canvas alone.
fn picture_of<'a>(
    rect: (u16, u16, u16, u16),
    dispose: DisposalMethod,
    indices: &'a [u8],
    colours: &'a [[u8; 4]; 256],
) -> super::Picture<'a> {
    super::Picture {
        left: rect.0,
        top: rect.1,
        width: rect.2,
        height: rect.3,
        dispose,
        transparent: None,
        interlaced: false,
        indices,
        colours,
    }
}

#[test]
fn previous_saves_and_restores_only_the_frame() {
    let mut colours = [[0, 0, 0, 255]; 256];
    colours[1] = pixel(GREEN);
    let mut canvas = Canvas::new((8, 8)).unwrap();
    let rect = |left, top, right, bottom| Rect {
        left,
        top,
        right,
        bottom,
    };
    let big = [1; 64];
    canvas
        .paint(&picture_of(
            (0, 0, 8, 8),
            DisposalMethod::Keep,
            &big,
            &colours,
        ))
        .unwrap();
    assert_eq!(canvas.dirty.take(), Some(rect(0, 0, 8, 8)));
    let small = [1; 4];
    canvas
        .paint(&picture_of(
            (1, 1, 2, 2),
            DisposalMethod::Previous,
            &small,
            &colours,
        ))
        .unwrap();
    assert_eq!(canvas.previous.as_ref().map(Vec::len), Some(2 * 2 * 4));
    assert_eq!(canvas.dirty.take(), Some(rect(1, 1, 3, 3)));
    let one = [1];
    canvas
        .paint(&picture_of(
            (6, 6, 1, 1),
            DisposalMethod::Keep,
            &one,
            &colours,
        ))
        .unwrap();
    // The restored square and the new pixel, and not the whole canvas.
    assert_eq!(canvas.dirty.take(), Some(rect(1, 1, 7, 7)));
}

#[test]
fn pictures_before_the_resume_position_are_not_sent_to_the_card() {
    let setup = Setup::new();
    // Each lasts 100 ms.
    let mut gif = setup.open(&encode((4, 4), &disposal_parts()));
    let mut whole = Vec::new();
    while let Some(frame) = gif.next().unwrap() {
        whole.push(setup.pixels(&frame));
    }
    assert_eq!(gif.uploads, 5);
    gif.seek(3 * 100 * MS).unwrap();
    for (number, expected) in whole.iter().enumerate() {
        let frame = frame(&mut gif);
        if frame.time >= 3 * 100 * MS {
            // Complete, with everything the earlier ones did.
            assert_eq!(&setup.pixels(&frame), expected, "frame {number}");
        }
    }
    assert_eq!(gif.uploads, 5 + 2);
}
