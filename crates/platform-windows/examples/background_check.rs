//! Checks with the real desktop that the own background always comes back.
//!
//! THIS CHANGES THE DESKTOP BACKGROUND, so every step needs an argument that
//! says so. `...` stands for
//! `cargo run -p platform-windows --example background_check -- --change-my-background`
//!
//! 1. `... --find-out-desktops clip.mp4` finds out whether Windows changes one
//!    virtual desktop or all. It needs two with different backgrounds, and
//!    tells how to get them.
//! 2. `... clip.mp4` sets a still as the app does, and ends by force.
//! 3. `...` puts the own background back, after either of them.
//!
//! Do 2 and 3 once each with a picture, a plain colour, a slideshow and
//! Spotlight, and note beforehand what the background settings say.
//!
//! What is printed contains no folder of the person, so it can be shared.

use std::collections::BTreeMap;
use std::error::Error;
use std::fs;
use std::io::Write;
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};
use std::time::{Duration, SystemTime, UNIX_EPOCH};

use platform_windows::background::{Backend, Original};
use platform_windows::{
    Background, StillError, WindowsBackend, displays, enable_dpi_awareness, make_still,
};
use serde::{Deserialize, Serialize};

const CONSENT: &str = "--change-my-background";
const FIND_OUT: &str = "--find-out-desktops";
/// The folder for all files of this example, in %LOCALAPPDATA%.
const ROOT: &str = "background-check";
/// Says what `find_out_desktops` has to put back. Exists only while it is at
/// work, or after it was stopped.
const RECOVERY: &str = "find-out.json";
/// Names by which the app knows its stills. With them it never takes the one
/// of this example for the person's own picture.
const STILLS: (&str, &str) = ("stills", "live-still-");

/// Everything in the registry about the background, kept in case something has
/// to be looked up. It is never written back.
const KEYS: [(&str, &str); 4] = [
    (
        "virtual-desktops.reg",
        r"HKCU\Software\Microsoft\Windows\CurrentVersion\Explorer\VirtualDesktops",
    ),
    (
        "wallpapers.reg",
        r"HKCU\Software\Microsoft\Windows\CurrentVersion\Explorer\Wallpapers",
    ),
    ("desktop.reg", r"HKCU\Control Panel\Desktop"),
    ("colours.reg", r"HKCU\Control Panel\Colors"),
];

type Outcome<T> = Result<T, Box<dyn Error>>;

fn main() -> Outcome<()> {
    let arguments: Vec<_> = std::env::args_os().skip(1).collect();
    if arguments.first().is_none_or(|first| first != CONSENT) {
        eprintln!("This changes your desktop background for a moment, so nothing was done.");
        eprintln!("If that is all right, run it again with {CONSENT}, and after it");
        eprintln!("{FIND_OUT} and a video or GIF for the first step.");
        std::process::exit(2);
    }
    enable_dpi_awareness()?;
    // Has to last until the next run, whatever happens in between.
    let local = std::env::var_os("LOCALAPPDATA").ok_or("no folder for the app's files")?;
    let root = PathBuf::from(local).join(ROOT);
    let media = arguments.get(1);
    if media.is_some() && root.join(RECOVERY).exists() {
        println!("Nothing was done: an earlier run was stopped before it had put everything");
        println!("back. Please run this first:");
        say_restore_command();
        return Ok(());
    }
    if media.is_some_and(|second| second == FIND_OUT) {
        let media = arguments.get(2).ok_or("a video or GIF is missing")?;
        return find_out_desktops(&root, Path::new(media));
    }
    match media {
        Some(media) => {
            let mut background = Background::new(WindowsBackend, &root);
            set_and_end(&mut background, &root, Path::new(media))
        }
        None => put_back(&root),
    }
}

fn say_restore_command() {
    println!("   cargo run -p platform-windows --example background_check -- {CONSENT}");
}

/// A picture of the person and our copy of it.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
struct Kept {
    picture: PathBuf,
    copy: PathBuf,
}

impl Kept {
    /// The file to show: the person's own, unless it is gone or has another
    /// content by now.
    fn file(&self) -> &Path {
        if same_content(&self.picture, &self.copy) {
            &self.picture
        } else {
            &self.copy
        }
    }

    fn is_shown(&self, current: Option<&Path>) -> bool {
        current.is_some_and(|path| {
            path == self.copy || (path == self.picture && same_content(path, &self.copy))
        })
    }
}

fn same_content(a: &Path, b: &Path) -> bool {
    matches!((fs::read(a), fs::read(b)), (Ok(a), Ok(b)) if a == b)
}

fn is_still(path: &Path) -> bool {
    let folder = path.parent().and_then(Path::file_name);
    let name = path.file_name().map(|name| name.to_string_lossy());
    folder.is_some_and(|folder| folder == STILLS.0)
        && name.is_some_and(|name| name.starts_with(STILLS.1))
}

/// Everything as it was before the change.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
struct Recovery {
    /// Inside the root folder.
    folder: String,
    /// The displays of the virtual desktop in front, by id.
    displays: BTreeMap<String, Kept>,
    /// `None` is a plain colour.
    desktops: Vec<Option<Kept>>,
    position: i32,
    colour: u32,
}

impl Recovery {
    /// For a display that has got another id, the only picture if there is
    /// just one.
    fn for_display(&self, display: &str) -> Option<&Kept> {
        self.displays.get(display).or_else(|| {
            let mut all = self.displays.values();
            let first = all.next()?;
            all.all(|kept| kept.picture == first.picture)
                .then_some(first)
        })
    }
}

/// All that can be compared: the displays of the desktop in front with
/// position and colour, and the picture of each virtual desktop.
#[derive(Debug, Clone, PartialEq)]
struct Everything {
    front: Original,
    desktops: Vec<Option<PathBuf>>,
}

impl Everything {
    fn read(backend: &impl Backend) -> Result<Self, String> {
        // The displays last, as they are about to be changed.
        let desktops = backend.desktops();
        let reading = backend.read().map_err(|e| sentence(&e))?;
        let desktops = desktops.ok_or("The virtual desktops cannot be told")?;
        Ok(Everything {
            front: reading.now,
            desktops,
        })
    }
}

fn find_out_desktops(root: &Path, media: &Path) -> Outcome<()> {
    println!("This finds out whether Windows changes the background of one virtual");
    println!("desktop or of all. It will:");
    println!("  1. save the registry values and pictures of every virtual desktop,");
    println!("  2. set a still on the virtual desktop in front,");
    println!("  3. read all of them and say which have changed,");
    println!("  4. put the original back, read again and compare.");
    println!("Do not change the background or the virtual desktop until it has ended.");
    println!();

    if let Some(refusal) = WindowsBackend.read().map_err(|e| sentence(&e))?.refusal {
        println!("Nothing was changed. {}.", sentence(&refusal));
        return Ok(());
    }
    let start = Everything::read(&WindowsBackend)?;
    if start.desktops.len() < 2 || start.desktops.iter().any(Option::is_none) {
        println!("Nothing was changed. This needs two virtual desktops whose backgrounds");
        println!(
            "Windows names, and there are {} with a name out of {}.",
            start.desktops.iter().flatten().count(),
            start.desktops.len()
        );
        println!("  - Win+Ctrl+D makes a second virtual desktop.");
        println!("  - Win+Tab shows both. Right-click one, then `Choose background`.");
        println!("  - Give each a different picture, go back to the first, and run this again.");
        println!("  - Win+Ctrl+F4 closes the one in front when you are done.");
        return Ok(());
    }
    let pictures = start.front.per_display.values().flatten();
    if pictures.clone().count() != start.front.per_display.len()
        || start.front.per_display.is_empty()
    {
        println!("Nothing was changed. For this step every display has to show a picture,");
        println!("as only that can be put back exactly.");
        return Ok(());
    }
    if pictures
        .chain(start.desktops.iter().flatten())
        .any(|p| is_still(p))
    {
        println!("Nothing was changed. A still of the app is up. Please run this first:");
        say_restore_command();
        return Ok(());
    }
    if start.desktops.windows(2).all(|pair| pair[0] == pair[1]) {
        println!("All virtual desktops have the same picture. That works, but the result is");
        println!("clearer with different ones.");
    }

    let time = SystemTime::now().duration_since(UNIX_EPOCH)?.as_secs();
    let name = format!("desktops-{time}");
    let folder = root.join(&name);
    fs::create_dir_all(folder.join(STILLS.0))?;
    save_registry(&folder)?;
    let recovery = save_pictures(&folder, name, &start)?;
    println!("1. Saved in {}", place(&recovery));
    let still = folder
        .join(STILLS.0)
        .join(format!("{}{time}.jpg", STILLS.1));
    make_still(media, &still)?;

    println!();
    println!("PLEASE NOTE: if Windows changes all virtual desktops at once, the others");
    println!("cannot be put back by a program. You would have to do it by hand:");
    by_hand(&recovery);
    println!("If this program is stopped before it ends, this puts your background back:");
    say_restore_command();
    wait("Press Enter to go on, or Ctrl+C to stop with nothing changed.")?;

    // On the disk before anything is changed.
    write_recovery(root, &recovery)?;
    if Everything::read(&WindowsBackend).as_ref() != Ok(&start) {
        fs::remove_file(root.join(RECOVERY))?;
        return Err("The background has changed since the start, so nothing was done".into());
    }
    println!("2. Setting the still on the virtual desktop in front.");
    // From here on no error may keep the original from being put back.
    for display in start.front.per_display.keys() {
        set_past_the_desktop_check(&mut WindowsBackend, display, &still);
    }
    // In case the registry is written a little later.
    std::thread::sleep(Duration::from_secs(3));
    println!("3. Reading every virtual desktop.");
    match Everything::read(&WindowsBackend) {
        Ok(after) => say_what_changed(&start, &after),
        Err(e) => println!("   Not possible: {e}"),
    }

    println!("4. Putting the original back.");
    finish(root, &recovery)
}

/// Puts back what `find_out_desktops` has changed, compares, and forgets the
/// recovery file if no still is left.
fn finish(root: &Path, recovery: &Recovery) -> Outcome<()> {
    for display in recover(&mut WindowsBackend, recovery) {
        println!("   Display {display} could not be put back.");
    }
    std::thread::sleep(Duration::from_secs(3));
    let end = match Everything::read(&WindowsBackend) {
        Ok(end) => end,
        Err(e) => {
            println!("   It cannot be compared: {e}.");
            println!("   What was saved is kept. Please run this:");
            say_restore_command();
            return Ok(());
        }
    };
    if still_is_up(&end) {
        println!("   The still is NOT gone everywhere. What was saved is kept. Switch to the");
        println!("   virtual desktop that shows it, and run this:");
        say_restore_command();
        println!("   If that does not help, set it again by hand:");
        by_hand(recovery);
        return Ok(());
    }
    fs::remove_file(root.join(RECOVERY))?;
    let differences = differences(recovery, &end);
    if differences.is_empty() {
        println!("   Everything matches the start, the content of the pictures included.");
        println!("   Please look at each virtual desktop as well, and tell what you see.");
        if uses_a_copy(recovery, &end) {
            println!("   A picture of yours is gone or was changed, so the copy of it is shown.");
            println!("   Do not delete {}", place(recovery));
        }
    } else {
        for difference in differences {
            println!("   Different: {difference}");
        }
        println!("   NOT everything matches the start. To set it again by hand:");
        by_hand(recovery);
    }
    Ok(())
}

/// Puts the original back wherever the still is shown, and returns the numbers
/// of the displays where that failed. What shows something else was chosen by
/// the person meanwhile, or is back already.
fn recover(backend: &mut impl Backend, recovery: &Recovery) -> Vec<usize> {
    let shows_still = |backend: &_, display: &str| {
        // Right before each change, as the person may choose something.
        let now = Backend::read(backend).ok()?.now;
        let current = now.per_display.get(display)?.as_ref()?;
        Some(is_still(current))
    };
    let Ok(reading) = backend.read() else {
        return vec![0];
    };
    let mut failed = Vec::new();
    for (i, display) in reading.now.per_display.keys().enumerate() {
        if let Some(kept) = recovery.for_display(display) {
            // Our copy helps if Windows does not take the first.
            for file in [kept.file(), &kept.copy] {
                if shows_still(backend, display) == Some(true) {
                    set_past_the_desktop_check(backend, display, file);
                }
            }
        }
        if shows_still(backend, display) == Some(true) {
            failed.push(i + 1);
        }
    }
    failed
}

fn still_is_up(now: &Everything) -> bool {
    let displays = now.front.per_display.values();
    displays
        .chain(&now.desktops)
        .flatten()
        .any(|path| is_still(path))
}

fn uses_a_copy(recovery: &Recovery, now: &Everything) -> bool {
    let shown = |path: &PathBuf| recovery.displays.values().any(|kept| kept.copy == *path);
    now.front.per_display.values().flatten().any(shown)
}

/// In words, without names. Empty if everything is as at the start.
fn differences(start: &Recovery, end: &Everything) -> Vec<String> {
    let mut list = Vec::new();
    let shown = &end.front.per_display;
    let displays_match = shown.len() == start.displays.len()
        && shown.iter().all(|(display, current)| {
            let kept = start.displays.get(display);
            kept.is_some_and(|kept| kept.is_shown(current.as_deref()))
        });
    if !displays_match {
        list.push("a display of the virtual desktop in front".into());
    }
    if end.front.position != start.position {
        list.push("the fit".into());
    }
    if end.front.colour != start.colour {
        list.push("the background colour".into());
    }
    if start.desktops.len() != end.desktops.len() {
        list.push("the number of virtual desktops".into());
    }
    for (i, (before, now)) in start.desktops.iter().zip(&end.desktops).enumerate() {
        let same = match (before, now) {
            (Some(kept), now) => kept.is_shown(now.as_deref()),
            (None, Some(now)) => now.as_os_str().is_empty(),
            (None, None) => false,
        };
        if !same {
            list.push(format!("virtual desktop {}", i + 1));
        }
    }
    list
}

/// Goes straight to Windows, without the check for virtual desktops that
/// `Background::set_still` makes, and without its saved original. Only this
/// example has it, and only with a recovery file.
fn set_past_the_desktop_check(backend: &mut impl Backend, display: &str, picture: &Path) {
    if let Err(e) = backend.set(display, Some(picture)) {
        println!("   A display could not be changed: {}", sentence(&e));
    }
}

/// As files for the registry editor. Any failure stops before something is
/// changed.
fn save_registry(folder: &Path) -> Outcome<()> {
    for (name, key) in KEYS {
        let status = Command::new("reg.exe")
            .args(["export", key])
            .arg(folder.join(name))
            .stdout(Stdio::null())
            .status()?;
        if !status.success() {
            return Err("The registry values could not be saved, so nothing was changed".into());
        }
    }
    Ok(())
}

/// Copies every picture and writes a readable list. Any failure stops before
/// something is changed.
fn save_pictures(folder: &Path, name: String, start: &Everything) -> Outcome<Recovery> {
    let mut list = format!(
        "Position: {} (0 centre, 1 tile, 2 stretch, 3 fit, 4 fill, 5 span)\nColour: {:06X} (blue, green, red)\n",
        start.front.position, start.front.colour
    );
    let mut keep = |name: String, picture: Option<&PathBuf>| -> Outcome<Option<Kept>> {
        let Some(picture) = picture.filter(|p| !p.as_os_str().is_empty()) else {
            list += &format!("{name}: plain colour\n");
            return Ok(None);
        };
        // Pictures without an extension are JPEG as a rule.
        let extension = picture.extension().unwrap_or("jpg".as_ref());
        let copy = folder.join(&name).with_extension(extension);
        fs::copy(picture, &copy)
            .and_then(|_| fs::OpenOptions::new().write(true).open(&copy)?.sync_all())
            .map_err(|_| "A picture could not be copied, so nothing was changed")?;
        list += &format!("{name}: {}\n", picture.display());
        let picture = picture.clone();
        Ok(Some(Kept { picture, copy }))
    };
    let mut desktops = Vec::new();
    for (i, picture) in start.desktops.iter().enumerate() {
        desktops.push(keep(format!("desktop-{}", i + 1), picture.as_ref())?);
    }
    let mut displays = BTreeMap::new();
    for (i, (display, picture)) in start.front.per_display.iter().enumerate() {
        let kept = keep(format!("display-{}", i + 1), picture.as_ref())?;
        let kept = kept.ok_or("A display shows no picture, so nothing was changed")?;
        displays.insert(display.clone(), kept);
    }
    write_flushed(&folder.join("list.txt"), list.as_bytes())?;
    Ok(Recovery {
        folder: name,
        displays,
        desktops,
        position: start.front.position,
        colour: start.front.colour,
    })
}

fn write_flushed(path: &Path, content: &[u8]) -> Outcome<()> {
    let mut file = fs::File::create(path)?;
    file.write_all(content)?;
    Ok(file.sync_all()?)
}

/// Never leaves half a file under the real name.
fn write_recovery(root: &Path, recovery: &Recovery) -> Outcome<()> {
    let temporary = root.join("find-out.tmp");
    write_flushed(&temporary, &serde_json::to_vec_pretty(recovery)?)?;
    let path = root.join(RECOVERY);
    fs::rename(&temporary, &path)?;
    // The new name has to be on the disk as well.
    Ok(fs::OpenOptions::new().write(true).open(path)?.sync_all()?)
}

fn read_recovery(root: &Path) -> Outcome<Option<Recovery>> {
    match fs::read(root.join(RECOVERY)) {
        Ok(bytes) => Ok(Some(serde_json::from_slice(&bytes)?)),
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => Ok(None),
        Err(e) => Err(e.into()),
    }
}

fn say_what_changed(start: &Everything, after: &Everything) {
    if after.desktops.len() != start.desktops.len() {
        println!("   The number of virtual desktops has changed, so this says nothing.");
        return;
    }
    let mut changed = 0;
    for (i, (before, now)) in start.desktops.iter().zip(&after.desktops).enumerate() {
        let same = before == now;
        changed += usize::from(!same);
        let word = if same { "as before" } else { "CHANGED" };
        println!("   Virtual desktop {}: {word}", i + 1);
    }
    let answer = match changed {
        0 => "no value changed, so look at the desktops yourself",
        1 => "Windows changes ONLY THE ONE in front",
        n if n == start.desktops.len() => "Windows changes ALL virtual desktops",
        _ => "Windows changes some, which nobody expected",
    };
    println!("   Result: {answer}.");
}

/// Without the name of the account, which is part of the full path.
fn place(recovery: &Recovery) -> String {
    format!(r"%LOCALAPPDATA%\{ROOT}\{}", recovery.folder)
}

fn by_hand(recovery: &Recovery) {
    println!("   a. Press Win+Tab. The virtual desktops are in a row, numbered from the left.");
    println!("   b. Right-click the one to change, then `Choose background`.");
    println!("   c. Choose `Picture`, then `Browse photos`, and open this folder:");
    println!("      {}", place(recovery));
    println!("      To see it, press Win+R, paste that line and press Enter.");
    println!("   d. Take desktop-1 for the first virtual desktop, desktop-2 for the second,");
    println!("      and so on. The display-1, display-2 files are for single displays.");
    println!("   e. `list.txt` there says where each picture was, which fit was used, and");
    println!("      which desktops had a plain colour. Keep the folder until all is right.");
    println!("      The list has your folders in it, so do not share it.");
}

fn set_and_end(
    background: &mut Background<WindowsBackend>,
    folder: &Path,
    media: &Path,
) -> Outcome<()> {
    println!("1. Reading the background. Compare this with the settings.");
    match WindowsBackend.read() {
        Ok(reading) if reading.refusal.is_none() => describe(&reading.now),
        Ok(_) => {
            println!("   This may be a slideshow or Spotlight. The app sets no still then,");
            println!("   so this is the end.");
            return Ok(());
        }
        Err(e) => {
            println!("   {}", sentence(&e));
            return Ok(());
        }
    }

    println!("2. Making a still from the file.");
    std::fs::create_dir_all(folder)?;
    let still = folder.join("made.jpg");
    make_still(media, &still)?;

    wait("3. Press Enter to set it on every display, or Ctrl+C to stop here.")?;
    let mut set = 0;
    for display in displays()? {
        match background.set_still(&display.id, &still) {
            Ok(()) => {
                set += 1;
                println!("   {}: the still is set", display.name);
            }
            Err(e) => println!("   {}: {}", display.name, sentence(&e)),
        }
    }
    if set == 0 {
        println!("   No still was set. Right if the virtual desktops differ.");
        println!("   Run it without a file now, to be sure that nothing is left.");
        return Ok(());
    }
    println!("   Every display should show the still now, without distortion.");

    wait("4. Press Enter to end this program by force, as in a crash.")?;
    println!("   The still stays. Now run it again without a file:");
    say_restore_command();
    println!("   Restart the computer before that if you want to test that as well.");
    // Ends at once, without any cleaning up.
    std::process::abort()
}

fn put_back(root: &Path) -> Outcome<()> {
    match read_recovery(root) {
        Ok(None) => {}
        Ok(Some(recovery)) => {
            println!("Finishing {FIND_OUT}, which was stopped: putting the original back.");
            finish(root, &recovery)?;
            if root.join(RECOVERY).exists() {
                // The still could not be removed, so the saved file is still
                // needed and the app's own restore must not run over it.
                println!("   Stopped here, because the still is still up. Please follow the");
                println!("   steps above, and run this again afterwards.");
                return Ok(());
            }
            println!();
        }
        Err(_) => {
            println!("The file {RECOVERY} cannot be read. Your pictures are in the newest");
            println!(r"folder `desktops-...` in %LOCALAPPDATA%\{ROOT}.");
        }
    }
    println!("5. Putting back your own background.");
    let mut background = Background::new(WindowsBackend, root);
    match background.restore() {
        Ok(()) => println!("   Done. No still is shown any more."),
        Err(e) => {
            println!("   {}", sentence(&e));
            println!("   Follow that and run this again, or choose your background yourself.");
            println!(r"   Copies of the pictures are in %LOCALAPPDATA%\{ROOT}.");
        }
    }
    let _ = fs::remove_file(root.join("made.jpg"));
    if let Ok(reading) = WindowsBackend.read() {
        describe(&reading.now);
    }
    println!("6. Compare the desktop and the background settings with what they were:");
    println!("   the picture or colour of each display and virtual desktop, and the fit.");
    println!("   Then run this last command once more. Nothing may change.");
    Ok(())
}

/// Leaves out names and folders, so that the output can be shared.
fn describe(now: &Original) {
    let pictures = now.per_display.values().flatten().count();
    let displays = now.per_display.len();
    println!("   Displays: {displays}, with a picture: {pictures}");
    match WindowsBackend.desktops() {
        Some(desktops) => println!("   Virtual desktops: {}", desktops.len()),
        None => println!("   Virtual desktops: not known"),
    }
    let [red, green, blue, _] = now.colour.to_le_bytes();
    let position = now.position;
    println!("   Position: {position}, colour: {red} {green} {blue}");
    println!("   (0 centre, 1 tile, 2 stretch, 3 fit, 4 fill, 5 span)");
}

fn sentence(e: &StillError) -> String {
    match e {
        StillError::Slideshow => "The background is a slideshow".into(),
        StillError::Spotlight => "The background may be Windows Spotlight".into(),
        StillError::VirtualDesktops => {
            "The virtual desktops have different backgrounds, or Windows does not tell".into()
        }
        // Only a Mac says so.
        StillError::Changing => e.sentence(),
        StillError::System(text) => text.clone(),
    }
}

fn wait(text: &str) -> Outcome<()> {
    println!("{text}");
    std::io::stdout().flush()?;
    // Without a keyboard there is nobody to agree.
    if std::io::stdin().read_line(&mut String::new())? == 0 {
        return Err("nobody answered, so nothing more was done".into());
    }
    Ok(())
}

/// With a pretended Windows. Nothing here touches the real background.
#[cfg(test)]
mod tests {
    use super::*;
    use platform_windows::background::Reading;

    /// One display, and two virtual desktops of which the first is in front.
    #[derive(Clone)]
    struct Fake {
        desktops: Vec<Option<PathBuf>>,
        refused: Option<PathBuf>,
    }

    impl Backend for Fake {
        fn read(&self) -> Result<Reading, StillError> {
            let now = Original {
                per_display: BTreeMap::from([("a".into(), self.desktops[0].clone())]),
                position: 3,
                colour: 7,
            };
            Ok(Reading { now, refusal: None })
        }
        fn set(&mut self, _: &str, image: Option<&Path>) -> Result<(), StillError> {
            // Says yes to everything, like Windows may do.
            if image != self.refused.as_deref() {
                self.desktops[0] = image.map(Path::to_owned);
            }
            Ok(())
        }
        fn set_look(&mut self, _: i32, _: u32) -> Result<(), StillError> {
            Ok(())
        }
        fn desktops(&self) -> Option<Vec<Option<PathBuf>>> {
            Some(self.desktops.clone())
        }
    }

    struct Setup {
        root: tempfile::TempDir,
        own: PathBuf,
        still: PathBuf,
        windows: Fake,
        recovery: Recovery,
    }

    /// Stopped right after the still was set.
    fn stopped() -> Setup {
        let root = tempfile::tempdir().unwrap();
        let own = root.path().join("own.jpg");
        let other = root.path().join("other.jpg");
        fs::write(&own, "own").unwrap();
        fs::write(&other, "other").unwrap();
        let mut windows = Fake {
            desktops: vec![Some(own.clone()), Some(other)],
            refused: None,
        };
        let folder = root.path().join("desktops-1");
        fs::create_dir_all(folder.join(STILLS.0)).unwrap();
        let start = Everything::read(&windows).unwrap();
        let recovery = save_pictures(&folder, "desktops-1".into(), &start).unwrap();
        write_recovery(root.path(), &recovery).unwrap();
        let still = folder.join(STILLS.0).join(format!("{}1.jpg", STILLS.1));
        fs::write(&still, "still").unwrap();
        set_past_the_desktop_check(&mut windows, "a", &still);
        Setup {
            root,
            own,
            still,
            windows,
            recovery,
        }
    }

    #[test]
    fn a_stopped_run_can_be_finished() {
        let mut s = stopped();
        assert!(still_is_up(&Everything::read(&s.windows).unwrap()));
        let recovery = read_recovery(s.root.path()).unwrap().unwrap();
        assert_eq!(recovery, s.recovery);
        assert!(recover(&mut s.windows, &recovery).is_empty());
        let end = Everything::read(&s.windows).unwrap();
        assert_eq!(end.front.per_display["a"], Some(s.own));
        assert!(differences(&recovery, &end).is_empty());
        assert!(!uses_a_copy(&recovery, &end));
    }

    #[test]
    fn the_copy_helps_if_the_original_is_gone_changed_or_refused() {
        for case in 0..3 {
            let mut s = stopped();
            match case {
                0 => fs::remove_file(&s.own).unwrap(),
                1 => fs::write(&s.own, "x").unwrap(),
                _ => s.windows.refused = Some(s.own.clone()),
            }
            assert!(recover(&mut s.windows, &s.recovery).is_empty());
            let end = Everything::read(&s.windows).unwrap();
            let shown = end.front.per_display["a"].clone().unwrap();
            assert_eq!(fs::read(&shown).unwrap(), b"own");
            assert_ne!(shown, s.own);
            assert!(uses_a_copy(&s.recovery, &end));
        }
    }

    #[test]
    fn another_content_under_the_same_name_is_a_difference() {
        let s = stopped();
        let mut windows = s.windows.clone();
        windows.desktops[0] = Some(s.own.clone());
        fs::write(&s.own, "x").unwrap();
        let end = Everything::read(&windows).unwrap();
        assert_eq!(differences(&s.recovery, &end).len(), 2);
    }

    #[test]
    fn what_the_person_chose_meanwhile_stays() {
        let mut s = stopped();
        let chosen = s.windows.desktops[1].clone();
        s.windows.desktops[0] = chosen.clone();
        assert!(recover(&mut s.windows, &s.recovery).is_empty());
        assert_eq!(s.windows.desktops[0], chosen);
    }

    #[test]
    fn the_app_never_takes_this_still_for_the_persons_own() {
        let s = stopped();
        let app = s.root.path().join("app");
        let mut background = Background::new(s.windows.clone(), &app);
        assert!(background.set_still("a", &s.still).is_err());
        assert!(background.restore().is_err());
        assert!(!app.exists());
    }

    #[test]
    fn printed_places_have_no_account_name() {
        let s = stopped();
        assert_eq!(
            place(&s.recovery),
            r"%LOCALAPPDATA%\background-check\desktops-1"
        );
    }
}
