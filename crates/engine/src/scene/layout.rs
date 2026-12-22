//! Where a clock or calendar sits.

use super::Place;
use crate::pause::Area;

/// Gap to the edges of the work area: a share of the display's shorter side.
pub const MARGIN: f32 = 0.04;

/// The rectangle a clock or calendar takes, in pixels of the picture whose
/// top left corner is `area`'s. Its height is `size` times the shorter side
/// of `area`, its width `aspect` times that; it stays inside `work` (in
/// screen pixels, like `area`), shrinking if it must.
pub fn place(work: Area, area: Area, place: Place, size: f32, aspect: f32) -> Area {
    let short = (area.right - area.left).min(area.bottom - area.top).max(1) as f32;
    let margin = (short * MARGIN).round();
    // The work area in the picture's pixels.
    let (wl, wt) = ((work.left - area.left) as f32, (work.top - area.top) as f32);
    let (wr, wb) = (
        (work.right - area.left) as f32,
        (work.bottom - area.top) as f32,
    );
    let room_w = (wr - wl - 2.0 * margin).max(1.0);
    let room_h = (wb - wt - 2.0 * margin).max(1.0);
    let mut h = size * short;
    let mut w = h * aspect.max(0.01);
    let shrink = (room_w / w).min(room_h / h).min(1.0);
    h = (h * shrink).floor().max(1.0);
    w = (w * shrink).floor().max(1.0);
    let (column, row) = match place {
        Place::TopLeft => (0, 0),
        Place::Top => (1, 0),
        Place::TopRight => (2, 0),
        Place::Left => (0, 1),
        Place::Centre => (1, 1),
        Place::Right => (2, 1),
        Place::BottomLeft => (0, 2),
        Place::Bottom => (1, 2),
        Place::BottomRight => (2, 2),
    };
    let along = |start: f32, end: f32, length: f32, at: i32| match at {
        0 => start + margin,
        1 => start + ((end - start - length) / 2.0).floor(),
        _ => end - margin - length,
    };
    let x = along(wl, wr, w, column);
    let y = along(wt, wb, h, row);
    Area {
        left: x as i32,
        top: y as i32,
        right: (x + w) as i32,
        bottom: (y + h) as i32,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const AREA: Area = Area {
        left: 0,
        top: 0,
        right: 1920,
        bottom: 1080,
    };
    const WORK: Area = Area {
        left: 0,
        top: 0,
        right: 1920,
        bottom: 1032,
    };

    fn inside(a: Area, b: Area) -> bool {
        a.left >= b.left && a.top >= b.top && a.right <= b.right && a.bottom <= b.bottom
    }

    #[test]
    fn centre_placement() {
        let r = place(WORK, AREA, Place::Centre, 0.25, 2.0);
        assert_eq!(r.bottom - r.top, 270);
        assert_eq!(r.right - r.left, 540);
        assert_eq!((r.left + r.right) / 2, 960);
        assert_eq!((r.top + r.bottom) / 2, 516, "centred in the work area");
    }

    #[test]
    fn corners_keep_a_margin() {
        let margin = (1080.0 * MARGIN).round() as i32;
        let r = place(WORK, AREA, Place::TopLeft, 0.2, 1.0);
        assert_eq!((r.left, r.top), (margin, margin));
        let r = place(WORK, AREA, Place::BottomRight, 0.2, 1.0);
        assert_eq!((r.right, r.bottom), (1920 - margin, 1032 - margin));
    }

    #[test]
    fn never_outside_work_area() {
        let portrait = Area {
            left: 0,
            top: 0,
            right: 1080,
            bottom: 1920,
        };
        let portrait_work = Area {
            bottom: 1872,
            ..portrait
        };
        let ultrawide = Area {
            left: 0,
            top: 0,
            right: 3440,
            bottom: 1440,
        };
        let left_taskbar = Area {
            left: 60,
            ..ultrawide
        };
        for (work, area) in [
            (portrait_work, portrait),
            (left_taskbar, ultrawide),
            (WORK, AREA),
        ] {
            for place_at in [
                Place::TopLeft,
                Place::Centre,
                Place::BottomRight,
                Place::Left,
            ] {
                for (size, aspect) in [(0.6, 3.0), (0.6, 0.5), (0.1, 1.0)] {
                    let r = place(work, area, place_at, size, aspect);
                    let work_in_picture = Area {
                        left: work.left - area.left,
                        top: work.top - area.top,
                        right: work.right - area.left,
                        bottom: work.bottom - area.top,
                    };
                    assert!(inside(r, work_in_picture), "{r:?} in {work_in_picture:?}");
                    assert!(r.right > r.left && r.bottom > r.top);
                }
            }
        }
    }

    #[test]
    fn spread_picture_places_on_the_given_display() {
        // Spanning two displays, the picture starts at the left one; the
        // clock goes on the main display, given as `work`.
        let span = Area {
            left: -1920,
            top: 0,
            right: 1920,
            bottom: 1080,
        };
        let r = place(WORK, span, Place::Centre, 0.25, 2.0);
        assert_eq!((r.left + r.right) / 2, 1920 + 960);
    }
}
