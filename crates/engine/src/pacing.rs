//! Decides when each video frame is due.
//! Times are in 100-nanosecond units, as Media Foundation uses.

use serde::{Deserialize, Serialize};

/// After a stall longer than this, start a new timeline instead of rushing.
const MAX_LATE: i64 = 1_000_000;
/// Length of a frame when the video has not shown two yet: 30 fps.
const USUAL_LENGTH: i64 = 333_333;

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct Pacer {
    /// Clock time at which the video's time zero falls.
    start: Option<i64>,
    /// Time of the newest frame, and how long the one before it lasted.
    last: i64,
    length: i64,
}

impl Default for Pacer {
    fn default() -> Self {
        Self::new()
    }
}

impl Pacer {
    pub fn new() -> Self {
        Pacer {
            start: None,
            last: 0,
            length: USUAL_LENGTH,
        }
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

    /// Says how long the newest frame lasts, if the file states it. Otherwise
    /// `next_loop` assumes the length of the frame before it.
    pub fn newest_lasts(&mut self, length: i64) {
        if length > 0 {
            self.length = length;
        }
    }

    /// Forgets timing after a pause; the next frame shows at once.
    pub fn reset(&mut self) {
        self.start = None;
    }
}

/// Times frames against the clock of the sound, which is the one people
/// notice. The sound's clock counts on across its loops, so each loop of the
/// video is taken to last exactly one loop of the sound: then they cannot
/// drift apart, however long they play. A video a little shorter than its
/// sound waits at the seam; a longer one catches up there.
#[derive(Debug, Clone, PartialEq)]
pub struct SoundPacer {
    /// One loop of the sound, in 100-nanosecond units.
    length: i64,
    loops: i64,
}

impl SoundPacer {
    pub fn new(length: i64) -> Self {
        SoundPacer {
            length: length.max(1),
            loops: 0,
        }
    }

    /// How long to wait before showing the frame at `frame_time` of the
    /// current loop, when the sound's clock says `clock`.
    pub fn wait_for(&self, frame_time: i64, clock: i64) -> i64 {
        let due = self
            .loops
            .saturating_mul(self.length)
            .saturating_add(frame_time);
        (due - clock).max(0)
    }

    pub fn next_loop(&mut self) {
        self.loops += 1;
    }

    /// The length the sound turned out to have once it has looped; more
    /// exact than the one the file states. A length of 0 is ignored.
    pub fn set_length(&mut self, length: i64) {
        if length > 0 {
            self.length = length;
        }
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
    fn stated_length_of_the_last_frame_is_kept() {
        let mut p = Pacer::new();
        p.wait_for(0, 0);
        p.wait_for(333_333, 333_333);
        p.newest_lasts(5_000_000);
        p.next_loop();
        assert_eq!(p.wait_for(0, 333_333), 5_000_000);
        // Nonsense in a file changes nothing.
        p.newest_lasts(0);
        p.next_loop();
        assert_eq!(p.wait_for(0, 5_333_333), 5_000_000);
    }

    #[test]
    fn one_frame_video_does_not_spin() {
        let mut p = Pacer::new();
        p.wait_for(0, 1_000);
        p.next_loop();
        assert!(p.wait_for(0, 1_000) > 0);
    }

    const LOOP: i64 = 10_000_000;

    #[test]
    fn following_sound_waits_for_its_clock() {
        let f = SoundPacer::new(LOOP);
        assert_eq!(f.wait_for(0, 0), 0);
        assert_eq!(f.wait_for(333_333, 100_000), 233_333);
        // Late frames show at once.
        assert_eq!(f.wait_for(666_666, 900_000), 0);
    }

    #[test]
    fn a_video_loop_lasts_exactly_one_sound_loop() {
        let mut f = SoundPacer::new(LOOP);
        // The video is a little shorter than the sound: its first frame of
        // the next loop waits for the sound to start again.
        f.wait_for(9_900_000, 9_900_000);
        f.next_loop();
        assert_eq!(f.wait_for(0, 9_950_000), 50_000);
        // A hundred loops later nothing has drifted.
        for _ in 0..100 {
            f.next_loop();
        }
        assert_eq!(f.wait_for(0, 101 * LOOP), 0);
        assert_eq!(f.wait_for(500_000, 101 * LOOP), 500_000);
    }

    #[test]
    fn a_longer_video_catches_up_at_the_seam() {
        let mut f = SoundPacer::new(LOOP);
        // Frames past the sound's end are late once the sound has looped.
        assert_eq!(f.wait_for(10_200_000, 10_300_000), 0);
        f.next_loop();
        assert_eq!(f.wait_for(0, 10_300_000), 0);
        assert_eq!(f.wait_for(500_000, 10_300_000), 200_000);
    }

    #[test]
    fn the_measured_length_replaces_the_stated_one() {
        let mut f = SoundPacer::new(LOOP);
        f.set_length(LOOP - 20_000);
        f.next_loop();
        assert_eq!(f.wait_for(0, LOOP - 20_000), 0);
        f.set_length(0);
        assert_eq!(f.wait_for(10_000, LOOP - 20_000), 10_000);
    }

    #[test]
    fn starting_part_way_counts_from_there() {
        // The session started at 4 s, and so did the sound's clock.
        let f = SoundPacer::new(LOOP);
        assert_eq!(f.wait_for(4_000_000, 4_000_000), 0);
        assert_eq!(f.wait_for(4_333_333, 4_000_000), 333_333);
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
