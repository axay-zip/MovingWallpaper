use std::path::PathBuf;
use std::thread::sleep;
use std::time::Duration;

use super::*;
use crate::test_support::{Clip, write_tone};
use crate::video::MediaRuntime;

const MS: i64 = 10_000;

fn tone(folder: &tempfile::TempDir, seconds: f32) -> PathBuf {
    let _media = MediaRuntime::start().unwrap();
    let path = folder.path().join("tone.mp4");
    // Silent, so the tests make no noise.
    write_tone(&path, seconds, 0.0).unwrap();
    path
}

#[test]
fn no_audio_track_is_silent() {
    let folder = tempfile::tempdir().unwrap();
    let path = folder.path().join("quiet.mp4");
    {
        let _media = MediaRuntime::start().unwrap();
        Clip::h264((320, 180), 30).write(&path).unwrap();
    }
    assert!(Sound::open(&path, 0, 0.5).unwrap().is_none());
}

#[test]
fn volume_zero_opens_no_audio_stream() {
    let folder = tempfile::tempdir().unwrap();
    let path = tone(&folder, 1.0);
    assert!(Sound::open(&path, 0, 0.0).unwrap().is_none());
}

#[test]
fn the_clock_runs_holds_and_resumes() {
    let folder = tempfile::tempdir().unwrap();
    let path = tone(&folder, 2.0);
    let Some(sound) = Sound::open(&path, 0, 0.5).unwrap() else {
        // No sound device here: nothing can be measured.
        eprintln!("no audio device, skipped");
        return;
    };
    let length = sound.loop_length();
    assert!((length - 20_000_000).abs() < 100 * MS, "length {length}");
    sleep(Duration::from_millis(400));
    let playing = sound.clock().unwrap();
    assert!((200 * MS..700 * MS).contains(&playing), "clock {playing}");
    sound.hold();
    sleep(Duration::from_millis(150));
    let held = sound.clock().unwrap();
    sleep(Duration::from_millis(300));
    assert!(
        (sound.clock().unwrap() - held).abs() < 20 * MS,
        "moved while held"
    );
    sound.resume();
    sleep(Duration::from_millis(300));
    assert!(sound.clock().unwrap() > held + 150 * MS);
    sound.set_volume(2.0);
}

#[test]
fn the_clock_starts_at_the_position_and_counts_on_across_loops() {
    let folder = tempfile::tempdir().unwrap();
    let path = tone(&folder, 1.0);
    let Some(sound) = Sound::open(&path, 6_000_000, 0.5).unwrap() else {
        eprintln!("no audio device, skipped");
        return;
    };
    assert!(sound.clock().unwrap() >= 6_000_000);
    // Past the end of the one-second file: the clock does not jump back.
    sleep(Duration::from_millis(900));
    assert!(sound.clock().unwrap() > 11_000_000, "{:?}", sound.clock());
}
