//! The clock: where its hands point, and when anything must be drawn again.

use super::Scene;

/// The local time as Windows gives it.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub struct LocalTime {
    pub year: i32,
    /// 1 to 12.
    pub month: u8,
    /// 1 to 31.
    pub day: u8,
    /// 0 Monday to 6 Sunday.
    pub weekday: u8,
    pub hour: u8,
    pub minute: u8,
    pub second: u8,
    pub millis: u16,
}

/// Degrees from 12 o'clock, clockwise.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Hands {
    pub hour: f32,
    pub minute: f32,
    pub second: Option<f32>,
}

/// How often a scene changes on its own.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Unit {
    Second,
    Minute,
    Day,
}

pub fn hands(t: &LocalTime, seconds: bool) -> Hands {
    let second = f32::from(t.second);
    let creep = if seconds { second / 10.0 } else { 0.0 };
    let minute = f32::from(t.minute) * 6.0 + creep;
    Hands {
        hour: f32::from(t.hour % 12) * 30.0 + f32::from(t.minute) * 0.5,
        minute,
        second: seconds.then_some(second * 6.0),
    }
}

/// Milliseconds until the next `unit` boundary: at least 1, at most one unit.
pub fn next_redraw_ms(t: &LocalTime, unit: Unit) -> u64 {
    let into_second = u64::from(t.millis.min(999));
    let into_minute = u64::from(t.second.min(59)) * 1000 + into_second;
    let into_day =
        (u64::from(t.hour.min(23)) * 3600 + u64::from(t.minute.min(59)) * 60) * 1000 + into_minute;
    let (length, into) = match unit {
        Unit::Second => (1_000, into_second),
        Unit::Minute => (60_000, into_minute),
        Unit::Day => (86_400_000, into_day),
    };
    length - into
}

/// How often a scene must be drawn when nothing else (the mouse, the
/// theme) changes it.
pub fn unit_for(scene: &Scene) -> Unit {
    match scene {
        Scene::Clock(c) if c.seconds => Unit::Second,
        Scene::Clock(_) => Unit::Minute,
        Scene::Calendar(_) | Scene::Hills(_) => Unit::Day,
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::scene::{CalendarOptions, ClockOptions, HillsOptions};

    fn at(hour: u8, minute: u8, second: u8, millis: u16) -> LocalTime {
        LocalTime {
            year: 2026,
            month: 12,
            day: 22,
            weekday: 1,
            hour,
            minute,
            second,
            millis,
        }
    }

    #[test]
    fn hands_at_three_fifteen() {
        let h = hands(&at(15, 15, 0, 0), false);
        assert_eq!(h.hour, 97.5);
        assert_eq!(h.minute, 90.0);
        assert_eq!(h.second, None);
    }

    #[test]
    fn hands_at_midnight() {
        assert_eq!(
            hands(&at(0, 0, 0, 0), true),
            Hands {
                hour: 0.0,
                minute: 0.0,
                second: Some(0.0)
            }
        );
    }

    #[test]
    fn second_hand_ticks_not_sweeps() {
        let h = hands(&at(10, 0, 30, 999), true);
        assert_eq!(h.second, Some(180.0));
        assert_eq!(
            h.minute, 3.0,
            "the minute hand creeps with the seconds shown"
        );
        let h = hands(&at(10, 0, 30, 999), false);
        assert_eq!(h.minute, 0.0, "without seconds it moves once a minute");
    }

    #[test]
    fn redraw_at_next_second() {
        assert_eq!(next_redraw_ms(&at(9, 0, 0, 250), Unit::Second), 750);
    }

    #[test]
    fn redraw_at_next_minute() {
        assert_eq!(next_redraw_ms(&at(9, 0, 59, 500), Unit::Minute), 500);
        assert_eq!(next_redraw_ms(&at(9, 0, 10, 0), Unit::Minute), 50_000);
    }

    #[test]
    fn redraw_at_midnight() {
        assert_eq!(next_redraw_ms(&at(23, 59, 59, 0), Unit::Day), 1_000);
        assert_eq!(next_redraw_ms(&at(12, 0, 0, 0), Unit::Day), 12 * 3_600_000);
    }

    #[test]
    fn redraw_never_zero() {
        assert_eq!(next_redraw_ms(&at(9, 0, 0, 0), Unit::Second), 1_000);
        assert_eq!(next_redraw_ms(&at(9, 0, 0, 0), Unit::Minute), 60_000);
        assert_eq!(next_redraw_ms(&at(0, 0, 0, 0), Unit::Day), 86_400_000);
    }

    #[test]
    fn redraw_after_a_long_sleep_is_soon() {
        // The source asks again with the time it woke at; whatever that is,
        // the wait is within one unit.
        for t in [at(3, 17, 42, 7), at(23, 59, 59, 999)] {
            assert!(next_redraw_ms(&t, Unit::Minute) <= 60_000);
            assert!(next_redraw_ms(&t, Unit::Second) <= 1_000);
        }
    }

    #[test]
    fn units_by_scene() {
        let clock = |seconds| {
            Scene::Clock(ClockOptions {
                seconds,
                ..ClockOptions::default()
            })
        };
        assert_eq!(unit_for(&clock(true)), Unit::Second);
        assert_eq!(unit_for(&clock(false)), Unit::Minute);
        assert_eq!(
            unit_for(&Scene::Calendar(CalendarOptions::default())),
            Unit::Day
        );
        assert_eq!(unit_for(&Scene::Hills(HillsOptions::default())), Unit::Day);
    }
}
