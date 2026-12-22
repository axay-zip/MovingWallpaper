//! How times and dates are written where the person lives, from what the C
//! library says about it. It names no order for a date in words, so that is
//! worked out from the dates it does know.

/// The C library's patterns for one region.
#[derive(Debug, Clone, Default, PartialEq)]
pub struct Region {
    /// A date in numbers.
    pub date: String,
    /// Date and time together.
    pub date_time: String,
    pub time: String,
    /// The time in twelve hours; empty where nobody writes it so.
    pub time12: String,
    pub am: String,
    pub pm: String,
    /// A month's name, to see how the language writes months.
    pub month: String,
    /// 0 Monday to 6 Sunday.
    pub first_day: u8,
}

/// Where a pattern has one of these letters.
fn find(pattern: &str, letters: &str) -> Option<usize> {
    let mut before = ' ';
    let mut in_code = false;
    for (i, c) in pattern.char_indices() {
        if in_code && c.is_ascii_alphabetic() && !(before == '%' && "OE".contains(c)) {
            if letters.contains(c) {
                return Some(i);
            }
            in_code = false;
        } else if c == '%' {
            in_code = !in_code;
        }
        before = c;
    }
    None
}

impl Region {
    fn month_first(&self) -> bool {
        let order = |pattern: &str| {
            let (day, month) = (find(pattern, "de")?, find(pattern, "mbBh")?);
            Some(month < day)
        };
        // Swedes, for one, write 2026-12-22 but 22 December.
        let year_first = find(&self.date, "Yy") < find(&self.date, "de");
        let in_numbers = order(&self.date);
        if year_first {
            order(&self.date_time).or(in_numbers)
        } else {
            in_numbers
        }
        .unwrap_or(find(&self.date, "D").is_some())
    }

    /// The pattern for weekday, day and month.
    pub fn day_pattern(&self) -> &'static str {
        if self.month.ends_with('月') {
            "%B%-d日 %A"
        } else if self.month.ends_with('월') {
            "%B %-d일 %A"
        } else if self.month_first() {
            "%A, %B %-d"
        } else {
            "%A %-d %B"
        }
    }

    /// The pattern for month and year. `%OB` is the month's name on its own,
    /// which some languages write differently.
    pub fn month_pattern(&self) -> &'static str {
        if self.month.ends_with('月') {
            "%Y年%OB"
        } else if self.month.ends_with('월') {
            "%Y년 %OB"
        } else {
            "%OB %Y"
        }
    }

    /// `hours24`: `None` as the region writes the time.
    pub fn time(
        &self,
        (hour, minute, second): (u8, u8, u8),
        hours24: Option<bool>,
        seconds: bool,
    ) -> String {
        let hours24 = hours24.unwrap_or(find(&self.time, "rIlp").is_none());
        // Finns write 13.45.
        let dot = self.time.starts_with("%H.") || self.time.starts_with("%k.");
        let between = if dot { '.' } else { ':' };
        let mut rest = format!("{between}{minute:02}");
        if seconds {
            rest += &format!("{between}{second:02}");
        }
        if hours24 {
            return format!("{hour:02}{rest}");
        }
        let twelve = (hour + 11) % 12 + 1;
        let (own, usual) = if hour < 12 {
            (&self.am, "AM")
        } else {
            (&self.pm, "PM")
        };
        let half = if own.is_empty() { usual } else { own };
        if self.time12.starts_with("%p") {
            format!("{half} {twelve}{rest}")
        } else {
            format!("{twelve}{rest} {half}")
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn region(date: &str, date_time: &str, time: &str, time12: &str, month: &str) -> Region {
        Region {
            date: date.into(),
            date_time: date_time.into(),
            time: time.into(),
            time12: time12.into(),
            month: month.into(),
            ..Region::default()
        }
    }

    // As glibc has them.
    fn america() -> Region {
        let both = "%a %d %b %Y %r %Z";
        region("%m/%d/%Y", both, "%r", "%I:%M:%S %p", "December")
    }

    fn germany() -> Region {
        region("%d.%m.%Y", "%a %d %b %Y %T %Z", "%T", "", "Dezember")
    }

    fn korea() -> Region {
        let time12 = "%p %I시 %M분 %S초";
        let mut r = region(
            "%Y년 %m월 %d일",
            "%x (%a) %r",
            "%H시 %M분 %S초",
            time12,
            "12월",
        );
        (r.am, r.pm) = ("오전".into(), "오후".into());
        r
    }

    #[test]
    fn day_and_month_in_the_regions_order() {
        assert_eq!(america().day_pattern(), "%A, %B %-d");
        assert_eq!(germany().day_pattern(), "%A %-d %B");
        assert_eq!(korea().day_pattern(), "%B %-d일 %A");
        let sweden = region(
            "%Y-%m-%d",
            "%a %e %b %Y %H:%M:%S",
            "%H:%M:%S",
            "",
            "december",
        );
        assert_eq!(sweden.day_pattern(), "%A %-d %B");
        let hungary = region(
            "%Y-%m-%d",
            "%Y. %b. %-e., %A, %H:%M:%S %Z",
            "%T",
            "",
            "december",
        );
        assert_eq!(hungary.day_pattern(), "%A, %B %-d");
        // Short for month, day and year in numbers.
        let short = region("%D", "", "%T", "", "December");
        assert_eq!(short.day_pattern(), "%A, %B %-d");
        assert_eq!(Region::default().day_pattern(), "%A %-d %B");
    }

    #[test]
    fn month_and_year() {
        assert_eq!(america().month_pattern(), "%OB %Y");
        assert_eq!(korea().month_pattern(), "%Y년 %OB");
        let japan = region("%Y年%m月%d日", "", "", "", "12月");
        assert_eq!(japan.month_pattern(), "%Y年%OB");
        assert_eq!(japan.day_pattern(), "%B%-d日 %A");
    }

    #[test]
    fn the_time_as_the_region_writes_it() {
        assert_eq!(america().time((13, 5, 9), None, false), "1:05 PM");
        assert_eq!(america().time((0, 5, 9), None, true), "12:05:09 AM");
        assert_eq!(germany().time((9, 5, 9), None, false), "09:05");
        assert_eq!(korea().time((21, 5, 9), None, false), "21:05");
        let finland = region("%d.%m.%Y", "", "%H.%M.%S", "", "joulukuu");
        assert_eq!(finland.time((9, 5, 9), None, true), "09.05.09");
    }

    #[test]
    fn the_time_as_the_person_wants_it() {
        assert_eq!(america().time((13, 5, 9), Some(true), false), "13:05");
        // A region without words for the halves of a day.
        assert_eq!(germany().time((12, 0, 0), Some(false), false), "12:00 PM");
        assert_eq!(korea().time((9, 5, 9), Some(false), false), "오전 9:05");
    }

    #[test]
    fn codes_with_marks_are_found() {
        assert_eq!(find("%-d %OB", "B"), Some(6));
        assert_eq!(find("100%% d", "d"), None);
        assert_eq!(find("day", "d"), None);
    }
}
