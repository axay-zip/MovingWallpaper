//! Decodes a video into GPU textures.

use std::marker::PhantomData;
use std::path::Path;

use engine::pause::Area;
use windows::Win32::Foundation::E_FAIL;
use windows::Win32::Graphics::Direct3D11::*;
use windows::Win32::Graphics::Dxgi::Common::{
    DXGI_FORMAT_NV12, DXGI_FORMAT_P010, DXGI_SAMPLE_DESC,
};
use windows::Win32::Media::MediaFoundation::*;
use windows::Win32::System::Com::StructuredStorage::PROPVARIANT;
use windows::Win32::System::Com::{COINIT_MULTITHREADED, CoInitializeEx, CoUninitialize};
use windows::core::{Error, GUID, HSTRING, Interface};

use crate::render::size_of;
use crate::source::{Colours, Failure, Frame, FrameSource, Look, Result, Turn, check_size};

const VIDEO: u32 = MF_SOURCE_READER_FIRST_VIDEO_STREAM.0 as u32;
const ALL: u32 = MF_SOURCE_READER_ALL_STREAMS.0 as u32;
const DAMAGED: &str = "This video is damaged";

/// COM and Media Foundation, for as long as this exists. Windows counts the
/// starts, so several at once are fine.
pub(crate) struct MediaRuntime {
    com: bool,
    /// COM has to be left on the thread that entered it.
    one_thread: PhantomData<*const ()>,
}

impl MediaRuntime {
    pub fn start() -> windows::core::Result<Self> {
        // Fails if the thread uses COM in another way, which works as well.
        let com = unsafe { CoInitializeEx(None, COINIT_MULTITHREADED) }.is_ok();
        let runtime = MediaRuntime {
            com,
            one_thread: PhantomData,
        };
        match unsafe { MFStartup(MF_VERSION, MFSTARTUP_LITE) } {
            Ok(()) => Ok(runtime),
            Err(e) => {
                // Only COM has been started.
                std::mem::forget(runtime);
                if com {
                    unsafe { CoUninitialize() };
                }
                Err(e)
            }
        }
    }
}

impl Drop for MediaRuntime {
    fn drop(&mut self) {
        unsafe {
            let _ = MFShutdown();
            if self.com {
                CoUninitialize();
            }
        }
    }
}

/// What the decoder delivers at the moment. Can change within a file.
#[derive(Clone, Copy)]
struct Output {
    /// Size in memory, with padding.
    size: (u32, u32),
    ten_bit: bool,
    look: Look,
}

/// The pictures of a video file. Sound is never decoded.
pub struct Video {
    reader: IMFSourceReader,
    /// What the file says about itself.
    native: IMFMediaType,
    output: Output,
    hardware: bool,
    /// Frames decoded by the processor are copied into this one.
    uploaded: Option<ID3D11Texture2D>,
    device: ID3D11Device,
    _manager: Option<IMFDXGIDeviceManager>,
    _runtime: MediaRuntime,
}

impl Video {
    pub fn open(path: &Path, device: &ID3D11Device) -> Result<Self> {
        Self::open_with(path, device, true)
    }

    /// Without `card`, everything is decoded by the processor.
    fn open_with(path: &Path, device: &ID3D11Device, card: bool) -> Result<Self> {
        let runtime = MediaRuntime::start()?;
        unsafe {
            let mut attributes = None;
            MFCreateAttributes(&mut attributes, 2)?;
            let attributes = attributes.expect("created above");
            let mut manager = None;
            if card {
                let mut token = 0;
                MFCreateDXGIDeviceManager(&mut token, &mut manager)?;
                if let Some(manager) = &manager {
                    manager.ResetDevice(device, token)?;
                    attributes.SetUnknown(&MF_SOURCE_READER_D3D_MANAGER, manager)?;
                }
                attributes.SetUINT32(&MF_READWRITE_ENABLE_HARDWARE_TRANSFORMS, 1)?;
            }
            let reader = MFCreateSourceReaderFromURL(&HSTRING::from(path), &attributes)?;
            reader.SetStreamSelection(ALL, false)?;
            reader.SetStreamSelection(VIDEO, true)?;

            // Before the next step creates a decoder.
            let native = reader.GetNativeMediaType(VIDEO, 0)?;
            let (width, height) = frame_size(&native)?;
            check_size(width, height).map_err(Failure::new)?;
            refuse_hdr(&native)?;

            choose_format(&reader)?;
            let output = read_output(&reader, &native)?;
            Ok(Video {
                reader,
                native,
                output,
                hardware: false,
                uploaded: None,
                device: device.clone(),
                _manager: manager,
                _runtime: runtime,
            })
        }
    }

    fn frame(&mut self, sample: IMFSample, time: i64) -> Result<Frame> {
        let look = self.output.look;
        unsafe {
            let first = sample.GetBufferByIndex(0)?;
            let Ok(buffer) = first.cast::<IMFDXGIBuffer>() else {
                self.hardware = false;
                let texture = self.upload(&sample.ConvertToContiguousBuffer()?)?;
                return Ok(Frame::new(texture, time, None, look));
            };
            let mut texture = std::ptr::null_mut();
            buffer.GetResource(&ID3D11Texture2D::IID, &mut texture)?;
            let texture = ID3D11Texture2D::from_raw(texture);
            // Some software decoders deliver textures too, but only those
            // filled by the card's decoder are made for one.
            let mut desc = D3D11_TEXTURE2D_DESC::default();
            texture.GetDesc(&mut desc);
            self.hardware = desc.BindFlags & D3D11_BIND_DECODER.0 as u32 != 0;
            let slice = buffer.GetSubresourceIndex()?;
            Ok(Frame::from_sample(texture, slice, time, look, sample))
        }
    }

    /// Copies a frame from ordinary memory to the graphics card.
    fn upload(&mut self, buffer: &IMFMediaBuffer) -> Result<ID3D11Texture2D> {
        let texture = match &self.uploaded {
            Some(texture) => texture.clone(),
            None => self.uploaded.insert(self.create_texture()?).clone(),
        };
        let (width, height) = self.output.size;
        let row = width as usize * if self.output.ten_bit { 2 } else { 1 };
        let copy = |data: *const u8, pitch: usize, length: usize| -> Result<()> {
            // Brightness for every line, then colour for every second one.
            let lines = height as usize * 3 / 2;
            if data.is_null() || pitch < row || length < pitch * (lines - 1) + row {
                return Err(Failure::new(DAMAGED));
            }
            unsafe {
                let context = self.device.GetImmediateContext()?;
                context.UpdateSubresource(&texture, 0, None, data.cast(), pitch as u32, 0);
            }
            Ok(())
        };
        unsafe {
            if let Ok(buffer) = buffer.cast::<IMF2DBuffer2>() {
                let (mut data, mut start) = (std::ptr::null_mut(), std::ptr::null_mut());
                let (mut pitch, mut length) = (0, 0);
                let read = MF2DBuffer_LockFlags_Read;
                buffer.Lock2DSize(read, &mut data, &mut pitch, &mut start, &mut length)?;
                let before = (data as usize).saturating_sub(start as usize);
                let length = (length as usize).saturating_sub(before);
                // Upside-down pictures have a negative pitch; YUV never is.
                let result = copy(data, pitch.max(0) as usize, length);
                buffer.Unlock2D()?;
                result?;
            } else {
                let (mut data, mut length) = (std::ptr::null_mut(), 0);
                buffer.Lock(&mut data, None, Some(&mut length))?;
                let result = copy(data, row, length as usize);
                buffer.Unlock()?;
                result?;
            }
        }
        Ok(texture)
    }

    fn create_texture(&self) -> windows::core::Result<ID3D11Texture2D> {
        let format = if self.output.ten_bit {
            DXGI_FORMAT_P010
        } else {
            DXGI_FORMAT_NV12
        };
        let desc = D3D11_TEXTURE2D_DESC {
            Width: self.output.size.0,
            Height: self.output.size.1,
            MipLevels: 1,
            ArraySize: 1,
            Format: format,
            SampleDesc: DXGI_SAMPLE_DESC {
                Count: 1,
                Quality: 0,
            },
            Usage: D3D11_USAGE_DEFAULT,
            ..Default::default()
        };
        let mut texture = None;
        unsafe {
            self.device
                .CreateTexture2D(&desc, None, Some(&mut texture))?
        };
        Ok(texture.expect("created above"))
    }
}

impl FrameSource for Video {
    fn size(&self) -> (u32, u32) {
        self.output.look.size()
    }

    fn next(&mut self) -> Result<Option<Frame>> {
        let found = first_sample(|| {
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
            // Comes with the first frame that differs. For many files that is
            // the very first, as only the decoder knows about the padding.
            if flags & MF_SOURCE_READERF_CURRENTMEDIATYPECHANGED.0 as u32 != 0 {
                self.output = read_output(&self.reader, &self.native)?;
                self.uploaded = None;
            }
            Ok((flags, sample.map(|sample| (sample, time))))
        })?;
        found
            .map(|(sample, time)| self.frame(sample, time))
            .transpose()
    }

    /// Moves to the nearest key frame at or before `t`.
    fn seek(&mut self, t: i64) -> Result<()> {
        let position = PROPVARIANT::from(t);
        unsafe { self.reader.SetCurrentPosition(&GUID::zeroed(), &position)? };
        Ok(())
    }

    fn hardware(&self) -> bool {
        self.hardware
    }
}

/// Gaps in a file give reads without a sample. More than this many in a row
/// mean that nothing is going to come.
const MAX_EMPTY_READS: u32 = 1000;

/// Reads until there is a sample, or `None` at the end of the file. `read`
/// returns the reader's flags and the sample.
fn first_sample<T>(mut read: impl FnMut() -> Result<(u32, Option<T>)>) -> Result<Option<T>> {
    // With a cause, so that an unplugged drive is recognised.
    let damaged = |cause: &str| Failure {
        cause: Some(Error::new(E_FAIL, cause)),
        ..Failure::new(DAMAGED)
    };
    for _ in 0..MAX_EMPTY_READS {
        let (flags, sample) = read()?;
        if flags & MF_SOURCE_READERF_ERROR.0 as u32 != 0 {
            return Err(damaged("the reader reports an error"));
        }
        if sample.is_some() {
            return Ok(sample);
        }
        if flags & MF_SOURCE_READERF_ENDOFSTREAM.0 as u32 != 0 {
            return Ok(None);
        }
    }
    Err(damaged("the reader gives no pictures"))
}

/// Creates the decoder and takes the format it likes best.
///
/// For 10-bit files that is P010. Windows would also give NV12 for them, but
/// then it decodes on the processor, which costs many times more.
fn choose_format(reader: &IMFSourceReader) -> windows::core::Result<()> {
    let set = |subtype: &GUID| unsafe {
        let format = MFCreateMediaType()?;
        format.SetGUID(&MF_MT_MAJOR_TYPE, &MFMediaType_Video)?;
        format.SetGUID(&MF_MT_SUBTYPE, subtype)?;
        reader.SetCurrentMediaType(VIDEO, None, &format)
    };
    set(&MFVideoFormat_NV12).or_else(|_| set(&MFVideoFormat_P010))?;
    if first_offer(reader) == Some(MFVideoFormat_P010) {
        // If this is refused after all, NV12 stays.
        let _ = set(&MFVideoFormat_P010);
    }
    Ok(())
}

/// The first of the two usable formats in the decoder's list.
fn first_offer(reader: &IMFSourceReader) -> Option<GUID> {
    unsafe {
        let (mut category, mut decoder) = (GUID::zeroed(), None);
        let reader = reader.cast::<IMFSourceReaderEx>().ok()?;
        // Windows refuses the call without a place for the category.
        reader
            .GetTransformForStream(VIDEO, 0, Some(&mut category), &mut decoder)
            .ok()?;
        let decoder = decoder?;
        (0..)
            .map_while(|i| decoder.GetOutputAvailableType(0, i).ok())
            .filter_map(|offer| offer.GetGUID(&MF_MT_SUBTYPE).ok())
            .find(|format| [MFVideoFormat_NV12, MFVideoFormat_P010].contains(format))
    }
}

fn frame_size(t: &IMFMediaType) -> windows::core::Result<(u32, u32)> {
    let packed = unsafe { t.GetUINT64(&MF_MT_FRAME_SIZE)? };
    Ok(((packed >> 32) as u32, packed as u32))
}

fn refuse_hdr(t: &IMFMediaType) -> Result<()> {
    let curve = unsafe { t.GetUINT32(&MF_MT_TRANSFER_FUNCTION) };
    let hdr = [MFVideoTransFunc_2084, MFVideoTransFunc_HLG].map(|f| f.0 as u32);
    match curve {
        Ok(curve) if hdr.contains(&curve) => Err(Failure::new("HDR videos are not supported yet")),
        _ => Ok(()),
    }
}

fn read_output(reader: &IMFSourceReader, native: &IMFMediaType) -> Result<Output> {
    let current = unsafe { reader.GetCurrentMediaType(VIDEO)? };
    // Some files only reveal these inside the video data.
    let size = frame_size(&current)?;
    check_size(size.0, size.1).map_err(Failure::new)?;
    refuse_hdr(&current)?;

    // The decoder knows better, but does not pass on everything. Zero means
    // unknown.
    let stated = |key: &GUID| {
        [&current, native]
            .into_iter()
            .filter_map(|t| unsafe { t.GetUINT32(key) }.ok())
            .find(|value| *value != 0)
    };
    let visible = [&current, native]
        .into_iter()
        .find_map(|t| visible_part(t, size))
        .unwrap_or(Area {
            left: 0,
            top: 0,
            right: size.0 as i32,
            bottom: size.1 as i32,
        });
    let bt709 = match stated(&MF_MT_YUV_MATRIX).map(|m| MFVideoTransferMatrix(m as i32)) {
        None => size_of(visible).1 >= 720,
        Some(matrix) => matrix != MFVideoTransferMatrix_BT601,
    };
    let full = MFNominalRange_0_255.0 as u32;
    let turn = match stated(&MF_MT_VIDEO_ROTATION) {
        Some(90) => Turn::Quarter,
        Some(180) => Turn::Half,
        Some(270) => Turn::ThreeQuarters,
        _ => Turn::None,
    };
    Ok(Output {
        size,
        ten_bit: unsafe { current.GetGUID(&MF_MT_SUBTYPE)? } == MFVideoFormat_P010,
        look: Look {
            visible,
            turn,
            colours: Colours::Yuv {
                bt709,
                full_range: stated(&MF_MT_VIDEO_NOMINAL_RANGE) == Some(full),
            },
        },
    })
}

/// The part that is picture, if the type states one that makes sense.
fn visible_part(t: &IMFMediaType, size: (u32, u32)) -> Option<Area> {
    let mut area = MFVideoArea::default();
    let length = std::mem::size_of::<MFVideoArea>();
    // SAFETY: the type is plain data, for which all bytes are valid.
    let bytes = unsafe { std::slice::from_raw_parts_mut((&raw mut area).cast::<u8>(), length) };
    unsafe { t.GetBlob(&MF_MT_MINIMUM_DISPLAY_APERTURE, bytes, None) }.ok()?;
    let (left, top) = (i32::from(area.OffsetX.value), i32::from(area.OffsetY.value));
    let visible = Area {
        left,
        top,
        right: left.checked_add(area.Area.cx)?,
        bottom: top.checked_add(area.Area.cy)?,
    };
    let inside = left >= 0
        && top >= 0
        && visible.right > left
        && visible.bottom > top
        && visible.right as u32 <= size.0
        && visible.bottom as u32 <= size.1;
    inside.then_some(visible)
}

#[cfg(test)]
mod tests;
