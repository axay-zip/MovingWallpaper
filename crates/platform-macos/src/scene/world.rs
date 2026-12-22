//! The time, the mouse, and the Mac's own way of writing times, dates and
//! weekday names, for the scenes.

use std::cell::Cell;
use std::time::Instant;

use engine::scene::clock::LocalTime;
use engine::scene::show::World;
use objc2::MainThreadMarker;
use objc2::rc::Retained;
use objc2_app_kit::{NSEvent, NSScreen, NSWorkspace};
use objc2_foundation::{
    NSCalendar, NSCalendarUnit, NSDate, NSDateComponents, NSDateFormatter, NSString,
};

/// The person asked for less motion (Settings > Accessibility > Display).
pub fn reduced_motion() -> bool {
    NSWorkspace::sharedWorkspace().accessibilityDisplayShouldReduceMotion()
}

pub struct RealWorld {
    started: Instant,
    /// `None` for a picture made on another thread, which needs no mouse.
    mtm: Option<MainThreadMarker>,
    /// The height of the main display, which can change while a scene plays.
    main_height: Cell<f64>,
}

impl RealWorld {
    pub fn new(mtm: Option<MainThreadMarker>) -> RealWorld {
        RealWorld {
            started: Instant::now(),
            mtm,
            main_height: Cell::new(0.0),
        }
    }
}

fn date(t: &LocalTime) -> Option<Retained<NSDate>> {
    let parts = NSDateComponents::new();
    parts.setYear(t.year as isize);
    parts.setMonth(isize::from(t.month));
    parts.setDay(isize::from(t.day));
    parts.setHour(isize::from(t.hour));
    parts.setMinute(isize::from(t.minute));
    parts.setSecond(isize::from(t.second));
    NSCalendar::currentCalendar().dateFromComponents(&parts)
}

/// Written the way the person's region orders these parts.
fn written(t: &LocalTime, parts: &str) -> String {
    let format = NSDateFormatter::new();
    format.setLocalizedDateFormatFromTemplate(&NSString::from_str(parts));
    date(t).map_or_else(String::new, |d| format.stringFromDate(&d).to_string())
}

impl World for RealWorld {
    fn elapsed(&self) -> i64 {
        (self.started.elapsed().as_nanos() / 100) as i64
    }

    fn local(&self, ahead_ms: u64) -> LocalTime {
        let then = NSDate::dateWithTimeIntervalSinceNow(ahead_ms as f64 / 1000.0);
        let units = NSCalendarUnit::Year
            | NSCalendarUnit::Month
            | NSCalendarUnit::Day
            | NSCalendarUnit::Weekday
            | NSCalendarUnit::Hour
            | NSCalendarUnit::Minute
            | NSCalendarUnit::Second
            | NSCalendarUnit::Nanosecond;
        let parts = NSCalendar::currentCalendar().components_fromDate(units, &then);
        LocalTime {
            year: parts.year() as i32,
            month: parts.month() as u8,
            day: parts.day() as u8,
            // The Mac counts from 1 for Sunday.
            weekday: ((parts.weekday() + 5).rem_euclid(7)) as u8,
            hour: parts.hour() as u8,
            minute: parts.minute() as u8,
            second: parts.second() as u8,
            millis: (parts.nanosecond() / 1_000_000).clamp(0, 999) as u16,
        }
    }

    fn cursor(&self) -> (i32, i32) {
        let main = self.mtm.and_then(|m| NSScreen::screens(m).firstObject());
        if let Some(main) = main {
            self.main_height.set(main.frame().size.height);
        }
        let at = NSEvent::mouseLocation();
        (
            at.x.floor() as i32,
            (self.main_height.get() - at.y).floor() as i32,
        )
    }

    fn time_text(&self, t: &LocalTime, hours24: Option<bool>, seconds: bool) -> String {
        // "j" is the hour as the person's region counts it.
        let hour = match hours24 {
            None => "j",
            Some(true) => "HH",
            Some(false) => "h",
        };
        written(t, &format!("{hour}mm{}", if seconds { "ss" } else { "" }))
    }

    fn date_text(&self, t: &LocalTime) -> String {
        written(t, "EEEEdMMMM")
    }

    fn month_title(&self, t: &LocalTime) -> String {
        written(t, "yMMMM")
    }

    fn first_day_of_week(&self) -> u8 {
        ((NSCalendar::currentCalendar().firstWeekday() + 5) % 7) as u8
    }

    fn weekday_labels(&self) -> [String; 7] {
        // From Sunday on.
        let names = NSCalendar::currentCalendar().shortStandaloneWeekdaySymbols();
        let first = usize::from(self.first_day_of_week());
        std::array::from_fn(|i| {
            let from_sunday = (first + i + 1) % 7;
            names
                .iter()
                .nth(from_sunday)
                .map_or_else(String::new, |name| name.to_string())
        })
    }
}
