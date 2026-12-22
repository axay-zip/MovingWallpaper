//! What this Mac can play, what a file is, and what the app uses.
//!
//! There is no trial as on Windows: a Mac decodes videos in a process of its
//! own, so nothing measured here would be the file's cost. The formula is
//! used instead.

use std::path::Path;
use std::sync::Mutex;
use std::time::Instant;

use engine::estimate::{Limits, Media};
use objc2::rc::autoreleasepool;
use objc2_av_foundation::{AVMediaTypeVideo, AVURLAsset};
use objc2_core_media::CMFormatDescription;
use objc2_foundation::{NSProcessInfo, NSString, NSURL};
use objc2_metal::{MTLCreateSystemDefaultDevice, MTLDevice};
use protocol::Usage;

use crate::rules::{codec_name, processor_share};

const MISSING: &str = "The file was not found";
const NOT_OPENED: &str = "This video could not be opened";

#[link(name = "VideoToolbox", kind = "framework")]
unsafe extern "C" {
    /// In VideoToolbox's `VTDecompressionSession.h`.
    fn VTIsHardwareDecodeSupported(codec: u32) -> u8;
}

/// Whether the Mac's video hardware plays this codec. `None` if the app does
/// not know the codec.
pub fn hardware(codec: &str) -> Option<bool> {
    let four = match codec {
        "h264" => b"avc1",
        "hevc" => b"hvc1",
        "vp9" => b"vp09",
        "av1" => b"av01",
        "mpeg2" => b"mp2v",
        _ => return None,
    };
    // SAFETY: takes any number.
    Some(unsafe { VTIsHardwareDecodeSupported(u32::from_be_bytes(*four)) } != 0)
}

/// Memory of the computer and its graphics. The Mac does not tell how large a
/// picture its decoder takes.
pub fn limits() -> Limits {
    let device = MTLCreateSystemDefaultDevice();
    let shared = device.as_ref().is_none_or(|d| d.hasUnifiedMemory());
    let graphics = device.map(|d| d.recommendedMaxWorkingSetSize());
    let graphics = graphics.filter(|bytes| *bytes > 0);
    Limits {
        ram_total: NSProcessInfo::processInfo().physicalMemory(),
        ram_free: free_memory(),
        graphics_total: graphics,
        // Not told for the whole computer.
        graphics_free: None,
        shared_memory: shared,
        max_size: None,
    }
}

/// What programs could still get: unused, and files kept only for speed.
fn free_memory() -> u64 {
    let mut count = libc::HOST_VM_INFO64_COUNT;
    // SAFETY: all zeros is a valid value, and the call gets the right size.
    unsafe {
        let mut facts: libc::vm_statistics64 = std::mem::zeroed();
        #[allow(deprecated)] // The advised crate would be one more, for this.
        let host = libc::mach_host_self();
        let result = libc::host_statistics64(
            host,
            libc::HOST_VM_INFO64,
            (&raw mut facts).cast(),
            &mut count,
        );
        if result != libc::KERN_SUCCESS {
            return 0;
        }
        let pages = u64::from(facts.free_count) + u64::from(facts.external_page_count);
        pages * libc::vm_page_size as u64
    }
}

/// What a file is: its size, frame rate, codec and kind.
pub fn describe(path: &Path) -> Result<Media, String> {
    let file_bytes = std::fs::metadata(path).map_err(|_| MISSING)?.len();
    if engine::gif::is_gif(path) {
        return engine::gif::describe(path);
    }
    autoreleasepool(|_| describe_video(path, file_bytes)).ok_or_else(|| NOT_OPENED.into())
}

#[allow(deprecated)] // The newer calls answer later; this waits for the file.
fn describe_video(path: &Path, file_bytes: u64) -> Option<Media> {
    let url = NSURL::fileURLWithPath(&NSString::from_str(&path.to_string_lossy()));
    // SAFETY: plain AVFoundation objects, used on this thread only. A video
    // track's formats are `CMFormatDescription`s, as documented.
    unsafe {
        let asset = AVURLAsset::URLAssetWithURL_options(&url, None);
        let track = asset.tracksWithMediaType(AVMediaTypeVideo?).firstObject()?;
        let size = track.naturalSize();
        let format = track.formatDescriptions().firstObject()?;
        let format = &*objc2::rc::Retained::as_ptr(&format).cast::<CMFormatDescription>();
        Some(Media {
            width: size.width.abs() as u32,
            height: size.height.abs() as u32,
            fps: track.nominalFrameRate(),
            codec: codec_name(format.media_sub_type()).into(),
            ten_bit: ten_bit(format),
            file_bytes,
            kind: "video".into(),
        })
    }
}

/// If the file says so.
fn ten_bit(format: &CMFormatDescription) -> bool {
    use objc2_core_foundation::CFNumber;
    use objc2_core_media::kCMFormatDescriptionExtension_BitsPerComponent as BITS;
    // SAFETY: a name that CoreMedia defines for as long as it is loaded.
    let value = unsafe { format.extension(BITS) };
    value
        .and_then(|v| v.downcast::<CFNumber>().ok())
        .and_then(|n| n.as_i32())
        .is_some_and(|bits| bits > 8)
}

/// Memory the Mac counts for this program, as Activity Monitor shows it. On
/// Apple silicon that includes what the graphics uses.
fn memory() -> u64 {
    // SAFETY: all zeros is a valid value, and version 4 fills this structure.
    unsafe {
        let mut facts: libc::rusage_info_v4 = std::mem::zeroed();
        let result = libc::proc_pid_rusage(
            libc::getpid(),
            libc::RUSAGE_INFO_V4,
            (&raw mut facts).cast(),
        );
        if result == 0 {
            facts.ri_phys_footprint
        } else {
            0
        }
    }
}

/// Seconds of processor time of this program so far.
fn processor_time() -> Option<f64> {
    // SAFETY: all zeros is a valid value, and the call fills it.
    unsafe {
        let mut facts: libc::rusage = std::mem::zeroed();
        if libc::getrusage(libc::RUSAGE_SELF, &mut facts) != 0 {
            return None;
        }
        let seconds = |t: libc::timeval| t.tv_sec as f64 + f64::from(t.tv_usec) / 1e6;
        Some(seconds(facts.ru_utime) + seconds(facts.ru_stime))
    }
}

/// The last reading of `usage`, to work out the processor share since.
static LAST: Mutex<Option<(Instant, f64)>> = Mutex::new(None);

/// What this program uses now. The processor share is over all cores, since
/// the previous call; the first call gives 0. The process that decodes videos
/// is the system's and is not in here.
pub fn usage() -> Usage {
    let now = Instant::now();
    let cpu = processor_time().map_or(0.0, |time| {
        let mut last = LAST.lock().unwrap_or_else(|e| e.into_inner());
        let share = last.map_or(0.0, |(at, before)| {
            let cores = std::thread::available_parallelism().map_or(1, |n| n.get());
            processor_share(time - before, now.duration_since(at).as_secs_f64(), cores)
        });
        *last = Some((now, time));
        share
    });
    Usage {
        ram: memory(),
        graphics: 0,
        cpu,
    }
}
