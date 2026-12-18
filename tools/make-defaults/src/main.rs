//! Writes the default wallpapers with Windows' own H.264 encoder:
//!
//! `make-defaults <folder>` writes `default-<16x9|21x9|9x16>-<dawn|dusk>.mp4`,
//! each 12 s at 30 fps and at most 8 MB: dawn for Windows' light mode, dusk
//! for its dark mode.
//! `make-defaults <folder> --stills` writes one picture of each as a PPM.

use std::path::{Path, PathBuf};

use make_defaults::{FPS, FRAMES, Shape, Time, file_name, render};

/// 8 MB at most for 12 s leaves room below 5.3 Mbit/s.
const BITRATE: u32 = 4_500_000;
const MAX_BYTES: u64 = 8 * 1024 * 1024;

fn main() {
    let args: Vec<String> = std::env::args().skip(1).collect();
    let Some(folder) = args.first().map(PathBuf::from) else {
        eprintln!("Give the folder to write to.");
        std::process::exit(2);
    };
    if let Err(e) = std::fs::create_dir_all(&folder) {
        eprintln!("The folder cannot be made: {e}");
        std::process::exit(1);
    }
    let stills = args.iter().any(|a| a == "--stills");
    for shape in Shape::ALL {
        for time in Time::ALL {
            let name = file_name(shape, time);
            let file = folder.join(&name);
            let result = if stills {
                write_still(shape, time, &file.with_extension("ppm"))
            } else {
                encode(shape, time, &file)
            };
            match result {
                Ok(()) if stills => println!("{name}: still written"),
                Ok(()) => {
                    let bytes = std::fs::metadata(&file).map(|m| m.len()).unwrap_or(0);
                    println!("{name}: {:.1} MB", bytes as f64 / 1_048_576.0);
                    if bytes > MAX_BYTES {
                        eprintln!("{name} is over 8 MB");
                        std::process::exit(1);
                    }
                }
                Err(e) => {
                    eprintln!("{name}: {e}");
                    std::process::exit(1);
                }
            }
        }
    }
}

/// The first frame, at full size, as a plain PPM picture.
fn write_still(shape: Shape, time: Time, file: &Path) -> Result<(), String> {
    let (w, h) = shape.size();
    let mut bytes = format!("P6\n{w} {h}\n255\n").into_bytes();
    bytes.extend(render(shape, time, 0, (w, h)));
    std::fs::write(file, bytes).map_err(|e| e.to_string())
}

/// BT.709, limited range, as video expects.
fn to_nv12(rgb: &[u8], w: usize, h: usize) -> Vec<u8> {
    let mut out = vec![0u8; w * h * 3 / 2];
    let lin = |v: u8| f64::from(v) / 255.0;
    for y in 0..h {
        for x in 0..w {
            let i = (y * w + x) * 3;
            let (r, g, b) = (lin(rgb[i]), lin(rgb[i + 1]), lin(rgb[i + 2]));
            let luma = 0.2126 * r + 0.7152 * g + 0.0722 * b;
            out[y * w + x] = (16.0 + 219.0 * luma).round() as u8;
        }
    }
    let chroma = &mut out[w * h..];
    for y in (0..h).step_by(2) {
        for x in (0..w).step_by(2) {
            // The average of the four pixels each pair stands for.
            let (mut r, mut g, mut b) = (0.0, 0.0, 0.0);
            for (dx, dy) in [(0, 0), (1, 0), (0, 1), (1, 1)] {
                let i = ((y + dy).min(h - 1) * w + (x + dx).min(w - 1)) * 3;
                r += lin(rgb[i]) / 4.0;
                g += lin(rgb[i + 1]) / 4.0;
                b += lin(rgb[i + 2]) / 4.0;
            }
            let luma = 0.2126 * r + 0.7152 * g + 0.0722 * b;
            let u = (b - luma) / 1.8556;
            let v = (r - luma) / 1.5748;
            let at = (y / 2) * w + x;
            chroma[at] = (128.0 + 224.0 * u).round().clamp(16.0, 240.0) as u8;
            chroma[at + 1] = (128.0 + 224.0 * v).round().clamp(16.0, 240.0) as u8;
        }
    }
    out
}

#[cfg(windows)]
fn encode(shape: Shape, time: Time, file: &Path) -> Result<(), String> {
    use windows::Win32::Media::MediaFoundation::*;
    use windows::Win32::System::Com::{COINIT_MULTITHREADED, CoInitializeEx};
    use windows::core::{GUID, HSTRING};

    let (w, h) = shape.size();
    let pair = |a: u32, b: u32| u64::from(a) << 32 | u64::from(b);
    let run = || -> windows::core::Result<()> {
        unsafe {
            let _ = CoInitializeEx(None, COINIT_MULTITHREADED);
            MFStartup(MF_VERSION, MFSTARTUP_LITE)?;
            let writer = MFCreateSinkWriterFromURL(&HSTRING::from(file), None, None)?;
            let video = |subtype: &GUID| -> windows::core::Result<IMFMediaType> {
                let t = MFCreateMediaType()?;
                t.SetGUID(&MF_MT_MAJOR_TYPE, &MFMediaType_Video)?;
                t.SetGUID(&MF_MT_SUBTYPE, subtype)?;
                t.SetUINT32(&MF_MT_INTERLACE_MODE, MFVideoInterlace_Progressive.0 as u32)?;
                t.SetUINT64(&MF_MT_FRAME_SIZE, pair(w, h))?;
                t.SetUINT64(&MF_MT_FRAME_RATE, pair(FPS, 1))?;
                t.SetUINT64(&MF_MT_PIXEL_ASPECT_RATIO, pair(1, 1))?;
                t.SetUINT32(&MF_MT_YUV_MATRIX, MFVideoTransferMatrix_BT709.0 as u32)?;
                t.SetUINT32(&MF_MT_VIDEO_NOMINAL_RANGE, MFNominalRange_16_235.0 as u32)?;
                t.SetUINT32(&MF_MT_VIDEO_PRIMARIES, MFVideoPrimaries_BT709.0 as u32)?;
                t.SetUINT32(&MF_MT_TRANSFER_FUNCTION, MFVideoTransFunc_709.0 as u32)?;
                Ok(t)
            };
            let output = video(&MFVideoFormat_H264)?;
            output.SetUINT32(&MF_MT_AVG_BITRATE, BITRATE)?;
            let stream = writer.AddStream(&output)?;
            writer.SetInputMediaType(stream, &video(&MFVideoFormat_NV12)?, None)?;
            writer.BeginWriting()?;
            let at = |f: u32| i64::from(f) * 10_000_000 / i64::from(FPS);
            for frame in 0..FRAMES {
                let nv12 = to_nv12(&render(shape, time, frame, (w, h)), w as usize, h as usize);
                let buffer = MFCreateMemoryBuffer(nv12.len() as u32)?;
                let mut data = std::ptr::null_mut();
                buffer.Lock(&mut data, None, None)?;
                // SAFETY: the locked buffer holds `nv12.len()` bytes until Unlock.
                std::slice::from_raw_parts_mut(data, nv12.len()).copy_from_slice(&nv12);
                buffer.Unlock()?;
                buffer.SetCurrentLength(nv12.len() as u32)?;
                let sample = MFCreateSample()?;
                sample.AddBuffer(&buffer)?;
                sample.SetSampleTime(at(frame))?;
                sample.SetSampleDuration(at(frame + 1) - at(frame))?;
                writer.WriteSample(stream, &sample)?;
            }
            writer.Finalize()?;
            MFShutdown()
        }
    };
    run().map_err(|e| e.message())
}

#[cfg(not(windows))]
fn encode(_: Shape, _: Time, _: &Path) -> Result<(), String> {
    Err("Encoding needs Windows' own encoder.".into())
}
