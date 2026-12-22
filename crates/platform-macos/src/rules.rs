//! Playback decisions that need no Mac.

use std::path::Path;

use engine::Fit;
use engine::background::StillError;

/// How a video fills its layer, in AVFoundation's terms.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Gravity {
    AspectFill,
    Aspect,
    Stretch,
}

pub fn gravity(fit: Fit) -> Gravity {
    match fit {
        Fit::Fill => Gravity::AspectFill,
        Fit::Contain => Gravity::Aspect,
        Fit::Stretch => Gravity::Stretch,
    }
}

/// When the picture after this one is due, in seconds on the same clock as
/// `due` and `now`. `length` is in 100-nanosecond units.
pub fn next_due(due: f64, length: i64, speed: f32, now: f64) -> f64 {
    let length = length as f64 / 10_000_000.0 / f64::from(speed.max(0.01));
    (due + length).max(now)
}

/// What AVFoundation says about the file being played.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Status {
    Unknown,
    Ready,
    Failed { code: isize },
}

/// The same news a session gives on Windows.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum VideoEvent {
    /// The file is open. Comes once.
    Started,
    /// The first picture is on a display. Comes once.
    FirstFrame,
    /// Playback has ended for good, with a plain sentence. Nothing follows.
    Failed(String),
}

/// Turns what is seen at each look into news, each given once.
#[derive(Debug, Default)]
pub struct Progress {
    started: bool,
    shown: bool,
    ended: bool,
}

impl Progress {
    /// `showing`: a layer has a picture ready.
    pub fn look(&mut self, status: Status, showing: bool) -> Vec<VideoEvent> {
        let mut news = Vec::new();
        if self.ended {
            return news;
        }
        match status {
            Status::Unknown => {}
            Status::Failed { code } => {
                self.ended = true;
                news.push(VideoEvent::Failed(sentence(code).into()));
            }
            Status::Ready => {
                if !self.started {
                    self.started = true;
                    news.push(VideoEvent::Started);
                }
                if showing && !self.shown {
                    self.shown = true;
                    news.push(VideoEvent::FirstFrame);
                }
            }
        }
        news
    }

    /// The start is over, so there is no need to look often any more. A file
    /// can still fail later, so a look now and then goes on.
    pub fn settled(&self) -> bool {
        self.ended || self.shown
    }
}

/// A plain sentence for an AVFoundation or file error.
pub fn sentence(code: isize) -> &'static str {
    match code {
        // AVErrorFileFormatNotRecognized, AVErrorFileFailedToParse
        -11828 | -11829 => "This file is not a video macOS can read",
        // AVErrorDecoderNotFound
        -11833 => "macOS has no decoder for this video",
        // AVErrorContentIsProtected
        -11831 | -11835 => "This video is copy protected",
        // NSURLErrorFileDoesNotExist, NSFileReadNoSuchFileError
        -1100 | 260 => "The file is missing",
        _ => "This video could not be played",
    }
}

/// Why a background cannot be put back exactly, if so. A folder is a set of
/// pictures that take turns.
///
/// VERIFY on a Mac: what the system names while one of its own moving
/// backgrounds is up. Anything that is not a plain picture is left alone.
pub fn refusal(picture: Option<&Path>, is_folder: bool) -> Option<StillError> {
    let Some(picture) = picture else {
        return Some(StillError::Changing);
    };
    if is_folder {
        return Some(StillError::Slideshow);
    }
    let own_choice = picture
        .file_stem()
        .is_some_and(|name| name.eq_ignore_ascii_case("DefaultDesktop"));
    let kind = picture.extension().map(|e| e.to_ascii_lowercase());
    let plain = [
        "jpg", "jpeg", "png", "heic", "heif", "tif", "tiff", "bmp", "gif", "webp",
    ];
    let plain = kind.is_some_and(|kind| plain.iter().any(|p| kind == *p));
    (own_choice || !plain).then_some(StillError::Changing)
}

/// The codec's name in the app, from the four letters in the file.
pub fn codec_name(four: u32) -> &'static str {
    match &four.to_be_bytes() {
        b"avc1" | b"avc3" => "h264",
        b"hvc1" | b"hev1" | b"dvh1" | b"dvhe" => "hevc",
        b"vp09" => "vp9",
        b"av01" => "av1",
        b"mp2v" => "mpeg2",
        _ => "other",
    }
}

/// Share of all processor cores, in percent. Both times in seconds.
pub fn processor_share(used: f64, wall: f64, cores: usize) -> f32 {
    if wall <= 0.0 || used <= 0.0 {
        return 0.0;
    }
    (used / (wall * cores.max(1) as f64) * 100.0) as f32
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn gravity_for_each_fit() {
        assert_eq!(gravity(Fit::Fill), Gravity::AspectFill);
        assert_eq!(gravity(Fit::Contain), Gravity::Aspect);
        assert_eq!(gravity(Fit::Stretch), Gravity::Stretch);
    }

    #[test]
    fn each_event_comes_once_and_in_order() {
        let mut p = Progress::default();
        assert_eq!(p.look(Status::Unknown, false), vec![]);
        assert_eq!(p.look(Status::Ready, false), vec![VideoEvent::Started]);
        assert_eq!(p.look(Status::Ready, false), vec![]);
        assert!(!p.settled());
        assert_eq!(p.look(Status::Ready, true), vec![VideoEvent::FirstFrame]);
        assert_eq!(p.look(Status::Ready, true), vec![]);
        assert!(p.settled());
    }

    #[test]
    fn a_fast_file_gives_both_at_once() {
        let mut p = Progress::default();
        assert_eq!(
            p.look(Status::Ready, true),
            vec![VideoEvent::Started, VideoEvent::FirstFrame]
        );
    }

    #[test]
    fn a_failure_is_the_last_word() {
        let mut p = Progress::default();
        let news = p.look(Status::Failed { code: -11828 }, false);
        assert_eq!(news, vec![VideoEvent::Failed(sentence(-11828).into())]);
        assert!(p.settled());
        assert_eq!(p.look(Status::Ready, true), vec![]);
    }

    #[test]
    fn sentences_for_errors() {
        assert_eq!(sentence(-11828), "This file is not a video macOS can read");
        assert_eq!(sentence(-11833), "macOS has no decoder for this video");
        assert_eq!(sentence(-11835), "This video is copy protected");
        assert_eq!(sentence(-1100), "The file is missing");
        assert_eq!(sentence(-1), "This video could not be played");
    }

    #[test]
    fn pictures_follow_the_file_and_not_the_timer() {
        // A timer 4 ms late does not push the next picture back.
        assert_eq!(next_due(10.0, 1_000_000, 1.0, 10.004), 10.1);
    }

    #[test]
    fn speed_shortens_and_lengthens() {
        assert_eq!(next_due(10.0, 1_000_000, 2.0, 10.0), 10.05);
        assert_eq!(next_due(10.0, 1_000_000, 0.5, 10.0), 10.2);
    }

    #[test]
    fn a_late_picture_is_not_caught_up() {
        // After a long stop, the next one comes at once and the rest at the
        // usual pace, instead of all of them in a rush.
        assert_eq!(next_due(10.0, 1_000_000, 1.0, 60.0), 60.0);
    }

    #[test]
    fn only_plain_pictures_get_covered() {
        let judge = |p: &str, folder| refusal(Some(Path::new(p)), folder);
        assert_eq!(judge("/Users/me/Pictures/own.JPG", false), None);
        assert_eq!(judge("/Users/me/Pictures/own.heic", false), None);
        assert_eq!(
            judge("/Users/me/Pictures", true),
            Some(StillError::Slideshow)
        );
        let system = "/System/Library/CoreServices/DefaultDesktop.heic";
        assert_eq!(judge(system, false), Some(StillError::Changing));
        for moving in ["/a/Sonoma.madesktop", "/a/Hills.mov", "/a/none"] {
            assert_eq!(judge(moving, false), Some(StillError::Changing), "{moving}");
        }
        assert_eq!(refusal(None, false), Some(StillError::Changing));
    }

    #[test]
    fn codecs_have_the_names_used_everywhere() {
        let name = |four: &[u8; 4]| codec_name(u32::from_be_bytes(*four));
        assert_eq!(name(b"avc1"), "h264");
        assert_eq!(name(b"hvc1"), "hevc");
        assert_eq!(name(b"av01"), "av1");
        assert_eq!(name(b"abcd"), "other");
    }

    #[test]
    fn processor_share_is_over_all_cores() {
        assert_eq!(processor_share(1.0, 2.0, 5), 10.0);
        assert_eq!(processor_share(1.0, 0.0, 5), 0.0);
        assert_eq!(processor_share(-1.0, 1.0, 0), 0.0);
    }
}
