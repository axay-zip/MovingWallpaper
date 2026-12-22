//! From what the desktop says about its displays to the engine's list.

use engine::Display;
use engine::pause::Area;

/// What the desktop says about one display.
#[derive(Debug, Clone, Default, PartialEq)]
pub struct Head {
    /// The connector, such as `DP-1`. It changes with the port.
    pub name: String,
    /// Such as `Maker Model Serial (DP-1)`.
    pub description: String,
    /// In the desktop's own units: pixels divided by the scale.
    pub position: (i32, i32),
    pub size: (i32, i32),
    /// The mode's size in pixels, before any rotation.
    pub mode: (i32, i32),
    /// Turned by 90 or 270 degrees.
    pub sideways: bool,
    /// In thousandths of a Hz.
    pub refresh: i32,
}

impl Head {
    /// The description without the connector, or nothing if that says nothing.
    fn monitor(&self) -> Option<&str> {
        let connector = format!("({})", self.name);
        let text = self.description.trim();
        let text = text.strip_suffix(&connector).unwrap_or(text).trim();
        (!text.is_empty() && text != self.name).then_some(text)
    }

    fn scale(&self) -> f32 {
        let across = if self.sideways {
            self.mode.1
        } else {
            self.mode.0
        };
        if across > 0 && self.size.0 > 0 {
            across as f32 / self.size.0 as f32
        } else {
            1.0
        }
    }
}

/// The id a display keeps when it is plugged in elsewhere or later.
pub fn id(head: &Head, all: &[Head]) -> String {
    let Some(monitor) = head.monitor() else {
        return head.name.clone();
    };
    // Two equal monitors without serial numbers can only be told apart by
    // where they are plugged in.
    if all.iter().filter(|o| o.monitor() == Some(monitor)).count() == 1 {
        monitor.to_string()
    } else {
        format!("{monitor} ({})", head.name)
    }
}

/// Every display that has a size. Areas are in the desktop's units; `scale`
/// turns them into pixels. The one at the top left corner counts as primary,
/// because Wayland names none.
pub fn displays(heads: &[Head]) -> Vec<Display> {
    let ready = heads.iter().filter(|h| h.size.0 > 0 && h.size.1 > 0);
    let mut list: Vec<Display> = ready
        .map(|h| {
            let (left, top) = h.position;
            let area = Area {
                left,
                top,
                right: left + h.size.0,
                bottom: top + h.size.1,
            };
            Display {
                id: id(h, heads),
                name: h.monitor().unwrap_or(&h.name).to_string(),
                area,
                work_area: area,
                refresh: u32::try_from((h.refresh + 500) / 1000).unwrap_or(0),
                scale: h.scale(),
                primary: false,
            }
        })
        .collect();
    list.sort_by_key(|d| {
        (
            d.area.top.abs() + d.area.left.abs(),
            d.area.left,
            d.area.top,
        )
    });
    if let Some(first) = list.first_mut() {
        first.primary = true;
    }
    list
}

/// A display's size in pixels.
pub fn pixels(d: &Display) -> (u32, u32) {
    let px = |from: i32, to: i32| (f64::from(to - from) * f64::from(d.scale)).round() as u32;
    (px(d.area.left, d.area.right), px(d.area.top, d.area.bottom))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn head(name: &str, monitor: &str, x: i32, size: (i32, i32), mode: (i32, i32)) -> Head {
        Head {
            name: name.into(),
            description: format!("{monitor} ({name})"),
            position: (x, 0),
            size,
            mode,
            sideways: false,
            refresh: 59_940,
        }
    }

    #[test]
    fn the_id_stays_when_the_monitor_moves_to_another_port() {
        let at = |port| displays(&[head(port, "Maker Model 123", 0, (1920, 1080), (1920, 1080))]);
        assert_eq!(at("DP-1")[0].id, "Maker Model 123");
        assert_eq!(at("DP-1"), at("HDMI-A-1"));
    }

    #[test]
    fn equal_monitors_get_different_ids() {
        let two = [
            head("DP-1", "Maker Model", 0, (1920, 1080), (1920, 1080)),
            head("DP-2", "Maker Model", 1920, (1920, 1080), (1920, 1080)),
        ];
        let ids: Vec<String> = displays(&two).into_iter().map(|d| d.id).collect();
        assert_eq!(ids, ["Maker Model (DP-1)", "Maker Model (DP-2)"]);
    }

    #[test]
    fn a_display_that_says_nothing_is_known_by_its_port() {
        for text in ["", "DP-1", "(DP-1)"] {
            let mut h = head("DP-1", "", 0, (800, 600), (800, 600));
            h.description = text.into();
            let list = displays(&[h]);
            assert_eq!((&*list[0].id, &*list[0].name), ("DP-1", "DP-1"));
        }
    }

    #[test]
    fn fractional_scale_comes_from_the_sizes() {
        let list = displays(&[head("DP-1", "M", 0, (1707, 960), (2560, 1440))]);
        assert!((list[0].scale - 1.5).abs() < 0.001);
        assert_eq!(pixels(&list[0]), (2560, 1440));
        assert_eq!(list[0].refresh, 60);
    }

    #[test]
    fn a_turned_display_keeps_its_scale() {
        let mut h = head("DP-1", "M", 0, (720, 1280), (2560, 1440));
        h.sideways = true;
        let list = displays(&[h]);
        assert_eq!(list[0].scale, 2.0);
        assert_eq!(pixels(&list[0]), (1440, 2560));
    }

    #[test]
    fn the_display_at_the_corner_is_primary_and_first() {
        let list = displays(&[
            head("DP-2", "B", -1920, (1920, 1080), (1920, 1080)),
            head("DP-1", "A", 0, (1920, 1080), (1920, 1080)),
        ]);
        let primary: Vec<bool> = list.iter().map(|d| d.primary).collect();
        assert_eq!((&*list[0].id, primary), ("A", vec![true, false]));
    }

    #[test]
    fn a_display_without_a_size_yet_is_left_out() {
        assert!(displays(&[head("DP-1", "A", 0, (0, 0), (0, 0))]).is_empty());
    }
}
