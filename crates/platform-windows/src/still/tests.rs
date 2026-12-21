use std::path::PathBuf;

use tempfile::TempDir;
use windows::Win32::Foundation::GENERIC_READ;
use windows::Win32::System::Com::{CLSCTX_INPROC_SERVER, CoCreateInstance};
use windows::core::HSTRING;

use super::*;
use crate::test_support::*;
use crate::video::MediaRuntime;

struct Setup {
    folder: TempDir,
    _media: MediaRuntime,
}

struct Picture {
    size: (u32, u32),
    /// Blue, green, red.
    pixels: Vec<u8>,
}

impl Picture {
    /// The pixel at a fraction of the picture, in quarters.
    fn at(&self, x: u32, y: u32) -> [u8; 3] {
        let (x, y) = (self.size.0 * x / 4, self.size.1 * y / 4);
        let at = ((y * self.size.0 + x) * 3) as usize;
        self.pixels[at..at + 3].try_into().unwrap()
    }

    /// Brightness of the four quarters.
    fn quarters(&self) -> [u8; 4] {
        [(1, 1), (3, 1), (1, 3), (3, 3)].map(|(x, y)| self.at(x, y)[1])
    }
}

impl Setup {
    fn new() -> Self {
        Setup {
            folder: tempfile::tempdir().unwrap(),
            _media: MediaRuntime::start().unwrap(),
        }
    }

    fn path(&self, name: &str) -> PathBuf {
        self.folder.path().join(name)
    }

    fn video(&self, clip: &Clip) -> PathBuf {
        clip.write(&self.path("a.mp4")).unwrap();
        self.path("a.mp4")
    }

    /// A GIF with one plain colour per frame, 50 ms each.
    fn gif(&self, colours: &[[u8; 3]]) -> PathBuf {
        let file = std::fs::File::create(self.path("a.gif")).unwrap();
        let mut encoder = ::gif::Encoder::new(file, 64, 32, &[]).unwrap();
        for colour in colours {
            let frame = ::gif::Frame {
                delay: 5,
                width: 64,
                height: 32,
                buffer: vec![0; 64 * 32].into(),
                palette: Some(colour.repeat(2)),
                ..Default::default()
            };
            encoder.write_frame(&frame).unwrap();
        }
        self.path("a.gif")
    }

    fn still(&self, media: &Path) -> Picture {
        let out = self.path("out.jpg");
        assert_eq!(make_still(media, &out), Ok(()));
        self.read(&out)
    }

    fn read(&self, out: &Path) -> Picture {
        assert!(out.is_file(), "a picture is written");
        unsafe {
            let wic: IWICImagingFactory =
                CoCreateInstance(&CLSID_WICImagingFactory, None, CLSCTX_INPROC_SERVER).unwrap();
            let name = HSTRING::from(out);
            let options = WICDecodeMetadataCacheOnDemand;
            let decoder = wic
                .CreateDecoderFromFilename(&name, None, GENERIC_READ, options)
                .unwrap();
            let frame = decoder.GetFrame(0).unwrap();
            assert_eq!(frame.GetPixelFormat().unwrap(), GUID_WICPixelFormat24bppBGR);
            let mut size = (0, 0);
            frame.GetSize(&mut size.0, &mut size.1).unwrap();
            let mut pixels = vec![0; (size.0 * size.1 * 3) as usize];
            frame
                .CopyPixels(std::ptr::null(), size.0 * 3, &mut pixels)
                .unwrap();
            Picture { size, pixels }
        }
    }
}

fn grey(value: u8) -> [u8; 3] {
    [value; 3]
}

/// Limited-range brightness as it looks on screen.
fn shown(quarter: usize) -> u8 {
    ((f32::from(QUARTERS[quarter]) - 16.0) * 255.0 / 219.0).round() as u8
}

#[track_caller]
fn assert_quarters(found: [u8; 4], order: [usize; 4]) {
    for (value, quarter) in found.into_iter().zip(order) {
        assert!(value.abs_diff(shown(quarter)) < 8, "{found:?}, {order:?}");
    }
}

#[test]
fn a_video_gives_a_picture_of_its_size() {
    let setup = Setup::new();
    // 1080 lines are stored with padding, which must not show.
    let path = setup.video(&Clip::h264((1920, 1080), 3));
    let picture = setup.still(&path);
    assert_eq!(picture.size, (1920, 1080));
    assert_quarters(picture.quarters(), [0, 1, 2, 3]);
    let last = picture.pixels.len() - 3;
    assert!(picture.pixels[last].abs_diff(shown(3)) < 8);
}

#[test]
fn a_phone_video_stands_upright() {
    let setup = Setup::new();
    let path = setup.video(&Clip::h264((320, 180), 3));
    turn_file(&path, 90, (320, 180));
    let picture = setup.still(&path);
    assert_eq!(picture.size, (180, 320));
    assert_quarters(picture.quarters(), [2, 0, 3, 1]);
}

#[test]
fn a_large_video_is_made_smaller() {
    let setup = Setup::new();
    let path = setup.video(&Clip::h264((4096, 2160), 2));
    let picture = setup.still(&path);
    assert_eq!(picture.size, (3840, 2025));
    assert_quarters(picture.quarters(), [0, 1, 2, 3]);
}

#[test]
fn only_large_pictures_are_made_smaller() {
    assert_eq!(limited((3840, 2160), MAX_SIDE), (3840, 2160));
    assert_eq!(limited((64, 32), MAX_SIDE), (64, 32));
    assert_eq!(limited((2160, 7680), MAX_SIDE), (1080, 3840));
    assert_eq!(limited((16_384, 2), MAX_SIDE), (3840, 1));
}

#[test]
fn a_thumbnail_is_small_and_keeps_the_shape() {
    let setup = Setup::new();
    let path = setup.video(&Clip::h264((1280, 720), 10));
    let out = setup.path("thumb.jpg");
    assert_eq!(make_thumbnail(&path, &out, 320), Ok(()));
    let picture = setup.read(&out);
    assert_eq!(picture.size, (320, 180));
    assert_quarters(picture.quarters(), [0, 1, 2, 3]);
    // A small GIF is not made larger.
    let gif = setup.gif(&[grey(200)]);
    assert_eq!(make_thumbnail(&gif, &out, 320), Ok(()));
    assert_eq!(setup.read(&out).size, (64, 32));
}

#[test]
fn the_dark_start_of_a_gif_is_skipped() {
    let setup = Setup::new();
    // Red, so that swapped colours would show.
    let path = setup.gif(&[grey(0), grey(5), grey(10), [250, 60, 20], grey(250)]);
    let picture = setup.still(&path);
    assert_eq!(picture.size, (64, 32));
    let found = picture.at(2, 2);
    let near = [20u8, 60, 250].iter().zip(found);
    assert!(
        near.into_iter().all(|(a, b)| a.abs_diff(b) < 8),
        "{found:?}"
    );
}

#[test]
fn a_dark_file_gives_its_first_picture() {
    let setup = Setup::new();
    let picture = setup.still(&setup.gif(&[10, 0, 0, 0].map(grey)));
    let found = picture.at(2, 2);
    assert!(found[0].abs_diff(10) < 4, "{found:?}");
}

#[test]
fn the_search_ends_after_10_seconds() {
    let setup = Setup::new();
    // 50 ms each: picture 200 is the first one after 10 seconds.
    let mut colours = [grey(10); 202];
    colours[200] = grey(250);
    assert!(setup.still(&setup.gif(&colours)).at(2, 2)[0] < 20);
    colours[199] = grey(250);
    assert!(setup.still(&setup.gif(&colours)).at(2, 2)[0] > 240);
}

#[test]
fn failures_are_told_and_leave_no_file() {
    let setup = Setup::new();
    let out = setup.path("out.jpg");
    let text = make_still(&setup.path("none.mp4"), &out).unwrap_err();
    assert_eq!(text, crate::source::FILE_MISSING);
    std::fs::write(setup.path("bad.gif"), b"GIF89a rubbish").unwrap();
    assert!(make_still(&setup.path("bad.gif"), &out).is_err());
    // A folder in the way: the picture is finished but cannot get its name.
    std::fs::create_dir(&out).unwrap();
    assert!(make_still(&setup.gif(&[grey(200)]), &out).is_err());
    let files = std::fs::read_dir(setup.folder.path()).unwrap();
    let mut names: Vec<_> = files.map(|e| e.unwrap().file_name()).collect();
    names.sort();
    assert_eq!(names, ["a.gif", "bad.gif", "out.jpg"]);
}

#[test]
fn a_scene_picture_is_written() {
    use engine::pause::Area;
    use engine::scene::{Backdrop, CalendarOptions, Scene};
    let dir = tempfile::tempdir().unwrap();
    let out = dir.path().join("calendar.jpg");
    let area = Area {
        left: 0,
        top: 0,
        right: 1920,
        bottom: 1080,
    };
    let setup = crate::scene::SceneSetup {
        // On a colour: drawing the hills takes seconds in a test build,
        // which slows the timing tests that run alongside.
        scene: Scene::Calendar(CalendarOptions {
            backdrop: Backdrop::Colour { color: 0x204060 },
            ..CalendarOptions::default()
        }),
        size: (1920, 1080),
        area,
        work: area,
        dark: false,
        reduced_motion: true,
        bare: false,
    };
    make_scene_picture(setup, &out, 480).unwrap();
    let bytes = std::fs::read(&out).unwrap();
    assert_eq!(&bytes[..2], &[0xFF, 0xD8], "a JPEG");
    assert!(bytes.len() > 2_000);
}
