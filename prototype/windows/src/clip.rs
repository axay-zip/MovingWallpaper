//! Generates the benchmark video, so no third-party footage is needed.

use std::path::Path;
use windows::Win32::Media::MediaFoundation::*;
use windows::core::{HSTRING, Result};

pub struct ClipSpec {
    pub width: u32,
    pub height: u32,
    pub fps: u32,
    pub seconds: u32,
    /// Bits per second.
    pub bitrate: u32,
}

/// Small repeatable mixing function. Not for security.
fn mix(mut x: u32) -> u32 {
    x ^= x >> 16;
    x = x.wrapping_mul(0x45D9_F3B5);
    x ^= x >> 15;
    x = x.wrapping_mul(0x2C1B_3C6D);
    x ^ (x >> 16)
}

/// Draws a moving gradient, with noise on about 10% of the 16x16 blocks so the
/// decoder has realistic detail to work through.
pub fn fill_nv12(buf: &mut [u8], width: usize, height: usize, frame: u32) {
    assert_eq!(buf.len(), width * height * 3 / 2, "buffer size does not match the frame");
    let shift = frame as usize * 4;
    let (luma, chroma) = buf.split_at_mut(width * height);
    for (y, row) in luma.chunks_exact_mut(width).enumerate() {
        for (bx, block) in row.chunks_mut(16).enumerate() {
            let seed = mix((bx as u32) << 20 | ((y / 16) as u32) << 8 | (frame & 0xFF));
            let noisy = seed % 10 == 0;
            for (i, px) in block.iter_mut().enumerate() {
                let x = bx * 16 + i;
                // A triangle wave keeps the gradient free of hard edges.
                let t = (x + y + shift) / 8 % 384;
                *px = 32 + if t < 192 { t } else { 383 - t } as u8;
                if noisy {
                    *px = px.wrapping_add((mix(seed ^ ((y as u32) << 12 | x as u32)) % 24) as u8);
                }
            }
        }
    }
    for (y, row) in chroma.chunks_exact_mut(width).enumerate() {
        for (x, pair) in row.chunks_exact_mut(2).enumerate() {
            pair[0] = 96 + ((x + shift) / 32 % 64) as u8;
            pair[1] = 96 + ((y + shift) / 32 % 64) as u8;
        }
    }
}

/// Writes an H.264 MP4 with the system encoder. Media Foundation must be started.
pub fn write_clip(path: &Path, spec: &ClipSpec) -> Result<()> {
    let pair = |a: u32, b: u32| (a as u64) << 32 | b as u64;
    let video_type = |subtype| -> Result<IMFMediaType> {
        unsafe {
            let t = MFCreateMediaType()?;
            t.SetGUID(&MF_MT_MAJOR_TYPE, &MFMediaType_Video)?;
            t.SetGUID(&MF_MT_SUBTYPE, subtype)?;
            t.SetUINT32(&MF_MT_INTERLACE_MODE, MFVideoInterlace_Progressive.0 as u32)?;
            t.SetUINT64(&MF_MT_FRAME_SIZE, pair(spec.width, spec.height))?;
            t.SetUINT64(&MF_MT_FRAME_RATE, pair(spec.fps, 1))?;
            t.SetUINT64(&MF_MT_PIXEL_ASPECT_RATIO, pair(1, 1))?;
            Ok(t)
        }
    };
    unsafe {
        let mut attributes = None;
        MFCreateAttributes(&mut attributes, 1)?;
        let attributes = attributes.expect("created above");
        attributes.SetUINT32(&MF_READWRITE_ENABLE_HARDWARE_TRANSFORMS, 1)?;
        let writer = MFCreateSinkWriterFromURL(&HSTRING::from(path), None, &attributes)?;

        let output = video_type(&MFVideoFormat_H264)?;
        output.SetUINT32(&MF_MT_AVG_BITRATE, spec.bitrate)?;
        let stream = writer.AddStream(&output)?;
        writer.SetInputMediaType(stream, &video_type(&MFVideoFormat_NV12)?, None)?;
        writer.BeginWriting()?;

        let size = spec.width * spec.height * 3 / 2;
        let frames = spec.fps * spec.seconds;
        let time = |frame: u32| frame as i64 * 10_000_000 / spec.fps as i64;
        for frame in 0..frames {
            let buffer = MFCreateMemoryBuffer(size)?;
            let mut data = std::ptr::null_mut();
            buffer.Lock(&mut data, None, None)?;
            // SAFETY: the locked buffer holds `size` bytes until Unlock.
            let pixels = std::slice::from_raw_parts_mut(data, size as usize);
            fill_nv12(pixels, spec.width as usize, spec.height as usize, frame);
            buffer.Unlock()?;
            buffer.SetCurrentLength(size)?;

            let sample = MFCreateSample()?;
            sample.AddBuffer(&buffer)?;
            sample.SetSampleTime(time(frame))?;
            sample.SetSampleDuration(time(frame + 1) - time(frame))?;
            writer.WriteSample(stream, &sample)?;
        }
        writer.Finalize()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn filled(frame: u32) -> Vec<u8> {
        let mut buf = vec![0; 64 * 36 * 3 / 2];
        fill_nv12(&mut buf, 64, 36, frame);
        buf
    }

    #[test]
    fn frame_is_deterministic() {
        assert_eq!(filled(7), filled(7));
    }

    #[test]
    fn frames_differ() {
        assert_ne!(filled(7), filled(8));
    }

    #[test]
    #[should_panic(expected = "buffer size")]
    fn buffer_size_is_checked() {
        fill_nv12(&mut [0; 10], 64, 36, 0);
    }
}
