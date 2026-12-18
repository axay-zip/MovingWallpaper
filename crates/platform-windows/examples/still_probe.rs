//! Measures what making one still costs this process, and whether it is all
//! given back: `cargo run --release -p platform-windows --example still_probe -- <file>`

use std::error::Error;
use std::time::Duration;

use windows::Win32::Graphics::Dxgi::*;
use windows::Win32::System::ProcessStatus::*;
use windows::Win32::System::Threading::GetCurrentProcess;
use windows::core::Interface;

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
}

fn main() -> Outcome<()> {
    let file = std::env::args().nth(1).ok_or("give a video file")?;
    let out = std::env::temp_dir().join("still-probe.jpg");
    let meter = Meter::new()?;
    meter.print("before")?;
    for round in 1..=3 {
        let (f, o) = (file.clone(), out.clone());
        std::thread::spawn(move || platform_windows::make_still(f.as_ref(), &o))
            .join()
            .map_err(|_| "the thread panicked")??;
        meter.print(&format!("after still {round}"))?;
    }
    std::thread::sleep(Duration::from_secs(5));
    meter.print("5 s later")?;
    let _ = std::fs::remove_file(&out);
    Ok(())
}
