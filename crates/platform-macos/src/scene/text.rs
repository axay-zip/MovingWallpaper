//! Writes a clock or calendar into plain pixels with AppKit's text drawing
//! and CoreGraphics.

use std::ptr::null;

use engine::pause::Area;
use engine::scene::art::{Op, P, Paint, Weight};
use engine::scene::face::is_light;

use objc2::rc::Retained;
use objc2::runtime::AnyObject;
use objc2_app_kit::*;
use objc2_core_foundation::{CGPoint, CGRect, CGSize};
use objc2_core_graphics::*;
use objc2_foundation::{NSAttributedStringKey, NSDictionary, NSString};

type Look = Retained<NSDictionary<NSAttributedStringKey, AnyObject>>;

fn parts(rgb: u32) -> [f64; 3] {
    [16, 8, 0].map(|shift| f64::from((rgb >> shift) & 0xff) / 255.0)
}

fn rect(a: Area) -> CGRect {
    CGRect {
        origin: CGPoint {
            x: f64::from(a.left),
            y: f64::from(a.top),
        },
        size: CGSize {
            width: f64::from(a.right - a.left).max(0.0),
            height: f64::from(a.bottom - a.top).max(0.0),
        },
    }
}

fn around(at: P, radius: P) -> CGRect {
    CGRect {
        origin: CGPoint {
            x: f64::from(at.0 - radius.0),
            y: f64::from(at.1 - radius.1),
        },
        size: CGSize {
            width: f64::from(radius.0 * 2.0),
            height: f64::from(radius.1 * 2.0),
        },
    }
}

/// The pixels of `ops`, blue first, with their colours multiplied. The top
/// left one is at `corner` of the picture.
pub fn write((width, height): (usize, usize), corner: (i32, i32), ops: &[Op]) -> Option<Vec<u8>> {
    let mut pixels = vec![0u8; width * height * 4];
    // SAFETY: a name that CoreGraphics defines for as long as it is loaded.
    let colours = CGColorSpace::with_name(Some(unsafe { kCGColorSpaceSRGB }))?;
    let layout = CGImageByteOrderInfo::Order32Little.0 | CGImageAlphaInfo::PremultipliedFirst.0;
    // SAFETY: `pixels` has `height` rows of `width` pixels of four bytes, and
    // outlives the context, which ends with this function.
    let context = unsafe {
        CGBitmapContextCreate(
            pixels.as_mut_ptr().cast(),
            width,
            height,
            8,
            width * 4,
            Some(&colours),
            layout,
        )
    }?;
    let c = Some(&*context);
    // From the top left corner down, as the engine measures.
    CGContext::translate_ctm(c, 0.0, height as f64);
    CGContext::scale_ctm(c, 1.0, -1.0);
    CGContext::translate_ctm(c, -f64::from(corner.0), -f64::from(corner.1));
    let before = NSGraphicsContext::currentContext();
    let ours = NSGraphicsContext::graphicsContextWithCGContext_flipped(&context, true);
    NSGraphicsContext::setCurrentContext(Some(&ours));
    for op in ops {
        paint(&context, op);
    }
    NSGraphicsContext::setCurrentContext(before.as_deref());
    drop(ours);
    drop(context);
    Some(pixels)
}

fn fill(context: &CGContext, paint: Paint) {
    let [r, g, b] = parts(paint.rgb);
    CGContext::set_rgb_fill_color(Some(context), r, g, b, f64::from(paint.alpha));
}

fn stroke(context: &CGContext, paint: Paint, width: f32) {
    let [r, g, b] = parts(paint.rgb);
    CGContext::set_rgb_stroke_color(Some(context), r, g, b, f64::from(paint.alpha));
    CGContext::set_line_width(Some(context), f64::from(width));
}

fn paint(context: &CGContext, op: &Op) {
    let c = Some(context);
    match op {
        Op::Oval { at, radius, paint } => {
            fill(context, *paint);
            CGContext::fill_ellipse_in_rect(c, around(*at, *radius));
        }
        Op::Ring {
            at,
            radius,
            width,
            paint,
        } => {
            stroke(context, *paint, *width);
            CGContext::stroke_ellipse_in_rect(c, around(*at, *radius));
        }
        Op::Line {
            from,
            to,
            width,
            paint,
        } => {
            stroke(context, *paint, *width);
            CGContext::set_line_cap(c, CGLineCap::Round);
            CGContext::move_to_point(c, f64::from(from.0), f64::from(from.1));
            CGContext::add_line_to_point(c, f64::from(to.0), f64::from(to.1));
            CGContext::stroke_path(c);
        }
        Op::Panel {
            area,
            corner,
            paint,
        } => {
            fill(context, *paint);
            let r = rect(*area);
            // CoreGraphics refuses corners larger than half a side.
            let corner = f64::from(*corner)
                .min(r.size.width / 2.0)
                .min(r.size.height / 2.0)
                .max(0.0);
            // SAFETY: the corners fit, and no transform is given.
            let path = unsafe { CGPath::with_rounded_rect(r, corner, corner, null()) };
            CGContext::add_path(c, Some(&path));
            CGContext::fill_path(c);
        }
        Op::Text {
            area,
            text,
            size,
            weight,
            rgb,
        } => write_text(rect(*area), text, f64::from(*size), *weight, *rgb),
        // No clock or calendar is made of these.
        Op::Sky(_) | Op::Glow { .. } | Op::Path { .. } => {}
    }
}

fn look(size: f64, weight: Weight, paint: Paint) -> Look {
    // SAFETY: numbers and names that AppKit defines for as long as it is loaded.
    let (weight, font_name, colour_name) = unsafe {
        let weight = match weight {
            Weight::Light => NSFontWeightLight,
            Weight::Normal => NSFontWeightRegular,
            Weight::SemiBold => NSFontWeightSemibold,
        };
        (weight, NSFontAttributeName, NSForegroundColorAttributeName)
    };
    let font = NSFont::systemFontOfSize_weight(size.max(1.0), weight);
    let [r, g, b] = parts(paint.rgb);
    let colour = NSColor::colorWithSRGBRed_green_blue_alpha(r, g, b, f64::from(paint.alpha));
    NSDictionary::from_retained_objects(&[font_name, colour_name], &[font.into(), colour.into()])
}

/// In the middle of `area`, smaller if it does not fit.
fn write_text(area: CGRect, text: &str, size: f64, weight: Weight, rgb: u32) {
    let text = NSString::from_str(text);
    let ink = Paint { rgb, alpha: 1.0 };
    let measure = |look: &Look| {
        // SAFETY: a font and a colour under the names for them.
        unsafe { text.sizeWithAttributes(Some(look)) }
    };
    let mut size = size;
    let mut ours = look(size, weight, ink);
    let mut needed = measure(&ours);
    if needed.width > area.size.width * 0.96 {
        size *= area.size.width * 0.94 / needed.width;
        ours = look(size, weight, ink);
        needed = measure(&ours);
    }
    let at = |by: f64| CGPoint {
        x: area.origin.x + (area.size.width - needed.width) / 2.0 + by,
        y: area.origin.y + (area.size.height - needed.height) / 2.0 + by,
    };
    // SAFETY: as above, with this thread's current context.
    unsafe {
        // Light text gets a soft edge against a light patch behind it.
        if is_light(rgb) {
            let shade = Paint {
                rgb: 0,
                alpha: 0.30,
            };
            let shadow = look(size, weight, shade);
            text.drawAtPoint_withAttributes(at(area.size.height * 0.02), Some(&shadow));
        }
        text.drawAtPoint_withAttributes(at(0.0), Some(&ours));
    }
}
