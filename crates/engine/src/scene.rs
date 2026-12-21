//! Scenes: wallpapers the app draws itself (a clock, a calendar, hills that
//! follow the mouse). What each shows and when it must be drawn again.

pub mod calendar;
pub mod clock;
pub mod layout;

use serde::{Deserialize, Serialize};

/// Share of the display's shorter side a clock or calendar may take.
pub const SIZE_MIN: f32 = 0.1;
pub const SIZE_MAX: f32 = 0.6;

#[derive(Debug, Clone, Copy, PartialEq, Serialize, Deserialize)]
#[serde(tag = "kind", rename_all = "lowercase")]
pub enum Scene {
    Clock(ClockOptions),
    Calendar(CalendarOptions),
    Hills(HillsOptions),
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, Default)]
#[serde(rename_all = "lowercase")]
pub enum Face {
    #[default]
    Digital,
    Analogue,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, Default)]
#[serde(rename_all = "snake_case")]
pub enum Place {
    TopLeft,
    Top,
    TopRight,
    Left,
    #[default]
    Centre,
    Right,
    BottomLeft,
    Bottom,
    BottomRight,
}

/// What a clock or calendar is drawn on.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, Default)]
#[serde(tag = "kind", rename_all = "lowercase")]
pub enum Backdrop {
    /// The app's hills, dawn in light mode and dusk in dark mode.
    #[default]
    Hills,
    /// A plain colour, 0xRRGGBB.
    Colour { color: u32 },
}

#[derive(Debug, Clone, Copy, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct ClockOptions {
    pub face: Face,
    /// `None`: as Windows shows the time.
    pub hours24: Option<bool>,
    pub seconds: bool,
    pub date: bool,
    pub place: Place,
    pub size: f32,
    pub backdrop: Backdrop,
}

impl Default for ClockOptions {
    fn default() -> Self {
        ClockOptions {
            face: Face::Digital,
            hours24: None,
            seconds: false,
            date: true,
            place: Place::Centre,
            size: 0.25,
            backdrop: Backdrop::Hills,
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct CalendarOptions {
    pub week_numbers: bool,
    pub place: Place,
    pub size: f32,
    pub backdrop: Backdrop,
}

impl Default for CalendarOptions {
    fn default() -> Self {
        CalendarOptions {
            week_numbers: false,
            place: Place::Centre,
            size: 0.35,
            backdrop: Backdrop::Hills,
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
pub struct HillsOptions {
    /// The hills shift a little with the mouse.
    pub follow_mouse: bool,
    /// A soft light follows the mouse.
    pub light: bool,
}

impl Default for HillsOptions {
    fn default() -> Self {
        HillsOptions {
            follow_mouse: true,
            light: true,
        }
    }
}

impl Scene {
    /// The word used in a scene entry's path, `scene:<word>-<id>`.
    pub fn word(&self) -> &'static str {
        match self {
            Scene::Clock(_) => "clock",
            Scene::Calendar(_) => "calendar",
            Scene::Hills(_) => "hills",
        }
    }

    /// A scene with default options from its entry's path, for entries whose
    /// options an older version of the app dropped.
    pub fn from_path(path: &str) -> Option<Scene> {
        let rest = path.strip_prefix("scene:")?;
        let word = rest.rsplit_once('-').map_or(rest, |(w, _)| w);
        match word {
            "clock" => Some(Scene::Clock(ClockOptions::default())),
            "calendar" => Some(Scene::Calendar(CalendarOptions::default())),
            "hills" => Some(Scene::Hills(HillsOptions::default())),
            _ => None,
        }
    }

    /// Pulls hand-edited values into their allowed range.
    pub fn clamp_values(&mut self) {
        let size = match self {
            Scene::Clock(c) => Some((&mut c.size, ClockOptions::default().size)),
            Scene::Calendar(c) => Some((&mut c.size, CalendarOptions::default().size)),
            Scene::Hills(_) => None,
        };
        if let Some((size, fallback)) = size {
            *size = if size.is_nan() {
                fallback
            } else {
                size.clamp(SIZE_MIN, SIZE_MAX)
            };
        }
    }
}

/// The path of a scene entry: never a file, unique by id.
pub fn scene_path(scene: &Scene, id: u64) -> String {
    format!("scene:{}-{id}", scene.word())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn scenes_round_trip_through_toml() {
        #[derive(Serialize, Deserialize, PartialEq, Debug)]
        struct Holder {
            scene: Scene,
        }
        for scene in [
            Scene::Clock(ClockOptions {
                face: Face::Analogue,
                hours24: Some(true),
                backdrop: Backdrop::Colour { color: 0x123456 },
                ..ClockOptions::default()
            }),
            Scene::Calendar(CalendarOptions::default()),
            Scene::Hills(HillsOptions::default()),
        ] {
            let h = Holder { scene };
            let text = toml::to_string(&h).unwrap();
            assert_eq!(toml::from_str::<Holder>(&text).unwrap(), h, "{text}");
        }
    }

    #[test]
    fn missing_options_take_defaults() {
        let s: Scene = toml::from_str("kind = \"clock\"\nseconds = true\n").unwrap();
        assert_eq!(
            s,
            Scene::Clock(ClockOptions {
                seconds: true,
                ..ClockOptions::default()
            })
        );
    }

    #[test]
    fn paths_name_the_scene() {
        let clock = Scene::Clock(ClockOptions::default());
        assert_eq!(scene_path(&clock, 7), "scene:clock-7");
        assert_eq!(Scene::from_path("scene:clock-7"), Some(clock));
        assert_eq!(
            Scene::from_path("scene:calendar-2"),
            Some(Scene::Calendar(CalendarOptions::default()))
        );
        assert_eq!(
            Scene::from_path("scene:hills-1"),
            Some(Scene::Hills(HillsOptions::default()))
        );
        assert_eq!(Scene::from_path("scene:weather-1"), None);
        assert_eq!(Scene::from_path("C:\\videos\\clock.mp4"), None);
    }

    #[test]
    fn size_is_clamped() {
        let mut s = Scene::Clock(ClockOptions {
            size: 5.0,
            ..ClockOptions::default()
        });
        s.clamp_values();
        let Scene::Clock(c) = s else { panic!() };
        assert_eq!(c.size, SIZE_MAX);
        let mut s = Scene::Calendar(CalendarOptions {
            size: f32::NAN,
            ..CalendarOptions::default()
        });
        s.clamp_values();
        let Scene::Calendar(c) = s else { panic!() };
        assert_eq!(c.size, CalendarOptions::default().size);
    }
}
