//! The calendar: one month laid out in weeks.

use super::clock::LocalTime;

/// One month as a grid of weeks.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Month {
    pub year: i32,
    pub month: u8,
    /// The weekday of the first column: 0 Monday to 6 Sunday.
    pub first_column: u8,
    pub rows: Vec<Row>,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Row {
    /// ISO week number of the row: that of its Thursday, whichever day it
    /// starts with.
    pub week: u8,
    /// Day numbers; `None` before the first and after the last day.
    pub days: [Option<u8>; 7],
    /// Which column is today, if today is in this row.
    pub today: Option<usize>,
}

pub fn is_leap(year: i32) -> bool {
    (year % 4 == 0 && year % 100 != 0) || year % 400 == 0
}

pub fn days_in_month(year: i32, month: u8) -> u8 {
    match month {
        2 if is_leap(year) => 29,
        2 => 28,
        4 | 6 | 9 | 11 => 30,
        _ => 31,
    }
}

/// 0 Monday to 6 Sunday.
pub fn weekday(year: i32, month: u8, day: u8) -> u8 {
    // Sakamoto's method; it counts from Sunday.
    const T: [i32; 12] = [0, 3, 2, 5, 0, 3, 5, 1, 4, 6, 2, 4];
    let m = usize::from(month.clamp(1, 12)) - 1;
    let y = if month < 3 { year - 1 } else { year };
    let sunday_based =
        (y + y.div_euclid(4) - y.div_euclid(100) + y.div_euclid(400) + T[m] + i32::from(day))
            .rem_euclid(7);
    ((sunday_based + 6) % 7) as u8
}

fn day_of_year(year: i32, month: u8, day: u8) -> u32 {
    (1..month)
        .map(|m| u32::from(days_in_month(year, m)))
        .sum::<u32>()
        + u32::from(day)
}

fn weeks_in(year: i32) -> u8 {
    let jan1 = weekday(year, 1, 1);
    if jan1 == 3 || (jan1 == 2 && is_leap(year)) {
        53
    } else {
        52
    }
}

/// The ISO 8601 week number (1 to 53).
pub fn iso_week(year: i32, month: u8, day: u8) -> u8 {
    let ordinal = day_of_year(year, month, day) as i32;
    let iso_weekday = i32::from(weekday(year, month, day)) + 1;
    let week = (ordinal - iso_weekday + 10) / 7;
    if week < 1 {
        weeks_in(year - 1)
    } else if week > i32::from(weeks_in(year)) {
        1
    } else {
        week as u8
    }
}

/// The week of a day counted from the start of a month, which may lie up to a
/// week outside it.
fn week_of(year: i32, month: u8, day: i32) -> u8 {
    let length = i32::from(days_in_month(year, month));
    let (year, month, day) = if day < 1 {
        let (year, month) = if month == 1 {
            (year - 1, 12)
        } else {
            (year, month - 1)
        };
        (year, month, day + i32::from(days_in_month(year, month)))
    } else if day > length {
        let (year, month) = if month == 12 {
            (year + 1, 1)
        } else {
            (year, month + 1)
        };
        (year, month, day - length)
    } else {
        (year, month, day)
    };
    iso_week(year, month, day as u8)
}

/// The month of `t`, its weeks starting on `first_day_of_week` (0 Monday).
pub fn month(t: &LocalTime, first_day_of_week: u8) -> Month {
    let first_column = first_day_of_week % 7;
    let length = days_in_month(t.year, t.month);
    let offset = usize::from((weekday(t.year, t.month, 1) + 7 - first_column) % 7);
    let cells = offset + usize::from(length);
    let rows = (0..cells.div_ceil(7))
        .map(|r| {
            let mut days = [None; 7];
            let mut today = None;
            for (c, slot) in days.iter_mut().enumerate() {
                let n = (r * 7 + c) as i32 - offset as i32 + 1;
                if (1..=i32::from(length)).contains(&n) {
                    *slot = Some(n as u8);
                    if n == i32::from(t.day) {
                        today = Some(c);
                    }
                }
            }
            let thursday = (r as i32) * 7 + i32::from((3 + 7 - first_column) % 7);
            Row {
                week: week_of(t.year, t.month, thursday - offset as i32 + 1),
                days,
                today,
            }
        })
        .collect();
    Month {
        year: t.year,
        month: t.month,
        first_column,
        rows,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn day(year: i32, month: u8, day: u8) -> LocalTime {
        LocalTime {
            year,
            month,
            day,
            ..LocalTime::default()
        }
    }

    #[test]
    fn month_lengths() {
        assert_eq!(days_in_month(2026, 1), 31);
        assert_eq!(days_in_month(2026, 2), 28);
        assert_eq!(days_in_month(2028, 2), 29);
        assert_eq!(days_in_month(2100, 2), 28);
        assert_eq!(days_in_month(2000, 2), 29);
        assert_eq!(days_in_month(2026, 4), 30);
        assert_eq!(days_in_month(2026, 12), 31);
    }

    #[test]
    fn weekdays() {
        assert_eq!(weekday(2026, 12, 22), 1, "a Tuesday");
        assert_eq!(weekday(2027, 1, 1), 4, "a Friday");
        assert_eq!(weekday(2000, 2, 29), 1, "a Tuesday");
    }

    #[test]
    fn iso_week_year_boundaries() {
        assert_eq!(iso_week(2026, 1, 1), 1, "a Thursday: week 1");
        assert_eq!(iso_week(2026, 12, 31), 53, "2026 has 53 weeks");
        assert_eq!(iso_week(2027, 1, 1), 53, "still week 53 of 2026");
        assert_eq!(iso_week(2027, 1, 4), 1);
        assert_eq!(iso_week(2024, 12, 30), 1, "already week 1 of 2025");
        assert_eq!(iso_week(2026, 12, 22), 52);
    }

    #[test]
    fn february_leap_year() {
        let m = month(&day(2028, 2, 10), 0);
        let days: Vec<u8> = m.rows.iter().flat_map(|r| r.days).flatten().collect();
        assert_eq!(days, (1..=29).collect::<Vec<_>>());
    }

    #[test]
    fn month_starting_on_sunday_with_monday_first() {
        // March 2026 starts on a Sunday.
        let m = month(&day(2026, 3, 1), 0);
        assert_eq!(m.first_column, 0);
        assert_eq!(
            m.rows[0].days,
            [None, None, None, None, None, None, Some(1)]
        );
        assert_eq!(m.rows.len(), 6);
    }

    #[test]
    fn sunday_first_layout() {
        let m = month(&day(2026, 3, 1), 6);
        assert_eq!(m.first_column, 6);
        assert_eq!(m.rows[0].days[0], Some(1));
        assert_eq!(m.rows.len(), 5);
    }

    #[test]
    fn today_marked_once() {
        let m = month(&day(2026, 12, 22), 0);
        let marks: Vec<(usize, usize)> = m
            .rows
            .iter()
            .enumerate()
            .filter_map(|(i, r)| r.today.map(|c| (i, c)))
            .collect();
        assert_eq!(marks.len(), 1);
        let (row, column) = marks[0];
        assert_eq!(m.rows[row].days[column], Some(22));
    }

    #[test]
    fn always_four_to_six_rows() {
        for (y, mo) in [(2026, 2), (2015, 2), (2026, 8), (2026, 3), (2027, 1)] {
            for first in 0..7 {
                let n = month(&day(y, mo, 1), first).rows.len();
                assert!((4..=6).contains(&n), "{y}-{mo} first {first}: {n}");
            }
        }
        // February 2021 starts on a Monday and has 28 days: exactly four rows.
        assert_eq!(weekday(2021, 2, 1), 0);
        assert_eq!(month(&day(2021, 2, 1), 0).rows.len(), 4);
    }

    #[test]
    fn week_numbers_of_rows() {
        let m = month(&day(2026, 12, 1), 0);
        assert_eq!(m.rows[0].week, 49);
        assert_eq!(m.rows.last().unwrap().week, 53);
    }

    #[test]
    fn week_numbers_when_weeks_start_on_another_day() {
        let weeks = |year, month_, first| -> Vec<u8> {
            let m = month(&day(year, month_, 1), first);
            m.rows.iter().map(|r| r.week).collect()
        };
        assert_eq!(weeks(2026, 12, 6), [49, 50, 51, 52, 53]);
        assert_eq!(weeks(2026, 12, 5), [49, 50, 51, 52, 53]);
        // The first and last Thursday lie in the months next to it.
        assert_eq!(weeks(2027, 1, 6), [53, 1, 2, 3, 4, 5]);
        assert_eq!(weeks(2024, 12, 6), [49, 50, 51, 52, 1]);
        // No week twice and none left out.
        for month_ in 1..=12 {
            for first in 0..7 {
                let w = weeks(2025, month_, first);
                let on = |p: &[u8]| p[1] == p[0] + 1 || p[1] == 1;
                assert!(w.windows(2).all(on), "{month_} {first}: {w:?}");
            }
        }
    }
}
