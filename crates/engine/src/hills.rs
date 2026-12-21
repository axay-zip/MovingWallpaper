//! The default wallpapers: drifting layered hills under a dusk sky.
//!
//! Every moving part repeats a whole number of times over the loop, so the
//! last frame leads into the first without a seam. Each screen shape has a
//! composition of its own rather than a crop of one picture.

use std::f64::consts::TAU;

pub const FPS: u32 = 30;
/// 12 seconds.
pub const FRAMES: u32 = 12 * FPS;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Shape {
    /// 16:9
    Wide,
    /// 21:9
    Ultra,
    /// 9:16
    Tall,
}

impl Shape {
    pub const ALL: [Shape; 3] = [Shape::Wide, Shape::Ultra, Shape::Tall];

    pub fn size(self) -> (u32, u32) {
        match self {
            Shape::Wide => (2560, 1440),
            Shape::Ultra => (3440, 1440),
            Shape::Tall => (1440, 2560),
        }
    }

    fn tag(self) -> &'static str {
        match self {
            Shape::Wide => "16x9",
            Shape::Ultra => "21x9",
            Shape::Tall => "9x16",
        }
    }
}

/// Dawn for Windows' light mode, dusk for its dark mode.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Time {
    Dawn,
    Dusk,
}

impl Time {
    pub const ALL: [Time; 2] = [Time::Dawn, Time::Dusk];

    fn tag(self) -> &'static str {
        match self {
            Time::Dawn => "dawn",
            Time::Dusk => "dusk",
        }
    }
}

/// The name the app looks for beside it, in `defaults\`.
pub fn file_name(shape: Shape, time: Time) -> String {
    format!("default-{}-{}.mp4", shape.tag(), time.tag())
}

/// One range of hills.
#[derive(Debug, Clone, PartialEq)]
pub struct Layer {
    /// Where its highest point can reach, as a share of the height from the top.
    pub top: f64,
    /// How far its hills rise and fall, as a share of the height.
    pub span: f64,
    /// Hills across the picture; its drift moves one of them per loop.
    pub hills: u32,
    /// Hills it drifts by in one loop: a whole number, so the loop joins.
    pub drift: i32,
    /// A shape of its own, so the ranges do not look alike.
    pub seed: f64,
    pub colour: [f64; 3],
}

#[derive(Debug, Clone, PartialEq)]
pub struct Composition {
    /// Centre of the sun, as shares of the width and height.
    pub sun: (f64, f64),
    /// As a share of the shorter side.
    pub sun_radius: f64,
    pub sky: [[f64; 3]; 3],
    /// The sun's disc and its glow.
    pub sun_colours: [[f64; 3]; 2],
    /// Furthest first.
    pub layers: Vec<Layer>,
}

const fn rgb(hex: u32) -> [f64; 3] {
    [
        ((hex >> 16) & 0xff) as f64 / 255.0,
        ((hex >> 8) & 0xff) as f64 / 255.0,
        (hex & 0xff) as f64 / 255.0,
    ]
}

/// The colours of each time: the hills from far to near, the sky from the
/// top down, and the sun's disc and glow.
struct Palette {
    hills: [[f64; 3]; 5],
    sky: [[f64; 3]; 3],
    sun: [[f64; 3]; 2],
}

const DUSK: Palette = Palette {
    hills: [
        rgb(0x9a87b0),
        rgb(0x77668f),
        rgb(0x574a72),
        rgb(0x3b3257),
        rgb(0x241e3a),
    ],
    sky: [rgb(0x1e2649), rgb(0x5d4b7c), rgb(0xf0a98c)],
    sun: [rgb(0xffe6c7), rgb(0xffd2a8)],
};

/// Pale sky, warm low light, hills in soft lilac to slate.
const DAWN: Palette = Palette {
    hills: [
        rgb(0xe3c9d6),
        rgb(0xc9a9c4),
        rgb(0xa487ab),
        rgb(0x7a6690),
        rgb(0x52476e),
    ],
    sky: [rgb(0x9cc4ea), rgb(0xf3cfd4), rgb(0xffd9a8)],
    sun: [rgb(0xfff6e0), rgb(0xffe2b0)],
};

fn layer(palette: &Palette, i: usize, top: f64, span: f64, hills: u32, drift: i32) -> Layer {
    Layer {
        top,
        span,
        hills,
        drift,
        seed: i as f64 * 1.618,
        colour: palette.hills[i],
    }
}

pub fn composition(shape: Shape, time: Time) -> Composition {
    let p = match time {
        Time::Dawn => &DAWN,
        Time::Dusk => &DUSK,
    };
    let layer = |i, top, span, hills, drift| layer(p, i, top, span, hills, drift);
    match shape {
        Shape::Wide => Composition {
            sun: (0.66, 0.34),
            sun_radius: 0.085,
            sky: p.sky,
            sun_colours: p.sun,
            layers: vec![
                layer(0, 0.42, 0.14, 3, 1),
                layer(1, 0.50, 0.14, 3, 1),
                layer(2, 0.58, 0.13, 2, 1),
                layer(3, 0.67, 0.12, 2, 1),
                layer(4, 0.77, 0.10, 2, 1),
            ],
        },
        Shape::Ultra => Composition {
            sun: (0.72, 0.36),
            sun_radius: 0.09,
            sky: p.sky,
            sun_colours: p.sun,
            layers: vec![
                layer(0, 0.44, 0.13, 4, 1),
                layer(1, 0.52, 0.13, 4, 1),
                layer(2, 0.60, 0.12, 3, 1),
                layer(3, 0.68, 0.11, 3, 1),
                layer(4, 0.78, 0.10, 2, 1),
            ],
        },
        Shape::Tall => Composition {
            sun: (0.5, 0.27),
            sun_radius: 0.11,
            sky: p.sky,
            sun_colours: p.sun,
            layers: vec![
                layer(0, 0.50, 0.09, 2, 1),
                layer(1, 0.57, 0.09, 2, 1),
                layer(2, 0.64, 0.08, 1, 1),
                layer(3, 0.72, 0.08, 1, 1),
                layer(4, 0.81, 0.07, 1, 1),
            ],
        },
    }
}

/// The height of a range at `x` (0 to 1 across), at `t` (0 to 1 through the
/// loop), as a share of the picture's height from the top.
fn ridge(l: &Layer, x: f64, t: f64) -> f64 {
    let n = f64::from(l.hills);
    // Drifting: whole hills per loop, nearer ranges are drawn with fewer,
    // larger hills and so move further.
    let moving = x + f64::from(l.drift) * t / n;
    let wave = (TAU * n * moving + l.seed).sin()
        + 0.45 * (TAU * 2.0 * n * moving + 2.0 * l.seed).sin()
        + 0.2 * (TAU * 3.0 * n * moving + 3.0 * l.seed).sin()
        // Still, so the hills change shape a little as they pass.
        + 0.35 * (TAU * x + 5.0 * l.seed).sin();
    let wave = wave / 2.0; // about -1 to 1
    l.top + l.span * 0.5 * (1.0 - wave.clamp(-1.0, 1.0))
}

fn mix(a: [f64; 3], b: [f64; 3], k: f64) -> [f64; 3] {
    [0, 1, 2].map(|i| a[i] + (b[i] - a[i]) * k)
}

fn sky(c: &Composition, y: f64) -> [f64; 3] {
    // Dark at the top, warm low down where the sun sets.
    if y < 0.5 {
        mix(c.sky[0], c.sky[1], (y / 0.5).powf(0.9))
    } else {
        mix(
            c.sky[1],
            c.sky[2],
            ((y - 0.5) / 0.5).clamp(0.0, 1.0).powf(0.7),
        )
    }
}

/// A fixed, faint grain against banding. The same in every frame, so it
/// costs the video nothing.
fn grain(x: u32, y: u32) -> f64 {
    let mut h = x.wrapping_mul(0x9E37_79B1) ^ y.wrapping_mul(0x85EB_CA77);
    h ^= h >> 15;
    h = h.wrapping_mul(0x2C1B_3C6D);
    h ^= h >> 12;
    (f64::from(h & 0xff) / 255.0 - 0.5) / 255.0
}

/// Frame `frame` of the loop for `shape`, drawn at `size`, as RGB bytes row
/// by row. The same input always gives the same picture.
pub fn render(shape: Shape, time: Time, frame: u32, size: (u32, u32)) -> Vec<u8> {
    let c = composition(shape, time);
    let (w, h) = (size.0.max(1), size.1.max(1));
    let (wf, hf) = (f64::from(w), f64::from(h));
    let t = f64::from(frame % FRAMES) / f64::from(FRAMES);
    // The sun glows a little brighter and dimmer once per loop.
    let breath = 0.5 + 0.5 * (TAU * t).cos();
    let radius = c.sun_radius * wf.min(hf);
    let (sx, sy) = (c.sun.0 * wf, c.sun.1 * hf);
    // Each range's edge, column by column, in pixels.
    let ridges: Vec<Vec<f64>> = c
        .layers
        .iter()
        .map(|l| {
            (0..w)
                .map(|x| ridge(l, (f64::from(x) + 0.5) / wf, t) * hf)
                .collect()
        })
        .collect();

    let mut out = Vec::with_capacity((w * h * 3) as usize);
    for y in 0..h {
        let yc = f64::from(y) + 0.5;
        let base = sky(&c, yc / hf);
        for x in 0..w {
            let xc = f64::from(x) + 0.5;
            let mut colour = base;
            let d = ((xc - sx).powi(2) + (yc - sy).powi(2)).sqrt();
            let glow = (-(d / (radius * 3.2)).powi(2)).exp() * (0.28 + 0.08 * breath);
            colour = mix(colour, c.sun_colours[1], glow);
            let disc = ((radius - d) / 1.5 + 0.5).clamp(0.0, 1.0);
            colour = mix(colour, c.sun_colours[0], disc);
            for (l, edge) in c.layers.iter().zip(&ridges) {
                let cover = ((yc - edge[x as usize]) / 1.5 + 0.5).clamp(0.0, 1.0);
                if cover > 0.0 {
                    // A little darker further down each range, like haze lifting.
                    let depth = ((yc - edge[x as usize]) / (hf * 0.25)).clamp(0.0, 1.0);
                    let shade = mix(l.colour, [0.0; 3], 0.12 * depth);
                    colour = mix(colour, shade, cover);
                }
            }
            let noise = grain(x, y);
            for channel in colour {
                out.push(((channel + noise).clamp(0.0, 1.0) * 255.0).round() as u8);
            }
        }
    }
    out
}

/// The still hills (the first frame) split for moving with the mouse.
#[derive(Debug, Clone, PartialEq)]
pub struct Layers {
    pub size: (u32, u32),
    /// Pixels each range extends past the picture on the left and right.
    pub extra: u32,
    /// The sky and sun, `size`, RGBA.
    pub sky: Vec<u8>,
    /// Each range alone, furthest first, `size.0 + 2 * extra` wide, RGBA
    /// with straight alpha.
    pub ranges: Vec<Vec<u8>>,
}

pub fn render_layers(shape: Shape, time: Time, size: (u32, u32), extra: u32) -> Layers {
    let c = composition(shape, time);
    let (w, h) = (size.0.max(1), size.1.max(1));
    let (wf, hf) = (f64::from(w), f64::from(h));
    // The first frame: the sun at its brightest.
    let breath = 1.0;
    let radius = c.sun_radius * wf.min(hf);
    let (sx, sy) = (c.sun.0 * wf, c.sun.1 * hf);
    let byte = |v: f64| (v.clamp(0.0, 1.0) * 255.0).round() as u8;

    let mut sky_pixels = Vec::with_capacity((w * h * 4) as usize);
    for y in 0..h {
        let yc = f64::from(y) + 0.5;
        let base = sky(&c, yc / hf);
        for x in 0..w {
            let xc = f64::from(x) + 0.5;
            let d = ((xc - sx).powi(2) + (yc - sy).powi(2)).sqrt();
            let glow = (-(d / (radius * 3.2)).powi(2)).exp() * (0.28 + 0.08 * breath);
            let mut colour = mix(base, c.sun_colours[1], glow);
            let disc = ((radius - d) / 1.5 + 0.5).clamp(0.0, 1.0);
            colour = mix(colour, c.sun_colours[0], disc);
            let noise = grain(x, y);
            sky_pixels.extend(colour.map(|v| byte(v + noise)));
            sky_pixels.push(255);
        }
    }

    let lw = w + 2 * extra;
    let ranges = c
        .layers
        .iter()
        .map(|l| {
            let edges: Vec<f64> = (0..lw)
                .map(|x| ridge(l, (f64::from(x) - f64::from(extra) + 0.5) / wf, 0.0) * hf)
                .collect();
            let mut out = Vec::with_capacity((lw * h * 4) as usize);
            for y in 0..h {
                let yc = f64::from(y) + 0.5;
                for edge in &edges {
                    let cover = ((yc - edge) / 1.5 + 0.5).clamp(0.0, 1.0);
                    let depth = ((yc - edge) / (hf * 0.25)).clamp(0.0, 1.0);
                    let shade = mix(l.colour, [0.0; 3], 0.12 * depth);
                    out.extend(shade.map(byte));
                    out.push(byte(cover));
                }
            }
            out
        })
        .collect();
    Layers {
        size: (w, h),
        extra,
        sky: sky_pixels,
        ranges,
    }
}

#[cfg(test)]
mod tests;
