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

    /// Shows the time or the day, so an old picture of it would be wrong.
    pub fn tells_time(&self) -> bool {
        matches!(self, Scene::Clock(_) | Scene::Calendar(_))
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

/// Where a scene is shown, worked out from the displays of its session.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct ScenePlay {
    pub scene: Scene,
    /// The picture's size in pixels.
    pub size: (u32, u32),
    /// What the picture covers, in screen pixels.
    pub area: crate::pause::Area,
    /// The main display's work area: clocks and calendars stay inside it.
    pub work: crate::pause::Area,
}

/// `group`: the session's displays. `span`: the area of all displays when
/// one picture is spread across them.
pub fn showing(
    scene: Scene,
    group: &[&crate::Display],
    span: Option<crate::pause::Area>,
) -> Option<ScenePlay> {
    let main = group.iter().find(|d| d.primary).or(group.first())?;
    let size_of = |a: crate::pause::Area| {
        (
            (a.right - a.left).max(1) as u32,
            (a.bottom - a.top).max(1) as u32,
        )
    };
    let (area, size) = match span {
        Some(span) => (span, size_of(span)),
        None => {
            let largest = group
                .iter()
                .map(|d| size_of(d.area))
                .max_by_key(|(w, h)| u64::from(*w) * u64::from(*h))
                .unwrap_or_else(|| size_of(main.area));
            (main.area, largest)
        }
    };
    Some(ScenePlay {
        scene,
        size,
        area,
        work: main.work_area,
    })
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

    fn display(id: &str, left: i32, width: i32, height: i32, primary: bool) -> crate::Display {
        let area = crate::pause::Area {
            left,
            top: 0,
            right: left + width,
            bottom: height,
        };
        crate::Display {
            id: id.into(),
            name: id.into(),
            area,
            work_area: crate::pause::Area {
                bottom: height - 48,
                ..area
            },
            refresh: 60,
            scale: 1.0,
            primary,
        }
    }

    #[test]
    fn one_display_shows_at_its_size() {
        let a = display("A", 0, 2560, 1440, true);
        let s = showing(Scene::Hills(HillsOptions::default()), &[&a], None).unwrap();
        assert_eq!(s.size, (2560, 1440));
        assert_eq!(s.area, a.area);
        assert_eq!(s.work, a.work_area);
    }

    #[test]
    fn same_on_several_uses_the_largest_and_the_main_one() {
        let small = display("A", 0, 1920, 1080, true);
        let big = display("B", 1920, 3840, 2160, false);
        let s = showing(Scene::Clock(ClockOptions::default()), &[&big, &small], None).unwrap();
        assert_eq!(s.size, (3840, 2160));
        assert_eq!(s.area, small.area, "placed for the main display");
        assert_eq!(s.work, small.work_area);
    }

    #[test]
    fn spread_covers_all_with_the_clock_on_the_main_display() {
        let left = display("A", -1920, 1920, 1080, false);
        let main = display("B", 0, 1920, 1080, true);
        let span = crate::pause::Area {
            left: -1920,
            top: 0,
            right: 1920,
            bottom: 1080,
        };
        let s = showing(
            Scene::Clock(ClockOptions::default()),
            &[&left, &main],
            Some(span),
        )
        .unwrap();
        assert_eq!(s.size, (3840, 1080));
        assert_eq!(s.area, span);
        assert_eq!(s.work, main.work_area);
    }

    #[test]
    fn no_display_no_scene() {
        assert_eq!(
            showing(Scene::Hills(HillsOptions::default()), &[], None),
            None
        );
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
