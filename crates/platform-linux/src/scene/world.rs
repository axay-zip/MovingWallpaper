//! The time, the mouse, and the person's own way of writing times, dates and
//! weekday names, for the scenes.

use std::ffi::{CStr, CString};
use std::time::{Instant, SystemTime, UNIX_EPOCH};

use engine::scene::clock::LocalTime;
use engine::scene::show::World;

use crate::region::Region;
use crate::wayland::Mouse;

// The GNU C library's numbers for these; the `libc` crate does not name them.
const FIRST_WEEKDAY: libc::nl_item = 0x20068;
const WEEK_FIRST_DAY: libc::nl_item = 0x20066;
/// That item is a Monday; otherwise weeks are counted from a Sunday.
const A_MONDAY: usize = 19_971_201;

/// The person's language and region.
struct Locale(libc::locale_t);

impl Locale {
    fn new() -> Locale {
        // SAFETY: plain C strings; a null result is replaced by the plain
        // locale, which always exists.
        unsafe {
            let own = libc::newlocale(libc::LC_ALL_MASK, c"".as_ptr(), std::ptr::null_mut());
            Locale(if own.is_null() {
                libc::newlocale(libc::LC_ALL_MASK, c"C".as_ptr(), std::ptr::null_mut())
            } else {
                own
            })
        }
    }

    fn item(&self, item: libc::nl_item) -> String {
        // SAFETY: a valid locale; the text is copied at once.
        let text = unsafe { CStr::from_ptr(libc::nl_langinfo_l(item, self.0)) };
        text.to_string_lossy().into_owned()
    }

    fn first_day(&self) -> u8 {
        // SAFETY: a valid locale. The first item is a single small number, the
        // second a number in the place of the pointer.
        let (first, from) = unsafe {
            let first = *libc::nl_langinfo_l(FIRST_WEEKDAY, self.0);
            (
                first as u8,
                libc::nl_langinfo_l(WEEK_FIRST_DAY, self.0) as usize,
            )
        };
        let from = if from == A_MONDAY { 0 } else { 6 };
        (from + first.clamp(1, 7) - 1) % 7
    }

    fn write(&self, t: &LocalTime, pattern: &str) -> String {
        let Ok(pattern) = CString::new(pattern) else {
            return String::new();
        };
        let mut out = [0u8; 256];
        // SAFETY: zero is a valid value for each part of `tm`, and `out` is as
        // long as said.
        let length = unsafe {
            let mut tm: libc::tm = std::mem::zeroed();
            tm.tm_year = t.year - 1900;
            tm.tm_mon = i32::from(t.month) - 1;
            tm.tm_mday = i32::from(t.day);
            // The C library counts from Sunday.
            tm.tm_wday = (i32::from(t.weekday) + 1) % 7;
            tm.tm_hour = i32::from(t.hour);
            tm.tm_min = i32::from(t.minute);
            tm.tm_sec = i32::from(t.second);
            let to = out.as_mut_ptr().cast();
            libc::strftime_l(to, out.len(), pattern.as_ptr(), &tm, self.0)
        };
        String::from_utf8_lossy(&out[..length]).into_owned()
    }
}

impl Drop for Locale {
    fn drop(&mut self) {
        // SAFETY: ours, and not used afterwards.
        unsafe { libc::freelocale(self.0) };
    }
}

pub struct RealWorld {
    started: Instant,
    mouse: Mouse,
    locale: Locale,
    region: Region,
}

impl RealWorld {
    pub fn new(mouse: Mouse) -> RealWorld {
        let locale = Locale::new();
        let region = Region {
            date: locale.item(libc::D_FMT),
            date_time: locale.item(libc::D_T_FMT),
            time: locale.item(libc::T_FMT),
            time12: locale.item(libc::T_FMT_AMPM),
            am: locale.item(libc::AM_STR),
            pm: locale.item(libc::PM_STR),
            month: locale.item(libc::MON_12),
            first_day: locale.first_day(),
        };
        RealWorld {
            started: Instant::now(),
            mouse,
            locale,
            region,
        }
    }
}

impl World for RealWorld {
    fn elapsed(&self) -> i64 {
        (self.started.elapsed().as_nanos() / 100) as i64
    }

    fn local(&self, ahead_ms: u64) -> LocalTime {
        let now = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .unwrap_or_default();
        let then = now + std::time::Duration::from_millis(ahead_ms);
        let seconds = then.as_secs() as libc::time_t;
        // SAFETY: `tm` is valid when zero and is filled in here. `tzset` lets
        // the C library notice a new time zone.
        let tm = unsafe {
            tzset();
            let mut tm: libc::tm = std::mem::zeroed();
            libc::localtime_r(&seconds, &mut tm);
            tm
        };
        LocalTime {
            year: tm.tm_year + 1900,
            month: (tm.tm_mon + 1) as u8,
            day: tm.tm_mday as u8,
            weekday: ((tm.tm_wday + 6) % 7) as u8,
            hour: tm.tm_hour as u8,
            minute: tm.tm_min as u8,
            // A leap second counts as the one before.
            second: tm.tm_sec.min(59) as u8,
            millis: then.subsec_millis() as u16,
        }
    }

    fn cursor(&self) -> (i32, i32) {
        self.mouse.get().unwrap_or((i32::MIN, i32::MIN))
    }

    fn time_text(&self, t: &LocalTime, hours24: Option<bool>, seconds: bool) -> String {
        self.region
            .time((t.hour, t.minute, t.second), hours24, seconds)
    }

    fn date_text(&self, t: &LocalTime) -> String {
        self.locale.write(t, self.region.day_pattern())
    }

    fn month_title(&self, t: &LocalTime) -> String {
        self.locale.write(t, self.region.month_pattern())
    }

    fn first_day_of_week(&self) -> u8 {
        self.region.first_day
    }

    fn weekday_labels(&self) -> [String; 7] {
        std::array::from_fn(|i| {
            let day = LocalTime {
                weekday: (self.region.first_day + i as u8) % 7,
                ..LocalTime::default()
            };
            self.locale.write(&day, "%a")
        })
    }
}

unsafe extern "C" {
    fn tzset();
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn writes_dates_in_the_regions_way() {
        let world = RealWorld::new(Mouse::default());
        let t = LocalTime {
            year: 2026,
            month: 12,
            day: 22,
            weekday: 1,
            hour: 13,
            minute: 5,
            ..LocalTime::default()
        };
        let got = [
            world.date_text(&t),
            world.month_title(&t),
            world.time_text(&t, None, false),
            world.weekday_labels().join(" "),
        ];
        // Set by whoever runs this with regions installed.
        if let Ok(want) = std::env::var("WANT_DATES") {
            assert_eq!(got.join("|"), want);
        }
        assert!(got.iter().all(|text| !text.is_empty()), "{got:?}");
    }

    #[test]
    fn the_time_is_now() {
        let world = RealWorld::new(Mouse::default());
        let (now, later) = (world.local(0), world.local(86_400_000));
        assert!(now.year >= 2026 && (1..=12).contains(&now.month));
        assert_eq!(later.weekday, (now.weekday + 1) % 7);
    }
}
