//! Draws scenes with Direct2D and DirectWrite into a BGRA texture of the
//! graphics card: the backdrop (hills or a colour), then a clock or a
//! calendar, and a soft light where the mouse is.

use std::collections::HashMap;

use engine::hills::{self, Layers, Time};
use engine::pause::Area;
use engine::scene::calendar::Month;
use engine::scene::clock::Hands;
use windows::Win32::Graphics::Direct2D::Common::*;
use windows::Win32::Graphics::Direct2D::*;
use windows::Win32::Graphics::Direct3D11::{ID3D11Device, ID3D11Texture2D};
use windows::Win32::Graphics::DirectWrite::*;
use windows::Win32::Graphics::Dxgi::Common::DXGI_FORMAT_B8G8R8A8_UNORM;
use windows::Win32::Graphics::Dxgi::{IDXGIDevice, IDXGISurface};
use windows::core::{Interface, Result, w};
use windows_numerics::{Matrix3x2, Vector2};

/// What lies behind the clock or calendar.
#[derive(Debug, Clone, Copy, PartialEq)]
pub enum Backdrop {
    /// The hills; `offset` is the mouse's smoothed position from -1 to 1.
    Hills { offset: (f32, f32) },
    /// 0xRRGGBB.
    Colour(u32),
}

/// What is drawn on the backdrop, in the picture's pixels.
#[derive(Debug, Clone, PartialEq)]
pub enum Content<'a> {
    Nothing,
    Digital {
        place: Area,
        time: &'a str,
        date: Option<&'a str>,
    },
    Analogue {
        place: Area,
        hands: Hands,
        date: Option<&'a str>,
    },
    Calendar {
        place: Area,
        title: &'a str,
        /// Short weekday names in the order of the columns.
        labels: &'a [String; 7],
        month: &'a Month,
        week_numbers: bool,
    },
}

#[derive(Debug, Clone, PartialEq)]
pub struct Picture<'a> {
    /// Windows is in dark mode: dusk hills and light text.
    pub dark: bool,
    pub backdrop: Backdrop,
    pub content: Content<'a>,
    /// Where a soft light shines, in the picture's pixels.
    pub light: Option<(f32, f32)>,
}

/// How far the nearest range of hills may move, as a share of the width.
const SHIFT: f32 = 0.02;
/// The hill layers are drawn at most this large and scaled up: they are soft.
const LAYER_SIDE: u32 = 1920;

/// The hills of one size and time, as bitmaps on the card.
struct HillBitmaps {
    sky: ID2D1Bitmap1,
    ranges: Vec<ID2D1Bitmap1>,
    /// Size the layers were drawn at, and their extra width each side.
    drawn: (u32, u32),
    extra: u32,
}

pub struct Painter {
    factory: ID2D1Factory1,
    context: ID2D1DeviceContext,
    text: IDWriteFactory,
    round: ID2D1StrokeStyle,
    hills: HashMap<(u32, u32, bool), HillBitmaps>,
}

fn colour(rgb: u32, alpha: f32) -> D2D1_COLOR_F {
    D2D1_COLOR_F {
        r: ((rgb >> 16) & 0xff) as f32 / 255.0,
        g: ((rgb >> 8) & 0xff) as f32 / 255.0,
        b: (rgb & 0xff) as f32 / 255.0,
        a: alpha,
    }
}

fn rect(a: Area) -> D2D_RECT_F {
    D2D_RECT_F {
        left: a.left as f32,
        top: a.top as f32,
        right: a.right as f32,
        bottom: a.bottom as f32,
    }
}

fn point(x: f32, y: f32) -> Vector2 {
    Vector2 { x, y }
}

/// Text and accent colours that stand out on the backdrop.
fn ink(dark: bool, backdrop: Backdrop) -> (u32, u32) {
    let light_backdrop = match backdrop {
        Backdrop::Hills { .. } => !dark,
        Backdrop::Colour(c) => {
            let (r, g, b) = ((c >> 16) & 0xff, (c >> 8) & 0xff, c & 0xff);
            (2126 * r + 7152 * g + 722 * b) / 10_000 > 140
        }
    };
    if light_backdrop {
        (0x2B2540, 0x6A4C93)
    } else {
        (0xF6F1FA, 0xFFD2A8)
    }
}

/// The hills' composition for a picture shape.
pub fn hill_shape(size: (u32, u32)) -> hills::Shape {
    let ratio = size.0 as f32 / size.1.max(1) as f32;
    if ratio < 1.0 {
        hills::Shape::Tall
    } else if ratio > 2.0 {
        hills::Shape::Ultra
    } else {
        hills::Shape::Wide
    }
}

/// Straight RGBA to premultiplied BGRA.
fn premultiplied_bgra(rgba: &[u8]) -> Vec<u8> {
    rgba.as_chunks::<4>()
        .0
        .iter()
        .flat_map(|p| {
            let a = u16::from(p[3]);
            let k = |c: u8| ((u16::from(c) * a + 127) / 255) as u8;
            [k(p[2]), k(p[1]), k(p[0]), p[3]]
        })
        .collect()
}

impl Painter {
    pub fn new(device: &ID3D11Device) -> Result<Painter> {
        let factory: ID2D1Factory1 = unsafe {
            D2D1CreateFactory(
                D2D1_FACTORY_TYPE_SINGLE_THREADED,
                Some(&D2D1_FACTORY_OPTIONS::default()),
            )
        }?;
        let dxgi: IDXGIDevice = device.cast()?;
        let d2d = unsafe { factory.CreateDevice(&dxgi) }?;
        let context = unsafe { d2d.CreateDeviceContext(D2D1_DEVICE_CONTEXT_OPTIONS_NONE) }?;
        let text: IDWriteFactory = unsafe { DWriteCreateFactory(DWRITE_FACTORY_TYPE_SHARED) }?;
        let round = unsafe {
            factory.CreateStrokeStyle(
                &D2D1_STROKE_STYLE_PROPERTIES1 {
                    startCap: D2D1_CAP_STYLE_ROUND,
                    endCap: D2D1_CAP_STYLE_ROUND,
                    dashCap: D2D1_CAP_STYLE_ROUND,
                    lineJoin: D2D1_LINE_JOIN_ROUND,
                    miterLimit: 1.0,
                    dashStyle: D2D1_DASH_STYLE_SOLID,
                    dashOffset: 0.0,
                    transformType: D2D1_STROKE_TRANSFORM_TYPE_NORMAL,
                },
                None,
            )
        }?;
        Ok(Painter {
            factory,
            context,
            text,
            round: round.cast()?,
            hills: HashMap::new(),
        })
    }

    /// Draws `picture` into `target`, a BGRA texture that can be a render target.
    pub fn draw(&mut self, target: &ID3D11Texture2D, picture: &Picture) -> Result<()> {
        let surface: IDXGISurface = target.cast()?;
        let props = D2D1_BITMAP_PROPERTIES1 {
            pixelFormat: D2D1_PIXEL_FORMAT {
                format: DXGI_FORMAT_B8G8R8A8_UNORM,
                alphaMode: D2D1_ALPHA_MODE_PREMULTIPLIED,
            },
            dpiX: 96.0,
            dpiY: 96.0,
            bitmapOptions: D2D1_BITMAP_OPTIONS_TARGET | D2D1_BITMAP_OPTIONS_CANNOT_DRAW,
            colorContext: std::mem::ManuallyDrop::new(None),
        };
        let bitmap = unsafe {
            self.context
                .CreateBitmapFromDxgiSurface(&surface, Some(&props))
        }?;
        let size = unsafe { bitmap.GetPixelSize() };
        let size = (size.width, size.height);
        unsafe {
            self.context.SetTarget(&bitmap);
            self.context.BeginDraw();
            self.context.SetTransform(&Matrix3x2::identity());
        }
        let drawn = self.paint(size, picture);
        let ended = unsafe { self.context.EndDraw(None, None) };
        unsafe { self.context.SetTarget(None) };
        drawn.and(ended)
    }

    fn paint(&mut self, size: (u32, u32), p: &Picture) -> Result<()> {
        match p.backdrop {
            Backdrop::Colour(c) => unsafe { self.context.Clear(Some(&colour(c, 1.0))) },
            Backdrop::Hills { offset } => self.paint_hills(size, p.dark, offset)?,
        }
        if let Some((x, y)) = p.light {
            self.paint_light(size, x, y)?;
        }
        let (text, accent) = ink(p.dark, p.backdrop);
        match &p.content {
            Content::Nothing => Ok(()),
            Content::Digital { place, time, date } => self.paint_digital(*place, time, *date, text),
            Content::Analogue { place, hands, date } => {
                self.paint_analogue(*place, *hands, *date, text, accent)
            }
            Content::Calendar {
                place,
                title,
                labels,
                month,
                week_numbers,
            } => self.paint_calendar(*place, title, labels, month, *week_numbers, text, accent),
        }
    }

    fn hill_bitmaps(&mut self, size: (u32, u32), dark: bool) -> Result<&HillBitmaps> {
        let key = (size.0, size.1, dark);
        if !self.hills.contains_key(&key) {
            let scale = (LAYER_SIDE as f32 / size.0.max(size.1) as f32).min(1.0);
            let drawn = (
                ((size.0 as f32 * scale) as u32).max(1),
                ((size.1 as f32 * scale) as u32).max(1),
            );
            let extra = ((drawn.0 as f32 * SHIFT).ceil() as u32).max(1);
            let time = if dark { Time::Dusk } else { Time::Dawn };
            let layers = hills::render_layers(hill_shape(size), time, drawn, extra);
            let made = self.upload(&layers)?;
            self.hills.insert(key, made);
        }
        Ok(&self.hills[&key])
    }

    fn upload(&self, layers: &Layers) -> Result<HillBitmaps> {
        let props = D2D1_BITMAP_PROPERTIES1 {
            pixelFormat: D2D1_PIXEL_FORMAT {
                format: DXGI_FORMAT_B8G8R8A8_UNORM,
                alphaMode: D2D1_ALPHA_MODE_PREMULTIPLIED,
            },
            dpiX: 96.0,
            dpiY: 96.0,
            bitmapOptions: D2D1_BITMAP_OPTIONS_NONE,
            colorContext: std::mem::ManuallyDrop::new(None),
        };
        let make = |w: u32, h: u32, rgba: &[u8]| -> Result<ID2D1Bitmap1> {
            let bgra = premultiplied_bgra(rgba);
            unsafe {
                self.context.CreateBitmap(
                    D2D_SIZE_U {
                        width: w,
                        height: h,
                    },
                    Some(bgra.as_ptr().cast()),
                    w * 4,
                    &props,
                )
            }
        };
        let (w, h) = layers.size;
        let sky = make(w, h, &layers.sky)?;
        let lw = w + 2 * layers.extra;
        let ranges = layers
            .ranges
            .iter()
            .map(|r| make(lw, h, r))
            .collect::<Result<Vec<_>>>()?;
        Ok(HillBitmaps {
            sky,
            ranges,
            drawn: (w, h),
            extra: layers.extra,
        })
    }

    fn paint_hills(&mut self, size: (u32, u32), dark: bool, offset: (f32, f32)) -> Result<()> {
        let context = self.context.clone();
        let hills = self.hill_bitmaps(size, dark)?;
        let full = D2D_RECT_F {
            left: 0.0,
            top: 0.0,
            right: size.0 as f32,
            bottom: size.1 as f32,
        };
        let scale = size.0 as f32 / hills.drawn.0 as f32;
        let extra = hills.extra as f32 * scale;
        unsafe {
            context.DrawBitmap(
                &hills.sky,
                Some(&full),
                1.0,
                D2D1_INTERPOLATION_MODE_LINEAR,
                None,
                None,
            );
        }
        let n = hills.ranges.len().max(1) as f32;
        for (i, range) in hills.ranges.iter().enumerate() {
            // Nearer ranges move further; up and down only a little.
            let depth = (i + 1) as f32 / n;
            let dx = -offset.0 * extra * depth;
            let dy = -offset.1 * extra * 0.3 * depth;
            let dest = D2D_RECT_F {
                left: -extra + dx,
                top: dy,
                right: size.0 as f32 + extra + dx,
                bottom: size.1 as f32 + dy.max(0.0) + extra * 0.3,
            };
            unsafe {
                context.DrawBitmap(
                    range,
                    Some(&dest),
                    1.0,
                    D2D1_INTERPOLATION_MODE_LINEAR,
                    None,
                    None,
                );
            }
        }
        Ok(())
    }

    fn paint_light(&self, size: (u32, u32), x: f32, y: f32) -> Result<()> {
        let radius = size.0.min(size.1) as f32 * 0.2;
        let stops = [
            D2D1_GRADIENT_STOP {
                position: 0.0,
                color: colour(0xFFFFFF, 0.26),
            },
            D2D1_GRADIENT_STOP {
                position: 1.0,
                color: colour(0xFFFFFF, 0.0),
            },
        ];
        unsafe {
            // The classic form; the device context's own takes colour spaces.
            let target: &ID2D1RenderTarget = &self.context;
            let collection = target.CreateGradientStopCollection(
                &stops,
                D2D1_GAMMA_2_2,
                D2D1_EXTEND_MODE_CLAMP,
            )?;
            let brush = self.context.CreateRadialGradientBrush(
                &D2D1_RADIAL_GRADIENT_BRUSH_PROPERTIES {
                    center: point(x, y),
                    gradientOriginOffset: point(0.0, 0.0),
                    radiusX: radius,
                    radiusY: radius,
                },
                None,
                &collection,
            )?;
            self.context.FillEllipse(
                &D2D1_ELLIPSE {
                    point: point(x, y),
                    radiusX: radius,
                    radiusY: radius,
                },
                &brush,
            );
        }
        Ok(())
    }

    fn format(&self, size: f32, weight: DWRITE_FONT_WEIGHT) -> Result<IDWriteTextFormat> {
        let format = unsafe {
            self.text.CreateTextFormat(
                w!("Segoe UI Variable Display"),
                None,
                weight,
                DWRITE_FONT_STYLE_NORMAL,
                DWRITE_FONT_STRETCH_NORMAL,
                size.max(1.0),
                w!(""),
            )
        }?;
        unsafe {
            format.SetTextAlignment(DWRITE_TEXT_ALIGNMENT_CENTER)?;
            format.SetParagraphAlignment(DWRITE_PARAGRAPH_ALIGNMENT_CENTER)?;
            format.SetWordWrapping(DWRITE_WORD_WRAPPING_NO_WRAP)?;
        }
        Ok(format)
    }

    /// The format at a size that fits `text` across `area`, never larger
    /// than `format`'s.
    fn fitted(
        &self,
        text: &[u16],
        area: D2D_RECT_F,
        format: &IDWriteTextFormat,
    ) -> Result<IDWriteTextFormat> {
        let width = (area.right - area.left).max(1.0);
        let layout = unsafe {
            self.text
                .CreateTextLayout(text, format, f32::MAX, area.bottom - area.top)
        }?;
        let mut metrics = DWRITE_TEXT_METRICS::default();
        unsafe { layout.GetMetrics(&mut metrics) }?;
        if metrics.widthIncludingTrailingWhitespace <= width * 0.96 {
            return Ok(format.clone());
        }
        let size = unsafe { format.GetFontSize() } * width * 0.94
            / metrics.widthIncludingTrailingWhitespace.max(1.0);
        let weight = unsafe { format.GetFontWeight() };
        self.format(size, weight)
    }

    fn text_at(
        &self,
        text: &str,
        area: D2D_RECT_F,
        format: &IDWriteTextFormat,
        ink: u32,
    ) -> Result<()> {
        let wide: Vec<u16> = text.encode_utf16().collect();
        let format = &self.fitted(&wide, area, format)?;
        unsafe {
            let shadow = self
                .context
                .CreateSolidColorBrush(&colour(0x000000, 0.25), None)?;
            let brush = self
                .context
                .CreateSolidColorBrush(&colour(ink, 1.0), None)?;
            let offset = (area.bottom - area.top) * 0.02;
            let behind = D2D_RECT_F {
                left: area.left + offset,
                top: area.top + offset,
                right: area.right + offset,
                bottom: area.bottom + offset,
            };
            if ink > 0x808080 {
                self.context
                    .PushAxisAlignedClip(&area, D2D1_ANTIALIAS_MODE_PER_PRIMITIVE);
                self.context.DrawText(
                    &wide,
                    format,
                    &behind,
                    &shadow,
                    D2D1_DRAW_TEXT_OPTIONS_NONE,
                    DWRITE_MEASURING_MODE_NATURAL,
                );
                self.context.PopAxisAlignedClip();
            }
            self.context.DrawText(
                &wide,
                format,
                &area,
                &brush,
                D2D1_DRAW_TEXT_OPTIONS_CLIP,
                DWRITE_MEASURING_MODE_NATURAL,
            );
        }
        Ok(())
    }

    fn paint_digital(&self, place: Area, time: &str, date: Option<&str>, ink: u32) -> Result<()> {
        let r = rect(place);
        let h = r.bottom - r.top;
        let split = if date.is_some() {
            r.top + h * 0.74
        } else {
            r.bottom
        };
        let time_area = D2D_RECT_F { bottom: split, ..r };
        let time_size = (split - r.top) * 0.78;
        self.text_at(
            time,
            time_area,
            &self.format(time_size, DWRITE_FONT_WEIGHT_LIGHT)?,
            ink,
        )?;
        if let Some(date) = date {
            let date_area = D2D_RECT_F { top: split, ..r };
            let size = (r.bottom - split) * 0.7;
            self.text_at(
                date,
                date_area,
                &self.format(size, DWRITE_FONT_WEIGHT_NORMAL)?,
                ink,
            )?;
        }
        Ok(())
    }

    fn paint_analogue(
        &self,
        place: Area,
        hands: Hands,
        date: Option<&str>,
        ink: u32,
        accent: u32,
    ) -> Result<()> {
        let r = rect(place);
        let (cx, cy) = ((r.left + r.right) / 2.0, (r.top + r.bottom) / 2.0);
        let radius = (r.right - r.left).min(r.bottom - r.top) / 2.0;
        let at = |degrees: f32, length: f32| {
            let a = degrees.to_radians();
            point(cx + a.sin() * length, cy - a.cos() * length)
        };
        unsafe {
            let face = self
                .context
                .CreateSolidColorBrush(&colour(ink, 0.10), None)?;
            let rim = self
                .context
                .CreateSolidColorBrush(&colour(ink, 0.35), None)?;
            let pen = self
                .context
                .CreateSolidColorBrush(&colour(ink, 1.0), None)?;
            let second = self
                .context
                .CreateSolidColorBrush(&colour(accent, 1.0), None)?;
            let circle = D2D1_ELLIPSE {
                point: point(cx, cy),
                radiusX: radius,
                radiusY: radius,
            };
            self.context.FillEllipse(&circle, &face);
            self.context
                .DrawEllipse(&circle, &rim, radius * 0.015, None);
            for tick in 0..12 {
                let major = tick % 3 == 0;
                let inner = if major { 0.82 } else { 0.88 };
                self.context.DrawLine(
                    at(tick as f32 * 30.0, radius * inner),
                    at(tick as f32 * 30.0, radius * 0.94),
                    &pen,
                    radius * if major { 0.03 } else { 0.015 },
                    &self.round,
                );
            }
            if let Some(date) = date {
                let area = D2D_RECT_F {
                    left: cx - radius * 0.5,
                    top: cy + radius * 0.3,
                    right: cx + radius * 0.5,
                    bottom: cy + radius * 0.52,
                };
                let format = self.format(radius * 0.11, DWRITE_FONT_WEIGHT_NORMAL)?;
                self.text_at(date, area, &format, ink)?;
            }
            let centre = point(cx, cy);
            self.context.DrawLine(
                centre,
                at(hands.hour, radius * 0.5),
                &pen,
                radius * 0.06,
                &self.round,
            );
            self.context.DrawLine(
                centre,
                at(hands.minute, radius * 0.75),
                &pen,
                radius * 0.04,
                &self.round,
            );
            if let Some(s) = hands.second {
                self.context.DrawLine(
                    at(s + 180.0, radius * 0.12),
                    at(s, radius * 0.85),
                    &second,
                    radius * 0.015,
                    &self.round,
                );
            }
            let dot = D2D1_ELLIPSE {
                point: centre,
                radiusX: radius * 0.04,
                radiusY: radius * 0.04,
            };
            self.context.FillEllipse(
                &dot,
                if hands.second.is_some() {
                    &second
                } else {
                    &pen
                },
            );
        }
        Ok(())
    }

    #[allow(clippy::too_many_arguments)]
    fn paint_calendar(
        &self,
        place: Area,
        title: &str,
        labels: &[String; 7],
        month: &Month,
        week_numbers: bool,
        ink: u32,
        accent: u32,
    ) -> Result<()> {
        let r = rect(place);
        let columns = if week_numbers { 8.0 } else { 7.0 };
        // A title, the weekday names, and the weeks.
        let rows = 2.4 + month.rows.len() as f32;
        let cell_w = (r.right - r.left) / columns;
        let cell_h = (r.bottom - r.top) / rows;
        let first = if week_numbers { 1.0 } else { 0.0 };
        let cell = |row: f32, column: f32| D2D_RECT_F {
            left: r.left + column * cell_w,
            top: r.top + row * cell_h,
            right: r.left + (column + 1.0) * cell_w,
            bottom: r.top + (row + 1.0) * cell_h,
        };
        let title_area = D2D_RECT_F {
            bottom: r.top + cell_h * 1.4,
            ..r
        };
        self.text_at(
            title,
            title_area,
            &self.format(cell_h * 0.6, DWRITE_FONT_WEIGHT_SEMI_LIGHT)?,
            ink,
        )?;
        let small = self.format(cell_h * 0.36, DWRITE_FONT_WEIGHT_SEMI_BOLD)?;
        for (i, label) in labels.iter().enumerate() {
            self.text_at(label, cell(1.4, first + i as f32), &small, ink)?;
        }
        let days = self.format(cell_h * 0.44, DWRITE_FONT_WEIGHT_NORMAL)?;
        let weeks = self.format(cell_h * 0.32, DWRITE_FONT_WEIGHT_NORMAL)?;
        let mark = unsafe {
            self.context
                .CreateSolidColorBrush(&colour(accent, 1.0), None)
        }?;
        let today_ink = if accent > 0x808080 {
            0x2B2540
        } else {
            0xFFFFFF
        };
        for (i, row) in month.rows.iter().enumerate() {
            let y = 2.4 + i as f32;
            if week_numbers {
                self.text_at(&row.week.to_string(), cell(y, 0.0), &weeks, ink)?;
            }
            for (c, day) in row.days.iter().enumerate() {
                let Some(day) = day else { continue };
                let area = cell(y, first + c as f32);
                let today = row.today == Some(c);
                if today {
                    let radius = (cell_w.min(cell_h)) * 0.42;
                    unsafe {
                        self.context.FillEllipse(
                            &D2D1_ELLIPSE {
                                point: point(
                                    (area.left + area.right) / 2.0,
                                    (area.top + area.bottom) / 2.0,
                                ),
                                radiusX: radius,
                                radiusY: radius,
                            },
                            &mark,
                        );
                    }
                }
                self.text_at(
                    &day.to_string(),
                    area,
                    &days,
                    if today { today_ink } else { ink },
                )?;
            }
        }
        Ok(())
    }

    /// Frees the hill bitmaps of other sizes or times.
    pub fn keep_only(&mut self, size: (u32, u32), dark: bool) {
        self.hills.retain(|k, _| *k == (size.0, size.1, dark));
    }

    #[cfg(test)]
    fn cached_hills(&self) -> usize {
        self.hills.len()
    }
}

/// Keeps `factory` alive with the context it made (Direct2D needs both).
impl Drop for Painter {
    fn drop(&mut self) {
        self.hills.clear();
        let _ = &self.factory;
    }
}

#[cfg(test)]
mod tests;
