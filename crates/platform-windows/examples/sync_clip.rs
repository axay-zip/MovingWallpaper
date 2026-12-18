//! Writes a clip for checking sound against picture by eye and ear:
//! `cargo run --release -p platform-windows --example sync_clip -- out.mp4`
//!
//! 4 seconds of black at 1920 x 1080 and 30 fps, with a quiet steady hum the
//! whole time (a click or gap where it loops is easy to hear) and a short
//! beep at 1 s and 3 s, exactly when the picture flashes white.

use std::path::PathBuf;

use windows::Win32::Media::MediaFoundation::*;
use windows::Win32::System::Com::{COINIT_MULTITHREADED, CoInitializeEx};
use windows::core::{GUID, HSTRING, Result};

const WIDTH: u32 = 1920;
const HEIGHT: u32 = 1080;
const FPS: u32 = 30;
const SECONDS: u32 = 4;
const RATE: u32 = 48_000;
const CHANNELS: u32 = 2;
/// When the beeps and flashes start, and how long they last, in seconds.
const MARKS: [f32; 2] = [1.0, 3.0];
const MARK_LENGTH: f32 = 0.1;
/// 880 whole cycles in 4 s, so the hum joins itself at the loop.
const HUM: f32 = 220.0;
const BEEP: f32 = 1000.0;
const SECOND: i64 = 10_000_000;

fn main() -> Result<()> {
    let out = std::env::args()
        .nth(1)
        .map(PathBuf::from)
        .expect("give the file to write");
    unsafe {
        CoInitializeEx(None, COINIT_MULTITHREADED).ok()?;
        MFStartup(MF_VERSION, MFSTARTUP_FULL)?;
        let writer = MFCreateSinkWriterFromURL(&HSTRING::from(out.as_path()), None, None)?;

        let pair = |a: u32, b: u32| u64::from(a) << 32 | u64::from(b);
        let video = |subtype: &GUID| -> Result<IMFMediaType> {
            let t = MFCreateMediaType()?;
            t.SetGUID(&MF_MT_MAJOR_TYPE, &MFMediaType_Video)?;
            t.SetGUID(&MF_MT_SUBTYPE, subtype)?;
            t.SetUINT32(&MF_MT_INTERLACE_MODE, MFVideoInterlace_Progressive.0 as u32)?;
            t.SetUINT64(&MF_MT_FRAME_SIZE, pair(WIDTH, HEIGHT))?;
            t.SetUINT64(&MF_MT_FRAME_RATE, pair(FPS, 1))?;
            t.SetUINT64(&MF_MT_PIXEL_ASPECT_RATIO, pair(1, 1))?;
            Ok(t)
        };
        let h264 = video(&MFVideoFormat_H264)?;
        h264.SetUINT32(&MF_MT_AVG_BITRATE, 2_000_000)?;
        let picture = writer.AddStream(&h264)?;
        writer.SetInputMediaType(picture, &video(&MFVideoFormat_NV12)?, None)?;

        let audio = |subtype: &GUID| -> Result<IMFMediaType> {
            let t = MFCreateMediaType()?;
            t.SetGUID(&MF_MT_MAJOR_TYPE, &MFMediaType_Audio)?;
            t.SetGUID(&MF_MT_SUBTYPE, subtype)?;
            t.SetUINT32(&MF_MT_AUDIO_BITS_PER_SAMPLE, 16)?;
            t.SetUINT32(&MF_MT_AUDIO_SAMPLES_PER_SECOND, RATE)?;
            t.SetUINT32(&MF_MT_AUDIO_NUM_CHANNELS, CHANNELS)?;
            Ok(t)
        };
        let aac = audio(&MFAudioFormat_AAC)?;
        aac.SetUINT32(&MF_MT_AUDIO_AVG_BYTES_PER_SECOND, 24_000)?;
        let sound = writer.AddStream(&aac)?;
        let pcm = audio(&MFAudioFormat_PCM)?;
        pcm.SetUINT32(&MF_MT_AUDIO_BLOCK_ALIGNMENT, CHANNELS * 2)?;
        pcm.SetUINT32(&MF_MT_AUDIO_AVG_BYTES_PER_SECOND, RATE * CHANNELS * 2)?;
        writer.SetInputMediaType(sound, &pcm, None)?;
        writer.BeginWriting()?;

        let marked = |t: f32| MARKS.iter().any(|m| t >= *m && t < m + MARK_LENGTH);
        // One video frame, then the sound that goes with it, so the file is
        // interleaved.
        let samples_per_frame = RATE / FPS;
        for frame in 0..FPS * SECONDS {
            let start = i64::from(frame) * SECOND / i64::from(FPS);
            let end = i64::from(frame + 1) * SECOND / i64::from(FPS);
            let t = frame as f32 / FPS as f32;
            let luma = if marked(t) { 235 } else { 16 };
            let mut nv12 = vec![luma; (WIDTH * HEIGHT) as usize];
            nv12.extend(std::iter::repeat_n(128u8, (WIDTH * HEIGHT / 2) as usize));
            write(&writer, picture, &nv12, start, end - start)?;

            let mut pcm = Vec::with_capacity((samples_per_frame * CHANNELS * 2) as usize);
            for i in 0..samples_per_frame {
                let n = frame * samples_per_frame + i;
                let t = n as f32 / RATE as f32;
                let mut value = (t * HUM * std::f32::consts::TAU).sin() * 0.05;
                if marked(t) {
                    value += (t * BEEP * std::f32::consts::TAU).sin() * 0.25;
                }
                let sample = (value * f32::from(i16::MAX)) as i16;
                for _ in 0..CHANNELS {
                    pcm.extend_from_slice(&sample.to_le_bytes());
                }
            }
            write(&writer, sound, &pcm, start, end - start)?;
        }
        writer.Finalize()?;
    }
    println!("written: {SECONDS} s, beeps and flashes at {MARKS:?} s");
    Ok(())
}

unsafe fn write(
    writer: &IMFSinkWriter,
    stream: u32,
    bytes: &[u8],
    time: i64,
    length: i64,
) -> Result<()> {
    unsafe {
        let buffer = MFCreateMemoryBuffer(bytes.len() as u32)?;
        let mut data = std::ptr::null_mut();
        buffer.Lock(&mut data, None, None)?;
        // SAFETY: the locked buffer holds `bytes.len()` bytes until Unlock.
        std::slice::from_raw_parts_mut(data, bytes.len()).copy_from_slice(bytes);
        buffer.Unlock()?;
        buffer.SetCurrentLength(bytes.len() as u32)?;
        let sample = MFCreateSample()?;
        sample.AddBuffer(&buffer)?;
        sample.SetSampleTime(time)?;
        sample.SetSampleDuration(length)?;
        writer.WriteSample(stream, &sample)
    }
}
