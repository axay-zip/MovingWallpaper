//! Makes a smaller copy as the app does, and compares it with the original.
//!
//! `cargo run --release -p platform-windows --example optimize_check -- <video> <output folder> [width height]`
//! (screen 1920 x 1080 when not given). Shows no folder names.

use std::path::PathBuf;
use std::sync::atomic::AtomicBool;
use std::time::Instant;

use engine::estimate::{Screen, estimate};
use engine::settings::Quality;
use platform_windows::{optimize, probe};

const MB: f64 = 1_048_576.0;

fn main() {
    let args: Vec<String> = std::env::args().skip(1).collect();
    let (Some(src), Some(folder)) = (args.first(), args.get(1)) else {
        eprintln!("Give a video and a folder for the copy.");
        std::process::exit(2);
    };
    let number = |i: usize, fallback| args.get(i).and_then(|a| a.parse().ok()).unwrap_or(fallback);
    let screen = Screen {
        width: number(2, 1920),
        height: number(3, 1080),
    };
    let src = PathBuf::from(src);
    let media = probe::describe(&src).expect("a video");
    println!("Encoder present: {}", optimize::can_encode());
    let Some(t) = optimize::target(&media, &screen, Quality::Balanced) else {
        println!("Nothing to shrink for this screen.");
        return;
    };
    println!("Copy: {}x{} at {} fps", t.0, t.1, t.2);
    let dst = PathBuf::from(folder).join("copy.mp4");
    let started = Instant::now();
    let last = std::cell::Cell::new(0u8);
    let result = optimize::optimize(&src, &dst, t, |p| last.set(p), &AtomicBool::new(false));
    println!(
        "Result: {:?} in {:.1} s, last progress {}",
        result,
        started.elapsed().as_secs_f64(),
        last.get()
    );
    if result.is_err() {
        return;
    }
    for (name, path) in [("original", &src), ("copy", &dst)] {
        let m = probe::describe(path).unwrap();
        let trial = probe::trial(path).ok();
        let e = estimate(&m, &[screen], trial.as_ref());
        println!(
            "{name}: {}x{} {:.2} fps, {:.1} MB file, estimate {:.0} MB graphics {:.0} MB RAM, hardware {:?}",
            m.width,
            m.height,
            m.fps,
            m.file_bytes as f64 / MB,
            e.graphics as f64 / MB,
            e.ram as f64 / MB,
            trial.map(|t| t.hardware)
        );
        let picture = PathBuf::from(folder).join(format!("{name}.jpg"));
        println!(
            "  still: {:?}, length {:.2} s",
            platform_windows::make_still(path, &picture),
            length(path)
        );
    }
}

/// The length of a video in seconds, as Media Foundation states it.
fn length(path: &std::path::Path) -> f64 {
    use windows::Win32::Media::MediaFoundation::*;
    unsafe {
        let _ = windows::Win32::System::Com::CoInitializeEx(
            None,
            windows::Win32::System::Com::COINIT_MULTITHREADED,
        );
        MFStartup(MF_VERSION, MFSTARTUP_LITE).unwrap();
        let reader =
            MFCreateSourceReaderFromURL(&windows::core::HSTRING::from(path), None).unwrap();
        let value = reader
            .GetPresentationAttribute(MF_SOURCE_READER_MEDIASOURCE.0 as u32, &MF_PD_DURATION)
            .unwrap();
        u64::try_from(&value).unwrap() as f64 / 10_000_000.0
    }
}
