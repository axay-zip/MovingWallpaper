//! What this computer can play, what a file is, and what the app uses.

use std::fs;
use std::path::Path;
use std::sync::Mutex;
use std::time::Instant;

use engine::estimate::{Limits, Media};
use gstreamer as gst;
use gstreamer_pbutils::prelude::*;
use gstreamer_pbutils::{Discoverer, DiscovererVideoInfo};
use protocol::Usage;

const NOT_OPENED: &str = "This video could not be opened";

/// GStreamer's names for the codecs the app knows.
const CODECS: [(&str, &str); 7] = [
    ("h264", "video/x-h264"),
    ("hevc", "video/x-h265"),
    ("vp8", "video/x-vp8"),
    ("vp9", "video/x-vp9"),
    ("av1", "video/x-av1"),
    ("mpeg2", "video/mpeg, mpegversion=(int)2"),
    ("mpeg4", "video/mpeg, mpegversion=(int)4"),
];

fn kinds() -> impl Iterator<Item = (&'static str, gst::Caps)> {
    let read = |(name, caps): (_, &str)| Some((name, caps.parse().ok()?));
    CODECS.into_iter().filter_map(read)
}

/// Whether a decoder on the graphics card is installed for this codec. `None`
/// if the app does not know the codec.
pub fn hardware(codec: &str) -> Option<bool> {
    gst::init().ok()?;
    let (_, caps) = kinds().find(|(name, _)| *name == codec)?;
    let kind = gst::ElementFactoryType::DECODER
        | gst::ElementFactoryType::MEDIA_VIDEO
        | gst::ElementFactoryType::HARDWARE;
    let all = gst::ElementFactory::factories_with_type(kind, gst::Rank::MARGINAL);
    let mut fitting = all.into_iter().filter(|f| f.can_sink_any_caps(&caps));
    Some(fitting.next().is_some())
}

/// What a file is: its size, frame rate, codec and kind.
pub fn describe(path: &Path) -> Result<Media, String> {
    let facts = fs::metadata(path).map_err(|_| "The file was not found")?;
    if engine::gif::is_gif(path) {
        return engine::gif::describe(path);
    }
    describe_video(path, facts.len()).ok_or_else(|| NOT_OPENED.into())
}

fn describe_video(path: &Path, file_bytes: u64) -> Option<Media> {
    gst::init().ok()?;
    let path = std::path::absolute(path).ok()?;
    let uri = gst::glib::filename_to_uri(path, None).ok()?;
    let finder = Discoverer::new(gst::ClockTime::from_seconds(5)).ok()?;
    let info = finder.discover_uri(&uri).ok()?;
    let video = info.video_streams().into_iter().next()?;
    let video = video.downcast::<DiscovererVideoInfo>().ok()?;
    let caps = video.caps()?;
    let first = caps.structure(0)?;
    let codec = kinds().find(|(_, known)| caps.can_intersect(known));
    let deep = first
        .get::<u32>("bit-depth-luma")
        .is_ok_and(|bits| bits > 8)
        || first.get::<&str>("profile").is_ok_and(|p| p.contains("10"));
    let rate = video.framerate();
    Some(Media {
        width: video.width(),
        height: video.height(),
        fps: rate.numer() as f32 / rate.denom().max(1) as f32,
        codec: codec.map_or("other", |(name, _)| name).into(),
        ten_bit: deep,
        file_bytes,
        kind: "video".into(),
    })
}

/// The value of `name:` in kB, as the files in /proc have it.
fn value(text: &str, name: &str) -> u64 {
    let mut lines = text.lines().filter_map(|l| l.strip_prefix(name));
    let number = lines.find_map(|l| l.strip_prefix(':')?.split_whitespace().next());
    number.and_then(|n| n.parse::<u64>().ok()).unwrap_or(0) * 1024
}

/// Memory of the computer. Linux has no common way to ask about the graphics
/// card's.
pub fn limits() -> Limits {
    let text = fs::read_to_string("/proc/meminfo").unwrap_or_default();
    Limits {
        ram_total: value(&text, "MemTotal"),
        ram_free: value(&text, "MemAvailable"),
        graphics_total: None,
        graphics_free: None,
        shared_memory: true,
        max_size: None,
    }
}

/// Has the C library give memory back sooner. By itself it starts to keep
/// blocks as large as a video's pictures once a few were freed, and has a pool
/// of memory for each of the decoder's threads. To be called at the start.
pub fn keep_memory_small() {
    #[cfg(target_env = "gnu")]
    // SAFETY: sets two numbers, before there are other threads.
    unsafe {
        libc::mallopt(libc::M_MMAP_THRESHOLD, 256 * 1024);
        libc::mallopt(libc::M_ARENA_MAX, 2);
    }
}

/// Seconds of processor time of this program so far.
fn processor_time() -> f64 {
    // SAFETY: all zeros is a valid value, and the call fills it.
    let facts = unsafe {
        let mut facts: libc::rusage = std::mem::zeroed();
        libc::getrusage(libc::RUSAGE_SELF, &mut facts);
        facts
    };
    let seconds = |t: libc::timeval| t.tv_sec as f64 + t.tv_usec as f64 / 1e6;
    seconds(facts.ru_utime) + seconds(facts.ru_stime)
}

/// The last reading of `usage`, to work out the processor share since.
static LAST: Mutex<Option<(Instant, f64)>> = Mutex::new(None);

/// What this program uses now. What it shares with others counts in part. The
/// processor share is over all cores, since the previous call.
pub fn usage() -> Usage {
    let (now, time) = (Instant::now(), processor_time());
    let last = LAST
        .lock()
        .unwrap_or_else(|e| e.into_inner())
        .replace((now, time));
    let cpu = last.map_or(0.0, |(at, before)| {
        let cores = std::thread::available_parallelism().map_or(1, |n| n.get()) as f64;
        let passed = now.duration_since(at).as_secs_f64().max(0.001);
        ((time - before) / passed / cores * 100.0).clamp(0.0, 100.0)
    });
    let text = fs::read_to_string("/proc/self/smaps_rollup").unwrap_or_default();
    Usage {
        ram: value(&text, "Pss"),
        graphics: 0,
        cpu: cpu as f32,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn values_from_proc() {
        let text = "Rss:   100 kB\nPss:    12 kB\nPss_Anon:  3 kB\n";
        assert_eq!(value(text, "Pss"), 12 * 1024);
        assert_eq!(value(text, "Swap"), 0);
        assert!(limits().ram_total >= limits().ram_free && limits().ram_free > 0);
        assert!(usage().ram > 100_000);
    }

    #[test]
    fn unknown_codecs_are_not_judged() {
        assert_eq!(hardware("cinepak"), None);
        assert!(hardware("h264").is_some());
    }
}
