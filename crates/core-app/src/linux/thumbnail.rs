//! Makes a thumbnail in a process of its own. Drawing a scene once loads
//! OpenGL and with it up to 100 MB, which stay for as long as a process runs.

use std::io::{Read, Write};
use std::path::Path;
use std::process::{Command, Stdio};

use engine::scene::Scene;
use platform_linux::still;

use crate::shared::{THUMBNAIL_SIDE, thumbnail_setup};
use crate::unix::Job;

/// Followed by the media file, the picture to write, and `dark` or `light`.
/// A scene comes through the standard input.
pub const FLAG: &str = "--make-thumbnail";

/// Starts the process and waits for it.
pub fn ask(job: &Job, out: &Path) -> Result<(), String> {
    let plain = |e: std::io::Error| format!("the helper did not run: {e}");
    let scene = job.scene.map(|s| toml::to_string(&s.scene));
    let scene = scene.transpose().map_err(|e| e.to_string())?;
    let dark = job.scene.is_some_and(|s| s.dark);
    let mut helper = Command::new(std::env::current_exe().map_err(plain)?)
        .arg(FLAG)
        .args([job.media.as_path(), out])
        .arg(if dark { "dark" } else { "light" })
        .stdin(Stdio::piped())
        .stdout(Stdio::null())
        .stderr(Stdio::null())
        .spawn()
        .map_err(plain)?;
    if let (Some(mut to), Some(scene)) = (helper.stdin.take(), scene) {
        // If it ended early, its exit code says so.
        let _ = to.write_all(scene.as_bytes());
    }
    let done = helper.wait().map_err(plain)?;
    let made = done.success() && out.is_file();
    made.then_some(())
        .ok_or_else(|| format!("the helper failed ({done})"))
}

/// The process itself.
pub fn make(args: &[String]) {
    let [media, out, mode] = args else {
        std::process::exit(2);
    };
    let mut scene = String::new();
    let _ = std::io::stdin().read_to_string(&mut scene);
    let out = Path::new(out);
    let made = if scene.is_empty() {
        still::make_thumbnail(Path::new(media), out, THUMBNAIL_SIDE)
    } else {
        toml::from_str::<Scene>(&scene)
            .map_err(|e| e.to_string())
            .and_then(|scene| {
                let setup = thumbnail_setup(scene, mode == "dark");
                still::make_scene_picture(setup, out, THUMBNAIL_SIDE)
            })
    };
    if let Err(why) = made {
        eprintln!("{why}");
        std::process::exit(1);
    }
}
