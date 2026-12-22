//! Makes a picture file from a video, a GIF or a scene. Every function here
//! takes a moment and works on any thread; the errors are plain sentences.

use std::fs;
use std::path::Path;
use std::ptr::null_mut;

use engine::gif::{Reader, is_gif};
use engine::scene::show::SceneSetup;
use engine::still::{SEARCH_TIME, brightness, limited, pick_still};
use objc2::AllocAnyThread;
use objc2::rc::autoreleasepool;
use objc2_app_kit::{NSBitmapImageFileType, NSBitmapImageRep, NSImageCompressionFactor};
use objc2_av_foundation::{AVAssetImageGenerator, AVURLAsset};
use objc2_core_foundation::{CGPoint, CGRect, CGSize};
use objc2_core_graphics::*;
use objc2_core_media::{CMTime, kCMTimeZero};
use objc2_foundation::{NSDictionary, NSNumber, NSString, NSURL};

/// The longer side of the still, at most.
const MAX_SIDE: u32 = 3840;
/// Looked at in a video while searching for a picture that is not black.
const STEP: i64 = 2_500_000;
const SMALL: (u32, u32) = (128, 72);
const SECOND: i32 = 10_000_000;

const NO_PICTURES: &str = "This video has no pictures";
const NOT_WRITTEN: &str = "The still could not be saved";

/// Writes the first picture that is not almost black to `out`, as a JPEG. If
/// it fails, `out` is as it was before.
pub fn make_still(media: &Path, out: &Path) -> Result<(), String> {
    make_thumbnail(media, out, MAX_SIDE)
}

/// The same, with the longer side at most `max_side`. Never made larger.
pub fn make_thumbnail(media: &Path, out: &Path, max_side: u32) -> Result<(), String> {
    autoreleasepool(|_| {
        if is_gif(media) {
            gif_picture(media, out, max_side)
        } else {
            video_picture(media, out, max_side)
        }
    })
}

/// A picture of a scene as it looks now.
pub fn make_scene_picture(setup: SceneSetup, out: &Path, max_side: u32) -> Result<(), String> {
    autoreleasepool(|_| {
        let pixels = crate::scene::pixels(setup)?;
        save_pixels(setup.size, &pixels, out, max_side)
    })
}

fn save_pixels(size: (u32, u32), bgra: &[u8], out: &Path, max_side: u32) -> Result<(), String> {
    let image = crate::gif::image(size, bgra).ok_or(NOT_WRITTEN)?;
    save(&image, out, max_side)
}

fn gif_picture(media: &Path, out: &Path, max_side: u32) -> Result<(), String> {
    let mut reader = Reader::open(media).map_err(|p| p.text)?;
    let size = reader.size();
    let mut first: Option<Vec<u8>> = None;
    let mut problem = None;
    let mut last = 0;
    let mut frames = 0;
    let picked = pick_still(std::iter::from_fn(|| match reader.next() {
        Ok(Some(shown)) if shown.time < SEARCH_TIME => {
            if first.is_none() {
                first = Some(reader.pixels().to_vec());
            }
            (last, frames) = (shown.time, frames + 1);
            Some((shown.time, brightness(reader.pixels())))
        }
        Ok(_) => None,
        Err(p) => {
            problem = Some(p.text);
            None
        }
    }));
    let first = first.ok_or_else(|| problem.unwrap_or_else(|| NO_PICTURES.into()))?;
    // The search stopped at the picture it chose; if all were dark, it went on
    // past the first one, which is the choice then.
    let chosen = if frames > 1 && picked == last {
        reader.pixels()
    } else {
        &first
    };
    save_pixels(size, chosen, out, max_side)
}

fn side(size: (u32, u32)) -> CGSize {
    CGSize {
        width: f64::from(size.0),
        height: f64::from(size.1),
    }
}

fn video_picture(media: &Path, out: &Path, max_side: u32) -> Result<(), String> {
    let url = NSURL::fileURLWithPath(&NSString::from_str(&media.to_string_lossy()));
    // SAFETY: plain AVFoundation objects, used on this thread only.
    let generator = unsafe {
        let asset = AVURLAsset::URLAssetWithURL_options(&url, None);
        let generator = AVAssetImageGenerator::assetImageGeneratorWithAsset(&asset);
        generator.setAppliesPreferredTrackTransform(true);
        generator.setRequestedTimeToleranceBefore(kCMTimeZero);
        generator.setRequestedTimeToleranceAfter(kCMTimeZero);
        generator
    };
    // Waits for the picture, which is wanted here: this is a worker thread.
    #[allow(deprecated)]
    let at = |time: i64| unsafe {
        generator.copyCGImageAtTime_actualTime_error(CMTime::new(time, SECOND), null_mut())
    };
    // SAFETY: only sets a size.
    unsafe { generator.setMaximumSize(side(SMALL)) };
    let times = (0..SEARCH_TIME / STEP).map(|n| n * STEP);
    let picked = pick_still(times.map_while(|time| {
        let image = at(time).ok()?;
        let (_, pixels) = pixels(&image, SMALL.0)?;
        Some((time, brightness(&pixels)))
    }));
    // SAFETY: as above.
    unsafe { generator.setMaximumSize(side((max_side, max_side))) };
    let image = at(picked).map_err(|e| {
        tracing::warn!(code = e.code(), "no picture could be read");
        NO_PICTURES.to_string()
    })?;
    save(&image, out, max_side)
}

/// The picture drawn anew, not larger than `max_side`: blue first, on black.
fn pixels(image: &CGImage, max_side: u32) -> Option<((u32, u32), Vec<u8>)> {
    let whole = (
        CGImage::width(Some(image)) as u32,
        CGImage::height(Some(image)) as u32,
    );
    if whole.0 == 0 || whole.1 == 0 {
        return None;
    }
    let size = limited(whole, max_side.max(1));
    let (width, height) = (size.0 as usize, size.1 as usize);
    let mut pixels = vec![0u8; width * height * 4];
    // SAFETY: a name that CoreGraphics defines for as long as it is loaded.
    let colours = CGColorSpace::with_name(Some(unsafe { kCGColorSpaceSRGB }))?;
    let layout = CGImageByteOrderInfo::Order32Little.0 | CGImageAlphaInfo::NoneSkipFirst.0;
    // SAFETY: `pixels` has `height` rows of `width` pixels of four bytes, and
    // outlives the context.
    let context = unsafe {
        CGBitmapContextCreate(
            pixels.as_mut_ptr().cast(),
            width,
            height,
            8,
            width * 4,
            Some(&colours),
            layout,
        )
    }?;
    let area = CGRect {
        origin: CGPoint { x: 0.0, y: 0.0 },
        size: side(size),
    };
    CGContext::set_interpolation_quality(Some(&context), CGInterpolationQuality::High);
    CGContext::draw_image(Some(&context), area, Some(image));
    drop(context);
    Some((size, pixels))
}

/// Writes a temporary file first, so that there is never half a picture.
fn save(image: &CGImage, out: &Path, max_side: u32) -> Result<(), String> {
    let bytes = jpeg(image, max_side).ok_or(NOT_WRITTEN)?;
    let mut name = out.file_name().unwrap_or_default().to_owned();
    name.push(".tmp");
    let temporary = out.with_file_name(name);
    let written = fs::write(&temporary, bytes).and_then(|()| {
        fs::File::open(&temporary)?.sync_all()?;
        fs::rename(&temporary, out)
    });
    written.map_err(|e| {
        tracing::warn!(reason = %e.kind(), "{NOT_WRITTEN}");
        let _ = fs::remove_file(&temporary);
        NOT_WRITTEN.to_string()
    })
}

fn jpeg(image: &CGImage, max_side: u32) -> Option<Vec<u8>> {
    let (size, pixels) = pixels(image, max_side)?;
    let small = crate::gif::image(size, &pixels)?;
    let picture = NSBitmapImageRep::initWithCGImage(NSBitmapImageRep::alloc(), &small);
    let quality = NSNumber::new_f64(0.9);
    // SAFETY: a number under the name for it.
    let data = unsafe {
        let how =
            NSDictionary::from_retained_objects(&[NSImageCompressionFactor], &[quality.into()]);
        picture.representationUsingType_properties(NSBitmapImageFileType::JPEG, &how)
    }?;
    Some(data.to_vec())
}
