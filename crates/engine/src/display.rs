//! Displays, and what changed between two lists of them.

use crate::pause::Area;
use serde::{Deserialize, Serialize};

/// One display. Mirrored screens count as one.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct Display {
    /// Stays the same across reboots and reconnects.
    pub id: String,
    /// For people to read, such as the monitor's model name.
    pub name: String,
    /// Physical pixels. Displays left of or above the primary one have
    /// negative coordinates.
    pub area: Area,
    /// `area` without the taskbar.
    pub work_area: Area,
    /// In Hz, as a whole number.
    pub refresh: u32,
    /// 1.0 is 100%.
    pub scale: f32,
    pub primary: bool,
}

/// Display ids, sorted by what happened to them.
#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
pub struct Changes {
    pub added: Vec<String>,
    pub removed: Vec<String>,
    /// Still connected, but something about it differs: position, size,
    /// rotation, scale or refresh rate.
    pub moved: Vec<String>,
}

/// Compares by id, so the order of the lists does not matter.
pub fn plan_changes(old: &[Display], new: &[Display]) -> Changes {
    let mut changes = Changes::default();
    for display in new {
        match old.iter().find(|o| o.id == display.id) {
            None => changes.added.push(display.id.clone()),
            Some(before) if before != display => changes.moved.push(display.id.clone()),
            Some(_) => {}
        }
    }
    let gone = old.iter().filter(|o| !new.iter().any(|n| n.id == o.id));
    changes.removed = gone.map(|o| o.id.clone()).collect();
    changes
}

#[cfg(test)]
mod tests {
    use super::*;

    fn display(id: &str, left: i32, width: i32, height: i32) -> Display {
        let area = Area {
            left,
            top: 0,
            right: left + width,
            bottom: height,
        };
        Display {
            id: id.into(),
            name: "Monitor".into(),
            area,
            work_area: Area {
                bottom: height - 48,
                ..area
            },
            refresh: 60,
            scale: 1.0,
            primary: left == 0,
        }
    }

    fn pair() -> Vec<Display> {
        vec![display("a", 0, 2560, 1440), display("b", -1920, 1920, 1080)]
    }

    fn ids(list: &[&str]) -> Vec<String> {
        list.iter().map(|s| s.to_string()).collect()
    }

    #[test]
    fn unplugged() {
        let changes = plan_changes(&pair(), &pair()[..1]);
        assert_eq!(
            changes,
            Changes {
                removed: ids(&["b"]),
                ..Changes::default()
            }
        );
    }

    #[test]
    fn returned_with_same_id() {
        // It may come back in another place and is still the same display.
        let new = [display("a", 0, 2560, 1440), display("b", 2560, 1920, 1080)];
        let changes = plan_changes(&pair()[..1], &new);
        assert_eq!(
            changes,
            Changes {
                added: ids(&["b"]),
                ..Changes::default()
            }
        );
    }

    #[test]
    fn rotated_is_moved_not_replaced() {
        let new = [display("a", 0, 2560, 1440), display("b", -1080, 1080, 1920)];
        let changes = plan_changes(&pair(), &new);
        assert_eq!(
            changes,
            Changes {
                moved: ids(&["b"]),
                ..Changes::default()
            }
        );
    }

    #[test]
    fn scale_change_is_moved() {
        let mut new = pair();
        new[0].scale = 1.5;
        let changes = plan_changes(&pair(), &new);
        assert_eq!(
            changes,
            Changes {
                moved: ids(&["a"]),
                ..Changes::default()
            }
        );
    }

    #[test]
    fn nothing_changed_is_empty() {
        assert_eq!(plan_changes(&pair(), &pair()), Changes::default());
        // Windows may list the same displays in another order.
        let reversed: Vec<Display> = pair().into_iter().rev().collect();
        assert_eq!(plan_changes(&pair(), &reversed), Changes::default());
    }
}
