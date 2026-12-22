//! The clock and the calendar that stand on a scene.

use super::art::*;
use super::calendar::Month;
use super::clock::Hands;
use crate::pause::Area;

/// Text and accent colours.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Ink {
    pub text: u32,
    pub accent: u32,
    /// On the accent.
    pub on_accent: u32,
    /// Behind a calendar, so it is easy to read on a moving picture.
    pub panel: u32,
}

/// Colours that stand out on a light or a dark background.
pub fn ink(light_behind: bool) -> Ink {
    if light_behind {
        Ink {
            text: 0x17323D,
            accent: 0xC2452D,
            on_accent: 0xFFFFFF,
            panel: 0xF8FBFA,
        }
    } else {
        Ink {
            text: 0xF7F4EC,
            accent: 0xFFB45C,
            on_accent: 0x2A1B10,
            panel: 0x070C1A,
        }
    }
}

/// Whether text on this colour should be dark.
pub fn is_light(rgb: u32) -> bool {
    let (r, g, b) = ((rgb >> 16) & 0xff, (rgb >> 8) & 0xff, rgb & 0xff);
    (2126 * r + 7152 * g + 722 * b) / 10_000 > 140
}

fn text(area: Area, text: &str, size: f32, weight: Weight, rgb: u32) -> Op {
    Op::Text {
        area,
        text: text.into(),
        size,
        weight,
        rgb,
    }
}

pub fn digital(place: Area, time: &str, date: Option<&str>, ink: Ink) -> Vec<Op> {
    let h = (place.bottom - place.top) as f32;
    let split = match date {
        Some(_) => place.top + (h * 0.74) as i32,
        None => place.bottom,
    };
    let top = Area {
        bottom: split,
        ..place
    };
    let mut ops = vec![text(
        top,
        time,
        (split - place.top) as f32 * 0.78,
        Weight::Light,
        ink.text,
    )];
    if let Some(date) = date {
        let below = Area {
            top: split,
            ..place
        };
        ops.push(text(
            below,
            date,
            (place.bottom - split) as f32 * 0.7,
            Weight::Normal,
            ink.text,
        ));
    }
    ops
}

pub fn analogue(place: Area, hands: Hands, date: Option<&str>, ink: Ink) -> Vec<Op> {
    let (w, h) = (
        (place.right - place.left) as f32,
        (place.bottom - place.top) as f32,
    );
    let centre = (place.left as f32 + w / 2.0, place.top as f32 + h / 2.0);
    let r = w.min(h) / 2.0;
    let on = |degrees: f32, length: f32| {
        let (s, c) = degrees.to_radians().sin_cos();
        (centre.0 + s * r * length, centre.1 - c * r * length)
    };
    let line = |from: P, to: P, width: f32, rgb: u32| Op::Line {
        from,
        to,
        width: r * width,
        paint: paint(rgb, 1.0),
    };
    let mut ops = vec![
        Op::Oval {
            at: centre,
            radius: (r, r),
            paint: paint(ink.panel, 0.42),
        },
        Op::Ring {
            at: centre,
            radius: (r, r),
            width: r * 0.015,
            paint: paint(ink.text, 0.45),
        },
    ];
    for tick in 0..12 {
        let major = tick % 3 == 0;
        let a = tick as f32 * 30.0;
        ops.push(line(
            on(a, if major { 0.82 } else { 0.88 }),
            on(a, 0.94),
            if major { 0.03 } else { 0.015 },
            ink.text,
        ));
    }
    if let Some(date) = date {
        let area = Area {
            left: (centre.0 - r * 0.5) as i32,
            top: (centre.1 + r * 0.30) as i32,
            right: (centre.0 + r * 0.5) as i32,
            bottom: (centre.1 + r * 0.52) as i32,
        };
        ops.push(text(area, date, r * 0.11, Weight::Normal, ink.text));
    }
    ops.push(line(centre, on(hands.hour, 0.5), 0.06, ink.text));
    ops.push(line(centre, on(hands.minute, 0.75), 0.04, ink.text));
    if let Some(s) = hands.second {
        ops.push(line(on(s + 180.0, 0.12), on(s, 0.85), 0.015, ink.accent));
    }
    let dot = if hands.second.is_some() {
        ink.accent
    } else {
        ink.text
    };
    ops.push(Op::Oval {
        at: centre,
        radius: (r * 0.04, r * 0.04),
        paint: paint(dot, 1.0),
    });
    ops
}

/// `labels`: short weekday names in the order of the columns.
pub fn calendar(
    place: Area,
    title: &str,
    labels: &[String; 7],
    month: &Month,
    week_numbers: bool,
    ink: Ink,
) -> Vec<Op> {
    let (w, h) = (
        (place.right - place.left) as f32,
        (place.bottom - place.top) as f32,
    );
    let first = if week_numbers { 1.0 } else { 0.0 };
    // A title, the weekday names, the weeks, and a margin around them.
    let margin = h * 0.06;
    let cell_w = (w - 2.0 * margin) / (7.0 + first);
    let cell_h = (h - 2.0 * margin) / (2.4 + month.rows.len() as f32);
    let (left, top) = (place.left as f32 + margin, place.top as f32 + margin);
    let cell = |row: f32, column: f32| Area {
        left: (left + column * cell_w) as i32,
        top: (top + row * cell_h) as i32,
        right: (left + (column + 1.0) * cell_w) as i32,
        bottom: (top + (row + 1.0) * cell_h) as i32,
    };
    let mut ops = vec![Op::Panel {
        area: place,
        corner: h * 0.05,
        paint: paint(ink.panel, 0.50),
    }];
    let head = Area {
        left: left as i32,
        top: top as i32,
        right: (left + w - 2.0 * margin) as i32,
        bottom: (top + cell_h * 1.4) as i32,
    };
    ops.push(text(head, title, cell_h * 0.6, Weight::Light, ink.text));
    for (i, label) in labels.iter().enumerate() {
        let area = cell(1.4, first + i as f32);
        ops.push(text(
            area,
            label,
            cell_h * 0.34,
            Weight::SemiBold,
            ink.accent,
        ));
    }
    for (i, row) in month.rows.iter().enumerate() {
        let y = 2.4 + i as f32;
        if week_numbers {
            let week = row.week.to_string();
            ops.push(text(
                cell(y, 0.0),
                &week,
                cell_h * 0.30,
                Weight::Normal,
                ink.accent,
            ));
        }
        for (c, day) in row.days.iter().enumerate() {
            let Some(day) = day else { continue };
            let area = cell(y, first + c as f32);
            let today = row.today == Some(c);
            if today {
                let r = cell_w.min(cell_h) * 0.44;
                ops.push(Op::Oval {
                    at: (
                        (area.left + area.right) as f32 / 2.0,
                        (area.top + area.bottom) as f32 / 2.0,
                    ),
                    radius: (r, r),
                    paint: paint(ink.accent, 1.0),
                });
            }
            let (weight, rgb) = if today {
                (Weight::SemiBold, ink.on_accent)
            } else {
                (Weight::Normal, ink.text)
            };
            ops.push(text(area, &day.to_string(), cell_h * 0.44, weight, rgb));
        }
    }
    ops
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::scene::calendar::month;
    use crate::scene::clock::LocalTime;

    const PLACE: Area = Area {
        left: 100,
        top: 50,
        right: 700,
        bottom: 650,
    };

    #[test]
    fn a_calendar_marks_today_once_and_stays_in_its_place() {
        let day = LocalTime {
            year: 2026,
            month: 12,
            day: 22,
            weekday: 1,
            hour: 9,
            minute: 0,
            second: 0,
            millis: 0,
        };
        let labels = ["M", "T", "W", "T", "F", "S", "S"].map(String::from);
        let ops = calendar(
            PLACE,
            "December",
            &labels,
            &month(&day, 0),
            true,
            ink(false),
        );
        let marks = ops.iter().filter(|o| matches!(o, Op::Oval { .. })).count();
        assert_eq!(marks, 1);
        let mut days = 0;
        for op in &ops {
            if let Op::Text { area, text, .. } = op {
                assert!(
                    area.left >= PLACE.left && area.right <= PLACE.right,
                    "{text}"
                );
                assert!(
                    area.top >= PLACE.top && area.bottom <= PLACE.bottom,
                    "{text}"
                );
                days += usize::from(text.parse::<u8>().is_ok());
            }
        }
        assert_eq!(days, 31 + 5, "days and week numbers");
    }

    #[test]
    fn text_stands_out() {
        assert!(is_light(0xFFFFFF) && !is_light(0x1E2649));
        assert!(is_light(ink(false).text) && !is_light(ink(true).text));
    }
}
