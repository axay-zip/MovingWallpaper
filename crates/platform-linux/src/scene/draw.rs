//! Paints a scene's triangles with OpenGL. The clock or calendar is written
//! into a texture, and only when it changes.

use std::rc::Rc;

use engine::scene::art::Op;
use engine::scene::mesh::{Mesh, Vertex};
use engine::scene::show::Front;
use glow::HasContext;

use super::text;
use crate::gl::Gl;

pub struct Painter {
    gl: Rc<Gl>,
    mesh: Mesh,
    /// The corners, the triangles, and how to read them.
    parts: (glow::Buffer, glow::Buffer, glow::VertexArray),
    front: Option<(Front, glow::Texture)>,
}

fn no_memory(why: String) -> String {
    tracing::warn!("OpenGL: {why}");
    "The graphics card has no memory left for the scene".into()
}

/// Numbers as the card reads them.
fn bytes<T: Copy>(values: &[T]) -> &[u8] {
    // SAFETY: only used for `Vertex` and `u32`, which have no gaps.
    unsafe { std::slice::from_raw_parts(values.as_ptr().cast(), size_of_val(values)) }
}

impl Painter {
    pub fn new(gl: Rc<Gl>) -> Result<Painter, String> {
        const { assert!(size_of::<Vertex>() == 40) };
        let c = gl.current()?;
        // SAFETY: the context is current.
        let parts = unsafe {
            let corners = c.create_buffer().map_err(no_memory)?;
            let triangles = c.create_buffer().map_err(no_memory)?;
            let how = c.create_vertex_array().map_err(no_memory)?;
            c.bind_vertex_array(Some(how));
            c.bind_buffer(glow::ARRAY_BUFFER, Some(corners));
            c.bind_buffer(glow::ELEMENT_ARRAY_BUFFER, Some(triangles));
            gl.describe_corners();
            (corners, triangles, how)
        };
        Ok(Painter {
            gl,
            mesh: Mesh::default(),
            parts,
            front: None,
        })
    }

    /// Gives the card the next picture.
    pub fn prepare(&mut self, size: (u32, u32), back: &[Op], front: &Front) -> Result<(), String> {
        self.write_front(front)?;
        self.mesh.build(size, back);
        if self.front.is_some() {
            self.mesh.add_picture(front.area);
        }
        let c = self.gl.current()?;
        // SAFETY: the context is current and the data is copied at once.
        unsafe {
            c.bind_vertex_array(Some(self.parts.2));
            c.bind_buffer(glow::ARRAY_BUFFER, Some(self.parts.0));
            let (corners, triangles) = (bytes(&self.mesh.vertices), bytes(&self.mesh.indices));
            c.buffer_data_u8_slice(glow::ARRAY_BUFFER, corners, glow::STREAM_DRAW);
            c.buffer_data_u8_slice(glow::ELEMENT_ARRAY_BUFFER, triangles, glow::STREAM_DRAW);
        }
        Ok(())
    }

    /// Draws what was prepared, into whatever OpenGL draws to now.
    pub fn paint(&self, c: &glow::Context, size: (u32, u32), top_down: bool) {
        self.gl.begin(size, top_down);
        // SAFETY: the context is current, and every index is within the corners.
        unsafe {
            c.active_texture(glow::TEXTURE0);
            c.bind_texture(glow::TEXTURE_2D, self.front.as_ref().map(|(_, t)| *t));
            c.bind_vertex_array(Some(self.parts.2));
            let count = self.mesh.indices.len() as i32;
            c.draw_elements(glow::TRIANGLES, count, glow::UNSIGNED_INT, 0);
        }
    }

    pub fn context(&self) -> &Gl {
        &self.gl
    }

    /// The picture as plain pixels, blue first, for a still or a tile.
    pub fn pixels(
        &mut self,
        size: (u32, u32),
        back: &[Op],
        front: &Front,
    ) -> Result<Vec<u8>, String> {
        self.prepare(size, back, front)?;
        self.read(size)
    }

    /// What was prepared last, as plain pixels, blue first.
    pub fn read(&self, size: (u32, u32)) -> Result<Vec<u8>, String> {
        let c = self.gl.current()?;
        let (w, h) = (size.0 as i32, size.1 as i32);
        let mut pixels = vec![0; size.0 as usize * size.1 as usize * 4];
        // SAFETY: the context is current, and `pixels` has `h` rows of `w`
        // pixels of four bytes.
        unsafe {
            let target = c.create_framebuffer().map_err(no_memory)?;
            let colour = c.create_renderbuffer().map_err(no_memory)?;
            c.bind_framebuffer(glow::FRAMEBUFFER, Some(target));
            c.bind_renderbuffer(glow::RENDERBUFFER, Some(colour));
            c.renderbuffer_storage(glow::RENDERBUFFER, glow::RGBA8, w, h);
            let place = glow::COLOR_ATTACHMENT0;
            c.framebuffer_renderbuffer(glow::FRAMEBUFFER, place, glow::RENDERBUFFER, Some(colour));
            let whole = c.check_framebuffer_status(glow::FRAMEBUFFER) == glow::FRAMEBUFFER_COMPLETE;
            if whole {
                self.paint(c, size, true);
                let to = glow::PixelPackData::Slice(Some(&mut pixels));
                c.read_pixels(0, 0, w, h, glow::RGBA, glow::UNSIGNED_BYTE, to);
            }
            c.bind_framebuffer(glow::FRAMEBUFFER, None);
            c.delete_framebuffer(target);
            c.delete_renderbuffer(colour);
            if !whole {
                return Err(no_memory(format!("no picture of {w} by {h}")));
            }
        }
        for pixel in pixels.as_chunks_mut::<4>().0 {
            pixel.swap(0, 2);
        }
        Ok(pixels)
    }

    /// Writes the clock or calendar again, if it changed.
    fn write_front(&mut self, front: &Front) -> Result<(), String> {
        if self.front.as_ref().is_some_and(|(old, _)| old == front) {
            return Ok(());
        }
        let c = self.gl.current()?;
        if let Some((_, old)) = self.front.take() {
            // SAFETY: the context is current.
            unsafe { c.delete_texture(old) };
        }
        if front.ops.is_empty() {
            return Ok(());
        }
        let a = front.area;
        let (w, h) = ((a.right - a.left).max(1), (a.bottom - a.top).max(1));
        let pixels = text::write((w, h), (a.left, a.top), &front.ops)?;
        // SAFETY: the context is current, and `pixels` has `h` rows of `w`
        // pixels of four bytes.
        let texture = unsafe {
            let texture = c.create_texture().map_err(no_memory)?;
            c.bind_texture(glow::TEXTURE_2D, Some(texture));
            for side in [glow::TEXTURE_MIN_FILTER, glow::TEXTURE_MAG_FILTER] {
                c.tex_parameter_i32(glow::TEXTURE_2D, side, glow::NEAREST as i32);
            }
            let data = glow::PixelUnpackData::Slice(Some(&pixels));
            let (inside, kind) = (glow::RGBA8 as i32, glow::UNSIGNED_BYTE);
            c.tex_image_2d(glow::TEXTURE_2D, 0, inside, w, h, 0, glow::RGBA, kind, data);
            texture
        };
        self.front = Some((front.clone(), texture));
        Ok(())
    }
}

impl Drop for Painter {
    fn drop(&mut self) {
        let Ok(c) = self.gl.current() else { return };
        // SAFETY: the context is current, and nothing uses these any more.
        unsafe {
            c.delete_buffer(self.parts.0);
            c.delete_buffer(self.parts.1);
            c.delete_vertex_array(self.parts.2);
            if let Some((_, texture)) = self.front.take() {
                c.delete_texture(texture);
            }
        }
    }
}
