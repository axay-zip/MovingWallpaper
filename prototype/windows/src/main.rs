//! Throwaway prototype: plays one video behind the Windows desktop icons.
mod clip;
mod cover;
mod desktop;
mod pacing;
mod play;
mod render;
mod video;

use std::process::ExitCode;
use std::time::{Duration, Instant};

const USAGE: &str = "Usage:
  wallpaper-prototype inspect
  wallpaper-prototype make-clip <out.mp4>
  wallpaper-prototype play <file> [--window] [--present blt|flip]
      Test options: --hidden (no visible window), --no-pause, --seconds <n>";

fn main() -> ExitCode {
    let args: Vec<String> = std::env::args().skip(1).collect();
    let result = match args.first().map(String::as_str) {
        Some("inspect") => inspect(),
        Some("make-clip") if args.len() == 2 => make_clip(&args[1]),
        Some("play") if args.len() >= 2 => play(&args[1], &args[2..]),
        _ => Err(USAGE.to_string()),
    };
    match result {
        Ok(()) => ExitCode::SUCCESS,
        Err(message) => {
            eprintln!("{message}");
            ExitCode::FAILURE
        }
    }
}

/// Asks for the desktop layer and waits up to a second for a usable layout.
fn prepare_desktop() -> Result<(desktop::Layout, Option<desktop::Target>), String> {
    let text = |e: windows::core::Error| format!("Cannot read the desktop: {}", e.message());
    let progman = desktop::read_layout().map_err(text)?.progman;
    desktop::request_layer(progman).map_err(text)?;
    let deadline = Instant::now() + Duration::from_secs(1);
    loop {
        let layout = desktop::read_layout().map_err(text)?;
        let target = desktop::choose_target(&layout);
        if target.is_some() || Instant::now() >= deadline {
            return Ok((layout, target));
        }
        std::thread::sleep(Duration::from_millis(50));
    }
}

fn inspect() -> Result<(), String> {
    println!("Before: {:#?}", desktop::read_layout().map_err(|e| e.message())?);
    let (layout, target) = prepare_desktop()?;
    println!("After: {layout:#?}\nTarget: {target:?}");
    Ok(())
}

fn make_clip(path: &str) -> Result<(), String> {
    let spec = clip::ClipSpec { width: 3840, height: 2160, fps: 30, seconds: 20, bitrate: 20_000_000 };
    start_media()
        .and_then(|()| clip::write_clip(path.as_ref(), &spec))
        .map_err(|e| format!("Cannot make the clip: {}", e.message()))
}

/// Starts COM and Media Foundation. Both last until the process ends.
fn start_media() -> windows::core::Result<()> {
    use windows::Win32::Media::MediaFoundation::{MF_VERSION, MFSTARTUP_LITE, MFStartup};
    use windows::Win32::System::Com::{COINIT_MULTITHREADED, CoInitializeEx};
    unsafe {
        CoInitializeEx(None, COINIT_MULTITHREADED).ok()?;
        MFStartup(MF_VERSION, MFSTARTUP_LITE)
    }
}

fn play(file: &str, options: &[String]) -> Result<(), String> {
    use windows::Win32::UI::WindowsAndMessaging::{
        DestroyWindow, GetSystemMetrics, IsWindow, SM_CXSCREEN, SM_CYSCREEN,
    };

    let (mut window, mut hidden, mut pause) = (false, false, true);
    let (mut mode, mut seconds) = (None, None);
    let mut options = options.iter();
    while let Some(option) = options.next() {
        match option.as_str() {
            "--window" => window = true,
            "--hidden" => hidden = true,
            "--no-pause" => pause = false,
            "--present" => {
                mode = Some(match options.next().map(String::as_str) {
                    Some("blt") => render::PresentMode::Blt,
                    Some("flip") => render::PresentMode::Flip,
                    _ => return Err(USAGE.to_string()),
                })
            }
            "--seconds" => {
                let value = options.next().and_then(|v| v.parse().ok());
                seconds = Some(value.ok_or(USAGE)?);
            }
            _ => return Err(USAGE.to_string()),
        }
    }

    // Open the file first, so a bad one never touches the desktop.
    let media = start_media()
        .and_then(|()| play::Media::open(file.as_ref()))
        .map_err(|e| format!("Cannot play this file: {}", e.message()))?;

    let text = |e: windows::core::Error| format!("Playback stopped: {}", e.message());
    let (hwnd, default) = if window || hidden {
        (desktop::create_test_window().map_err(text)?, render::PresentMode::Flip)
    } else {
        let (layout, target) = prepare_desktop()?;
        let target = target.ok_or_else(|| {
            format!("This desktop layout is not supported, so nothing was changed.\n{layout:#?}")
        })?;
        let (w, h) = unsafe { (GetSystemMetrics(SM_CXSCREEN), GetSystemMetrics(SM_CYSCREEN)) };
        let hwnd = desktop::create_wallpaper_window(target, w, h).map_err(text)?;
        (hwnd, desktop::default_present(target))
    };

    let mut player = play::Player::new(file.into(), hwnd, mode.unwrap_or(default), media);
    player.show = !hidden;
    player.pause_when_covered = pause;
    player.stop_after = seconds;
    let result = player.run();
    // Free the swap chain before its window goes away.
    drop(player);
    unsafe {
        if IsWindow(Some(hwnd)).as_bool() {
            let _ = DestroyWindow(hwnd);
        }
    }
    match result {
        Ok(true) => Ok(()),
        Ok(false) if window => Ok(()),
        Ok(false) => Err("The desktop restarted. Run the command again.".to_string()),
        Err(e) => Err(text(e)),
    }
}
