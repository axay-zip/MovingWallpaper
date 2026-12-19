use std::cell::RefCell;
use std::fs;
use std::rc::Rc;

use tempfile::TempDir;

use super::*;

const A: &str = r"\\?\DISPLAY#AAA";
const B: &str = r"\\?\DISPLAY#BBB";
const FIT: i32 = 3;
const FILLED: i32 = 4;
const BLUE: u32 = 0x00FF_0000;

/// What the pretended Windows knows and does.
#[derive(Default)]
struct World {
    shown: BTreeMap<String, Option<PathBuf>>,
    position: i32,
    colour: u32,
    /// Seen together with the pictures.
    sign: Option<StillError>,
    /// Displays whose background cannot be set.
    stuck: Vec<String>,
    /// Displays where setting succeeds but changes nothing.
    ignored: Vec<String>,
    look_is_stuck: bool,
    /// Every picture or colour set, in order.
    sets: Vec<(String, Option<PathBuf>)>,
    looks: u32,
    /// The saved file, if each `set` is to check that it exists.
    must_exist: Option<PathBuf>,
    /// Setting any picture brings back this old one on a display without one,
    /// as turning the background on again may do.
    comes_back: Option<(String, PathBuf)>,
    /// Windows names the next picture by a path of its own.
    renamed: Option<PathBuf>,
    /// The picture of each virtual desktop, if there are several. An empty
    /// path is the plain colour.
    desktops: Vec<Option<PathBuf>>,
    desktops_unknown: bool,
    /// Which one is in front, so that `shown` is about it.
    front: usize,
    /// Setting a picture changes all virtual desktops, not just the front one.
    /// Nobody knows yet which of the two Windows does.
    changes_all: bool,
}

#[derive(Clone)]
struct Fake(Rc<RefCell<World>>);

impl Backend for Fake {
    fn read(&self) -> Result<Reading, StillError> {
        let world = self.0.borrow();
        let reading = Reading {
            now: Original {
                per_display: world.shown.clone(),
                position: world.position,
                colour: world.colour,
            },
            refusal: world.sign.clone(),
        };
        drop(world);
        steps::step("read");
        Ok(reading)
    }

    fn set(&mut self, display: &str, image: Option<&Path>) -> Result<(), StillError> {
        let mut world = self.0.borrow_mut();
        if let Some(file) = &world.must_exist {
            let text = fs::read_to_string(file).expect("the original is saved first");
            assert!(text.contains("own.jpg"));
        }
        if world.stuck.iter().any(|d| d == display) {
            return Err(StillError::System("It is stuck".into()));
        }
        world
            .sets
            .push((display.into(), image.map(Path::to_path_buf)));
        if world.ignored.iter().any(|d| d == display) {
            return Ok(());
        }
        match image {
            Some(path) => {
                assert!(path.is_file(), "Windows is given a file that exists");
                let name = world.renamed.take().unwrap_or(path.into());
                world.shown.insert(display.into(), Some(name));
                if let Some((other, old)) = world.comes_back.take() {
                    world.shown.insert(other, Some(old));
                }
            }
            // Windows can only turn off all pictures at once.
            None => world.shown.values_mut().for_each(|p| *p = None),
        }
        let named = Some(image.map_or(PathBuf::new(), Path::to_path_buf));
        let (front, all) = (world.front, world.changes_all);
        for (i, desktop) in world.desktops.iter_mut().enumerate() {
            if all || i == front {
                *desktop = named.clone();
            }
        }
        drop(world);
        steps::step("set");
        Ok(())
    }

    fn set_look(&mut self, position: i32, colour: u32) -> Result<(), StillError> {
        let mut world = self.0.borrow_mut();
        if world.look_is_stuck {
            return Err(StillError::System("It is stuck".into()));
        }
        world.looks += 1;
        (world.position, world.colour) = (position, colour);
        drop(world);
        steps::step("look");
        Ok(())
    }

    fn desktops(&self) -> Option<Vec<Option<PathBuf>>> {
        let world = self.0.borrow();
        let desktops = (!world.desktops_unknown).then(|| world.desktops.clone());
        drop(world);
        steps::step("desktops");
        desktops
    }
}

struct Setup {
    folder: TempDir,
    world: Rc<RefCell<World>>,
}

impl Setup {
    /// Two displays with a picture each, and stills to set.
    fn new() -> Self {
        let setup = Setup {
            folder: tempfile::tempdir().unwrap(),
            world: Rc::default(),
        };
        for name in ["a-own.jpg", "b-own.jpg", "still.jpg", "still2.jpg"] {
            fs::write(setup.file(name), name).unwrap();
        }
        setup.show(A, Some("a-own.jpg"));
        setup.show(B, Some("b-own.jpg"));
        setup.world.borrow_mut().position = FIT;
        setup.world.borrow_mut().colour = BLUE;
        setup
    }

    fn file(&self, name: &str) -> PathBuf {
        self.folder.path().join(name)
    }

    fn app(&self) -> PathBuf {
        self.file("app")
    }

    fn saved(&self) -> PathBuf {
        self.app().join("background.json")
    }

    /// Starts the app, as after a crash or a restart.
    fn start(&self) -> Background<Fake> {
        Background::new(Fake(self.world.clone()), &self.app())
    }

    /// The person chooses a background.
    fn show(&self, display: &str, name: Option<&str>) {
        let path = name.map(|n| self.file(n));
        self.world.borrow_mut().shown.insert(display.into(), path);
    }

    fn unplug(&self, display: &str) -> Option<PathBuf> {
        self.world.borrow_mut().shown.remove(display).unwrap()
    }

    fn shown(&self, display: &str) -> Option<PathBuf> {
        self.world.borrow().shown[display].clone()
    }

    fn content(&self, display: &str) -> String {
        fs::read_to_string(self.shown(display).expect("a picture")).unwrap()
    }

    fn look(&self) -> (i32, u32) {
        let world = self.world.borrow();
        (world.position, world.colour)
    }

    fn files(&self, folder: &str) -> usize {
        fs::read_dir(self.app().join(folder)).map_or(0, |d| d.count())
    }

    #[track_caller]
    fn assert_untouched(&self) {
        assert_eq!(self.world.borrow().sets, []);
        assert_eq!(self.world.borrow().looks, 0);
    }

    /// Everything is as `new` made it, and nothing of ours is left.
    #[track_caller]
    fn assert_all_back(&self) {
        assert_eq!(self.shown(A), Some(self.file("a-own.jpg")));
        assert_eq!(self.shown(B), Some(self.file("b-own.jpg")));
        assert_eq!(self.look(), (FIT, BLUE));
        assert!(!self.saved().exists());
        assert_eq!((self.files("stills"), self.files("originals")), (0, 0));
    }
}

/// An error in plain words, without a path in it.
#[track_caller]
fn assert_system(result: Result<(), StillError>) {
    match result {
        Err(StillError::System(text)) => assert!(text.contains(' ') && !text.contains('\\')),
        other => panic!("{other:?}"),
    }
}

#[test]
fn original_saved_before_first_change() {
    let setup = Setup::new();
    setup.world.borrow_mut().must_exist = Some(setup.saved());
    let mut background = setup.start();
    background.set_still(A, &setup.file("still.jpg")).unwrap();
    assert_eq!(setup.content(A), "still.jpg");
    assert_eq!(setup.look(), (FILLED, BLUE));
    assert_eq!(setup.shown(B), Some(setup.file("b-own.jpg")));
}

#[test]
fn nothing_changes_if_the_original_cannot_be_saved() {
    let setup = Setup::new();
    // A file sits where the app's folder must be.
    fs::write(setup.app(), "x").unwrap();
    assert_system(setup.start().set_still(A, &setup.file("still.jpg")));
    setup.assert_untouched();

    // The picture can be copied, but the file with the facts not be written.
    fs::remove_file(setup.app()).unwrap();
    fs::create_dir_all(setup.app().join("background.json.tmp")).unwrap();
    assert_system(setup.start().set_still(A, &setup.file("still.jpg")));
    setup.assert_untouched();
    assert_eq!((setup.files("stills"), setup.files("originals")), (0, 0));
}

#[test]
fn a_picture_that_cannot_be_copied_is_left_alone() {
    let setup = Setup::new();
    fs::remove_file(setup.file("a-own.jpg")).unwrap();
    assert_system(setup.start().set_still(A, &setup.file("still.jpg")));
    setup.assert_untouched();
    assert!(!setup.saved().exists());
}

#[test]
fn second_still_never_replaces_original() {
    let setup = Setup::new();
    let mut background = setup.start();
    background.set_still(A, &setup.file("still.jpg")).unwrap();
    let first = setup.shown(A);
    background.set_still(A, &setup.file("still2.jpg")).unwrap();
    // A new name, because Windows caches by name, and the old file is gone.
    assert_ne!(setup.shown(A), first);
    assert_eq!(setup.content(A), "still2.jpg");
    assert_eq!(setup.files("stills"), 1);
    // Not even after a restart, or when another display joins.
    let mut background = setup.start();
    background.set_still(A, &setup.file("still.jpg")).unwrap();
    background.set_still(B, &setup.file("still.jpg")).unwrap();
    background.restore().unwrap();
    setup.assert_all_back();
}

#[test]
fn restore_puts_back_each_display() {
    let setup = Setup::new();
    let mut background = setup.start();
    background.set_still(A, &setup.file("still.jpg")).unwrap();
    background.set_still(B, &setup.file("still2.jpg")).unwrap();
    assert_eq!(setup.content(A), "still.jpg");
    assert_eq!(setup.content(B), "still2.jpg");
    background.restore().unwrap();
    setup.assert_all_back();
}

#[test]
fn restoring_twice_is_harmless() {
    let setup = Setup::new();
    let mut background = setup.start();
    background.restore().unwrap();
    setup.assert_untouched();
    background.set_still(A, &setup.file("still.jpg")).unwrap();
    background.restore().unwrap();
    let count = || (setup.world.borrow().sets.len(), setup.world.borrow().looks);
    assert_eq!(count(), (2, 2));
    background.restore().unwrap();
    setup.start().restore().unwrap();
    assert_eq!(count(), (2, 2));
    setup.assert_all_back();
}

#[test]
fn users_own_change_is_kept() {
    let setup = Setup::new();
    fs::write(setup.file("new.jpg"), "new").unwrap();
    let mut background = setup.start();
    background.set_still(A, &setup.file("still.jpg")).unwrap();
    background.set_still(B, &setup.file("still.jpg")).unwrap();
    setup.show(A, Some("new.jpg"));
    background.restore().unwrap();
    assert_eq!(setup.shown(A), Some(setup.file("new.jpg")));
    assert_eq!(setup.shown(B), Some(setup.file("b-own.jpg")));
    // The position counts for all displays, so it is the person's now.
    assert_eq!(setup.look(), (FILLED, BLUE));
    assert!(!setup.saved().exists());
}

#[test]
fn a_still_after_the_users_own_change_saves_that_change() {
    let setup = Setup::new();
    fs::write(setup.file("new.jpg"), "new").unwrap();
    let mut background = setup.start();
    background.set_still(A, &setup.file("still.jpg")).unwrap();
    setup.show(A, Some("new.jpg"));
    setup.world.borrow_mut().position = 0;
    background.set_still(A, &setup.file("still.jpg")).unwrap();
    assert_eq!(setup.content(A), "still.jpg");
    background.restore().unwrap();
    assert_eq!(setup.shown(A), Some(setup.file("new.jpg")));
    assert_eq!(setup.look(), (0, BLUE));
}

#[test]
fn restore_after_crash() {
    let setup = Setup::new();
    let mut background = setup.start();
    background.set_still(A, &setup.file("still.jpg")).unwrap();
    background.set_still(B, &setup.file("still.jpg")).unwrap();
    assert_eq!(setup.content(A), "still.jpg");
    std::mem::forget(background);
    setup.start().restore().unwrap();
    setup.assert_all_back();
}

#[test]
fn a_restore_cut_short_is_finished_later() {
    let setup = Setup::new();
    let mut background = setup.start();
    background.set_still(A, &setup.file("still.jpg")).unwrap();
    background.set_still(B, &setup.file("still.jpg")).unwrap();
    assert!(setup.saved().exists());
    // One display is back already, which is not the person's own change.
    setup.show(A, Some("a-own.jpg"));
    setup.start().restore().unwrap();
    setup.assert_all_back();
}

#[test]
fn one_failing_display_does_not_stop_the_others() {
    let setup = Setup::new();
    let mut background = setup.start();
    background.set_still(A, &setup.file("still.jpg")).unwrap();
    background.set_still(B, &setup.file("still.jpg")).unwrap();
    setup.world.borrow_mut().stuck = vec![A.into()];
    assert_system(background.restore());
    assert_eq!(setup.shown(B), Some(setup.file("b-own.jpg")));
    assert!(setup.saved().exists());
    setup.world.borrow_mut().stuck.clear();
    setup.start().restore().unwrap();
    setup.assert_all_back();
}

#[test]
fn a_look_that_fails_is_put_back_later() {
    let setup = Setup::new();
    let mut background = setup.start();
    background.set_still(A, &setup.file("still.jpg")).unwrap();
    setup.world.borrow_mut().look_is_stuck = true;
    assert_system(background.restore());
    assert_eq!(setup.shown(A), Some(setup.file("a-own.jpg")));
    setup.world.borrow_mut().look_is_stuck = false;
    // Not even a still in between makes it forget.
    background.set_still(A, &setup.file("still.jpg")).unwrap();
    background.restore().unwrap();
    setup.assert_all_back();
}

#[test]
fn solid_colour_is_restored() {
    let setup = Setup::new();
    setup.show(A, None);
    setup.show(B, None);
    let mut background = setup.start();
    background.set_still(A, &setup.file("still.jpg")).unwrap();
    background.set_still(B, &setup.file("still.jpg")).unwrap();
    assert_eq!(setup.content(B), "still.jpg");
    setup.start().restore().unwrap();
    assert_eq!((setup.shown(A), setup.shown(B)), (None, None));
    assert_eq!(setup.look(), (FIT, BLUE));
    assert!(!setup.saved().exists());
}

#[test]
fn a_picture_that_comes_back_by_itself_is_not_the_users_change() {
    for still_on_both in [false, true] {
        let setup = Setup::new();
        setup.show(A, None);
        setup.show(B, None);
        let old = setup.file("b-own.jpg");
        setup.world.borrow_mut().comes_back = Some((B.into(), old.clone()));
        let mut background = setup.start();
        background.set_still(A, &setup.file("still.jpg")).unwrap();
        assert_eq!(setup.shown(B), Some(old));
        if still_on_both {
            background.set_still(B, &setup.file("still.jpg")).unwrap();
        }
        setup.start().restore().unwrap();
        assert_eq!((setup.shown(A), setup.shown(B)), (None, None));
        assert_eq!(setup.look(), (FIT, BLUE));
    }
}

#[test]
fn a_still_that_windows_names_differently_is_still_ours() {
    let setup = Setup::new();
    fs::write(setup.file("cached"), "still.jpg").unwrap();
    setup.world.borrow_mut().renamed = Some(setup.file("cached"));
    let mut background = setup.start();
    background.set_still(A, &setup.file("still.jpg")).unwrap();
    assert_eq!(setup.shown(A), Some(setup.file("cached")));
    setup.world.borrow_mut().renamed = Some(setup.file("cached"));
    background.set_still(A, &setup.file("still.jpg")).unwrap();
    setup.start().restore().unwrap();
    setup.assert_all_back();
}

#[test]
fn a_colour_beside_a_picture_does_not_turn_the_picture_off() {
    let setup = Setup::new();
    setup.show(A, None);
    let mut background = setup.start();
    background.set_still(A, &setup.file("still.jpg")).unwrap();
    background.restore().unwrap();
    assert_eq!(setup.shown(B), Some(setup.file("b-own.jpg")));
    // A picture in the one colour. Bitmaps store blue, green, red.
    let bitmap = fs::read(setup.shown(A).expect("a picture")).unwrap();
    assert!(bitmap.starts_with(b"BM"));
    assert_eq!(&bitmap[54..57], &[255, 0, 0]);
    // Windows still needs it, so it stays whatever happens.
    background.restore().unwrap();
    background.set_still(B, &setup.file("still.jpg")).unwrap();
    background.restore().unwrap();
    assert!(setup.shown(A).unwrap().exists());
}

#[test]
fn slideshow_is_refused() {
    let setup = Setup::new();
    for reason in [StillError::Slideshow, StillError::Spotlight] {
        setup.world.borrow_mut().sign = Some(reason.clone());
        let mut background = setup.start();
        let result = background.set_still(A, &setup.file("still.jpg"));
        assert_eq!(result, Err(reason));
        assert_eq!(background.restore(), Ok(()));
    }
    setup.assert_untouched();
    assert!(!setup.saved().exists());
}

#[test]
fn a_slideshow_chosen_meanwhile_is_left_alone() {
    for sign in [StillError::Slideshow, StillError::Spotlight] {
        let setup = Setup::new();
        let mut background = setup.start();
        background.set_still(A, &setup.file("still.jpg")).unwrap();
        let sets = setup.world.borrow().sets.len();
        setup.world.borrow_mut().sign = Some(sign);
        setup.show(A, Some("b-own.jpg"));
        assert_eq!(background.restore(), Ok(()));
        assert_eq!(setup.world.borrow().sets.len(), sets);
        assert!(!setup.saved().exists());
    }
}

/// Both are guesses, and the still is plain to see.
#[test]
fn a_sign_of_spotlight_does_not_keep_our_still_up() {
    for sign in [StillError::Slideshow, StillError::Spotlight] {
        let setup = Setup::new();
        let mut background = setup.start();
        background.set_still(A, &setup.file("still.jpg")).unwrap();
        setup.world.borrow_mut().sign = Some(sign);
        assert_eq!(background.restore(), Ok(()));
        setup.assert_all_back();
    }
}

#[test]
fn an_unknown_display_is_an_error_for_it_alone() {
    let setup = Setup::new();
    let mut background = setup.start();
    assert_system(background.set_still("other", &setup.file("still.jpg")));
    setup.assert_untouched();
    background.set_still(A, &setup.file("still.jpg")).unwrap();
    assert_eq!(setup.content(A), "still.jpg");
}

#[test]
fn our_own_still_is_never_saved_as_the_original() {
    let setup = Setup::new();
    let mut background = setup.start();
    background.set_still(A, &setup.file("still.jpg")).unwrap();
    let shown = setup.shown(A);
    assert!(setup.saved().exists());
    fs::remove_file(setup.saved()).unwrap();
    let mut background = setup.start();
    assert_system(background.set_still(A, &setup.file("still2.jpg")));
    // Not even when the app has got another folder.
    let mut other = Background::new(Fake(setup.world.clone()), &setup.file("other"));
    assert_system(other.set_still(A, &setup.file("still2.jpg")));
    assert_eq!(setup.shown(A), shown);
    // It cannot be put back either, and that is said.
    assert_system(background.restore());
}

#[test]
fn an_unreadable_file_is_kept_and_stops_new_stills() {
    let setup = Setup::new();
    let mut background = setup.start();
    background.set_still(A, &setup.file("still.jpg")).unwrap();
    let originals = setup.files("originals");
    assert_eq!(originals, 1);
    fs::write(setup.saved(), "{ broken").unwrap();
    let mut background = setup.start();
    assert_system(background.set_still(B, &setup.file("still.jpg")));
    assert_eq!(setup.shown(B), Some(setup.file("b-own.jpg")));
    assert_system(background.restore());
    let backup = setup.app().join("background.json.broken");
    assert_eq!(fs::read_to_string(&backup).unwrap(), "{ broken");
    // From now on stills are possible where the own background is shown.
    background.set_still(B, &setup.file("still.jpg")).unwrap();
    // The copy of the first original may be the only one left.
    assert_eq!(setup.files("originals"), originals + 1);

    // A second broken file does not replace the first.
    fs::write(setup.saved(), "{ again").unwrap();
    assert_system(setup.start().restore());
    assert_eq!(fs::read_to_string(&backup).unwrap(), "{ broken");
}

#[test]
fn a_deleted_or_overwritten_original_comes_from_the_copy() {
    for overwritten in [false, true] {
        let setup = Setup::new();
        let mut background = setup.start();
        background.set_still(A, &setup.file("still.jpg")).unwrap();
        let own = setup.file("a-own.jpg");
        if overwritten {
            // As many bytes as before.
            fs::write(&own, "x-own.jpg").unwrap();
        } else {
            fs::remove_file(&own).unwrap();
        }
        background.restore().unwrap();
        assert_ne!(setup.shown(A), Some(own));
        assert_eq!(setup.content(A), "a-own.jpg");

        // Windows needs the copy from now on, also after a restart, another
        // still and while the display is unplugged.
        let mut background = setup.start();
        background.set_still(A, &setup.file("still.jpg")).unwrap();
        background.restore().unwrap();
        assert_eq!(setup.content(A), "a-own.jpg");
        let copy = setup.unplug(A).unwrap();
        background.set_still(B, &setup.file("still.jpg")).unwrap();
        background.restore().unwrap();
        assert!(copy.exists());

        // Once the person has chosen something else, it can go.
        setup.show(A, Some("still.jpg"));
        background.set_still(B, &setup.file("still.jpg")).unwrap();
        background.restore().unwrap();
        assert!(!copy.exists());
        assert!(!setup.saved().exists());
    }
}

#[test]
fn an_unplugged_display_keeps_its_original() {
    let setup = Setup::new();
    let mut background = setup.start();
    background.set_still(A, &setup.file("still.jpg")).unwrap();
    background.set_still(B, &setup.file("still.jpg")).unwrap();
    assert_eq!(setup.content(B), "still.jpg");
    let still = setup.unplug(B);
    background.restore().unwrap();
    assert_eq!(setup.shown(A), Some(setup.file("a-own.jpg")));
    assert_eq!(setup.look(), (FIT, BLUE));
    assert!(still.as_ref().unwrap().exists());

    // Meanwhile the person chooses another position, which must last.
    setup.world.borrow_mut().position = 0;
    setup.world.borrow_mut().shown.insert(B.into(), still);
    setup.start().restore().unwrap();
    assert_eq!(setup.shown(B), Some(setup.file("b-own.jpg")));
    assert_eq!(setup.look(), (0, BLUE));
    assert!(!setup.saved().exists());
}

#[test]
fn a_still_that_fails_leaves_a_known_original() {
    let setup = Setup::new();
    setup.world.borrow_mut().stuck = vec![A.into()];
    let mut background = setup.start();
    assert_system(background.set_still(A, &setup.file("still.jpg")));
    // The person picks something else before it works.
    fs::write(setup.file("new.jpg"), "new").unwrap();
    setup.show(A, Some("new.jpg"));
    setup.world.borrow_mut().position = 1;
    setup.world.borrow_mut().stuck.clear();
    background.set_still(A, &setup.file("still.jpg")).unwrap();
    background.restore().unwrap();
    assert_eq!(setup.shown(A), Some(setup.file("new.jpg")));
    assert_eq!(setup.look(), (1, BLUE));
}

/// One display, and virtual desktops with these pictures. The first desktop is
/// in front.
fn with_desktops(changes_all: bool, names: &[&str]) -> Setup {
    let setup = Setup::new();
    setup.unplug(B);
    let desktops = names.iter().map(|n| Some(setup.file(n))).collect();
    setup.world.borrow_mut().desktops = desktops;
    setup.world.borrow_mut().changes_all = changes_all;
    setup.switch_to(0);
    setup
}

impl Setup {
    /// The person switches to another virtual desktop.
    fn switch_to(&self, desktop: usize) {
        let mut world = self.world.borrow_mut();
        world.front = desktop;
        let picture = world.desktops[desktop].clone();
        world.shown.insert(A.into(), picture);
    }

    fn on_desktop(&self, desktop: usize) -> Option<PathBuf> {
        self.world.borrow().desktops[desktop].clone()
    }

    fn set_one(&self) -> Result<(), StillError> {
        self.start().set_still(A, &self.file("still.jpg"))
    }
}

#[test]
fn different_virtual_desktops_are_refused_before_anything_is_saved() {
    let setup = with_desktops(false, &["a-own.jpg", "b-own.jpg"]);
    assert_eq!(setup.set_one(), Err(StillError::VirtualDesktops));
    setup.world.borrow_mut().desktops_unknown = true;
    assert_eq!(setup.set_one(), Err(StillError::VirtualDesktops));
    setup.assert_untouched();
    assert!(!setup.app().exists());
}

#[test]
fn same_background_everywhere_allows_a_still_with_virtual_desktops() {
    for changes_all in [false, true] {
        let setup = with_desktops(changes_all, &["a-own.jpg", "b-own.jpg"]);
        setup.world.borrow_mut().desktops[1] = None; // follows Windows' main background
        let mut background = setup.start();
        background.set_same_everywhere(true);
        background
            .set_still(A, &setup.file("still.jpg"))
            .expect("the person said all desktops are the same");
        assert!(
            setup
                .on_desktop(0)
                .is_some_and(|p| p != setup.file("a-own.jpg"))
        );
        background.restore().unwrap();
        assert_eq!(setup.on_desktop(0), Some(setup.file("a-own.jpg")));
    }
}

#[test]
fn same_background_everywhere_is_off_by_default() {
    let setup = with_desktops(false, &["a-own.jpg", "b-own.jpg"]);
    let mut background = setup.start();
    assert_eq!(
        background.set_still(A, &setup.file("still.jpg")),
        Err(StillError::VirtualDesktops)
    );
    background.set_same_everywhere(false);
    assert_eq!(
        background.set_still(A, &setup.file("still.jpg")),
        Err(StillError::VirtualDesktops)
    );
}

#[test]
fn virtual_desktops_are_checked_at_every_still() {
    for changes_all in [false, true] {
        let setup = with_desktops(changes_all, &["a-own.jpg", "a-own.jpg"]);
        setup.set_one().unwrap();
        // Our own still on one or both does not count as a difference.
        setup.set_one().unwrap();
        let sets = setup.world.borrow().sets.len();
        setup.world.borrow_mut().desktops[1] = Some(setup.file("b-own.jpg"));
        assert_eq!(setup.set_one(), Err(StillError::VirtualDesktops));
        assert_eq!(setup.world.borrow().sets.len(), sets);
    }
}

#[test]
fn equal_virtual_desktops_all_get_their_background_back() {
    for changes_all in [false, true] {
        let setup = with_desktops(changes_all, &["a-own.jpg", "a-own.jpg"]);
        setup.set_one().unwrap();
        setup.start().restore().unwrap();
        for desktop in [0, 1] {
            assert_eq!(setup.on_desktop(desktop), Some(setup.file("a-own.jpg")));
        }
        assert_eq!(setup.look(), (FIT, BLUE));
        assert!(!setup.saved().exists());
    }
}

/// Windows may give a new desktop the picture of the one in front, which is
/// our still.
#[test]
fn a_desktop_added_with_our_still_gets_the_own_background() {
    for changes_all in [false, true] {
        let setup = with_desktops(changes_all, &["a-own.jpg"]);
        setup.set_one().unwrap();
        let still = setup.on_desktop(0);
        setup.world.borrow_mut().desktops.push(still);
        let result = setup.start().restore();
        assert_eq!(setup.on_desktop(0), Some(setup.file("a-own.jpg")));
        if changes_all {
            assert_eq!(result, Ok(()));
        } else {
            // The rest is done when that desktop is in front.
            assert_system(result);
            assert!(setup.on_desktop(1).unwrap().exists());
            setup.switch_to(1);
            setup.start().restore().unwrap();
        }
        assert_eq!(setup.on_desktop(1), Some(setup.file("a-own.jpg")));
        assert!(!setup.saved().exists());
    }
}

#[test]
fn a_desktop_changed_meanwhile_does_not_stop_the_restore() {
    for changes_all in [false, true] {
        let setup = with_desktops(changes_all, &["a-own.jpg", "a-own.jpg"]);
        setup.set_one().unwrap();
        setup.world.borrow_mut().desktops[1] = Some(setup.file("b-own.jpg"));
        let mut background = setup.start();
        let result = background.restore();
        assert_eq!(setup.on_desktop(0), Some(setup.file("a-own.jpg")));
        assert_eq!(setup.look(), (FIT, BLUE));
        if changes_all {
            // Windows leaves no other way, so at least the person is told.
            assert_eq!(setup.on_desktop(1), Some(setup.file("a-own.jpg")));
            assert_system(result);
        } else {
            assert_eq!(setup.on_desktop(1), Some(setup.file("b-own.jpg")));
            assert_eq!(result, Ok(()));
        }
        assert!(!setup.saved().exists());
        assert_eq!(background.restore(), Ok(()));
    }
}

#[test]
fn a_still_on_a_desktop_behind_keeps_the_original() {
    for changes_all in [false, true] {
        let setup = with_desktops(changes_all, &["a-own.jpg", "a-own.jpg"]);
        setup.set_one().unwrap();
        let sets = setup.world.borrow().sets.len();
        // The second desktop has got a background of its own, and is in front.
        setup.world.borrow_mut().desktops[1] = Some(setup.file("b-own.jpg"));
        setup.switch_to(1);
        assert_system(setup.start().restore());
        assert_eq!(setup.world.borrow().sets.len(), sets);
        assert!(setup.on_desktop(0).unwrap().exists());
        // Back on the first one.
        setup.switch_to(0);
        assert_eq!(setup.start().restore().is_err(), changes_all);
        assert_eq!(setup.on_desktop(0), Some(setup.file("a-own.jpg")));
        assert_eq!(setup.look(), (FIT, BLUE));
        assert!(!setup.saved().exists());
    }
}

#[test]
fn unknown_virtual_desktops_keep_the_original_but_do_not_stop_the_restore() {
    for one_value in [false, true] {
        let setup = with_desktops(false, &["a-own.jpg", "a-own.jpg"]);
        setup.set_one().unwrap();
        // The still is on the desktop behind.
        setup.switch_to(1);
        let still = setup.on_desktop(0);
        if one_value {
            setup.world.borrow_mut().desktops[0] = None;
        } else {
            setup.world.borrow_mut().desktops_unknown = true;
        }
        assert_system(setup.start().restore());
        assert_eq!(setup.shown(A), Some(setup.file("a-own.jpg")));
        assert!(setup.saved().exists());
        assert!(still.as_ref().unwrap().exists());
        setup.world.borrow_mut().desktops_unknown = false;
        setup.world.borrow_mut().desktops[0] = still;
        setup.switch_to(0);
        setup.start().restore().unwrap();
        assert_eq!(setup.shown(A), Some(setup.file("a-own.jpg")));
        assert!(!setup.saved().exists());
    }
}

/// The decision for these desktops, when displays have the own backgrounds
/// `own`. "" is the plain colour.
fn agree(desktops: Option<&[Option<&str>]>, own: &[&str]) -> bool {
    let picture = |name: &&str| (!name.is_empty()).then(|| PathBuf::from(name));
    let desktops: Option<Vec<_>> =
        desktops.map(|list| list.iter().map(|d| d.map(PathBuf::from)).collect());
    let own: Vec<_> = own.iter().map(picture).collect();
    desktops_agree(desktops.as_deref(), &own)
}

const LAKE: &str = r"C:\lake.jpg";
const HILL: &str = r"C:\hill.jpg";

#[test]
fn a_single_desktop_agrees() {
    assert!(agree(Some(&[]), &[LAKE]));
    // Whatever its value is, and with different displays.
    assert!(agree(Some(&[None]), &[LAKE, HILL]));
}

#[test]
fn desktops_with_the_same_background_agree() {
    let other_case = r"c:\LAKE.jpg";
    assert!(agree(Some(&[Some(LAKE), Some(other_case)]), &[LAKE, LAKE]));
    assert!(agree(Some(&[Some(""), Some("")]), &[""]));
}

#[test]
fn different_desktops_do_not_agree() {
    assert!(!agree(Some(&[Some(LAKE), Some(HILL)]), &[LAKE]));
    assert!(!agree(Some(&[Some(LAKE), Some("")]), &[LAKE]));
    assert!(!agree(Some(&[Some(LAKE), Some(LAKE)]), &[HILL]));
}

#[test]
fn unreadable_desktops_do_not_agree() {
    assert!(!agree(None, &[LAKE]));
    assert!(!agree(Some(&[Some(LAKE), None]), &[LAKE]));
    assert!(!agree(Some(&[None, None]), &[LAKE]));
}

#[test]
fn several_desktops_with_different_displays_do_not_agree() {
    let desktops = [Some(LAKE), Some(LAKE)];
    assert!(!agree(Some(&desktops), &[LAKE, HILL]));
    assert!(!agree(Some(&desktops), &[]));
}

/// A still on another desktop counts as what it covers, if that is known.
#[test]
fn an_unknown_still_on_another_desktop_is_refused() {
    let setup = with_desktops(false, &["a-own.jpg", "a-own.jpg"]);
    let unknown = setup.app().join("stills").join("live-still-1.jpg");
    setup.world.borrow_mut().desktops[1] = Some(unknown);
    assert_eq!(setup.set_one(), Err(StillError::VirtualDesktops));
    setup.assert_untouched();
}

#[test]
fn black_intro_is_skipped() {
    let frames = [(0, 0.0), (10, 0.06), (20, 0.061), (30, 0.9)];
    let mut read = 0;
    let picked = pick_still(frames.into_iter().inspect(|_| read += 1));
    assert_eq!((picked, read), (20, 3));
    assert_eq!(pick_still([(5, 0.0), (15, 0.01)].into_iter()), 5);
    assert_eq!(pick_still(std::iter::empty()), 0);
}

#[path = "tests/faults.rs"]
mod faults;
#[path = "tests/findings.rs"]
mod findings;

#[test]
fn every_refusal_says_why_in_a_sentence() {
    let refusals = [
        StillError::Slideshow,
        StillError::Spotlight,
        StillError::VirtualDesktops,
        StillError::System("The still could not be saved".into()),
    ];
    for refusal in refusals {
        let text = refusal.sentence();
        assert!(text.ends_with('.'), "{text}");
        assert!(
            text.chars().next().is_some_and(char::is_uppercase),
            "{text}"
        );
        assert!(!text.contains('\\') && !text.contains("0x"), "{text}");
    }
    assert!(StillError::Slideshow.sentence().contains("slideshow"));
    assert!(StillError::Spotlight.sentence().contains("Spotlight"));
    assert!(
        StillError::VirtualDesktops
            .sentence()
            .contains("virtual desktops")
    );
    assert_eq!(
        StillError::System("The still could not be saved".into()).sentence(),
        "The still could not be saved."
    );
}
