//! Scenes the app draws itself, handed to a session as frames.
//!
//! The engine says when a picture is due and what is on it. Each frame
//! carries that time, so the session waits as for a video and stays free to
//! pause or end.

pub mod draw;
pub mod world;

use engine::pause::Area;
use engine::scene::show::Show;
pub use engine::scene::show::{SceneSetup, World};
use windows::Win32::Graphics::Direct3D11::*;
use windows::Win32::Graphics::Dxgi::Common::{DXGI_FORMAT_B8G8R8A8_UNORM, DXGI_SAMPLE_DESC};

use crate::source::{Colours, Frame, FrameSource, Look, Result, Turn};
use draw::Painter;
pub use world::RealWorld;

pub struct SceneSource<W: World> {
    painter: Painter,
    targets: [ID3D11Texture2D; 2],
    which: usize,
    show: Show<W>,
}

fn target(device: &ID3D11Device, size: (u32, u32)) -> Result<ID3D11Texture2D> {
    let desc = D3D11_TEXTURE2D_DESC {
        Width: size.0,
        Height: size.1,
        MipLevels: 1,
        ArraySize: 1,
        Format: DXGI_FORMAT_B8G8R8A8_UNORM,
        SampleDesc: DXGI_SAMPLE_DESC {
            Count: 1,
            Quality: 0,
        },
        Usage: D3D11_USAGE_DEFAULT,
        BindFlags: (D3D11_BIND_RENDER_TARGET.0 | D3D11_BIND_SHADER_RESOURCE.0) as u32,
        CPUAccessFlags: 0,
        MiscFlags: 0,
    };
    let mut texture = None;
    unsafe { device.CreateTexture2D(&desc, None, Some(&mut texture)) }?;
    texture.ok_or_else(|| windows::core::Error::from_thread().into())
}

impl<W: World> SceneSource<W> {
    pub fn new(device: &ID3D11Device, setup: SceneSetup, world: W) -> Result<Self> {
        let show = Show::new(setup, world);
        let size = show.size();
        Ok(SceneSource {
            painter: Painter::new(device)?,
            targets: [target(device, size)?, target(device, size)?],
            which: 0,
            show,
        })
    }
}

impl<W: World> FrameSource for SceneSource<W> {
    fn size(&self) -> (u32, u32) {
        self.show.size()
    }

    fn next(&mut self) -> Result<Option<Frame>> {
        let next = self.show.next_picture();
        let (width, height) = self.show.size();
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
        let Some(back) = next.back else {
            let same = self.targets[self.which].clone();
            let mut frame = Frame::new(same, next.due, None, look);
            frame.repeat = true;
            return Ok(Some(frame));
        };
        self.which = 1 - self.which;
        let texture = self.targets[self.which].clone();
        self.painter.draw(&texture, &back, self.show.front())?;
        Ok(Some(Frame::new(texture, next.due, None, look)))
    }

    fn seek(&mut self, t: i64) -> Result<()> {
        self.show.seek(t);
        Ok(())
    }

    fn present(&self) -> Option<i64> {
        Some(self.show.time_now())
    }

    fn hardware(&self) -> bool {
        true
    }
}

#[cfg(test)]
mod tests;
