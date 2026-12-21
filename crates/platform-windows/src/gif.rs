//! Plays a GIF. The engine reads it; here its picture is copied to one texture
//! on the graphics card.

use std::path::{Path, PathBuf};

pub use engine::gif::is_gif;
use engine::gif::{Problem, Reader};
use engine::pause::Area;
use windows::Win32::Foundation::{E_FAIL, WIN32_ERROR};
use windows::Win32::Graphics::Direct3D11::*;
use windows::Win32::Graphics::Dxgi::Common::{DXGI_FORMAT_B8G8R8A8_UNORM, DXGI_SAMPLE_DESC};
use windows::core::Error;

use crate::source::{Colours, Failure, Frame, FrameSource, Look, Result, Turn, log_name};

/// Without a cause the player could not tell a vanished file from a damaged
/// one.
impl From<Problem> for Failure {
    fn from(p: Problem) -> Self {
        let cause = match (p.os, p.cause) {
            (Some(code), _) => Some(Error::from_hresult(WIN32_ERROR(code as u32).to_hresult())),
            (None, Some(why)) => Some(Error::new(E_FAIL, why)),
            (None, None) => None,
        };
        Failure {
            text: p.text,
            cause,
        }
    }
}

/// The pictures of a GIF file.
pub struct Gif {
    path: PathBuf,
    reader: Reader,
    texture: ID3D11Texture2D,
    /// Where the card is given what changed.
    staging: ID3D11Texture2D,
    device: ID3D11Device,
    /// Pictures before this time are only decoded, for the player skips them.
    show_from: i64,
    #[cfg(test)]
    uploads: u32,
}

impl Gif {
    pub fn open(path: &Path, device: &ID3D11Device) -> Result<Self> {
        let reader = Reader::open(path)?;
        let (texture, staging) = create_textures(device, &reader)?;
        Ok(Gif {
            path: path.to_owned(),
            reader,
            texture,
            staging,
            device: device.clone(),
            show_from: 0,
            #[cfg(test)]
            uploads: 0,
        })
    }

    /// Copies what has changed to the card.
    ///
    /// Goes through a texture of its own that is written to. Handing the
    /// pixels to `UpdateSubresource` instead made the process keep about 400
    /// MB at 1080p, in the driver, for as long as it played.
    fn upload(&mut self) -> Result<()> {
        let Some(dirty) = self.reader.take_changed() else {
            return Ok(());
        };
        #[cfg(test)]
        {
            self.uploads += 1;
        }
        let pitch = self.reader.size().0 as usize * 4;
        let (left, right) = (dirty.left as usize * 4, dirty.right as usize * 4);
        let part = D3D11_BOX {
            left: dirty.left,
            top: dirty.top,
            front: 0,
            right: dirty.right,
            bottom: dirty.bottom,
            back: 1,
        };
        unsafe {
            let context = self.device.GetImmediateContext()?;
            let mut mapped = D3D11_MAPPED_SUBRESOURCE::default();
            context.Map(&self.staging, 0, D3D11_MAP_WRITE, 0, Some(&mut mapped))?;
            let rows = dirty.top as usize..dirty.bottom as usize;
            for y in rows {
                let from = &self.reader.pixels()[y * pitch + left..y * pitch + right];
                // SAFETY: the texture has as many rows of `RowPitch` bytes as
                // the canvas, and each row has room for the canvas's width.
                let to = mapped
                    .pData
                    .cast::<u8>()
                    .add(y * mapped.RowPitch as usize + left);
                std::ptr::copy_nonoverlapping(from.as_ptr(), to, from.len());
            }
            context.Unmap(&self.staging, 0);
            let (x, y) = (dirty.left, dirty.top);
            context.CopySubresourceRegion(&self.texture, 0, x, y, 0, &self.staging, 0, Some(&part));
        }
        Ok(())
    }
}

impl FrameSource for Gif {
    fn size(&self) -> (u32, u32) {
        self.reader.size()
    }

    fn next(&mut self) -> Result<Option<Frame>> {
        let Some(shown) = self.reader.next()? else {
            if let Some(why) = self.reader.take_damage() {
                tracing::debug!(file = log_name(&self.path), %why, "damaged GIF, playing what there is");
            }
            return Ok(None);
        };
        if shown.time >= self.show_from {
            self.upload()?;
        }
        let (width, height) = self.reader.size();
        let look = Look {
            visible: Area {
                left: 0,
                top: 0,
                right: width as i32,
                bottom: height as i32,
            },
            turn: Turn::None,
            colours: Colours::Rgb,
        };
        Ok(Some(Frame::new(
            self.texture.clone(),
            shown.time,
            Some(shown.length),
            look,
        )))
    }

    /// Always goes back to the start, whatever `t` is. The player skips the
    /// frames before `t`, as it does after a seek in a video. They are decoded
    /// and put on the canvas, but not sent to the card: the first one from `t`
    /// on takes all that has changed with it.
    fn seek(&mut self, t: i64) -> Result<()> {
        self.reader.rewind()?;
        self.show_from = t;
        Ok(())
    }

    fn hardware(&self) -> bool {
        false
    }
}

/// The texture that is drawn from, and one to write to that it is copied from.
fn create_textures(
    device: &ID3D11Device,
    reader: &Reader,
) -> Result<(ID3D11Texture2D, ID3D11Texture2D)> {
    // No bind flags: the scaler reads it like the frames of a video.
    let desc = D3D11_TEXTURE2D_DESC {
        Width: reader.size().0,
        Height: reader.size().1,
        MipLevels: 1,
        ArraySize: 1,
        Format: DXGI_FORMAT_B8G8R8A8_UNORM,
        SampleDesc: DXGI_SAMPLE_DESC {
            Count: 1,
            Quality: 0,
        },
        Usage: D3D11_USAGE_DEFAULT,
        ..Default::default()
    };
    let writable = D3D11_TEXTURE2D_DESC {
        Usage: D3D11_USAGE_STAGING,
        CPUAccessFlags: D3D11_CPU_ACCESS_WRITE.0 as u32,
        ..desc
    };
    let data = D3D11_SUBRESOURCE_DATA {
        pSysMem: reader.pixels().as_ptr().cast(),
        SysMemPitch: reader.size().0 * 4,
        SysMemSlicePitch: 0,
    };
    let (mut texture, mut staging) = (None, None);
    unsafe {
        device.CreateTexture2D(&desc, Some(&data), Some(&mut texture))?;
        device.CreateTexture2D(&writable, None, Some(&mut staging))?;
    }
    Ok((
        texture.expect("created above"),
        staging.expect("created above"),
    ))
}

#[cfg(test)]
mod tests;
