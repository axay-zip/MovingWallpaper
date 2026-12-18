use std::path::PathBuf;

use tempfile::TempDir;
use windows::Win32::Graphics::Dxgi::Common::DXGI_FORMAT_P010;

use super::*;
use crate::render::{Placement, create_device};
use crate::test_support::*;

struct Setup {
    folder: TempDir,
    device: ID3D11Device,
    _media: MediaRuntime,
}

impl Setup {
    fn new() -> Self {
        Setup {
            folder: tempfile::tempdir().unwrap(),
            device: create_device().unwrap(),
            _media: MediaRuntime::start().unwrap(),
        }
    }

    fn write(&self, name: &str, clip: &Clip) -> PathBuf {
        let path = self.folder.path().join(name);
        clip.write(&path).unwrap();
        path
    }

    fn open(&self, name: &str, clip: &Clip) -> Video {
        Video::open(&self.write(name, clip), &self.device).unwrap()
    }

    /// Brightness of the middle of each quarter, and of the corners.
    fn brightness(&self, frame: &Frame, size: (u32, u32)) -> [[u8; 4]; 2] {
        let p = Placement {
            area: area(0, 0, size.0 as i32, size.1 as i32),
            fit: engine::Fit::Stretch,
            span: None,
        };
        let pixels = crate::render::tests::draw(&self.device, frame, &p);
        let at = |x: u32, y: u32| pixels[(y * size.0 + x) as usize][1];
        let (w, h) = size;
        let (left, right, top, bottom) = (w / 4, w * 3 / 4, h / 4, h * 3 / 4);
        [
            [
                at(left, top),
                at(right, top),
                at(left, bottom),
                at(right, bottom),
            ],
            [at(0, 0), at(w - 1, 0), at(0, h - 1), at(w - 1, h - 1)],
        ]
    }
}

/// Limited-range brightness as it looks on screen.
fn shown(value: u8) -> u8 {
    ((f32::from(value) - 16.0) * 255.0 / 219.0).round() as u8
}

#[track_caller]
fn assert_quarters(found: [[u8; 4]; 2], order: [usize; 4]) {
    for part in found {
        for (value, quarter) in part.into_iter().zip(order) {
            let expected = shown(QUARTERS[quarter]);
            assert!(value.abs_diff(expected) < 8, "{found:?}, {order:?}");
        }
    }
}

#[track_caller]
fn refusal(result: Result<Video>) -> String {
    result.err().expect("should be refused").text
}

/// The next frame, which has to exist.
#[track_caller]
fn frame(video: &mut Video) -> Frame {
    video.next().unwrap().expect("a frame")
}

#[test]
fn frames_come_in_order_and_end() {
    let setup = Setup::new();
    let mut video = setup.open("a.mp4", &Clip::h264((320, 180), 10));
    let mut times = Vec::new();
    while let Some(frame) = video.next().unwrap() {
        times.push(frame.time);
    }
    assert_eq!(times.len(), 10);
    for (i, time) in times.iter().enumerate() {
        // Files round times to their own units.
        assert!((time - frame_time(i as u32)).abs() < 2_000, "{times:?}");
    }
    assert!(video.next().unwrap().is_none());
    video.seek(0).unwrap();
    assert_eq!(frame(&mut video).time, 0);
}

#[test]
fn seeking_past_the_end_is_an_error() {
    let setup = Setup::new();
    let mut video = setup.open("a.mp4", &Clip::h264((320, 180), 10));
    assert!(video.seek(900_000_000).is_err());
}

#[test]
fn padding_of_1080_line_video_is_not_shown() {
    let setup = Setup::new();
    let mut video = setup.open("a.mp4", &Clip::h264((1920, 1080), 3));
    let frame = frame(&mut video);
    assert_eq!(video.size(), (1920, 1080));
    assert_eq!(frame.look.visible, area(0, 0, 1920, 1080));
    assert_quarters(setup.brightness(&frame, (640, 360)), [0, 1, 2, 3]);
}

#[test]
fn phone_rotation_is_honoured() {
    let setup = Setup::new();
    for (degrees, size, order) in [
        (90, (180, 320), [2, 0, 3, 1]),
        (180, (320, 180), [3, 2, 1, 0]),
        (270, (180, 320), [1, 3, 0, 2]),
    ] {
        let clip = Clip::h264((320, 180), 3);
        let path = setup.write(&format!("{degrees}.mp4"), &clip);
        turn_file(&path, degrees, clip.size);
        let mut video = Video::open(&path, &setup.device).unwrap();
        assert_eq!(video.size(), size);
        let frame = frame(&mut video);
        assert_quarters(setup.brightness(&frame, size), order);
    }
}

#[test]
fn colour_rules_come_from_the_file_or_the_lines() {
    let setup = Setup::new();
    let colours = |name: &str, clip: &Clip| frame(&mut setup.open(name, clip)).look.colours;
    let yuv = |bt709, full_range| Colours::Yuv { bt709, full_range };
    let (small, large) = ((320, 180), (1280, 720));
    assert_eq!(colours("a.mp4", &Clip::h264(small, 2)), yuv(false, false));
    assert_eq!(colours("b.mp4", &Clip::h264(large, 2)), yuv(true, false));
    let stated = Clip::h264(large, 2).with_colours(
        MFVideoTransFunc_709,
        MFVideoTransferMatrix_BT601,
        MFNominalRange_0_255,
    );
    assert_eq!(colours("c.mp4", &stated), yuv(false, true));
    let stated = Clip::h264(small, 2).with_colours(
        MFVideoTransFunc_709,
        MFVideoTransferMatrix_BT709,
        MFNominalRange_16_235,
    );
    assert_eq!(colours("d.mp4", &stated), yuv(true, false));
}

#[test]
fn hdr_is_refused() {
    let setup = Setup::new();
    for (name, curve) in [
        ("pq.mp4", MFVideoTransFunc_2084),
        ("hlg.mp4", MFVideoTransFunc_HLG),
    ] {
        let clip = Clip::h264((320, 180), 2).with_colours(
            curve,
            MFVideoTransferMatrix_BT2020_10,
            MFNominalRange_16_235,
        );
        let path = setup.write(name, &clip);
        let text = refusal(Video::open(&path, &setup.device));
        assert_eq!(text, "HDR videos are not supported yet");
    }
}

#[test]
fn decoding_by_the_processor_works_and_is_reported() {
    let setup = Setup::new();
    // A size whose rows are padded in memory.
    let path = setup.write("a.mp4", &Clip::h264((322, 182), 3));
    for card in [true, false] {
        let mut video = Video::open_with(&path, &setup.device, card).unwrap();
        let first = frame(&mut video);
        assert_eq!(video.hardware(), card);
        assert_eq!(video.size(), (322, 182));
        assert_quarters(setup.brightness(&first, (322, 182)), [0, 1, 2, 3]);
        drop(first);
        assert!(video.next().unwrap().is_some());
    }
}

/// Windows uploads the frames of some software decoders by itself, so frames
/// in graphics memory do not prove that the card decoded them.
#[test]
fn old_formats_are_not_reported_as_decoded_by_the_card() {
    let setup = Setup::new();
    let clip = Clip {
        codec: MFVideoFormat_WMV3,
        ..Clip::h264((640, 360), 3)
    };
    let mut video = setup.open("a.wmv", &clip);
    let frame = frame(&mut video);
    assert!(!video.hardware());
    assert_quarters(setup.brightness(&frame, (640, 360)), [0, 1, 2, 3]);
}

/// Asking for 8 bits would make Windows decode such files on the processor.
#[test]
fn ten_bit_files_are_decoded_in_their_own_format() {
    let setup = Setup::new();
    let clip = Clip {
        codec: MFVideoFormat_HEVC,
        input: MFVideoFormat_P010,
        ..Clip::h264((1280, 720), 3)
    }
    .with_colours(
        MFVideoTransFunc_709,
        MFVideoTransferMatrix_BT709,
        MFNominalRange_16_235,
    );
    let path = setup.folder.path().join("a.mp4");
    if let Err(e) = clip.write(&path) {
        println!("skipped, this computer cannot make such a file: {e}");
        return;
    }
    let mut video = Video::open(&path, &setup.device).unwrap();
    let first = frame(&mut video);
    let mut desc = D3D11_TEXTURE2D_DESC::default();
    unsafe { first.texture.GetDesc(&mut desc) };
    assert_eq!(desc.Format, DXGI_FORMAT_P010);
    assert!(video.hardware());
    assert_quarters(setup.brightness(&first, (640, 360)), [0, 1, 2, 3]);

    let mut video = Video::open_with(&path, &setup.device, false).unwrap();
    let first = frame(&mut video);
    assert!(!video.hardware());
    assert_quarters(setup.brightness(&first, (640, 360)), [0, 1, 2, 3]);
}

#[test]
fn no_decoder_message() {
    let setup = Setup::new();
    let path = setup.write("a.mp4", &Clip::h264((320, 180), 3));
    patch(&path, b"avc1", b"zzzz");
    let text = refusal(Video::open(&path, &setup.device));
    assert_eq!(text, "Windows cannot play this type of video");
}

#[test]
fn claimed_size_is_checked_first() {
    let setup = Setup::new();
    let path = setup.write("a.mp4", &Clip::h264((320, 180), 3));
    // Both sides as the file header stores them. No decoder exists for the
    // patched type, so a later check would give another message.
    patch(&path, &[1, 64, 0, 180], &[0x4E, 0x20, 0x4E, 0x20]);
    patch(&path, b"avc1", b"zzzz");
    let text = refusal(Video::open(&path, &setup.device));
    assert_eq!(text, check_size(20_000, 20_000).unwrap_err());
}

/// Gives these answers, the last one again and again, and fails the test if
/// asked for far too many.
fn read_all(answers: &[(i32, Option<i32>)]) -> Result<Option<i32>> {
    let mut count = 0;
    first_sample(|| {
        let (flags, sample) = answers[count.min(answers.len() - 1)];
        count += 1;
        assert!(count < 10_000, "reads without end");
        Ok((flags as u32, sample))
    })
}

#[test]
fn reading_passes_over_gaps() {
    let gap = (MF_SOURCE_READERF_STREAMTICK.0, None);
    let end = (MF_SOURCE_READERF_ENDOFSTREAM.0, None);
    assert_eq!(read_all(&[gap, gap, (0, Some(7))]), Ok(Some(7)));
    assert_eq!(read_all(&[gap, end]), Ok(None));
}

#[test]
fn reading_stops_at_an_error_flag() {
    let error = (MF_SOURCE_READERF_ERROR.0, None);
    assert!(read_all(&[error, (0, Some(7))]).is_err());
}

#[test]
fn reading_gives_up_when_nothing_comes() {
    assert!(read_all(&[(0, None)]).is_err());
}
