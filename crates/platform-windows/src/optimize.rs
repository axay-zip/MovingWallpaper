//! Smaller copies of videos that are larger than the screen needs.
//!
//! The copy is H.264 in MP4, at the size that still fills the screen and at
//! the frame rate of the chosen quality, made with the system's own encoder.
//! It is written next to its final name and renamed when whole, so a stopped
//! or failed run leaves nothing behind. The original is only read.

use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, Ordering};

use engine::estimate::{Media, Screen};
use engine::settings::Quality;
use windows::Win32::Media::MediaFoundation::*;
use windows::Win32::Storage::FileSystem::GetDiskFreeSpaceExW;
use windows::Win32::System::Com::CoTaskMemFree;
use windows::core::{GUID, HSTRING};

use crate::source::Failure;
use crate::video::MediaRuntime;

pub const STOPPED: &str = "Making the smaller copy was stopped";
pub const NO_SPACE: &str = "There is not enough free disk space for the smaller copy";
pub const NO_ENCODER: &str = "This computer has no encoder for smaller copies";
const FAILED: &str = "The smaller copy could not be made";
const VIDEO_STREAM: u32 = MF_SOURCE_READER_FIRST_VIDEO_STREAM.0 as u32;
const ALL_STREAMS: u32 = MF_SOURCE_READER_ALL_STREAMS.0 as u32;
const SECOND: f64 = 10_000_000.0;
/// Bits per pixel and frame: good for a wallpaper, which nobody studies
/// closely. 4K at 30 fps comes to 25 Mbit/s.
const BITS_PER_PIXEL: f64 = 0.1;
const MIN_BITRATE: f64 = 2_000_000.0;
const MAX_BITRATE: f64 = 50_000_000.0;
/// Below this an encoder may refuse to start.
const FLOOR_BITRATE: f64 = 100_000.0;
/// Room left on the disk beyond the copy's expected size.
const SPARE_BYTES: u64 = 64 << 20;

/// The size and frame rate of a copy for this screen, or `None` when a copy
/// would not be smaller. The copy still fills the screen, as wallpapers are
/// cropped to fill it, and keeps the shape of the video.
pub fn target(m: &Media, s: &Screen, q: Quality) -> Option<(u32, u32, f32)> {
    if m.kind != "video" || m.width == 0 || m.height == 0 || s.width == 0 || s.height == 0 {
        return None;
    }
    let scale = f64::max(
        f64::from(s.width) / f64::from(m.width),
        f64::from(s.height) / f64::from(m.height),
    );
    if scale >= 1.0 {
        return None;
    }
    let even = |v: u32| (f64::from(v) * scale).round() as u32 & !1;
    let (width, height) = (even(m.width).max(2), even(m.height).max(2));
    if width >= m.width && height >= m.height {
        return None;
    }
    let cap = match q {
        Quality::Saver => Some(24.0),
        Quality::Balanced => Some(30.0),
        Quality::Smooth => None,
    };
    let fps = match (m.fps > 0.0 && m.fps.is_finite(), cap) {
        (true, Some(cap)) => m.fps.min(cap),
        (true, None) => m.fps,
        (false, cap) => cap.unwrap_or(30.0),
    };
    Some((width, height, fps))
}

/// Whether the system has an H.264 encoder.
pub fn can_encode() -> bool {
    let Ok(_runtime) = MediaRuntime::start() else {
        return false;
    };
    let output = MFT_REGISTER_TYPE_INFO {
        guidMajorType: MFMediaType_Video,
        guidSubtype: MFVideoFormat_H264,
    };
    let mut found = std::ptr::null_mut();
    let mut count = 0;
    let flags = MFT_ENUM_FLAG_SYNCMFT | MFT_ENUM_FLAG_ASYNCMFT | MFT_ENUM_FLAG_HARDWARE;
    let ok = unsafe {
        MFTEnumEx(
            MFT_CATEGORY_VIDEO_ENCODER,
            flags | MFT_ENUM_FLAG_SORTANDFILTER,
            None,
            Some(&output),
            &mut found,
            &mut count,
        )
    }
    .is_ok();
    if !found.is_null() {
        // SAFETY: MFTEnumEx made an array of `count` entries, each owned here.
        unsafe {
            for i in 0..count as usize {
                std::ptr::drop_in_place(found.add(i));
            }
            CoTaskMemFree(Some(found.cast()));
        }
    }
    ok && count > 0
}

/// Bits per second for a copy of this size, given the original's. Never
/// more than the original has, since a copy cannot look better than its
/// source and a smaller copy should not be a larger file, except below the
/// encoder's floor.
pub(crate) fn copy_bitrate(t: (u32, u32, f32), source: Option<f64>) -> f64 {
    let wanted = f64::from(t.0) * f64::from(t.1) * f64::from(t.2) * BITS_PER_PIXEL;
    let usual = wanted.clamp(MIN_BITRATE, MAX_BITRATE);
    source.map_or(usual, |s| usual.min(s)).max(FLOOR_BITRATE)
}

/// Makes the copy `dst` of `src` at `t` (width, height, frames per second).
/// `progress` hears 0 to 100; `cancel` stops it within a frame.
pub fn optimize(
    src: &Path,
    dst: &Path,
    t: (u32, u32, f32),
    progress: impl Fn(u8),
    cancel: &AtomicBool,
) -> Result<(), String> {
    optimize_with(src, dst, t, progress, cancel, free_space)
}

fn free_space(folder: &Path) -> Option<u64> {
    let mut free = 0;
    unsafe { GetDiskFreeSpaceExW(&HSTRING::from(folder), Some(&mut free), None, None) }.ok()?;
    Some(free)
}

/// `optimize` with the free disk space given by `free`, for tests.
pub(crate) fn optimize_with(
    src: &Path,
    dst: &Path,
    t: (u32, u32, f32),
    progress: impl Fn(u8),
    cancel: &AtomicBool,
    free: impl Fn(&Path) -> Option<u64>,
) -> Result<(), String> {
    if cancel.load(Ordering::Relaxed) {
        return Err(STOPPED.into());
    }
    let (width, height, fps) = t;
    if width == 0
        || height == 0
        || width % 2 == 1
        || height % 2 == 1
        || !fps.is_finite()
        || fps <= 0.0
    {
        return Err(FAILED.into());
    }
    // Says plainly what is wrong with a file that is not a video.
    let media = crate::probe::describe(src)?;
    if media.kind != "video" {
        return Err(FAILED.into());
    }
    let partial = partial_name(dst);
    let result = (|| {
        let _runtime = MediaRuntime::start().map_err(|e| Failure::from(e).text)?;
        let reader = open_reader(src, width, height).map_err(|f| f.text)?;
        let duration = duration(&reader);
        let source = duration
            .filter(|d| *d > 0)
            .map(|d| media.file_bytes as f64 * 8.0 / (d as f64 / SECOND));
        let bitrate = copy_bitrate((width, height, fps), source);
        let expected = (bitrate / 8.0 * duration.unwrap_or(0) as f64 / SECOND) as u64;
        let folder = dst.parent().unwrap_or(Path::new("."));
        if free(folder).is_some_and(|f| f < expected.saturating_add(SPARE_BYTES)) {
            return Err(NO_SPACE.to_string());
        }
        let writer = open_writer(&partial, width, height, fps, bitrate as u32)?;
        copy_frames(&reader, &writer, fps, duration, &progress, cancel)?;
        unsafe { writer.0.Finalize() }.map_err(|_| FAILED.to_string())?;
        drop(writer);
        std::fs::rename(&partial, dst).map_err(|_| FAILED.to_string())?;
        progress(100);
        Ok(())
    })();
    if result.is_err() {
        let _ = std::fs::remove_file(&partial);
    }
    result
}

/// Where the copy is written until it is whole.
fn partial_name(dst: &Path) -> PathBuf {
    let mut name = dst.file_name().unwrap_or_default().to_os_string();
    name.push(".partial");
    dst.with_file_name(name)
}

/// A reader that gives NV12 pictures of the copy's size. The system's video
/// processor does the scaling.
fn open_reader(src: &Path, width: u32, height: u32) -> Result<IMFSourceReader, Failure> {
    unsafe {
        let mut attributes = None;
        MFCreateAttributes(&mut attributes, 1)?;
        let attributes = attributes.expect("created above");
        attributes.SetUINT32(&MF_SOURCE_READER_ENABLE_ADVANCED_VIDEO_PROCESSING, 1)?;
        let reader = MFCreateSourceReaderFromURL(&HSTRING::from(src), &attributes)?;
        reader.SetStreamSelection(ALL_STREAMS, false)?;
        reader.SetStreamSelection(VIDEO_STREAM, true)?;
        let wanted = video_type(&MFVideoFormat_NV12, width, height, None)?;
        reader.SetCurrentMediaType(VIDEO_STREAM, None, &wanted)?;
        Ok(reader)
    }
}

fn duration(reader: &IMFSourceReader) -> Option<i64> {
    let source = MF_SOURCE_READER_MEDIASOURCE.0 as u32;
    let value = unsafe { reader.GetPresentationAttribute(source, &MF_PD_DURATION) }.ok()?;
    u64::try_from(&value)
        .ok()
        .and_then(|d| i64::try_from(d).ok())
}

fn video_type(
    subtype: &GUID,
    width: u32,
    height: u32,
    fps: Option<f32>,
) -> windows::core::Result<IMFMediaType> {
    let pair = |a: u32, b: u32| u64::from(a) << 32 | u64::from(b);
    unsafe {
        let t = MFCreateMediaType()?;
        t.SetGUID(&MF_MT_MAJOR_TYPE, &MFMediaType_Video)?;
        t.SetGUID(&MF_MT_SUBTYPE, subtype)?;
        t.SetUINT64(&MF_MT_FRAME_SIZE, pair(width, height))?;
        if let Some(fps) = fps {
            t.SetUINT64(&MF_MT_FRAME_RATE, pair((fps * 1000.0).round() as u32, 1000))?;
            t.SetUINT32(&MF_MT_INTERLACE_MODE, MFVideoInterlace_Progressive.0 as u32)?;
            t.SetUINT64(&MF_MT_PIXEL_ASPECT_RATIO, pair(1, 1))?;
        }
        Ok(t)
    }
}

fn open_writer(
    path: &Path,
    width: u32,
    height: u32,
    fps: f32,
    bitrate: u32,
) -> Result<(IMFSinkWriter, u32), String> {
    let setup = || unsafe {
        let mut attributes = None;
        MFCreateAttributes(&mut attributes, 2)?;
        let attributes = attributes.expect("created above");
        attributes.SetUINT32(&MF_READWRITE_ENABLE_HARDWARE_TRANSFORMS, 1)?;
        // The name does not end in .mp4 until the copy is whole.
        attributes.SetGUID(&MF_TRANSCODE_CONTAINERTYPE, &MFTranscodeContainerType_MPEG4)?;
        let writer = MFCreateSinkWriterFromURL(&HSTRING::from(path), None, &attributes)?;
        let output = video_type(&MFVideoFormat_H264, width, height, Some(fps))?;
        output.SetUINT32(&MF_MT_AVG_BITRATE, bitrate)?;
        let stream = writer.AddStream(&output)?;
        let input = video_type(&MFVideoFormat_NV12, width, height, Some(fps))?;
        writer.SetInputMediaType(stream, &input, None)?;
        writer.BeginWriting()?;
        windows::core::Result::Ok((writer, stream))
    };
    setup().map_err(|e| {
        tracing::warn!("no encoder for the copy: {e}");
        NO_ENCODER.to_string()
    })
}

/// Reads every picture and writes those that fall on the copy's frame times.
fn copy_frames(
    reader: &IMFSourceReader,
    (writer, stream): &(IMFSinkWriter, u32),
    fps: f32,
    duration: Option<i64>,
    progress: &impl Fn(u8),
    cancel: &AtomicBool,
) -> Result<(), String> {
    let slot = SECOND / f64::from(fps);
    // Frames a little early still count, as times are rounded.
    let tolerance = 10_000.0;
    let mut written: u64 = 0;
    let mut told = None;
    loop {
        if cancel.load(Ordering::Relaxed) {
            return Err(STOPPED.into());
        }
        let (mut flags, mut time, mut sample) = (0u32, 0i64, None);
        unsafe {
            reader.ReadSample(
                VIDEO_STREAM,
                0,
                None,
                Some(&mut flags),
                Some(&mut time),
                Some(&mut sample),
            )
        }
        .map_err(|e| Failure::from(e).text)?;
        if flags & MF_SOURCE_READERF_ENDOFSTREAM.0 as u32 != 0 {
            break;
        }
        let Some(sample) = sample else { continue };
        let due = written as f64 * slot;
        if (time as f64) + tolerance < due {
            continue;
        }
        let write = || unsafe {
            sample.SetSampleTime(due.round() as i64)?;
            sample.SetSampleDuration(slot.round() as i64)?;
            writer.WriteSample(*stream, &sample)
        };
        write().map_err(|e| {
            tracing::warn!("the copy could not be written: {e}");
            FAILED.to_string()
        })?;
        written += 1;
        if let Some(total) = duration.filter(|d| *d > 0) {
            let percent = (time.max(0) as f64 * 100.0 / total as f64).min(99.0) as u8;
            if told.is_none_or(|t| percent > t) {
                told = Some(percent);
                progress(percent);
            }
        }
    }
    if written == 0 {
        return Err(crate::source::NO_PICTURES.into());
    }
    Ok(())
}

#[cfg(test)]
mod tests;
