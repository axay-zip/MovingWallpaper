//! The size of the welcome window, from the work area of the main display.
//! Scaled pixels in and out, as Windows lays windows out.

/// Width 60% of the work area, within 480-1120; height 70%, within 440-720,
/// or 440-900 on a portrait display; never larger than the work area minus
/// 32 on either side. Rounded.
pub fn welcome_size(work_width: f64, work_height: f64) -> (f64, f64) {
    let portrait = work_height > work_width;
    let tallest = if portrait { 900.0 } else { 720.0 };
    let width = (work_width * 0.6).clamp(480.0, 1120.0);
    let height = (work_height * 0.7).clamp(440.0, tallest);
    // A window larger than the screen would hide its own buttons.
    let fit = |size: f64, work: f64| size.min(work - 32.0).max(1.0).round();
    (fit(width, work_width), fit(height, work_height))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_plan_s_table() {
        let cases = [
            ("Desktop 1080p", (1920.0, 1032.0), (1120.0, 720.0)),
            ("Ultrawide", (3440.0, 1392.0), (1120.0, 720.0)),
            ("Older laptop", (1366.0, 720.0), (820.0, 504.0)),
            ("Small tablet", (1024.0, 552.0), (614.0, 440.0)),
            ("Portrait", (1080.0, 1872.0), (648.0, 900.0)),
            ("720p at 150%", (853.0, 432.0), (512.0, 400.0)),
        ];
        for (name, work, size) in cases {
            assert_eq!(welcome_size(work.0, work.1), size, "{name}");
        }
    }

    #[test]
    fn a_tiny_work_area_still_gives_a_window() {
        let (w, h) = welcome_size(300.0, 200.0);
        assert!(w >= 1.0 && h >= 1.0);
        assert!(w <= 300.0 - 32.0 && h <= 200.0 - 32.0);
    }
}
