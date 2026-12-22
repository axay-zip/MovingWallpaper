//! Screen rectangles. AppKit measures in points from the bottom left corner
//! of the main display, upwards; the engine from its top left, downwards.

use engine::pause::Area;

/// A rectangle as AppKit gives it.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Rect {
    pub x: f64,
    pub y: f64,
    pub width: f64,
    pub height: f64,
}

/// `main_height`: the height of the main display, the one with the menu bar.
pub fn from_appkit(r: Rect, main_height: f64) -> Area {
    // Edges are rounded, not sizes, so that neighbours still meet.
    let edge = |v: f64| v.round() as i32;
    Area {
        left: edge(r.x),
        top: edge(main_height - (r.y + r.height)),
        right: edge(r.x + r.width),
        bottom: edge(main_height - r.y),
    }
}

pub fn to_appkit(a: Area, main_height: f64) -> Rect {
    Rect {
        x: f64::from(a.left),
        y: main_height - f64::from(a.bottom),
        width: f64::from(a.right) - f64::from(a.left),
        height: f64::from(a.bottom) - f64::from(a.top),
    }
}

/// Where a picture goes in the window of the display `area`, in the window's
/// own points from its bottom left corner. With `span`, the picture covers
/// all of that and the window shows its part.
pub fn picture_in_window(area: Area, span: Option<Area>) -> Rect {
    let whole = span.unwrap_or(area);
    Rect {
        x: f64::from(whole.left - area.left),
        y: f64::from(area.bottom - whole.bottom),
        width: f64::from(whole.right - whole.left),
        height: f64::from(whole.bottom - whole.top),
    }
}

/// A display's size in pixels, from its area in points.
pub fn pixels(area: Area, scale: f32) -> (u32, u32) {
    let side = |points: i32| (points.max(0) as f32 * scale.max(1.0)).round() as u32;
    (side(area.right - area.left), side(area.bottom - area.top))
}

#[cfg(test)]
mod tests {
    use super::*;

    const MAIN: f64 = 900.0;

    fn rect(x: f64, y: f64, width: f64, height: f64) -> Rect {
        Rect {
            x,
            y,
            width,
            height,
        }
    }

    fn area(left: i32, top: i32, right: i32, bottom: i32) -> Area {
        Area {
            left,
            top,
            right,
            bottom,
        }
    }

    #[test]
    fn main_display() {
        assert_eq!(
            from_appkit(rect(0.0, 0.0, 1440.0, 900.0), MAIN),
            area(0, 0, 1440, 900)
        );
    }

    #[test]
    fn menu_bar_and_dock_leave_the_work_area() {
        // A 38-point menu bar beside a notch, and a Dock of 70 at the bottom.
        let visible = rect(0.0, 70.0, 1440.0, 900.0 - 70.0 - 38.0);
        assert_eq!(from_appkit(visible, MAIN), area(0, 38, 1440, 830));
        // The Dock on the left.
        let visible = rect(64.0, 0.0, 1376.0, 876.0);
        assert_eq!(from_appkit(visible, MAIN), area(64, 24, 1440, 900));
    }

    #[test]
    fn display_above_has_negative_top() {
        let above = rect(-240.0, 900.0, 1920.0, 1080.0);
        assert_eq!(from_appkit(above, MAIN), area(-240, -1080, 1680, 0));
    }

    #[test]
    fn display_below_and_beside() {
        let below = rect(0.0, -1080.0, 1920.0, 1080.0);
        assert_eq!(from_appkit(below, MAIN), area(0, 900, 1920, 1980));
        // To the right, its bottom edges in line with the main one's.
        let right = rect(1440.0, 0.0, 1920.0, 1080.0);
        assert_eq!(from_appkit(right, MAIN), area(1440, -180, 3360, 900));
    }

    #[test]
    fn half_points_never_leave_a_gap() {
        // Two halves of an odd width meet, whatever the rounding.
        let left = from_appkit(rect(0.0, 0.0, 720.5, 900.0), MAIN);
        let right = from_appkit(rect(720.5, 0.0, 720.5, 900.0), MAIN);
        assert_eq!(left.right, right.left);
    }

    #[test]
    fn round_trip() {
        for r in [
            rect(0.0, 0.0, 1440.0, 900.0),
            rect(-1920.0, 300.0, 1920.0, 1080.0),
            rect(100.0, -500.0, 640.0, 480.0),
        ] {
            assert_eq!(to_appkit(from_appkit(r, MAIN), MAIN), r);
        }
    }

    #[test]
    fn a_picture_of_its_own_fills_the_window() {
        let r = picture_in_window(area(-1920, 100, 0, 1180), None);
        assert_eq!((r.x, r.y, r.width, r.height), (0.0, 0.0, 1920.0, 1080.0));
    }

    #[test]
    fn a_spread_picture_shows_each_display_its_part() {
        // A 1440 x 900 display, and right of it a taller one.
        let (left, right) = (area(0, 0, 1440, 900), area(1440, -180, 3360, 900));
        let whole = Some(area(0, -180, 3360, 900));
        let r = picture_in_window(left, whole);
        assert_eq!((r.x, r.y, r.width, r.height), (0.0, 0.0, 3360.0, 1080.0));
        let r = picture_in_window(right, whole);
        assert_eq!(
            (r.x, r.y, r.width, r.height),
            (-1440.0, 0.0, 3360.0, 1080.0)
        );
        // Whatever hangs below the window is below its bottom edge.
        let r = picture_in_window(left, Some(area(0, 0, 1440, 1000)));
        assert_eq!(r.y, -100.0);
    }

    #[test]
    fn sizes_in_pixels_follow_the_scale() {
        assert_eq!(pixels(area(0, 0, 1512, 982), 2.0), (3024, 1964));
        assert_eq!(pixels(area(-1920, 0, 0, 1080), 1.0), (1920, 1080));
    }
}
