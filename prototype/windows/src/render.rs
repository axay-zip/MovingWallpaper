//! Scales decoded frames to the window on the GPU and shows them.

use std::mem::ManuallyDrop;
use windows::Win32::Foundation::{HMODULE, HWND, RECT};
use windows::Win32::Graphics::Direct3D::D3D_DRIVER_TYPE_HARDWARE;
use windows::Win32::Graphics::Direct3D11::*;
use windows::Win32::Graphics::Dxgi::Common::{DXGI_FORMAT_B8G8R8A8_UNORM, DXGI_RATIONAL, DXGI_SAMPLE_DESC};
use windows::Win32::Graphics::Dxgi::*;
use windows::Win32::UI::WindowsAndMessaging::GetClientRect;
use windows::core::{Interface, Result};

use crate::video::Frame;

#[derive(Clone, Copy, PartialEq, Debug)]
pub enum PresentMode {
    /// Copies into the window. Works in layered windows.
    Blt,
    /// Hands the buffer to the desktop compositor without a copy.
    Flip,
}

/// The centred part of the video that fills the output without distortion,
/// as left, top, right, bottom.
fn fill_source(video: (u32, u32), output: (u32, u32)) -> (i32, i32, i32, i32) {
    let (vw, vh) = (video.0 as u64, video.1 as u64);
    let (ow, oh) = (output.0.max(1) as u64, output.1.max(1) as u64);
    let (w, h) = if vw * oh > ow * vh { (vh * ow / oh, vh) } else { (vw, vw * oh / ow) };
    let (x, y) = ((vw - w) / 2, (vh - h) / 2);
    (x as i32, y as i32, (x + w) as i32, (y + h) as i32)
}

pub fn create_device() -> Result<ID3D11Device> {
    let mut device = None;
    unsafe {
        D3D11CreateDevice(
            None,
            D3D_DRIVER_TYPE_HARDWARE,
            HMODULE::default(),
            D3D11_CREATE_DEVICE_BGRA_SUPPORT | D3D11_CREATE_DEVICE_VIDEO_SUPPORT,
            None,
            D3D11_SDK_VERSION,
            Some(&mut device),
            None,
            None,
        )?;
        let device = device.expect("created above");
        // The decoder uses the device from its own threads.
        let _ = device.cast::<ID3D11Multithread>()?.SetMultithreadProtected(true);
        Ok(device)
    }
}

pub struct Renderer {
    video_device: ID3D11VideoDevice,
    context: ID3D11VideoContext,
    swap_chain: IDXGISwapChain1,
    enumerator: ID3D11VideoProcessorEnumerator,
    processor: ID3D11VideoProcessor,
}

impl Renderer {
    pub fn new(device: &ID3D11Device, hwnd: HWND, video: (u32, u32), mode: PresentMode) -> Result<Self> {
        unsafe {
            let mut client = RECT::default();
            GetClientRect(hwnd, &mut client)?;
            let output = (client.right.max(1) as u32, client.bottom.max(1) as u32);

            let (buffers, effect) = match mode {
                PresentMode::Blt => (1, DXGI_SWAP_EFFECT_DISCARD),
                PresentMode::Flip => (2, DXGI_SWAP_EFFECT_FLIP_DISCARD),
            };
            let factory: IDXGIFactory2 = device.cast::<IDXGIDevice>()?.GetAdapter()?.GetParent()?;
            let swap_chain = factory.CreateSwapChainForHwnd(
                device,
                hwnd,
                &DXGI_SWAP_CHAIN_DESC1 {
                    Width: output.0,
                    Height: output.1,
                    Format: DXGI_FORMAT_B8G8R8A8_UNORM,
                    SampleDesc: DXGI_SAMPLE_DESC { Count: 1, Quality: 0 },
                    BufferUsage: DXGI_USAGE_RENDER_TARGET_OUTPUT,
                    BufferCount: buffers,
                    SwapEffect: effect,
                    ..Default::default()
                },
                None,
                None,
            )?;
            factory.MakeWindowAssociation(hwnd, DXGI_MWA_NO_ALT_ENTER)?;

            let rate = DXGI_RATIONAL { Numerator: 30, Denominator: 1 };
            let video_device: ID3D11VideoDevice = device.cast()?;
            let enumerator =
                video_device.CreateVideoProcessorEnumerator(&D3D11_VIDEO_PROCESSOR_CONTENT_DESC {
                    InputFrameFormat: D3D11_VIDEO_FRAME_FORMAT_PROGRESSIVE,
                    InputFrameRate: rate,
                    InputWidth: video.0,
                    InputHeight: video.1,
                    OutputFrameRate: rate,
                    OutputWidth: output.0,
                    OutputHeight: output.1,
                    Usage: D3D11_VIDEO_USAGE_PLAYBACK_NORMAL,
                })?;
            let processor = video_device.CreateVideoProcessor(&enumerator, 0)?;

            let context: ID3D11VideoContext = device.GetImmediateContext()?.cast()?;
            let (left, top, right, bottom) = fill_source(video, output);
            let source = RECT { left, top, right, bottom };
            context.VideoProcessorSetStreamSourceRect(&processor, 0, true, Some(&source));
            context.VideoProcessorSetStreamDestRect(&processor, 0, true, Some(&client));
            // Input: BT.709, limited range. Output: full-range RGB.
            let colour = |bits| D3D11_VIDEO_PROCESSOR_COLOR_SPACE { _bitfield: bits };
            context.VideoProcessorSetStreamColorSpace(&processor, 0, &colour(1 << 2 | 1 << 4));
            context.VideoProcessorSetOutputColorSpace(&processor, &colour(2 << 4));

            Ok(Renderer { video_device, context, swap_chain, enumerator, processor })
        }
    }

    /// Scales the frame to fill the window, centred, and shows it.
    pub fn draw(&mut self, frame: &Frame) -> Result<()> {
        unsafe {
            let mut input = None;
            self.video_device.CreateVideoProcessorInputView(
                &frame.texture,
                &self.enumerator,
                &D3D11_VIDEO_PROCESSOR_INPUT_VIEW_DESC {
                    FourCC: 0,
                    ViewDimension: D3D11_VPIV_DIMENSION_TEXTURE2D,
                    Anonymous: D3D11_VIDEO_PROCESSOR_INPUT_VIEW_DESC_0 {
                        Texture2D: D3D11_TEX2D_VPIV { MipSlice: 0, ArraySlice: frame.slice },
                    },
                },
                Some(&mut input),
            )?;
            let target: ID3D11Texture2D = self.swap_chain.GetBuffer(0)?;
            let mut output = None;
            self.video_device.CreateVideoProcessorOutputView(
                &target,
                &self.enumerator,
                &D3D11_VIDEO_PROCESSOR_OUTPUT_VIEW_DESC {
                    ViewDimension: D3D11_VPOV_DIMENSION_TEXTURE2D,
                    ..Default::default()
                },
                Some(&mut output),
            )?;

            let mut stream = D3D11_VIDEO_PROCESSOR_STREAM {
                Enable: true.into(),
                pInputSurface: ManuallyDrop::new(input),
                ..Default::default()
            };
            let result = self.context.VideoProcessorBlt(
                &self.processor,
                output.as_ref().expect("created above"),
                0,
                std::slice::from_ref(&stream),
            );
            // The struct does not release its view by itself.
            ManuallyDrop::drop(&mut stream.pInputSurface);
            result?;
            self.swap_chain.Present(1, DXGI_PRESENT(0)).ok()?;
        }
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn same_shape_uses_everything() {
        assert_eq!(fill_source((3840, 2160), (1920, 1080)), (0, 0, 3840, 2160));
    }

    #[test]
    fn wide_video_loses_its_sides() {
        assert_eq!(fill_source((4000, 1000), (1000, 1000)), (1500, 0, 2500, 1000));
    }

    #[test]
    fn tall_video_loses_top_and_bottom() {
        assert_eq!(fill_source((1000, 4000), (1000, 1000)), (0, 1500, 1000, 2500));
    }
}
