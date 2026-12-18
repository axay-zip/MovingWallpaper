//! Ways in which the own background was lost once.

use super::*;

const NEW: &str = r"\\?\DISPLAY#NEW";

impl Setup {
    /// The same screen on another port, where Windows gives it a new id.
    fn change_port(&self, from: &str, to: &str) {
        let mut world = self.world.borrow_mut();
        let picture = world.shown.remove(from).unwrap();
        world.shown.insert(to.into(), picture);
    }

    /// Does this once, when `what` has just been done for the `count`th time.
    fn on_step(&self, what: &'static str, count: usize, mut act: impl FnMut(&mut World) + 'static) {
        let world = self.world.clone();
        let mut seen = 0;
        steps::set_hook(move |step| {
            seen += usize::from(step == what);
            if step == what && seen == count {
                act(&mut world.borrow_mut());
            }
        });
    }

    /// The person chooses this when `what` has just been done.
    fn choose_on_step(&self, what: &'static str, count: usize, display: &'static str, name: &str) {
        let picture = self.file(name);
        fs::write(&picture, name).unwrap();
        self.on_step(what, count, move |world| {
            world.shown.insert(display.into(), Some(picture.clone()));
        });
    }
}

// 1. A display with a new id.

#[test]
fn a_display_with_a_new_id_gets_its_own_background_back() {
    let setup = Setup::new();
    let mut background = setup.start();
    background.set_still(A, &setup.file("still.jpg")).unwrap();
    background.set_still(B, &setup.file("still.jpg")).unwrap();
    setup.change_port(A, NEW);
    setup.start().restore().unwrap();
    assert_eq!(setup.shown(NEW), Some(setup.file("a-own.jpg")));
    assert_eq!(setup.shown(B), Some(setup.file("b-own.jpg")));
    // The old id may come back with its still.
    setup.unplug(NEW);
    assert!(setup.saved().exists());
}

#[test]
fn a_display_with_a_new_id_can_get_another_still() {
    let setup = Setup::new();
    let mut background = setup.start();
    background.set_still(A, &setup.file("still.jpg")).unwrap();
    background.set_still(B, &setup.file("still.jpg")).unwrap();
    setup.change_port(A, NEW);
    background
        .set_still(NEW, &setup.file("still2.jpg"))
        .unwrap();
    assert_eq!(setup.content(NEW), "still2.jpg");
    setup.start().restore().unwrap();
    assert_eq!(setup.shown(NEW), Some(setup.file("a-own.jpg")));
}

#[test]
fn an_older_still_is_still_known() {
    let setup = Setup::new();
    let mut background = setup.start();
    background.set_still(B, &setup.file("still.jpg")).unwrap();
    background.set_still(A, &setup.file("still.jpg")).unwrap();
    let first = setup.shown(A);
    background.set_still(A, &setup.file("still2.jpg")).unwrap();
    // Windows remembers the first one for the new id.
    setup.world.borrow_mut().shown.insert(NEW.into(), first);
    background.restore().unwrap();
    assert_eq!(setup.shown(NEW), Some(setup.file("a-own.jpg")));
}

#[test]
fn an_unknown_still_gets_the_original_only_if_there_is_one_answer() {
    for same in [true, false] {
        let setup = Setup::new();
        if same {
            setup.show(B, Some("a-own.jpg"));
        }
        let mut background = setup.start();
        background.set_still(A, &setup.file("still.jpg")).unwrap();
        background.set_still(B, &setup.file("still.jpg")).unwrap();
        let unknown = setup.app().join("stills").join("live-still-1.jpg");
        fs::write(&unknown, "x").unwrap();
        let shown = Some(unknown);
        setup
            .world
            .borrow_mut()
            .shown
            .insert(NEW.into(), shown.clone());
        let result = background.restore();
        assert_eq!(setup.shown(A), Some(setup.file("a-own.jpg")));
        if same {
            assert_eq!(result, Ok(()));
            assert_eq!(setup.shown(NEW), Some(setup.file("a-own.jpg")));
        } else {
            assert_system(result);
            assert_eq!(setup.shown(NEW), shown);
            assert!(setup.saved().exists());
        }
    }
}

/// The older original may still be needed where an older still is shown.
#[test]
fn a_newer_original_does_not_push_out_one_that_is_needed() {
    let setup = Setup::new();
    fs::write(setup.file("new.jpg"), "new").unwrap();
    let mut background = setup.start();
    background.set_still(A, &setup.file("still.jpg")).unwrap();
    let still = setup.shown(A);
    setup.world.borrow_mut().shown.insert(NEW.into(), still);
    setup.show(A, Some("new.jpg"));
    background.set_still(A, &setup.file("still.jpg")).unwrap();
    background.restore().unwrap();
    assert_eq!(setup.shown(A), Some(setup.file("new.jpg")));
    assert_eq!(setup.shown(NEW), Some(setup.file("a-own.jpg")));
}

// 2. Windows says yes and does nothing.

#[test]
fn an_original_that_did_not_come_back_is_not_forgotten() {
    let setup = Setup::new();
    let mut background = setup.start();
    background.set_still(A, &setup.file("still.jpg")).unwrap();
    background.set_still(B, &setup.file("still.jpg")).unwrap();
    setup.world.borrow_mut().ignored = vec![A.into()];
    assert_system(background.restore());
    assert_eq!(setup.shown(B), Some(setup.file("b-own.jpg")));
    assert!(setup.saved().exists());
    setup.world.borrow_mut().ignored.clear();
    setup.start().restore().unwrap();
    setup.assert_all_back();
}

#[test]
fn a_still_that_did_not_appear_is_an_error() {
    let setup = Setup::new();
    setup.world.borrow_mut().ignored = vec![A.into()];
    let mut background = setup.start();
    assert_system(background.set_still(A, &setup.file("still.jpg")));
    assert_eq!(setup.look(), (FIT, BLUE));
    background.restore().unwrap();
    setup.assert_all_back();
}

// 3. The person chooses a background while this is at work.

#[test]
fn a_choice_just_before_the_still_is_the_one_that_comes_back() {
    let setup = Setup::new();
    setup.choose_on_step("read", 1, A, "new.jpg");
    let mut background = setup.start();
    background.set_still(A, &setup.file("still.jpg")).unwrap();
    steps::remove_hook();
    assert_eq!(setup.content(A), "still.jpg");
    background.restore().unwrap();
    assert_eq!(setup.shown(A), Some(setup.file("new.jpg")));
}

/// Windows may show a re-encoded copy of the still, which looks the same as a
/// choice at this very moment. The own background is the one that is not lost.
#[test]
fn a_choice_at_the_moment_after_the_still_cannot_be_told_from_a_copy() {
    let setup = Setup::new();
    setup.choose_on_step("set", 1, A, "new.jpg");
    let mut background = setup.start();
    let _ = background.set_still(A, &setup.file("still.jpg"));
    steps::remove_hook();
    assert_eq!(setup.shown(A), Some(setup.file("new.jpg")));
    background.restore().unwrap();
    setup.assert_all_back();
}

#[test]
fn a_choice_during_the_restore_is_kept() {
    let setup = Setup::new();
    let mut background = setup.start();
    background.set_still(A, &setup.file("still.jpg")).unwrap();
    background.set_still(B, &setup.file("still.jpg")).unwrap();
    // A is done first.
    setup.choose_on_step("set", 1, B, "new.jpg");
    background.restore().unwrap();
    steps::remove_hook();
    assert_eq!(setup.shown(A), Some(setup.file("a-own.jpg")));
    assert_eq!(setup.shown(B), Some(setup.file("new.jpg")));
}

#[test]
fn endless_changes_end_with_an_error() {
    let setup = Setup::new();
    let names = ["a-own.jpg", "b-own.jpg"].map(|n| setup.file(n));
    let world = setup.world.clone();
    let mut count = 0;
    steps::set_hook(move |step| {
        if step == "read" {
            count += 1;
            let picture = Some(names[count % 2].clone());
            world.borrow_mut().shown.insert(A.into(), picture);
        }
    });
    let result = setup.start().set_still(A, &setup.file("still.jpg"));
    steps::remove_hook();
    assert_system(result);
    setup.assert_untouched();
}

/// Read in the instant between the still and the next note on the disk.
#[test]
fn a_picture_whose_origin_is_unknown_is_left_alone_and_told() {
    let setup = Setup::new();
    setup.show(A, None);
    setup.show(B, None);
    let old = setup.file("b-own.jpg");
    setup.world.borrow_mut().comes_back = Some((B.into(), old.clone()));
    steps::set_hook(|step| assert_ne!(step, "set", "stopped on purpose"));
    let stopped = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
        setup.start().set_still(A, &setup.file("still.jpg"))
    }));
    assert!(stopped.is_err());
    assert_system(setup.start().restore());
    assert_eq!(setup.shown(B), Some(old));
    // Told once.
    assert_eq!(setup.start().restore(), Ok(()));
}

// 5. The saved file is gone while a still is up.

#[test]
fn the_last_copy_is_not_deleted_while_a_still_is_up() {
    let setup = Setup::new();
    let mut background = setup.start();
    background.set_still(A, &setup.file("still.jpg")).unwrap();
    fs::remove_file(setup.saved()).unwrap();
    let mut background = setup.start();
    let Err(StillError::System(text)) = background.restore() else {
        panic!("an error")
    };
    assert!(text.contains("\"originals\""), "{text}");
    assert_eq!(setup.files("originals"), 1);
    // Not by a still on another display either.
    background.set_still(B, &setup.file("still.jpg")).unwrap();
    assert_eq!(setup.files("originals"), 2);
    let _ = background.restore();
    let copies = fs::read_dir(setup.app().join("originals")).unwrap();
    let copies = copies.map(|e| fs::read_to_string(e.unwrap().path()).unwrap());
    assert!(copies.into_iter().any(|text| text == "a-own.jpg"));
}

// 9. Originals without an extension.

#[test]
fn the_copy_gets_the_extension_that_its_content_asks_for() {
    for (start, extension) in [
        (&b"\xFF\xD8\xFF\xE0 and more"[..], Some("jpg")),
        (b"\x89PNG\r\n\x1A\n and more", Some("png")),
        (b"GIF89a and more", Some("gif")),
        (b"BM and more", Some("bmp")),
        (b"II*\0 and more", Some("tif")),
        (b"RIFF\0\0\0\0WEBP and more", Some("webp")),
        (b"\0\0\0\x18ftypheic and more", Some("heic")),
        (b"something else", None),
        (b"", None),
    ] {
        let setup = Setup::new();
        let own = setup.file("Wallpaper");
        fs::write(&own, start).unwrap();
        setup.show(A, Some("Wallpaper"));
        setup
            .start()
            .set_still(A, &setup.file("still.jpg"))
            .unwrap();
        fs::remove_file(&own).unwrap();
        setup.start().restore().unwrap();
        let copy = setup.shown(A).unwrap();
        assert_eq!(fs::read(&copy).unwrap(), start);
        assert_eq!(copy.extension().and_then(|e| e.to_str()), extension);
    }
}

// 10. The look belongs to the person as soon as no still is up.

#[test]
fn a_fit_chosen_after_a_restore_that_was_cut_short_is_kept() {
    let setup = Setup::new();
    let mut background = setup.start();
    background.set_still(A, &setup.file("still.jpg")).unwrap();
    let saved = fs::read(setup.saved()).unwrap();
    background.restore().unwrap();
    // As if it had stopped before the saved file was deleted.
    fs::write(setup.saved(), saved).unwrap();
    for look in [(0, BLUE), (FILLED, 7)] {
        (
            setup.world.borrow_mut().position,
            setup.world.borrow_mut().colour,
        ) = look;
        let saved = fs::read(setup.saved()).unwrap();
        setup.start().restore().unwrap();
        assert_eq!(setup.look(), look);
        fs::write(setup.saved(), saved).unwrap();
    }
}

#[test]
fn a_fit_or_colour_chosen_under_the_still_is_kept() {
    let setup = Setup::new();
    let mut background = setup.start();
    background.set_still(A, &setup.file("still.jpg")).unwrap();
    setup.world.borrow_mut().position = 0;
    setup.world.borrow_mut().colour = 7;
    background.restore().unwrap();
    assert_eq!(setup.look(), (0, 7));
}

#[test]
fn a_fit_that_windows_ignores_is_tried_again() {
    let setup = Setup::new();
    let mut background = setup.start();
    background.set_still(A, &setup.file("still.jpg")).unwrap();
    setup.on_step("look", 1, |world| world.position = FILLED);
    assert_system(background.restore());
    steps::remove_hook();
    assert_eq!(setup.shown(A), Some(setup.file("a-own.jpg")));
    setup.start().restore().unwrap();
    setup.assert_all_back();
}

// A still that Windows shows as another file with another content.

impl Setup {
    /// The next still is shown as a re-encoded copy. Returns where.
    fn reencode_next(&self) -> PathBuf {
        fs::write(self.file("cached"), "other").unwrap();
        self.world.borrow_mut().renamed = Some(self.file("cached"));
        self.file("cached")
    }
}

#[test]
fn an_unknown_picture_after_a_still_is_not_taken_for_the_persons() {
    for restart in [false, true] {
        let setup = Setup::new();
        let cached = setup.reencode_next();
        let mut background = setup.start();
        let result = background.set_still(A, &setup.file("still.jpg"));
        assert_system(result);
        assert_eq!(setup.shown(A), Some(cached));
        if restart {
            background = setup.start();
        }
        background.restore().unwrap();
        setup.assert_all_back();
    }
}

#[test]
fn a_choice_after_the_doubtful_still_is_kept() {
    let setup = Setup::new();
    fs::write(setup.file("new.jpg"), "new").unwrap();
    setup.reencode_next();
    let mut background = setup.start();
    assert_system(background.set_still(A, &setup.file("still.jpg")));
    setup.show(A, Some("new.jpg"));
    background.restore().unwrap();
    assert_eq!(setup.shown(A), Some(setup.file("new.jpg")));
    assert_eq!(setup.shown(B), Some(setup.file("b-own.jpg")));
    assert!(!setup.saved().exists());
}

#[test]
fn a_restore_that_windows_silently_refuses_keeps_everything() {
    let setup = Setup::new();
    let cached = setup.reencode_next();
    let mut background = setup.start();
    assert_system(background.set_still(A, &setup.file("still.jpg")));
    setup.world.borrow_mut().ignored.push(A.into());
    assert_system(background.restore());
    assert_eq!(setup.shown(A), Some(cached));
    assert!(setup.saved().exists());
    let originals = setup.files("originals");
    assert!(originals > 0);
    // Not forgotten after a restart either, and it works once Windows does.
    assert_system(setup.start().restore());
    assert_eq!(setup.files("originals"), originals);
    setup.world.borrow_mut().ignored.clear();
    setup.start().restore().unwrap();
    setup.assert_all_back();
}

// A crash right after a still was set leaves a doubt that must not outlive the
// moment in which it was seen to be a still of ours.

impl Setup {
    /// Sets a still on `display` and stops for good right after Windows did it.
    fn crash_after_the_set(&self, display: &str) {
        steps::set_hook(|what| {
            if what == "set" {
                std::panic::resume_unwind(Box::new("stopped on purpose"));
            }
        });
        let mut background = self.start();
        let ended = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
            let _ = background.set_still(display, &self.file("still.jpg"));
        }));
        steps::remove_hook();
        assert!(ended.is_err());
        assert!(is_still(&self.shown(display).unwrap()));
    }
}

#[test]
fn a_choice_after_a_crash_and_another_still_is_kept() {
    let setup = Setup::new();
    fs::write(setup.file("new.jpg"), "new").unwrap();
    setup.crash_after_the_set(A);
    let mut background = setup.start();
    background.set_still(B, &setup.file("still.jpg")).unwrap();
    setup.show(A, Some("new.jpg"));
    background.restore().unwrap();
    assert_eq!(setup.shown(A), Some(setup.file("new.jpg")));
    assert_eq!(setup.shown(B), Some(setup.file("b-own.jpg")));
}

#[test]
fn a_choice_after_a_crash_is_saved_by_the_next_still() {
    let setup = Setup::new();
    fs::write(setup.file("new.jpg"), "new").unwrap();
    setup.crash_after_the_set(A);
    let mut background = setup.start();
    background.set_still(B, &setup.file("still.jpg")).unwrap();
    setup.show(A, Some("new.jpg"));
    background.set_still(A, &setup.file("still2.jpg")).unwrap();
    background.restore().unwrap();
    assert_eq!(setup.shown(A), Some(setup.file("new.jpg")));
    assert_eq!(setup.shown(B), Some(setup.file("b-own.jpg")));
}
