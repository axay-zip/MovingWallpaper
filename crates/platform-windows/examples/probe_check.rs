//! Prints what the app would say before applying a file: what it is, what a
//! short trial measured, the estimate for the given screen and the verdict.
//!
//! `cargo run -p platform-windows --example probe_check -- clip.mp4 [width height]`
//! (screen 3840 x 2160 when not given). Shows no folder names.

use std::path::PathBuf;
use std::time::Instant;

use engine::estimate::{Screen, estimate, verdict};
use platform_windows::probe;

const MB: f64 = 1_048_576.0;

fn main() {
    let mut args = std::env::args().skip(1);
    let Some(path) = args.next().map(PathBuf::from) else {
        eprintln!("Give a video or GIF file.");
        std::process::exit(2);
    };
    let mut number = |fallback| args.next().and_then(|a| a.parse().ok()).unwrap_or(fallback);
    let screen = Screen {
        width: number(3840),
        height: number(2160),
    };

    let media = match probe::describe(&path) {
        Ok(m) => m,
        Err(why) => {
            println!("Describe: {why}");
            return;
        }
    };
    println!(
        "File: {}x{} at {:.2} fps, {}, {}-bit, {:.1} MB, {}",
        media.width,
        media.height,
        media.fps,
        media.codec,
        if media.ten_bit { 10 } else { 8 },
        media.file_bytes as f64 / MB,
        media.kind
    );
    let started = Instant::now();
    let trial = probe::trial(&path);
    match &trial {
        Ok(t) => println!(
            "Trial: {:.1} MB graphics, {:.1} MB RAM, hardware {}, in {} ms",
            t.graphics_bytes as f64 / MB,
            t.ram_bytes as f64 / MB,
            t.hardware,
            started.elapsed().as_millis()
        ),
        Err(why) => println!("Trial: {why}"),
    }
    let trial = trial.ok();
    let limits = probe::limits(&media.codec);
    println!(
        "Limits: RAM {:.0} of {:.0} MB free, graphics {} free of {}, shared {}, largest {:?}",
        limits.ram_free as f64 / MB,
        limits.ram_total as f64 / MB,
        limits
            .graphics_free
            .map_or("unknown".into(), |v| format!("{:.0} MB", v as f64 / MB)),
        limits
            .graphics_total
            .map_or("unknown".into(), |v| format!("{:.0} MB", v as f64 / MB)),
        limits.shared_memory,
        limits.max_size
    );
    for (name, t) in [("with trial", trial.as_ref()), ("formula", None)] {
        let e = estimate(&media, &[screen], t);
        println!(
            "Estimate {name}: {:.1} MB graphics, {:.1} MB RAM",
            e.graphics as f64 / MB,
            e.ram as f64 / MB
        );
    }
    let e = estimate(&media, &[screen], trial.as_ref());
    let hardware = trial.as_ref().map(|t| t.hardware);
    println!("Verdict: {:?}", verdict(&e, &limits, hardware));
}
