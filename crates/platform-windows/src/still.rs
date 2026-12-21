//! Makes a picture file from a video or GIF, for the normal background.

use std::ffi::OsString;
use std::fs;
use std::path::Path;

use engine::Fit;
use engine::pause::Area;
use windows::Win32::Foundation::{E_FAIL, GENERIC_WRITE};
use windows::Win32::Graphics::Direct3D11::*;
use windows::Win32::Graphics::Dxgi::Common::{DXGI_FORMAT_B8G8R8A8_UNORM, DXGI_SAMPLE_DESC};
use windows::Win32::Graphics::Imaging::*;
use windows::Win32::System::Com::{CLSCTX_INPROC_SERVER, CoCreateInstance};
use windows::core::{Error, HSTRING};

use crate::background::pick_still;
use crate::render::{Placement, Scaler, create_device, texture_size};
use crate::session::open_file;
use crate::source::{Failure, Frame, NO_PICTURES, Result};
use crate::video::MediaRuntime;

/// The longer side of the picture, at most.
const MAX_SIDE: u32 = 3840;
/// How far to look for a picture that is not black. In 100-nanosecond units.
const SEARCH_TIME: i64 = 100_000_000;
const SEARCH_FRAMES: usize = 300;
/// Enough to judge the brightness.
const SMALL: (u32, u32) = (128, 72);

const NOT_WRITTEN: &str = "The still could not be saved";

/// Writes the first picture that is not almost black to `out`, as a JPEG.
///
/// Takes up to a few seconds, so call it on a worker thread. Everything is
/// freed when it returns. If it fails, `out` is as it was before. The error is
/// a plain sentence for the person using the app.
pub fn make_still(media: &Path, out: &Path) -> std::result::Result<(), String> {
    write_still(media, out, MAX_SIDE).map_err(|failure| {
        tracing::warn!(cause = ?failure.cause, "cannot make a still: {}", failure.text);
        failure.text
    })
}

/// The same picture as `make_still`, with its longer side at most
/// `max_side`, for the settings window's tiles. Never made larger.
pub fn make_thumbnail(media: &Path, out: &Path, max_side: u32) -> std::result::Result<(), String> {
    write_still(media, out, max_side.max(1)).map_err(|failure| {
        tracing::warn!(cause = ?failure.cause, "cannot make a thumbnail: {}", failure.text);
        failure.text
    })
}

/// A picture of a scene as it looks now, as a JPEG with its longer side at
/// most `max_side`: for the still background and the settings window's tiles.
pub fn make_scene_picture(
    setup: crate::scene::SceneSetup,
    out: &Path,
    max_side: u32,
) -> std::result::Result<(), String> {
    let write = || -> Result<()> {
        // Starts COM, which the picture encoder needs; left last.
        let _runtime = MediaRuntime::start()?;
        let device = create_device()?;
        let world = crate::scene::RealWorld::default();
        let mut source = crate::scene::SceneSource::new(&device, setup, world)?;
        use crate::source::FrameSource;
        let frame = source.next()?.ok_or_else(|| Failure::new(NO_PICTURES))?;
        let picture = draw(
            &device,
            &mut None,
            &frame,
            limited(frame.look.size(), max_side.max(1)),
        )?;
        save(&picture, out)
    };
    write().map_err(|failure| {
        tracing::warn!(cause = ?failure.cause, "cannot draw a scene: {}", failure.text);
        failure.text
    })
}

fn write_still(media: &Path, out: &Path, max_side: u32) -> Result<()> {
    // First, so that it is left last.
    let _runtime = MediaRuntime::start()?;
    let device = create_device()?;
    let result = find_picture(media, &device, max_side).and_then(|picture| save(&picture, out));
    // The driver frees memory later than asked. This hurries it.
    if let Ok(context) = unsafe { device.GetImmediateContext() } {
        unsafe {
            context.ClearState();
            context.Flush();
        }
    }
    result
}

/// BGRA, row by row.
struct Picture {
    size: (u32, u32),
    pixels: Vec<u8>,
}

fn find_picture(media: &Path, device: &ID3D11Device, max_side: u32) -> Result<Picture> {
    let mut source = open_file(media, device)?;
    let mut small = None;
    // The frame being looked at, and a copy of the first in case all are dark.
    let mut last: Option<Frame> = None;
    let mut first: Option<(i64, Picture)> = None;
    let mut failure = None;
    let frames = std::iter::from_fn(|| {
        // The source may draw the next picture into the same texture.
        last = None;
        let mut step = || -> Result<Option<(i64, f32)>> {
            let Some(frame) = source.next()? else {
                return Ok(None);
            };
            let start = first.as_ref().map_or(frame.time, |(time, _)| *time);
            if frame.time.saturating_sub(start) >= SEARCH_TIME {
                return Ok(None);
            }
            let brightness = brightness(&draw(device, &mut small, &frame, SMALL)?);
            if first.is_none() {
                let picture = draw(
                    device,
                    &mut None,
                    &frame,
                    limited(frame.look.size(), max_side),
                )?;
                first = Some((frame.time, picture));
            }
            let time = frame.time;
            last = Some(frame);
            Ok(Some((time, brightness)))
        };
        step().unwrap_or_else(|e| {
            failure = Some(e);
            None
        })
    });
    let picked = pick_still(frames.take(SEARCH_FRAMES));
    match (last, first) {
        // The search stopped at this one.
        (Some(frame), Some((time, _))) if frame.time == picked && picked != time => draw(
            device,
            &mut None,
            &frame,
            limited(frame.look.size(), max_side),
        ),
        // Damage after the first picture does not matter.
        (_, Some((_, picture))) => Ok(picture),
        (_, None) => Err(failure.unwrap_or_else(|| Failure::new(NO_PICTURES))),
    }
}

/// The size of the still: that of the upright picture, if it is not too large.
fn limited(size: (u32, u32), max_side: u32) -> (u32, u32) {
    let longer = size.0.max(size.1);
    if longer <= max_side {
        return size;
    }
    let side = |side: u32| {
        let scaled = u64::from(side) * u64::from(max_side) + u64::from(longer / 2);
        ((scaled / u64::from(longer)) as u32).max(1)
    };
    (side(size.0), side(size.1))
}

/// Mean brightness of a picture, from 0 to 1.
fn brightness(picture: &Picture) -> f32 {
    let (pixels, _) = picture.pixels.as_chunks::<4>();
    let sum: u64 = pixels
        .iter()
        .map(|[blue, green, red, _]| {
            // The weights of BT.709, in ten-thousandths.
            u64::from(*red) * 2126 + u64::from(*green) * 7152 + u64::from(*blue) * 722
        })
        .sum();
    sum as f32 / (pixels.len().max(1) as f32 * 255.0 * 10_000.0)
}

/// Draws upright pictures of one size into memory that can be read.
struct Printer {
    scaler: Scaler,
    target: ID3D11Texture2D,
    readable: ID3D11Texture2D,
}

/// The whole frame in this size. `printer` is kept for the next one.
fn draw(
    device: &ID3D11Device,
    printer: &mut Option<Printer>,
    frame: &Frame,
    size: (u32, u32),
) -> Result<Picture> {
    let input = texture_size(&frame.texture);
    let printer = match printer.take().filter(|p| p.scaler.input == input) {
        Some(kept) => printer.insert(kept),
        None => printer.insert(Printer {
            scaler: Scaler::new(device, input, size)?,
            target: texture(device, size, false)?,
            readable: texture(device, size, true)?,
        }),
    };
    let placement = Placement {
        area: Area {
            left: 0,
            top: 0,
            right: size.0 as i32,
            bottom: size.1 as i32,
        },
        // The shape is right already, but for rounding.
        fit: Fit::Stretch,
        span: None,
    };
    let view = printer.scaler.output_view(&printer.target)?;
    printer.scaler.draw(frame, &placement, &view)?;

    let row = size.0 as usize * 4;
    let mut pixels = Vec::with_capacity(row * size.1 as usize);
    unsafe {
        let context = device.GetImmediateContext()?;
        context.CopyResource(&printer.readable, &printer.target);
        let mut mapped = D3D11_MAPPED_SUBRESOURCE::default();
        context.Map(&printer.readable, 0, D3D11_MAP_READ, 0, Some(&mut mapped))?;
        for y in 0..size.1 as usize {
            // SAFETY: the texture has `size.1` rows of `RowPitch` bytes, each
            // with room for `size.0` pixels.
            let start = mapped.pData.cast::<u8>().add(y * mapped.RowPitch as usize);
            pixels.extend_from_slice(std::slice::from_raw_parts(start, row));
        }
        context.Unmap(&printer.readable, 0);
    }
    Ok(Picture { size, pixels })
}

fn texture(
    device: &ID3D11Device,
    size: (u32, u32),
    readable: bool,
) -> windows::core::Result<ID3D11Texture2D> {
    let (usage, bind, access) = if readable {
        (D3D11_USAGE_STAGING, 0, D3D11_CPU_ACCESS_READ.0)
    } else {
        (D3D11_USAGE_DEFAULT, D3D11_BIND_RENDER_TARGET.0, 0)
    };
    let desc = D3D11_TEXTURE2D_DESC {
        Width: size.0,
        Height: size.1,
        MipLevels: 1,
        ArraySize: 1,
        Format: DXGI_FORMAT_B8G8R8A8_UNORM,
        SampleDesc: DXGI_SAMPLE_DESC {
            Count: 1,
            Quality: 0,
        },
        Usage: usage,
        BindFlags: bind as u32,
        CPUAccessFlags: access as u32,
        ..Default::default()
    };
    let mut texture = None;
    unsafe { device.CreateTexture2D(&desc, None, Some(&mut texture))? };
    Ok(texture.expect("created above"))
}

/// Writes a temporary file first, so that there is never half a picture.
fn save(picture: &Picture, out: &Path) -> Result<()> {
    let mut name: OsString = out.file_name().unwrap_or_default().to_owned();
    name.push(".tmp");
    let temporary = out.with_file_name(name);
    let result = encode(picture, &temporary).and_then(|()| {
        let file = fs::OpenOptions::new().write(true).open(&temporary)?;
        file.sync_all()?;
        drop(file);
        fs::rename(&temporary, out)?;
        Ok(())
    });
    result.map_err(|cause| {
        let _ = fs::remove_file(&temporary);
        Failure {
            cause: Some(cause),
            ..Failure::new(NOT_WRITTEN)
        }
    })
}

fn encode(picture: &Picture, file: &Path) -> windows::core::Result<()> {
    let (width, height) = picture.size;
    // JPEG has no transparency.
    let (pixels, _) = picture.pixels.as_chunks::<4>();
    let bgr: Vec<u8> = pixels
        .iter()
        .flat_map(|[b, g, r, _]| [*b, *g, *r])
        .collect();
    unsafe {
        let wic: IWICImagingFactory =
            CoCreateInstance(&CLSID_WICImagingFactory, None, CLSCTX_INPROC_SERVER)?;
        let stream = wic.CreateStream()?;
        stream.InitializeFromFilename(&HSTRING::from(file), GENERIC_WRITE.0)?;
        let encoder = wic.CreateEncoder(&GUID_ContainerFormatJpeg, std::ptr::null())?;
        encoder.Initialize(&stream, WICBitmapEncoderNoCache)?;
        let mut frame = None;
        encoder.CreateNewFrame(&mut frame, std::ptr::null_mut())?;
        let frame = frame.ok_or_else(Error::empty)?;
        frame.Initialize(None)?;
        frame.SetSize(width, height)?;
        let mut format = GUID_WICPixelFormat24bppBGR;
        frame.SetPixelFormat(&mut format)?;
        if format != GUID_WICPixelFormat24bppBGR {
            return Err(Error::new(E_FAIL, "the encoder wants another format"));
        }
        frame.WritePixels(height, width * 3, &bgr)?;
        frame.Commit()?;
        encoder.Commit()
    }
}

#[cfg(test)]
mod tests;
