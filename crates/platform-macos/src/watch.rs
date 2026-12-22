//! What counts as a window, what counts as news, and how often to look.
//!
//! macOS tells an app when others start, hide or come to the front, but not
//! when a window moves, opens or closes. So the window list is looked at
//! again now and then, and only a difference is passed on.

use engine::pause::{AppWindow, Area};
pub use engine::watch::{Event, Notice, Seen, Watch};

use crate::geometry::Rect;

/// How often to look while other windows are on the screen.
pub const BUSY_S: f64 = 1.0;
/// How often to look at an empty desktop: only a new window can come.
pub const EMPTY_S: f64 = 5.0;

/// One entry of the window list. Titles are not asked for: reading them needs
/// the person's permission to record the screen.
#[derive(Debug, Clone, PartialEq)]
pub struct Listed {
    pub pid: i32,
    /// The program's name.
    pub owner: String,
    /// 0 is an ordinary window, also a full-screen one. The desktop is below;
    /// the Dock, menus and the menu bar are above.
    pub layer: i64,
    pub alpha: f64,
    /// In points, from the top left of the main display.
    pub bounds: Rect,
}

/// The windows that can cover the wallpaper or count as an open app.
/// `ours`: the processes of this app.
pub fn app_windows(list: &[Listed], ours: &[i32]) -> Vec<AppWindow> {
    list.iter()
        .filter(|w| w.layer == 0 && w.bounds.width > 0.0 && w.bounds.height > 0.0)
        .map(|w| {
            let b = w.bounds;
            AppWindow {
                area: Area {
                    left: b.x.round() as i32,
                    top: b.y.round() as i32,
                    right: (b.x + b.width).round() as i32,
                    bottom: (b.y + b.height).round() as i32,
                },
                program: w.owner.clone(),
                // The list holds only what is on the screen.
                minimized: false,
                cloaked: false,
                transparent: w.alpha <= 0.0,
                ours: ours.contains(&w.pid),
            }
        })
        .collect()
}

/// `source`: what macOS says gives the power now.
pub fn on_battery(source: Option<&str>) -> bool {
    source == Some("Battery Power")
}

/// Seconds until the next look; `None` while nobody can see the desktop.
pub fn next_look(watch: &Watch) -> Option<f64> {
    if watch.hidden() {
        None
    } else if watch.seen().windows.iter().any(|w| !w.ours) {
        Some(BUSY_S)
    } else {
        Some(EMPTY_S)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn listed(owner: &str, layer: i64) -> Listed {
        Listed {
            pid: 100,
            owner: owner.into(),
            layer,
            alpha: 1.0,
            bounds: Rect {
                x: 10.0,
                y: 38.0,
                width: 800.5,
                height: 600.0,
            },
        }
    }

    fn seen(windows: usize) -> Seen {
        let list = vec![listed("Notes", 0); windows];
        Seen {
            windows: app_windows(&list, &[]),
            ..Seen::default()
        }
    }

    #[test]
    fn an_ordinary_window_counts() {
        let windows = app_windows(&[listed("Notes", 0)], &[]);
        assert_eq!(
            windows,
            vec![AppWindow {
                area: Area {
                    left: 10,
                    top: 38,
                    right: 811,
                    bottom: 638
                },
                program: "Notes".into(),
                minimized: false,
                cloaked: false,
                transparent: false,
                ours: false,
            }]
        );
    }

    #[test]
    fn system_windows_do_not_count() {
        let list = [
            listed("Dock", 20),
            listed("Window Server", 24),
            listed("Control Center", 25),
            // The desktop picture and the desktop icons.
            listed("Dock", -2_147_483_624),
            listed("Finder", -2_147_483_603),
        ];
        assert_eq!(app_windows(&list, &[]), vec![]);
    }

    #[test]
    fn own_windows_are_marked() {
        let windows = app_windows(&[listed("Settings", 0)], &[7, 100]);
        assert!(windows[0].ours);
    }

    #[test]
    fn an_invisible_window_covers_nothing() {
        let mut ghost = listed("Overlay", 0);
        ghost.alpha = 0.0;
        assert!(app_windows(&[ghost], &[])[0].transparent);
    }

    #[test]
    fn a_window_without_size_is_left_out() {
        let mut flat = listed("Helper", 0);
        flat.bounds.height = 0.0;
        assert_eq!(app_windows(&[flat], &[]), vec![]);
    }

    #[test]
    fn battery_needs_no_mains() {
        assert!(on_battery(Some("Battery Power")));
        assert!(!on_battery(Some("AC Power")));
        // A desktop computer on its emergency supply is not a laptop.
        assert!(!on_battery(Some("UPS Power")));
        assert!(!on_battery(None));
    }

    #[test]
    fn no_look_while_nobody_can_see() {
        let mut w = Watch::default();
        assert_eq!(next_look(&w), Some(EMPTY_S));
        w.look(seen(1));
        assert_eq!(next_look(&w), Some(BUSY_S));
        w.notice(Notice::ScreensOff);
        assert_eq!(next_look(&w), None);
        w.notice(Notice::ScreensOn);
        w.notice(Notice::Locked);
        assert_eq!(next_look(&w), None);
        w.notice(Notice::Unlocked);
        assert_eq!(next_look(&w), Some(BUSY_S));
    }

    #[test]
    fn own_windows_alone_are_an_empty_desktop() {
        let mut w = Watch::default();
        w.look(Seen {
            windows: app_windows(&[listed("Settings", 0)], &[100]),
            ..Seen::default()
        });
        assert_eq!(next_look(&w), Some(EMPTY_S));
    }
}
