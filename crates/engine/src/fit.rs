//! How a video is placed on a screen, and which default wallpaper shape suits a screen.

use crate::library::Fit;
use crate::pause::Area;
use serde::{Deserialize, Serialize};

/// The shapes the default wallpapers come in.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub enum Shape {
    Wide16x9,
    Ultra21x9,
    Tall9x16,
}

const NONE: Area = Area {
    left: 0,
    top: 0,
    right: 0,
    bottom: 0,
};

fn area(left: u128, top: u128, right: u128, bottom: u128) -> Area {
    let px = |v: u128| v.min(i32::MAX as u128) as i32;
    Area {
        left: px(left),
        top: px(top),
        right: px(right),
        bottom: px(bottom),
    }
}

/// Returns the part of the video to show (in video pixels) and where to put
/// it (in screen pixels). A video or screen without size gives empty areas.
pub fn fit_rects(fit: Fit, video: (u32, u32), screen: (u32, u32)) -> (Area, Area) {
    let (vw, vh) = (u128::from(video.0), u128::from(video.1));
    let (sw, sh) = (u128::from(screen.0), u128::from(screen.1));
    if vw == 0 || vh == 0 || sw == 0 || sh == 0 {
        return (NONE, NONE);
    }
    let whole_video = area(0, 0, vw, vh);
    let whole_screen = area(0, 0, sw, sh);
    // Compare shapes by cross-multiplying, so nothing is rounded.
    let video_is_wider = vw * sh > sw * vh;
    match fit {
        Fit::Stretch => (whole_video, whole_screen),
        Fit::Fill => {
            let (w, h) = if video_is_wider {
                (vh * sw / sh, vh)
            } else {
                (vw, vw * sh / sw)
            };
            // Rounding down must not leave nothing to draw.
            let (w, h) = (w.max(1), h.max(1));
            let (x, y) = ((vw - w) / 2, (vh - h) / 2);
            (area(x, y, x + w, y + h), whole_screen)
        }
        Fit::Contain => {
            let (w, h) = if video_is_wider {
                (sw, vh * sw / vw)
            } else {
                (vw * sh / vh, sh)
            };
            let (w, h) = (w.max(1), h.max(1));
            let (x, y) = ((sw - w) / 2, (sh - h) / 2);
            (whole_video, area(x, y, x + w, y + h))
        }
    }
}

/// The default wallpaper shape closest to the screen's shape, comparing the
/// logarithms of the aspect ratios so that wider and taller count the same.
pub fn nearest_shape(screen: (u32, u32)) -> Shape {
    if screen.0 == 0 || screen.1 == 0 {
        return Shape::Wide16x9;
    }
    let ratio = (f64::from(screen.0) / f64::from(screen.1)).ln();
    let distance = |w: f64, h: f64| (ratio - (w / h).ln()).abs();
    let candidates = [
        (Shape::Wide16x9, distance(16.0, 9.0)),
        (Shape::Ultra21x9, distance(21.0, 9.0)),
        (Shape::Tall9x16, distance(9.0, 16.0)),
    ];
    // The first of equals wins, so wide is preferred.
    candidates
        .into_iter()
        .fold(candidates[0], |best, c| if c.1 < best.1 { c } else { best })
        .0
}

#[cfg(test)]
mod tests {
    use super::*;

    fn a(left: i32, top: i32, right: i32, bottom: i32) -> Area {
        Area {
            left,
            top,
            right,
            bottom,
        }
    }

    #[test]
    fn fill_crops_the_sides_of_a_wide_video() {
        let (src, dst) = fit_rects(Fit::Fill, (4000, 1000), (1000, 1000));
        assert_eq!(src, a(1500, 0, 2500, 1000));
        assert_eq!(dst, a(0, 0, 1000, 1000));
    }

    #[test]
    fn fill_crops_top_and_bottom_of_a_tall_video() {
        let (src, dst) = fit_rects(Fit::Fill, (1000, 4000), (1000, 1000));
        assert_eq!(src, a(0, 1500, 1000, 2500));
        assert_eq!(dst, a(0, 0, 1000, 1000));
    }

    #[test]
    fn same_shape_uses_everything() {
        let (src, dst) = fit_rects(Fit::Fill, (3840, 2160), (1920, 1080));
        assert_eq!(src, a(0, 0, 3840, 2160));
        assert_eq!(dst, a(0, 0, 1920, 1080));
    }

    #[test]
    fn contain_leaves_bars_above_and_below() {
        let (src, dst) = fit_rects(Fit::Contain, (4000, 1000), (1000, 1000));
        assert_eq!(src, a(0, 0, 4000, 1000));
        assert_eq!(dst, a(0, 375, 1000, 625));
    }

    #[test]
    fn contain_leaves_bars_at_the_sides() {
        let (src, dst) = fit_rects(Fit::Contain, (1000, 4000), (1000, 1000));
        assert_eq!(src, a(0, 0, 1000, 4000));
        assert_eq!(dst, a(375, 0, 625, 1000));
    }

    #[test]
    fn stretch_uses_everything() {
        let (src, dst) = fit_rects(Fit::Stretch, (4000, 1000), (1000, 1000));
        assert_eq!(src, a(0, 0, 4000, 1000));
        assert_eq!(dst, a(0, 0, 1000, 1000));
    }

    #[test]
    fn zero_sizes_give_empty_areas() {
        for fit in [Fit::Fill, Fit::Contain, Fit::Stretch] {
            let empty = a(0, 0, 0, 0);
            assert_eq!(fit_rects(fit, (0, 0), (1920, 1080)), (empty, empty));
            assert_eq!(fit_rects(fit, (1920, 1080), (0, 1080)), (empty, empty));
            assert_eq!(fit_rects(fit, (1920, 0), (1920, 1080)), (empty, empty));
        }
    }

    #[test]
    fn huge_sizes_do_not_overflow() {
        for fit in [Fit::Fill, Fit::Contain, Fit::Stretch] {
            let (src, dst) = fit_rects(fit, (u32::MAX, 1), (1, u32::MAX));
            assert!(src.right >= src.left && dst.bottom >= dst.top);
        }
    }

    fn inside(r: Area, w: u32, h: u32) -> bool {
        r.left >= 0 && r.top >= 0 && r.right <= w as i32 && r.bottom <= h as i32
    }

    #[test]
    fn extreme_shapes_keep_at_least_one_pixel() {
        for (fit, video, screen) in [
            (Fit::Fill, (1, 1), (1920, 1080)),
            (Fit::Fill, (4000, 1), (1, 1080)),
            (Fit::Contain, (1, 4000), (1920, 1080)),
            (Fit::Contain, (4000, 1), (1080, 1920)),
        ] {
            let (src, dst) = fit_rects(fit, video, screen);
            for r in [src, dst] {
                assert!(
                    r.right > r.left && r.bottom > r.top,
                    "{fit:?} {video:?} {r:?}"
                );
            }
            assert!(inside(src, video.0, video.1), "{src:?}");
            assert!(inside(dst, screen.0, screen.1), "{dst:?}");
        }
    }

    #[test]
    fn odd_sizes_stay_inside_and_nearly_centred() {
        for fit in [Fit::Fill, Fit::Contain] {
            let (src, dst) = fit_rects(fit, (1921, 1081), (1920, 1080));
            assert!(
                inside(src, 1921, 1081) && inside(dst, 1920, 1080),
                "{src:?} {dst:?}"
            );
            assert!((src.left - (1921 - src.right)).abs() <= 1, "{src:?}");
            assert!((src.top - (1081 - src.bottom)).abs() <= 1, "{src:?}");
            assert!((dst.left - (1920 - dst.right)).abs() <= 1, "{dst:?}");
            assert!((dst.top - (1080 - dst.bottom)).abs() <= 1, "{dst:?}");
        }
    }

    #[test]
    fn nearest_shape_picks_the_closest_ratio() {
        assert_eq!(nearest_shape((1920, 1080)), Shape::Wide16x9);
        assert_eq!(nearest_shape((1280, 1024)), Shape::Wide16x9);
        assert_eq!(nearest_shape((3440, 1440)), Shape::Ultra21x9);
        assert_eq!(nearest_shape((1080, 1920)), Shape::Tall9x16);
        assert_eq!(nearest_shape((1440, 2560)), Shape::Tall9x16);
    }

    #[test]
    fn nearest_shape_uses_the_ratio_not_the_difference() {
        // 2:1 is closer to 16:9 than to 21:9 when measured as a ratio.
        assert_eq!(nearest_shape((2000, 1000)), Shape::Wide16x9);
        // 2.2:1 is closer to 21:9 (2.33) than to 16:9 (1.78).
        assert_eq!(nearest_shape((2200, 1000)), Shape::Ultra21x9);
        // A square screen is nearer 16:9 than 9:16 only by the tie rule; it is
        // exactly between them in log terms, and wide wins.
        assert_eq!(nearest_shape((1000, 1000)), Shape::Wide16x9);
    }

    #[test]
    fn nearest_shape_without_size_is_wide() {
        assert_eq!(nearest_shape((0, 0)), Shape::Wide16x9);
        assert_eq!(nearest_shape((0, 1080)), Shape::Wide16x9);
    }
}
