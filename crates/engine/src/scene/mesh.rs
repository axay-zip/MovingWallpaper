//! Turns the operations of a scene into one list of triangles, so a graphics
//! card draws a whole picture at once. Round shapes are single quads whose
//! edges the card works out for each pixel; only free outlines are cut into
//! triangles here.

use super::art::{Op, P, Paint};
use crate::pause::Area;

/// What the card draws between the corners of a triangle.
pub mod shape {
    /// `local.x` says how much of the pixel is covered.
    pub const FLAT: f32 = 0.0;
    /// Strongest in the middle; `local` is 1 long at its edge.
    pub const GLOW: f32 = 1.0;
    /// `local` is in pixels from the middle, `reach` its two radii. With
    /// `extra` above 0 only a rim that wide.
    pub const OVAL: f32 = 2.0;
    /// `local` is in pixels from the middle, `reach` half its size, `extra`
    /// the radius of its corners. Lines are of this kind too.
    pub const PANEL: f32 = 3.0;
    /// The clock or calendar, from a texture; `local` is in its pixels.
    pub const PICTURE: f32 = 4.0;
}

/// One corner. The layout is what the graphics card reads.
#[repr(C)]
#[derive(Debug, Clone, Copy, PartialEq, Default)]
pub struct Vertex {
    pub at: [f32; 2],
    pub local: [f32; 2],
    pub reach: [f32; 2],
    pub extra: f32,
    pub shape: f32,
    /// Red, green, blue and how solid, from 0 to `u16::MAX` each.
    pub colour: [u16; 4],
}

/// Triangles over a picture. Kept from frame to frame for its memory.
#[derive(Debug, Default)]
pub struct Mesh {
    pub vertices: Vec<Vertex>,
    /// Three for each triangle.
    pub indices: Vec<u32>,
    outline: Vec<P>,
    around: Vec<P>,
    left: Vec<u32>,
    /// Corners that point inwards: only they can be in the way of a cut.
    inward: Vec<u32>,
    /// The corners from left to right, and whether each is on the way there.
    order: Vec<(u32, bool)>,
}

/// How far a curve may be from its straight pieces, in pixels.
const FLATNESS: f32 = 0.3;
const MOST_PIECES: f32 = 24.0;
/// A sharp corner reaches no further out than this, in pixels.
const LONGEST_CORNER: f32 = 2.0;

fn colour(p: Paint) -> [u16; 4] {
    // 257 turns 255 into the largest number.
    let part = |shift: u32| ((p.rgb >> shift) & 0xff) as u16 * 257;
    let solid = (p.alpha.clamp(0.0, 1.0) * f32::from(u16::MAX)).round() as u16;
    [part(16), part(8), part(0), solid]
}

fn sub(a: P, b: P) -> P {
    (a.0 - b.0, a.1 - b.1)
}

fn cross(a: P, b: P) -> f32 {
    a.0 * b.1 - a.1 * b.0
}

fn length(a: P) -> f32 {
    a.0.hypot(a.1)
}

/// Anything thinner than a pixel is drawn a pixel wide but fainter.
fn at_least(size: f32, least: f32) -> (f32, f32) {
    let size = size.max(0.0);
    if size < least {
        (least, size / least)
    } else {
        (size, 1.0)
    }
}

impl Mesh {
    /// The picture in triangles. Text is left out: each system writes its own.
    pub fn build(&mut self, size: (u32, u32), ops: &[Op]) {
        self.vertices.clear();
        self.indices.clear();
        let size = (size.0 as f32, size.1 as f32);
        for op in ops {
            self.add(size, op);
        }
    }

    /// Shows a texture of the same size as `area` there, over everything so far.
    pub fn add_picture(&mut self, area: Area) {
        let half = (
            (area.right - area.left) as f32 / 2.0,
            (area.bottom - area.top) as f32 / 2.0,
        );
        let middle = (area.left as f32 + half.0, area.top as f32 + half.1);
        let like = Vertex {
            shape: shape::PICTURE,
            ..Vertex::default()
        };
        let first = self.vertices.len();
        self.quad(middle, (half.0, 0.0), (0.0, half.1), half, like);
        for corner in &mut self.vertices[first..] {
            corner.local[0] += half.0;
            corner.local[1] += half.1;
        }
    }

    fn add(&mut self, (w, h): P, op: &Op) {
        match op {
            Op::Sky(stops) => self.sky((w, h), stops),
            Op::Glow { at, radius, paint } => {
                let round = Vertex {
                    shape: shape::GLOW,
                    colour: colour(*paint),
                    ..Vertex::default()
                };
                self.quad(*at, (radius.0, 0.0), (0.0, radius.1), (1.0, 1.0), round);
            }
            Op::Oval { at, radius, paint } => self.oval(*at, *radius, 0.0, *paint),
            Op::Ring {
                at,
                radius,
                width,
                paint,
            } => {
                let (width, faint) = at_least(*width, 1.0);
                let paint = Paint {
                    alpha: paint.alpha * faint,
                    ..*paint
                };
                self.oval(*at, *radius, width, paint);
            }
            Op::Line {
                from,
                to,
                width,
                paint,
            } => {
                let (width, faint) = at_least(*width, 1.0);
                let along = sub(*to, *from);
                let long = length(along);
                let dir = if long > 1e-3 {
                    (along.0 / long, along.1 / long)
                } else {
                    (1.0, 0.0)
                };
                let middle = ((from.0 + to.0) / 2.0, (from.1 + to.1) / 2.0);
                let paint = Paint {
                    alpha: paint.alpha * faint,
                    ..*paint
                };
                self.panel(
                    middle,
                    dir,
                    ((long + width) / 2.0, width / 2.0),
                    width / 2.0,
                    paint,
                );
            }
            Op::Panel {
                area,
                corner,
                paint,
            } => {
                let (l, t) = (area.left as f32, area.top as f32);
                let (r, b) = (area.right as f32, area.bottom as f32);
                let half = ((r - l) / 2.0, (b - t) / 2.0);
                let corner = corner.min(half.0).min(half.1).max(0.0);
                self.panel((l + half.0, t + half.1), (1.0, 0.0), half, corner, *paint);
            }
            Op::Path {
                start,
                curves,
                paint,
            } => {
                self.flatten(*start, curves);
                self.fill(colour(*paint));
            }
            Op::Text { .. } => {}
        }
    }

    /// Four corners around `at`, `x` and `y` from the middle to the sides.
    fn quad(&mut self, at: P, x: P, y: P, local: P, like: Vertex) {
        let base = self.vertices.len() as u32;
        for (i, j) in [(-1.0, -1.0), (1.0, -1.0), (1.0, 1.0), (-1.0, 1.0)] {
            self.vertices.push(Vertex {
                at: [at.0 + x.0 * i + y.0 * j, at.1 + x.1 * i + y.1 * j],
                local: [local.0 * i, local.1 * j],
                ..like
            });
        }
        self.indices
            .extend([0, 1, 2, 0, 2, 3].map(|i: u32| base + i));
    }

    fn sky(&mut self, (w, h): P, stops: &[(f32, u32)]) {
        let (Some(first), Some(last)) = (stops.first(), stops.last()) else {
            return;
        };
        let base = self.vertices.len() as u32;
        let ends = [(0.0, first.1)]
            .into_iter()
            .chain(stops.iter().copied())
            .chain([(1.0, last.1)]);
        let mut rows = 0;
        for (position, rgb) in ends {
            for x in [0.0, w] {
                self.vertices.push(Vertex {
                    at: [x, position * h],
                    local: [1.0, 0.0],
                    shape: shape::FLAT,
                    colour: colour(Paint { rgb, alpha: 1.0 }),
                    ..Vertex::default()
                });
            }
            rows += 1;
        }
        for row in 0..rows - 1 {
            let a = base + row * 2;
            self.indices.extend([a, a + 1, a + 3, a, a + 3, a + 2]);
        }
    }

    fn oval(&mut self, at: P, radius: P, rim: f32, paint: Paint) {
        let (rx, faint_x) = at_least(radius.0, 0.5);
        let (ry, faint_y) = at_least(radius.1, 0.5);
        let paint = Paint {
            alpha: paint.alpha * faint_x * faint_y,
            ..paint
        };
        // Room for the rim and for a soft edge.
        let more = rim / 2.0 + 1.0;
        let (w, h) = (rx + more, ry + more);
        let like = Vertex {
            shape: shape::OVAL,
            reach: [rx, ry],
            extra: rim,
            colour: colour(paint),
            ..Vertex::default()
        };
        self.quad(at, (w, 0.0), (0.0, h), (w, h), like);
    }

    fn panel(&mut self, at: P, dir: P, half: P, corner: f32, paint: Paint) {
        let (w, h) = (half.0 + 1.0, half.1 + 1.0);
        let like = Vertex {
            shape: shape::PANEL,
            reach: [half.0, half.1],
            extra: corner,
            colour: colour(paint),
            ..Vertex::default()
        };
        let (x, y) = ((dir.0 * w, dir.1 * w), (-dir.1 * h, dir.0 * h));
        self.quad(at, x, y, (w, h), like);
    }

    /// The outline in straight pieces, in `self.outline`.
    fn flatten(&mut self, start: P, curves: &[[P; 3]]) {
        self.outline.clear();
        self.outline.push(start);
        let mut a = start;
        for [b, c, d] in curves {
            // The furthest the curve can be from a straight, even walk.
            let off = |p: P, q: P, r: P| length((p.0 - 2.0 * q.0 + r.0, p.1 - 2.0 * q.1 + r.1));
            let straight = {
                let line = sub(*d, a);
                let long = length(line).max(1e-3);
                let side = |p: P| (cross(line, sub(p, a)) / long).abs();
                side(*b).max(side(*c)) < 0.05
            };
            let pieces = if straight {
                1.0
            } else {
                let most = off(a, *b, *c).max(off(*b, *c, *d));
                (0.75 * most / FLATNESS)
                    .sqrt()
                    .ceil()
                    .clamp(1.0, MOST_PIECES)
            };
            for i in 1..=pieces as u32 {
                let t = i as f32 / pieces;
                let u = 1.0 - t;
                let (k0, k1, k2, k3) = (u * u * u, 3.0 * u * u * t, 3.0 * u * t * t, t * t * t);
                let point = (
                    a.0 * k0 + b.0 * k1 + c.0 * k2 + d.0 * k3,
                    a.1 * k0 + b.1 * k1 + c.1 * k2 + d.1 * k3,
                );
                let last = self.outline[self.outline.len() - 1];
                if length(sub(point, last)) > 0.02 {
                    self.outline.push(point);
                }
            }
            a = *d;
        }
        while self.outline.len() > 1
            && length(sub(self.outline[0], self.outline[self.outline.len() - 1])) <= 0.02
        {
            self.outline.pop();
        }
    }

    /// Fills `self.outline`, with a soft edge one pixel wide around it. The
    /// inside stays on the outline itself: pulled inwards, the two sides of a
    /// sharp tip would cross and show as a line in a see-through shape.
    fn fill(&mut self, colour: [u16; 4]) {
        let n = self.outline.len();
        if n < 3 || self.outline.iter().any(|p| !(p.0 + p.1).is_finite()) {
            return;
        }
        let area: f32 = (0..n)
            .map(|i| cross(self.outline[i], self.outline[(i + 1) % n]))
            .sum();
        if area < 0.0 {
            self.outline.reverse();
        }
        // One pixel outwards at each corner.
        let normal = |a: P, b: P| {
            let d = sub(b, a);
            let long = length(d).max(1e-6);
            (d.1 / long, -d.0 / long)
        };
        self.around.clear();
        let mut after = normal(self.outline[n - 1], self.outline[0]);
        for i in 0..n {
            let before = after;
            after = normal(
                self.outline[i],
                self.outline[if i + 1 < n { i + 1 } else { 0 }],
            );
            let sum = (before.0 + after.0, before.1 + after.1);
            // The sharper the corner, the shorter `sum` and the further out.
            let squared = (sum.0 * sum.0 + sum.1 * sum.1).max(1e-4);
            let mut out = (sum.0 * 2.0 / squared, sum.1 * 2.0 / squared);
            if squared * LONGEST_CORNER * LONGEST_CORNER < 4.0 {
                let shorter = squared.sqrt() * LONGEST_CORNER / 2.0;
                out = (out.0 * shorter, out.1 * shorter);
            }
            self.around.push(out);
        }
        let base = self.vertices.len() as u32;
        for (p, out) in self.outline.iter().zip(&self.around) {
            for (side, cover) in [(0.0, 1.0), (1.0, 0.0)] {
                self.vertices.push(Vertex {
                    at: [p.0 + out.0 * side, p.1 + out.1 * side],
                    local: [cover, 0.0],
                    shape: shape::FLAT,
                    colour,
                    ..Vertex::default()
                });
            }
        }
        for i in 0..n as u32 {
            let (a, b) = (base + i * 2, base + (i + 1) % n as u32 * 2);
            self.indices.extend([a, a + 1, b + 1, a, b + 1, b]);
        }
        if !self.sweep(base) {
            self.cut(base);
        }
    }

    /// Cuts an outline that runs once to the right and once back, such as
    /// waves or hills, in one go. False if it is of another kind.
    fn sweep(&mut self, base: u32) -> bool {
        let points = &self.outline;
        let n = points.len();
        let by_x = |a: &usize, b: &usize| points[*a].0.total_cmp(&points[*b].0);
        let (Some(first), Some(last)) = ((0..n).min_by(by_x), (0..n).max_by(by_x)) else {
            return false;
        };
        let there = (last + n - first) % n;
        let x = |i: usize| points[(first + i) % n].0;
        if (0..there).any(|i| x(i) > x(i + 1)) || (there..n).any(|i| x(i) < x(i + 1)) {
            return false;
        }
        // Both ways as one row from left to right.
        self.order.clear();
        let (mut i, mut j) = (0, n - 1);
        while self.order.len() < n {
            let forward = i <= there && (j <= there || x(i) <= x(j));
            let k = if forward { i } else { j };
            self.order.push((((first + k) % n) as u32, forward));
            if forward {
                i += 1;
            } else {
                j -= 1;
            }
        }
        let mut triangle = |a: u32, b: u32, c: u32| {
            self.indices.extend([a, b, c].map(|k| base + k * 2));
        };
        // Corners that still wait for a triangle.
        self.left.clear();
        self.left.extend([self.order[0].0, self.order[1].0]);
        for k in 2..n {
            let (here, forward) = self.order[k];
            let (before, side) = self.order[k - 1];
            if forward != side || k == n - 1 {
                for pair in self.left.windows(2) {
                    triangle(pair[0], pair[1], here);
                }
                self.left.clear();
                self.left.extend([before, here]);
                continue;
            }
            while let [.., a, b] = self.left[..] {
                let (pa, pb) = (points[a as usize], points[b as usize]);
                let turn = cross(sub(pb, pa), sub(points[here as usize], pb));
                if (turn > 0.0) != forward {
                    break;
                }
                triangle(a, b, here);
                self.left.pop();
            }
            self.left.push(here);
        }
        true
    }

    /// Cuts the inside into triangles, one corner after another.
    fn cut(&mut self, base: u32) {
        let points = &self.outline;
        let turn = |a: u32, b: u32, c: u32| {
            let (a, b, c) = (points[a as usize], points[b as usize], points[c as usize]);
            cross(sub(b, a), sub(c, b))
        };
        let n = points.len() as u32;
        self.left.clear();
        self.left.extend(0..n);
        self.inward.clear();
        self.inward
            .extend((0..n).filter(|i| turn((i + n - 1) % n, *i, (i + 1) % n) < 0.0));
        // Without any, all triangles can start at one corner.
        if self.inward.is_empty() {
            self.indices
                .extend((1..n - 1).flat_map(|i| [0, i, i + 1].map(|k| base + k * 2)));
            return;
        }
        let mut i = 0;
        // Corners looked at since the last one that could go.
        let mut looked = 0;
        while self.left.len() > 3 {
            let n = self.left.len();
            i %= n;
            let (ia, ib, ic) = (
                self.left[(i + n - 1) % n],
                self.left[i],
                self.left[(i + 1) % n],
            );
            let bend = turn(ia, ib, ic);
            let free = bend >= 0.0
                && !self.inward.iter().any(|&k| {
                    k != ia
                        && k != ib
                        && k != ic
                        && turn(ia, ib, k) > 0.0
                        && turn(ib, ic, k) > 0.0
                        && turn(ic, ia, k) > 0.0
                });
            // An outline that crosses itself has no clean cut; any will do.
            if free || looked >= n {
                if bend != 0.0 {
                    self.indices.extend([ia, ib, ic].map(|k| base + k * 2));
                }
                self.left.remove(i);
                looked = 0;
                // Its neighbours may point outwards now.
                let n = n - 1;
                let around = |k: usize| self.left[(k + n) % n];
                let (before, after) = (i + n - 1, i);
                let done = |k: usize| turn(around(k + n - 1), around(k), around(k + 1)) >= 0.0;
                let (a, c) = (done(before), done(after));
                self.inward
                    .retain(|&k| k != ib && !(k == ia && a) && !(k == ic && c));
                // Going on one further makes fewer long thin triangles.
                i += 1;
            } else {
                looked += 1;
                i += 1;
            }
        }
        self.indices.extend(self.left.iter().map(|k| base + k * 2));
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::scene::art::{placed, smooth, straight};
    use crate::scene::clock::LocalTime;
    use crate::scene::{Moment, Scene, Stage};

    const RED: Paint = Paint {
        rgb: 0xFF0000,
        alpha: 1.0,
    };

    fn mesh(ops: &[Op]) -> Mesh {
        let mut m = Mesh::default();
        m.build((200, 100), ops);
        m
    }

    /// The area of the triangles that are fully covered.
    fn solid(m: &Mesh) -> f32 {
        m.indices
            .chunks(3)
            .map(|t| [0, 1, 2].map(|i| m.vertices[t[i] as usize]))
            .filter(|t| t.iter().all(|v| v.local[0] == 1.0))
            .map(|t| {
                let [a, b, c] = t.map(|v| (v.at[0], v.at[1]));
                cross(sub(b, a), sub(c, a)).abs() / 2.0
            })
            .sum()
    }

    #[test]
    fn a_square_is_covered_once() {
        for points in [
            [(10.0, 10.0), (50.0, 10.0), (50.0, 50.0), (10.0, 50.0)],
            // The other way round.
            [(10.0, 50.0), (50.0, 50.0), (50.0, 10.0), (10.0, 10.0)],
        ] {
            let m = mesh(&[straight(&points, RED)]);
            assert!((solid(&m) - 1600.0).abs() < 0.5, "{}", solid(&m));
        }
    }

    #[test]
    fn a_shape_with_a_notch_keeps_its_notch() {
        let points = [
            (0.0, 0.0),
            (80.0, 0.0),
            (80.0, 80.0),
            (40.0, 20.0),
            (0.0, 80.0),
        ];
        let m = mesh(&[straight(&points, RED)]);
        // 6400 less the triangle cut out of it.
        assert!((solid(&m) - 4000.0).abs() < 0.5, "{}", solid(&m));
    }

    /// The area inside the outline itself, to compare with.
    fn exact(m: &Mesh) -> f32 {
        let p = &m.outline;
        let around = (0..p.len()).map(|i| cross(p[i], p[(i + 1) % p.len()]));
        around.sum::<f32>().abs() / 2.0
    }

    #[test]
    fn waves_and_their_mirror_images_are_covered_once() {
        for flip in [1.0, -1.0] {
            let mut points: Vec<P> = (0..40)
                .map(|i| {
                    let x = i as f32 * 5.0;
                    (x, 50.0 + flip * (x * 0.13).sin() * 12.0)
                })
                .collect();
            points.extend([(195.0, 50.0 + flip * 45.0), (0.0, 50.0 + flip * 45.0)]);
            for turned in [false, true] {
                // On its side it cannot be swept and is cut the other way.
                if turned {
                    points.iter_mut().for_each(|p| *p = (p.1, p.0));
                }
                let m = mesh(&[straight(&points, RED)]);
                let (all, got) = (exact(&m), solid(&m));
                assert!((got - all).abs() < 0.5, "{got} of {all}");
            }
        }
    }

    #[test]
    fn a_bent_shape_is_covered_once() {
        // A thick C, as a fish that turns sharply.
        let arc = |r: f32, back: bool| {
            (0..=20).map(move |i| {
                let i = if back { 20 - i } else { i };
                let a = 0.6 + i as f32 * 0.25;
                (100.0 + a.cos() * r, 50.0 + a.sin() * r)
            })
        };
        let points: Vec<P> = arc(40.0, false).chain(arc(25.0, true)).collect();
        let m = mesh(&[straight(&points, RED)]);
        let (all, got) = (exact(&m), solid(&m));
        assert!((got - all).abs() < 0.5, "{got} of {all}");
    }

    #[test]
    fn a_shape_with_sharp_tips_is_covered_once() {
        // The tail of a koi: long tips thinner than a pixel, and a notch.
        let tail = [
            (10.0, 50.0),
            (70.0, 38.0),
            (150.0, 20.0),
            (100.0, 49.0),
            (148.0, 82.0),
            (68.0, 61.0),
        ];
        for turn in 0..24 {
            let turn = turn as f32 * 0.26;
            let m = mesh(&[smooth(&placed(&tail, (0.0, 0.0), 1.0, turn), RED)]);
            let (all, got) = (exact(&m), solid(&m));
            assert!((got - all).abs() < all * 0.002, "{got} of {all}");
        }
    }

    #[test]
    fn a_round_outline_is_close_to_round() {
        let points: Vec<P> = (0..12)
            .map(|i| {
                let a = i as f32 / 12.0 * std::f32::consts::TAU;
                (50.0 + a.cos() * 40.0, 50.0 + a.sin() * 40.0)
            })
            .collect();
        let m = mesh(&[smooth(&points, RED)]);
        let exact = std::f32::consts::PI * 40.0 * 40.0;
        assert!((solid(&m) - exact).abs() < exact * 0.01, "{}", solid(&m));
    }

    #[test]
    fn odd_outlines_end() {
        let crossing = [(0.0, 0.0), (50.0, 50.0), (50.0, 0.0), (0.0, 50.0)];
        let flat = [(0.0, 0.0), (10.0, 0.0), (20.0, 0.0), (5.0, 0.0)];
        let one = [(3.0, 3.0); 6];
        let none = [(f32::NAN, 0.0), (1.0, 1.0), (2.0, 0.0)];
        for points in [&crossing[..], &flat, &one, &none] {
            let m = mesh(&[straight(points, RED), smooth(points, RED)]);
            assert!(
                m.vertices
                    .iter()
                    .all(|v| v.at.iter().all(|c| c.is_finite()))
            );
        }
    }

    #[test]
    fn thin_things_are_fainter_not_gone() {
        let m = mesh(&[Op::Line {
            from: (0.0, 0.0),
            to: (10.0, 0.0),
            width: 0.25,
            paint: RED,
        }]);
        assert_eq!(m.vertices[0].reach[1], 0.5);
        assert_eq!(m.vertices[0].colour[3], u16::MAX / 4 + 1);
    }

    #[test]
    fn a_corner_is_what_the_shaders_read() {
        // Four pairs of numbers and four halves; both shaders count on it.
        assert_eq!(size_of::<Vertex>(), 40);
        assert_eq!(std::mem::offset_of!(Vertex, extra), 24);
        assert_eq!(std::mem::offset_of!(Vertex, colour), 32);
    }

    #[test]
    fn a_picture_is_shown_pixel_for_pixel() {
        let mut m = Mesh::default();
        m.add_picture(Area {
            left: 10,
            top: 20,
            right: 41,
            bottom: 60,
        });
        let ends = [m.vertices[0], m.vertices[2]].map(|v| (v.at, v.local));
        assert_eq!(ends[0], ([10.0, 20.0], [0.0, 0.0]));
        assert_eq!(ends[1], ([41.0, 60.0], [31.0, 40.0]));
    }

    #[test]
    fn a_sky_reaches_both_ends() {
        let m = mesh(&[Op::Sky(vec![(0.2, 0x112233), (0.8, 0x445566)])]);
        let ys: Vec<f32> = m.vertices.iter().map(|v| v.at[1]).collect();
        assert_eq!((ys[0], ys[ys.len() - 1]), (0.0, 100.0));
        assert!(m.vertices.iter().any(|v| v.at[0] == 200.0));
    }

    #[test]
    fn every_scene_fits_the_index_and_stays_small() {
        let now = LocalTime {
            year: 2026,
            month: 12,
            day: 22,
            ..LocalTime::default()
        };
        for scene in Scene::all() {
            for size in [(1920, 1080), (3840, 2160), (1080, 1920)] {
                let mut stage = Stage::default();
                let mut m = Mesh::default();
                for i in 0..30 {
                    let t = f64::from(i) * 2.0;
                    let moment = Moment {
                        size,
                        dark: true,
                        t,
                        now: &now,
                        mouse: Some((400.0, 300.0)),
                    };
                    m.build(size, &stage.draw(&scene, &moment));
                    let n = m.vertices.len();
                    assert!(n > 100 && n < 30_000, "{scene:?}: {n}");
                    assert_eq!(m.indices.len() % 3, 0);
                    assert!(m.indices.iter().all(|i| (*i as usize) < n));
                }
            }
        }
    }
}
