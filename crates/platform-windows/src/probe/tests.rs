use std::path::PathBuf;
use std::sync::mpsc;
use std::time::{Duration, Instant};

use super::*;
use crate::test_support::Clip;
use crate::video::MediaRuntime;

fn clip(folder: &tempfile::TempDir, size: (u32, u32)) -> PathBuf {
    let _media = MediaRuntime::start().unwrap();
    let path = folder.path().join("clip.mp4");
    Clip::h264(size, 30).write(&path).unwrap();
    path
}

#[test]
fn limits_have_ram() {
    let l = limits("h264");
    assert!(l.ram_total > 0);
    assert!(l.ram_free > 0);
    assert!(l.ram_free <= l.ram_total);
}

#[test]
fn describe_reads_clip() {
    let folder = tempfile::tempdir().unwrap();
    let path = clip(&folder, (640, 360));
    let m = describe(&path).unwrap();
    assert_eq!((m.width, m.height), (640, 360));
    assert!((m.fps - 30.0).abs() < 0.01, "fps {}", m.fps);
    assert_eq!(m.codec, "h264");
    assert!(!m.ten_bit);
    assert_eq!(m.kind, "video");
    assert_eq!(m.file_bytes, std::fs::metadata(&path).unwrap().len());
}

#[test]
fn text_file_has_plain_reason() {
    let folder = tempfile::tempdir().unwrap();
    let path = folder.path().join("notes.mp4");
    std::fs::write(&path, "just some words, not a video").unwrap();
    let why = describe(&path).unwrap_err();
    assert!(why.starts_with("This file"), "{why}");
    assert!(!why.contains("0x"), "{why}");
    let why = trial(&path).unwrap_err();
    assert!(!why.contains("0x"), "{why}");
}

#[test]
fn trial_times_out() {
    let (keep, never) = mpsc::channel::<()>();
    let started = Instant::now();
    let result: Result<u32, String> = within(Duration::from_millis(200), move || {
        // A source that never answers, until the test is over.
        let _ = never.recv();
        Ok(1)
    });
    assert_eq!(result.unwrap_err(), TOO_SLOW);
    assert!(started.elapsed() < Duration::from_secs(1));
    drop(keep);
}

#[test]
fn missing_values_are_none() {
    assert_eq!(known(0), None);
    assert_eq!(known(7), Some(7));
    let l = limits("h264");
    assert_ne!(l.graphics_total, Some(0));
    assert_ne!(l.graphics_free, Some(0));
    assert!(l.max_size.is_none_or(|(w, h)| w > 0 && h > 0));
    // A codec no decoder is asked about has no known largest size.
    assert_eq!(limits("something else").max_size, None);
}

#[test]
fn trial_of_a_clip_measures_the_decoder() {
    let folder = tempfile::tempdir().unwrap();
    let path = clip(&folder, (1920, 1080));
    // Without the time limit, which has its own test: under a full test
    // run a debug build can take longer than the app allows.
    let t = measure(&path).unwrap();
    // Twelve 1080p frames alone are more than 30 MB.
    assert!(t.graphics_bytes > 20 << 20, "{t:?}");
}

#[test]
fn usage_reports_this_program() {
    let first = usage();
    assert!(first.ram > 0);
    let second = usage();
    assert!(second.cpu.is_finite() && second.cpu >= 0.0);
}
