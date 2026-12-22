//! Paints a scene's triangles with Metal into the layers of the wallpaper
//! windows. The clock or calendar is written with AppKit into a texture, and
//! only when it changes.

use std::ptr::NonNull;

use engine::scene::art::Op;
use engine::scene::mesh::Mesh;
use engine::scene::show::Front;
use objc2::rc::Retained;
use objc2::runtime::ProtocolObject;
use objc2_core_foundation::CGSize;
use objc2_core_graphics::{CGColorSpace, kCGColorSpaceSRGB};
use objc2_foundation::{NSString, ns_string};
use objc2_metal::*;
use objc2_quartz_core::{CAMetalDrawable, CAMetalLayer, kCAGravityResizeAspectFill};

use super::text;

type Object<T> = Retained<ProtocolObject<T>>;

const FORMAT: MTLPixelFormat = MTLPixelFormat::BGRA8Unorm;

pub struct Painter {
    device: Object<dyn MTLDevice>,
    queue: Object<dyn MTLCommandQueue>,
    pipeline: Object<dyn MTLRenderPipelineState>,
    mesh: Mesh,
    front: Option<(Front, Object<dyn MTLTexture>)>,
}

fn missing(what: &str) -> String {
    format!("The graphics card could not {what}")
}

impl Painter {
    pub fn new() -> Result<Painter, String> {
        let device = MTLCreateSystemDefaultDevice().ok_or_else(|| missing("be used"))?;
        let queue = device
            .newCommandQueue()
            .ok_or_else(|| missing("take work"))?;
        let source = NSString::from_str(include_str!("scene.metal"));
        let library = device
            .newLibraryWithSource_options_error(&source, None)
            .map_err(|e| e.localizedDescription().to_string())?;
        let description = MTLRenderPipelineDescriptor::new();
        description.setVertexFunction(library.newFunctionWithName(ns_string!("corner")).as_deref());
        description
            .setFragmentFunction(library.newFunctionWithName(ns_string!("pixel")).as_deref());
        // SAFETY: a pipeline has eight places for colours; this is the first.
        let colour = unsafe { description.colorAttachments().objectAtIndexedSubscript(0) };
        colour.setPixelFormat(FORMAT);
        colour.setBlendingEnabled(true);
        colour.setSourceRGBBlendFactor(MTLBlendFactor::One);
        colour.setSourceAlphaBlendFactor(MTLBlendFactor::One);
        colour.setDestinationRGBBlendFactor(MTLBlendFactor::OneMinusSourceAlpha);
        colour.setDestinationAlphaBlendFactor(MTLBlendFactor::OneMinusSourceAlpha);
        let pipeline = device
            .newRenderPipelineStateWithDescriptor_error(&description)
            .map_err(|e| e.localizedDescription().to_string())?;
        Ok(Painter {
            device,
            queue,
            pipeline,
            mesh: Mesh::default(),
            front: None,
        })
    }

    /// A layer to draw pictures of `size` pixels into.
    pub fn layer(&self, size: (u32, u32)) -> Retained<CAMetalLayer> {
        let layer = CAMetalLayer::new();
        layer.setDevice(Some(&self.device));
        layer.setPixelFormat(FORMAT);
        layer.setFramebufferOnly(true);
        layer.setOpaque(true);
        layer.setDrawableSize(CGSize {
            width: f64::from(size.0),
            height: f64::from(size.1),
        });
        // Two pictures are enough for a calm scene, and a third would take
        // more memory.
        layer.setMaximumDrawableCount(2);
        // SAFETY: names that the systems define for as long as they are loaded.
        let (colours, gravity) = unsafe { (kCGColorSpaceSRGB, kCAGravityResizeAspectFill) };
        layer.setColorspace(CGColorSpace::with_name(Some(colours)).as_deref());
        layer.setContentsGravity(gravity);
        layer
    }

    /// Draws the picture into every layer.
    pub fn draw(
        &mut self,
        layers: &[Retained<CAMetalLayer>],
        size: (u32, u32),
        back: &[Op],
        front: &Front,
    ) -> Result<(), String> {
        self.write_front(front)?;
        self.mesh.build(size, back);
        if self.front.is_some() {
            self.mesh.add_picture(front.area);
        }
        if self.mesh.indices.is_empty() {
            return Ok(());
        }
        let vertices = self.buffer(&self.mesh.vertices)?;
        let indices = self.buffer(&self.mesh.indices)?;
        let per_pixel = [2.0 / size.0.max(1) as f32, 2.0 / size.1.max(1) as f32];
        let commands = self
            .queue
            .commandBuffer()
            .ok_or_else(|| missing("take work"))?;
        for layer in layers {
            // None while the window is not on a screen: nothing to draw then.
            let Some(drawable) = layer.nextDrawable() else {
                continue;
            };
            let pass = MTLRenderPassDescriptor::new();
            // SAFETY: a pass has eight places for colours; this is the first.
            let colour = unsafe { pass.colorAttachments().objectAtIndexedSubscript(0) };
            colour.setTexture(Some(&drawable.texture()));
            colour.setLoadAction(MTLLoadAction::Clear);
            colour.setStoreAction(MTLStoreAction::Store);
            let encoder = commands
                .renderCommandEncoderWithDescriptor(&pass)
                .ok_or_else(|| missing("draw"))?;
            encoder.setRenderPipelineState(&self.pipeline);
            // SAFETY: the buffers and the two numbers are what the shader
            // reads at these places, and every index is within the corners.
            unsafe {
                encoder.setVertexBuffer_offset_atIndex(Some(&vertices), 0, 0);
                encoder.setVertexBytes_length_atIndex(
                    NonNull::from(&per_pixel).cast(),
                    size_of_val(&per_pixel),
                    1,
                );
                let picture = self.front.as_ref().map(|(_, texture)| &**texture);
                encoder.setFragmentTexture_atIndex(picture, 0);
                encoder.drawIndexedPrimitives_indexCount_indexType_indexBuffer_indexBufferOffset(
                    MTLPrimitiveType::Triangle,
                    self.mesh.indices.len(),
                    MTLIndexType::UInt32,
                    &indices,
                    0,
                );
            }
            encoder.endEncoding();
            commands.presentDrawable(ProtocolObject::from_ref(&*drawable));
        }
        commands.commit();
        Ok(())
    }

    /// Plain numbers the card may read. The card keeps it until it is done.
    fn buffer<T: Copy>(&self, values: &[T]) -> Result<Object<dyn MTLBuffer>, String> {
        let bytes = NonNull::from(values).cast();
        // SAFETY: `values` is not empty and is copied before this returns.
        unsafe {
            self.device.newBufferWithBytes_length_options(
                bytes,
                size_of_val(values),
                MTLResourceOptions::StorageModeShared,
            )
        }
        .ok_or_else(|| missing("find memory for the scene"))
    }

    /// Writes the clock or calendar again, if it changed. A new texture each
    /// time: the card may still be reading the old one.
    fn write_front(&mut self, front: &Front) -> Result<(), String> {
        if front.ops.is_empty() {
            self.front = None;
            return Ok(());
        }
        if self.front.as_ref().is_some_and(|(old, _)| old == front) {
            return Ok(());
        }
        let a = front.area;
        let width = (a.right - a.left).max(1) as usize;
        let height = (a.bottom - a.top).max(1) as usize;
        let mut pixels = text::write((width, height), (a.left, a.top), &front.ops)
            .ok_or_else(|| "The clock or calendar could not be written".to_string())?;
        // SAFETY: both sides are at least one pixel.
        let description = unsafe {
            MTLTextureDescriptor::texture2DDescriptorWithPixelFormat_width_height_mipmapped(
                FORMAT, width, height, false,
            )
        };
        let texture = self
            .device
            .newTextureWithDescriptor(&description)
            .ok_or_else(|| missing("find memory for the clock"))?;
        let whole = MTLRegion {
            origin: MTLOrigin { x: 0, y: 0, z: 0 },
            size: MTLSize {
                width,
                height,
                depth: 1,
            },
        };
        // SAFETY: `pixels` has `height` rows of `width` pixels of four bytes.
        unsafe {
            texture.replaceRegion_mipmapLevel_withBytes_bytesPerRow(
                whole,
                0,
                NonNull::from(pixels.as_mut_slice()).cast(),
                width * 4,
            );
        }
        self.front = Some((front.clone(), texture));
        Ok(())
    }
}
