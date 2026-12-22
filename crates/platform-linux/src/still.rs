//! Makes a picture file from a video, a GIF or a scene. Every function here
//! takes a moment and works on any thread; the errors are plain sentences.

use std::fs;
use std::path::Path;

use engine::gif::{Reader, is_gif};
use engine::scene::show::SceneSetup;
use engine::still::{SEARCH_TIME, brightness, limited, pick_still};
use gst::prelude::*;
use gstreamer as gst;
use gstreamer_app::AppSink;
use gstreamer_video as gst_video;

const SMALL: (u32, u32) = (128, 72);
const PATIENCE: gst::ClockTime = gst::ClockTime::from_seconds(10);

const NO_PICTURES: &str = "This video has no pictures";
const NOT_WRITTEN: &str = "The picture could not be saved";

/// Writes the first picture that is not almost black to `out`, as a JPEG with
/// the longer side at most `max_side`. If it fails, `out` is as before.
pub fn make_thumbnail(media: &Path, out: &Path, max_side: u32) -> Result<(), String> {
    gst::init().map_err(|_| NOT_WRITTEN)?;
    let (sample, size) = if is_gif(media) {
        gif_picture(media)?
    } else {
        video_picture(media)?
    };
    save(&sample, limited(size, max_side.max(1)), out)
}

/// A picture of a scene as it looks now.
pub fn make_scene_picture(setup: SceneSetup, out: &Path, max_side: u32) -> Result<(), String> {
    gst::init().map_err(|_| NOT_WRITTEN)?;
    let pixels = crate::scene::pixels(setup)?;
    let sample = sample(setup.size, pixels)?;
    save(&sample, limited(setup.size, max_side.max(1)), out)
}

fn caps(kind: &str, (width, height): (u32, u32)) -> gst::Caps {
    gst::Caps::builder(kind)
        .field("width", width as i32)
        .field("height", height as i32)
        .field("pixel-aspect-ratio", gst::Fraction::new(1, 1))
        .build()
}

fn sample(size: (u32, u32), bgrx: Vec<u8>) -> Result<gst::Sample, String> {
    let mut caps = caps("video/x-raw", size);
    let c = caps.make_mut();
    c.set("format", "BGRx");
    c.set("framerate", gst::Fraction::new(0, 1));
    let buffer = gst::Buffer::from_mut_slice(bgrx);
    Ok(gst::Sample::builder().buffer(&buffer).caps(&caps).build())
}

fn gif_picture(media: &Path) -> Result<(gst::Sample, (u32, u32)), String> {
    let mut reader = Reader::open(media).map_err(|p| p.text)?;
    let size = reader.size();
    let mut first: Option<Vec<u8>> = None;
    let mut problem = None;
    loop {
        match reader.next() {
            Ok(Some(shown)) if shown.time < SEARCH_TIME => {
                let bright = brightness(reader.pixels());
                let times = [(0, 0.0), (1, bright)];
                if pick_still(times.into_iter()) == 1 {
                    return Ok((sample(size, reader.pixels().to_vec())?, size));
                }
                first.get_or_insert_with(|| reader.pixels().to_vec());
            }
            Ok(_) => break,
            Err(p) => {
                problem = Some(p.text);
                break;
            }
        }
    }
    let first = first.ok_or_else(|| problem.unwrap_or_else(|| NO_PICTURES.into()))?;
    Ok((sample(size, first)?, size))
}

/// Stops the decoder however the search ends.
struct Running(gst::Pipeline);

impl Drop for Running {
    fn drop(&mut self) {
        let _ = self.0.set_state(gst::State::Null);
    }
}

fn video_picture(media: &Path) -> Result<(gst::Sample, (u32, u32)), String> {
    let plain = |e: &dyn std::fmt::Display| {
        tracing::warn!("no picture could be read: {e}");
        NO_PICTURES.to_string()
    };
    let path = std::path::absolute(media).map_err(|e| plain(&e))?;
    let uri = gst::glib::filename_to_uri(path, None).map_err(|e| plain(&e))?;
    let text = "uridecodebin name=file ! videoconvert ! video/x-raw,format=BGRx \
                ! appsink name=out sync=false max-buffers=1";
    let parts = gst::parse::launch(text).map_err(|e| plain(&e))?;
    let parts = parts.downcast::<gst::Pipeline>().map_err(|_| NO_PICTURES)?;
    let running = Running(parts);
    let file = running.0.by_name("file").ok_or(NO_PICTURES)?;
    file.set_property("uri", uri.as_str());
    let out = running.0.by_name("out").ok_or(NO_PICTURES)?;
    let out = out.downcast::<AppSink>().map_err(|_| NO_PICTURES)?;
    running
        .0
        .set_state(gst::State::Playing)
        .map_err(|e| plain(&e))?;

    let mut first = None;
    // Every tenth of a second is enough to find the end of a dark start.
    let mut next = 0;
    while let Some(found) = out.try_pull_sample(PATIENCE) {
        let time = found.buffer().and_then(|b| b.pts());
        let time = time.map_or(0, |t| (t.nseconds() / 100) as i64);
        if time >= SEARCH_TIME {
            break;
        }
        if time < next {
            continue;
        }
        next = time + 1_000_000;
        let mut small = caps("video/x-raw", SMALL);
        small.make_mut().set("format", "BGRx");
        let small = gst_video::convert_sample(&found, &small, Some(PATIENCE));
        let small = small.map_err(|e| plain(&e))?;
        let bright = small.buffer().and_then(|b| b.map_readable().ok());
        let bright = bright.map_or(0.0, |b| brightness(&b));
        if pick_still([(0, 0.0), (1, bright)].into_iter()) == 1 {
            first = Some(found);
            break;
        }
        first.get_or_insert(found);
    }
    let found = first.ok_or(NO_PICTURES)?;
    let info = found.caps().map(gst_video::VideoInfo::from_caps);
    let info = info.and_then(Result::ok).ok_or(NO_PICTURES)?;
    // Some videos have pixels that are wider than high.
    let shape = info.par();
    let wide = u64::from(info.width()) * shape.numer().max(1) as u64;
    let width = u32::try_from(wide / shape.denom().max(1) as u64).unwrap_or(info.width());
    Ok((found, (width.max(1), info.height())))
}

/// Writes a temporary file first, so that there is never half a picture.
fn save(sample: &gst::Sample, size: (u32, u32), out: &Path) -> Result<(), String> {
    let plain = |e: &dyn std::fmt::Display| {
        tracing::warn!("{NOT_WRITTEN}: {e}");
        NOT_WRITTEN.to_string()
    };
    let picture = gst_video::convert_sample(sample, &caps("image/jpeg", size), Some(PATIENCE));
    let picture = picture.map_err(|e| plain(&e))?;
    let bytes = picture.buffer().ok_or(NOT_WRITTEN)?;
    let bytes = bytes.map_readable().map_err(|e| plain(&e))?;
    let mut name = out.file_name().unwrap_or_default().to_owned();
    name.push(".tmp");
    let temporary = out.with_file_name(name);
    let written = fs::write(&temporary, &bytes).and_then(|()| fs::rename(&temporary, out));
    written.map_err(|e| {
        let _ = fs::remove_file(&temporary);
        plain(&e.kind())
    })
}
