//! Plays a video over and over. AVFoundation decodes it and draws straight
//! into the wallpaper windows' layers; the app never touches a picture.

use std::path::Path;

use engine::Fit;
use objc2::MainThreadMarker;
use objc2::rc::Retained;
use objc2_av_foundation::{
    AVLayerVideoGravityResize, AVLayerVideoGravityResizeAspect,
    AVLayerVideoGravityResizeAspectFill, AVPlayerItem, AVPlayerItemStatus, AVPlayerLayer,
    AVPlayerLooper, AVQueuePlayer,
};
use objc2_core_media::CMTime;
use objc2_foundation::{NSString, NSURL};

use crate::desktop::Surface;
use crate::rules::{Gravity, Progress, Status, VideoEvent, gravity};

/// 100-nanosecond units per second, as positions are kept.
const TICKS: i32 = 10_000_000;

#[derive(Debug, Clone, Copy, PartialEq)]
pub struct VideoOptions {
    /// 1.0 is the normal speed.
    pub speed: f32,
    pub fit: Fit,
    /// From 0 (silent) to 1.
    pub volume: f32,
}

/// One file, decoded once and shown on any number of displays. Dropping it
/// frees the decoder.
pub struct Video {
    player: Retained<AVQueuePlayer>,
    /// Keeps the next round ready, so the loop has no gap. Works while kept.
    looper: Retained<AVPlayerLooper>,
    /// By display.
    layers: Vec<(String, Retained<AVPlayerLayer>)>,
    options: VideoOptions,
    held: bool,
    progress: Progress,
}

impl Video {
    /// Starts at `at`, in 100-nanosecond units from the beginning.
    pub fn start(
        mtm: MainThreadMarker,
        path: &Path,
        surfaces: &[&Surface],
        options: VideoOptions,
        at: i64,
    ) -> Video {
        let url = NSURL::fileURLWithPath(&NSString::from_str(&path.to_string_lossy()));
        // SAFETY: plain AVFoundation objects, made and used on the main thread.
        let (player, looper) = unsafe {
            let item = AVPlayerItem::playerItemWithURL(&url, mtm);
            let player = AVQueuePlayer::new(mtm);
            let looper = AVPlayerLooper::playerLooperWithPlayer_templateItem(&player, &item);
            // A wallpaper must not keep the screen on, nor go to a television.
            player.setPreventsDisplaySleepDuringVideoPlayback(false);
            player.setAllowsExternalPlayback(false);
            (player, looper)
        };
        let mut video = Video {
            player,
            looper,
            layers: Vec::new(),
            options,
            held: false,
            progress: Progress::default(),
        };
        video.set_surfaces(surfaces);
        video.apply_sound();
        if at > 0 {
            // SAFETY: a valid time; past the end, it plays from the start.
            unsafe { video.player.seekToTime(CMTime::new(at, TICKS)) };
        }
        video.resume();
        video
    }

    /// Draws on these from now on. A display that is left out keeps its layer,
    /// so its picture is there at once when it comes back.
    pub fn set_surfaces(&mut self, surfaces: &[&Surface]) {
        for surface in surfaces {
            let known = self.layers.iter().find(|(d, _)| *d == surface.display);
            let layer = match known {
                Some((_, layer)) => layer.clone(),
                None => {
                    // SAFETY: the player outlives its layers in this struct.
                    let layer = unsafe { AVPlayerLayer::playerLayerWithPlayer(Some(&self.player)) };
                    set_gravity(&layer, self.options.fit);
                    self.layers.push((surface.display.clone(), layer.clone()));
                    layer
                }
            };
            surface.set_layer(&layer);
        }
    }

    /// Whether this display's layer has a picture, so its window can be shown.
    pub fn is_ready_on(&self, display: &str) -> bool {
        self.layers
            .iter()
            // SAFETY: only reads.
            .any(|(d, layer)| d == display && unsafe { layer.isReadyForDisplay() })
    }

    pub fn set_options(&mut self, options: VideoOptions) {
        self.options = options;
        for (_, layer) in &self.layers {
            set_gravity(layer, options.fit);
        }
        self.apply_sound();
        if !self.held {
            self.resume();
        }
    }

    fn apply_sound(&self) {
        // SAFETY: plain settings of our own player. Muted, it decodes no sound.
        unsafe {
            self.player.setVolume(self.options.volume.clamp(0.0, 1.0));
            self.player.setMuted(self.options.volume <= 0.0);
        }
    }

    /// Stops on the picture it shows.
    pub fn hold(&mut self) {
        self.held = true;
        // SAFETY: our own player.
        unsafe { self.player.setRate(0.0) };
    }

    pub fn resume(&mut self) {
        self.held = false;
        // SAFETY: our own player. A rate other than 0 plays.
        unsafe { self.player.setRate(self.options.speed) };
    }

    /// Where it is, in 100-nanosecond units from the beginning.
    pub fn position(&self) -> i64 {
        // SAFETY: our own player; the time is checked before use.
        let seconds = unsafe { self.player.currentTime().seconds() };
        if seconds.is_finite() && seconds > 0.0 {
            (seconds * f64::from(TICKS)) as i64
        } else {
            0
        }
    }

    /// What has happened since the last look.
    pub fn look(&mut self) -> Vec<VideoEvent> {
        // SAFETY: only reads, on the main thread.
        let (status, showing) = unsafe {
            let item = self.player.currentItem();
            let status = match item.as_ref().map(|i| i.status()) {
                Some(AVPlayerItemStatus::ReadyToPlay) => Status::Ready,
                Some(AVPlayerItemStatus::Failed) => Status::Failed {
                    code: item.and_then(|i| i.error()).map_or(0, |error| error.code()),
                },
                _ => Status::Unknown,
            };
            let showing = self.layers.iter().any(|(_, l)| l.isReadyForDisplay());
            (status, showing)
        };
        self.progress.look(status, showing)
    }

    pub fn settled(&self) -> bool {
        self.progress.settled()
    }
}

impl Drop for Video {
    fn drop(&mut self) {
        // SAFETY: our own objects; nothing uses them afterwards.
        unsafe {
            self.looper.disableLooping();
            self.player.removeAllItems();
            for (_, layer) in &self.layers {
                layer.setPlayer(None);
            }
        }
    }
}

fn set_gravity(layer: &AVPlayerLayer, fit: Fit) {
    // SAFETY: names that AVFoundation defines for as long as it is loaded.
    unsafe {
        let name = match gravity(fit) {
            Gravity::AspectFill => AVLayerVideoGravityResizeAspectFill,
            Gravity::Aspect => AVLayerVideoGravityResizeAspect,
            Gravity::Stretch => AVLayerVideoGravityResize,
        };
        if let Some(name) = name {
            layer.setVideoGravity(name);
        }
    }
}
