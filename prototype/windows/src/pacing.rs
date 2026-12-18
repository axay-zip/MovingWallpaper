//! Decides when each video frame is due.
//! Times are in 100-nanosecond units, as Media Foundation uses.

/// After a stall longer than this, start a new timeline instead of rushing.
const MAX_LATE: i64 = 1_000_000;
/// Length of a frame when the video has not shown two yet: 30 fps.
const USUAL_LENGTH: i64 = 333_333;

pub struct Pacer {
    /// Clock time at which the video's time zero falls.
    start: Option<i64>,
    /// Time of the newest frame, and how long the one before it lasted.
    last: i64,
    length: i64,
}

impl Pacer {
    pub fn new() -> Self {
        Pacer { start: None, last: 0, length: USUAL_LENGTH }
    }

    /// How long to wait before showing a frame. Zero means show it now.
    pub fn wait_for(&mut self, frame_time: i64, now: i64) -> i64 {
        if self.start.is_some() && frame_time > self.last {
            self.length = frame_time - self.last;
        }
        self.last = frame_time;
        let start = *self.start.get_or_insert(now - frame_time);
        let wait = start + frame_time - now;
        if wait < -MAX_LATE {
            self.start = Some(now - frame_time);
        }
        wait.max(0)
    }

    /// Continues the timeline from the video's beginning, so that the last
    /// frame stays up for as long as the others.
    pub fn next_loop(&mut self) {
        self.start = self.start.map(|start| start + self.last + self.length);
        self.last = 0;
    }

    /// Forgets timing after a pause; the next frame shows at once.
    pub fn reset(&mut self) {
        self.start = None;
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn first_frame_shows_now() {
        assert_eq!(Pacer::new().wait_for(0, 1_000), 0);
    }

    #[test]
    fn next_frame_waits() {
        let mut p = Pacer::new();
        p.wait_for(0, 1_000);
        assert_eq!(p.wait_for(333_333, 101_000), 233_333);
    }

    #[test]
    fn late_frame_shows_now() {
        let mut p = Pacer::new();
        p.wait_for(0, 1_000);
        assert_eq!(p.wait_for(333_333, 500_000), 0);
    }

    #[test]
    fn reset_starts_again() {
        let mut p = Pacer::new();
        p.wait_for(0, 1_000);
        p.reset();
        assert_eq!(p.wait_for(0, 9_000_000), 0);
    }

    #[test]
    fn last_frame_keeps_its_full_time_before_a_loop() {
        let mut p = Pacer::new();
        p.wait_for(0, 1_000);
        p.wait_for(333_333, 334_333);
        p.next_loop();
        // Frame one was due at 334,333, so the loop starts one frame later.
        assert_eq!(p.wait_for(0, 400_000), 267_666);
        assert_eq!(p.wait_for(333_333, 667_666), 333_333);
    }

    #[test]
    fn one_frame_video_does_not_spin() {
        let mut p = Pacer::new();
        p.wait_for(0, 1_000);
        p.next_loop();
        assert!(p.wait_for(0, 1_000) > 0);
    }

    #[test]
    fn long_stall_does_not_cause_a_rush() {
        let mut p = Pacer::new();
        p.wait_for(0, 0);
        // The computer slept for ten seconds before frame two.
        assert_eq!(p.wait_for(333_333, 100_000_000), 0);
        assert_eq!(p.wait_for(666_666, 100_000_000), 333_333);
    }
}
