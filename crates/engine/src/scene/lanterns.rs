//! Paper lanterns rise over a lake.

use super::art::*;

/// How many are in the air.
const LANTERNS: u32 = 34;
const STARS: u32 = 70;
/// Where the far shore is, from the top.
const SHORE: f32 = 0.83;

/// Around (0, 0), one unit high, wider at the top.
const PAPER: [P; 11] = [
    (-0.20, -0.52),
    (0.20, -0.52),
    (0.37, -0.42),
    (0.40, -0.18),
    (0.33, 0.20),
    (0.27, 0.46),
    (0.0, 0.50),
    (-0.27, 0.46),
    (-0.33, 0.20),
    (-0.40, -0.18),
    (-0.37, -0.42),
];

struct Lantern {
    at: P,
    size: f32,
    tilt: f32,
    /// 0 far away to 1 near.
    near: f32,
    light: f32,
    red: f32,
}

fn lantern(i: u32, size: P, t: f64) -> Lantern {
    let (w, h) = size;
    // Far ones first, so near ones are drawn over them.
    let near = ((i as f32 + 0.5) / LANTERNS as f32).powf(1.6);
    let big = w.min(h) * between(0.030, 0.125, near);
    let seconds = between(150.0, 62.0, near) * between(0.85, 1.15, chance(i, 1));
    let way = ((t / f64::from(seconds)).fract() as f32 + chance(i, 2)).fract();
    let sway = swing(t, between(9.0, 15.0, chance(i, 3)), chance(i, 4));
    let slower = swing(t, 31.0, chance(i, 5));
    let x = (chance(i, 6) * 1.1 - 0.05) * w + (sway * 0.35 + slower * 0.8) * big;
    // They start on the water and leave over the top.
    let y = between(h * SHORE + big * 0.3, -big * 1.2, way);
    let flicker = 0.88 + 0.12 * swing(t, 1.7, chance(i, 7)) * swing(t, 0.9, chance(i, 8));
    Lantern {
        at: (x, y),
        size: big,
        tilt: sway * 0.10,
        near,
        // Lit slowly after the start.
        light: flicker * (way * 14.0).min(1.0),
        red: chance(i, 9),
    }
}

pub fn draw(size: (u32, u32), t: f64, dark: bool) -> Vec<Op> {
    let (w, h) = (size.0 as f32, size.1 as f32);
    let unit = w.min(h);
    let shore = h * SHORE;
    let mut ops = Vec::with_capacity(400);
    ops.push(Op::Sky(if dark {
        vec![
            (0.0, 0x04101C),
            (0.45, 0x0B2C3D),
            (0.74, 0x1C5561),
            (SHORE, 0x4E7F78),
            (SHORE + 0.005, 0x174450),
            (1.0, 0x04121C),
        ]
    } else {
        vec![
            (0.0, 0x7DB9CC),
            (0.45, 0xB9DAD8),
            (0.74, 0xF5DFC0),
            (SHORE, 0xFBC9A0),
            (SHORE + 0.005, 0xA9CFCD),
            (1.0, 0x4C93A4),
        ]
    }));
    if dark {
        for i in 0..STARS {
            let twinkle = 0.55 + 0.45 * swing(t, between(3.0, 8.0, chance(i, 20)), chance(i, 21));
            let r = unit * between(0.0006, 0.0017, chance(i, 22));
            ops.push(Op::Oval {
                at: (chance(i, 23) * w, chance(i, 24).powf(1.4) * h * 0.62),
                radius: (r, r),
                paint: paint(0xDDF3F0, twinkle * 0.8),
            });
        }
    }
    let lanterns: Vec<Lantern> = (0..LANTERNS).map(|i| lantern(i, (w, h), t)).collect();
    // The far shore, with trees.
    // Two points at each lower corner keep the waterline straight.
    let mut land = vec![(-unit * 0.1, shore + 2.0), (-unit * 0.2, shore + 2.0)];
    for i in 0..=40u32 {
        let x = w * (i as f32 / 40.0 * 1.04 - 0.02);
        let rise = 0.35 + 0.65 * (0.5 + 0.5 * swing(f64::from(i), 17.0, 0.2));
        land.push((
            x,
            shore - unit * (0.012 + 0.034 * rise * chance(i, 30).max(0.25)),
        ));
    }
    land.extend([(w + unit * 0.2, shore + 2.0), (w + unit * 0.1, shore + 2.0)]);
    ops.push(smooth(
        &land,
        paint(if dark { 0x0A2630 } else { 0x6E9FA0 }, 1.0),
    ));

    // Their light on the water.
    for l in &lanterns {
        let up = (shore - l.at.1).max(0.0);
        let y = shore + (h - shore) * (0.12 + 0.8 * l.near) + up * 0.02;
        let wobble = swing(t, 2.6, l.red) * l.size * 0.12;
        let strength = (1.0 - up / shore).max(0.0) * l.light;
        ops.push(Op::Glow {
            at: (l.at.0 + wobble, y),
            radius: (l.size * 0.55, l.size * between(0.9, 1.5, l.near)),
            paint: paint(0xFFA64D, strength * if dark { 0.65 } else { 0.4 }),
        });
    }
    for i in 0..26u32 {
        let depth = (i as f32 + 0.5) / 26.0;
        let y = shore + (h - shore) * depth.powf(1.5);
        let long = unit * between(0.02, 0.13, depth) * between(0.6, 1.4, chance(i, 40));
        let x = chance(i, 41) * w + swing(t, between(7.0, 13.0, chance(i, 42)), depth) * long * 0.4;
        let seen = 0.5 + 0.5 * swing(t, between(3.0, 6.0, chance(i, 43)), chance(i, 44));
        ops.push(Op::Line {
            from: (x - long, y),
            to: (x + long, y),
            width: unit * between(0.0008, 0.0028, depth),
            paint: paint(if dark { 0x9FD6CF } else { 0xFFFFFF }, seen * 0.28),
        });
    }

    for l in &lanterns {
        let s = l.size;
        let haze = between(0.55, 1.0, l.near);
        let reach = s * if dark { 1.75 } else { 1.2 };
        ops.push(Op::Glow {
            at: (l.at.0, l.at.1 + s * 0.12),
            radius: (reach, reach),
            paint: paint(0xFF9A3D, l.light * haze * if dark { 0.55 } else { 0.35 }),
        });
        let edge = mix(0xE8702A, 0xD9482F, l.red);
        ops.push(smooth(
            &placed(&PAPER, l.at, s, l.tilt),
            paint(
                mix(if dark { 0x2A5560 } else { 0xE6D3BC }, edge, haze),
                0.96,
            ),
        ));
        // The flame lights the paper from below.
        let flame = placed(&[(0.0, 0.24)], l.at, s, l.tilt)[0];
        ops.push(Op::Glow {
            at: (flame.0, flame.1 - s * 0.14),
            radius: (s * 0.36, s * 0.58),
            paint: paint(0xFFD27A, l.light * between(0.7, 0.95, l.near)),
        });
        ops.push(Op::Glow {
            at: flame,
            radius: (s * 0.20, s * 0.24),
            paint: paint(0xFFF6D8, l.light),
        });
        let rim = placed(&[(-0.25, 0.47), (0.25, 0.47)], l.at, s, l.tilt);
        ops.push(Op::Line {
            from: rim[0],
            to: rim[1],
            width: s * 0.035,
            paint: paint(0x7A2E1A, 0.55 * haze),
        });
    }
    ops
}
