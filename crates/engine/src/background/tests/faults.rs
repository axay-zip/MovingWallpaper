//! Stops after every single call of the backend and every change of a file,
//! and changes the background as a person would at each of these moments.

use std::panic::{AssertUnwindSafe, catch_unwind};

use super::*;

/// What the person has before anything happens.
#[derive(Debug, Clone, Copy)]
struct Start {
    displays: &'static [(&'static str, Option<&'static str>)],
    /// Virtual desktops, all with the picture of the first display.
    desktops: usize,
    changes_all: bool,
    /// Windows shows every still as another file with another content.
    reencoded: bool,
}

const ONE: Start = Start {
    displays: &[(A, Some("a-own.jpg"))],
    desktops: 1,
    changes_all: false,
    reencoded: false,
};

const STARTS: [Start; 8] = [
    ONE,
    Start {
        displays: &[(A, None)],
        ..ONE
    },
    Start {
        displays: &[(A, Some("a-own.jpg")), (B, Some("b-own.jpg"))],
        ..ONE
    },
    Start {
        displays: &[(A, None), (B, None)],
        ..ONE
    },
    Start {
        displays: &[(A, None), (B, Some("b-own.jpg"))],
        ..ONE
    },
    Start { desktops: 2, ..ONE },
    Start {
        desktops: 2,
        changes_all: true,
        ..ONE
    },
    Start {
        reencoded: true,
        ..ONE
    },
];

#[derive(Debug, Clone, Copy, PartialEq)]
enum Work {
    /// Also a second still on the first display.
    SetStills,
    Restore,
}

const WORKS: [Work; 2] = [Work::SetStills, Work::Restore];

impl Start {
    /// Ready for the work to begin.
    fn make(&self, work: Work) -> Setup {
        let setup = Setup::new();
        fs::write(setup.file("new.jpg"), "new").unwrap();
        setup.world.borrow_mut().shown.clear();
        for (display, name) in self.displays {
            setup.show(display, *name);
        }
        let picture = self.displays[0].1.map_or(PathBuf::new(), |n| setup.file(n));
        let mut world = setup.world.borrow_mut();
        world.desktops = vec![Some(picture); self.desktops];
        world.changes_all = self.changes_all;
        drop(world);
        if work == Work::Restore {
            self.set_stills(&setup);
        }
        setup
    }

    fn set_stills(&self, setup: &Setup) {
        let mut background = setup.start();
        for (display, _) in self.displays.iter().chain(&self.displays[..1]) {
            if self.reencoded {
                fs::write(setup.file("cached"), "other").unwrap();
                setup.world.borrow_mut().renamed = Some(setup.file("cached"));
            }
            let _ = background.set_still(display, &setup.file("still.jpg"));
        }
    }

    fn run(&self, setup: &Setup, work: Work) {
        match work {
            Work::SetStills => self.set_stills(setup),
            Work::Restore => {
                let _ = setup.start().restore();
            }
        }
    }

    /// All steps of the work, if nothing comes in between.
    fn steps(&self, work: Work) -> Vec<&'static str> {
        let setup = self.make(work);
        let steps = Rc::new(RefCell::new(Vec::new()));
        let list = steps.clone();
        steps::set_hook(move |what| list.borrow_mut().push(what));
        self.run(&setup, work);
        steps::remove_hook();
        steps.take()
    }
}

impl Setup {
    /// Does the work and stops for good after this many steps, like a crash.
    /// `act` is called at step `at`. Steps are counted from 0.
    fn run_with(
        &self,
        (start, work): (&Start, Work),
        stop: Option<usize>,
        at: Option<usize>,
        act: impl Fn(&mut World) + 'static,
    ) {
        let world = self.world.clone();
        let mut count = 0;
        steps::set_hook(move |_| {
            if at == Some(count) {
                act(&mut world.borrow_mut());
            }
            if stop == Some(count) {
                // Like a panic, but without a message.
                std::panic::resume_unwind(Box::new("stopped on purpose"));
            }
            count += 1;
        });
        let ended = catch_unwind(AssertUnwindSafe(|| start.run(self, work)));
        steps::remove_hook();
        // Only our stills are shown as another file, not what comes later.
        self.world.borrow_mut().renamed = None;
        if let Err(reason) = ended {
            let on_purpose = reason.downcast_ref() == Some(&"stopped on purpose");
            assert!(on_purpose, "the work itself panicked");
        }
    }

    #[track_caller]
    fn assert_shows(&self, display: &str, name: Option<&str>, context: &str) {
        let shown = self.shown(display);
        let right = match (name, &shown) {
            (Some(name), shown) => *shown == Some(self.file(name)),
            (None, None) => true,
            // A picture in the plain colour.
            (None, Some(path)) => is_in(path, ORIGINALS),
        };
        assert!(right, "{context}: {display} shows {shown:?}");
    }

    #[track_caller]
    fn assert_no_still(&self, context: &str) {
        let world = self.world.borrow();
        let all = world.shown.values().chain(&world.desktops).flatten();
        assert_eq!(all.filter(|p| is_still(p)).count(), 0, "{context}");
    }
}

#[test]
fn stopping_at_any_moment_loses_nothing() {
    for start in &STARTS {
        for work in WORKS {
            let count = start.steps(work).len();
            assert!(count > 10);
            for stop in 0..count {
                let context = format!("{start:?} {work:?} stopped after {stop} of {count}");
                let setup = start.make(work);
                setup.run_with((start, work), Some(stop), None, |_| {});
                let result = setup.start().restore();
                assert_eq!(result, Ok(()), "{context}");
                for (display, name) in start.displays {
                    setup.assert_shows(display, *name, &context);
                }
                assert_eq!(setup.look(), (FIT, BLUE), "{context}");
                setup.assert_no_still(&context);
                let picture = start.displays[0].1.map(|n| setup.file(n));
                // Windows names one picture per desktop, so this says nothing
                // about two displays.
                for i in 0..start.desktops * usize::from(start.displays.len() == 1) {
                    if let Some(picture) = &picture {
                        assert_eq!(setup.on_desktop(i).as_ref(), Some(picture), "{context}");
                    }
                }
                assert_eq!(setup.files("stills"), 0, "{context}");
            }
        }
    }
}

/// The only moment at which a choice can be lost: after the last read, before
/// the change that follows at once. Windows has no way to do both in one.
fn is_the_instant(steps: &[&str], at: usize, change: &str) -> bool {
    steps[at] == "read" && steps.get(at + 1) == Some(&change)
}

/// The other one, for a display with the plain colour while another display
/// gets a still: until the look right after the change. See
/// `doubt_plain_displays`.
fn is_the_plain_instant(steps: &[&str], at: usize) -> bool {
    let set = steps[..=at].iter().rposition(|s| *s == "set");
    set.is_some_and(|set| !steps[set..=at].contains(&"read"))
}

/// The same for any display, right after a still was set: what Windows shows
/// then cannot be told from a copy of the still, until the look after it is
/// written. See `Doubt`.
fn is_after_the_set(steps: &[&str], at: usize) -> bool {
    let set = steps[..=at].iter().rposition(|s| *s == "set");
    set.is_some_and(|set| !steps[set + 1..=at].contains(&"file"))
}

/// And just before it, after the file that tells that a still is coming: a
/// crash then would show a choice like a copy of the still.
fn is_before_the_set(steps: &[&str], at: usize) -> bool {
    let next = steps[at + 1..].iter().position(|s| *s == "set");
    let (before, after) = (&steps[..=at], next.map(|n| &steps[at + 1..at + 1 + n]));
    before.contains(&"file") && after.is_some_and(|between| !between.contains(&"file"))
}

/// With a crash in between, a choice cannot be told from a copy of the still
/// from the moment of the first look of a try until the file after the set is
/// written, as the file before the set says that a copy may be shown. Whether
/// a stop at `stop` is within this, for a choice at `at`.
fn is_lost_with_a_crash(steps: &[&str], at: usize, stop: usize) -> bool {
    let mut start = 0;
    for set in (0..steps.len()).filter(|&i| steps[i] == "set") {
        let before = steps[..set].iter().rposition(|s| *s == "file");
        // The end of the run of files after the set.
        let end = (set + 1..steps.len())
            .find(|&i| steps[i] == "file" && steps.get(i + 1) != Some(&"file"));
        let first_read = (start..set).find(|&i| steps[i] == "read");
        let (Some(before), Some(end), Some(first_read)) = (before, end, first_read) else {
            return false;
        };
        if first_read <= at && (before..end).contains(&stop) {
            return true;
        }
        start = end + 1;
    }
    false
}

/// Runs the work with a change by the person at every moment, and each of
/// these again with a stop right then and some steps later.
fn with_changes(
    changes: &[(&'static str, &'static str)],
    act: impl Fn(&Setup, &'static str, &mut World) + Copy + Send + 'static,
    check: impl Fn(&Setup, &'static str, &str) + Copy + Send,
) {
    // The hook belongs to its thread, so they do not get in each other's way.
    std::thread::scope(|scope| {
        for start in &STARTS {
            for work in WORKS {
                for &(display, followed_by) in changes {
                    if start.displays.iter().any(|(d, _)| *d == display) {
                        scope.spawn(move || {
                            with_change(start, work, (display, followed_by), act, check);
                        });
                    }
                }
            }
        }
    });
}

fn with_change(
    start: &Start,
    work: Work,
    (display, followed_by): (&'static str, &'static str),
    act: impl Fn(&Setup, &'static str, &mut World) + Copy + 'static,
    check: impl Fn(&Setup, &'static str, &str),
) {
    let steps = start.steps(work);
    let plain = work == Work::SetStills && start.displays.contains(&(display, None));
    let others = start.displays.len() > 1;
    for at in 0..steps.len() {
        let instant = is_the_instant(&steps, at, followed_by)
            || (plain && others && is_the_plain_instant(&steps, at))
            || (work == Work::SetStills
                && (is_after_the_set(&steps, at) || is_before_the_set(&steps, at)));
        for later in [None, Some(0), Some(1), Some(5)] {
            let context = format!("{start:?} {work:?} {display} at {at}, {later:?}");
            let setup = Rc::new(start.make(work));
            let person = setup.clone();
            let stop = later.map(|later| at + later);
            let crash = work == Work::SetStills
                && stop.is_some_and(|stop| is_lost_with_a_crash(&steps, at, stop));
            setup.run_with((start, work), stop, Some(at), move |world| {
                act(&person, display, world);
            });
            let _ = setup.start().restore();
            if !instant && !crash {
                check(&setup, display, &context);
            }
            // What is behind is put back when it is in front.
            for desktop in 1..start.desktops {
                setup.switch_to(desktop);
                let _ = setup.start().restore();
            }
            setup.assert_no_still(&context);
        }
    }
}

#[test]
fn the_newest_picture_is_never_lost() {
    with_changes(
        &[(A, "set"), (B, "set")],
        |setup, display, world| {
            let picture = Some(setup.file("new.jpg"));
            world.shown.insert(display.into(), picture.clone());
            let front = world.front;
            if display == A && !world.desktops.is_empty() {
                world.desktops[front] = picture;
            }
        },
        |setup, display, context| setup.assert_shows(display, Some("new.jpg"), context),
    );
}

#[test]
fn the_newest_fit_and_colour_are_never_lost() {
    with_changes(
        &[(A, "look")],
        |_, _, world| (world.position, world.colour) = (0, 7),
        |setup, _, context| assert_eq!(setup.look(), (0, 7), "{context}"),
    );
}

/// After a crash and a new start, the first look settles what was in doubt.
/// A choice made after that is the person's, however far the work got.
#[test]
fn a_choice_after_a_crash_and_a_restart_is_kept() {
    for start in &STARTS {
        for work in WORKS {
            let count = start.steps(work).len();
            for stop in 0..count {
                let context = format!("{start:?} {work:?} stopped after {stop} of {count}");
                let setup = start.make(work);
                setup.run_with((start, work), Some(stop), None, |_| {});
                let (display, _) = start.displays[0];
                let mut background = setup.start();
                // Another display if there is one, as its still settles this.
                let (other, _) = start.displays[start.displays.len() - 1];
                let _ = background.set_still(other, &setup.file("still.jpg"));
                let picture = Some(setup.file("new.jpg"));
                let mut world = setup.world.borrow_mut();
                world.shown.insert(display.into(), picture.clone());
                let front = world.front;
                if !world.desktops.is_empty() {
                    world.desktops[front] = picture;
                }
                drop(world);
                let _ = background.restore();
                setup.assert_shows(display, Some("new.jpg"), &context);
            }
        }
    }
}
