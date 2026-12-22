//! Writes a clock or calendar into a texture with Direct2D and DirectWrite.

use std::collections::HashMap;

use engine::pause::Area;
use engine::scene::art::{Op, P, Paint, Weight};
use windows::Win32::Graphics::Direct2D::Common::*;
use windows::Win32::Graphics::Direct2D::*;
use windows::Win32::Graphics::Direct3D11::{ID3D11Device, ID3D11Texture2D};
use windows::Win32::Graphics::DirectWrite::*;
use windows::Win32::Graphics::Dxgi::Common::DXGI_FORMAT_B8G8R8A8_UNORM;
use windows::Win32::Graphics::Dxgi::{IDXGIDevice, IDXGISurface};
use windows::core::{Interface, Result, w};
use windows_numerics::{Matrix3x2, Vector2};

pub struct Writer {
    context: ID2D1DeviceContext,
    fonts: IDWriteFactory,
    round: ID2D1StrokeStyle,
    solid: ID2D1SolidColorBrush,
    formats: HashMap<(u32, Weight), IDWriteTextFormat>,
}

/// More sizes of text than this only come from changing options.
const MOST_FORMATS: usize = 24;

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

fn point(p: P) -> Vector2 {
    Vector2 { x: p.0, y: p.1 }
}

fn ellipse(at: P, radius: P) -> D2D1_ELLIPSE {
    D2D1_ELLIPSE {
        point: point(at),
        radiusX: radius.0,
        radiusY: radius.1,
    }
}

fn properties() -> D2D1_BITMAP_PROPERTIES1 {
    D2D1_BITMAP_PROPERTIES1 {
        pixelFormat: D2D1_PIXEL_FORMAT {
            format: DXGI_FORMAT_B8G8R8A8_UNORM,
            alphaMode: D2D1_ALPHA_MODE_PREMULTIPLIED,
        },
        dpiX: 96.0,
        dpiY: 96.0,
        bitmapOptions: D2D1_BITMAP_OPTIONS_TARGET | D2D1_BITMAP_OPTIONS_CANNOT_DRAW,
        colorContext: std::mem::ManuallyDrop::new(None),
    }
}

impl Writer {
    pub fn new(device: &ID3D11Device) -> Result<Writer> {
        let factory: ID2D1Factory1 = unsafe {
            D2D1CreateFactory(
                D2D1_FACTORY_TYPE_SINGLE_THREADED,
                Some(&D2D1_FACTORY_OPTIONS::default()),
            )
        }?;
        let dxgi: IDXGIDevice = device.cast()?;
        let d2d = unsafe { factory.CreateDevice(&dxgi) }?;
        let context = unsafe { d2d.CreateDeviceContext(D2D1_DEVICE_CONTEXT_OPTIONS_NONE) }?;
        let fonts: IDWriteFactory = unsafe { DWriteCreateFactory(DWRITE_FACTORY_TYPE_SHARED) }?;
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
        let solid = unsafe { context.CreateSolidColorBrush(&colour(0, 1.0), None) }?;
        // The clock is first drawn on nothing, where coloured edges would show.
        unsafe { context.SetTextAntialiasMode(D2D1_TEXT_ANTIALIAS_MODE_GRAYSCALE) };
        Ok(Writer {
            context,
            fonts,
            round: round.cast()?,
            solid,
            formats: HashMap::new(),
        })
    }

    /// Draws `ops` into `target`, a BGRA texture that can be a render target.
    /// Its top left corner is at `corner` of the picture.
    pub fn write(
        &mut self,
        target: &ID3D11Texture2D,
        corner: (i32, i32),
        ops: &[Op],
    ) -> Result<()> {
        let surface: IDXGISurface = target.cast()?;
        let bitmap = unsafe {
            self.context
                .CreateBitmapFromDxgiSurface(&surface, Some(&properties()))
        }?;
        unsafe {
            self.context.SetTarget(&bitmap);
            self.context.BeginDraw();
            self.context
                .SetTransform(&Matrix3x2::translation(-corner.0 as f32, -corner.1 as f32));
            self.context.Clear(Some(&colour(0, 0.0)));
        }
        let drawn = self.paint_all(ops);
        let ended = unsafe { self.context.EndDraw(None, None) };
        unsafe { self.context.SetTarget(None) };
        drawn.and(ended)
    }

    fn paint_all(&mut self, ops: &[Op]) -> Result<()> {
        ops.iter().try_for_each(|op| self.paint(op))
    }

    fn brush(&self, p: Paint) -> &ID2D1SolidColorBrush {
        unsafe { self.solid.SetColor(&colour(p.rgb, p.alpha)) };
        &self.solid
    }

    fn paint(&mut self, op: &Op) -> Result<()> {
        match op {
            // No clock or calendar is made of these.
            Op::Sky(_) | Op::Glow { .. } | Op::Path { .. } => {}
            Op::Oval { at, radius, paint } => unsafe {
                self.context
                    .FillEllipse(&ellipse(*at, *radius), self.brush(*paint));
            },
            Op::Ring {
                at,
                radius,
                width,
                paint,
            } => unsafe {
                self.context
                    .DrawEllipse(&ellipse(*at, *radius), self.brush(*paint), *width, None);
            },
            Op::Line {
                from,
                to,
                width,
                paint,
            } => unsafe {
                self.context.DrawLine(
                    point(*from),
                    point(*to),
                    self.brush(*paint),
                    *width,
                    &self.round,
                );
            },
            Op::Panel {
                area,
                corner,
                paint,
            } => {
                let shape = D2D1_ROUNDED_RECT {
                    rect: rect(*area),
                    radiusX: *corner,
                    radiusY: *corner,
                };
                unsafe {
                    self.context
                        .FillRoundedRectangle(&shape, self.brush(*paint));
                }
            }
            Op::Text {
                area,
                text,
                size,
                weight,
                rgb,
            } => self.text(*area, text, *size, *weight, *rgb)?,
        }
        Ok(())
    }

    fn format(&mut self, size: f32, weight: Weight) -> Result<IDWriteTextFormat> {
        let key = (size.max(1.0).to_bits(), weight);
        if let Some(format) = self.formats.get(&key) {
            return Ok(format.clone());
        }
        let format = unsafe {
            self.fonts.CreateTextFormat(
                w!("Segoe UI Variable Display"),
                None,
                match weight {
                    Weight::Light => DWRITE_FONT_WEIGHT_LIGHT,
                    Weight::Normal => DWRITE_FONT_WEIGHT_NORMAL,
                    Weight::SemiBold => DWRITE_FONT_WEIGHT_SEMI_BOLD,
                },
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
        if self.formats.len() >= MOST_FORMATS {
            self.formats.clear();
        }
        self.formats.insert(key, format.clone());
        Ok(format)
    }

    fn text(&mut self, area: Area, text: &str, size: f32, weight: Weight, rgb: u32) -> Result<()> {
        let wide: Vec<u16> = text.encode_utf16().collect();
        let r = rect(area);
        let (width, height) = ((r.right - r.left).max(1.0), (r.bottom - r.top).max(1.0));
        let mut format = self.format(size, weight)?;
        let mut metrics = DWRITE_TEXT_METRICS::default();
        unsafe {
            self.fonts
                .CreateTextLayout(&wide, &format, f32::MAX, height)?
                .GetMetrics(&mut metrics)
        }?;
        let needed = metrics.widthIncludingTrailingWhitespace.max(1.0);
        if needed > width * 0.96 {
            format = self.format(size * width * 0.94 / needed, weight)?;
        }
        let put = |by: f32, paint: Paint| unsafe {
            let at = D2D_RECT_F {
                left: r.left + by,
                top: r.top + by,
                right: r.right + by,
                bottom: r.bottom + by,
            };
            self.context.DrawText(
                &wide,
                &format,
                &at,
                self.brush(paint),
                D2D1_DRAW_TEXT_OPTIONS_NONE,
                DWRITE_MEASURING_MODE_NATURAL,
            );
        };
        // Light text gets a soft edge against a light patch behind it.
        if engine::scene::face::is_light(rgb) {
            put(
                height * 0.02,
                Paint {
                    rgb: 0,
                    alpha: 0.30,
                },
            );
        }
        put(0.0, Paint { rgb, alpha: 1.0 });
        Ok(())
    }
}
