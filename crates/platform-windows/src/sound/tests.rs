use std::path::PathBuf;
use std::thread::sleep;
use std::time::Duration;

use engine::library::Wallpaper;
use engine::settings::Settings;
use engine::{Display, Fit};

use super::*;
use crate::test_support::{Clip, area, write_tone};
use crate::video::MediaRuntime;

const MS: i64 = 10_000;

fn display(id: &str, primary: bool) -> Display {
    Display {
        id: id.into(),
        name: id.into(),
        area: area(0, 0, 1920, 1080),
        work_area: area(0, 0, 1920, 1040),
        refresh: 60,
        scale: 1.0,
        primary,
    }
}

fn displays() -> Vec<Display> {
    vec![display("A", false), display("B", true)]
}

/// Wallpaper 1 (muted) on A, wallpaper 2 (half volume) on B, unless changed.
fn settings(volume_a: f32, volume_b: f32) -> Settings {
    let mut s = Settings::default();
    for (id, volume) in [(1, volume_a), (2, volume_b)] {
        s.library.push(Wallpaper {
            id,
            kind: "video".into(),
            path: PathBuf::from(format!("{id}.mp4")),
            fit: Fit::default(),
            speed: 1.0,
            volume,
            scene: None,
        });
    }
    s.assigned.insert("A".into(), 1);
    s.assigned.insert("B".into(), 2);
    s
}

fn tone(folder: &tempfile::TempDir, seconds: f32) -> PathBuf {
    let _media = MediaRuntime::start().unwrap();
    let path = folder.path().join("tone.mp4");
    // Silent, so the tests make no noise.
    write_tone(&path, seconds, 0.0).unwrap();
    path
}

#[test]
fn muted_by_default() {
    let mut s = Settings::default();
    s.library.push(Wallpaper {
        id: 1,
        kind: "video".into(),
        path: PathBuf::from("a.mp4"),
        fit: Fit::default(),
        speed: 1.0,
        // As every wallpaper starts out, see `add_wallpaper` in the core.
        volume: 0.0,
        scene: None,
    });
    s.assigned.insert("B".into(), 1);
    assert_eq!(choose_sound(&displays(), &s), None);
}

#[test]
fn only_one_display() {
    // Both wallpapers have sound; only the primary display plays it.
    let s = settings(0.5, 0.5);
    assert_eq!(choose_sound(&displays(), &s), Some("B".into()));
    let mut s = s;
    s.sound_display = Some("A".into());
    assert_eq!(choose_sound(&displays(), &s), Some("A".into()));
}

#[test]
fn the_chosen_display_decides_even_when_muted() {
    let mut s = settings(0.0, 0.5);
    s.sound_display = Some("A".into());
    assert_eq!(choose_sound(&displays(), &s), None);
}

#[test]
fn unplugged_sound_display_falls_back_to_primary() {
    let mut s = settings(0.0, 0.5);
    s.sound_display = Some("gone".into());
    assert_eq!(choose_sound(&displays(), &s), Some("B".into()));
}

#[test]
fn spanning_plays_the_primary_display_wallpaper() {
    let mut s = settings(0.0, 0.5);
    s.spread = engine::Spread::Span;
    s.sound_display = Some("A".into());
    // The one picture over all displays is the primary display's choice.
    assert_eq!(choose_sound(&displays(), &s), Some("B".into()));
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
