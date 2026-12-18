//! Makes the times of frames usable, for files where they are not.

/// Frames closer together than this are taken for damage: 500 per second.
/// In 100-nanosecond units, like all times here.
pub(crate) const SHORTEST: i64 = 20_000;

/// For frames whose length is not known either: 30 per second.
const USUAL: i64 = 333_333;
const SECOND: i64 = 10_000_000;

/// The frame before.
#[derive(Debug)]
struct Last {
    /// What the file says, and what was made of it.
    stored: i64,
    time: i64,
    length: i64,
}

#[derive(Debug, Default)]
pub(crate) struct Timeline {
    last: Option<Last>,
    /// Frames in a row for which the file was of no help.
    useless: u32,
}

impl Timeline {
    /// Call it after every jump within the file.
    pub fn restart(&mut self) {
        *self = Self::default();
    }

    /// The time at which the next frame is due, always later than the one
    /// before. `lasts` is how long the file says it stays up.
    pub fn next(&mut self, stored: i64, lasts: Option<i64>) -> i64 {
        let time = match &self.last {
            Some(last) if stored.saturating_sub(last.time) < SHORTEST => {
                let progress = stored.saturating_sub(last.stored);
                let behind = last.time.saturating_sub(stored);
                let step = if progress >= SHORTEST && behind < SECOND {
                    // The file goes on well after a bad time. Going twice as
                    // fast for a moment gets back to its times.
                    self.useless = 0;
                    (progress / 2).max(SHORTEST)
                } else {
                    self.useless += 1;
                    last.length
                };
                last.time.saturating_add(step)
            }
            _ => {
                self.useless = 0;
                stored
            }
        };
        let sensible = |length: &i64| (SHORTEST..=SECOND).contains(length);
        self.last = Some(Last {
            stored,
            time,
            length: lasts.filter(sensible).unwrap_or(USUAL),
        });
        time
    }

    /// Whether the newest times have nothing to do with those in the file. It
    /// cannot be searched for them. A single bad time does not count, as the
    /// right place is still found then. So this is known from the third frame.
    pub fn is_made_up(&self) -> bool {
        self.useless > 1
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const STEP: i64 = 333_333;

    fn times(stored: &[i64], lasts: Option<i64>) -> Vec<i64> {
        let mut timeline = Timeline::default();
        stored.iter().map(|t| timeline.next(*t, lasts)).collect()
    }

    #[test]
    fn good_times_stay_as_they_are() {
        // 30 and 240 frames per second, whole milliseconds, and uneven with a
        // first frame that is not at zero.
        for stored in [
            vec![0, 333_333, 666_666],
            vec![0, 41_666, 83_333, 125_000],
            vec![0, 40_000, 80_000, 130_000],
            vec![660_000, 990_000, 5_000_000, 5_020_000],
        ] {
            assert_eq!(times(&stored, Some(7_000)), stored);
        }
    }

    #[test]
    fn standing_times_advance_by_the_length_of_a_frame() {
        assert_eq!(times(&[0, 0, 0], None), [0, STEP, 2 * STEP]);
        assert_eq!(times(&[0, 3, 6], None), [0, STEP, 2 * STEP]);
        assert_eq!(times(&[0, 0, 0], Some(400_000)), [0, 400_000, 800_000]);
        // Lengths that make no sense either.
        for lasts in [-1, 0, 5, 10_000_001, i64::MAX] {
            assert_eq!(times(&[0, 0], Some(lasts)), [0, STEP], "{lasts}");
        }
    }

    #[test]
    fn one_bad_time_does_not_shift_the_rest_for_good() {
        let stored = [0, 333_333, 333_333, 1_500_000, 1_833_333];
        let expected = [0, 333_333, 666_666, 1_500_000, 1_833_333];
        assert_eq!(times(&stored, None), expected);
        // Going back counts as standing still.
        assert_eq!(times(&[900_000, 100_000], None), [900_000, 900_000 + STEP]);
    }

    /// Recordings of a screen can have two frames almost at once.
    #[test]
    fn a_close_pair_is_soon_made_up_for() {
        let mut timeline = Timeline::default();
        let mut stored = vec![0, 330_000, 340_000];
        stored.extend((2..10).map(|i| i * 333_333));
        let mut next = |stored: &i64| {
            let time = timeline.next(*stored, None);
            // Or a long file would be read from its beginning to go on here.
            assert!(!timeline.is_made_up());
            time
        };
        let times: Vec<i64> = stored.iter().map(&mut next).collect();
        assert!(times.windows(2).all(|t| t[1] - t[0] >= SHORTEST));
        assert_eq!(times[6..], stored[6..], "{times:?}");
    }

    #[test]
    fn unusable_times_are_recognised() {
        // Standing still, and beginning again in the middle of a file.
        let joined = [70_000_000, 0, 333_333, 666_666, 1_000_000];
        for stored in [[0; 5], [0, 3, 6, 9, 12], joined] {
            let mut timeline = Timeline::default();
            stored.iter().for_each(|t| _ = timeline.next(*t, None));
            assert!(timeline.is_made_up(), "{stored:?}");
        }
    }

    #[test]
    fn a_restart_begins_with_the_stored_time() {
        let mut timeline = Timeline::default();
        timeline.next(5_000_000, None);
        timeline.restart();
        assert_eq!(timeline.next(0, None), 0);
    }
}
