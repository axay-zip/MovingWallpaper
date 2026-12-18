//! Plays a GIF.
//!
//! Only one frame is decoded at a time, straight from the file. The picture
//! is kept in ordinary memory, because a GIF frame only changes part of it,
//! and is copied to one texture on the graphics card.

use std::fs::File;
use std::io::{self, Read, Seek, SeekFrom};
use std::num::NonZeroU64;
use std::path::{Path, PathBuf};

use ::gif::{ColorOutput, DecodeOptions, Decoder, DecodingError, DisposalMethod, MemoryLimit};
use engine::pause::Area;
use windows::Win32::Foundation::{E_FAIL, ERROR_FILE_NOT_FOUND, ERROR_PATH_NOT_FOUND, WIN32_ERROR};
use windows::Win32::Graphics::Direct3D11::*;
use windows::Win32::Graphics::Dxgi::Common::{DXGI_FORMAT_B8G8R8A8_UNORM, DXGI_SAMPLE_DESC};
use windows::core::Error;

use crate::source::{
    Colours, FILE_MISSING, Failure, Frame, FrameSource, Look, Result, Turn, check_size, log_name,
};

/// A GIF is a slideshow of small pictures, so this is far above any real one:
/// 8K UHD. Beyond it, a single canvas takes more than 130 MB.
const MAX_PIXELS: u64 = 33_177_600;
/// What the decoder may take for the extra blocks of a file, such as colour
/// profiles. The pictures themselves do not count: they go into a buffer made
/// here.
const EXTRAS_LIMIT: u64 = 16 << 20;
/// A frame may have this many pixels at least, whatever the canvas. Lets a
/// frame that is larger than a small canvas be clipped instead of refused.
const MIN_FRAME_PIXELS: usize = 1 << 20;
/// 100-nanosecond units, like all times of a source.
const MS: i64 = 10_000;

const DAMAGED: &str = "This GIF is damaged";
const NO_PICTURES: &str = "This GIF has no pictures";
const NO_MEMORY: &str = "There is not enough memory to play this GIF";
const NOT_A_GIF: &str = "This file is not a GIF";
/// Transparent pixels show this.
const BLACK: [u8; 4] = [0, 0, 0, 255];

/// Whether the file starts with the GIF signature, whatever its name is.
pub fn is_gif(path: &Path) -> bool {
    let Ok(mut file) = File::open(path) else {
        return false;
    };
    let mut start = [0; 6];
    file.read_exact(&mut start).is_ok() && is_signature(&start)
}

fn is_signature(start: &[u8]) -> bool {
    start == b"GIF87a" || start == b"GIF89a"
}

/// Refuses a canvas that would take absurd amounts of memory. Call it with
/// the size the file claims, before anything is allocated for it.
fn check_gif_size(width: u32, height: u32) -> std::result::Result<(), String> {
    if width == 0 || height == 0 {
        return Err(NO_PICTURES.into());
    }
    let too_large = || format!("This GIF is too large ({width} x {height})");
    // The general limit of every source first.
    check_size(width, height).map_err(|_| too_large())?;
    if u64::from(width) * u64::from(height) > MAX_PIXELS {
        return Err(too_large());
    }
    Ok(())
}

/// A part of the canvas. Left and top are in, right and bottom are out.
#[derive(Debug, Clone, Copy, PartialEq)]
struct Rect {
    left: u32,
    top: u32,
    right: u32,
    bottom: u32,
}

impl Rect {
    fn union(self, other: Rect) -> Rect {
        Rect {
            left: self.left.min(other.left),
            top: self.top.min(other.top),
            right: self.right.max(other.right),
            bottom: self.bottom.max(other.bottom),
        }
    }
}

/// One frame of the file, ready to be put onto the canvas.
struct Picture<'a> {
    left: u16,
    top: u16,
    width: u16,
    height: u16,
    dispose: DisposalMethod,
    transparent: Option<u8>,
    interlaced: bool,
    /// Palette entries, row by row.
    indices: &'a [u8],
    /// The colour of each entry, as the canvas holds it.
    colours: &'a [[u8; 4]; 256],
}

/// What the picture looks like now, and what is needed to go on from there.
struct Canvas {
    size: (u32, u32),
    /// BGRA.
    pixels: Vec<u8>,
    /// How the part under the frame that asked to be undone looked before it,
    /// row by row without the rest. Made when the first frame wants it.
    previous: Option<Vec<u8>>,
    /// What to do with the frame that is on the canvas, before the next one.
    disposal: Option<(DisposalMethod, Option<Rect>)>,
    /// What has changed since the texture was filled.
    dirty: Option<Rect>,
}

impl Canvas {
    /// Black. Fails if there is no memory, instead of aborting.
    fn new(size: (u32, u32)) -> Result<Self> {
        let pixels = size.0 as usize * size.1 as usize * 4;
        let mut bytes = Vec::new();
        bytes.try_reserve_exact(pixels).map_err(|_| no_memory())?;
        bytes.resize(pixels, 0);
        let mut canvas = Canvas {
            size,
            pixels: bytes,
            previous: None,
            disposal: None,
            dirty: None,
        };
        canvas.clear();
        // The texture is made from it.
        canvas.dirty = None;
        Ok(canvas)
    }

    fn whole(&self) -> Rect {
        Rect {
            left: 0,
            top: 0,
            right: self.size.0,
            bottom: self.size.1,
        }
    }

    /// Back to the beginning of the file.
    fn clear(&mut self) {
        let whole = self.whole();
        fill(&mut self.pixels, self.size.0, whole);
        self.disposal = None;
        self.dirty = Some(whole);
    }

    /// The part of the frame that is on the canvas, if any of it is.
    fn clip(&self, frame: &Picture<'_>) -> Option<Rect> {
        let (left, top) = (u32::from(frame.left), u32::from(frame.top));
        let rect = Rect {
            left,
            top,
            right: (left + u32::from(frame.width)).min(self.size.0),
            bottom: (top + u32::from(frame.height)).min(self.size.1),
        };
        (rect.left < rect.right && rect.top < rect.bottom).then_some(rect)
    }

    fn touch(&mut self, rect: Rect) {
        self.dirty = Some(self.dirty.map_or(rect, |dirty| dirty.union(rect)));
    }

    /// Puts the frame onto the canvas, after undoing the one before it.
    fn paint(&mut self, frame: &Picture<'_>) -> Result<()> {
        match self.disposal.take() {
            Some((DisposalMethod::Background, Some(rect))) => {
                // Browsers clear to transparent and not to the colour the file
                // names, and so does this: nothing is behind the picture.
                fill(&mut self.pixels, self.size.0, rect);
                self.touch(rect);
            }
            Some((DisposalMethod::Previous, Some(rect))) => self.restore(rect),
            _ => {}
        }
        let rect = self.clip(frame);
        if let (DisposalMethod::Previous, Some(rect)) = (frame.dispose, rect) {
            self.save(rect)?;
        }
        if let Some(rect) = rect {
            self.blit(frame, rect);
            self.touch(rect);
        }
        self.disposal = Some((frame.dispose, rect));
        Ok(())
    }

    /// Remembers what is under the rectangle.
    fn save(&mut self, rect: Rect) -> Result<()> {
        let width = self.size.0 as usize;
        let (left, right) = (rect.left as usize * 4, rect.right as usize * 4);
        let previous = self.previous.get_or_insert_with(Vec::new);
        previous.clear();
        previous
            .try_reserve((right - left) * (rect.bottom - rect.top) as usize)
            .map_err(|_| no_memory())?;
        for y in rect.top as usize..rect.bottom as usize {
            previous.extend_from_slice(&self.pixels[y * width * 4 + left..y * width * 4 + right]);
        }
        Ok(())
    }

    /// Puts back what `save` remembered.
    fn restore(&mut self, rect: Rect) {
        let width = self.size.0 as usize;
        let (left, right) = (rect.left as usize * 4, rect.right as usize * 4);
        if let Some(previous) = &self.previous {
            let rows = previous.chunks_exact(right - left);
            for (y, saved) in (rect.top as usize..rect.bottom as usize).zip(rows) {
                self.pixels[y * width * 4 + left..y * width * 4 + right].copy_from_slice(saved);
            }
            self.touch(rect);
        }
    }

    /// Copies the pixels of the frame that are not transparent.
    fn blit(&mut self, frame: &Picture<'_>, rect: Rect) {
        let canvas_width = self.size.0 as usize;
        let across = (rect.right - rect.left) as usize;
        let skipped = rect.left as usize - usize::from(frame.left);
        for y in rect.top as usize..rect.bottom as usize {
            let row = y - usize::from(frame.top);
            let row = if frame.interlaced {
                stored_row(row, usize::from(frame.height))
            } else {
                row
            };
            let start = row * usize::from(frame.width) + skipped;
            let source = &frame.indices[start..][..across];
            let at = (y * canvas_width + rect.left as usize) * 4;
            let target = &mut self.pixels[at..][..across * 4];
            for (pixel, index) in target.as_chunks_mut::<4>().0.iter_mut().zip(source) {
                if Some(*index) != frame.transparent {
                    *pixel = frame.colours[usize::from(*index)];
                }
            }
        }
    }
}

/// Where in the stored data the row of the picture is. An interlaced frame
/// stores every 8th row from 0, then every 8th from 4, every 4th from 2 and
/// every 2nd from 1 (GIF89a, appendix E).
fn stored_row(row: usize, height: usize) -> usize {
    // How many rows each pass has.
    let in_pass = |start: usize, step: usize| height.saturating_sub(start).div_ceil(step);
    let (first, second, third) = (in_pass(0, 8), in_pass(4, 8), in_pass(2, 4));
    match row % 8 {
        0 => row / 8,
        4 => first + row / 8,
        2 | 6 => first + second + row / 4,
        _ => first + second + third + row / 2,
    }
}

fn fill(pixels: &mut [u8], width: u32, rect: Rect) {
    let width = width as usize;
    for y in rect.top as usize..rect.bottom as usize {
        let row = &mut pixels[(y * width + rect.left as usize) * 4..]
            [..(rect.right - rect.left) as usize * 4];
        row.as_chunks_mut::<4>().0.fill(BLACK);
    }
}

fn no_memory() -> Failure {
    Failure::new(NO_MEMORY)
}

/// A failure that carries what went wrong for the log. Without a cause the
/// player could not tell a vanished file from a damaged one.
fn failure(text: &str, why: impl std::fmt::Display) -> Failure {
    Failure {
        cause: Some(Error::new(E_FAIL, why.to_string())),
        ..Failure::new(text)
    }
}

fn file_failure(e: &io::Error) -> Failure {
    let code = e
        .raw_os_error()
        .map(|code| WIN32_ERROR(code as u32).to_hresult());
    let missing = [ERROR_FILE_NOT_FOUND, ERROR_PATH_NOT_FOUND].map(|e| e.to_hresult());
    let text = match code {
        Some(code) if missing.contains(&code) => FILE_MISSING,
        _ => "This GIF could not be opened",
    };
    Failure {
        cause: Some(Error::from_hresult(code.unwrap_or(E_FAIL))),
        ..Failure::new(text)
    }
}

/// The pictures of a GIF file.
pub struct Gif {
    path: PathBuf,
    /// `None` once the end, or the first damage, has been reached.
    decoder: Option<Decoder<File>>,
    canvas: Canvas,
    /// The palette entries of the frame being read. Kept for the next one.
    indices: Vec<u8>,
    texture: ID3D11Texture2D,
    /// Where the card is given what changed.
    staging: ID3D11Texture2D,
    device: ID3D11Device,
    /// When the next frame is due, from the start of the file.
    time: i64,
    /// Frames of this pass that were whole.
    frames: u32,
    /// Pictures before this time are only decoded, for the player skips them.
    show_from: i64,
    #[cfg(test)]
    uploads: u32,
}

impl Gif {
    pub fn open(path: &Path, device: &ID3D11Device) -> Result<Self> {
        let mut file = File::open(path).map_err(|e| file_failure(&e))?;
        let size = read_size(&mut file)?;
        // Before anything of that size exists.
        check_gif_size(size.0, size.1).map_err(Failure::new)?;
        let decoder = decoder(file)?;
        let canvas = Canvas::new(size)?;
        let (texture, staging) = create_textures(device, &canvas)?;
        Ok(Gif {
            path: path.to_owned(),
            decoder: Some(decoder),
            canvas,
            indices: Vec::new(),
            texture,
            staging,
            device: device.clone(),
            time: 0,
            frames: 0,
            show_from: 0,
            #[cfg(test)]
            uploads: 0,
        })
    }

    /// Copies what has changed to the card.
    ///
    /// Goes through a texture of its own that is written to. Handing the
    /// pixels to `UpdateSubresource` instead made the process keep about 400
    /// MB at 1080p, in the driver, for as long as it played.
    fn upload(&mut self) -> Result<()> {
        let Some(dirty) = self.canvas.dirty.take() else {
            return Ok(());
        };
        #[cfg(test)]
        {
            self.uploads += 1;
        }
        let pitch = self.canvas.size.0 as usize * 4;
        let (left, right) = (dirty.left as usize * 4, dirty.right as usize * 4);
        let part = D3D11_BOX {
            left: dirty.left,
            top: dirty.top,
            front: 0,
            right: dirty.right,
            bottom: dirty.bottom,
            back: 1,
        };
        unsafe {
            let context = self.device.GetImmediateContext()?;
            let mut mapped = D3D11_MAPPED_SUBRESOURCE::default();
            context.Map(&self.staging, 0, D3D11_MAP_WRITE, 0, Some(&mut mapped))?;
            let rows = dirty.top as usize..dirty.bottom as usize;
            for y in rows {
                let from = &self.canvas.pixels[y * pitch + left..y * pitch + right];
                // SAFETY: the texture has as many rows of `RowPitch` bytes as
                // the canvas, and each row has room for the canvas's width.
                let to = mapped
                    .pData
                    .cast::<u8>()
                    .add(y * mapped.RowPitch as usize + left);
                std::ptr::copy_nonoverlapping(from.as_ptr(), to, from.len());
            }
            context.Unmap(&self.staging, 0);
            let (x, y) = (dirty.left, dirty.top);
            context.CopySubresourceRegion(&self.texture, 0, x, y, 0, &self.staging, 0, Some(&part));
        }
        Ok(())
    }

    /// The end of the file, or what stands in for it. The first frame has to
    /// exist, but later damage only shortens the GIF.
    fn end(&mut self, why: Option<String>) -> Result<Option<Frame>> {
        self.decoder = None;
        match (self.frames, why) {
            (0, Some(why)) => Err(failure(DAMAGED, why)),
            (0, None) => Err(failure(NO_PICTURES, "the file has no frames")),
            (_, why) => {
                if let Some(why) = why {
                    tracing::debug!(file = log_name(&self.path), %why, "damaged GIF, playing what there is");
                }
                Ok(None)
            }
        }
    }
}

impl FrameSource for Gif {
    fn size(&self) -> (u32, u32) {
        self.canvas.size
    }

    fn next(&mut self) -> Result<Option<Frame>> {
        let (info, interlaced) = loop {
            let Some(decoder) = &mut self.decoder else {
                return Ok(None);
            };
            let info = match decoder.next_frame_info() {
                Ok(Some(info)) => info,
                Ok(None) => return self.end(None),
                // Frames that cannot be shown are left out, as browsers do.
                Err(e) if lacks_palette(&e) => continue,
                Err(e) => return self.end(Some(e.to_string())),
            };
            if info.width == 0 || info.height == 0 {
                continue;
            }
            break (
                (info.left, info.top, info.width, info.height),
                info.interlaced,
            );
        };
        let Some(decoder) = &mut self.decoder else {
            return Ok(None);
        };
        let (left, top, width, height) = info;
        let (dispose, transparent, delay) = decoder
            .current_frame_info()
            .map_or((DisposalMethod::Any, None, 0), |i| {
                (i.dispose, i.transparent, i.delay)
            });
        // What a frame claims is checked before a buffer is made for it.
        let wanted = usize::from(width) * usize::from(height);
        let canvas_pixels = self.canvas.size.0 as usize * self.canvas.size.1 as usize;
        if wanted > canvas_pixels.max(MIN_FRAME_PIXELS) {
            return self.end(Some("a frame is too large".into()));
        }
        self.indices.clear();
        self.indices.try_reserve(wanted).map_err(|_| no_memory())?;
        self.indices.resize(wanted, 0);
        let mut colours = [BLACK; 256];
        // `read_into_buffer` fails on valid interlaced files, so these are
        // read whole and put in order here.
        let read = if interlaced {
            match decoder.fill_buffer(&mut self.indices) {
                Ok(true) => Ok(()),
                Ok(false) => Err("image truncated".to_string()),
                Err(e) => Err(e.to_string()),
            }
        } else {
            decoder
                .read_into_buffer(&mut self.indices)
                .map_err(|e| e.to_string())
        }
        .and_then(|()| {
            let palette = decoder.palette().map_err(|e| e.to_string())?;
            colours_of(palette, &mut colours);
            Ok(())
        });
        if let Err(why) = read {
            return self.end(Some(why));
        }
        let length = length_of(delay);
        let picture = Picture {
            left,
            top,
            width,
            height,
            dispose,
            transparent,
            interlaced,
            indices: &self.indices,
            colours: &colours,
        };
        self.canvas.paint(&picture)?;
        let time = self.time;
        if time >= self.show_from {
            self.upload()?;
        }
        self.time = self.time.saturating_add(length);
        self.frames += 1;
        let (width, height) = self.canvas.size;
        let look = Look {
            visible: Area {
                left: 0,
                top: 0,
                right: width as i32,
                bottom: height as i32,
            },
            turn: Turn::None,
            colours: Colours::Rgb,
        };
        Ok(Some(Frame::new(
            self.texture.clone(),
            time,
            Some(length),
            look,
        )))
    }

    /// Always goes back to the start, whatever `t` is. The player skips the
    /// frames before `t`, as it does after a seek in a video. They are decoded
    /// and put on the canvas, but not sent to the card: the first one from `t`
    /// on takes all that has changed with it.
    fn seek(&mut self, t: i64) -> Result<()> {
        let mut file = File::open(&self.path).map_err(|e| file_failure(&e))?;
        let size = read_size(&mut file)?;
        if size != self.canvas.size {
            return Err(failure(DAMAGED, "the file has changed"));
        }
        self.decoder = Some(decoder(file)?);
        self.canvas.clear();
        self.time = 0;
        self.frames = 0;
        self.show_from = t;
        Ok(())
    }

    fn hardware(&self) -> bool {
        false
    }
}

/// Whether the decoder refused a frame for having no colours at all.
fn lacks_palette(e: &DecodingError) -> bool {
    matches!(e, DecodingError::Format(_)) && e.to_string().contains("no color table")
}

/// Turns a palette of red, green and blue into the colours of the canvas.
/// What lies beyond the palette stays black.
fn colours_of(palette: &[u8], colours: &mut [[u8; 4]; 256]) {
    for (colour, rgb) in colours.iter_mut().zip(palette.as_chunks::<3>().0) {
        *colour = [rgb[2], rgb[1], rgb[0], 255];
    }
}

/// How long a frame stays, in 100-nanosecond units. The file counts in
/// hundredths of a second. Like web browsers, 0 and 10 ms are taken for 100,
/// as those are what programs write when they mean "as fast as you can".
fn length_of(delay: u16) -> i64 {
    let ms = i64::from(delay) * 10;
    (if ms <= 10 { 100 } else { ms }) * MS
}

/// The size of the canvas, from the first bytes of the file. Leaves the file
/// at its start.
fn read_size(file: &mut File) -> Result<(u32, u32)> {
    let mut header = [0; 10];
    file.read_exact(&mut header).map_err(|e| match e.kind() {
        io::ErrorKind::UnexpectedEof => Failure::new(NOT_A_GIF),
        _ => file_failure(&e),
    })?;
    if !is_signature(&header[..6]) {
        return Err(Failure::new(NOT_A_GIF));
    }
    file.seek(SeekFrom::Start(0))
        .map_err(|e| file_failure(&e))?;
    let side = |at: usize| u32::from(u16::from_le_bytes([header[at], header[at + 1]]));
    Ok((side(6), side(8)))
}

fn decoder(file: File) -> Result<Decoder<File>> {
    let mut options = DecodeOptions::new();
    options.set_color_output(ColorOutput::Indexed);
    if let Some(bytes) = NonZeroU64::new(EXTRAS_LIMIT) {
        options.set_memory_limit(MemoryLimit::Bytes(bytes));
    }
    options.read_info(file).map_err(|e| failure(DAMAGED, e))
}

/// The texture that is drawn from, and one to write to that it is copied from.
fn create_textures(
    device: &ID3D11Device,
    canvas: &Canvas,
) -> Result<(ID3D11Texture2D, ID3D11Texture2D)> {
    // No bind flags: the scaler reads it like the frames of a video.
    let desc = D3D11_TEXTURE2D_DESC {
        Width: canvas.size.0,
        Height: canvas.size.1,
        MipLevels: 1,
        ArraySize: 1,
        Format: DXGI_FORMAT_B8G8R8A8_UNORM,
        SampleDesc: DXGI_SAMPLE_DESC {
            Count: 1,
            Quality: 0,
        },
        Usage: D3D11_USAGE_DEFAULT,
        ..Default::default()
    };
    let writable = D3D11_TEXTURE2D_DESC {
        Usage: D3D11_USAGE_STAGING,
        CPUAccessFlags: D3D11_CPU_ACCESS_WRITE.0 as u32,
        ..desc
    };
    let data = D3D11_SUBRESOURCE_DATA {
        pSysMem: canvas.pixels.as_ptr().cast(),
        SysMemPitch: canvas.size.0 * 4,
        SysMemSlicePitch: 0,
    };
    let (mut texture, mut staging) = (None, None);
    unsafe {
        device.CreateTexture2D(&desc, Some(&data), Some(&mut texture))?;
        device.CreateTexture2D(&writable, None, Some(&mut staging))?;
    }
    Ok((
        texture.expect("created above"),
        staging.expect("created above"),
    ))
}

#[cfg(test)]
mod tests;
