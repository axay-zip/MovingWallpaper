//! Where a picture goes on a display, and which frames are shown.

use engine::Fit;
use engine::fit::fit_rects;
use engine::pause::Area;

/// A part of a picture and where it goes.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Placement {
    /// Left, top, width and height, in the picture's pixels.
    pub source: [f64; 4],
    /// From the display's top left corner, in the desktop's units.
    pub corner: (i32, i32),
    pub size: (i32, i32),
}

/// The desktop counts in steps of 1/256 and ends the connection when a part
/// reaches past the picture, so rounding must not go up.
fn step_down(v: f64) -> f64 {
    (v * 256.0 + 1e-6).floor() / 256.0
}

/// `span`: what the picture is spread over, from the display's own corner,
/// when that is more than this display. `None` when nothing of it lies here.
pub fn place(
    fit: Fit,
    picture: (u32, u32),
    display: (u32, u32),
    span: Option<Area>,
) -> Option<Placement> {
    let (width, height) = (display.0 as i32, display.1 as i32);
    let whole = span.unwrap_or(Area {
        left: 0,
        top: 0,
        right: width,
        bottom: height,
    });
    let across = u32::try_from(whole.right - whole.left).ok()?;
    let down = u32::try_from(whole.bottom - whole.top).ok()?;
    let (from, to) = fit_rects(fit, picture, (across, down));
    let left = (to.left + whole.left).max(0);
    let top = (to.top + whole.top).max(0);
    let right = (to.right + whole.left).min(width);
    let bottom = (to.bottom + whole.top).min(height);
    if right <= left || bottom <= top {
        return None;
    }
    // From the desktop's units back to the picture's pixels.
    let x = f64::from(from.right - from.left) / f64::from(to.right - to.left);
    let y = f64::from(from.bottom - from.top) / f64::from(to.bottom - to.top);
    Some(Placement {
        source: [
            f64::from(from.left) + f64::from(left - whole.left - to.left) * x,
            f64::from(from.top) + f64::from(top - whole.top - to.top) * y,
            f64::from(right - left) * x,
            f64::from(bottom - top) * y,
        ]
        .map(step_down),
        corner: (left, top),
        size: (right - left, bottom - top),
    })
}

/// Leaves out frames when a video has more than are wanted.
#[derive(Debug, Default)]
pub struct Pace {
    /// Nanoseconds from one wanted frame to the next; 0 wants all.
    step: u64,
    next: u64,
}

impl Pace {
    pub fn new(max_fps: Option<f32>) -> Pace {
        let step = max_fps.filter(|f| *f > 0.0);
        Pace {
            step: step.map_or(0, |f| (1e9 / f64::from(f)) as u64),
            next: 0,
        }
    }

    /// Whether to show the frame that is due at `time`, on a clock that only
    /// goes forward.
    pub fn wants(&mut self, time: u64) -> bool {
        // Frame times are rounded in files, so nearly due is due.
        if time + self.step / 8 < self.next {
            return false;
        }
        // On the beat, unless it was lost.
        self.next = if time > self.next + self.step {
            time + self.step
        } else {
            self.next + self.step
        };
        true
    }

    /// The clock starts over.
    pub fn reset(&mut self) {
        self.next = 0;
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn area(left: i32, top: i32, right: i32, bottom: i32) -> Area {
        Area {
            left,
            top,
            right,
            bottom,
        }
    }

    #[test]
    fn one_display_is_filled_from_the_middle() {
        let p = place(Fit::Fill, (1920, 1080), (1000, 1000), None).unwrap();
        assert_eq!(p.source, [420.0, 0.0, 1080.0, 1080.0]);
        assert_eq!((p.corner, p.size), ((0, 0), (1000, 1000)));
    }

    #[test]
    fn a_whole_picture_is_centred() {
        let p = place(Fit::Contain, (200, 100), (100, 100), None).unwrap();
        assert_eq!(p.source, [0.0, 0.0, 200.0, 100.0]);
        assert_eq!((p.corner, p.size), ((0, 25), (100, 50)));
    }

    #[test]
    fn a_spread_picture_goes_on_where_the_other_display_ends() {
        let picture = (3000, 1000);
        let left = place(Fit::Fill, picture, (200, 100), Some(area(0, 0, 300, 100))).unwrap();
        let right = place(
            Fit::Fill,
            picture,
            (100, 100),
            Some(area(-200, 0, 100, 100)),
        )
        .unwrap();
        assert_eq!(left.source, [0.0, 0.0, 2000.0, 1000.0]);
        assert_eq!(right.source, [2000.0, 0.0, 1000.0, 1000.0]);
        assert_eq!((right.corner, right.size), ((0, 0), (100, 100)));
    }

    #[test]
    fn a_display_beside_the_picture_shows_nothing_of_it() {
        // 100 by 100 in the middle of 300: only the middle display has it.
        let on = |left: i32| {
            let span = Some(area(-left, 0, 300 - left, 100));
            place(Fit::Contain, (50, 50), (100, 100), span)
        };
        assert_eq!(on(0), None);
        assert_eq!(on(100).unwrap().source, [0.0, 0.0, 50.0, 50.0]);
        assert_eq!(on(200), None);
    }

    #[test]
    fn a_part_never_reaches_past_the_picture() {
        for width in 1..400 {
            let span = Some(area(-width, 0, 401 - width, 100));
            let display = (401 - width as u32, 100);
            let [x, _, w, _] = place(Fit::Stretch, (1999, 1000), display, span)
                .unwrap()
                .source;
            assert!(x + w <= 1999.0 && x + w > 1998.9, "{width}: {x} {w}");
            assert_eq!((x * 256.0).fract() + (w * 256.0).fract(), 0.0);
        }
    }

    #[test]
    fn nothing_without_a_size() {
        assert_eq!(place(Fit::Fill, (0, 0), (100, 100), None), None);
        assert_eq!(place(Fit::Fill, (10, 10), (0, 0), None), None);
    }

    /// How many of a second's frames are shown.
    fn shown(fps: u64, max: Option<f32>) -> usize {
        let mut pace = Pace::new(max);
        (0..fps)
            .filter(|i| pace.wants(i * 1_000_000_000 / fps))
            .count()
    }

    #[test]
    fn only_as_many_frames_as_wanted() {
        assert_eq!(shown(60, Some(30.0)), 30);
        assert_eq!(shown(60, Some(24.0)), 24);
        assert_eq!(shown(30, Some(30.0)), 30);
        assert_eq!(shown(24, Some(30.0)), 24);
        assert_eq!(shown(60, None), 60);
    }

    #[test]
    fn after_a_gap_frames_do_not_come_in_a_rush() {
        let mut pace = Pace::new(Some(10.0));
        assert!(pace.wants(0));
        assert!(pace.wants(5_000_000_000));
        assert!(!pace.wants(5_050_000_000));
        assert!(pace.wants(5_100_000_000));
        pace.reset();
        assert!(pace.wants(0));
    }
}
