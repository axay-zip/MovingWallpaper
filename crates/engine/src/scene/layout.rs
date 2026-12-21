//! Where a clock or calendar sits, and how the hills follow the mouse.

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

/// Smoothed position of the mouse over a display, from -1 to 1 on each axis
/// (0 in the middle). The hills move by a share of this.
#[derive(Debug, Clone, Copy, Default, PartialEq)]
pub struct Follow {
    now: (f32, f32),
    target: (f32, f32),
}

/// Time for the movement to cover half the remaining way, in milliseconds.
pub const HALF_LIFE_MS: f32 = 120.0;

impl Follow {
    /// `cursor` in screen pixels, `area` the display's. A cursor on another
    /// display leaves the target where it was.
    pub fn update(&mut self, cursor: (i32, i32), area: Area, dt_ms: u32) -> (f32, f32) {
        let (x, y) = cursor;
        if x >= area.left && x < area.right && y >= area.top && y < area.bottom {
            let axis = |at: i32, low: i32, high: i32| {
                let half = ((high - low) as f32 / 2.0).max(1.0);
                ((at as f32 - (low + high) as f32 / 2.0) / half).clamp(-1.0, 1.0)
            };
            self.target = (
                axis(x, area.left, area.right),
                axis(y, area.top, area.bottom),
            );
        }
        let keep = 0.5f32.powf(dt_ms as f32 / HALF_LIFE_MS);
        self.now = (
            self.target.0 + (self.now.0 - self.target.0) * keep,
            self.target.1 + (self.now.1 - self.target.1) * keep,
        );
        if self.settled() {
            self.now = self.target;
        }
        self.now
    }

    /// Close enough to where the mouse is that drawing again shows nothing new.
    pub fn settled(&self) -> bool {
        (self.now.0 - self.target.0).abs() < 0.002 && (self.now.1 - self.target.1).abs() < 0.002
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

    #[test]
    fn follow_moves_toward_cursor() {
        let mut f = Follow::default();
        let (x, y) = f.update((1919, 540), AREA, 120);
        assert!((x - 0.5).abs() < 0.01, "half way after one half-life: {x}");
        assert!(y.abs() < 0.001);
        assert!(!f.settled());
    }

    #[test]
    fn follow_clamps_far_cursor() {
        let mut f = Follow::default();
        for _ in 0..50 {
            f.update((1919, 0), AREA, 100);
        }
        let (x, y) = f.update((1919, 0), AREA, 100);
        assert!(x <= 1.0 && x > 0.99);
        assert!((-1.0..-0.99).contains(&y));
    }

    #[test]
    fn follow_settles_when_cursor_stops() {
        let mut f = Follow::default();
        for _ in 0..20 {
            f.update((400, 300), AREA, 100);
        }
        assert!(f.settled());
        f.update((1500, 900), AREA, 16);
        assert!(!f.settled());
    }

    #[test]
    fn follow_ignores_cursor_on_another_display() {
        let mut f = Follow::default();
        for _ in 0..20 {
            f.update((1440, 540), AREA, 100);
        }
        let before = f.update((1440, 540), AREA, 100);
        let after = f.update((3000, 540), AREA, 100);
        assert_eq!(before, after);
        assert!(f.settled());
    }
}
