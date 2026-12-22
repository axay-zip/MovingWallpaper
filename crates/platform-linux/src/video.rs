//! Plays a video over and over. GStreamer decodes it on threads of its own;
//! each frame goes straight into memory the desktop reads.

use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex};

use engine::Fit;
use gst::prelude::*;
use gstreamer as gst;
use gstreamer_app::{AppSink, AppSinkCallbacks};
use gstreamer_video::{self as gst_video, VideoFrameExt};

use crate::frames::Frames;
use crate::place::Pace;
use crate::waker::Waker;
use crate::wayland::{Problem, Wayland};
use crate::{Targets, VideoEvent};

#[derive(Debug, Clone, Copy, PartialEq)]
pub struct VideoOptions {
    /// 1.0 is the normal speed.
    pub speed: f32,
    pub fit: Fit,
    /// From 0 (silent) to 1.
    pub volume: f32,
    pub max_fps: Option<f32>,
}

/// What GStreamer's threads leave for the main one.
struct Mail {
    latest: Mutex<Option<gst::Sample>>,
    pace: Mutex<Pace>,
    /// Where the last frame of the video ends, as far as it was seen.
    end: Mutex<gst::ClockTime>,
    /// All of the file's streams are known, and none is a picture.
    no_picture: AtomicBool,
    waker: Waker,
}

/// The parts that turn a file into frames. Dropping it stops them.
struct Pipeline {
    pipeline: gst::Pipeline,
    bus: gst::Bus,
    mail: Arc<Mail>,
}

impl Drop for Pipeline {
    fn drop(&mut self) {
        self.bus.unset_sync_handler();
        let _ = self.pipeline.set_state(gst::State::Null);
    }
}

/// One file, decoded once and shown on any number of displays. Dropping it
/// frees the decoder.
pub struct Video {
    path: PathBuf,
    parts: Pipeline,
    waker: Waker,
    on: Targets,
    options: VideoOptions,
    held: bool,
    frames: Option<Frames>,
    convert: Option<(gst_video::VideoInfo, gst_video::VideoConverter)>,
    /// Where to begin, until the file is open.
    begin: Option<i64>,
    /// Of the newest frame shown, in 100-nanosecond units.
    position: i64,
    /// A shorter end than the file's own, when its sound outlasts the picture.
    stop: Option<gst::ClockTime>,
    /// This computer cannot play sound, so the video goes on without.
    mute: bool,
    missing: Option<String>,
    shown: bool,
    ended: bool,
}

const FLUSH: gst::SeekFlags = gst::SeekFlags::FLUSH
    .union(gst::SeekFlags::SEGMENT)
    .union(gst::SeekFlags::ACCURATE);
const CANNOT: &str = "This video could not be played";

fn plain(e: impl std::fmt::Display) -> String {
    tracing::warn!("GStreamer: {e}");
    CANNOT.into()
}

impl Pipeline {
    fn open(path: &Path, sound: bool, volume: f32, mail: Arc<Mail>) -> Result<Pipeline, String> {
        let path = std::path::absolute(path).map_err(plain)?;
        let uri = gst::glib::filename_to_uri(path, None).map_err(plain)?;
        let pipeline = gst::Pipeline::new();
        let source = gst::ElementFactory::make("uridecodebin")
            .property("uri", uri.as_str())
            .build()
            .map_err(|_| "GStreamer's basic plugins are missing (\"base\")".to_string())?;
        let sink = AppSink::builder()
            .caps(&gst::Caps::new_empty_simple("video/x-raw"))
            .max_buffers(1)
            .drop(true)
            .build();
        let sent = mail.clone();
        let take = move |sink: &AppSink, first: bool| {
            let pulled = if first {
                sink.pull_preroll()
            } else {
                sink.pull_sample()
            };
            let sample = pulled.map_err(|_| gst::FlowError::Eos)?;
            sent.take(sample, first);
            Ok(gst::FlowSuccess::Ok)
        };
        let prerolled = take.clone();
        sink.set_callbacks(
            AppSinkCallbacks::builder()
                .new_preroll(move |s| prerolled(s, true))
                .new_sample(move |s| take(s, false))
                .build(),
        );
        pipeline
            .add_many([&source, sink.upcast_ref()])
            .map_err(plain)?;

        // Fewer threads keep fewer frames in memory.
        source.connect("deep-element-added", false, |v| {
            let element = v.get(2)?.get::<gst::Element>().ok()?;
            if element.has_property("max-threads") {
                element.set_property_from_str("max-threads", "2");
            }
            None
        });
        let (weak, told) = (sink.downgrade(), mail.clone());
        source.connect_no_more_pads(move |_| {
            let input = weak.upgrade().and_then(|sink| sink.static_pad("sink"));
            if input.is_some_and(|input| !input.is_linked()) {
                told.no_picture.store(true, Ordering::Release);
                told.waker.wake();
            }
        });
        let weak = pipeline.downgrade();
        source.connect_pad_added(move |_, pad| {
            let Some(pipeline) = weak.upgrade() else {
                return;
            };
            let caps = pad.current_caps().unwrap_or_else(|| pad.query_caps(None));
            let kind = caps.structure(0).map_or("", |s| s.name().as_str());
            if kind.starts_with("video/") {
                let input = sink.static_pad("sink").expect("every sink has one");
                if !input.is_linked() {
                    let _ = pad.link(&input);
                }
            } else if kind.starts_with("audio/")
                && sound
                && pipeline.by_name("sound").is_none()
                && let Err(e) = add_sound(&pipeline, pad, volume)
            {
                tracing::warn!("no sound: {e}");
            }
        });
        let waker = mail.waker.clone();
        let bus = pipeline.bus().ok_or(CANNOT)?;
        bus.set_sync_handler(move |_, _| {
            waker.wake();
            gst::BusSyncReply::Pass
        });
        let parts = Pipeline {
            pipeline,
            bus,
            mail,
        };
        // A failure also comes as a message that says more.
        let _ = parts.pipeline.set_state(gst::State::Paused);
        Ok(parts)
    }

    fn seek(
        &self,
        speed: f32,
        flags: gst::SeekFlags,
        at: gst::ClockTime,
        stop: Option<gst::ClockTime>,
    ) -> bool {
        let end = match stop {
            Some(_) => gst::SeekType::Set,
            None => gst::SeekType::None,
        };
        let speed = f64::from(speed.max(0.01));
        let done = self
            .pipeline
            .seek(speed, flags, gst::SeekType::Set, at, end, stop);
        done.is_ok()
    }
}

/// Sound, and nothing else, goes through these.
fn add_sound(pipeline: &gst::Pipeline, pad: &gst::Pad, volume: f32) -> Result<(), String> {
    // `scaletempo` keeps the pitch at other speeds.
    let text = "queue max-size-buffers=0 max-size-bytes=0 max-size-time=500000000 \
                ! audioconvert ! scaletempo ! audioconvert ! audioresample \
                ! volume name=volume ! autoaudiosink";
    let bin = gst::parse::bin_from_description(text, true).map_err(|e| e.to_string())?;
    bin.set_property("name", "sound");
    let level = bin.by_name("volume").ok_or("no volume")?;
    level.set_property("volume", f64::from(volume.clamp(0.0, 1.0)));
    pipeline.add(&bin).map_err(|e| e.to_string())?;
    bin.sync_state_with_parent().map_err(|e| e.to_string())?;
    let input = bin.static_pad("sink").ok_or("no input")?;
    pad.link(&input).map_err(|e| e.to_string())?;
    Ok(())
}

impl Mail {
    /// On one of GStreamer's threads: keeps the frame if it is wanted.
    fn take(&self, sample: gst::Sample, first: bool) {
        let times = sample
            .buffer()
            .and_then(|b| b.pts().map(|t| (t, b.duration())));
        if let Some((time, length)) = times {
            let mut end = self.end.lock().unwrap();
            *end = (*end).max(time + length.unwrap_or(gst::ClockTime::ZERO));
            let segment = sample
                .segment()
                .and_then(|s| s.downcast_ref::<gst::ClockTime>());
            let due = segment.and_then(|s| s.to_running_time(time));
            let mut pace = self.pace.lock().unwrap();
            // The picture of a paused video comes again when it goes on.
            if !first && due.is_some_and(|due| !pace.wants(due.nseconds())) {
                return;
            }
        }
        *self.latest.lock().unwrap() = Some(sample);
        self.waker.wake();
    }
}

impl Video {
    /// Starts at `at`, in 100-nanosecond units from the beginning. `waker`
    /// says when [`Video::look`] has something to do.
    pub fn start(
        path: &Path,
        on: Targets,
        options: VideoOptions,
        at: i64,
        waker: Waker,
    ) -> Result<Video, String> {
        gst::init().map_err(plain)?;
        if !path.is_file() {
            return Err("The file is missing".into());
        }
        let parts = open(path, &options, false, &waker)?;
        Ok(Video {
            path: path.to_owned(),
            parts,
            waker,
            on,
            options,
            held: false,
            frames: None,
            convert: None,
            begin: Some(at.max(0)),
            position: at.max(0),
            stop: None,
            mute: false,
            missing: None,
            shown: false,
            ended: false,
        })
    }

    /// Handles what has happened and shows the newest frame.
    pub fn look(&mut self, w: &mut Wayland) -> Result<Vec<VideoEvent>, Problem> {
        let mut news = Vec::new();
        if !self.ended && self.parts.mail.no_picture.load(Ordering::Acquire) {
            self.end();
            news.push(VideoEvent::Failed("This file has no picture".into()));
        }
        while !self.ended {
            let Some(message) = self.parts.bus.pop() else {
                break;
            };
            if let Err(why) = self.handle(&message) {
                self.end();
                news.push(VideoEvent::Failed(why));
            }
        }
        // The frame made before the first jump is not the one asked for.
        if self.ended || self.begin.is_some() {
            return Ok(news);
        }
        // Pausing takes a moment, and what still arrives waits for `resume`.
        if self.held && self.shown {
            return Ok(news);
        }
        let sample = self.parts.mail.latest.lock().unwrap().take();
        if let Some(sample) = sample
            && self.draw(w, &sample)?
            && !self.shown
        {
            self.shown = true;
            news.push(VideoEvent::FirstFrame);
        }
        Ok(news)
    }

    fn end(&mut self) {
        self.ended = true;
        let _ = self.parts.pipeline.set_state(gst::State::Null);
    }

    fn handle(&mut self, message: &gst::Message) -> Result<(), String> {
        use gst::MessageView as M;
        match message.view() {
            M::AsyncDone(_) => {
                if let Some(at) = self.begin.take() {
                    self.begin_at(at)?;
                }
            }
            M::SegmentDone(_) => {
                self.shorten();
                let flags = gst::SeekFlags::SEGMENT | gst::SeekFlags::ACCURATE;
                if !self.go(flags, gst::ClockTime::ZERO) {
                    return Err(CANNOT.into());
                }
            }
            // From a file that cannot be cut into rounds.
            M::Eos(_) => {
                self.parts.mail.pace.lock().unwrap().reset();
                if !self.go(FLUSH, gst::ClockTime::ZERO) {
                    return Err(CANNOT.into());
                }
            }
            M::Element(e) => {
                if let Some(s) = e.structure().filter(|s| s.name() == "missing-plugin") {
                    self.missing = s.get::<String>("name").ok();
                }
            }
            M::Error(e) => {
                let sound = self.parts.pipeline.by_name("sound");
                let from_sound = match (e.src(), &sound) {
                    (Some(from), Some(sound)) => from == sound || from.has_as_ancestor(sound),
                    _ => false,
                };
                let details = e.debug().unwrap_or_default();
                tracing::warn!("GStreamer: {} ({details})", e.error());
                if from_sound {
                    self.mute = true;
                    return self.reopen();
                }
                return Err(sentence(&e.error(), self.missing.as_deref()));
            }
            _ => {}
        }
        Ok(())
    }

    fn begin_at(&mut self, at: i64) -> Result<(), String> {
        let at = gst::ClockTime::from_nseconds(at as u64 * 100);
        let length = self.parts.pipeline.query_duration::<gst::ClockTime>();
        let past = length.is_some_and(|length| at >= length);
        let at = if past { gst::ClockTime::ZERO } else { at };
        // Drop what was decoded for the wrong place.
        self.parts.mail.latest.lock().unwrap().take();
        self.parts.mail.pace.lock().unwrap().reset();
        if !self.go(FLUSH, at) {
            return Err(CANNOT.into());
        }
        if !self.held {
            let _ = self.parts.pipeline.set_state(gst::State::Playing);
        }
        Ok(())
    }

    fn go(&self, flags: gst::SeekFlags, at: gst::ClockTime) -> bool {
        self.parts.seek(self.options.speed, flags, at, self.stop)
    }

    /// Sound that goes on after the picture would hold up the next round.
    fn shorten(&mut self) {
        let end = *self.parts.mail.end.lock().unwrap();
        let length = self.parts.pipeline.query_duration::<gst::ClockTime>();
        let slack = gst::ClockTime::from_mseconds(50);
        if self.stop.is_none() && length.is_some_and(|length| length > end + slack) {
            self.stop = Some(end);
        }
    }

    /// Starts over at the same place, with or without sound. The picture
    /// stays up meanwhile.
    fn reopen(&mut self) -> Result<(), String> {
        self.parts = open(&self.path, &self.options, self.mute, &self.waker)?;
        self.begin = Some(self.position);
        Ok(())
    }

    fn draw(&mut self, w: &mut Wayland, sample: &gst::Sample) -> Result<bool, Problem> {
        let Some((frame, buffer)) = frame_of(sample) else {
            return Ok(false);
        };
        let size = (frame.width(), frame.height());
        if self.frames.as_ref().is_none_or(|f| f.size() != size) {
            self.frames = Some(Frames::new(w, size)?);
        }
        if self
            .convert
            .as_ref()
            .is_none_or(|(from, _)| from != frame.info())
        {
            self.convert = converter(frame.info());
        }
        let (Some(frames), Some((_, convert))) = (&mut self.frames, &self.convert) else {
            return Ok(false);
        };
        if !frames.write(|to| write_bgrx(convert, &frame, to)) {
            return Ok(false);
        }
        if let Some(time) = buffer.pts() {
            self.position = (time.nseconds() / 100) as i64;
        }
        frames.show(w, &self.on, self.options.fit)
    }

    /// Draws on these from now on.
    pub fn set_targets(&mut self, w: &mut Wayland, on: Targets) -> Result<(), Problem> {
        self.on = on;
        self.show_again(w)
    }

    fn show_again(&mut self, w: &mut Wayland) -> Result<(), Problem> {
        if let Some(frames) = &mut self.frames {
            frames.show(w, &self.on, self.options.fit)?;
        }
        Ok(())
    }

    pub fn set_options(&mut self, w: &mut Wayland, options: VideoOptions) -> Result<(), Problem> {
        let old = std::mem::replace(&mut self.options, options);
        if self.ended {
            return Ok(());
        }
        *self.parts.mail.pace.lock().unwrap() = Pace::new(options.max_fps);
        if old.fit != options.fit {
            self.show_again(w)?;
        }
        if (old.volume > 0.0) != (options.volume > 0.0) {
            // Without sound, none is decoded, so the parts differ.
            self.mute = false;
            if self.reopen().is_err() {
                tracing::warn!("the video could not be opened again");
            }
            return Ok(());
        }
        if let Some(level) = self.parts.pipeline.by_name("volume") {
            level.set_property("volume", f64::from(options.volume.clamp(0.0, 1.0)));
        }
        if old.speed != options.speed && self.begin.is_none() {
            let at = gst::ClockTime::from_nseconds(self.position as u64 * 100);
            self.go(FLUSH, at);
        }
        Ok(())
    }

    /// Stops on the picture it shows.
    pub fn hold(&mut self) {
        self.held = true;
        if self.begin.is_none() && !self.ended {
            let _ = self.parts.pipeline.set_state(gst::State::Paused);
        }
    }

    pub fn resume(&mut self) {
        self.held = false;
        // There may be a picture waiting.
        self.waker.wake();
        if self.begin.is_none() && !self.ended {
            let _ = self.parts.pipeline.set_state(gst::State::Playing);
        }
    }

    /// Where it is, in 100-nanosecond units from the beginning.
    pub fn position(&self) -> i64 {
        self.position
    }

    /// Whether sound is being played.
    pub fn is_heard(&self) -> bool {
        self.parts.pipeline.by_name("sound").is_some()
    }
}

fn open(path: &Path, o: &VideoOptions, mute: bool, waker: &Waker) -> Result<Pipeline, String> {
    let mail = Arc::new(Mail {
        latest: Mutex::default(),
        pace: Mutex::new(Pace::new(o.max_fps)),
        end: Mutex::new(gst::ClockTime::ZERO),
        no_picture: AtomicBool::new(false),
        waker: waker.clone(),
    });
    Pipeline::open(path, o.volume > 0.0 && !mute, o.volume, mail)
}

fn frame_of(
    sample: &gst::Sample,
) -> Option<(gst_video::VideoFrameRef<&gst::BufferRef>, &gst::BufferRef)> {
    let info = gst_video::VideoInfo::from_caps(sample.caps()?).ok()?;
    let buffer = sample.buffer()?;
    let frame = gst_video::VideoFrameRef::from_buffer_ref_readable(buffer, &info).ok()?;
    Some((frame, buffer))
}

/// The same picture as blue, green, red and an unused byte per pixel.
fn bgrx(from: &gst_video::VideoInfo) -> Option<gst_video::VideoInfo> {
    let size = (from.width(), from.height());
    gst_video::VideoInfo::builder(gst_video::VideoFormat::Bgrx, size.0, size.1)
        .fps(from.fps())
        .interlace_mode(from.interlace_mode())
        .build()
        .ok()
}

fn converter(
    from: &gst_video::VideoInfo,
) -> Option<(gst_video::VideoInfo, gst_video::VideoConverter)> {
    let made = gst_video::VideoConverter::new(from, &bgrx(from)?, None);
    let made = made
        .inspect_err(|e| tracing::warn!("GStreamer: {e}"))
        .ok()?;
    Some((from.clone(), made))
}

fn write_bgrx(
    convert: &gst_video::VideoConverter,
    frame: &gst_video::VideoFrameRef<&gst::BufferRef>,
    to: &mut [u8],
) {
    /// Lends a piece of memory to GStreamer.
    struct Lent(*mut u8, usize);
    // SAFETY: only used on this thread, before `write_bgrx` returns.
    unsafe impl Send for Lent {}
    impl AsMut<[u8]> for Lent {
        fn as_mut(&mut self) -> &mut [u8] {
            // SAFETY: made from a slice that is borrowed for longer.
            unsafe { std::slice::from_raw_parts_mut(self.0, self.1) }
        }
    }
    let lent = Lent(to.as_mut_ptr(), to.len());
    let Some(info) = bgrx(frame.info()) else {
        return;
    };
    let mut buffer = gst::Buffer::from_mut_slice(lent);
    let Some(buffer) = buffer.get_mut() else {
        return;
    };
    if let Ok(mut to) = gst_video::VideoFrameRef::from_buffer_ref_writable(buffer, &info) {
        convert.frame_ref(frame, &mut to);
    }
    // The buffer has no other owner, so it is gone when this returns.
}

/// A plain sentence for what GStreamer reports.
fn sentence(e: &gst::glib::Error, missing: Option<&str>) -> String {
    if let Some(what) = missing {
        return format!("GStreamer lacks a part for this file: {what}");
    }
    if e.matches(gst::ResourceError::NotFound) {
        "The file is missing".into()
    } else if e.matches(gst::StreamError::TypeNotFound) || e.matches(gst::StreamError::WrongType) {
        "This file is not a video GStreamer can read".into()
    } else if e.matches(gst::StreamError::CodecNotFound) {
        "GStreamer has no decoder for this video".into()
    } else if e.matches(gst::StreamError::Decrypt) || e.matches(gst::StreamError::DecryptNokey) {
        "This video is copy protected".into()
    } else {
        CANNOT.into()
    }
}
