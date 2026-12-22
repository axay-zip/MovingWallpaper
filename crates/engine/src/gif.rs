//! Reads a GIF, one frame at a time, straight from the file. The picture is
//! kept in ordinary memory, because a GIF frame only changes part of it.

use std::fs::File;
use std::io::{self, Read, Seek, SeekFrom};
use std::num::NonZeroU64;
use std::path::{Path, PathBuf};

use crate::Media;
use ::gif::{ColorOutput, DecodeOptions, Decoder, DecodingError, DisposalMethod, MemoryLimit};

/// A GIF is a slideshow of small pictures, so this is far above any real one:
/// 8K UHD. Beyond it, a single canvas takes more than 130 MB.
const MAX_PIXELS: u64 = 33_177_600;
/// What the decoder may take for the extra blocks of a file, such as colour
/// profiles. The pictures themselves do not count: they go into a buffer made
/// here.
const EXTRAS_LIMIT: u64 = 16 << 20;
/// The longest side a texture may have.
const MAX_SIDE: u32 = 16_384;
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

/// Why a GIF cannot be played.
#[derive(Debug, Clone, PartialEq)]
pub struct Problem {
    /// A plain sentence for the person.
    pub text: String,
    /// What went wrong, for the log.
    pub cause: Option<String>,
    /// The system's own error number, if the file could not be read.
    pub os: Option<i32>,
}

impl Problem {
    fn new(text: impl Into<String>) -> Self {
        Problem {
            text: text.into(),
            cause: None,
            os: None,
        }
    }
}

pub type Result<T> = std::result::Result<T, Problem>;

fn no_memory() -> Problem {
    Problem::new(NO_MEMORY)
}

fn problem(text: &str, why: impl std::fmt::Display) -> Problem {
    Problem {
        cause: Some(why.to_string()),
        ..Problem::new(text)
    }
}

fn file_problem(e: &io::Error) -> Problem {
    let text = match e.kind() {
        io::ErrorKind::NotFound => "The file was not found",
        _ => "This GIF could not be opened",
    };
    Problem {
        os: e.raw_os_error(),
        ..problem(text, e)
    }
}

/// Whether the file starts with the GIF signature, whatever its name is.
pub fn is_gif(path: &Path) -> bool {
    let Ok(mut file) = File::open(path) else {
        return false;
    };
    let mut start = [0; 6];
    file.read_exact(&mut start).is_ok() && is_signature(&start)
}

/// What a GIF is: its size, and its speed from the first picture's delay.
pub fn describe(path: &Path) -> std::result::Result<Media, String> {
    const DAMAGED: &str = "This GIF is damaged";
    let file = File::open(path).map_err(|e| file_problem(&e).text)?;
    let file_bytes = file.metadata().map_err(|e| file_problem(&e).text)?.len();
    let mut options = DecodeOptions::new();
    options.set_color_output(ColorOutput::Indexed);
    let mut decoder = options.read_info(file).map_err(|_| DAMAGED.to_string())?;
    let (width, height) = (u32::from(decoder.width()), u32::from(decoder.height()));
    // In hundredths of a second. Browsers show a delay of 0 or 1 as 10.
    let delay = match decoder.next_frame_info() {
        Ok(Some(frame)) => frame.delay,
        _ => return Err(NO_PICTURES.into()),
    };
    let delay = if delay <= 1 { 10 } else { delay };
    Ok(Media {
        width,
        height,
        fps: 100.0 / f32::from(delay),
        codec: "gif".into(),
        ten_bit: false,
        file_bytes,
        kind: "gif".into(),
    })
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
    if width.max(height) > MAX_SIDE {
        return Err(too_large());
    }
    if u64::from(width) * u64::from(height) > MAX_PIXELS {
        return Err(too_large());
    }
    Ok(())
}

/// A part of the canvas. Left and top are in, right and bottom are out.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Rect {
    pub left: u32,
    pub top: u32,
    pub right: u32,
    pub bottom: u32,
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
    /// What has changed since it was last taken.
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
        // Whoever shows it starts from all of it.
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

/// When a picture is shown, in 100-nanosecond units.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Shown {
    /// From the start of the file.
    pub time: i64,
    pub length: i64,
}

/// When the picture after this one is due, in seconds on the same clock as
/// `due` and `now`. `length` is in 100-nanosecond units.
pub fn next_due(due: f64, length: i64, speed: f32, now: f64) -> f64 {
    let length = length as f64 / 10_000_000.0 / f64::from(speed.max(0.01));
    (due + length).max(now)
}

/// The pictures of a GIF file.
pub struct Reader {
    path: PathBuf,
    /// `None` once the end, or the first damage, has been reached.
    decoder: Option<Decoder<File>>,
    canvas: Canvas,
    /// The palette entries of the frame being read. Kept for the next one.
    indices: Vec<u8>,
    /// When the next frame is due, from the start of the file.
    time: i64,
    /// Frames of this pass that were whole.
    frames: u32,
    damage: Option<String>,
}

impl Reader {
    pub fn open(path: &Path) -> Result<Self> {
        let mut file = File::open(path).map_err(|e| file_problem(&e))?;
        let size = read_size(&mut file)?;
        // Before anything of that size exists.
        check_gif_size(size.0, size.1).map_err(Problem::new)?;
        let decoder = decoder(file)?;
        Ok(Reader {
            path: path.to_owned(),
            decoder: Some(decoder),
            canvas: Canvas::new(size)?,
            indices: Vec::new(),
            time: 0,
            frames: 0,
            damage: None,
        })
    }

    pub fn size(&self) -> (u32, u32) {
        self.canvas.size
    }

    /// The whole picture as it is now: blue, green, red and 255, row by row.
    pub fn pixels(&self) -> &[u8] {
        &self.canvas.pixels
    }

    /// The part that has changed since this was last asked.
    pub fn take_changed(&mut self) -> Option<Rect> {
        self.canvas.dirty.take()
    }

    /// Why this pass ended early, if the file is damaged.
    pub fn take_damage(&mut self) -> Option<String> {
        self.damage.take()
    }

    /// The end of the file, or what stands in for it. The first frame has to
    /// exist, but later damage only shortens the GIF.
    fn end(&mut self, why: Option<String>) -> Result<Option<Shown>> {
        self.decoder = None;
        match (self.frames, why) {
            (0, Some(why)) => Err(problem(DAMAGED, why)),
            (0, None) => Err(problem(NO_PICTURES, "the file has no frames")),
            (_, why) => {
                self.damage = why;
                Ok(None)
            }
        }
    }

    /// Puts the next frame onto the picture. `None` at the end of the file.
    #[allow(clippy::should_implement_trait)]
    pub fn next(&mut self) -> Result<Option<Shown>> {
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
        self.time = self.time.saturating_add(length);
        self.frames += 1;
        Ok(Some(Shown { time, length }))
    }

    /// The next frame, from the start again after the last one.
    pub fn next_looped(&mut self) -> Result<Shown> {
        loop {
            if let Some(shown) = self.next()? {
                return Ok(shown);
            }
            // A file whose every pass is empty fails in `next`.
            self.rewind()?;
        }
    }

    /// The frame that is up at `at`, or the first one if the file is shorter.
    /// For a reader that has just been opened.
    pub fn frame_at(&mut self, at: i64) -> Result<Shown> {
        while let Some(shown) = self.next()? {
            if shown.time.saturating_add(shown.length) > at {
                return Ok(shown);
            }
        }
        self.rewind()?;
        self.next_looped()
    }

    /// Back to the first frame.
    pub fn rewind(&mut self) -> Result<()> {
        let mut file = File::open(&self.path).map_err(|e| file_problem(&e))?;
        let size = read_size(&mut file)?;
        if size != self.canvas.size {
            return Err(problem(DAMAGED, "the file has changed"));
        }
        self.decoder = Some(decoder(file)?);
        self.canvas.clear();
        self.time = 0;
        self.frames = 0;
        self.damage = None;
        Ok(())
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
        io::ErrorKind::UnexpectedEof => Problem::new(NOT_A_GIF),
        _ => file_problem(&e),
    })?;
    if !is_signature(&header[..6]) {
        return Err(Problem::new(NOT_A_GIF));
    }
    file.seek(SeekFrom::Start(0))
        .map_err(|e| file_problem(&e))?;
    let side = |at: usize| u32::from(u16::from_le_bytes([header[at], header[at + 1]]));
    Ok((side(6), side(8)))
}

fn decoder(file: File) -> Result<Decoder<File>> {
    let mut options = DecodeOptions::new();
    options.set_color_output(ColorOutput::Indexed);
    if let Some(bytes) = NonZeroU64::new(EXTRAS_LIMIT) {
        options.set_memory_limit(MemoryLimit::Bytes(bytes));
    }
    options.read_info(file).map_err(|e| problem(DAMAGED, e))
}

#[cfg(test)]
mod tests;
