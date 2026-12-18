//! Taskbar look: which look each taskbar should have, and how it can be applied.

use serde::{Deserialize, Serialize};

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, Default)]
#[serde(rename_all = "lowercase")]
pub enum Look {
    /// Windows draws the taskbar its own way.
    Normal,
    /// See-through, with an optional tint.
    #[default]
    Clear,
    /// A solid colour.
    Opaque,
    /// Frosted glass.
    Acrylic,
    /// Plain blur; only the accent method has it.
    Blur,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
pub struct Appearance {
    pub look: Look,
    /// 0xAARRGGBB.
    pub color: u32,
    /// The thin line along the taskbar's top edge (Windows 11).
    pub line: bool,
}

impl Default for Appearance {
    fn default() -> Self {
        Appearance {
            look: Look::Clear,
            color: 0x0000_0000,
            line: true,
        }
    }
}

impl Appearance {
    pub const NORMAL: Appearance = Appearance {
        look: Look::Normal,
        color: 0,
        line: true,
    };
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, Default)]
#[serde(default)]
pub struct TaskbarSettings {
    pub on: bool,
    /// Windows 11 22H2 and later: the person allowed the part that works inside Explorer.
    pub explorer_part: bool,
    /// The person agreed to use the Explorer part on a Windows build it was not tested on.
    pub untested_ok: bool,
    pub desktop: Appearance,
    pub visible_window: Option<Appearance>,
    pub maximised_window: Option<Appearance>,
    pub start_open: Option<Appearance>,
    pub search_open: Option<Appearance>,
    pub task_view_open: Option<Appearance>,
}

/// What is going on at one taskbar's display.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub struct Situation {
    pub window_visible: bool,
    pub window_maximised: bool,
    pub start_open: bool,
    pub search_open: bool,
    pub task_view_open: bool,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Method {
    /// One Windows call on the taskbar window (Windows 10, Windows 11 21H2).
    Accent,
    /// The part loaded into Explorer (Windows 11 22H2 and later).
    ExplorerPart,
    /// Newer Windows 11 without the Explorer part allowed.
    NotHere,
}

/// First Windows 11 build whose taskbar is drawn inside Explorer with XAML.
pub const FIRST_XAML_TASKBAR_BUILD: u32 = 22621;

/// The look a taskbar should have now. The more specific situation wins:
/// Task View, then Start, then search, then a maximised window, then any
/// visible window, then the desktop.
pub fn appearance_for(s: &TaskbarSettings, now: &Situation) -> Appearance {
    if !s.on {
        return Appearance::NORMAL;
    }
    [
        (now.task_view_open, s.task_view_open),
        (now.start_open, s.start_open),
        (now.search_open, s.search_open),
        (now.window_maximised, s.maximised_window),
        (now.window_visible, s.visible_window),
    ]
    .into_iter()
    .find_map(|(happening, look)| look.filter(|_| happening))
    .unwrap_or(s.desktop)
}

pub fn method_for(build: u32, explorer_part: bool) -> Method {
    match (build >= FIRST_XAML_TASKBAR_BUILD, explorer_part) {
        (false, _) => Method::Accent,
        (true, true) => Method::ExplorerPart,
        (true, false) => Method::NotHere,
    }
}

/// The look actually used with a method; the Explorer part has no plain blur.
pub fn usable(look: Look, method: Method) -> Look {
    match (method, look) {
        (Method::NotHere, _) => Look::Normal,
        (Method::ExplorerPart, Look::Blur) => Look::Acrylic,
        (_, l) => l,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn look(l: Look) -> Appearance {
        Appearance {
            look: l,
            color: 0x1122_3344,
            line: false,
        }
    }

    fn on() -> TaskbarSettings {
        TaskbarSettings {
            on: true,
            desktop: look(Look::Clear),
            ..TaskbarSettings::default()
        }
    }

    fn every() -> Situation {
        Situation {
            window_visible: true,
            window_maximised: true,
            start_open: true,
            search_open: true,
            task_view_open: true,
        }
    }

    #[test]
    fn off_is_always_normal() {
        let s = TaskbarSettings {
            on: false,
            task_view_open: Some(look(Look::Opaque)),
            ..on()
        };
        assert_eq!(appearance_for(&s, &every()), Appearance::NORMAL);
        assert_eq!(
            appearance_for(&s, &Situation::default()),
            Appearance::NORMAL
        );
    }

    #[test]
    fn desktop_look_when_nothing_is_open() {
        assert_eq!(
            appearance_for(&on(), &Situation::default()),
            look(Look::Clear)
        );
    }

    #[test]
    fn situation_priority() {
        let s = TaskbarSettings {
            visible_window: Some(look(Look::Blur)),
            maximised_window: Some(look(Look::Opaque)),
            start_open: Some(look(Look::Acrylic)),
            search_open: Some(look(Look::Normal)),
            task_view_open: Some(Appearance {
                color: 1,
                ..look(Look::Opaque)
            }),
            ..on()
        };
        let mut now = every();
        assert_eq!(appearance_for(&s, &now).color, 1, "task view wins");
        now.task_view_open = false;
        assert_eq!(appearance_for(&s, &now).look, Look::Acrylic, "then start");
        now.start_open = false;
        assert_eq!(appearance_for(&s, &now).look, Look::Normal, "then search");
        now.search_open = false;
        assert_eq!(
            appearance_for(&s, &now).look,
            Look::Opaque,
            "then maximised"
        );
        now.window_maximised = false;
        assert_eq!(appearance_for(&s, &now).look, Look::Blur, "then visible");
        now.window_visible = false;
        assert_eq!(appearance_for(&s, &now).look, Look::Clear, "then desktop");
    }

    #[test]
    fn unset_situation_falls_through() {
        let s = TaskbarSettings {
            visible_window: Some(look(Look::Opaque)),
            ..on()
        };
        let now = Situation {
            window_visible: true,
            window_maximised: true,
            start_open: true,
            ..Situation::default()
        };
        assert_eq!(appearance_for(&s, &now).look, Look::Opaque);
    }

    #[test]
    fn method_by_build() {
        assert_eq!(method_for(19045, false), Method::Accent);
        assert_eq!(method_for(19045, true), Method::Accent);
        assert_eq!(method_for(22000, true), Method::Accent);
        assert_eq!(method_for(22621, false), Method::NotHere);
        assert_eq!(method_for(26300, false), Method::NotHere);
        assert_eq!(method_for(26300, true), Method::ExplorerPart);
    }

    #[test]
    fn blur_only_with_accent() {
        assert_eq!(usable(Look::Blur, Method::ExplorerPart), Look::Acrylic);
        assert_eq!(usable(Look::Blur, Method::Accent), Look::Blur);
        assert_eq!(usable(Look::Clear, Method::ExplorerPart), Look::Clear);
        assert_eq!(usable(Look::Opaque, Method::NotHere), Look::Normal);
    }

    #[test]
    fn settings_round_trip_through_toml() {
        let s = TaskbarSettings {
            start_open: Some(look(Look::Acrylic)),
            ..on()
        };
        let text = toml::to_string(&s).unwrap();
        assert_eq!(toml::from_str::<TaskbarSettings>(&text).unwrap(), s);
    }
}
