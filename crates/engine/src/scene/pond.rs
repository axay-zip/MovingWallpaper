//! A pond from above. Koi swim among lily pads and come to the mouse.

use std::f32::consts::{PI, TAU};

use super::art::*;

const KOI: u32 = 9;
/// How long the fish stay interested after the mouse has stopped.
const CURIOUS_S: f32 = 5.0;
/// The longest step; after a pause the pond just goes on.
const STEP_S: f32 = 0.1;

struct Koi {
    at: P,
    heading: f32,
    /// Lengths of its body per second.
    speed: f32,
    /// Where in its tail stroke it is, in turns.
    stroke: f32,
    /// How much it is turning, which bends the body.
    bend: f32,
    length: f32,
}

struct Ripple {
    at: P,
    age: f32,
    life: f32,
    reach: f32,
}

pub struct Pond {
    size: P,
    koi: Vec<Koi>,
    ripples: Vec<Ripple>,
    mouse: Option<P>,
    /// Seconds since the mouse last moved over the pond.
    still_for: f32,
    since_ripple: f32,
    drops: u32,
    time: f32,
}

fn turn_to(from: f32, to: f32) -> f32 {
    (to - from + PI).rem_euclid(TAU) - PI
}

impl Pond {
    pub fn new(size: (u32, u32)) -> Pond {
        let (w, h) = (size.0 as f32, size.1 as f32);
        let koi = (0..KOI)
            .map(|i| Koi {
                at: (
                    between(0.1, 0.9, chance(i, 1)) * w,
                    between(0.12, 0.88, chance(i, 2)) * h,
                ),
                heading: chance(i, 3) * TAU,
                speed: 0.4,
                stroke: chance(i, 4),
                bend: 0.0,
                length: w.min(h) * between(0.15, 0.27, chance(i, 5)),
            })
            .collect();
        Pond {
            size: (w, h),
            koi,
            ripples: Vec::new(),
            mouse: None,
            still_for: f32::MAX,
            since_ripple: 0.0,
            drops: 0,
            time: 0.0,
        }
    }

    /// Goes on by `dt` seconds. `mouse`: where it is, if over the pond.
    pub fn step(&mut self, dt: f32, mouse: Option<P>) {
        let dt = dt.clamp(0.0, STEP_S);
        self.time += dt;
        let unit = self.size.0.min(self.size.1);
        let moved = match (mouse, self.mouse) {
            (Some(a), Some(b)) => (a.0 - b.0).hypot(a.1 - b.1) > unit * 0.002,
            _ => false,
        };
        self.mouse = mouse.or(self.mouse);
        self.still_for = if moved {
            0.0
        } else {
            (self.still_for + dt).min(1e6)
        };
        self.since_ripple += dt;
        if moved && self.since_ripple > 0.16 {
            self.ripple(self.mouse.unwrap_or_default(), 1.8, unit * 0.075);
        } else if self.since_ripple > 2.4 {
            // Something small touches the water.
            self.drops = self.drops.wrapping_add(1);
            let at = (
                chance(self.drops, 70) * self.size.0,
                chance(self.drops, 71) * self.size.1,
            );
            self.ripple(at, 3.4, unit * 0.11);
        }
        for r in &mut self.ripples {
            r.age += dt;
        }
        self.ripples.retain(|r| r.age < r.life);

        let food = self.mouse.filter(|_| self.still_for < CURIOUS_S);
        let others: Vec<P> = self.koi.iter().map(|k| k.at).collect();
        for (i, k) in self.koi.iter_mut().enumerate() {
            k.swim(i as u32, dt, self.time, self.size, food, &others);
        }
    }

    fn ripple(&mut self, at: P, life: f32, reach: f32) {
        self.since_ripple = 0.0;
        self.ripples.push(Ripple {
            at,
            age: 0.0,
            life,
            reach,
        });
    }

    /// Whether any fish is near the mouse; for tests.
    #[cfg(test)]
    fn nearest(&self, p: P) -> f32 {
        self.koi
            .iter()
            .map(|k| (k.at.0 - p.0).hypot(k.at.1 - p.1))
            .fold(f32::MAX, f32::min)
    }

    pub fn draw(&self, dark: bool) -> Vec<Op> {
        let (w, h) = self.size;
        let unit = w.min(h);
        let t = f64::from(self.time);
        let mut ops = Vec::with_capacity(260);
        ops.push(Op::Sky(if dark {
            vec![(0.0, 0x0C3A3D), (0.5, 0x0A2F36), (1.0, 0x061C26)]
        } else {
            vec![(0.0, 0x6FC0B0), (0.5, 0x4BA5A0), (1.0, 0x2F8390)]
        }));
        // Light that wanders over the bottom.
        for i in 0..9u32 {
            let x =
                chance(i, 80) + 0.16 * swing(t, between(23.0, 41.0, chance(i, 81)), chance(i, 82));
            let y =
                chance(i, 83) + 0.16 * swing(t, between(19.0, 37.0, chance(i, 84)), chance(i, 85));
            let r = unit * between(0.22, 0.46, chance(i, 86));
            ops.push(Op::Glow {
                at: (x * w, y * h),
                radius: (r * 1.3, r),
                paint: paint(
                    if dark { 0x2F8A80 } else { 0xD6F5DC },
                    if dark { 0.34 } else { 0.38 },
                ),
            });
        }
        // Pebbles.
        for i in 0..46u32 {
            let r = unit * between(0.006, 0.020, chance(i, 90));
            ops.push(Op::Oval {
                at: (chance(i, 91) * w, chance(i, 92) * h),
                radius: (r * 1.25, r),
                paint: paint(if dark { 0x03161C } else { 0x1F6B70 }, 0.22),
            });
        }
        for (i, k) in self.koi.iter().enumerate() {
            k.draw(i as u32, dark, &mut ops);
        }
        for r in &self.ripples {
            let part = r.age / r.life;
            for (behind, strength) in [(0.0, 0.42), (0.28, 0.24)] {
                let p = part - behind;
                if p <= 0.0 {
                    continue;
                }
                let radius = r.reach * p.sqrt();
                ops.push(Op::Ring {
                    at: r.at,
                    radius: (radius, radius),
                    width: unit * 0.0022,
                    paint: paint(0xE9FFF6, (1.0 - part) * strength),
                });
            }
        }
        for &(x, y, size, flower) in &[
            (0.055, 0.14, 0.105, false),
            (0.135, 0.055, 0.075, false),
            (0.155, 0.215, 0.060, true),
            (0.935, 0.80, 0.120, false),
            (0.850, 0.93, 0.085, true),
            (0.985, 0.60, 0.070, false),
            (0.075, 0.93, 0.070, false),
            (0.900, 0.08, 0.058, false),
        ] {
            let i = (x * 1000.0) as u32;
            let at = (
                x * w + swing(t, 13.0, chance(i, 1)) * unit * 0.006,
                y * h + swing(t, 17.0, chance(i, 2)) * unit * 0.006,
            );
            let turn = chance(i, 3) * TAU + swing(t, 21.0, chance(i, 4)) * 0.10;
            pad(&mut ops, at, size * unit, turn, dark);
            if flower {
                lotus(
                    &mut ops,
                    (at.0 + size * unit * 0.25, at.1),
                    size * unit * 0.62,
                    turn,
                    dark,
                );
            }
        }
        ops
    }
}

impl Koi {
    fn swim(&mut self, i: u32, dt: f32, time: f32, size: P, food: Option<P>, others: &[P]) {
        let (w, h) = size;
        let t = f64::from(time);
        // A lazy path of its own.
        let mut turn = 0.55 * swing(t, between(7.0, 13.0, chance(i, 10)), chance(i, 11))
            + 0.35 * swing(t, between(17.0, 29.0, chance(i, 12)), chance(i, 13));
        let mut pace = between(0.28, 0.50, chance(i, 14))
            * (1.0 + 0.4 * swing(t, between(5.0, 9.0, chance(i, 15)), chance(i, 16)));
        if let Some(food) = food {
            // Each has its own place around the mouse, so they do not pile up.
            let around = chance(i, 17) * TAU + time * 0.25;
            let off = self.length * between(0.35, 0.95, chance(i, 18));
            let goal = (food.0 + around.cos() * off, food.1 + around.sin() * off);
            let (dx, dy) = (goal.0 - self.at.0, goal.1 - self.at.1);
            let far = dx.hypot(dy) / self.length;
            turn = turn_to(self.heading, dy.atan2(dx)) * 2.6;
            pace = between(0.30, 1.7, (far / 3.0).min(1.0)) * between(0.85, 1.15, chance(i, 19));
        } else {
            let edge = self.length * 0.8;
            let (x, y) = self.at;
            if x < edge || x > w - edge || y < edge || y > h - edge {
                let home = (h * 0.5 - y).atan2(w * 0.5 - x);
                turn = turn_to(self.heading, home) * 1.3;
            }
        }
        for (j, o) in others.iter().enumerate() {
            let (dx, dy) = (self.at.0 - o.0, self.at.1 - o.1);
            let gap = dx.hypot(dy);
            let room = self.length * 0.70;
            if j as u32 != i && gap < room && gap > 0.0 {
                turn += turn_to(self.heading, dy.atan2(dx)) * 1.4 * (1.0 - gap / room);
            }
        }
        let turn = turn.clamp(-2.2, 2.2);
        self.bend += (turn - self.bend) * (dt * 3.0).min(1.0);
        self.heading = (self.heading + self.bend * dt).rem_euclid(TAU);
        self.speed += (pace - self.speed) * (dt * 1.6).min(1.0);
        self.stroke = (self.stroke + dt * between(0.55, 1.5, (self.speed / 1.6).min(1.0))).fract();
        let far = self.speed * self.length * dt;
        self.at.0 += self.heading.cos() * far;
        self.at.1 += self.heading.sin() * far;
    }

    /// A point of the body: `along` 0 at the nose to 1 at the tail's root,
    /// `side` in body lengths to its left or right.
    fn point(&self, along: f32, side: f32) -> P {
        // The body bends into a turn, and a wave runs down it.
        // Behind the body, the tail only follows.
        let bent = |a: f32| (a - 0.3).powi(2);
        let curve = if along <= 1.0 {
            bent(along)
        } else {
            bent(1.0) + (along - 1.0) * 0.7
        } * -self.bend
            * 0.17;
        let wave = 0.055 * along.powf(1.6) * ((self.stroke - along * 0.75) * TAU).sin();
        let (x, y) = (0.42 - along * 0.78, side + wave + curve);
        let (s, c) = self.heading.sin_cos();
        (
            self.at.0 + (x * c - y * s) * self.length,
            self.at.1 + (x * s + y * c) * self.length,
        )
    }

    /// Half the body's width.
    fn girth(along: f32) -> f32 {
        const WIDTHS: [f32; 7] = [0.030, 0.082, 0.104, 0.100, 0.078, 0.048, 0.024];
        let at = along.clamp(0.0, 1.0) * 6.0;
        let i = (at as usize).min(5);
        between(WIDTHS[i], WIDTHS[i + 1], at - i as f32)
    }

    /// The outline of the body between two places along it.
    fn part(&self, from: f32, to: f32, wide: f32, shift: P, paint: Paint) -> Op {
        // A patch is short: fewer points give the same shape.
        let n: usize = if wide < 1.0 { 4 } else { 7 };
        let along = |i: usize| between(from, to, i as f32 / (n - 1) as f32);
        // Rounded off at the ends of a patch.
        let round = |i: usize| {
            if wide < 1.0 && (i == 0 || i == n - 1) {
                0.45
            } else {
                1.0
            }
        };
        let side = |i: usize, sign: f32| {
            let p = self.point(along(i), sign * Self::girth(along(i)) * wide * round(i));
            (p.0 + shift.0, p.1 + shift.1)
        };
        let points: Vec<P> = (0..n)
            .map(|i| side(i, 1.0))
            .chain((0..n).rev().map(|i| side(i, -1.0)))
            .collect();
        smooth(&points, paint)
    }

    fn draw(&self, i: u32, dark: bool, ops: &mut Vec<Op>) {
        // Body, patches, and a second patch colour.
        const COATS: [(u32, u32, u32); 5] = [
            (0xFBF3E8, 0xE8552B, 0x2B2A33),
            (0xF08A2C, 0xF9D9A8, 0xE2571E),
            (0xFBF3E8, 0xE23D2B, 0xE23D2B),
            (0x33343F, 0xF2EADC, 0xE8712B),
            (0xF7C948, 0xFFF0C2, 0xF0A020),
        ];
        let (body, patch, second) = COATS[i as usize % COATS.len()];
        let deep = if dark {
            mix(body, 0x0A2F36, 0.16)
        } else {
            body
        };
        let l = self.length;
        ops.push(self.part(0.0, 1.0, 1.0, (l * 0.07, l * 0.11), paint(0x021216, 0.26)));
        // Side fins paddle.
        let paddle = 0.5 + 0.5 * (self.stroke * TAU).sin();
        for sign in [-1.0f32, 1.0] {
            let out = between(0.17, 0.215, paddle);
            let fin = [
                self.point(0.27, sign * 0.085),
                self.point(0.36, sign * out),
                self.point(0.48, sign * (out + 0.012)),
                self.point(0.41, sign * 0.085),
            ];
            ops.push(smooth(&fin, paint(deep, 0.60)));
        }
        let flick = 0.10 * ((self.stroke - 0.95) * TAU).sin();
        let tail = [
            self.point(0.94, 0.0),
            self.point(1.12, 0.055 + flick * 0.5),
            self.point(1.37, 0.115 + flick),
            self.point(1.22, flick * 0.8),
            self.point(1.33, -0.105 + flick),
            self.point(1.11, -0.055 + flick * 0.5),
        ];
        ops.push(smooth(&tail, paint(deep, 0.66)));
        ops.push(self.part(0.0, 1.0, 1.0, (0.0, 0.0), paint(deep, 1.0)));
        let a = between(0.02, 0.10, chance(i, 40));
        ops.push(self.part(a, a + 0.20, 0.80, (0.0, 0.0), paint(patch, 0.95)));
        let b = between(0.36, 0.46, chance(i, 41));
        ops.push(self.part(b, b + 0.24, 0.86, (0.0, 0.0), paint(patch, 0.95)));
        let c = between(0.68, 0.74, chance(i, 42));
        ops.push(self.part(c, c + 0.12, 0.80, (0.0, 0.0), paint(second, 0.92)));
        // Light on its back.
        ops.push(Op::Line {
            from: self.point(0.18, -0.03),
            to: self.point(0.52, -0.028),
            width: l * 0.012,
            paint: paint(0xFFFFFF, 0.30),
        });
        for sign in [-1.0f32, 1.0] {
            ops.push(Op::Oval {
                at: self.point(0.085, sign * 0.056),
                radius: (l * 0.012, l * 0.012),
                paint: paint(0x15151C, 0.95),
            });
        }
    }
}

/// A round leaf with a notch.
fn pad(ops: &mut Vec<Op>, at: P, r: f32, turn: f32, dark: bool) {
    let (leaf, edge) = if dark {
        (0x1E6B4A, 0x2F8C5C)
    } else {
        (0x4FA35A, 0x7CC46B)
    };
    let leaf_of = |r: f32, by: P, paint: Paint| {
        const N: usize = 8;
        let (from, to) = (turn + 0.20, turn + TAU - 0.20);
        let step = (to - from) / N as f32;
        // How far the control points of a round arc reach.
        let reach = 4.0 / 3.0 * (step / 4.0).tan() * r;
        let middle = (at.0 + by.0, at.1 + by.1);
        let on = |a: f32| (middle.0 + a.cos() * r, middle.1 + a.sin() * r);
        let mut curves = vec![[middle, on(from), on(from)]];
        for i in 0..N {
            let (a, b) = (from + step * i as f32, from + step * (i + 1) as f32);
            let (p, q) = (on(a), on(b));
            curves.push([
                (p.0 - a.sin() * reach, p.1 + a.cos() * reach),
                (q.0 + b.sin() * reach, q.1 - b.cos() * reach),
                q,
            ]);
        }
        curves.push([on(to), middle, middle]);
        Op::Path {
            start: middle,
            curves,
            paint,
        }
    };
    ops.push(leaf_of(r, (r * 0.09, r * 0.13), paint(0x021216, 0.28)));
    ops.push(leaf_of(r, (0.0, 0.0), paint(edge, 1.0)));
    ops.push(leaf_of(r * 0.95, (0.0, 0.0), paint(leaf, 1.0)));
    for i in 0..9 {
        let a = turn + between(0.45, TAU - 0.45, i as f32 / 8.0);
        ops.push(Op::Line {
            from: at,
            to: (at.0 + a.cos() * r * 0.84, at.1 + a.sin() * r * 0.84),
            width: r * 0.014,
            paint: paint(edge, 0.75),
        });
    }
}

fn lotus(ops: &mut Vec<Op>, at: P, r: f32, turn: f32, dark: bool) {
    // From the middle to the tip along one side, and back along the other.
    const PETAL: [P; 6] = [
        (0.10, 0.0),
        (0.44, 0.29),
        (0.82, 0.22),
        (1.0, 0.0),
        (0.82, -0.22),
        (0.44, -0.29),
    ];
    let (outer, inner) = if dark {
        (0xD98BB0, 0xF6C6DA)
    } else {
        (0xF29BBE, 0xFFDCE9)
    };
    for (count, size, colour, start) in [
        (8, 1.0, outer, 0.0),
        (7, 0.70, inner, 0.4),
        (5, 0.42, 0xFFF1F6, 0.1),
    ] {
        for i in 0..count {
            let a = turn + start + TAU * i as f32 / count as f32;
            let p = placed(&PETAL, at, r * size, a);
            ops.push(Op::Path {
                start: p[0],
                curves: vec![[p[1], p[2], p[3]], [p[4], p[5], p[0]]],
                paint: paint(colour, 0.95),
            });
        }
    }
    ops.push(Op::Oval {
        at,
        radius: (r * 0.15, r * 0.15),
        paint: paint(0xF7C948, 1.0),
    });
}

#[cfg(test)]
mod tests {
    use super::*;

    fn run(pond: &mut Pond, seconds: f32, mouse: impl Fn(f32) -> Option<P>) {
        let steps = (seconds * 30.0) as u32;
        for i in 0..steps {
            pond.step(1.0 / 30.0, mouse(i as f32 / 30.0));
        }
    }

    #[test]
    fn the_koi_stay_in_the_pond() {
        for size in [(1920, 1080), (1080, 1920), (3440, 1440)] {
            let mut pond = Pond::new(size);
            for _ in 0..60 {
                run(&mut pond, 5.0, |_| None);
                for k in &pond.koi {
                    let out = k.length;
                    assert!(k.at.0 > -out && k.at.0 < size.0 as f32 + out, "{:?}", k.at);
                    assert!(k.at.1 > -out && k.at.1 < size.1 as f32 + out, "{:?}", k.at);
                }
            }
        }
    }

    #[test]
    fn they_come_to_the_mouse_and_leave_again() {
        let mut pond = Pond::new((1920, 1080));
        let corner = |t: f32| Some((1700.0 + (t * 3.0).sin() * 40.0, 900.0));
        run(&mut pond, 20.0, corner);
        let near = pond
            .koi
            .iter()
            .filter(|k| (k.at.0 - 1700.0).hypot(k.at.1 - 900.0) < 420.0)
            .count();
        assert!(near >= 7, "{near} came");
        assert!(pond.nearest((1700.0, 900.0)) < 250.0);
        run(&mut pond, 40.0, |_| Some((1700.0, 900.0)));
        let near = pond
            .koi
            .iter()
            .filter(|k| (k.at.0 - 1700.0).hypot(k.at.1 - 900.0) < 420.0)
            .count();
        assert!(near <= 5, "{near} stayed");
    }

    #[test]
    fn a_moving_mouse_makes_ripples_and_they_fade() {
        let mut pond = Pond::new((1920, 1080));
        run(&mut pond, 2.0, |t| Some((400.0 + t * 200.0, 500.0)));
        assert!(pond.ripples.len() >= 5);
        run(&mut pond, 10.0, |_| Some((800.0, 500.0)));
        assert!(pond.ripples.len() <= 3);
    }

    #[test]
    fn a_long_pause_does_not_throw_them_about() {
        let mut pond = Pond::new((1920, 1080));
        let before: Vec<P> = pond.koi.iter().map(|k| k.at).collect();
        pond.step(3600.0, None);
        for (k, b) in pond.koi.iter().zip(before) {
            assert!((k.at.0 - b.0).hypot(k.at.1 - b.1) < k.length);
        }
    }
}
