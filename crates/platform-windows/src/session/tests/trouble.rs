//! Damaged files, failing graphics cards, and owners in a hurry.

use super::*;

fn count(events: &[SessionEvent], wanted: &SessionEvent) -> usize {
    events.iter().filter(|e| *e == wanted).count()
}

fn is_failure(event: &SessionEvent) -> bool {
    matches!(
        event,
        SessionEvent::SurfaceFailed(_) | SessionEvent::Failed(_)
    )
}

#[test]
fn driver_reset_while_drawing_is_survived_once() {
    for (surfaces, hit) in [(1, 0), (2, 0), (2, 1)] {
        let t = Film { surfaces, ..film() }.play();
        t.play_until(5);
        t.fail(hit, DXGI_ERROR_DEVICE_REMOVED, 1);
        until("the reset", || t.faults_met() == 1);
        (0..surfaces as usize).for_each(|i| t.goes_on(i));
        assert_eq!(t.opened_and_closed().0, 2);
        let all = t.events();
        assert!(!all.iter().any(is_failure), "{all:?}");

        t.fail(hit, DXGI_ERROR_DEVICE_REMOVED, 1);
        let all = rest(&t.events);
        assert!(matches!(all[..], [SessionEvent::Failed(_)]), "{all:?}");
        assert!(!t.windows.is_shown(0));
    }
}

#[test]
fn driver_reset_while_keeping_the_picture_is_survived_once() {
    for (surfaces, hit) in [(1, 0), (2, 0), (2, 1)] {
        let mut t = Film { surfaces, ..film() }.play();
        t.play_until(5);
        t.session.hold();
        settle();
        let last = *t.drawn(0).last().unwrap();
        t.events();
        t.fail(hit, DXGI_ERROR_DEVICE_REMOVED, 1);
        t.session.release(true);
        assert_eq!(t.event(), SessionEvent::Released);
        assert_eq!(t.faults_met(), 1);
        assert_eq!(t.devices(), 0);
        for i in 0..surfaces as usize {
            assert_eq!(t.drawn(i).last(), Some(&last));
            assert_eq!(t.history(i).alive, 1);
        }
        t.session.resume();
        (0..surfaces as usize).for_each(|i| t.goes_on(i));

        t.fail(hit, DXGI_ERROR_DEVICE_REMOVED, 1);
        t.session.release(true);
        let all = rest(&t.events);
        assert!(matches!(all[..], [SessionEvent::Failed(_)]), "{all:?}");
    }
}

#[test]
fn frames_without_usable_times_play_at_a_normal_rate() {
    for spacing in [0, 3] {
        for max_fps in [None, Some(30.0), Some(10.0)] {
            let mut film = Film { spacing, ..film() };
            film.options.max_fps = max_fps;
            let t = film.play();
            t.play_until(1);
            let before = (t.drawn(0).len(), t.decoded());
            std::thread::sleep(Duration::from_secs(1));
            let drawn = t.drawn(0).len() - before.0;
            let decoded = t.decoded() - before.1;
            let what = format!("{spacing} {max_fps:?}: {drawn} drawn, {decoded} decoded");
            let expected = if max_fps == Some(10.0) {
                8..=12
            } else {
                25..=33
            };
            assert!(expected.contains(&drawn), "{what}");
            assert!((20..45).contains(&decoded), "{what}");
        }
    }
}

#[test]
fn very_fast_films_keep_their_speed() {
    // 240 frames per second.
    let spacing = 41_667;
    let t = Film { spacing, ..film() }.play();
    t.play_until(1);
    let before = t.drawn(0).len();
    std::thread::sleep(Duration::from_secs(1));
    let drawn = t.drawn(0);
    let count = drawn.len() - before;
    assert!((150..=260).contains(&count), "{count}");
    assert!(drawn.iter().enumerate().all(|(i, n)| *n == i as i64));
}

#[test]
fn frames_without_usable_times_keep_their_place() {
    for spacing in [0, 3] {
        let mut t = Film { spacing, ..film() }.play();
        t.play_until(12);
        t.session.release(true);
        t.until_kept();
        let before = t.drawn(0);
        let kept = before.len();
        let last = *before.last().unwrap();
        assert_eq!(last, kept as i64 - 1);
        t.session.resume();
        t.play_until(kept + 3);
        assert_eq!(t.drawn(0)[kept..kept + 3], [last, last + 1, last + 2]);

        // A new session finds the place, too.
        let at = t.session.release(false);
        let first = at / 333_333;
        assert!(first >= 12);
        let next = Film {
            spacing,
            at,
            ..film()
        }
        .play();
        next.play_until(3);
        assert_eq!(next.drawn(0)[..3], [first, first + 1, first + 2]);

        let short = Film {
            spacing,
            frames: 3,
            ..film()
        }
        .play();
        short.play_until(7);
        assert_eq!(short.drawn(0)[..7], [0, 1, 2, 0, 1, 2, 0]);
    }
}

#[test]
fn real_video_without_frame_lengths_plays_at_a_normal_rate() {
    let _media = MediaRuntime::start().unwrap();
    let folder = tempfile::tempdir().unwrap();
    let path = folder.path().join("a.mp4");
    Clip::h264((320, 180), 90).write(&path).unwrap();
    set_frame_lengths(&path, 0);
    let windows = HiddenWindows::row(1);
    let (sender, events) = channel();
    let surfaces = windows.surfaces.clone();
    let mut session = Session::start(&path, surfaces, options(), 0, sender);
    let shared = session.shared.clone();
    let drawn = || -> Vec<i64> {
        let drawn = shared.drawn.lock().unwrap();
        drawn.iter().map(|d| d.1 / 333_333).collect()
    };
    until("a frame", || !drawn().is_empty());
    std::thread::sleep(Duration::from_secs(1));
    let count = drawn().len();
    assert!((25..=35).contains(&count), "{count}");
    session.release(true);
    until("released", || {
        events.try_iter().any(|e| e == SessionEvent::Released)
    });
    let kept = drawn().len();
    let last = drawn()[kept - 1];
    session.resume();
    until("more frames", || drawn().len() >= kept + 2);
    assert_eq!(drawn()[kept..kept + 2], [last, last + 1]);
}

#[test]
fn frames_before_time_zero_are_passed_over() {
    for early in [1, 3, 5] {
        let frames = early + 4;
        let t = Film {
            frames,
            early,
            ..film()
        }
        .play();
        t.play_until(10);
        assert_eq!(t.drawn(0)[..10], [0, 1, 2, 3, 0, 1, 2, 3, 0, 1]);
    }
}

#[test]
fn only_frames_before_time_zero_are_a_failure() {
    for frames in [1, 2, 3, 5] {
        let t = Film {
            frames,
            early: frames,
            ..film()
        }
        .play();
        let failed = SessionEvent::Failed(NO_PICTURES.into());
        assert_eq!(rest(&t.events), [SessionEvent::Started, failed]);
    }
}

/// It is a still picture, whatever comes before it.
#[test]
fn single_picture_after_time_zero_is_not_decoded_again_and_again() {
    for early in [1, 3] {
        for max_fps in [None, Some(10.0)] {
            let mut film = Film {
                frames: early + 1,
                early,
                ..film()
            };
            film.options.max_fps = max_fps;
            let t = film.play();
            t.play_until(1);
            settle();
            assert_eq!(t.drawn(0), [0]);
            t.assert_rests();
        }
    }
}

#[test]
fn every_release_is_answered_once() {
    let mut t = film().play();
    t.play_until(3);
    t.events();
    // Faster than the thread can look.
    for _ in 0..50 {
        t.session.release(true);
        t.session.resume();
    }
    t.session.release(true);
    until("no device", || t.devices() == 0);
    settle();
    let all = t.events();
    assert_eq!(count(&all, &SessionEvent::Released), 51);
    // Again, with nothing left to free.
    t.session.release(true);
    assert_eq!(t.event(), SessionEvent::Released);
    // Overtaken while playing.
    t.session.resume();
    t.goes_on(0);
    t.session.release(true);
    t.session.resume();
    assert_eq!(t.event(), SessionEvent::Released);
    // Overtaken by the end.
    t.session.release(true);
    t.session.release(false);
    let all = rest(&t.events);
    assert_eq!(all, [SessionEvent::Released, SessionEvent::Released]);
}

#[test]
fn windows_of_others_are_left_alone() {
    let _media = MediaRuntime::start().unwrap();
    let folder = tempfile::tempdir().unwrap();
    let path = folder.path().join("a.mp4");
    Clip::h264((320, 180), 30).write(&path).unwrap();
    let mut windows = HiddenWindows::row(1);
    windows.add_foreign(area(100, 0, 164, 36));
    let (sender, events) = channel();
    let surfaces = windows.surfaces.clone();
    let mut session = Session::start(&path, surfaces, options(), 0, sender);
    until("frames", || session.shared.drawn.lock().unwrap().len() >= 5);
    let foreign = windows.surfaces[1].hwnd;
    let drawn = session.shared.drawn.lock().unwrap().clone();
    let drawn_there = drawn.iter().any(|d| d.0 == foreign);
    session.release(false);
    rest(&events);
    assert!(!windows.is_shown(0));
    assert!(windows.is_shown(1), "hid a window that is not ours");
    assert!(!drawn_there);
}

/// The number may be used again while the session is paused, when its thread
/// does not look.
#[test]
fn foreign_windows_are_not_hidden_at_the_end() {
    let mut t = film().play();
    t.play_until(3);
    t.session.hold();
    settle();
    t.windows.add_foreign(area(100, 0, 164, 36));
    let reused = t.windows.surfaces[1].clone();
    t.session.shared.lock().surfaces = vec![reused];
    t.session.release(false);
    assert!(t.windows.is_shown(1));
}

#[test]
fn vanished_surfaces_are_forgotten() {
    let surfaces = 2;
    let t = Film { surfaces, ..film() }.play();
    t.play_until(3);
    t.windows.destroy(1);
    let known = || t.session.shared.lock().surfaces.clone();
    until("forgotten", || known().len() == 1);
    assert_eq!(known(), t.windows.surfaces[..1]);
}

#[test]
fn a_passing_error_does_not_freeze_a_surface() {
    let surfaces = 2;
    let t = Film { surfaces, ..film() }.play();
    t.play_until(5);
    t.fail(0, E_FAIL, 2);
    until("errors", || t.faults_met() == 2);
    t.goes_on(0);
    t.goes_on(1);
    let all = t.events();
    assert!(!all.iter().any(is_failure), "{all:?}");
}

/// The error may come from the swap chain itself.
#[test]
fn a_surface_that_keeps_failing_gets_a_new_swap_chain() {
    let t = film().play();
    t.play_until(5);
    let before = t.history(0).seen;
    t.fail(0, E_FAIL, 3);
    until("errors", || t.faults_met() == 3);
    t.goes_on(0);
    assert_ne!(t.history(0).seen, before);
}

#[test]
fn a_lasting_error_is_reported_once() {
    for surfaces in [1, 2] {
        let mut t = Film { surfaces, ..film() }.play();
        t.play_until(5);
        t.events();
        t.fail(0, E_FAIL, 1000);
        assert_eq!(t.event(), SessionEvent::SurfaceFailed("0".into()));
        let tries = t.faults_met();
        assert!((3..50).contains(&tries), "{tries}");
        // It is left alone, whatever else is asked for.
        t.session.hold();
        settle();
        t.session.resume();
        settle();
        assert_eq!(t.faults_met(), tries);
        if surfaces == 2 {
            t.goes_on(1);
        } else {
            t.assert_rests();
        }
        assert_eq!(t.events(), []);
        // A new list is a new chance.
        t.session.shared.faults.lock().unwrap().clear();
        t.session.set_surfaces(t.windows.surfaces.clone());
        t.goes_on(0);
        t.session.release(false);
        assert!(!t.windows.is_shown(0));
    }
}

#[test]
fn a_surface_that_failed_is_still_hidden_at_the_end() {
    let mut t = film().play();
    t.play_until(5);
    assert!(t.windows.is_shown(0));
    t.events();
    t.fail(0, E_FAIL, 1000);
    assert_eq!(t.event(), SessionEvent::SurfaceFailed("0".into()));
    t.session.release(false);
    assert!(!t.windows.is_shown(0));
}

#[test]
fn errors_while_paused_are_tried_again() {
    // While held: a new surface.
    let mut t = film().play();
    t.play_until(5);
    t.session.hold();
    settle();
    t.windows.add(area(100, 0, 164, 36));
    t.fail(1, E_FAIL, 2);
    t.session.set_surfaces(t.windows.surfaces.clone());
    until("a picture", || !t.drawn(1).is_empty());
    assert_eq!(t.drawn(1).last(), t.drawn(0).last());
    t.assert_rests();

    // While the picture is being kept.
    t.events();
    let last = *t.drawn(0).last().unwrap();
    t.fail(0, E_FAIL, 2);
    t.session.release(true);
    assert_eq!(t.event(), SessionEvent::Released);
    assert_eq!(t.faults_met(), 4);
    assert_eq!(t.devices(), 0);
    for i in 0..2 {
        assert_eq!(t.drawn(i).last(), Some(&last));
        assert_eq!(t.history(i).alive, 1);
        assert!(!t.history(i).was_empty);
    }
}

#[test]
fn skipped_last_frame_keeps_its_own_length() {
    // The last frame is too close to be shown at 20 per second, but lasts long.
    let lengths = [50, 50, 10, 600].map(|ms| ms * MS).to_vec();
    let mut film = Film {
        frames: 4,
        lengths,
        ..film()
    };
    film.options.max_fps = Some(20.0);
    let t = film.play();
    t.play_until(3);
    let start = Instant::now();
    t.play_until(4);
    let took = start.elapsed().as_millis();
    assert_eq!(t.drawn(0)[..4], [0, 5, 10, 0]);
    assert!((450..900).contains(&took), "{took} ms");
}
