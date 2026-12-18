use std::path::PathBuf;
use std::sync::atomic::{AtomicBool, Ordering};

use engine::estimate::{Media, Screen};
use engine::settings::Quality;

use super::*;
use crate::test_support::Clip;
use crate::video::MediaRuntime;

const UHD: Screen = Screen {
    width: 3840,
    height: 2160,
};
const HD: Screen = Screen {
    width: 1920,
    height: 1080,
};

fn media(width: u32, height: u32, fps: f32) -> Media {
    Media {
        width,
        height,
        fps,
        codec: "h264".into(),
        ten_bit: false,
        file_bytes: 1 << 30,
        kind: "video".into(),
    }
}

fn clip(folder: &tempfile::TempDir) -> PathBuf {
    let _media = MediaRuntime::start().unwrap();
    let path = folder.path().join("big.mp4");
    Clip::h264((640, 360), 60).write(&path).unwrap();
    path
}

fn files_in(folder: &tempfile::TempDir) -> Vec<String> {
    let mut names: Vec<String> = std::fs::read_dir(folder.path())
        .unwrap()
        .map(|e| e.unwrap().file_name().to_string_lossy().into_owned())
        .collect();
    names.sort();
    names
}

#[test]
fn size_8k_on_4k_becomes_4k() {
    let t = target(&media(7680, 4320, 30.0), &UHD, Quality::Balanced);
    assert_eq!(t, Some((3840, 2160, 30.0)));
}

#[test]
fn shape_is_kept_and_even() {
    for (w, h) in [(5000, 2100), (7681, 4321), (4000, 6000), (3001, 3001)] {
        let (tw, th, _) = target(&media(w, h, 30.0), &HD, Quality::Balanced).unwrap();
        assert_eq!((tw % 2, th % 2), (0, 0), "{w}x{h} gave {tw}x{th}");
        let before = w as f64 / h as f64;
        let after = tw as f64 / th as f64;
        assert!(
            (before - after).abs() / before < 0.01,
            "{w}x{h} gave {tw}x{th}"
        );
        // Still fills the screen, as the fit crops to fill it.
        assert!(
            tw >= HD.width - 1 && th >= HD.height - 1,
            "{w}x{h} gave {tw}x{th}"
        );
    }
}

#[test]
fn never_enlarged() {
    for (w, h) in [(7680, 4320), (3840, 2160), (2000, 1200), (1080, 1920)] {
        if let Some((tw, th, _)) = target(&media(w, h, 30.0), &HD, Quality::Smooth) {
            assert!(tw <= w && th <= h, "{w}x{h} gave {tw}x{th}");
        }
    }
}

#[test]
fn small_file_offers_nothing() {
    assert_eq!(target(&media(1920, 1080, 60.0), &UHD, Quality::Saver), None);
    assert_eq!(
        target(&media(3840, 2160, 30.0), &UHD, Quality::Balanced),
        None
    );
}

#[test]
fn frame_rate_follows_quality() {
    let m = media(7680, 4320, 60.0);
    let fps = |q| target(&m, &UHD, q).unwrap().2;
    assert_eq!(fps(Quality::Saver), 24.0);
    assert_eq!(fps(Quality::Balanced), 30.0);
    assert_eq!(fps(Quality::Smooth), 60.0);
    // Never more than the file has.
    assert_eq!(
        target(&media(7680, 4320, 25.0), &UHD, Quality::Balanced)
            .unwrap()
            .2,
        25.0
    );
}

#[test]
fn original_bytes_unchanged() {
    let folder = tempfile::tempdir().unwrap();
    let src = clip(&folder);
    let before = std::fs::read(&src).unwrap();
    let dst = folder.path().join("small.mp4");
    let seen = std::sync::Mutex::new(Vec::new());
    optimize(
        &src,
        &dst,
        (320, 180, 15.0),
        |p| seen.lock().unwrap().push(p),
        &AtomicBool::new(false),
    )
    .unwrap();
    assert_eq!(std::fs::read(&src).unwrap(), before);
    let copy = crate::probe::describe(&dst).unwrap();
    assert_eq!((copy.width, copy.height), (320, 180));
    assert!((copy.fps - 15.0).abs() < 0.5, "fps {}", copy.fps);
    assert_eq!(copy.codec, "h264");
    let seen = seen.into_inner().unwrap();
    assert_eq!(seen.last(), Some(&100));
    assert!(seen.windows(2).all(|p| p[0] < p[1]), "{seen:?}");
    assert_eq!(files_in(&folder), ["big.mp4", "small.mp4"]);
}

#[test]
fn a_copy_never_has_more_bits_than_its_original() {
    // 1080p at 30 fps would get 6.2 Mbit/s; an original of 4.5 Mbit/s caps it.
    assert_eq!(
        copy_bitrate((1920, 1080, 30.0), Some(4_500_000.0)),
        4_500_000.0
    );
    assert_eq!(
        copy_bitrate((1920, 1080, 30.0), None),
        1920.0 * 1080.0 * 30.0 * 0.1
    );
    assert_eq!(
        copy_bitrate((1920, 1080, 30.0), Some(90_000_000.0)),
        1920.0 * 1080.0 * 30.0 * 0.1
    );
    // A nearly empty original: the encoder's floor.
    assert_eq!(copy_bitrate((320, 180, 15.0), Some(13_000.0)), 100_000.0);
}

#[test]
fn cancel_leaves_no_file() {
    let folder = tempfile::tempdir().unwrap();
    let src = clip(&folder);
    let dst = folder.path().join("small.mp4");
    // Stopped before it starts, and stopped half way.
    let cancel = AtomicBool::new(true);
    let why = optimize(&src, &dst, (320, 180, 15.0), |_| {}, &cancel).unwrap_err();
    assert_eq!(why, STOPPED);
    let cancel = AtomicBool::new(false);
    let why = optimize(
        &src,
        &dst,
        (320, 180, 15.0),
        |p| {
            if p >= 30 {
                cancel.store(true, Ordering::Relaxed);
            }
        },
        &cancel,
    )
    .unwrap_err();
    assert_eq!(why, STOPPED);
    assert_eq!(files_in(&folder), ["big.mp4"]);
}

#[test]
fn too_little_disk_space_is_refused() {
    let folder = tempfile::tempdir().unwrap();
    let src = clip(&folder);
    let dst = folder.path().join("small.mp4");
    let why = optimize_with(
        &src,
        &dst,
        (320, 180, 15.0),
        |_| {},
        &AtomicBool::new(false),
        |_| Some(1000),
    )
    .unwrap_err();
    assert_eq!(why, NO_SPACE);
    assert_eq!(files_in(&folder), ["big.mp4"]);
}

#[test]
fn an_unreadable_file_has_a_plain_reason() {
    let folder = tempfile::tempdir().unwrap();
    let src = folder.path().join("notes.mp4");
    std::fs::write(&src, "not a video").unwrap();
    let dst = folder.path().join("small.mp4");
    let why = optimize(
        &src,
        &dst,
        (320, 180, 15.0),
        |_| {},
        &AtomicBool::new(false),
    )
    .unwrap_err();
    assert!(why.starts_with("This file"), "{why}");
    assert!(!dst.exists());
}

#[test]
fn this_computer_can_encode() {
    assert!(can_encode());
}
