//! What the programs for the different systems have in common around the
//! controller: names of files, and pictures of scenes.

use std::collections::BTreeMap;
use std::path::{Path, PathBuf};

use engine::estimate::{self, Limits, Screen};
use engine::fit::Shape;
use engine::library::Wallpaper;
use engine::scene::Scene;
use engine::scene::show::SceneSetup;
use engine::settings::Settings;
use protocol::{Inspection, Request};

/// The longer side of a thumbnail: sharp on a tile at 200% scaling.
pub const THUMBNAIL_SIDE: u32 = 480;

/// The app's name and identifier, kept only in branding.toml.
pub fn brand() -> (String, String) {
    let text = include_str!("../../../branding.toml");
    let table: toml::Table = toml::from_str(text).expect("branding.toml is valid");
    let get = |k: &str| {
        table
            .get(k)
            .and_then(|v| v.as_str())
            .unwrap_or_default()
            .to_string()
    };
    (get("name"), get("identifier"))
}

/// The library entry after the one on the main display, on every display.
pub fn next_wallpaper(s: &Settings) -> Option<Request> {
    let playable: Vec<u64> = s
        .library
        .iter()
        .filter(|w| w.is_supported())
        .map(|w| w.id)
        .collect();
    if playable.is_empty() {
        return None;
    }
    let current = s.assigned.values().next().copied();
    let at = current.and_then(|c| playable.iter().position(|id| *id == c));
    let next = playable[at.map_or(0, |i| (i + 1) % playable.len())];
    Some(Request::Apply {
        id: next,
        displays: vec![],
        confirmed: true,
    })
}

/// If `path` is a default wallpaper in `folder`, the one for this mode. A Mac
/// app can be moved with everything in it, so its old place counts too.
pub fn default_twin(folder: &Path, path: &Path, dark: bool) -> Option<PathBuf> {
    let parent = path.parent()?;
    if parent != folder && !parent.ends_with("Contents/Resources/defaults") {
        return None;
    }
    let name = path.file_name()?.to_str()?;
    let shape = [Shape::Wide16x9, Shape::Ultra21x9, Shape::Tall9x16]
        .into_iter()
        .find(|s| [false, true].iter().any(|d| default_name(*s, *d) == name))?;
    let twin = folder.join(default_name(shape, dark));
    twin.is_file().then_some(twin)
}

/// Wallpaper id to its file and its thumbnail.
pub type Thumbnails = BTreeMap<u64, (PathBuf, PathBuf)>;

/// The thumbnails this library should have in `folder`. Pictures of
/// wallpapers that are gone, or whose file changed, are removed.
pub fn tidy_thumbnails(folder: &Path, library: &[Wallpaper], dark: bool) -> Thumbnails {
    let wanted: Thumbnails = library
        .iter()
        .filter(|w| w.is_supported())
        .map(|w| (w.id, (w.path.clone(), folder.join(thumbnail_name(w, dark)))))
        .collect();
    let keep: Vec<&PathBuf> = wanted.values().map(|(_, t)| t).collect();
    if let Ok(entries) = std::fs::read_dir(folder) {
        for entry in entries.flatten() {
            // A picture being written is the worker's to finish.
            let writing = entry.path().extension().is_some_and(|e| e == "part");
            if !writing && !keep.contains(&&entry.path()) {
                let _ = std::fs::remove_file(entry.path());
            }
        }
    }
    wanted
}

/// `<id>-<hash of the file name>.jpg`: a changed file gets a new picture.
/// A scene's thumbnail changes with its options and with light or dark.
pub fn thumbnail_name(w: &Wallpaper, dark: bool) -> String {
    let mut key = w.path.to_string_lossy().to_lowercase();
    if let Some(scene) = w.scene() {
        key.push_str(&format!("{scene:?}{dark}"));
    }
    // FNV-1a: stable across versions, unlike the standard hasher.
    let mut hash: u64 = 0xcbf2_9ce4_8422_2325;
    for byte in key.bytes() {
        hash ^= u64::from(byte);
        hash = hash.wrapping_mul(0x0100_0000_01b3);
    }
    format!("{}-{hash:016x}.jpg", w.id)
}

/// The library id of a scene entry, from its path `scene:<word>-<id>`.
pub fn scene_id(path: &Path) -> Option<u64> {
    let text = path.to_str()?.strip_prefix("scene:")?;
    text.rsplit_once('-')?.1.parse().ok()
}

/// A scene as a 16:9 tile shows it.
pub fn thumbnail_setup(scene: Scene, dark: bool) -> SceneSetup {
    let area = engine::pause::Area {
        left: 0,
        top: 0,
        right: 1920,
        bottom: 1080,
    };
    SceneSetup {
        scene,
        size: (1920, 1080),
        area,
        work: area,
        dark,
        reduced_motion: true,
        bare: false,
    }
}

pub fn scene_inspection(screens: &[Screen], limits: Limits) -> Inspection {
    let estimate = estimate::scene_estimate(screens);
    let verdict = estimate::verdict(&estimate, &limits, Some(true));
    Inspection {
        media: engine::estimate::Media {
            width: estimate.size.0,
            height: estimate.size.1,
            fps: 1.0,
            codec: "scene".into(),
            ten_bit: false,
            file_bytes: 0,
            kind: "scene".into(),
        },
        estimate,
        limits,
        hardware: Some(true),
        verdict,
        can_optimize: false,
    }
}

/// `default-16x9-dawn.mp4` and so on, as `make-defaults` writes them.
pub fn default_name(shape: Shape, dark: bool) -> String {
    let tag = match shape {
        Shape::Wide16x9 => "16x9",
        Shape::Ultra21x9 => "21x9",
        Shape::Tall9x16 => "9x16",
    };
    format!("default-{tag}-{}.mp4", if dark { "dusk" } else { "dawn" })
}

#[cfg(test)]
mod tests {
    use super::*;
    use engine::library::Fit;
    use engine::scene::{ClockOptions, Face};

    fn entry(kind: &str, path: &str, scene: Option<Scene>) -> Wallpaper {
        Wallpaper {
            id: 3,
            kind: kind.into(),
            path: path.into(),
            fit: Fit::default(),
            speed: 1.0,
            volume: 0.0,
            scene,
        }
    }

    #[test]
    fn scene_ids_from_paths() {
        assert_eq!(scene_id(Path::new("scene:clock-3")), Some(3));
        assert_eq!(scene_id(Path::new("scene:calendar-12")), Some(12));
        assert_eq!(scene_id(Path::new("C:\\videos\\clock-3.mp4")), None);
        assert_eq!(scene_id(Path::new("scene:clock")), None);
    }

    #[test]
    fn scene_thumbnails_follow_options_and_mode() {
        let clock = Scene::Clock(ClockOptions::default());
        let analogue = Scene::Clock(ClockOptions {
            face: Face::Analogue,
            ..ClockOptions::default()
        });
        let a = entry("scene", "scene:clock-3", Some(clock));
        let b = entry("scene", "scene:clock-3", Some(analogue));
        assert_ne!(thumbnail_name(&a, false), thumbnail_name(&b, false));
        assert_ne!(thumbnail_name(&a, false), thumbnail_name(&a, true));
        let video = entry("video", "C:\\v.mp4", None);
        assert_eq!(thumbnail_name(&video, false), thumbnail_name(&video, true));
    }

    /// The value of the first `"version": "..."` in a JSON file.
    fn version_in(json: &str) -> Option<&str> {
        let after = json.split_once("\"version\"")?.1;
        let value = after.split_once(':')?.1.trim_start().strip_prefix('"')?;
        value.split_once('"').map(|(v, _)| v)
    }

    #[test]
    fn version_is_read_from_json() {
        assert_eq!(
            version_in(r#"{ "name": "x", "version": "1.2.3" }"#),
            Some("1.2.3")
        );
        assert_eq!(
            version_in(r#"{"version":"0.0.1","other":"version"}"#),
            Some("0.0.1")
        );
        assert_eq!(version_in(r#"{ "name": "x" }"#), None);
    }

    #[test]
    fn one_version_everywhere() {
        let app = env!("CARGO_PKG_VERSION");
        let package = include_str!("../../../settings-ui/package.json");
        let tauri = include_str!("../../../settings-ui/src-tauri/tauri.conf.json");
        assert_eq!(version_in(package), Some(app), "settings-ui/package.json");
        assert_eq!(
            version_in(tauri),
            Some(app),
            "settings-ui/src-tauri/tauri.conf.json"
        );
    }

    #[test]
    fn the_brand_comes_from_branding_toml() {
        let (name, identifier) = brand();
        assert!(!name.is_empty());
        assert!(!identifier.is_empty() && !identifier.contains(' '));
    }

    #[test]
    fn thumbnails_of_wallpapers_that_are_gone_are_removed() {
        let dir = tempfile::tempdir().unwrap();
        let clock = Scene::Clock(ClockOptions::default());
        let w = entry("scene", "scene:clock-3", Some(clock));
        let mine = dir.path().join(thumbnail_name(&w, false));
        let old = dir.path().join("9-0000000000000000.jpg");
        let writing = dir.path().join("3-1.part");
        for file in [&mine, &old, &writing] {
            std::fs::write(file, "x").unwrap();
        }
        let wanted = tidy_thumbnails(dir.path(), &[w], false);
        assert_eq!(wanted[&3].1, mine);
        assert!(mine.is_file() && writing.is_file());
        assert!(!old.exists());
    }

    #[test]
    fn default_wallpapers_have_a_twin_for_the_other_mode() {
        let dir = tempfile::tempdir().unwrap();
        let dawn = dir.path().join("default-21x9-dawn.mp4");
        let dusk = dir.path().join("default-21x9-dusk.mp4");
        std::fs::write(&dawn, "x").unwrap();
        assert_eq!(default_twin(dir.path(), &dawn, true), None);
        std::fs::write(&dusk, "x").unwrap();
        assert_eq!(default_twin(dir.path(), &dawn, true), Some(dusk));
        // The Mac app was opened from its disk image, then moved.
        let before = Path::new("/Volumes/App/App.app/Contents/Resources/defaults");
        let moved = default_twin(dir.path(), &before.join("default-21x9-dawn.mp4"), false);
        assert_eq!(moved, Some(dawn));
        // A file of the person's with the same name is not ours.
        let other = Path::new("elsewhere").join("default-21x9-dawn.mp4");
        assert_eq!(default_twin(dir.path(), &other, true), None);
    }
}
