//! Scales decoded frames on the graphics card, and knows which part goes where.

use std::mem::ManuallyDrop;

use engine::pause::Area;
use engine::{Fit, fit_rects};
use windows::Win32::Foundation::{HMODULE, RECT};
use windows::Win32::Graphics::Direct3D::D3D_DRIVER_TYPE_HARDWARE;
use windows::Win32::Graphics::Direct3D11::*;
use windows::Win32::Graphics::Dxgi::Common::DXGI_RATIONAL;
use windows::Win32::Graphics::Dxgi::*;
use windows::core::{Error, Interface, Result};

use crate::source::{Colours, Frame, Look, Turn};

/// A device that can decode. Its driver keeps about 160 MB of the decoder's
/// memory until the device itself is gone.
pub(crate) fn create_device() -> Result<ID3D11Device> {
    let device = new_device(D3D11_CREATE_DEVICE_BGRA_SUPPORT | D3D11_CREATE_DEVICE_VIDEO_SUPPORT)?;
    // The decoder uses the device from its own threads.
    let _ = unsafe {
        device
            .cast::<ID3D11Multithread>()?
            .SetMultithreadProtected(true)
    };
    Ok(device)
}

pub(crate) fn new_device(flags: D3D11_CREATE_DEVICE_FLAG) -> Result<ID3D11Device> {
    let mut device = None;
    unsafe {
        D3D11CreateDevice(
            None,
            D3D_DRIVER_TYPE_HARDWARE,
            HMODULE::default(),
            flags,
            None,
            D3D11_SDK_VERSION,
            Some(&mut device),
            None,
            None,
        )?;
    }
    Ok(device.expect("created above"))
}

/// Whether a driver reset, a removed card or similar made the device useless.
pub(crate) fn is_lost(device: Option<&ID3D11Device>, error: Option<&Error>) -> bool {
    let codes = [
        DXGI_ERROR_DEVICE_REMOVED,
        DXGI_ERROR_DEVICE_RESET,
        DXGI_ERROR_DEVICE_HUNG,
        DXGI_ERROR_DRIVER_INTERNAL_ERROR,
    ];
    error.is_some_and(|e| codes.contains(&e.code()))
        || device.is_some_and(|d| unsafe { d.GetDeviceRemovedReason() }.is_err())
}

/// Where a surface is, and how the picture is laid out there.
#[derive(Debug, Clone, Copy, PartialEq)]
pub(crate) struct Placement {
    /// The surface, in screen pixels.
    pub area: Area,
    pub fit: Fit,
    /// The whole area one picture is spread over, if it is more than `area`.
    pub span: Option<Area>,
}

pub(crate) fn size_of(a: Area) -> (u32, u32) {
    let side = |from: i32, to: i32| (i64::from(to) - i64::from(from)).max(0) as u32;
    (side(a.left, a.right), side(a.top, a.bottom))
}

/// Cuts one axis to what lies within `0..limit`. Takes the source and target
/// ranges of the whole picture, and returns those of the part inside.
fn cut(source: (i32, i32), target: (i64, i64), limit: u32) -> Option<((i32, i32), (i32, i32))> {
    let (from, to) = (target.0.max(0), target.1.min(i64::from(limit)));
    if from >= to {
        return None;
    }
    let (length, target_length) = (i64::from(source.1 - source.0), target.1 - target.0);
    // Rounds to the nearest source pixel.
    let map = |t: i64| ((t - target.0) * length * 2 + target_length) / (target_length * 2);
    // Strong enlargement must not leave an empty source.
    let first = map(from).min(length - 1);
    let last = map(to).max(first + 1);
    let source = (source.0 + first as i32, source.0 + last as i32);
    Some((source, (from as i32, to as i32)))
}

/// The part of the upright picture this surface shows, and where in the
/// surface. `None` if it shows nothing but background.
fn parts(picture: (u32, u32), p: &Placement) -> Option<(Area, Area)> {
    let whole = p.span.unwrap_or(p.area);
    let (source, target) = fit_rects(p.fit, picture, size_of(whole));
    let (width, height) = size_of(p.area);
    // From the corner of the whole area to that of this surface.
    let across = |x: i32| i64::from(x) + i64::from(whole.left) - i64::from(p.area.left);
    let down = |y: i32| i64::from(y) + i64::from(whole.top) - i64::from(p.area.top);
    let (from_x, to_x) = cut(
        (source.left, source.right),
        (across(target.left), across(target.right)),
        width,
    )?;
    let (from_y, to_y) = cut(
        (source.top, source.bottom),
        (down(target.top), down(target.bottom)),
        height,
    )?;
    let area = |x: (i32, i32), y: (i32, i32)| Area {
        left: x.0,
        top: y.0,
        right: x.1,
        bottom: y.1,
    };
    Some((area(from_x, from_y), area(to_x, to_y)))
}

/// Finds an area of the upright picture in the stored one.
fn stored_part(upright: Area, look: &Look) -> Area {
    let (w, h) = size_of(look.visible);
    let (w, h) = (w as i32, h as i32);
    let Area {
        left,
        top,
        right,
        bottom,
    } = upright;
    let (left, top, right, bottom) = match look.turn {
        Turn::None => (left, top, right, bottom),
        Turn::Quarter => (top, h - right, bottom, h - left),
        Turn::Half => (w - right, h - bottom, w - left, h - top),
        Turn::ThreeQuarters => (w - bottom, left, w - top, right),
    };
    let (x, y) = (look.visible.left, look.visible.top);
    Area {
        left: x + left,
        top: y + top,
        right: x + right,
        bottom: y + bottom,
    }
}

fn rect(a: Area) -> RECT {
    RECT {
        left: a.left,
        top: a.top,
        right: a.right,
        bottom: a.bottom,
    }
}

/// Turns frames of one texture size into pictures of one output size.
pub(crate) struct Scaler {
    video_device: ID3D11VideoDevice,
    context: ID3D11VideoContext,
    enumerator: ID3D11VideoProcessorEnumerator,
    processor: ID3D11VideoProcessor,
    pub input: (u32, u32),
    /// What the processor is set up for.
    set_for: Option<(Look, Placement)>,
    has_picture: bool,
    device: ID3D11Device,
}

impl Scaler {
    pub fn new(device: &ID3D11Device, input: (u32, u32), output: (u32, u32)) -> Result<Self> {
        let rate = DXGI_RATIONAL {
            Numerator: 30,
            Denominator: 1,
        };
        unsafe {
            let video_device: ID3D11VideoDevice = device.cast()?;
            let enumerator = video_device.CreateVideoProcessorEnumerator(
                &D3D11_VIDEO_PROCESSOR_CONTENT_DESC {
                    InputFrameFormat: D3D11_VIDEO_FRAME_FORMAT_PROGRESSIVE,
                    InputFrameRate: rate,
                    InputWidth: input.0,
                    InputHeight: input.1,
                    OutputFrameRate: rate,
                    OutputWidth: output.0,
                    OutputHeight: output.1,
                    Usage: D3D11_VIDEO_USAGE_PLAYBACK_NORMAL,
                },
            )?;
            Ok(Scaler {
                processor: video_device.CreateVideoProcessor(&enumerator, 0)?,
                context: device.GetImmediateContext()?.cast()?,
                video_device,
                enumerator,
                input,
                set_for: None,
                has_picture: false,
                device: device.clone(),
            })
        }
    }

    pub fn output_view(&self, target: &ID3D11Texture2D) -> Result<ID3D11VideoProcessorOutputView> {
        let desc = D3D11_VIDEO_PROCESSOR_OUTPUT_VIEW_DESC {
            ViewDimension: D3D11_VPOV_DIMENSION_TEXTURE2D,
            ..Default::default()
        };
        let mut view = None;
        unsafe {
            self.video_device.CreateVideoProcessorOutputView(
                target,
                &self.enumerator,
                &desc,
                Some(&mut view),
            )?;
        }
        Ok(view.expect("created above"))
    }

    /// Tells the processor which part goes where, and how to read colours.
    fn set_up(&mut self, look: &Look, placement: &Placement) {
        let parts = parts(look.size(), placement);
        let colour = |bits| D3D11_VIDEO_PROCESSOR_COLOR_SPACE { _bitfield: bits };
        // Bit 2 chooses BT.709. Bits 4 and 5 are the range of the numbers:
        // 1 for 16 to 235, 2 for 0 to 255.
        let input = match look.colours {
            Colours::Rgb => 2 << 4,
            Colours::Yuv { bt709, full_range } => {
                u32::from(bt709) << 2 | (1 + u32::from(full_range)) << 4
            }
        };
        let rotation = match look.turn {
            Turn::None => D3D11_VIDEO_PROCESSOR_ROTATION_IDENTITY,
            Turn::Quarter => D3D11_VIDEO_PROCESSOR_ROTATION_90,
            Turn::Half => D3D11_VIDEO_PROCESSOR_ROTATION_180,
            Turn::ThreeQuarters => D3D11_VIDEO_PROCESSOR_ROTATION_270,
        };
        let (context, processor) = (&self.context, &self.processor);
        unsafe {
            context.VideoProcessorSetStreamColorSpace(processor, 0, &colour(input));
            context.VideoProcessorSetOutputColorSpace(processor, &colour(2 << 4));
            context.VideoProcessorSetStreamRotation(processor, 0, true, rotation);
            if let Some((source, target)) = parts {
                // The source is given in the picture as it is stored.
                let source = rect(stored_part(source, look));
                let target = rect(target);
                context.VideoProcessorSetStreamSourceRect(processor, 0, true, Some(&source));
                context.VideoProcessorSetStreamDestRect(processor, 0, true, Some(&target));
            }
        }
        self.has_picture = parts.is_some();
        self.set_for = Some((*look, *placement));
    }

    /// Makes everything black. The video processor could do this too, but that
    /// crashed here with a picture switched off.
    fn clear(&self, output: &ID3D11VideoProcessorOutputView) -> Result<()> {
        unsafe {
            let target = output.GetResource()?;
            let mut view = None;
            self.device
                .CreateRenderTargetView(&target, None, Some(&mut view))?;
            let view = view.expect("created above");
            let context = self.device.GetImmediateContext()?;
            context.ClearRenderTargetView(&view, &[0.0, 0.0, 0.0, 1.0]);
        }
        Ok(())
    }

    pub fn draw(
        &mut self,
        frame: &Frame,
        placement: &Placement,
        output: &ID3D11VideoProcessorOutputView,
    ) -> Result<()> {
        if self.set_for != Some((frame.look, *placement)) {
            self.set_up(&frame.look, placement);
        }
        if !self.has_picture {
            return self.clear(output);
        }
        let desc = D3D11_VIDEO_PROCESSOR_INPUT_VIEW_DESC {
            FourCC: 0,
            ViewDimension: D3D11_VPIV_DIMENSION_TEXTURE2D,
            Anonymous: D3D11_VIDEO_PROCESSOR_INPUT_VIEW_DESC_0 {
                Texture2D: D3D11_TEX2D_VPIV {
                    MipSlice: 0,
                    ArraySlice: frame.slice,
                },
            },
        };
        let mut input = None;
        unsafe {
            self.video_device.CreateVideoProcessorInputView(
                &frame.texture,
                &self.enumerator,
                &desc,
                Some(&mut input),
            )?;
            let mut stream = D3D11_VIDEO_PROCESSOR_STREAM {
                Enable: true.into(),
                pInputSurface: ManuallyDrop::new(input),
                ..Default::default()
            };
            let streams = std::slice::from_ref(&stream);
            let result = self
                .context
                .VideoProcessorBlt(&self.processor, output, 0, streams);
            // The struct does not release its view by itself.
            ManuallyDrop::drop(&mut stream.pInputSurface);
            result
        }
    }
}

pub(crate) fn texture_size(texture: &ID3D11Texture2D) -> (u32, u32) {
    let mut desc = D3D11_TEXTURE2D_DESC::default();
    unsafe { texture.GetDesc(&mut desc) };
    (desc.Width, desc.Height)
}

#[cfg(test)]
pub(crate) mod tests {
    use super::*;
    use crate::test_support::*;
    use windows::Win32::Graphics::Dxgi::Common::{DXGI_FORMAT, DXGI_SAMPLE_DESC};

    fn placed(area: Area, fit: Fit, span: Option<Area>) -> Placement {
        Placement { area, fit, span }
    }

    /// Draws a frame the way a window would get it, and returns the pixels.
    pub fn draw(device: &ID3D11Device, frame: &Frame, p: &Placement) -> Vec<[u8; 4]> {
        let size = size_of(p.area);
        let pink = vec![[200, 0, 200, 255]; (size.0 * size.1) as usize];
        let target = bgra_texture(device, size, &pink);
        let mut scaler = Scaler::new(device, texture_size(&frame.texture), size).unwrap();
        let view = scaler.output_view(&target).unwrap();
        scaler.draw(frame, p, &view).unwrap();
        read_pixels(device, &target)
    }

    #[test]
    fn one_surface_follows_the_fit() {
        // Not at the origin of the screen, like most second displays.
        let screen = area(-1000, 500, 0, 1500);
        let fill = parts((4000, 1000), &placed(screen, Fit::Fill, None));
        let contain = parts((4000, 1000), &placed(screen, Fit::Contain, None));
        assert_eq!(
            fill,
            Some((area(1500, 0, 2500, 1000), area(0, 0, 1000, 1000)))
        );
        assert_eq!(
            contain,
            Some((area(0, 0, 4000, 1000), area(0, 375, 1000, 625)))
        );
    }

    #[test]
    fn span_gives_each_surface_its_own_part() {
        let span = Some(area(-1920, 0, 1920, 1080));
        let left = placed(area(-1920, 0, 0, 1080), Fit::Fill, span);
        let right = placed(area(0, 0, 1920, 1080), Fit::Fill, span);
        // Twice the size of the span, so each gets half of it.
        let whole = area(0, 0, 1920, 1080);
        let video = (7680, 2160);
        assert_eq!(parts(video, &left), Some((area(0, 0, 3840, 2160), whole)));
        assert_eq!(
            parts(video, &right),
            Some((area(3840, 0, 7680, 2160), whole))
        );
    }

    #[test]
    fn span_with_displays_of_different_heights() {
        let span = Some(area(0, 0, 3000, 1000));
        let low = placed(area(2000, 250, 3000, 750), Fit::Stretch, span);
        assert_eq!(
            parts((300, 100), &low),
            Some((area(200, 25, 300, 75), area(0, 0, 1000, 500)))
        );
    }

    #[test]
    fn span_leaves_bars_where_the_picture_ends() {
        // The picture fills x 1000..2000 of the span.
        let span = Some(area(0, 0, 3000, 1000));
        let at = |left, right| placed(area(left, 0, right, 1000), Fit::Contain, span);
        let picture = (500, 500);
        assert_eq!(parts(picture, &at(0, 1000)), None);
        assert_eq!(
            parts(picture, &at(0, 1500)),
            Some((area(0, 0, 250, 500), area(1000, 0, 1500, 1000)))
        );
        assert_eq!(
            parts(picture, &at(1500, 3000)),
            Some((area(250, 0, 500, 500), area(0, 0, 500, 1000)))
        );
    }

    #[test]
    fn extreme_enlargement_keeps_a_pixel() {
        let span = Some(area(0, 0, 6000, 1000));
        for left in [0, 2000, 5999] {
            let p = placed(area(left, 0, left + 1, 1000), Fit::Stretch, span);
            let (source, _) = parts((2, 2), &p).unwrap();
            assert!(source.left < source.right && source.right <= 2);
        }
    }

    /// A 4x2 stored picture surrounded by padding, in one colour per pixel.
    fn turned(turn: Turn) -> Look {
        Look {
            visible: area(10, 20, 14, 22),
            turn,
            colours: Colours::Rgb,
        }
    }

    #[test]
    fn upright_areas_are_found_in_the_stored_picture() {
        let top_left = area(0, 0, 1, 1);
        // Turned clockwise, the bottom left corner comes to the top left.
        for (turn, stored) in [
            (Turn::None, area(10, 20, 11, 21)),
            (Turn::Quarter, area(10, 21, 11, 22)),
            (Turn::Half, area(13, 21, 14, 22)),
            (Turn::ThreeQuarters, area(13, 20, 14, 21)),
        ] {
            assert_eq!(stored_part(top_left, &turned(turn)), stored, "{turn:?}");
            let (w, h) = turned(turn).size();
            let whole = area(0, 0, w as i32, h as i32);
            assert_eq!(stored_part(whole, &turned(turn)), turned(turn).visible);
        }
    }

    const RED: [u8; 4] = [0, 0, 255, 255];
    const GREEN: [u8; 4] = [0, 255, 0, 255];
    const BLUE: [u8; 4] = [255, 0, 0, 255];
    const WHITE: [u8; 4] = [255, 255, 255, 255];
    const BLACK: [u8; 4] = [0, 0, 0, 255];
    const GREY: [u8; 4] = [128, 128, 128, 255];

    fn near(a: [u8; 4], b: [u8; 4]) -> bool {
        (0..3).all(|i| a[i].abs_diff(b[i]) < 12)
    }

    /// 64x32 with red, green, blue and white quarters and 16 grey pixels of
    /// padding on every side.
    fn quarters(device: &ID3D11Device, turn: Turn) -> Frame {
        let mut pixels = Vec::new();
        for y in 0..64 {
            for x in 0..96 {
                let inside = (16..80).contains(&x) && (16..48).contains(&y);
                pixels.push(match (inside, x < 48, y < 32) {
                    (false, ..) => GREY,
                    (_, true, true) => RED,
                    (_, false, true) => GREEN,
                    (_, true, false) => BLUE,
                    (_, false, false) => WHITE,
                });
            }
        }
        let look = Look {
            visible: area(16, 16, 80, 48),
            turn,
            colours: Colours::Rgb,
        };
        Frame::new(bgra_texture(device, (96, 64), &pixels), 0, None, look)
    }

    /// The pixel at a fraction of the output, in eighths.
    fn at(pixels: &[[u8; 4]], size: (u32, u32), x: u32, y: u32) -> [u8; 4] {
        pixels[(size.1 * y / 8 * size.0 + size.0 * x / 8) as usize]
    }

    #[test]
    fn pictures_are_turned_clockwise_without_their_padding() {
        let device = create_device().unwrap();
        for (turn, size, expected) in [
            (Turn::None, (128, 64), [RED, GREEN, BLUE, WHITE]),
            (Turn::Quarter, (64, 128), [BLUE, RED, WHITE, GREEN]),
            (Turn::Half, (128, 64), [WHITE, BLUE, GREEN, RED]),
            (Turn::ThreeQuarters, (64, 128), [GREEN, WHITE, RED, BLUE]),
        ] {
            let target = area(0, 0, size.0 as i32, size.1 as i32);
            let frame = quarters(&device, turn);
            let pixels = draw(&device, &frame, &placed(target, Fit::Stretch, None));
            for (i, (x, y)) in [(2, 2), (6, 2), (2, 6), (6, 6)].into_iter().enumerate() {
                let found = at(&pixels, size, x, y);
                assert!(near(found, expected[i]), "{turn:?} {i}: {found:?}");
            }
            // The corner would be grey if padding leaked in.
            assert!(near(pixels[0], expected[0]), "{turn:?}: {:?}", pixels[0]);
        }
    }

    #[test]
    fn bars_are_black() {
        let device = create_device().unwrap();
        let frame = quarters(&device, Turn::None);
        let p = placed(area(0, 0, 64, 128), Fit::Contain, None);
        let pixels = draw(&device, &frame, &p);
        assert!(near(at(&pixels, (64, 128), 4, 1), BLACK));
        assert!(near(at(&pixels, (64, 128), 4, 7), BLACK));
        assert!(near(at(&pixels, (64, 128), 2, 3), RED));

        // A surface beside the picture is black altogether.
        let beside = placed(area(0, 0, 64, 64), Fit::Contain, Some(area(0, 0, 640, 64)));
        assert!(
            draw(&device, &frame, &beside)
                .iter()
                .all(|p| near(*p, BLACK))
        );
    }

    #[test]
    fn a_turned_span_shows_the_right_half() {
        let device = create_device().unwrap();
        let frame = quarters(&device, Turn::Quarter);
        let span = Some(area(0, 0, 128, 64));
        let p = placed(area(64, 0, 128, 64), Fit::Stretch, span);
        let pixels = draw(&device, &frame, &p);
        assert!(near(at(&pixels, (64, 64), 4, 2), RED));
        assert!(near(at(&pixels, (64, 64), 4, 6), GREEN));
    }

    fn yuv_frame(device: &ID3D11Device, yuv: [u8; 3], colours: Colours) -> Frame {
        let mut data = vec![yuv[0]; 64 * 64];
        data.extend([yuv[1], yuv[2]].repeat(64 * 64 / 4));
        let texture = nv12_texture(device, (64, 64), &data);
        let look = Look {
            visible: area(0, 0, 64, 64),
            turn: Turn::None,
            colours,
        };
        Frame::new(texture, 0, None, look)
    }

    fn nv12_texture(device: &ID3D11Device, size: (u32, u32), data: &[u8]) -> ID3D11Texture2D {
        let desc = D3D11_TEXTURE2D_DESC {
            Width: size.0,
            Height: size.1,
            MipLevels: 1,
            ArraySize: 1,
            Format: DXGI_FORMAT(103),
            SampleDesc: DXGI_SAMPLE_DESC {
                Count: 1,
                Quality: 0,
            },
            BindFlags: D3D11_BIND_RENDER_TARGET.0 as u32,
            ..Default::default()
        };
        let data = D3D11_SUBRESOURCE_DATA {
            pSysMem: data.as_ptr().cast(),
            SysMemPitch: size.0,
            SysMemSlicePitch: 0,
        };
        let mut texture = None;
        unsafe { device.CreateTexture2D(&desc, Some(&data), Some(&mut texture)) }.unwrap();
        texture.unwrap()
    }

    #[test]
    fn colour_rules_of_the_file_are_used() {
        let device = create_device().unwrap();
        let yuv = |bt709, full_range| Colours::Yuv { bt709, full_range };
        // The same numbers mean different colours, worked out by hand from
        // the two standards.
        for (numbers, colours, expected) in [
            ([81, 90, 240], yuv(false, false), [0, 0, 254, 255]),
            ([63, 102, 240], yuv(true, false), [0, 0, 255, 255]),
            ([16, 128, 128], yuv(true, false), BLACK),
            ([235, 128, 128], yuv(true, false), WHITE),
            ([16, 128, 128], yuv(true, true), [16, 16, 16, 255]),
            ([81, 90, 240], yuv(true, false), [0, 25, 255, 255]),
        ] {
            let frame = yuv_frame(&device, numbers, colours);
            let p = placed(area(0, 0, 64, 64), Fit::Fill, None);
            let found = draw(&device, &frame, &p)[64 * 32 + 32];
            let close = (0..3).all(|i| found[i].abs_diff(expected[i]) < 8);
            assert!(close, "{numbers:?} {colours:?}: {found:?}");
        }
    }
}
