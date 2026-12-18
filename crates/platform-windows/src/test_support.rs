//! Shared by the tests: hidden windows, small generated videos, and reading
//! back what was drawn.

use std::path::Path;

use engine::pause::Area;
use windows::Win32::Foundation::*;
use windows::Win32::Graphics::Direct3D11::*;
use windows::Win32::Graphics::Dxgi::Common::*;
use windows::Win32::Media::MediaFoundation::*;
use windows::Win32::UI::WindowsAndMessaging::*;
use windows::core::{GUID, HSTRING, PCWSTR, Result, w};

use crate::{Surface, enable_dpi_awareness};

pub fn area(left: i32, top: i32, right: i32, bottom: i32) -> Area {
    Area {
        left,
        top,
        right,
        bottom,
    }
}

/// Children of a window that is never shown, so they stay invisible even
/// after a session has shown them.
pub struct HiddenWindows {
    parent: HWND,
    pub surfaces: Vec<Surface>,
}

impl HiddenWindows {
    pub fn new(areas: &[Area]) -> Self {
        enable_dpi_awareness().unwrap();
        let parent = window(w!("STATIC"), WS_POPUP, None, area(0, 0, 6000, 3000));
        let mut windows = HiddenWindows {
            parent,
            surfaces: Vec::new(),
        };
        areas.iter().for_each(|a| windows.add(*a));
        windows
    }

    /// `count` windows of 64x36 side by side.
    pub fn row(count: i32) -> Self {
        let areas: Vec<_> = (0..count)
            .map(|i| area(i * 64, 0, i * 64 + 64, 36))
            .collect();
        Self::new(&areas)
    }

    pub fn add(&mut self, area: Area) {
        let class = crate::desktop::SURFACE_CLASS;
        self.add_window(class, WS_CHILD | WS_DISABLED, area);
    }

    /// A shown window that is no surface, as if Windows had used the number
    /// of a vanished surface again.
    pub fn add_foreign(&mut self, area: Area) {
        self.add_window(w!("STATIC"), WS_CHILD | WS_VISIBLE, area);
    }

    fn add_window(&mut self, class: PCWSTR, style: WINDOW_STYLE, area: Area) {
        let hwnd = window(class, style, Some(self.parent), area);
        // Windows uses old numbers again.
        crate::screen::history::forget(hwnd.0 as isize);
        self.surfaces.push(Surface {
            display: self.surfaces.len().to_string(),
            hwnd: hwnd.0 as isize,
        });
    }

    fn hwnd(&self, index: usize) -> HWND {
        HWND(self.surfaces[index].hwnd as *mut _)
    }

    pub fn destroy(&self, index: usize) {
        unsafe { DestroyWindow(self.hwnd(index)) }.unwrap();
    }

    pub fn place(&self, index: usize, a: Area) {
        let flags = SWP_NOZORDER | SWP_NOACTIVATE;
        let (width, height) = (a.right - a.left, a.bottom - a.top);
        unsafe { SetWindowPos(self.hwnd(index), None, a.left, a.top, width, height, flags) }
            .unwrap();
    }

    /// Whether the window would be visible if its parent were. Handles the
    /// waiting messages first, as a window thread would.
    pub fn is_shown(&self, index: usize) -> bool {
        let mut message = MSG::default();
        unsafe {
            while PeekMessageW(&mut message, None, 0, 0, PM_REMOVE).as_bool() {
                DispatchMessageW(&message);
            }
            assert!(!IsWindowVisible(self.hwnd(index)).as_bool());
            GetWindowLongPtrW(self.hwnd(index), GWL_STYLE) as u32 & WS_VISIBLE.0 != 0
        }
    }
}

impl Drop for HiddenWindows {
    fn drop(&mut self) {
        let _ = unsafe { DestroyWindow(self.parent) };
    }
}

fn window(class: PCWSTR, style: WINDOW_STYLE, parent: Option<HWND>, a: Area) -> HWND {
    let (width, height) = (a.right - a.left, a.bottom - a.top);
    let module = crate::desktop::register_surface_class().unwrap();
    unsafe {
        CreateWindowExW(
            WS_EX_NOACTIVATE,
            class,
            None,
            style,
            a.left,
            a.top,
            width,
            height,
            parent,
            None,
            Some(module),
            None,
        )
    }
    .unwrap()
}

pub struct Clip {
    pub size: (u32, u32),
    pub frames: u32,
    pub codec: GUID,
    /// NV12 or P010.
    pub input: GUID,
    /// Extra facts written into the file, such as a rotation.
    pub facts: Vec<(GUID, u32)>,
}

pub const CLIP_FPS: u32 = 30;

impl Clip {
    pub fn h264(size: (u32, u32), frames: u32) -> Self {
        Clip {
            size,
            frames,
            codec: MFVideoFormat_H264,
            input: MFVideoFormat_NV12,
            facts: Vec::new(),
        }
    }

    pub fn with(mut self, fact: GUID, value: u32) -> Self {
        self.facts.push((fact, value));
        self
    }

    /// States how colours are stored. Files hold these facts only together.
    pub fn with_colours(
        self,
        curve: MFVideoTransferFunction,
        matrix: MFVideoTransferMatrix,
        range: MFNominalRange,
    ) -> Self {
        self.with(MF_MT_TRANSFER_FUNCTION, curve.0 as u32)
            .with(MF_MT_YUV_MATRIX, matrix.0 as u32)
            .with(MF_MT_VIDEO_NOMINAL_RANGE, range.0 as u32)
            .with(MF_MT_VIDEO_PRIMARIES, MFVideoPrimaries_BT709.0 as u32)
    }

    fn media_type(&self, subtype: &GUID) -> Result<IMFMediaType> {
        let pair = |a: u32, b: u32| u64::from(a) << 32 | u64::from(b);
        unsafe {
            let t = MFCreateMediaType()?;
            t.SetGUID(&MF_MT_MAJOR_TYPE, &MFMediaType_Video)?;
            t.SetGUID(&MF_MT_SUBTYPE, subtype)?;
            let progressive = MFVideoInterlace_Progressive.0 as u32;
            t.SetUINT32(&MF_MT_INTERLACE_MODE, progressive)?;
            t.SetUINT64(&MF_MT_FRAME_SIZE, pair(self.size.0, self.size.1))?;
            t.SetUINT64(&MF_MT_FRAME_RATE, pair(CLIP_FPS, 1))?;
            t.SetUINT64(&MF_MT_PIXEL_ASPECT_RATIO, pair(1, 1))?;
            for (fact, value) in &self.facts {
                t.SetUINT32(fact, *value)?;
            }
            Ok(t)
        }
    }

    /// Writes a still picture whose quarters have four brightnesses, see
    /// `QUARTERS`. Colour is neutral. Media Foundation must be started.
    pub fn write(&self, path: &Path) -> Result<()> {
        let (width, height) = self.size;
        let deep = self.input == MFVideoFormat_P010;
        let mut picture = Vec::new();
        for y in 0..height {
            for x in 0..width {
                let right = usize::from(x >= width / 2);
                let below = usize::from(y >= height / 2);
                push(&mut picture, QUARTERS[below * 2 + right], deep);
            }
        }
        for _ in 0..width * height / 2 {
            push(&mut picture, 128, deep);
        }
        unsafe {
            let mut attributes = None;
            MFCreateAttributes(&mut attributes, 1)?;
            let attributes = attributes.expect("created above");
            // Only H.264 and WMV have an encoder in Windows itself.
            let card = ![MFVideoFormat_H264, MFVideoFormat_WMV3].contains(&self.codec);
            attributes.SetUINT32(&MF_READWRITE_ENABLE_HARDWARE_TRANSFORMS, card.into())?;
            let writer = MFCreateSinkWriterFromURL(&HSTRING::from(path), None, &attributes)?;
            let output = self.media_type(&self.codec)?;
            output.SetUINT32(&MF_MT_AVG_BITRATE, 4_000_000)?;
            if deep {
                output.SetUINT32(
                    &MF_MT_VIDEO_PROFILE,
                    eAVEncH265VProfile_Main_420_10.0 as u32,
                )?;
            }
            let stream = writer.AddStream(&output)?;
            writer.SetInputMediaType(stream, &self.media_type(&self.input)?, None)?;
            writer.BeginWriting()?;
            let length = picture.len() as u32;
            for frame in 0..self.frames {
                let buffer = MFCreateMemoryBuffer(length)?;
                let mut data = std::ptr::null_mut();
                buffer.Lock(&mut data, None, None)?;
                // SAFETY: the locked buffer holds `length` bytes until Unlock.
                std::slice::from_raw_parts_mut(data, picture.len()).copy_from_slice(&picture);
                buffer.Unlock()?;
                buffer.SetCurrentLength(length)?;
                let sample = MFCreateSample()?;
                sample.AddBuffer(&buffer)?;
                sample.SetSampleTime(frame_time(frame))?;
                sample.SetSampleDuration(frame_time(frame + 1) - frame_time(frame))?;
                writer.WriteSample(stream, &sample)?;
            }
            writer.Finalize()
        }
    }
}

/// Brightness of the quarters: top left, top right, bottom left, bottom right.
pub const QUARTERS: [u8; 4] = [40, 90, 140, 200];

fn push(picture: &mut Vec<u8>, value: u8, deep: bool) {
    if deep {
        picture.push(0);
    }
    picture.push(value);
}

pub fn frame_time(frame: u32) -> i64 {
    i64::from(frame) * 10_000_000 / i64::from(CLIP_FPS)
}

/// Writes the turn into an MP4 file the way phones do: as the matrix that
/// moves the picture to its place, in the track's header.
pub fn turn_file(path: &Path, degrees: u32, size: (u32, u32)) {
    let (w, h) = (size.0 as i32, size.1 as i32);
    // Where the x and y directions go, and the offset that brings the picture
    // back to the positive side.
    let [a, b, c, d, x, y] = match degrees {
        90 => [0, 1, -1, 0, h, 0],
        180 => [-1, 0, 0, -1, w, h],
        270 => [0, -1, 1, 0, 0, w],
        _ => panic!("{degrees}"),
    };
    let fixed = |v: i32| v << 16;
    let matrix = |m: [i32; 9]| m.map(i32::to_be_bytes).concat();
    let one = 1 << 30;
    let plain = matrix([fixed(1), 0, 0, 0, fixed(1), 0, 0, 0, one]);
    let turned = [
        fixed(a),
        fixed(b),
        0,
        fixed(c),
        fixed(d),
        0,
        fixed(x),
        fixed(y),
        one,
    ];

    let mut bytes = std::fs::read(path).unwrap();
    let find = |bytes: &[u8], what: &[u8], from: usize| {
        (from..bytes.len() - what.len())
            .find(|i| bytes[*i..].starts_with(what))
            .unwrap()
    };
    let header = find(&bytes, b"tkhd", 0);
    let at = find(&bytes, &plain, header);
    assert!(at < header + 100);
    bytes[at..at + plain.len()].copy_from_slice(&matrix(turned));
    std::fs::write(path, bytes).unwrap();
}

/// Replaces every copy of a pattern in a file by one of the same length.
pub fn patch(path: &Path, from: &[u8], to: &[u8]) {
    assert_eq!(from.len(), to.len());
    let mut bytes = std::fs::read(path).unwrap();
    let mut found = 0;
    for i in 0..=bytes.len() - from.len() {
        if bytes[i..].starts_with(from) {
            bytes[i..i + to.len()].copy_from_slice(to);
            found += 1;
        }
    }
    assert!(found > 0);
    std::fs::write(path, bytes).unwrap();
}

/// Sets the length of every frame in an MP4 file, in the file's own units.
pub fn set_frame_lengths(path: &Path, length: u32) {
    let mut bytes = std::fs::read(path).unwrap();
    let table = (0..bytes.len() - 4)
        .find(|i| bytes[*i..].starts_with(b"stts"))
        .unwrap();
    // After the name: version, number of entries, then pairs of a count and a
    // length.
    let number = u32::from_be_bytes(bytes[table + 8..table + 12].try_into().unwrap());
    for entry in 0..number as usize {
        let at = table + 12 + entry * 8 + 4;
        bytes[at..at + 4].copy_from_slice(&length.to_be_bytes());
    }
    std::fs::write(path, bytes).unwrap();
}

pub fn bgra_texture(
    device: &ID3D11Device,
    size: (u32, u32),
    pixels: &[[u8; 4]],
) -> ID3D11Texture2D {
    assert_eq!(pixels.len() as u32, size.0 * size.1);
    let data = D3D11_SUBRESOURCE_DATA {
        pSysMem: pixels.as_ptr().cast(),
        SysMemPitch: size.0 * 4,
        SysMemSlicePitch: 0,
    };
    let mut texture = None;
    unsafe {
        let desc = texture_desc(size, DXGI_FORMAT_B8G8R8A8_UNORM, D3D11_BIND_RENDER_TARGET);
        device.CreateTexture2D(&desc, Some(&data), Some(&mut texture))
    }
    .unwrap();
    texture.unwrap()
}

fn texture_desc(
    size: (u32, u32),
    format: DXGI_FORMAT,
    bind: D3D11_BIND_FLAG,
) -> D3D11_TEXTURE2D_DESC {
    D3D11_TEXTURE2D_DESC {
        Width: size.0,
        Height: size.1,
        MipLevels: 1,
        ArraySize: 1,
        Format: format,
        SampleDesc: DXGI_SAMPLE_DESC {
            Count: 1,
            Quality: 0,
        },
        BindFlags: bind.0 as u32,
        ..Default::default()
    }
}

/// The pixels of a BGRA texture, row by row.
pub fn read_pixels(device: &ID3D11Device, texture: &ID3D11Texture2D) -> Vec<[u8; 4]> {
    unsafe {
        let mut desc = D3D11_TEXTURE2D_DESC::default();
        texture.GetDesc(&mut desc);
        let size = (desc.Width, desc.Height);
        let readable = D3D11_TEXTURE2D_DESC {
            Usage: D3D11_USAGE_STAGING,
            CPUAccessFlags: D3D11_CPU_ACCESS_READ.0 as u32,
            ..texture_desc(size, desc.Format, D3D11_BIND_FLAG(0))
        };
        let mut copy = None;
        device
            .CreateTexture2D(&readable, None, Some(&mut copy))
            .unwrap();
        let copy = copy.unwrap();
        let context = device.GetImmediateContext().unwrap();
        context.CopyResource(&copy, texture);
        let mut map = D3D11_MAPPED_SUBRESOURCE::default();
        context
            .Map(&copy, 0, D3D11_MAP_READ, 0, Some(&mut map))
            .unwrap();
        let mut pixels = Vec::new();
        for y in 0..size.1 {
            let row = map.pData.cast::<u8>().add((y * map.RowPitch) as usize);
            pixels.extend_from_slice(std::slice::from_raw_parts(row.cast(), size.0 as usize));
        }
        context.Unmap(&copy, 0);
        pixels
    }
}

/// Writes a sound-only MP4 of a tone, AAC as phones make it. A loudness of 0
/// gives silence, so tests make no noise. Media Foundation must be started.
pub fn write_tone(path: &Path, seconds: f32, loudness: f32) -> Result<()> {
    const RATE: u32 = 48_000;
    const CHANNELS: u32 = 2;
    let frames = (seconds * RATE as f32) as u32;
    unsafe {
        let writer = MFCreateSinkWriterFromURL(&HSTRING::from(path), None, None)?;
        let audio = |subtype: &GUID| -> Result<IMFMediaType> {
            let t = MFCreateMediaType()?;
            t.SetGUID(&MF_MT_MAJOR_TYPE, &MFMediaType_Audio)?;
            t.SetGUID(&MF_MT_SUBTYPE, subtype)?;
            t.SetUINT32(&MF_MT_AUDIO_BITS_PER_SAMPLE, 16)?;
            t.SetUINT32(&MF_MT_AUDIO_SAMPLES_PER_SECOND, RATE)?;
            t.SetUINT32(&MF_MT_AUDIO_NUM_CHANNELS, CHANNELS)?;
            Ok(t)
        };
        let output = audio(&MFAudioFormat_AAC)?;
        output.SetUINT32(&MF_MT_AUDIO_AVG_BYTES_PER_SECOND, 16_000)?;
        let stream = writer.AddStream(&output)?;
        let input = audio(&MFAudioFormat_PCM)?;
        input.SetUINT32(&MF_MT_AUDIO_BLOCK_ALIGNMENT, CHANNELS * 2)?;
        input.SetUINT32(&MF_MT_AUDIO_AVG_BYTES_PER_SECOND, RATE * CHANNELS * 2)?;
        writer.SetInputMediaType(stream, &input, None)?;
        writer.BeginWriting()?;
        // Blocks of a tenth of a second.
        let block = RATE / 10;
        let mut done = 0;
        while done < frames {
            let count = block.min(frames - done);
            let mut pcm = Vec::with_capacity((count * CHANNELS * 2) as usize);
            for i in 0..count {
                let t = (done + i) as f32 / RATE as f32;
                let value = (t * 440.0 * std::f32::consts::TAU).sin() * loudness * 0.2;
                let sample = (value * i16::MAX as f32) as i16;
                for _ in 0..CHANNELS {
                    pcm.extend_from_slice(&sample.to_le_bytes());
                }
            }
            let buffer = MFCreateMemoryBuffer(pcm.len() as u32)?;
            let mut data = std::ptr::null_mut();
            buffer.Lock(&mut data, None, None)?;
            // SAFETY: the locked buffer holds `pcm.len()` bytes until Unlock.
            std::slice::from_raw_parts_mut(data, pcm.len()).copy_from_slice(&pcm);
            buffer.Unlock()?;
            buffer.SetCurrentLength(pcm.len() as u32)?;
            let sample = MFCreateSample()?;
            sample.AddBuffer(&buffer)?;
            let at = |frame: u32| i64::from(frame) * 10_000_000 / i64::from(RATE);
            sample.SetSampleTime(at(done))?;
            sample.SetSampleDuration(at(done + count) - at(done))?;
            writer.WriteSample(stream, &sample)?;
            done += count;
        }
        writer.Finalize()
    }
}
