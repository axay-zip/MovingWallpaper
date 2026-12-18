//! What this computer can play, and what a file costs.
//!
//! Graphics memory is read with `IDXGIAdapter3::QueryVideoMemoryInfo`, which
//! reports this process only. A trial opens the file on a device of its own,
//! decodes a few frames and takes the difference, so its cost is real.

use std::fs::File;
use std::path::Path;
use std::sync::Mutex;
use std::sync::mpsc;
use std::time::{Duration, Instant};

use engine::estimate::{Limits, Media, Trial};
use protocol::Usage;
use windows::Win32::Foundation::FILETIME;
use windows::Win32::Graphics::Direct3D11::*;
use windows::Win32::Graphics::Dxgi::Common::DXGI_FORMAT_NV12;
use windows::Win32::Graphics::Dxgi::*;
use windows::Win32::Media::MediaFoundation::*;
use windows::Win32::System::ProcessStatus::{GetProcessMemoryInfo, PROCESS_MEMORY_COUNTERS_EX2};
use windows::Win32::System::SystemInformation::{GlobalMemoryStatusEx, MEMORYSTATUSEX};
use windows::Win32::System::Threading::{GetCurrentProcess, GetProcessTimes};
use windows::core::{GUID, HSTRING, Interface};

use crate::gif::is_gif;
use crate::render::create_device;
use crate::source::{Failure, FrameSource};
use crate::video::{MediaRuntime, Video};

/// The longest a trial may take.
pub const TRIAL_LIMIT: Duration = Duration::from_secs(2);
/// Frames decoded in a trial: enough for the decoder to make all its buffers.
const TRIAL_FRAMES: u32 = 12;
/// Below this much memory of its own, a graphics card uses the computer's.
const SHARED_BELOW: u64 = 512 << 20;
pub(crate) const TOO_SLOW: &str = "Trying this file took too long";
const VIDEO_STREAM: u32 = MF_SOURCE_READER_FIRST_VIDEO_STREAM.0 as u32;
/// Sizes asked of the decoder, largest first. The first one it accepts is
/// its limit.
const SIZES: [(u32, u32); 9] = [
    (8192, 8192),
    (8192, 4320),
    (7680, 4320),
    (4096, 4096),
    (4096, 2304),
    (4096, 2160),
    (3840, 2160),
    (2560, 1440),
    (1920, 1088),
];

/// A value Windows did not report is 0; that is unknown, not none.
pub(crate) fn known(value: u64) -> Option<u64> {
    (value > 0).then_some(value)
}

/// Memory of the computer and of its graphics card, and the largest picture
/// the card decodes in this codec (as `describe` names it).
pub fn limits(codec: &str) -> Limits {
    let mut status = MEMORYSTATUSEX {
        dwLength: size_of::<MEMORYSTATUSEX>() as u32,
        ..Default::default()
    };
    let ram = unsafe { GlobalMemoryStatusEx(&mut status) }.is_ok();
    let card = card_memory();
    let shared = card.is_some_and(|c| c.own < SHARED_BELOW);
    Limits {
        ram_total: if ram { status.ullTotalPhys } else { 0 },
        ram_free: if ram { status.ullAvailPhys } else { 0 },
        graphics_total: card.and_then(|c| known(c.own)),
        graphics_free: card.and_then(|c| known(c.budget.saturating_sub(c.used))),
        shared_memory: shared,
        max_size: largest_size(codec),
    }
}

#[derive(Clone, Copy)]
struct CardMemory {
    /// Memory of the card's own.
    own: u64,
    /// What Windows lets this process use, and what it uses.
    budget: u64,
    used: u64,
}

/// The card Direct3D picks when it is not told which: the first.
fn first_card() -> Option<IDXGIAdapter3> {
    let factory: IDXGIFactory1 = unsafe { CreateDXGIFactory1() }.ok()?;
    unsafe { factory.EnumAdapters1(0) }.ok()?.cast().ok()
}

fn card_memory() -> Option<CardMemory> {
    let card = first_card()?;
    let desc = unsafe { card.GetDesc1() }.ok()?;
    let mut info = DXGI_QUERY_VIDEO_MEMORY_INFO::default();
    unsafe { card.QueryVideoMemoryInfo(0, DXGI_MEMORY_SEGMENT_GROUP_LOCAL, &mut info) }.ok()?;
    Some(CardMemory {
        own: desc.DedicatedVideoMemory as u64,
        budget: info.Budget,
        used: info.CurrentUsage,
    })
}

/// Graphics memory this process uses now.
fn graphics_in_use() -> u64 {
    card_memory().map_or(0, |c| c.used)
}

fn decoder_profile(codec: &str) -> Option<GUID> {
    Some(match codec {
        "h264" => D3D11_DECODER_PROFILE_H264_VLD_NOFGT,
        "hevc" => D3D11_DECODER_PROFILE_HEVC_VLD_MAIN,
        "vp9" => D3D11_DECODER_PROFILE_VP9_VLD_PROFILE0,
        "av1" => D3D11_DECODER_PROFILE_AV1_VLD_PROFILE0,
        "mpeg2" => D3D11_DECODER_PROFILE_MPEG2_VLD,
        _ => return None,
    })
}

/// Asks the card's decoder which sizes it takes. `None` when the card does
/// not decode this codec at all, or cannot be asked.
fn largest_size(codec: &str) -> Option<(u32, u32)> {
    let profile = decoder_profile(codec)?;
    let device = create_device().ok()?;
    let video: ID3D11VideoDevice = device.cast().ok()?;
    SIZES.into_iter().find(|&(width, height)| {
        let desc = D3D11_VIDEO_DECODER_DESC {
            Guid: profile,
            SampleWidth: width,
            SampleHeight: height,
            OutputFormat: DXGI_FORMAT_NV12,
        };
        unsafe { video.GetVideoDecoderConfigCount(&desc) }.is_ok_and(|n| n > 0)
    })
}

/// What a file is: its size, frame rate, codec and kind.
pub fn describe(path: &Path) -> Result<Media, String> {
    let file_bytes = std::fs::metadata(path)
        .map_err(|_| crate::source::FILE_MISSING.to_string())?
        .len();
    if is_gif(path) {
        return describe_gif(path, file_bytes);
    }
    describe_video(path, file_bytes).map_err(|f| f.text)
}

fn describe_video(path: &Path, file_bytes: u64) -> Result<Media, Failure> {
    let _runtime = MediaRuntime::start()?;
    unsafe {
        let reader = MFCreateSourceReaderFromURL(&HSTRING::from(path), None)?;
        let native = reader.GetNativeMediaType(VIDEO_STREAM, 0)?;
        let packed = native.GetUINT64(&MF_MT_FRAME_SIZE)?;
        let (width, height) = ((packed >> 32) as u32, packed as u32);
        let fps = native
            .GetUINT64(&MF_MT_FRAME_RATE)
            .ok()
            .map(|r| ((r >> 32) as f32, (r & 0xFFFF_FFFF) as f32))
            .filter(|(_, d)| *d > 0.0)
            .map_or(0.0, |(n, d)| n / d);
        let subtype = native.GetGUID(&MF_MT_SUBTYPE)?;
        let codec = codec_name(&subtype);
        let profile = native.GetUINT32(&MF_MT_VIDEO_PROFILE).ok();
        Ok(Media {
            width,
            height,
            fps,
            ten_bit: is_ten_bit(codec, profile),
            codec: codec.into(),
            file_bytes,
            kind: "video".into(),
        })
    }
}

fn codec_name(subtype: &GUID) -> &'static str {
    match *subtype {
        s if s == MFVideoFormat_H264 => "h264",
        s if s == MFVideoFormat_HEVC => "hevc",
        s if s == MFVideoFormat_VP90 => "vp9",
        s if s == MFVideoFormat_AV1 => "av1",
        s if s == MFVideoFormat_MPEG2 => "mpeg2",
        _ => "other",
    }
}

/// From the profile the file states. HEVC Main 10 and VP9 profiles 2 and 3
/// carry 10 bits; the decoder tells for sure only once it runs, which the
/// trial does.
fn is_ten_bit(codec: &str, profile: Option<u32>) -> bool {
    match (codec, profile) {
        ("hevc", Some(p)) => p == eAVEncH265VProfile_Main_420_10.0 as u32,
        ("vp9", Some(p)) => p >= 2,
        _ => false,
    }
}

fn describe_gif(path: &Path, file_bytes: u64) -> Result<Media, String> {
    const DAMAGED: &str = "This GIF is damaged";
    let file = File::open(path).map_err(|_| crate::source::FILE_MISSING.to_string())?;
    let mut options = ::gif::DecodeOptions::new();
    options.set_color_output(::gif::ColorOutput::Indexed);
    let mut decoder = options.read_info(file).map_err(|_| DAMAGED.to_string())?;
    let (width, height) = (u32::from(decoder.width()), u32::from(decoder.height()));
    // The first frame's delay, in hundredths of a second. Browsers show a
    // delay of 0 or 1 as 10.
    let delay = match decoder.next_frame_info() {
        Ok(Some(frame)) => frame.delay,
        _ => return Err("This GIF has no pictures".into()),
    };
    let delay = if delay <= 1 { 10 } else { delay };
    Ok(Media {
        width,
        height,
        fps: 100.0 / f32::from(delay),
        codec: "gif".into(),
        ten_bit: false,
        file_bytes,
        kind: "gif".into(),
    })
}

/// Opens the file on a device of its own, decodes a few frames and measures
/// what that took. Gives up after `TRIAL_LIMIT`.
pub fn trial(path: &Path) -> Result<Trial, String> {
    let path = path.to_owned();
    within(TRIAL_LIMIT, move || measure(&path))
}

fn measure(path: &Path) -> Result<Trial, String> {
    let graphics_before = graphics_in_use();
    let ram_before = private_bytes();
    let device = create_device().map_err(|e| Failure::from(e).text)?;
    let mut source: Box<dyn FrameSource> = if is_gif(path) {
        Box::new(crate::gif::Gif::open(path, &device).map_err(|f| f.text)?)
    } else {
        Box::new(Video::open(path, &device).map_err(|f| f.text)?)
    };
    // The latest frame is kept, as the player keeps one on its way to the
    // screen. Keeping more would wait for ever: the decoder has only so many.
    let mut latest = None;
    for _ in 0..TRIAL_FRAMES {
        match source.next().map_err(|f| f.text)? {
            Some(frame) => latest = Some(frame),
            None => break,
        }
    }
    if latest.is_none() {
        return Err(crate::source::NO_PICTURES.into());
    }
    let trial = Trial {
        graphics_bytes: graphics_in_use().saturating_sub(graphics_before),
        ram_bytes: private_bytes().saturating_sub(ram_before),
        hardware: source.hardware(),
    };
    Ok(trial)
}

/// Runs `work` on a thread of its own and waits at most `limit` for it.
/// After that the work goes on unseen and its result is dropped.
pub(crate) fn within<T: Send + 'static>(
    limit: Duration,
    work: impl FnOnce() -> Result<T, String> + Send + 'static,
) -> Result<T, String> {
    let (tx, rx) = mpsc::channel();
    std::thread::Builder::new()
        .name("trial".into())
        .spawn(move || {
            let _ = tx.send(work());
        })
        .map_err(|_| TOO_SLOW.to_string())?;
    match rx.recv_timeout(limit) {
        Ok(result) => result,
        Err(_) => Err(TOO_SLOW.into()),
    }
}

/// RAM this process has to itself, as Task Manager shows it. Not what it
/// has reserved: that includes the graphics card's memory as well.
fn private_bytes() -> u64 {
    let mut counters = PROCESS_MEMORY_COUNTERS_EX2::default();
    unsafe {
        GetProcessMemoryInfo(
            GetCurrentProcess(),
            (&mut counters as *mut PROCESS_MEMORY_COUNTERS_EX2).cast(),
            size_of::<PROCESS_MEMORY_COUNTERS_EX2>() as u32,
        )
    }
    .map_or(0, |()| counters.PrivateWorkingSetSize as u64)
}

/// Processor time of this process so far, in 100 ns units.
fn processor_time() -> Option<u64> {
    let (mut created, mut ended, mut kernel, mut user) = Default::default();
    unsafe {
        GetProcessTimes(
            GetCurrentProcess(),
            &mut created,
            &mut ended,
            &mut kernel,
            &mut user,
        )
    }
    .ok()?;
    let value = |t: FILETIME| u64::from(t.dwHighDateTime) << 32 | u64::from(t.dwLowDateTime);
    Some(value(kernel) + value(user))
}

/// The last reading of `usage`, to work out the processor share since.
static LAST: Mutex<Option<(Instant, u64)>> = Mutex::new(None);

/// What this program uses now. The processor share is over all cores, since
/// the previous call; the first call gives 0.
pub fn usage() -> Usage {
    let now = Instant::now();
    let cpu = processor_time().map_or(0.0, |time| {
        let mut last = LAST.lock().unwrap_or_else(|e| e.into_inner());
        let share = last.map_or(0.0, |(at, before)| {
            let wall = now.duration_since(at).as_nanos() as f64 / 100.0;
            let cores = std::thread::available_parallelism().map_or(1, |n| n.get()) as f64;
            let used = time.saturating_sub(before) as f64;
            if wall > 0.0 {
                used / (wall * cores) * 100.0
            } else {
                0.0
            }
        });
        *last = Some((now, time));
        share as f32
    });
    Usage {
        ram: private_bytes(),
        graphics: graphics_in_use(),
        cpu: if cpu.is_finite() { cpu.max(0.0) } else { 0.0 },
    }
}

#[cfg(test)]
mod tests;
