//! What every kind of moving picture has in common: where its frames come
//! from, how they must be read, and how problems are put into words.

use std::path::Path;

use engine::pause::Area;
use windows::Win32::Foundation::*;
use windows::Win32::Graphics::Direct3D11::ID3D11Texture2D;
use windows::Win32::Graphics::Dxgi::*;
use windows::Win32::Media::MediaFoundation::*;
use windows::core::HRESULT;

use crate::render::size_of;

const MAX_SIDE: u32 = 16_384;
const MAX_PIXELS: u64 = 134_217_728;

pub(crate) const FILE_MISSING: &str = "The file was not found";
pub(crate) const NO_PICTURES: &str = "This video has no pictures";

/// Why something cannot be played.
#[derive(Debug, Clone, PartialEq)]
pub struct Failure {
    /// A short, plain sentence for the person using the app.
    pub text: String,
    /// What Windows said. Only for the log.
    pub cause: Option<windows::core::Error>,
}

impl Failure {
    pub fn new(text: impl Into<String>) -> Self {
        Failure {
            text: text.into(),
            cause: None,
        }
    }
}

impl From<windows::core::Error> for Failure {
    fn from(cause: windows::core::Error) -> Self {
        const FILE_NOT_FOUND: HRESULT = ERROR_FILE_NOT_FOUND.to_hresult();
        const PATH_NOT_FOUND: HRESULT = ERROR_PATH_NOT_FOUND.to_hresult();
        const IN_USE: HRESULT = ERROR_SHARING_VIOLATION.to_hresult();
        let text = match cause.code() {
            FILE_NOT_FOUND | PATH_NOT_FOUND => FILE_MISSING,
            IN_USE => "Another program is using this file",
            E_ACCESSDENIED => "Windows does not allow this file to be opened",
            E_OUTOFMEMORY => "There is not enough memory to play this video",
            // End of stream: the file ended before it could be told what it is.
            MF_E_UNSUPPORTED_BYTESTREAM_TYPE | MF_E_END_OF_STREAM => {
                "This file is not a video that Windows can play"
            }
            MF_E_INVALIDSTREAMNUMBER => "This file contains no video",
            MF_E_TOPO_CODEC_NOT_FOUND | MF_E_INVALIDMEDIATYPE => {
                "Windows cannot play this type of video"
            }
            DXGI_ERROR_DEVICE_REMOVED
            | DXGI_ERROR_DEVICE_RESET
            | DXGI_ERROR_DEVICE_HUNG
            | DXGI_ERROR_DRIVER_INTERNAL_ERROR => "The graphics card stopped responding",
            _ => "This video could not be played",
        };
        Failure {
            text: text.into(),
            cause: Some(cause),
        }
    }
}

pub type Result<T> = std::result::Result<T, Failure>;

/// The turn, clockwise, that makes a stored picture upright.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Turn {
    None,
    Quarter,
    Half,
    ThreeQuarters,
}

/// How the numbers in a frame become colours.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Colours {
    /// Ordinary full-range RGB, as in a BGRA texture.
    Rgb,
    /// NV12 or P010. `bt709` is the usual choice for HD, otherwise BT.601.
    Yuv { bt709: bool, full_range: bool },
}

/// How to read a frame.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Look {
    /// The part of the texture that is picture, the rest being padding.
    pub visible: Area,
    pub turn: Turn,
    pub colours: Colours,
}

impl Look {
    /// Size of the upright picture.
    pub fn size(&self) -> (u32, u32) {
        let (width, height) = size_of(self.visible);
        match self.turn {
            Turn::None | Turn::Half => (width, height),
            Turn::Quarter | Turn::ThreeQuarters => (height, width),
        }
    }
}

/// One decoded picture in graphics memory.
///
/// Its texture is only borrowed from the source, which may draw the next
/// picture into the same one. So drop a frame before calling `next` again.
#[derive(Debug)]
pub struct Frame {
    /// NV12, P010 or BGRA. The scaler refuses a texture whose only bind flag
    /// is the one for shaders; none at all is fine.
    pub texture: ID3D11Texture2D,
    /// Which image of the texture array holds this frame.
    pub slice: u32,
    /// In 100-nanosecond units from the start.
    pub time: i64,
    /// How long it stays up, if the file says so. Needed for the last frame
    /// of a GIF, which often stays longer than the others.
    pub length: Option<i64>,
    pub look: Look,
    /// The same picture as the frame before, as a scene marks it when nothing
    /// changed: the session does not draw it again.
    pub repeat: bool,
    /// A video decoder reuses the texture once its sample is let go.
    _sample: Option<IMFSample>,
}

impl Frame {
    pub fn new(texture: ID3D11Texture2D, time: i64, length: Option<i64>, look: Look) -> Self {
        Frame {
            texture,
            slice: 0,
            time,
            length,
            look,
            repeat: false,
            _sample: None,
        }
    }

    /// Keeps the decoder from reusing the texture while the frame exists.
    pub(crate) fn from_sample(
        texture: ID3D11Texture2D,
        slice: u32,
        time: i64,
        look: Look,
        sample: IMFSample,
    ) -> Self {
        Frame {
            slice,
            _sample: Some(sample),
            ..Frame::new(texture, time, None, look)
        }
    }
}

/// Anything that gives pictures one after another.
pub trait FrameSource {
    /// Size of the upright picture.
    fn size(&self) -> (u32, u32);
    /// The next frame, or `None` at the end.
    fn next(&mut self) -> Result<Option<Frame>>;
    /// Continues from `t` or somewhat before it. Fails if `t` is past the end.
    fn seek(&mut self, t: i64) -> Result<()>;
    /// For a source that shows the present, such as a clock: the time its
    /// frames are at now. They are shown by this and not by playing time,
    /// and after a pause it goes on with the present.
    fn present(&self) -> Option<i64> {
        None
    }
    /// Whether the graphics card does the decoding. Known after the first frame.
    fn hardware(&self) -> bool;
}

/// Refuses sizes that would take absurd amounts of memory. Call it with the
/// size a file claims, before anything is allocated for it.
pub fn check_size(width: u32, height: u32) -> std::result::Result<(), String> {
    if width == 0 || height == 0 {
        return Err(NO_PICTURES.into());
    }
    let pixels = u64::from(width) * u64::from(height);
    if width > MAX_SIDE || height > MAX_SIDE || pixels > MAX_PIXELS {
        return Err(format!("This video is too large ({width} x {height})"));
    }
    Ok(())
}

/// The file's name for the log. Folders can contain a person's name.
pub(crate) fn log_name(path: &Path) -> String {
    path.file_name()
        .map_or("?".into(), |name| name.to_string_lossy().into_owned())
}

#[cfg(test)]
mod tests {
    use super::*;
    use windows::core::Error;

    #[test]
    fn huge_sizes_are_refused() {
        for (w, h) in [
            (0, 100),
            (100, 0),
            (20_000, 100),
            (100, 16_385),
            (16_384, 16_384),
            (16_384, 8_193),
            (u32::MAX, u32::MAX),
        ] {
            assert!(check_size(w, h).is_err(), "{w}x{h}");
        }
        for (w, h) in [(1, 1), (3840, 2160), (16_384, 8_192), (8_192, 16_384)] {
            assert_eq!(check_size(w, h), Ok(()), "{w}x{h}");
        }
    }

    #[test]
    fn system_errors_become_plain_sentences() {
        let text = |code: HRESULT| Failure::from(Error::from_hresult(code)).text;
        assert_eq!(text(ERROR_FILE_NOT_FOUND.to_hresult()), FILE_MISSING);
        let codes = [
            E_FAIL,
            E_NOINTERFACE,
            DXGI_ERROR_DEVICE_REMOVED,
            MF_E_TOPO_CODEC_NOT_FOUND,
            MF_E_UNSUPPORTED_BYTESTREAM_TYPE,
        ];
        for code in codes {
            let failure = Failure::from(Error::from_hresult(code));
            assert!(failure.text.contains(' ') && failure.text.len() < 80);
            let system = Error::from_hresult(code).message();
            assert!(system.is_empty() || !failure.text.contains(&system));
            assert!(!failure.text.contains("0x"));
            // The log still gets the real reason.
            assert_eq!(failure.cause.map(|e| e.code()), Some(code));
        }
        assert_ne!(
            text(MF_E_TOPO_CODEC_NOT_FOUND),
            text(MF_E_UNSUPPORTED_BYTESTREAM_TYPE)
        );
        // A file too short to tell what it is.
        assert_eq!(
            text(MF_E_END_OF_STREAM),
            text(MF_E_UNSUPPORTED_BYTESTREAM_TYPE)
        );
    }

    #[test]
    fn logs_name_the_file_but_not_its_folder() {
        assert_eq!(
            log_name(Path::new(r"C:\Users\someone\clip.mp4")),
            "clip.mp4"
        );
        assert_eq!(log_name(Path::new(r"C:\")), "?");
    }

    #[test]
    fn picture_size_ignores_padding_and_follows_the_turn() {
        let visible = Area {
            left: 8,
            top: 4,
            right: 1928,
            bottom: 1084,
        };
        for (turn, size) in [
            (Turn::None, (1920, 1080)),
            (Turn::Quarter, (1080, 1920)),
            (Turn::Half, (1920, 1080)),
            (Turn::ThreeQuarters, (1080, 1920)),
        ] {
            let colours = Colours::Rgb;
            let look = Look {
                visible,
                turn,
                colours,
            };
            assert_eq!(look.size(), size);
        }
    }
}
