//! Taskbar look: which look each taskbar should have, and how it can be applied.

use crate::pause::{AppWindow, Area};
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

/// Windows builds the Explorer part was checked on (design notes, section 16).
pub const TESTED_BUILDS: &[u32] = &[26300];

pub fn tested(build: u32) -> bool {
    TESTED_BUILDS.contains(&build)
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

/// A system window that changes the taskbar's situation when in front.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Special {
    Start,
    Search,
    /// Newer Windows 11 shows Start and search in the same window of the
    /// same program, which cannot be told apart without reading its title.
    StartOrSearch,
    TaskView,
}

/// Recognises Start, search and Task View from the foreground window's
/// program (lower case) and window class.
pub fn special(program: &str, class: &str) -> Option<Special> {
    match (program, class) {
        ("startmenuexperiencehost.exe", _) => Some(Special::Start),
        ("searchhost.exe", _) => Some(Special::StartOrSearch),
        ("searchapp.exe", _) => Some(Special::Search),
        ("explorer.exe", "XamlExplorerHostIslandWindow" | "MultitaskingViewFrame") => {
            Some(Special::TaskView)
        }
        _ => None,
    }
}

/// What is going on at a display, from the open windows (`work` is the
/// display's area without the taskbar) and the foreground system window.
pub fn situation(work: Area, windows: &[AppWindow], front: Option<Special>) -> Situation {
    let shown = windows
        .iter()
        .filter(|w| !w.minimized && !w.cloaked && !w.transparent && !w.ours)
        .filter(|w| overlaps(w.area, work));
    let mut s = Situation {
        start_open: matches!(front, Some(Special::Start | Special::StartOrSearch)),
        search_open: matches!(front, Some(Special::Search | Special::StartOrSearch)),
        task_view_open: front == Some(Special::TaskView),
        ..Situation::default()
    };
    for w in shown {
        s.window_visible = true;
        s.window_maximised |= covers(w.area, work);
    }
    s
}

fn overlaps(a: Area, b: Area) -> bool {
    a.left < b.right && b.left < a.right && a.top < b.bottom && b.top < a.bottom
}

fn covers(a: Area, b: Area) -> bool {
    a.left <= b.left && a.top <= b.top && a.right >= b.right && a.bottom >= b.bottom
}

/// One situation for all taskbars: something counts if it happens anywhere.
pub fn combined(each: &[Situation]) -> Situation {
    each.iter().fold(Situation::default(), |a, b| Situation {
        window_visible: a.window_visible || b.window_visible,
        window_maximised: a.window_maximised || b.window_maximised,
        start_open: a.start_open || b.start_open,
        search_open: a.search_open || b.search_open,
        task_view_open: a.task_view_open || b.task_view_open,
    })
}

/// COM class id of the Explorer part, which Windows creates inside Explorer.
pub const EXPLORER_PART_CLSID: u128 = 0x3f6b_8a2e_5c4d_4e7f_9a1b_7d2c_6e8f_0a54;
/// Registered window message carrying a `Command` to the taskbar's thread.
pub const COMMAND_MESSAGE: &str = "MovingWallpaper.TaskbarCommand";
/// Registered window message from the Explorer part back to the core:
/// wParam = elements changed, lParam = a `PartStatus` number.
pub const STATUS_MESSAGE: &str = "MovingWallpaper.TaskbarStatus";
/// Names of the connection must start with this; Explorer keeps one per process.
pub const ENDPOINT_PREFIX: &str = "VisualDiagConnection";

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
#[repr(isize)]
pub enum PartStatus {
    /// Running; wParam says how many elements show our look.
    Working = 0,
    /// The part in Explorer is from another version of the app.
    WrongVersion = 1,
    /// The part's hook is in place: commands reach it from now on.
    Ready = 2,
}

/// What the core tells the Explorer part when it connects.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct PartInit {
    pub version: String,
    pub core_pid: u32,
    /// The core's window, for status messages.
    pub core_window: isize,
}

pub fn init_data(i: &PartInit) -> String {
    format!("{};{};{}", i.version, i.core_pid, i.core_window)
}

pub fn parse_init(text: &str) -> Option<PartInit> {
    let mut parts = text.split(';');
    let version = parts.next().filter(|v| !v.is_empty())?.to_string();
    let core_pid = parts.next()?.parse().ok()?;
    let core_window = parts.next()?.parse().ok()?;
    if parts.next().is_some() {
        return None;
    }
    Some(PartInit {
        version,
        core_pid,
        core_window,
    })
}

/// What the core asks the Explorer part to show on every taskbar.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Command {
    pub look: Look,
    pub color: u32,
    pub line: bool,
}

impl Command {
    /// Windows' own taskbar.
    pub const RESTORE: Command = Command {
        look: Look::Normal,
        color: 0,
        line: true,
    };

    pub fn from_appearance(a: Appearance) -> Command {
        Command {
            look: a.look,
            color: a.color,
            line: a.line,
        }
    }
}

/// Marks our messages' wParam, so stray ones are ignored.
const COMMAND_MAGIC: usize = 0x4D57_0000;

/// Packs a command into a window message's wParam and lParam.
pub fn encode(c: Command) -> (usize, isize) {
    let look = match c.look {
        Look::Normal => 0,
        Look::Clear => 1,
        Look::Opaque => 2,
        Look::Acrylic => 3,
        Look::Blur => 4,
    };
    let line = if c.line { 0x100 } else { 0 };
    (COMMAND_MAGIC | line | look, c.color as i32 as isize)
}

pub fn decode(wparam: usize, lparam: isize) -> Option<Command> {
    if wparam & 0xFFFF_0000 != COMMAND_MAGIC || wparam & 0xFE00 != 0 {
        return None;
    }
    let look = match wparam & 0xFF {
        0 => Look::Normal,
        1 => Look::Clear,
        2 => Look::Opaque,
        3 => Look::Acrylic,
        4 => Look::Blur,
        _ => return None,
    };
    Some(Command {
        look,
        color: lparam as i32 as u32,
        line: wparam & 0x100 != 0,
    })
}

/// The two rectangles that draw the Windows 11 taskbar background.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Part {
    /// "BackgroundFill": the bar.
    Fill,
    /// "BackgroundStroke": the thin line along the top.
    Stroke,
}

impl Part {
    pub fn from_name(name: &str) -> Option<Part> {
        match name {
            "BackgroundFill" => Some(Part::Fill),
            "BackgroundStroke" => Some(Part::Stroke),
            _ => None,
        }
    }
}

/// What to paint a part with; `None` from `paint_for` means Windows' own.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Paint {
    /// 0xAARRGGBB.
    Solid(u32),
    /// Frosted, tinted with 0xAARRGGBB.
    Acrylic(u32),
}

pub fn paint_for(part: Part, c: Command) -> Option<Paint> {
    match (part, c.look) {
        (_, Look::Normal) => None,
        (Part::Stroke, _) => (!c.line).then_some(Paint::Solid(0)),
        (Part::Fill, Look::Clear) => Some(Paint::Solid(c.color)),
        (Part::Fill, Look::Opaque) => Some(Paint::Solid(c.color | 0xFF00_0000)),
        (Part::Fill, Look::Acrylic | Look::Blur) => Some(Paint::Acrylic(c.color)),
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
    fn command_round_trip() {
        for look in [
            Look::Normal,
            Look::Clear,
            Look::Opaque,
            Look::Acrylic,
            Look::Blur,
        ] {
            for line in [true, false] {
                let c = Command {
                    look,
                    color: 0x80FF_0010,
                    line,
                };
                let (w, l) = encode(c);
                assert_eq!(decode(w, l), Some(c));
            }
        }
    }

    #[test]
    fn stray_messages_are_ignored() {
        assert_eq!(decode(0, 0), None);
        assert_eq!(decode(1, 0), None);
        let (w, l) = encode(Command::RESTORE);
        assert_eq!(decode(w ^ 0x0100_0000, l), None, "wrong magic");
        assert_eq!(decode((w & !0xff) | 0x7f, l), None, "unknown look");
    }

    #[test]
    fn colour_keeps_all_bits() {
        let (w, l) = encode(Command {
            color: 0xFFFF_FFFF,
            ..Command::RESTORE
        });
        assert_eq!(decode(w, l).unwrap().color, 0xFFFF_FFFF);
    }

    #[test]
    fn parts_by_name() {
        assert_eq!(Part::from_name("BackgroundFill"), Some(Part::Fill));
        assert_eq!(Part::from_name("BackgroundStroke"), Some(Part::Stroke));
        assert_eq!(Part::from_name("BackgroundElement"), None);
    }

    #[test]
    fn paints() {
        let c = |look, color, line| Command { look, color, line };
        assert_eq!(paint_for(Part::Fill, Command::RESTORE), None);
        assert_eq!(paint_for(Part::Stroke, Command::RESTORE), None);
        assert_eq!(
            paint_for(Part::Fill, c(Look::Clear, 0x2000_00FF, true)),
            Some(Paint::Solid(0x2000_00FF))
        );
        assert_eq!(
            paint_for(Part::Fill, c(Look::Opaque, 0x2000_00FF, true)),
            Some(Paint::Solid(0xFF00_00FF)),
            "opaque ignores transparency"
        );
        assert_eq!(
            paint_for(Part::Fill, c(Look::Acrylic, 0x4011_2233, true)),
            Some(Paint::Acrylic(0x4011_2233))
        );
        assert_eq!(
            paint_for(Part::Fill, c(Look::Blur, 0x4011_2233, true)),
            Some(Paint::Acrylic(0x4011_2233)),
            "no plain blur inside Explorer"
        );
        assert_eq!(paint_for(Part::Stroke, c(Look::Clear, 0, true)), None);
        assert_eq!(
            paint_for(Part::Stroke, c(Look::Clear, 0, false)),
            Some(Paint::Solid(0))
        );
        assert_eq!(
            paint_for(Part::Stroke, c(Look::Normal, 0, false)),
            None,
            "normal is Windows' own, line included"
        );
    }

    #[test]
    fn init_round_trip() {
        let i = PartInit {
            version: "0.1.0".into(),
            core_pid: 4242,
            core_window: 0x1_0164,
        };
        assert_eq!(parse_init(&init_data(&i)), Some(i));
    }

    #[test]
    fn bad_init_is_refused() {
        for text in [
            "",
            ";1;2",
            "0.1.0;x;2",
            "0.1.0;1",
            "0.1.0;1;2;3",
            "0.1.0;1;y",
        ] {
            assert_eq!(parse_init(text), None, "{text:?}");
        }
    }

    fn win(left: i32, top: i32, right: i32, bottom: i32) -> AppWindow {
        AppWindow {
            area: Area {
                left,
                top,
                right,
                bottom,
            },
            program: "app.exe".into(),
            minimized: false,
            cloaked: false,
            transparent: false,
            ours: false,
        }
    }

    const WORK: Area = Area {
        left: 0,
        top: 0,
        right: 1920,
        bottom: 1032,
    };

    #[test]
    fn special_windows() {
        assert_eq!(
            special("startmenuexperiencehost.exe", "Windows.UI.Core.CoreWindow"),
            Some(Special::Start)
        );
        assert_eq!(
            special("searchhost.exe", "Windows.UI.Core.CoreWindow"),
            Some(Special::StartOrSearch),
            "newer Windows 11 shows Start and search in one window"
        );
        assert_eq!(
            special("searchapp.exe", "Windows.UI.Core.CoreWindow"),
            Some(Special::Search)
        );
        assert_eq!(
            special("explorer.exe", "XamlExplorerHostIslandWindow"),
            Some(Special::TaskView)
        );
        assert_eq!(
            special("explorer.exe", "MultitaskingViewFrame"),
            Some(Special::TaskView)
        );
        assert_eq!(
            special("explorer.exe", "CabinetWClass"),
            None,
            "a folder window"
        );
        assert_eq!(special("app.exe", "Windows.UI.Core.CoreWindow"), None);
    }

    #[test]
    fn empty_desktop() {
        assert_eq!(situation(WORK, &[], None), Situation::default());
    }

    #[test]
    fn a_window_on_this_display_is_visible() {
        let s = situation(WORK, &[win(100, 100, 800, 600)], None);
        assert!(s.window_visible);
        assert!(!s.window_maximised);
    }

    #[test]
    fn a_window_covering_the_work_area_is_maximised() {
        // Maximised windows overhang the work area by a few pixels.
        let s = situation(WORK, &[win(-8, -8, 1928, 1040)], None);
        assert!(s.window_visible && s.window_maximised);
        let exact = situation(WORK, &[win(0, 0, 1920, 1032)], None);
        assert!(exact.window_maximised);
    }

    #[test]
    fn windows_elsewhere_or_hidden_do_not_count() {
        let mut minimised = win(100, 100, 800, 600);
        minimised.minimized = true;
        let mut cloaked = win(100, 100, 800, 600);
        cloaked.cloaked = true;
        let mut overlay = win(0, 0, 1920, 1080);
        overlay.transparent = true;
        let mut ours = win(0, 0, 1920, 1080);
        ours.ours = true;
        let other_display = win(1920, 0, 3840, 1032);
        let s = situation(
            WORK,
            &[minimised, cloaked, overlay, ours, other_display],
            None,
        );
        assert_eq!(s, Situation::default());
    }

    #[test]
    fn front_system_window_is_noted() {
        assert!(situation(WORK, &[], Some(Special::Start)).start_open);
        assert!(situation(WORK, &[], Some(Special::Search)).search_open);
        assert!(situation(WORK, &[], Some(Special::TaskView)).task_view_open);
    }

    #[test]
    fn shared_start_and_search_window_counts_as_both() {
        let s = situation(WORK, &[], Some(Special::StartOrSearch));
        assert!(s.start_open && s.search_open);
        let mut t = TaskbarSettings {
            on: true,
            search_open: Some(Appearance::NORMAL),
            ..TaskbarSettings::default()
        };
        assert_eq!(
            appearance_for(&t, &s),
            Appearance::NORMAL,
            "search look when Start has none"
        );
        t.start_open = Some(Appearance {
            look: Look::Opaque,
            ..Appearance::NORMAL
        });
        assert_eq!(
            appearance_for(&t, &s).look,
            Look::Opaque,
            "Start look first"
        );
    }

    #[test]
    fn combined_counts_anything_anywhere() {
        let a = Situation {
            window_visible: true,
            ..Situation::default()
        };
        let b = Situation {
            window_maximised: true,
            window_visible: true,
            ..Situation::default()
        };
        let c = combined(&[a, b]);
        assert!(c.window_visible && c.window_maximised);
        assert_eq!(combined(&[]), Situation::default());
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
