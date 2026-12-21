//! What a scene asks of the computer: the time, the mouse, and Windows'
//! own way of writing times, dates and weekday names. A trait, so tests can
//! pretend.

use std::time::Instant;

use engine::scene::clock::LocalTime;
use windows::Win32::Foundation::{FILETIME, POINT, SYSTEMTIME};
use windows::Win32::Globalization::*;
use windows::Win32::System::SystemInformation::GetLocalTime;
use windows::Win32::System::Time::{FileTimeToSystemTime, SystemTimeToFileTime};
use windows::Win32::UI::WindowsAndMessaging::{
    GetCursorPos, SPI_GETCLIENTAREAANIMATION, SYSTEM_PARAMETERS_INFO_UPDATE_FLAGS,
    SystemParametersInfoW,
};
use windows::core::{HSTRING, PCWSTR};

pub trait World: Send {
    /// 100-nanosecond ticks since the scene started.
    fn elapsed(&self) -> i64;
    /// The local time `ahead_ms` from now.
    fn local(&self, ahead_ms: u64) -> LocalTime;
    /// The mouse, in screen pixels.
    fn cursor(&self) -> (i32, i32);
    /// `hours24`: `None` as Windows writes the time.
    fn time_text(&self, t: &LocalTime, hours24: Option<bool>, seconds: bool) -> String;
    /// Weekday, day and month, as Windows writes them.
    fn date_text(&self, t: &LocalTime) -> String;
    /// Month and year, as Windows writes them.
    fn month_title(&self, t: &LocalTime) -> String;
    /// 0 Monday to 6 Sunday.
    fn first_day_of_week(&self) -> u8;
    /// Short weekday names, starting with the first day of the week.
    fn weekday_labels(&self) -> [String; 7];
}

/// Windows' animation effects are off (Settings > Accessibility > Visual effects).
pub fn reduced_motion() -> bool {
    let mut on = windows::core::BOOL(1);
    let read = unsafe {
        SystemParametersInfoW(
            SPI_GETCLIENTAREAANIMATION,
            0,
            Some(&mut on as *mut _ as *mut _),
            SYSTEM_PARAMETERS_INFO_UPDATE_FLAGS(0),
        )
    };
    read.is_ok() && !on.as_bool()
}

pub struct RealWorld {
    started: Instant,
}

impl Default for RealWorld {
    fn default() -> Self {
        RealWorld {
            started: Instant::now(),
        }
    }
}

fn to_system(t: &LocalTime) -> SYSTEMTIME {
    SYSTEMTIME {
        wYear: t.year.clamp(1601, 30827) as u16,
        wMonth: u16::from(t.month),
        wDayOfWeek: u16::from((t.weekday + 1) % 7),
        wDay: u16::from(t.day),
        wHour: u16::from(t.hour),
        wMinute: u16::from(t.minute),
        wSecond: u16::from(t.second),
        wMilliseconds: t.millis,
    }
}

fn from_system(s: &SYSTEMTIME) -> LocalTime {
    LocalTime {
        year: i32::from(s.wYear),
        month: s.wMonth as u8,
        day: s.wDay as u8,
        // Windows counts from Sunday.
        weekday: ((s.wDayOfWeek + 6) % 7) as u8,
        hour: s.wHour as u8,
        minute: s.wMinute as u8,
        second: s.wSecond as u8,
        millis: s.wMilliseconds,
    }
}

/// Calls one of Windows' text functions with a buffer it fills.
fn text(fill: impl Fn(&mut [u16]) -> i32) -> String {
    let mut buffer = [0u16; 128];
    let n = fill(&mut buffer).clamp(0, 128) as usize;
    // The count includes the closing zero.
    String::from_utf16_lossy(&buffer[..n.saturating_sub(1)])
}

fn time_format(hours24: bool, seconds: bool) -> &'static str {
    match (hours24, seconds) {
        (true, false) => "HH':'mm",
        (true, true) => "HH':'mm':'ss",
        (false, false) => "h':'mm tt",
        (false, true) => "h':'mm':'ss tt",
    }
}

impl World for RealWorld {
    fn elapsed(&self) -> i64 {
        (self.started.elapsed().as_nanos() / 100) as i64
    }

    fn local(&self, ahead_ms: u64) -> LocalTime {
        let now = unsafe { GetLocalTime() };
        if ahead_ms == 0 {
            return from_system(&now);
        }
        let mut file = FILETIME::default();
        if unsafe { SystemTimeToFileTime(&now, &mut file) }.is_err() {
            return from_system(&now);
        }
        let ticks = (u64::from(file.dwHighDateTime) << 32 | u64::from(file.dwLowDateTime))
            + ahead_ms * 10_000;
        let later = FILETIME {
            dwLowDateTime: ticks as u32,
            dwHighDateTime: (ticks >> 32) as u32,
        };
        let mut system = SYSTEMTIME::default();
        if unsafe { FileTimeToSystemTime(&later, &mut system) }.is_err() {
            return from_system(&now);
        }
        from_system(&system)
    }

    fn cursor(&self) -> (i32, i32) {
        let mut p = POINT::default();
        let _ = unsafe { GetCursorPos(&mut p) };
        (p.x, p.y)
    }

    fn time_text(&self, t: &LocalTime, hours24: Option<bool>, seconds: bool) -> String {
        let st = to_system(t);
        let format = hours24.map(|h| HSTRING::from(time_format(h, seconds)));
        let flags = if seconds {
            TIME_FORMAT_FLAGS(0)
        } else {
            TIME_NOSECONDS
        };
        text(|buffer| unsafe {
            GetTimeFormatEx(
                PCWSTR::null(),
                if format.is_some() {
                    TIME_FORMAT_FLAGS(0)
                } else {
                    flags
                },
                Some(&st),
                format
                    .as_ref()
                    .map_or(PCWSTR::null(), |f| PCWSTR(f.as_ptr())),
                Some(buffer),
            )
        })
    }

    fn date_text(&self, t: &LocalTime) -> String {
        let st = to_system(t);
        let weekday = text(|buffer| unsafe {
            GetDateFormatEx(
                PCWSTR::null(),
                ENUM_DATE_FORMATS_FLAGS(0),
                Some(&st),
                &HSTRING::from("dddd"),
                Some(buffer),
                PCWSTR::null(),
            )
        });
        // The locale's own order of day and month, such as "d MMMM".
        let pattern = text(|buffer| unsafe {
            GetLocaleInfoEx(PCWSTR::null(), LOCALE_SMONTHDAY, Some(buffer))
        });
        let pattern = HSTRING::from(if pattern.is_empty() {
            "d MMMM"
        } else {
            pattern.as_str()
        });
        let day = text(|buffer| unsafe {
            GetDateFormatEx(
                PCWSTR::null(),
                ENUM_DATE_FORMATS_FLAGS(0),
                Some(&st),
                &pattern,
                Some(buffer),
                PCWSTR::null(),
            )
        });
        format!("{weekday} {day}")
    }

    fn month_title(&self, t: &LocalTime) -> String {
        let st = to_system(t);
        text(|buffer| unsafe {
            GetDateFormatEx(
                PCWSTR::null(),
                DATE_YEARMONTH,
                Some(&st),
                PCWSTR::null(),
                Some(buffer),
                PCWSTR::null(),
            )
        })
    }

    fn first_day_of_week(&self) -> u8 {
        let value = text(|buffer| unsafe {
            GetLocaleInfoEx(PCWSTR::null(), LOCALE_IFIRSTDAYOFWEEK, Some(buffer))
        });
        value.trim().parse::<u8>().map_or(0, |d| d.min(6))
    }

    fn weekday_labels(&self) -> [String; 7] {
        let first = self.first_day_of_week();
        std::array::from_fn(|i| {
            let day = (u32::from(first) + i as u32) % 7;
            text(|buffer| unsafe {
                GetLocaleInfoEx(PCWSTR::null(), LOCALE_SABBREVDAYNAME1 + day, Some(buffer))
            })
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn local_time_ahead_crosses_midnight() {
        let world = RealWorld::default();
        let now = world.local(0);
        let tomorrow = world.local(86_400_000);
        assert_ne!(
            (now.year, now.month, now.day),
            (tomorrow.year, tomorrow.month, tomorrow.day)
        );
        assert_eq!((now.hour, now.minute), (tomorrow.hour, tomorrow.minute));
    }

    #[test]
    fn weekday_counts_from_monday() {
        // 22 December 2026 is a Tuesday.
        let st = SYSTEMTIME {
            wYear: 2026,
            wMonth: 12,
            wDayOfWeek: 2,
            wDay: 22,
            ..Default::default()
        };
        assert_eq!(from_system(&st).weekday, 1);
        assert_eq!(to_system(&from_system(&st)).wDayOfWeek, 2);
    }

    #[test]
    fn windows_writes_times_and_dates() {
        let world = RealWorld::default();
        let t = LocalTime {
            year: 2026,
            month: 12,
            day: 22,
            weekday: 1,
            hour: 21,
            minute: 7,
            second: 5,
            millis: 0,
        };
        assert_eq!(world.time_text(&t, Some(true), false), "21:07");
        assert_eq!(world.time_text(&t, Some(true), true), "21:07:05");
        assert!(world.time_text(&t, Some(false), false).starts_with("9:07"));
        assert!(!world.time_text(&t, None, false).is_empty());
        let date = world.date_text(&t);
        assert!(date.contains("22"), "{date:?}");
        assert!(world.month_title(&t).contains("2026"));
        let labels = world.weekday_labels();
        assert!(labels.iter().all(|l| !l.is_empty()));
        assert!(world.first_day_of_week() <= 6);
    }
}
