//! Paints what the engine's scenes are made of into a BGRA texture of the
//! graphics card: the moving picture as one list of triangles, and the clock
//! or calendar from a texture that is written only when it changes.

mod front;

use std::sync::OnceLock;

use engine::pause::Area;
use engine::scene::art::Op;
use engine::scene::mesh::{Mesh, Vertex};
use windows::Win32::Graphics::Direct3D::Fxc::{D3DCOMPILE_OPTIMIZATION_LEVEL3, D3DCompile};
use windows::Win32::Graphics::Direct3D::{D3D11_PRIMITIVE_TOPOLOGY_TRIANGLELIST, ID3DBlob};
use windows::Win32::Graphics::Direct3D11::*;
use windows::Win32::Graphics::Dxgi::Common::*;
use windows::core::{Interface, PCSTR, Result, s};

use front::Writer;

/// The clock or calendar on top. It changes at most once a second, so it is
/// kept as a picture of its own and not drawn again for every frame.
#[derive(Debug, Clone, PartialEq, Default)]
pub struct Front {
    /// Everything of it lies in here.
    pub area: Area,
    pub ops: Vec<Op>,
}

impl Front {
    /// `ops` drawn in `place`, with room for rims and shadows that reach a
    /// little further, but not past the picture `whole`.
    pub fn new(place: Area, whole: Area, ops: Vec<Op>) -> Front {
        let edge = (place.bottom - place.top) / 40 + 2;
        let area = Area {
            left: (place.left - edge).max(whole.left),
            top: (place.top - edge).max(whole.top),
            right: (place.right + edge).min(whole.right),
            bottom: (place.bottom + edge).min(whole.bottom),
        };
        Front { area, ops }
    }
}

/// The `shape` of the quad that shows the clock or calendar.
const FRONT: f32 = 4.0;
/// The buffers grow in steps of this many bytes.
const STEP: usize = 64 * 1024;

pub struct Painter {
    device: ID3D11Device,
    context: ID3D11DeviceContext,
    corners: ID3D11VertexShader,
    pixels: ID3D11PixelShader,
    layout: ID3D11InputLayout,
    blend: ID3D11BlendState,
    sides: ID3D11RasterizerState,
    size: ID3D11Buffer,
    vertices: Option<(ID3D11Buffer, usize)>,
    indices: Option<(ID3D11Buffer, usize)>,
    mesh: Mesh,
    /// Made when there is something to write; a pond needs none.
    writer: Option<Writer>,
    front: Option<(Front, ID3D11Texture2D, ID3D11ShaderResourceView)>,
}

fn compile(entry: PCSTR, model: PCSTR) -> Result<Vec<u8>> {
    let source = include_str!("draw/scene.hlsl");
    let (mut code, mut problems): (Option<ID3DBlob>, Option<ID3DBlob>) = (None, None);
    unsafe {
        D3DCompile(
            source.as_ptr().cast(),
            source.len(),
            None,
            None,
            None,
            entry,
            model,
            D3DCOMPILE_OPTIMIZATION_LEVEL3,
            0,
            &mut code,
            Some(&mut problems),
        )
    }?;
    let code = code.expect("a compiled shader");
    let bytes = unsafe {
        std::slice::from_raw_parts(code.GetBufferPointer().cast::<u8>(), code.GetBufferSize())
    };
    Ok(bytes.to_vec())
}

/// The compiled shaders, made once for all scenes.
fn shaders() -> Result<&'static (Vec<u8>, Vec<u8>)> {
    static MADE: OnceLock<(Vec<u8>, Vec<u8>)> = OnceLock::new();
    if let Some(made) = MADE.get() {
        return Ok(made);
    }
    let made = (
        compile(s!("corner"), s!("vs_4_0"))?,
        compile(s!("pixel"), s!("ps_4_0"))?,
    );
    Ok(MADE.get_or_init(|| made))
}

fn bytes<T: Copy>(values: &[T]) -> &[u8] {
    // Only called with plain numbers without gaps between them.
    unsafe { std::slice::from_raw_parts(values.as_ptr().cast(), std::mem::size_of_val(values)) }
}

fn buffer(device: &ID3D11Device, size: usize, kind: D3D11_BIND_FLAG) -> Result<ID3D11Buffer> {
    let desc = D3D11_BUFFER_DESC {
        ByteWidth: size as u32,
        Usage: D3D11_USAGE_DYNAMIC,
        BindFlags: kind.0 as u32,
        CPUAccessFlags: D3D11_CPU_ACCESS_WRITE.0 as u32,
        ..Default::default()
    };
    let mut made = None;
    unsafe { device.CreateBuffer(&desc, None, Some(&mut made)) }?;
    Ok(made.expect("a buffer"))
}

/// Other threads use the same card's context; nothing of theirs may come
/// between setting up a drawing and drawing it.
struct Alone(ID3D11Multithread);

impl Alone {
    fn new(context: &ID3D11DeviceContext) -> Result<Alone> {
        let lock: ID3D11Multithread = context.cast()?;
        unsafe { lock.Enter() };
        Ok(Alone(lock))
    }
}

impl Drop for Alone {
    fn drop(&mut self) {
        unsafe { self.0.Leave() };
    }
}

impl Painter {
    pub fn new(device: &ID3D11Device) -> Result<Painter> {
        let (corner_code, pixel_code) = shaders()?;
        let part = |name, format, offset| D3D11_INPUT_ELEMENT_DESC {
            SemanticName: name,
            Format: format,
            AlignedByteOffset: offset,
            InputSlotClass: D3D11_INPUT_PER_VERTEX_DATA,
            ..Default::default()
        };
        let parts = [
            part(s!("AT"), DXGI_FORMAT_R32G32_FLOAT, 0),
            part(s!("LOCAL"), DXGI_FORMAT_R32G32_FLOAT, 8),
            part(s!("REACH"), DXGI_FORMAT_R32G32_FLOAT, 16),
            part(s!("MORE"), DXGI_FORMAT_R32G32_FLOAT, 24),
            part(s!("COLOUR"), DXGI_FORMAT_R16G16B16A16_UNORM, 32),
        ];
        let mut mixing = D3D11_BLEND_DESC::default();
        mixing.RenderTarget[0] = D3D11_RENDER_TARGET_BLEND_DESC {
            BlendEnable: true.into(),
            SrcBlend: D3D11_BLEND_ONE,
            DestBlend: D3D11_BLEND_INV_SRC_ALPHA,
            BlendOp: D3D11_BLEND_OP_ADD,
            SrcBlendAlpha: D3D11_BLEND_ONE,
            DestBlendAlpha: D3D11_BLEND_INV_SRC_ALPHA,
            BlendOpAlpha: D3D11_BLEND_OP_ADD,
            RenderTargetWriteMask: D3D11_COLOR_WRITE_ENABLE_ALL.0 as u8,
        };
        let both_sides = D3D11_RASTERIZER_DESC {
            FillMode: D3D11_FILL_SOLID,
            CullMode: D3D11_CULL_NONE,
            DepthClipEnable: true.into(),
            ..Default::default()
        };
        let (mut corners, mut pixels, mut layout, mut blend, mut sides) =
            (None, None, None, None, None);
        unsafe {
            device.CreateVertexShader(corner_code, None, Some(&mut corners))?;
            device.CreatePixelShader(pixel_code, None, Some(&mut pixels))?;
            device.CreateInputLayout(&parts, corner_code, Some(&mut layout))?;
            device.CreateBlendState(&mixing, Some(&mut blend))?;
            device.CreateRasterizerState(&both_sides, Some(&mut sides))?;
        }
        Ok(Painter {
            context: unsafe { device.GetImmediateContext() }?,
            corners: corners.expect("a shader"),
            pixels: pixels.expect("a shader"),
            layout: layout.expect("a layout"),
            blend: blend.expect("a blend state"),
            sides: sides.expect("a rasterizer state"),
            size: buffer(device, 16, D3D11_BIND_CONSTANT_BUFFER)?,
            vertices: None,
            indices: None,
            mesh: Mesh::default(),
            writer: None,
            front: None,
            device: device.clone(),
        })
    }

    /// Draws into `target`, a BGRA texture that can be a render target.
    pub fn draw(&mut self, target: &ID3D11Texture2D, back: &[Op], front: &Front) -> Result<()> {
        self.write_front(front)?;
        let mut desc = D3D11_TEXTURE2D_DESC::default();
        unsafe { target.GetDesc(&mut desc) };
        let (width, height) = (desc.Width, desc.Height);
        self.mesh.build((width, height), back);
        if self.front.is_some() {
            self.add_front(front.area);
        }
        let vertices = fill(
            &self.device,
            &self.context,
            &mut self.vertices,
            bytes(&self.mesh.vertices),
            D3D11_BIND_VERTEX_BUFFER,
        )?;
        let indices = fill(
            &self.device,
            &self.context,
            &mut self.indices,
            bytes(&self.mesh.indices),
            D3D11_BIND_INDEX_BUFFER,
        )?;
        let per_pixel = [2.0 / width as f32, 2.0 / height as f32, 0.0, 0.0];
        write(&self.context, &self.size, bytes(&per_pixel))?;
        let mut view = None;
        unsafe {
            self.device
                .CreateRenderTargetView(target, None, Some(&mut view))
        }?;
        let picture = self.front.as_ref().map(|(_, _, picture)| picture.clone());
        let whole = D3D11_VIEWPORT {
            Width: width as f32,
            Height: height as f32,
            MaxDepth: 1.0,
            ..Default::default()
        };
        let _alone = Alone::new(&self.context)?;
        let c = &self.context;
        unsafe {
            c.OMSetRenderTargets(Some(&[view]), None);
            c.OMSetBlendState(&self.blend, None, u32::MAX);
            c.RSSetState(&self.sides);
            c.RSSetViewports(Some(&[whole]));
            c.IASetInputLayout(&self.layout);
            c.IASetPrimitiveTopology(D3D11_PRIMITIVE_TOPOLOGY_TRIANGLELIST);
            c.IASetVertexBuffers(
                0,
                1,
                Some(&Some(vertices)),
                Some(&(size_of::<Vertex>() as u32)),
                Some(&0),
            );
            c.IASetIndexBuffer(&indices, DXGI_FORMAT_R32_UINT, 0);
            c.VSSetShader(&self.corners, None);
            c.VSSetConstantBuffers(0, Some(&[Some(self.size.clone())]));
            c.PSSetShader(&self.pixels, None);
            c.PSSetShaderResources(0, Some(&[picture]));
            c.DrawIndexed(self.mesh.indices.len() as u32, 0, 0);
            // The picture is read next, and the front may be written again.
            c.OMSetRenderTargets(None, None);
            c.PSSetShaderResources(0, Some(&[None]));
        }
        Ok(())
    }

    /// Writes the clock or calendar again, if it changed.
    fn write_front(&mut self, front: &Front) -> Result<()> {
        if front.ops.is_empty() {
            self.front = None;
            self.writer = None;
            return Ok(());
        }
        if self.front.as_ref().is_some_and(|(old, ..)| old == front) {
            return Ok(());
        }
        let a = front.area;
        let kept = self.front.take().filter(|(old, ..)| old.area == a);
        let (texture, view) = match kept {
            Some((_, texture, view)) => (texture, view),
            None => self.front_texture(a)?,
        };
        let writer = match &mut self.writer {
            Some(writer) => writer,
            none => none.insert(Writer::new(&self.device)?),
        };
        writer.write(&texture, (a.left, a.top), &front.ops)?;
        self.front = Some((front.clone(), texture, view));
        Ok(())
    }

    fn front_texture(&self, a: Area) -> Result<(ID3D11Texture2D, ID3D11ShaderResourceView)> {
        let desc = D3D11_TEXTURE2D_DESC {
            Width: (a.right - a.left).max(1) as u32,
            Height: (a.bottom - a.top).max(1) as u32,
            MipLevels: 1,
            ArraySize: 1,
            Format: DXGI_FORMAT_B8G8R8A8_UNORM,
            SampleDesc: DXGI_SAMPLE_DESC {
                Count: 1,
                Quality: 0,
            },
            Usage: D3D11_USAGE_DEFAULT,
            BindFlags: (D3D11_BIND_RENDER_TARGET.0 | D3D11_BIND_SHADER_RESOURCE.0) as u32,
            ..Default::default()
        };
        let (mut texture, mut view) = (None, None);
        unsafe {
            self.device
                .CreateTexture2D(&desc, None, Some(&mut texture))?;
            let texture: ID3D11Texture2D = texture.expect("a texture");
            self.device
                .CreateShaderResourceView(&texture, None, Some(&mut view))?;
            Ok((texture, view.expect("a view")))
        }
    }

    fn add_front(&mut self, a: Area) {
        let base = self.mesh.vertices.len() as u32;
        let (w, h) = ((a.right - a.left) as f32, (a.bottom - a.top) as f32);
        for (x, y) in [(0.0, 0.0), (w, 0.0), (w, h), (0.0, h)] {
            self.mesh.vertices.push(Vertex {
                at: [a.left as f32 + x, a.top as f32 + y],
                local: [x, y],
                shape: FRONT,
                ..Vertex::default()
            });
        }
        self.mesh
            .indices
            .extend([0, 1, 2, 0, 2, 3].map(|i| base + i));
    }
}

fn write(context: &ID3D11DeviceContext, to: &ID3D11Buffer, from: &[u8]) -> Result<()> {
    let mut open = D3D11_MAPPED_SUBRESOURCE::default();
    unsafe {
        context.Map(to, 0, D3D11_MAP_WRITE_DISCARD, 0, Some(&mut open))?;
        std::ptr::copy_nonoverlapping(from.as_ptr(), open.pData.cast::<u8>(), from.len());
        context.Unmap(to, 0);
    }
    Ok(())
}

/// Puts `from` into the kept buffer, or into a larger one.
fn fill(
    device: &ID3D11Device,
    context: &ID3D11DeviceContext,
    kept: &mut Option<(ID3D11Buffer, usize)>,
    from: &[u8],
    kind: D3D11_BIND_FLAG,
) -> Result<ID3D11Buffer> {
    if kept.as_ref().is_none_or(|(_, room)| *room < from.len()) {
        let room = (from.len() / STEP + 1) * STEP;
        *kept = Some((buffer(device, room, kind)?, room));
    }
    let (buffer, _) = kept.as_ref().expect("just made");
    write(context, buffer, from)?;
    Ok(buffer.clone())
}

#[cfg(test)]
mod tests;
