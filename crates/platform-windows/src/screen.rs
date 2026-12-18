//! Puts pictures on windows: playing ones, and ones that stay.

use windows::Win32::Foundation::HWND;
use windows::Win32::Graphics::Direct3D11::*;
use windows::Win32::Graphics::Dxgi::Common::{DXGI_FORMAT_B8G8R8A8_UNORM, DXGI_SAMPLE_DESC};
use windows::Win32::Graphics::Dxgi::*;
use windows::core::{Interface, Result};

use crate::render::{Placement, Scaler, new_device, size_of, texture_size};
use crate::source::Frame;

/// A small device that only keeps pictures on windows.
pub(crate) fn create_still_device() -> Result<ID3D11Device> {
    new_device(D3D11_CREATE_DEVICE_BGRA_SUPPORT | D3D11_CREATE_DEVICE_SINGLETHREADED)
}

/// Gives back memory that was only needed for copying.
fn free_unused(device: &ID3D11Device) {
    unsafe {
        if let Ok(context) = device.GetImmediateContext() {
            context.Flush();
        }
        if let Ok(device) = device.cast::<IDXGIDevice3>() {
            device.Trim();
        }
    }
}

/// A swap chain of one window. Several can share a window, and the one that
/// presents last is seen.
struct Chain {
    swap_chain: IDXGISwapChain1,
    size: (u32, u32),
    #[cfg(test)]
    history: history::Entry,
}

impl Chain {
    fn new(device: &ID3D11Device, hwnd: HWND, size: (u32, u32)) -> Result<Self> {
        // A window can be empty for a moment while displays change.
        let size = (size.0.max(1), size.1.max(1));
        unsafe {
            let factory: IDXGIFactory2 = device.cast::<IDXGIDevice>()?.GetAdapter()?.GetParent()?;
            let swap_chain = factory.CreateSwapChainForHwnd(
                device,
                hwnd,
                &DXGI_SWAP_CHAIN_DESC1 {
                    Width: size.0,
                    Height: size.1,
                    Format: DXGI_FORMAT_B8G8R8A8_UNORM,
                    SampleDesc: DXGI_SAMPLE_DESC {
                        Count: 1,
                        Quality: 0,
                    },
                    BufferUsage: DXGI_USAGE_RENDER_TARGET_OUTPUT,
                    // The flip modes leave 64 MB behind in the desktop
                    // compositor each time a swap chain goes away.
                    BufferCount: 1,
                    SwapEffect: DXGI_SWAP_EFFECT_DISCARD,
                    ..Default::default()
                },
                None,
                None,
            )?;
            factory.MakeWindowAssociation(hwnd, DXGI_MWA_NO_ALT_ENTER)?;
            Ok(Chain {
                swap_chain,
                size,
                #[cfg(test)]
                history: history::Entry::new(hwnd),
            })
        }
    }

    fn fits(&self, size: (u32, u32)) -> bool {
        self.size == (size.0.max(1), size.1.max(1))
    }

    fn buffer(&self) -> Result<ID3D11Texture2D> {
        unsafe { self.swap_chain.GetBuffer(0) }
    }

    fn present(&self) -> Result<()> {
        #[cfg(test)]
        let pixels = history::pixels(&self.buffer()?);
        // Not waiting for the display here: with several displays the waits
        // would add up and slow the video down. The session does the timing.
        unsafe { self.swap_chain.Present(0, DXGI_PRESENT(0)).ok()? };
        #[cfg(test)]
        self.history.presented(pixels);
        Ok(())
    }
}

/// The playing picture of one window.
pub(crate) struct Screen {
    scaler: Option<(Scaler, ID3D11VideoProcessorOutputView)>,
    chain: Chain,
}

impl Screen {
    pub fn new(device: &ID3D11Device, hwnd: HWND, size: (u32, u32)) -> Result<Self> {
        Ok(Screen {
            scaler: None,
            chain: Chain::new(device, hwnd, size)?,
        })
    }

    /// Whether this screen still has the right number of pixels.
    pub fn fits(&self, size: (u32, u32)) -> bool {
        self.chain.fits(size)
    }

    pub fn draw(&mut self, device: &ID3D11Device, frame: &Frame, p: &Placement) -> Result<()> {
        let input = texture_size(&frame.texture);
        let (scaler, output) = match &mut self.scaler {
            Some(ready) if ready.0.input == input => ready,
            old => {
                let scaler = Scaler::new(device, input, self.chain.size)?;
                let view = scaler.output_view(&self.chain.buffer()?)?;
                old.insert((scaler, view))
            }
        };
        scaler.draw(frame, p, output)?;
        self.chain.present()
    }
}

/// A picture that stays on a window without the device that made it.
pub(crate) struct Still {
    _chain: Chain,
}

impl Still {
    /// Draws the frame as a `Screen` would, but out of sight, and presents a
    /// copy of it from the small device `keeper`. The frame is drawn again
    /// because Windows does not promise what a presented buffer contains.
    pub fn new(
        device: &ID3D11Device,
        keeper: &ID3D11Device,
        hwnd: HWND,
        frame: &Frame,
        p: &Placement,
    ) -> Result<Self> {
        let chain = Chain::new(keeper, hwnd, size_of(p.area))?;
        let drawn = texture(device, chain.size, Purpose::Draw)?;
        let mut scaler = Scaler::new(device, texture_size(&frame.texture), chain.size)?;
        scaler.draw(frame, p, &scaler.output_view(&drawn)?)?;
        copy_between(device, &drawn, keeper, &chain.buffer()?, chain.size)?;
        chain.present()?;
        free_unused(keeper);
        Ok(Still { _chain: chain })
    }
}

/// Copies a picture to another device, through ordinary memory.
///
/// Goes in strips through one small texture on each side. A whole 4K picture
/// at once, or `UpdateSubresource`, makes the driver keep 40 MB and more.
fn copy_between(
    from: &ID3D11Device,
    source: &ID3D11Texture2D,
    to: &ID3D11Device,
    target: &ID3D11Texture2D,
    (width, height): (u32, u32),
) -> Result<()> {
    const LINES: u32 = 64;
    let lines = LINES.min(height);
    let read = texture(from, (width, lines), Purpose::Read)?;
    let write = texture(to, (width, lines), Purpose::Write)?;
    let area = |top, bottom| D3D11_BOX {
        left: 0,
        top,
        front: 0,
        right: width,
        bottom,
        back: 1,
    };
    let row = width as usize * 4;
    unsafe {
        let (from, to) = (from.GetImmediateContext()?, to.GetImmediateContext()?);
        for top in (0..height).step_by(LINES as usize) {
            let count = lines.min(height - top);
            let part = area(top, top + count);
            from.CopySubresourceRegion(&read, 0, 0, 0, 0, source, 0, Some(&part));
            let mut input = D3D11_MAPPED_SUBRESOURCE::default();
            let mut output = D3D11_MAPPED_SUBRESOURCE::default();
            // Both wait until the graphics card has done the strip before.
            from.Map(&read, 0, D3D11_MAP_READ, 0, Some(&mut input))?;
            if let Err(e) = to.Map(&write, 0, D3D11_MAP_WRITE, 0, Some(&mut output)) {
                from.Unmap(&read, 0);
                return Err(e);
            }
            for y in 0..count as usize {
                // SAFETY: both are mapped, with `count` rows of at least `row`
                // bytes, and belong to different textures.
                let line = input.pData.cast::<u8>().add(y * input.RowPitch as usize);
                let place = output.pData.cast::<u8>().add(y * output.RowPitch as usize);
                std::ptr::copy_nonoverlapping(line, place, row);
            }
            to.Unmap(&write, 0);
            from.Unmap(&read, 0);
            to.CopySubresourceRegion(target, 0, 0, top, 0, &write, 0, Some(&area(0, count)));
        }
    }
    Ok(())
}

/// What a BGRA texture is for.
enum Purpose {
    Draw,
    /// Read by the processor.
    Read,
    /// Written by the processor.
    Write,
}

fn texture(device: &ID3D11Device, size: (u32, u32), purpose: Purpose) -> Result<ID3D11Texture2D> {
    let (usage, bind, access) = match purpose {
        Purpose::Draw => (D3D11_USAGE_DEFAULT, D3D11_BIND_RENDER_TARGET.0, 0),
        Purpose::Read => (D3D11_USAGE_STAGING, 0, D3D11_CPU_ACCESS_READ.0),
        Purpose::Write => (D3D11_USAGE_STAGING, 0, D3D11_CPU_ACCESS_WRITE.0),
    };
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
        Usage: usage,
        BindFlags: bind as u32,
        CPUAccessFlags: access as u32,
        MiscFlags: 0,
    };
    let mut texture = None;
    unsafe { device.CreateTexture2D(&desc, None, Some(&mut texture))? };
    Ok(texture.expect("created above"))
}

#[cfg(test)]
pub(crate) mod history;

#[cfg(test)]
mod tests {
    use super::*;
    use crate::render::create_device;
    use crate::test_support::{bgra_texture, read_pixels};

    #[test]
    fn copies_between_devices_are_exact() {
        let (from, to) = (create_device().unwrap(), create_still_device().unwrap());
        // Heights around the size of a strip, and a width that is no power of two.
        for size in [(101, 1), (101, 64), (101, 150)] {
            let pixels: Vec<[u8; 4]> = (0..size.0 * size.1)
                .map(|i| [i as u8, (i >> 8) as u8, (i % 101) as u8, 255])
                .collect();
            let source = bgra_texture(&from, size, &pixels);
            let target = texture(&to, size, Purpose::Draw).unwrap();
            copy_between(&from, &source, &to, &target, size).unwrap();
            assert!(read_pixels(&to, &target) == pixels, "{size:?}");
        }
    }
}
