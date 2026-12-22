//! Scenes: wallpapers the app draws itself. A clock among rising lanterns, a
//! calendar by a moonlit sea, and a pond whose koi come to the mouse.

pub mod art;
pub mod calendar;
pub mod clock;
pub mod face;
mod lanterns;
pub mod layout;
pub mod mesh;
mod pond;
mod sea;
pub mod show;

use art::{Op, P};
use clock::LocalTime;

use serde::{Deserialize, Serialize};

/// Share of the display's shorter side a clock or calendar may take.
pub const SIZE_MIN: f32 = 0.1;
pub const SIZE_MAX: f32 = 0.6;

#[derive(Debug, Clone, Copy, PartialEq, Serialize, Deserialize)]
#[serde(tag = "kind", rename_all = "lowercase")]
pub enum Scene {
    Clock(ClockOptions),
    Calendar(CalendarOptions),
    /// Took the place of moving hills, so entries of that name still load.
    #[serde(alias = "hills")]
    Pond(PondOptions),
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
    /// The scene's own moving picture, brighter in light mode.
    #[default]
    #[serde(alias = "hills")]
    Moving,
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
            backdrop: Backdrop::Moving,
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
            place: Place::Left,
            size: 0.45,
            backdrop: Backdrop::Moving,
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
pub struct PondOptions {
    /// The koi come to the mouse.
    pub follow_mouse: bool,
}

impl Default for PondOptions {
    fn default() -> Self {
        PondOptions { follow_mouse: true }
    }
}

/// What a scene is drawn from at one moment.
#[derive(Debug, Clone, Copy)]
pub struct Moment<'a> {
    /// The picture's, in pixels.
    pub size: (u32, u32),
    pub dark: bool,
    /// Seconds since the scene started.
    pub t: f64,
    pub now: &'a LocalTime,
    /// The mouse, if it is over the picture.
    pub mouse: Option<P>,
}

/// The moving picture of one scene, with what it remembers between moments.
#[derive(Default)]
pub struct Stage {
    pond: Option<pond::Pond>,
    last: f64,
}

impl Stage {
    pub fn draw(&mut self, scene: &Scene, m: &Moment) -> Vec<Op> {
        let backdrop = |b: Backdrop, moving: &dyn Fn() -> Vec<Op>| match b {
            Backdrop::Moving => moving(),
            Backdrop::Colour { color } => vec![Op::Sky(vec![(0.0, color), (1.0, color)])],
        };
        match scene {
            Scene::Clock(c) => backdrop(c.backdrop, &|| lanterns::draw(m.size, m.t, m.dark)),
            Scene::Calendar(c) => backdrop(c.backdrop, &|| {
                sea::draw(m.size, m.t, m.dark, m.now, c.place)
            }),
            Scene::Pond(p) => {
                let pond = self.pond.get_or_insert_with(|| pond::Pond::new(m.size));
                pond.step((m.t - self.last) as f32, m.mouse.filter(|_| p.follow_mouse));
                self.last = m.t;
                pond.draw(m.dark)
            }
        }
    }
}

impl Scene {
    /// The word used in a scene entry's path, `scene:<word>-<id>`.
    pub fn word(&self) -> &'static str {
        match self {
            Scene::Clock(_) => "clock",
            Scene::Calendar(_) => "calendar",
            Scene::Pond(_) => "pond",
        }
    }

    /// One of each, as they come with the app.
    pub fn all() -> [Scene; 3] {
        [
            Scene::Clock(ClockOptions::default()),
            Scene::Calendar(CalendarOptions::default()),
            Scene::Pond(PondOptions::default()),
        ]
    }

    /// Whether the picture itself moves, not only a clock on it.
    pub fn moves(&self) -> bool {
        match self {
            Scene::Clock(c) => c.backdrop == Backdrop::Moving,
            Scene::Calendar(c) => c.backdrop == Backdrop::Moving,
            Scene::Pond(_) => true,
        }
    }

    /// Whether text on it stands on something light.
    pub fn light_behind(&self, dark: bool) -> bool {
        match self {
            Scene::Clock(ClockOptions {
                backdrop: Backdrop::Colour { color },
                ..
            })
            | Scene::Calendar(CalendarOptions {
                backdrop: Backdrop::Colour { color },
                ..
            }) => face::is_light(*color),
            _ => !dark,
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
            "pond" | "hills" => Some(Scene::Pond(PondOptions::default())),
            _ => None,
        }
    }

    /// Pulls hand-edited values into their allowed range.
    pub fn clamp_values(&mut self) {
        let size = match self {
            Scene::Clock(c) => Some((&mut c.size, ClockOptions::default().size)),
            Scene::Calendar(c) => Some((&mut c.size, CalendarOptions::default().size)),
            Scene::Pond(_) => None,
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
            Scene::Pond(PondOptions::default()),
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
            Some(Scene::Pond(PondOptions::default()))
        );
        assert_eq!(
            Scene::from_path("scene:pond-1"),
            Some(Scene::Pond(PondOptions::default()))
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
        let s = showing(Scene::Pond(PondOptions::default()), &[&a], None).unwrap();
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
            showing(Scene::Pond(PondOptions::default()), &[], None),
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

    #[test]
    fn entries_from_before_the_pond_still_load() {
        let s: Scene =
            toml::from_str("kind = \"hills\"\nfollow_mouse = false\nlight = true\n").unwrap();
        assert_eq!(
            s,
            Scene::Pond(PondOptions {
                follow_mouse: false
            })
        );
        let s: Scene = toml::from_str("kind = \"clock\"\n[backdrop]\nkind = \"hills\"\n").unwrap();
        assert_eq!(s, Scene::Clock(ClockOptions::default()));
    }

    fn moment(now: &LocalTime, t: f64, dark: bool) -> Moment<'_> {
        Moment {
            size: (1920, 1080),
            dark,
            t,
            now,
            mouse: None,
        }
    }

    const NOW: LocalTime = LocalTime {
        year: 2026,
        month: 12,
        day: 22,
        weekday: 1,
        hour: 21,
        minute: 47,
        second: 0,
        millis: 0,
    };

    #[test]
    fn every_scene_moves_and_covers_the_picture() {
        for scene in Scene::all() {
            for dark in [true, false] {
                let mut stage = Stage::default();
                let first = stage.draw(&scene, &moment(&NOW, 0.0, dark));
                let later = stage.draw(&scene, &moment(&NOW, 0.05, dark));
                assert!(matches!(first[0], Op::Sky(_)), "{scene:?}");
                assert_ne!(first, later, "{scene:?} moves");
            }
        }
    }

    /// Everything a painter gets must be a number, also after a week.
    #[test]
    fn nothing_breaks_after_days_or_at_odd_sizes() {
        for scene in Scene::all() {
            for size in [(1, 1), (320, 180), (1080, 1920), (3840, 1080)] {
                for t in [0.0, 0.1, 604_800.3, 1e9] {
                    let mut m = moment(&NOW, t, true);
                    m.size = size;
                    let text = format!("{:?}", Stage::default().draw(&scene, &m));
                    assert!(
                        !text.contains("NaN") && !text.contains("inf"),
                        "{scene:?} {size:?} {t}"
                    );
                }
            }
        }
    }

    #[test]
    fn a_plain_colour_does_not_move() {
        let plain = Scene::Clock(ClockOptions {
            backdrop: Backdrop::Colour { color: 0x123456 },
            ..ClockOptions::default()
        });
        assert!(!plain.moves());
        assert!(!plain.light_behind(false));
    }
}
