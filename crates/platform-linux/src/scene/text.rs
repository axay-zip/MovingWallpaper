//! Writes a clock or calendar into plain pixels with Pango and Cairo, in the
//! desktop's own font.

use std::f64::consts::TAU;

use engine::pause::Area;
use engine::scene::art::{Op, P, Paint, Weight};
use engine::scene::face::is_light;
use pangocairo::cairo::{Context, Format, ImageSurface, LineCap};
use pangocairo::pango::{self, FontDescription, Layout};

/// The pixels of `ops`, blue first, with their colours multiplied. The top
/// left one is at `corner` of the picture.
pub fn write(
    (width, height): (i32, i32),
    corner: (i32, i32),
    ops: &[Op],
) -> Result<Vec<u8>, String> {
    let why =
        |e: &dyn std::fmt::Display| format!("The clock or calendar could not be written: {e}");
    let mut surface = ImageSurface::create(Format::ARgb32, width, height).map_err(|e| why(&e))?;
    let c = Context::new(&surface).map_err(|e| why(&e))?;
    c.translate(-f64::from(corner.0), -f64::from(corner.1));
    for op in ops {
        draw(&c, op).map_err(|e| why(&e))?;
    }
    drop(c);
    // Rows of this kind have no gaps between them.
    debug_assert_eq!(surface.stride(), width * 4);
    let pixels = surface.data().map_err(|e| why(&e))?;
    Ok(pixels.to_vec())
}

fn ink(c: &Context, paint: Paint) {
    let part = |shift: u32| f64::from((paint.rgb >> shift) & 0xff) / 255.0;
    c.set_source_rgba(part(16), part(8), part(0), f64::from(paint.alpha));
}

fn oval(c: &Context, at: P, radius: P) -> Result<(), pangocairo::cairo::Error> {
    let radius = (f64::from(radius.0).max(0.01), f64::from(radius.1).max(0.01));
    c.new_path();
    c.save()?;
    c.translate(at.0.into(), at.1.into());
    c.scale(radius.0, radius.1);
    c.arc(0.0, 0.0, 1.0, 0.0, TAU);
    // Back before a line is drawn, or it would be scaled too.
    c.restore()
}

fn draw(c: &Context, op: &Op) -> Result<(), pangocairo::cairo::Error> {
    match op {
        Op::Oval { at, radius, paint } => {
            ink(c, *paint);
            oval(c, *at, *radius)?;
            c.fill()?;
        }
        Op::Ring {
            at,
            radius,
            width,
            paint,
        } => {
            ink(c, *paint);
            oval(c, *at, *radius)?;
            c.set_line_width(f64::from(*width));
            c.stroke()?;
        }
        Op::Line {
            from,
            to,
            width,
            paint,
        } => {
            ink(c, *paint);
            c.set_line_width(f64::from(*width));
            c.set_line_cap(LineCap::Round);
            c.move_to(from.0.into(), from.1.into());
            c.line_to(to.0.into(), to.1.into());
            c.stroke()?;
        }
        Op::Panel {
            area,
            corner,
            paint,
        } => {
            ink(c, *paint);
            let (l, t) = (f64::from(area.left), f64::from(area.top));
            let (r, b) = (f64::from(area.right), f64::from(area.bottom));
            let k = f64::from(*corner)
                .min((r - l) / 2.0)
                .min((b - t) / 2.0)
                .max(0.0);
            let quarter = TAU / 4.0;
            c.new_path();
            for (x, y, turn) in [
                (r - k, t + k, 3.0),
                (r - k, b - k, 0.0),
                (l + k, b - k, 1.0),
                (l + k, t + k, 2.0),
            ] {
                c.arc(x, y, k, turn * quarter, (turn + 1.0) * quarter);
            }
            c.close_path();
            c.fill()?;
        }
        Op::Text {
            area,
            text,
            size,
            weight,
            rgb,
        } => write_text(c, *area, text, f64::from(*size), *weight, *rgb),
        // No clock or calendar is made of these.
        Op::Sky(_) | Op::Glow { .. } | Op::Path { .. } => {}
    }
    Ok(())
}

fn font(size: f64, weight: Weight) -> FontDescription {
    let mut font = FontDescription::from_string("system-ui, sans-serif");
    font.set_weight(match weight {
        Weight::Light => pango::Weight::Light,
        Weight::Normal => pango::Weight::Normal,
        Weight::SemiBold => pango::Weight::Semibold,
    });
    font.set_absolute_size(size.max(1.0) * f64::from(pango::SCALE));
    font
}

/// In the middle of `area`, smaller if it does not fit.
fn write_text(c: &Context, area: Area, text: &str, size: f64, weight: Weight, rgb: u32) {
    let (width, height) = (
        f64::from(area.right - area.left),
        f64::from(area.bottom - area.top),
    );
    let layout: Layout = pangocairo::functions::create_layout(c);
    layout.set_text(text);
    layout.set_font_description(Some(&font(size, weight)));
    let needed = |layout: &Layout| {
        let (w, h) = layout.size();
        let scale = f64::from(pango::SCALE);
        (f64::from(w) / scale, f64::from(h) / scale)
    };
    let mut takes = needed(&layout);
    if takes.0 > width * 0.96 {
        let smaller = size * width * 0.94 / takes.0;
        layout.set_font_description(Some(&font(smaller, weight)));
        takes = needed(&layout);
    }
    let show = |by: f64, paint: Paint| {
        ink(c, paint);
        c.move_to(
            f64::from(area.left) + (width - takes.0) / 2.0 + by,
            f64::from(area.top) + (height - takes.1) / 2.0 + by,
        );
        pangocairo::functions::show_layout(c, &layout);
    };
    // Light text gets a soft edge against a light patch behind it.
    if is_light(rgb) {
        let shade = Paint {
            rgb: 0,
            alpha: 0.30,
        };
        show(height * 0.02, shade);
    }
    show(0.0, Paint { rgb, alpha: 1.0 });
}
