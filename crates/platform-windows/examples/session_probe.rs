//! Measures what playing a file costs, without showing anything:
//! `cargo run --release -p platform-windows --example session_probe -- <file>`
//!
//! Prints the memory of its own process with one and with two surfaces of
//! 3840x2160, in each state of a session, and over 20 pauses.
//!
//! `session_probe --gif <seconds> [width height pictures]` makes a GIF, by
//! default of 200 pictures of 1920x1080, in a temporary folder and plays it on one surface for that long, with the
//! figures at the start and the end. The GIF is deleted afterwards.

use std::error::Error;
use std::path::Path;
use std::sync::mpsc::{Receiver, channel};
use std::time::{Duration, Instant};

use platform_windows::{
    SURFACE_CLASS, Session, SessionEvent, SessionOptions, Surface, enable_dpi_awareness,
};
use windows::Win32::Foundation::{HWND, LPARAM, LRESULT, WPARAM};
use windows::Win32::Graphics::Dxgi::*;
use windows::Win32::System::LibraryLoader::GetModuleHandleW;
use windows::Win32::System::ProcessStatus::*;
use windows::Win32::System::Threading::{GetCurrentProcess, GetProcessTimes};
use windows::Win32::UI::WindowsAndMessaging::*;
use windows::core::Interface;

const SIZE: (i32, i32) = (3840, 2160);
const CYCLES: u32 = 20;

type Outcome<T> = Result<T, Box<dyn Error>>;

#[derive(Clone, Copy)]
struct Memory {
    ram: f64,
    graphics: f64,
}

/// Reads this process's memory, in MB of 1,048,576 bytes.
struct Meter {
    adapter: IDXGIAdapter3,
}

impl Meter {
    fn new() -> Outcome<Self> {
        let factory: IDXGIFactory1 = unsafe { CreateDXGIFactory1()? };
        let adapter = unsafe { factory.EnumAdapters1(0)? }.cast()?;
        Ok(Meter { adapter })
    }

    fn read(&self) -> Outcome<Memory> {
        let mut counters = PROCESS_MEMORY_COUNTERS_EX2::default();
        let size = size_of_val(&counters) as u32;
        unsafe { GetProcessMemoryInfo(GetCurrentProcess(), (&raw mut counters).cast(), size)? };
        let mut graphics = 0;
        for group in [
            DXGI_MEMORY_SEGMENT_GROUP_LOCAL,
            DXGI_MEMORY_SEGMENT_GROUP_NON_LOCAL,
        ] {
            let mut info = DXGI_QUERY_VIDEO_MEMORY_INFO::default();
            unsafe { self.adapter.QueryVideoMemoryInfo(0, group, &mut info)? };
            graphics += info.CurrentUsage;
        }
        let mb = |bytes: u64| bytes as f64 / 1_048_576.0;
        Ok(Memory {
            // The same figure as "Memory" in Task Manager.
            ram: mb(counters.PrivateWorkingSetSize as u64),
            graphics: mb(graphics),
        })
    }

    fn print(&self, what: &str) -> Outcome<Memory> {
        let now = self.read()?;
        println!(
            "{what:<34} RAM {:6.1} MB   graphics {:6.1} MB",
            now.ram, now.graphics
        );
        Ok(now)
    }

    /// Averages over some seconds of playing, with the processor time.
    fn watch(&self, what: &str, seconds: u32) -> Outcome<Memory> {
        let (start, before) = (Instant::now(), processor_time()?);
        let (mut ram, mut graphics) = (0.0, 0.0);
        for _ in 0..seconds {
            std::thread::sleep(Duration::from_secs(1));
            let now = self.read()?;
            ram += now.ram / f64::from(seconds);
            graphics += now.graphics / f64::from(seconds);
        }
        let used = processor_time()? - before;
        let cores = std::thread::available_parallelism()?.get() as f64;
        let cpu = used / start.elapsed().as_secs_f64() / cores * 100.0;
        println!(
            "{what:<34} RAM {ram:6.1} MB   graphics {graphics:6.1} MB   CPU {cpu:.2}% of the computer"
        );
        Ok(Memory { ram, graphics })
    }
}

fn processor_time() -> Outcome<f64> {
    let [mut made, mut ended, mut kernel, mut user] = Default::default();
    unsafe {
        GetProcessTimes(
            GetCurrentProcess(),
            &mut made,
            &mut ended,
            &mut kernel,
            &mut user,
        )?;
    }
    let ticks = |t: windows::Win32::Foundation::FILETIME| {
        (u64::from(t.dwHighDateTime) << 32 | u64::from(t.dwLowDateTime)) as f64
    };
    Ok((ticks(kernel) + ticks(user)) / 10_000_000.0)
}

unsafe extern "system" fn window_proc(h: HWND, message: u32, w: WPARAM, l: LPARAM) -> LRESULT {
    unsafe { DefWindowProcW(h, message, w, l) }
}

/// A window that is never shown.
fn hidden_window() -> windows::core::Result<Surface> {
    let ex = WS_EX_NOACTIVATE | WS_EX_TOOLWINDOW | WS_EX_TRANSPARENT;
    let (width, height) = SIZE;
    let hwnd = unsafe {
        // Sessions refuse windows of any other class.
        let module = GetModuleHandleW(None)?.into();
        let class = WNDCLASSW {
            lpfnWndProc: Some(window_proc),
            hInstance: module,
            lpszClassName: SURFACE_CLASS,
            ..Default::default()
        };
        RegisterClassW(&class);
        let name = SURFACE_CLASS;
        let module = Some(module);
        CreateWindowExW(
            ex, name, None, WS_POPUP, 0, 0, width, height, None, None, module, None,
        )?
    };
    Ok(Surface {
        display: format!("{hwnd:?}"),
        hwnd: hwnd.0 as isize,
    })
}

fn wait_for(events: &Receiver<SessionEvent>, wanted: fn(&SessionEvent) -> bool) -> Outcome<()> {
    loop {
        match events.recv_timeout(Duration::from_secs(10))? {
            SessionEvent::Failed(text) => return Err(text.into()),
            event if wanted(&event) => {
                if let SessionEvent::FirstFrame { hardware } = event {
                    println!("  first frame, decoded by the graphics card: {hardware}");
                }
                return Ok(());
            }
            _ => {}
        }
    }
}

/// Frees all but the last picture, and returns how many ms that took.
fn keep(session: &mut Session, events: &Receiver<SessionEvent>) -> Outcome<u128> {
    let begun = Instant::now();
    session.release(true);
    wait_for(events, is_released)?;
    Ok(begun.elapsed().as_millis())
}

fn is_first(event: &SessionEvent) -> bool {
    matches!(event, SessionEvent::FirstFrame { .. })
}

fn is_released(event: &SessionEvent) -> bool {
    *event == SessionEvent::Released
}

/// Pictures at 20 per second, each one a whole new picture.
fn make_gif(path: &Path, size: (u16, u16), pictures: u32) -> Outcome<()> {
    let palette: Vec<u8> = (0..=255u8).flat_map(|i| [i, 255 - i, i / 2]).collect();
    let mut encoder = gif::Encoder::new(std::fs::File::create(path)?, size.0, size.1, &palette)?;
    for picture in 0..pictures {
        let mut pixels = Vec::with_capacity(usize::from(size.0) * usize::from(size.1));
        for y in 0..u32::from(size.1) {
            for x in 0..u32::from(size.0) {
                // Moving bands with a little grain, so that nothing is flat.
                let grain = (x.wrapping_mul(2_654_435_761) ^ y.wrapping_mul(40_503)) >> 29;
                pixels.push(((x / 6 + y / 6 + picture * 5 + grain) & 255) as u8);
            }
        }
        let mut frame = gif::Frame::from_indexed_pixels(size.0, size.1, pixels, None);
        frame.delay = 5;
        encoder.write_frame(&frame)?;
    }
    Ok(())
}

/// Plays a GIF that is made here, and prints the memory at both ends.
fn gif_soak(seconds: u32, size: (u16, u16), pictures: u32) -> Outcome<()> {
    let folder = std::env::temp_dir().join(format!("gif-soak-{}", std::process::id()));
    std::fs::create_dir_all(&folder)?;
    let file = folder.join("soak.gif");
    let result = make_gif(&file, size, pictures).and_then(|()| play_gif(&file, seconds));
    let _ = std::fs::remove_dir_all(&folder);
    result
}

fn play_gif(file: &Path, seconds: u32) -> Outcome<()> {
    println!("GIF of {} MB", std::fs::metadata(file)?.len() / 1_048_576);
    enable_dpi_awareness()?;
    let window = hidden_window()?;
    let meter = Meter::new()?;
    meter.print("before anything")?;
    let options = SessionOptions {
        volume: 0.0,
        max_fps: None,
        speed: 1.0,
        fit: engine::Fit::Fill,
        span: None,
    };
    // Time to the first picture when starting at the start and near the end
    // (picture 195 of 200, 50 ms each), as after a pause.
    for at in [0, 195 * 500_000] {
        let (sender, events) = channel();
        let begun = Instant::now();
        let mut once = Session::start_hidden(file, vec![window.clone()], options, at, sender);
        wait_for(&events, is_first)?;
        println!(
            "  first picture from {at}: {} ms",
            begun.elapsed().as_millis()
        );
        once.release(false);
        wait_for(&events, is_released)?;
    }
    let (sender, events) = channel();
    let mut session = Session::start_hidden(file, vec![window.clone()], options, 0, sender);
    wait_for(&events, is_first)?;
    // The first seconds are the opening of the file and the first loop.
    let start = meter.watch("start (first 10 s)", 10)?;
    let steps = (seconds.saturating_sub(20) / 10).max(1);
    for step in 1..=steps {
        meter.watch(&format!("after {} s", 10 + step * 10), 10)?;
    }
    let end = meter.watch("end (last 10 s)", 10)?;
    println!(
        "  changed by RAM {:+.1} MB, graphics {:+.1} MB",
        end.ram - start.ram,
        end.graphics - start.graphics
    );
    session.release(false);
    wait_for(&events, is_released)?;
    let hwnd = HWND(window.hwnd as *mut _);
    assert!(!unsafe { IsWindowVisible(hwnd) }.as_bool());
    unsafe { DestroyWindow(hwnd)? };
    Ok(())
}

fn main() -> Outcome<()> {
    let mut args = std::env::args_os().skip(1);
    let file = args.next().ok_or("usage: session_probe <file>")?;
    if file == "--gif" {
        let mut number = || -> Outcome<Option<u32>> {
            args.next()
                .map(|a| Ok(a.to_string_lossy().parse()?))
                .transpose()
        };
        let seconds =
            number()?.ok_or("usage: session_probe --gif <seconds> [width height pictures]")?;
        let size = (
            number()?.unwrap_or(1920) as u16,
            number()?.unwrap_or(1080) as u16,
        );
        return gif_soak(seconds, size, number()?.unwrap_or(200));
    }
    let file = Path::new(&file);
    let options = SessionOptions {
        volume: 0.0,
        max_fps: None,
        speed: 1.0,
        fit: engine::Fit::Fill,
        span: None,
    };
    enable_dpi_awareness()?;
    let windows = [hidden_window()?, hidden_window()?];
    let meter = Meter::new()?;
    meter.print("before anything")?;

    println!("\nOne surface, then two:");
    let (sender, events) = channel();
    let mut session = Session::start_hidden(file, windows[..1].to_vec(), options, 0, sender);
    wait_for(&events, is_first)?;
    let one = meter.watch("playing on one", 10)?;
    session.set_surfaces(windows.to_vec());
    std::thread::sleep(Duration::from_secs(1));
    let two = meter.watch("playing on two", 10)?;
    println!(
        "  the second one adds {:.1} MB of graphics memory",
        two.graphics - one.graphics
    );

    println!("\nOnly the last picture:");
    keep(&mut session, &events)?;
    std::thread::sleep(Duration::from_secs(1));
    meter.print("kept on two")?;
    session.resume();
    session.set_surfaces(windows[..1].to_vec());
    std::thread::sleep(Duration::from_secs(3));
    meter.print("resumed on one")?;
    session.hold();
    std::thread::sleep(Duration::from_secs(1));
    meter.print("held on one")?;
    keep(&mut session, &events)?;
    std::thread::sleep(Duration::from_secs(1));
    let kept = meter.print("kept on one")?;

    println!("\n{CYCLES} times resume and keep the last picture:");
    for cycle in 1..=CYCLES {
        session.resume();
        std::thread::sleep(Duration::from_millis(2500));
        let playing = meter.read()?;
        let took = keep(&mut session, &events)?;
        std::thread::sleep(Duration::from_millis(300));
        meter.print(&format!(
            "after {cycle} ({took} ms, playing {:.0} MB)",
            playing.graphics
        ))?;
    }
    std::thread::sleep(Duration::from_secs(15));
    let end = meter.print("15 s later")?;
    println!(
        "  changed by RAM {:+.1} MB, graphics {:+.1} MB",
        end.ram - kept.ram,
        end.graphics - kept.graphics
    );

    let mut at = session.release(false);
    wait_for(&events, is_released)?;
    std::thread::sleep(Duration::from_secs(1));
    let start = meter.print("released")?;

    println!("\n{CYCLES} times start, hold and release:");
    for cycle in 1..=CYCLES {
        let (sender, events) = channel();
        let begun = Instant::now();
        let mut session = Session::start_hidden(file, windows[..1].to_vec(), options, at, sender);
        wait_for(&events, is_first)?;
        let took = begun.elapsed().as_millis();
        std::thread::sleep(Duration::from_secs(1));
        session.hold();
        std::thread::sleep(Duration::from_millis(200));
        at = session.release(false);
        wait_for(&events, is_released)?;
        std::thread::sleep(Duration::from_millis(300));
        meter.print(&format!("after {cycle} (first frame in {took} ms)"))?;
    }
    // Windows takes a moment to collect the last of it.
    for seconds in [1, 4, 10] {
        std::thread::sleep(Duration::from_secs(seconds));
        meter.print(&format!("{seconds} s later"))?;
    }
    let end = meter.read()?;
    println!(
        "  changed by RAM {:+.1} MB, graphics {:+.1} MB",
        end.ram - start.ram,
        end.graphics - start.graphics
    );

    for window in &windows {
        let hwnd = HWND(window.hwnd as *mut _);
        assert!(!unsafe { IsWindowVisible(hwnd) }.as_bool());
        unsafe { DestroyWindow(hwnd)? };
    }
    Ok(())
}
