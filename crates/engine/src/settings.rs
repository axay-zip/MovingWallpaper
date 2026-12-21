//! Settings file: defaults, loading with recovery, atomic saving.

use crate::library::Wallpaper;
use crate::taskbar::TaskbarSettings;
use serde::{Deserialize, Serialize};
use std::collections::BTreeMap;
use std::ffi::{OsStr, OsString};
use std::fs;
use std::io::{self, Write};
use std::path::{Path, PathBuf};

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, Default)]
#[serde(rename_all = "lowercase")]
pub enum Theme {
    #[default]
    System,
    Light,
    Dark,
}

/// Saver 24 fps, Balanced 30 fps, Smooth the file's own rate.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, Default)]
#[serde(rename_all = "lowercase")]
pub enum Quality {
    Saver,
    #[default]
    Balanced,
    Smooth,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, Default)]
#[serde(rename_all = "lowercase")]
pub enum Spread {
    #[default]
    Separate,
    Same,
    Span,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct Settings {
    pub version: u32,
    pub theme: Theme,
    pub quality: Quality,
    pub spread: Spread,
    pub start_with_computer: bool,
    pub welcome_done: bool,
    pub set_still: bool,
    pub pause_full_screen: bool,
    pub pause_any_app: bool,
    pub pause_on_battery: bool,
    /// Program file names, lower case.
    pub always_pause_for: Vec<String>,
    pub sound_display: Option<String>,
    pub library: Vec<Wallpaper>,
    /// Display id to wallpaper id.
    pub assigned: BTreeMap<String, u64>,
    /// The moving wallpaper itself; off leaves only the taskbar look.
    pub wallpaper_on: bool,
    /// Every virtual desktop shows the same background, so the still may be
    /// used while there are several.
    pub same_background_everywhere: bool,
    pub taskbar: TaskbarSettings,
    /// The version of the app that last ran, to note an update once.
    pub last_version: String,
}

impl Default for Settings {
    fn default() -> Self {
        Settings {
            version: 1,
            theme: Theme::System,
            quality: Quality::Balanced,
            spread: Spread::Separate,
            start_with_computer: true,
            welcome_done: false,
            set_still: true,
            pause_full_screen: true,
            pause_any_app: false,
            pause_on_battery: false,
            always_pause_for: Vec::new(),
            sound_display: None,
            library: Vec::new(),
            assigned: BTreeMap::new(),
            wallpaper_on: true,
            same_background_everywhere: false,
            taskbar: TaskbarSettings::default(),
            last_version: String::new(),
        }
    }
}

impl Settings {
    /// Cleans up values that a hand edit or an older version may have left behind.
    fn normalize(&mut self) {
        for w in &mut self.library {
            w.clamp_values();
        }
        for name in &mut self.always_pause_for {
            *name = name.to_lowercase();
        }
        let library = &self.library;
        self.assigned
            .retain(|_, id| library.iter().any(|w| w.id == *id));
    }
}

#[derive(Debug, Clone, PartialEq)]
pub enum Loaded {
    Fine(Settings),
    /// The file was unreadable as settings; defaults are used and the old bytes are kept at `backup`.
    Recovered {
        settings: Settings,
        backup: PathBuf,
    },
}

/// Folder of the settings file. The environment values are passed in so tests
/// need not change the process environment.
/// `app_folder` comes from branding.toml, the only place the app name lives.
pub fn config_dir(
    mw_config_dir: Option<&OsStr>,
    appdata: Option<&OsStr>,
    app_folder: &str,
) -> Option<PathBuf> {
    let non_empty = |v: Option<&OsStr>| v.filter(|s| !s.is_empty()).map(PathBuf::from);
    non_empty(mw_config_dir).or_else(|| non_empty(appdata).map(|p| p.join(app_folder)))
}

pub fn load(path: &Path) -> io::Result<Loaded> {
    let bytes = match fs::read(path) {
        Ok(b) => b,
        Err(e) if e.kind() == io::ErrorKind::NotFound => {
            return Ok(Loaded::Fine(Settings::default()));
        }
        Err(e) => return Err(e),
    };
    let parsed = std::str::from_utf8(&bytes)
        .ok()
        .and_then(|text| toml::from_str::<Settings>(text).ok());
    match parsed {
        Some(mut settings) => {
            settings.normalize();
            Ok(Loaded::Fine(settings))
        }
        None => {
            let backup = write_backup(path, &bytes)?;
            Ok(Loaded::Recovered {
                settings: Settings::default(),
                backup,
            })
        }
    }
}

/// Writes next to the original as `name.broken`, `name.broken.1`, ... and
/// never replaces an existing file, so an earlier backup stays intact.
fn write_backup(path: &Path, bytes: &[u8]) -> io::Result<PathBuf> {
    let name = path.file_name().unwrap_or_default().to_os_string();
    for n in 0u32.. {
        let mut candidate = name.clone();
        candidate.push(".broken");
        if n > 0 {
            candidate.push(format!(".{n}"));
        }
        let target = path.with_file_name(candidate);
        match fs::OpenOptions::new()
            .write(true)
            .create_new(true)
            .open(&target)
        {
            Ok(mut f) => {
                f.write_all(bytes)?;
                f.sync_all()?;
                return Ok(target);
            }
            Err(e) if e.kind() == io::ErrorKind::AlreadyExists => continue,
            Err(e) => return Err(e),
        }
    }
    unreachable!("backup counter exhausted")
}

/// Writes a temporary file, then renames it over the target, so a crash
/// or a full disk never leaves a half-written settings file.
pub fn save(path: &Path, s: &Settings) -> io::Result<()> {
    let text =
        toml::to_string_pretty(s).map_err(|e| io::Error::new(io::ErrorKind::InvalidData, e))?;
    let mut tmp_name: OsString = path.file_name().unwrap_or_default().to_os_string();
    tmp_name.push(".tmp");
    let tmp = path.with_file_name(tmp_name);
    let result = (|| {
        // A fresh install has no app folder yet.
        if let Some(dir) = path.parent().filter(|d| !d.as_os_str().is_empty()) {
            fs::create_dir_all(dir)?;
        }
        let mut f = fs::File::create(&tmp)?;
        f.write_all(text.as_bytes())?;
        f.sync_all()?;
        drop(f);
        fs::rename(&tmp, path)
    })();
    if result.is_err() && tmp.is_file() {
        let _ = fs::remove_file(&tmp);
    }
    result
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::library::Fit;
    use tempfile::tempdir;

    fn video(id: u64) -> Wallpaper {
        Wallpaper {
            id,
            kind: "video".into(),
            path: "a.mp4".into(),
            fit: Fit::Contain,
            speed: 1.5,
            volume: 0.5,
            scene: None,
        }
    }

    #[test]
    fn defaults_match_design() {
        let s = Settings::default();
        assert_eq!(s.theme, Theme::System);
        assert_eq!(s.quality, Quality::Balanced);
        assert_eq!(s.spread, Spread::Separate);
        assert!(s.start_with_computer);
        assert!(s.set_still);
        assert!(s.pause_full_screen);
        assert!(!s.pause_any_app);
        assert!(!s.pause_on_battery);
        assert!(!s.welcome_done);
        assert!(s.always_pause_for.is_empty() && s.library.is_empty() && s.assigned.is_empty());
        assert_eq!(s.sound_display, None);
        // Entries missing optional fields get volume 0 and speed 1.
        let w: Wallpaper = toml::from_str("id = 1\nkind = \"gif\"\npath = \"x.gif\"").unwrap();
        assert_eq!((w.speed, w.volume, w.fit), (1.0, 0.0, Fit::Fill));
    }

    #[test]
    fn old_file_gets_taskbar_defaults() {
        let dir = tempdir().unwrap();
        let p = dir.path().join("settings.toml");
        fs::write(&p, "version = 1\ntheme = \"dark\"\nwelcome_done = true\n").unwrap();
        let Loaded::Fine(s) = load(&p).unwrap() else {
            panic!("old file should load")
        };
        assert_eq!(s.theme, Theme::Dark);
        assert!(s.wallpaper_on);
        assert!(!s.same_background_everywhere);
        assert!(!s.taskbar.on);
        assert!(!s.taskbar.explorer_part);
        assert_eq!(s.taskbar.desktop.look, crate::taskbar::Look::Clear);
    }

    #[test]
    fn taskbar_settings_are_saved() {
        let dir = tempdir().unwrap();
        let p = dir.path().join("settings.toml");
        let s = Settings {
            wallpaper_on: false,
            taskbar: TaskbarSettings {
                on: true,
                maximised_window: Some(crate::taskbar::Appearance::NORMAL),
                ..TaskbarSettings::default()
            },
            ..Settings::default()
        };
        save(&p, &s).unwrap();
        assert_eq!(load(&p).unwrap(), Loaded::Fine(s));
    }

    #[test]
    fn round_trip() {
        let dir = tempdir().unwrap();
        let p = dir.path().join("settings.toml");
        let mut s = Settings {
            theme: Theme::Dark,
            spread: Spread::Span,
            always_pause_for: vec!["game.exe".into()],
            sound_display: Some("display-1".into()),
            library: vec![video(7)],
            ..Settings::default()
        };
        s.assigned.insert("display-1".into(), 7);
        save(&p, &s).unwrap();
        assert_eq!(load(&p).unwrap(), Loaded::Fine(s));
    }

    #[test]
    fn missing_file_gives_defaults() {
        let dir = tempdir().unwrap();
        let got = load(&dir.path().join("none.toml")).unwrap();
        assert_eq!(got, Loaded::Fine(Settings::default()));
    }

    #[test]
    fn broken_file_is_kept() {
        let dir = tempdir().unwrap();
        let p = dir.path().join("settings.toml");
        fs::write(&p, "not = [toml").unwrap();
        match load(&p).unwrap() {
            Loaded::Recovered { settings, backup } => {
                assert_eq!(settings, Settings::default());
                assert_eq!(fs::read(backup).unwrap(), b"not = [toml");
            }
            other => panic!("expected Recovered, got {other:?}"),
        }
    }

    #[test]
    fn backups_never_overwrite_each_other() {
        let dir = tempdir().unwrap();
        let p = dir.path().join("settings.toml");
        fs::write(&p, "first = [").unwrap();
        let Loaded::Recovered { backup: b1, .. } = load(&p).unwrap() else {
            panic!()
        };
        fs::write(&p, "second = [").unwrap();
        let Loaded::Recovered { backup: b2, .. } = load(&p).unwrap() else {
            panic!()
        };
        assert_ne!(b1, b2);
        assert_eq!(fs::read(b1).unwrap(), b"first = [");
        assert_eq!(fs::read(b2).unwrap(), b"second = [");
    }

    #[test]
    fn scene_entries_round_trip() {
        use crate::scene::{ClockOptions, Face, Scene};
        let dir = tempdir().unwrap();
        let p = dir.path().join("settings.toml");
        let clock = Scene::Clock(ClockOptions {
            face: Face::Analogue,
            ..ClockOptions::default()
        });
        let s = Settings {
            library: vec![Wallpaper {
                kind: "scene".into(),
                path: "scene:clock-3".into(),
                scene: Some(clock),
                ..video(3)
            }],
            ..Settings::default()
        };
        save(&p, &s).unwrap();
        let Loaded::Fine(back) = load(&p).unwrap() else {
            panic!()
        };
        assert!(back.library[0].is_supported());
        assert_eq!(back.library[0].scene(), Some(clock));
    }

    #[test]
    fn scene_options_dropped_by_an_older_version_come_back_as_defaults() {
        use crate::scene::{CalendarOptions, Scene};
        let dir = tempdir().unwrap();
        let p = dir.path().join("settings.toml");
        // What a version without scenes writes back: kind and path, no options.
        fs::write(
            &p,
            "version = 1\n[[library]]\nid = 4\nkind = \"scene\"\npath = \"scene:calendar-4\"\n",
        )
        .unwrap();
        let Loaded::Fine(back) = load(&p).unwrap() else {
            panic!()
        };
        assert_eq!(
            back.library[0].scene,
            Some(Scene::Calendar(CalendarOptions::default()))
        );
    }

    #[test]
    fn unknown_kind_survives() {
        let dir = tempdir().unwrap();
        let p = dir.path().join("settings.toml");
        let s = Settings {
            library: vec![Wallpaper {
                kind: "web".into(),
                ..video(3)
            }],
            ..Settings::default()
        };
        save(&p, &s).unwrap();
        let Loaded::Fine(back) = load(&p).unwrap() else {
            panic!()
        };
        assert!(!back.library[0].is_supported());
        assert!(video(1).is_supported());
        save(&p, &back).unwrap();
        let Loaded::Fine(again) = load(&p).unwrap() else {
            panic!()
        };
        assert_eq!(again.library[0].kind, "web");
    }

    #[test]
    fn values_are_limited() {
        let dir = tempdir().unwrap();
        let p = dir.path().join("settings.toml");
        let item = |id: u64, speed: &str, vol: &str| {
            format!(
                "[[library]]\nid = {id}\nkind = \"video\"\npath = \"a.mp4\"\nspeed = {speed}\nvolume = {vol}\n"
            )
        };
        let text = item(1, "99.0", "7.0") + &item(2, "0.0", "-1.0") + &item(3, "nan", "nan");
        fs::write(&p, text).unwrap();
        let Loaded::Fine(s) = load(&p).unwrap() else {
            panic!()
        };
        assert_eq!((s.library[0].speed, s.library[0].volume), (4.0, 1.0));
        assert_eq!((s.library[1].speed, s.library[1].volume), (0.25, 0.0));
        assert_eq!((s.library[2].speed, s.library[2].volume), (1.0, 0.0));
    }

    #[test]
    fn first_save_creates_the_folder() {
        let dir = tempdir().unwrap();
        let p = dir.path().join("one").join("two").join("settings.toml");
        let s = Settings {
            theme: Theme::Light,
            ..Settings::default()
        };
        save(&p, &s).unwrap();
        assert_eq!(load(&p).unwrap(), Loaded::Fine(s));
    }

    #[test]
    fn failed_save_keeps_old_file() {
        let dir = tempdir().unwrap();
        let p = dir.path().join("settings.toml");
        fs::write(&p, "old").unwrap();
        // A directory sits where the temporary file must go.
        fs::create_dir(dir.path().join("settings.toml.tmp")).unwrap();
        assert!(save(&p, &Settings::default()).is_err());
        assert_eq!(fs::read(&p).unwrap(), b"old");
    }

    #[test]
    fn stale_assignments_are_dropped() {
        let dir = tempdir().unwrap();
        let p = dir.path().join("settings.toml");
        let mut s = Settings {
            library: vec![video(1)],
            ..Settings::default()
        };
        s.assigned.insert("a".into(), 1);
        s.assigned.insert("b".into(), 2);
        save(&p, &s).unwrap();
        let Loaded::Fine(back) = load(&p).unwrap() else {
            panic!()
        };
        assert_eq!(back.assigned.len(), 1);
        assert_eq!(back.assigned["a"], 1);
    }

    #[test]
    fn config_dir_prefers_override() {
        let o = OsString::from("over");
        let a = OsString::from("roaming");
        assert_eq!(
            config_dir(Some(&o), Some(&a), "ExampleApp"),
            Some(PathBuf::from("over"))
        );
        assert_eq!(
            config_dir(None, Some(&a), "ExampleApp"),
            Some(PathBuf::from("roaming").join("ExampleApp"))
        );
        assert_eq!(
            config_dir(Some(OsStr::new("")), Some(&a), "ExampleApp"),
            Some(PathBuf::from("roaming").join("ExampleApp"))
        );
        assert_eq!(config_dir(None, None, "ExampleApp"), None);
    }
}
