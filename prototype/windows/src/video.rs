//! Decodes a video into GPU textures.

use std::path::Path;
use windows::Win32::Graphics::Direct3D11::{ID3D11Device, ID3D11Texture2D};
use windows::Win32::Media::MediaFoundation::*;
use windows::Win32::System::Com::StructuredStorage::PROPVARIANT;
use windows::core::{GUID, HSTRING, Interface, Result};

const VIDEO: u32 = MF_SOURCE_READER_FIRST_VIDEO_STREAM.0 as u32;
const ALL: u32 = MF_SOURCE_READER_ALL_STREAMS.0 as u32;

pub struct Frame {
    pub texture: ID3D11Texture2D,
    /// Which image of the texture array holds this frame.
    pub slice: u32,
    /// In 100-nanosecond units from the start of the video.
    pub time: i64,
    /// The decoder reuses the texture once its sample is released.
    _sample: IMFSample,
}

pub struct Video {
    reader: IMFSourceReader,
    size: (u32, u32),
    _manager: IMFDXGIDeviceManager,
}

impl Video {
    /// Opens the first video stream. Sound is never decoded.
    pub fn open(path: &Path, device: &ID3D11Device) -> Result<Self> {
        unsafe {
            let (mut token, mut manager) = (0, None);
            MFCreateDXGIDeviceManager(&mut token, &mut manager)?;
            let manager = manager.expect("created above");
            manager.ResetDevice(device, token)?;

            let mut attributes = None;
            MFCreateAttributes(&mut attributes, 2)?;
            let attributes = attributes.expect("created above");
            attributes.SetUnknown(&MF_SOURCE_READER_D3D_MANAGER, &manager)?;
            attributes.SetUINT32(&MF_READWRITE_ENABLE_HARDWARE_TRANSFORMS, 1)?;

            let reader = MFCreateSourceReaderFromURL(&HSTRING::from(path), &attributes)?;
            reader.SetStreamSelection(ALL, false)?;
            reader.SetStreamSelection(VIDEO, true)?;
            let packed = reader.GetNativeMediaType(VIDEO, 0)?.GetUINT64(&MF_MT_FRAME_SIZE)?;

            let output = MFCreateMediaType()?;
            output.SetGUID(&MF_MT_MAJOR_TYPE, &MFMediaType_Video)?;
            output.SetGUID(&MF_MT_SUBTYPE, &MFVideoFormat_NV12)?;
            reader.SetCurrentMediaType(VIDEO, None, &output)?;

            Ok(Video { reader, size: ((packed >> 32) as u32, packed as u32), _manager: manager })
        }
    }

    pub fn size(&self) -> (u32, u32) {
        self.size
    }

    /// Decodes the next frame, or returns `None` at the end of the file.
    pub fn next(&mut self) -> Result<Option<Frame>> {
        loop {
            let (mut flags, mut time, mut sample) = (0, 0, None);
            unsafe {
                self.reader.ReadSample(
                    VIDEO,
                    0,
                    None,
                    Some(&mut flags),
                    Some(&mut time),
                    Some(&mut sample),
                )?;
            }
            if let Some(sample) = sample {
                unsafe {
                    // This fails for software decoders, which the prototype does not support.
                    let buffer: IMFDXGIBuffer = sample.GetBufferByIndex(0)?.cast()?;
                    let mut texture = std::ptr::null_mut();
                    buffer.GetResource(&ID3D11Texture2D::IID, &mut texture)?;
                    return Ok(Some(Frame {
                        texture: ID3D11Texture2D::from_raw(texture),
                        slice: buffer.GetSubresourceIndex()?,
                        time,
                        _sample: sample,
                    }));
                }
            }
            if flags & MF_SOURCE_READERF_ENDOFSTREAM.0 as u32 != 0 {
                return Ok(None);
            }
        }
    }

    /// Moves to the nearest key frame at or before `time`.
    pub fn seek(&mut self, time: i64) -> Result<()> {
        unsafe { self.reader.SetCurrentPosition(&GUID::zeroed(), &PROPVARIANT::from(time)) }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn open(path: &str) -> bool {
        crate::start_media().unwrap();
        let device = crate::render::create_device().unwrap();
        Video::open(path.as_ref(), &device).is_ok()
    }

    #[test]
    fn missing_file_is_an_error() {
        assert!(!open("does-not-exist.mp4"));
    }

    #[test]
    fn text_file_is_an_error() {
        assert!(!open("Cargo.toml"));
    }
}
