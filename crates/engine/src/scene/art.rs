//! The few things a scene is drawn from. A scene is worked out here as a list
//! of these, the same on every system; each system only has to paint them.

use crate::pause::Area;

/// A point in the picture's pixels, from its top left.
pub type P = (f32, f32);

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum Weight {
    Light,
    Normal,
    SemiBold,
}

/// A colour (0xRRGGBB) and how much of it covers what is below.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Paint {
    pub rgb: u32,
    pub alpha: f32,
}

pub fn paint(rgb: u32, alpha: f32) -> Paint {
    Paint { rgb, alpha }
}

#[derive(Debug, Clone, PartialEq)]
pub enum Op {
    /// The whole picture, from top to bottom: where (0 to 1) and which colour.
    Sky(Vec<(f32, u32)>),
    /// Light that fades out towards its edge.
    Glow {
        at: P,
        radius: P,
        paint: Paint,
    },
    Oval {
        at: P,
        radius: P,
        paint: Paint,
    },
    Ring {
        at: P,
        radius: P,
        width: f32,
        paint: Paint,
    },
    /// A closed outline of curves: two control points and an end each.
    Path {
        start: P,
        curves: Vec<[P; 3]>,
        paint: Paint,
    },
    /// With round ends.
    Line {
        from: P,
        to: P,
        width: f32,
        paint: Paint,
    },
    Panel {
        area: Area,
        corner: f32,
        paint: Paint,
    },
    /// In the middle of `area`, made smaller if it is too wide.
    Text {
        area: Area,
        text: String,
        size: f32,
        weight: Weight,
        rgb: u32,
    },
}

/// A closed outline that runs smoothly through all points.
pub fn smooth(points: &[P], paint: Paint) -> Op {
    let n = points.len();
    let p = |i: usize| points[i % n];
    let curves = (0..n)
        .map(|i| {
            let (a, b, c, d) = (p(i + n - 1), p(i), p(i + 1), p(i + 2));
            [
                (b.0 + (c.0 - a.0) / 6.0, b.1 + (c.1 - a.1) / 6.0),
                (c.0 - (d.0 - b.0) / 6.0, c.1 - (d.1 - b.1) / 6.0),
                c,
            ]
        })
        .collect();
    Op::Path {
        start: points[0],
        curves,
        paint,
    }
}

/// A closed outline with straight sides.
pub fn straight(points: &[P], paint: Paint) -> Op {
    let curves = (1..=points.len())
        .map(|i| {
            let (a, b) = (points[i - 1], points[i % points.len()]);
            [a, b, b]
        })
        .collect();
    Op::Path {
        start: points[0],
        curves,
        paint,
    }
}

/// Moves a shape drawn around (0, 0): scaled, turned (radians), then placed.
pub fn placed(shape: &[P], at: P, scale: f32, turn: f32) -> Vec<P> {
    let (s, c) = turn.sin_cos();
    shape
        .iter()
        .map(|&(x, y)| {
            let (x, y) = (x * scale, y * scale);
            (at.0 + x * c - y * s, at.1 + x * s + y * c)
        })
        .collect()
}

/// A number from 0 to 1 that is always the same for the same two numbers.
pub fn chance(i: u32, k: u32) -> f32 {
    let mut v = i.wrapping_mul(0x9E37_79B1) ^ k.wrapping_mul(0x85EB_CA77) ^ 0x2545_F491;
    v = (v ^ (v >> 15)).wrapping_mul(0x2C1B_3C6D);
    v = (v ^ (v >> 12)).wrapping_mul(0x297A_2D39);
    ((v ^ (v >> 15)) >> 8) as f32 / 16_777_216.0
}

pub fn between(low: f32, high: f32, part: f32) -> f32 {
    low + (high - low) * part
}

/// A wave from -1 to 1 that takes `seconds` for one turn. Exact also after
/// days, unlike a sine of a large `f32`.
pub fn swing(t: f64, seconds: f32, start: f32) -> f32 {
    let turn = (t / f64::from(seconds)).fract() as f32 + start;
    (turn * std::f32::consts::TAU).sin()
}

/// Between two colours.
pub fn mix(a: u32, b: u32, part: f32) -> u32 {
    let one = |shift: u32| {
        let (x, y) = ((a >> shift & 0xff) as f32, (b >> shift & 0xff) as f32);
        (between(x, y, part.clamp(0.0, 1.0)).round() as u32) << shift
    };
    one(16) | one(8) | one(0)
}
