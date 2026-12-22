//! The sea under the moon, which has the phase it really has that day.

use super::Place;
use super::art::*;
use super::clock::LocalTime;

const HORIZON: f32 = 0.60;
const WAVES: usize = 8;
/// Days from one new moon to the next, on average.
const MONTH: f64 = 29.530_588;

/// Days since 1 January 1970.
fn day_number(year: i32, month: u8, day: u8) -> i64 {
    let y = i64::from(year) - i64::from(month <= 2);
    let era = y.div_euclid(400);
    let of_era = y.rem_euclid(400);
    let m = (i64::from(month) + 9) % 12;
    let of_year = (153 * m + 2) / 5 + i64::from(day) - 1;
    era * 146_097 + of_era * 365 + of_era / 4 - of_era / 100 + of_year - 719_468
}

/// How far the moon is in its month: 0 new, 0.25 half and growing, 0.5 full.
/// Right to within about half a day, which nobody can see.
pub fn moon_phase(year: i32, month: u8, day: u8) -> f32 {
    // There was a new moon on 6 January 2000, about 18:14 in Greenwich.
    let known = day_number(2000, 1, 6) as f64 + 0.76;
    let evening = day_number(year, month, day) as f64 + 0.85;
    ((evening - known) / MONTH).rem_euclid(1.0) as f32
}

/// The part of a moon of radius 1 that lies in the dark, as an outline.
fn shadow(phase: f32) -> Vec<P> {
    const N: usize = 24;
    let edge = (phase * std::f32::consts::TAU).cos();
    let growing = phase < 0.5;
    let row = |i: usize| {
        let a = std::f32::consts::PI * i as f32 / N as f32;
        (-a.cos(), a.sin())
    };
    let down = (0..=N).map(|i| {
        let (y, wide) = row(i);
        (if growing { -wide } else { wide }, y)
    });
    let up = (0..=N).rev().map(|i| {
        let (y, wide) = row(i);
        (if growing { edge * wide } else { -edge * wide }, y)
    });
    down.chain(up).collect()
}

/// Where the moon stands, away from the calendar.
fn moon_at(place: Place) -> P {
    match place {
        Place::TopRight | Place::Right | Place::BottomRight => (0.24, 0.24),
        Place::Top | Place::Centre | Place::Bottom => (0.84, 0.20),
        _ => (0.73, 0.25),
    }
}

fn wave_height(n: usize, x: f32, unit: f32, t: f64) -> f32 {
    let near = n as f32 / (WAVES - 1) as f32;
    let high = unit * between(0.0016, 0.021, near.powf(1.3));
    let long = unit * between(0.16, 0.85, near);
    let i = n as u32;
    let one = swing(t, between(6.5, 9.5, chance(i, 1)), x / long + chance(i, 2));
    let two = swing(
        t,
        between(4.0, 6.0, chance(i, 3)),
        chance(i, 4) - x / (long * 0.43),
    );
    high * (one * 0.75 + two * 0.35)
}

pub fn draw(size: (u32, u32), t: f64, dark: bool, day: &LocalTime, place: Place) -> Vec<Op> {
    let (w, h) = (size.0 as f32, size.1 as f32);
    let unit = w.min(h);
    let horizon = h * HORIZON;
    let mut ops = Vec::with_capacity(260);
    ops.push(Op::Sky(if dark {
        vec![
            (0.0, 0x050817),
            (0.32, 0x101C3D),
            (HORIZON, 0x47668F),
            (1.0, 0x0A1428),
        ]
    } else {
        vec![
            (0.0, 0x86B6D9),
            (0.32, 0xC3DCE8),
            (HORIZON, 0xFBE6CF),
            (1.0, 0x2F7189),
        ]
    }));
    if dark {
        for i in 0..90u32 {
            let twinkle = 0.55 + 0.45 * swing(t, between(3.0, 9.0, chance(i, 20)), chance(i, 21));
            let r = unit * between(0.0005, 0.0018, chance(i, 22).powi(3));
            ops.push(Op::Oval {
                at: (chance(i, 23) * w, chance(i, 24) * horizon * 0.86),
                radius: (r, r),
                paint: paint(0xE8EEFF, twinkle * 0.85),
            });
        }
        // Now and then one falls.
        let every = 37.0;
        let round = (t / every).floor();
        let since = (t - round * every) as f32;
        let i = (round as i64 % 1000) as u32;
        if since < 0.9 {
            let from = (
                between(0.15, 0.7, chance(i, 30)) * w,
                chance(i, 31) * h * 0.22,
            );
            let far = unit * 0.34;
            let head = since / 0.9;
            let tail = (head - 0.35).max(0.0);
            let on = |p: f32| (from.0 + far * p, from.1 + far * 0.38 * p);
            ops.push(Op::Line {
                from: on(tail),
                to: on(head),
                width: unit * 0.0022,
                paint: paint(0xFFFFFF, (1.0 - head) * 0.9),
            });
        }
    }

    // The moon.
    let part = moon_at(place);
    let (mx, my) = (part.0 * w, part.1 * h);
    let r = unit * 0.115;
    let phase = moon_phase(day.year, day.month, day.day);
    let lit = 0.5 - 0.5 * (phase * std::f32::consts::TAU).cos();
    for (reach, strength) in [(6.5, 0.30), (2.4, 0.34)] {
        ops.push(Op::Glow {
            at: (mx, my),
            radius: (r * reach, r * reach),
            paint: paint(
                if dark { 0x9DB9EE } else { 0xFFFFFF },
                strength * between(0.35, 1.0, lit),
            ),
        });
    }
    ops.push(Op::Oval {
        at: (mx, my),
        radius: (r, r),
        paint: paint(if dark { 0xF3EFE0 } else { 0xFFFDF5 }, 1.0),
    });
    for (x, y, size, strength) in [
        (-0.40, -0.30, 0.36, 0.13),
        (-0.52, 0.08, 0.30, 0.12),
        (-0.24, -0.48, 0.24, 0.10),
        (0.16, -0.36, 0.25, 0.13),
        (0.34, -0.12, 0.26, 0.12),
        (0.54, 0.10, 0.13, 0.12),
        (-0.30, 0.34, 0.17, 0.10),
        (0.12, 0.66, 0.06, 0.16),
        (0.28, 0.42, 0.04, 0.14),
        (-0.06, 0.12, 0.05, 0.14),
    ] {
        ops.push(Op::Oval {
            at: (mx + x * r, my + y * r),
            radius: (size * r, size * r * 0.86),
            paint: paint(0xA9A48F, strength),
        });
    }
    let hidden: Vec<P> = shadow(phase)
        .into_iter()
        .map(|(x, y)| (mx + x * r * 1.012, my + y * r * 1.012))
        .collect();
    ops.push(straight(
        &hidden,
        if dark {
            paint(0x131F40, 0.97)
        } else {
            paint(0xA9CADF, 0.94)
        },
    ));

    // Thin clouds drift past.
    for i in 0..5u32 {
        let long = unit * between(0.35, 0.8, chance(i, 50));
        let seconds = between(500.0, 900.0, chance(i, 51));
        let way = ((t / f64::from(seconds)).fract() as f32 + chance(i, 52)).fract();
        ops.push(Op::Glow {
            at: (
                way * (w + 2.0 * long) - long,
                h * between(0.16, 0.50, chance(i, 53)),
            ),
            radius: (long, unit * between(0.018, 0.045, chance(i, 54))),
            paint: paint(
                if dark { 0x7E97C4 } else { 0xFFFFFF },
                if dark { 0.20 } else { 0.55 },
            ),
        });
    }

    let (far, close) = if dark {
        (0x3E5C86, 0x050B1A)
    } else {
        (0xA7CBCF, 0x175269)
    };
    let glint = if dark { 0xDCE7FF } else { 0xFFFFFF };
    for n in 0..WAVES {
        let near = n as f32 / (WAVES - 1) as f32;
        let base = between(horizon, h * 0.94, near.powf(1.55));
        let mut line = vec![(-unit * 0.2, h + unit * 0.4), (-unit * 0.2, base)];
        for i in 0..=26 {
            let x = w * (i as f32 / 26.0 * 1.06 - 0.03);
            line.push((x, base + wave_height(n, x, unit, t)));
        }
        line.extend([(w + unit * 0.2, base), (w + unit * 0.2, h + unit * 0.4)]);
        ops.push(smooth(&line, paint(mix(far, close, near.powf(0.75)), 0.94)));

        if n == 2 {
            boat(&mut ops, (w, base), unit, t, dark);
        }
        // Moonlight on this wave.
        let band = between(
            horizon,
            h * 0.94,
            ((n + 1) as f32 / (WAVES - 1) as f32).powf(1.55),
        ) - base;
        for k in 0..15u32 {
            let i = n as u32 * 32 + k;
            let seen = swing(t, between(1.6, 3.8, chance(i, 60)), chance(i, 61));
            if seen <= 0.0 {
                continue;
            }
            let wide = unit * between(0.05, 0.24, near);
            let off = (chance(i, 62) + chance(i, 63) - 1.0) * wide;
            let x = mx + off + swing(t, 8.0, chance(i, 64)) * unit * 0.01;
            let y = base + wave_height(n, x, unit, t) + band * between(0.08, 0.95, chance(i, 65));
            let long = unit * between(0.006, 0.045, near) * between(0.5, 1.3, chance(i, 66));
            ops.push(Op::Oval {
                at: (x, y),
                radius: (long, unit * between(0.0008, 0.0032, near)),
                paint: paint(glint, seen * between(0.30, 0.85, lit)),
            });
        }
    }
    ops
}

/// A small sailing boat crosses in about eight minutes.
fn boat(ops: &mut Vec<Op>, (w, water): P, unit: f32, t: f64, dark: bool) {
    let s = unit * 0.085;
    let way = ((t / 480.0).fract() as f32 + 0.36).fract();
    let x = way * (w + 4.0 * s) - 2.0 * s;
    let y = water + wave_height(2, x, unit, t) - s * 0.02;
    let turn = swing(t, 5.3, 0.1) * 0.045;
    let shape = |points: &[P], p: Paint| straight(&placed(points, (x, y), s, turn), p);
    let (hull, sail) = if dark {
        (0x0B1225, 0xBFCDE8)
    } else {
        (0x6B3B2A, 0xFFF9EE)
    };
    ops.push(shape(
        &[(0.04, -0.16), (0.04, -1.0), (0.50, -0.20)],
        paint(sail, 0.95),
    ));
    ops.push(shape(
        &[(-0.03, -0.16), (-0.03, -0.86), (-0.36, -0.20)],
        paint(sail, 0.75),
    ));
    ops.push(shape(
        &[(-0.50, -0.13), (0.62, -0.15), (0.42, 0.05), (-0.36, 0.05)],
        paint(hull, 1.0),
    ));
    if dark {
        let lamp = placed(&[(-0.42, -0.24)], (x, y), s, turn)[0];
        ops.push(Op::Glow {
            at: lamp,
            radius: (s * 0.5, s * 0.5),
            paint: paint(0xFFB45C, 0.8),
        });
        ops.push(Op::Oval {
            at: lamp,
            radius: (s * 0.035, s * 0.035),
            paint: paint(0xFFF0CC, 1.0),
        });
        ops.push(Op::Glow {
            at: (lamp.0, y + s * 0.22),
            radius: (s * 0.12, s * 0.42),
            paint: paint(0xFFB45C, 0.5),
        });
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn day_numbers() {
        assert_eq!(day_number(1970, 1, 1), 0);
        assert_eq!(day_number(2000, 3, 1), 11_017);
        assert_eq!(day_number(1969, 12, 31), -1);
    }

    #[test]
    fn the_moon_has_its_real_phase() {
        // Eclipses happen only at new moon (of the sun) and full moon.
        for (y, m, d) in [(2017, 8, 21), (2024, 4, 8), (2026, 8, 12)] {
            let p = moon_phase(y, m, d);
            assert!(!(0.045..=0.955).contains(&p), "new on {y}-{m}-{d}: {p}");
        }
        for (y, m, d) in [(2018, 7, 27), (2022, 11, 8), (2025, 9, 7)] {
            let p = moon_phase(y, m, d);
            assert!((p - 0.5).abs() < 0.045, "full on {y}-{m}-{d}: {p}");
        }
    }

    /// Half the outline's enclosed area against the whole disc.
    fn hidden_part(phase: f32) -> f32 {
        let s = shadow(phase);
        let sum: f32 = (0..s.len())
            .map(|i| {
                let (a, b) = (s[i], s[(i + 1) % s.len()]);
                a.0 * b.1 - b.0 * a.1
            })
            .sum();
        (sum / 2.0).abs() / std::f32::consts::PI
    }

    #[test]
    fn the_shadow_covers_what_is_not_lit() {
        assert!(hidden_part(0.0) > 0.98);
        assert!(hidden_part(0.5) < 0.02);
        assert!((hidden_part(0.25) - 0.5).abs() < 0.02);
        assert!((hidden_part(0.75) - 0.5).abs() < 0.02);
        // Growing: the left is still dark. Shrinking: the right.
        assert!(shadow(0.25).iter().all(|p| p.0 < 0.01));
        assert!(shadow(0.75).iter().all(|p| p.0 > -0.01));
    }
}
