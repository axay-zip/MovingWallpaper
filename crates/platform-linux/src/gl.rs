//! OpenGL ES for the scenes: one context for all of them, and a window on
//! each display that shows one.

use std::ffi::c_void;
use std::rc::Rc;

use engine::scene::mesh::Vertex;
use glow::HasContext;
use khronos_egl as egl;
use wayland_client::protocol::wl_surface::WlSurface;
use wayland_client::{Connection, Proxy};
use wayland_egl::WlEglSurface;

type Egl = egl::Instance<egl::Static>;

#[link(name = "EGL")]
unsafe extern "C" {}

fn missing(why: impl std::fmt::Display) -> String {
    tracing::warn!("OpenGL: {why}");
    "The graphics card could not be used".into()
}

/// The context and the one program that draws every scene.
pub(crate) struct Gl {
    egl: Egl,
    display: egl::Display,
    config: egl::Config,
    context: egl::Context,
    gl: glow::Context,
    program: glow::Program,
    per_pixel: Option<glow::UniformLocation>,
    /// OpenGL uses it until the end.
    _connection: Option<Connection>,
}

/// For pictures in memory. The usual display is only the second choice: which
/// one that is depends on the desktop, and it can fail where X11 is missing.
fn without_desktop(egl: &Egl) -> Option<egl::Display> {
    const SURFACELESS: u32 = 0x31DD;
    type Get = extern "system" fn(u32, *mut c_void, *const i32) -> *mut c_void;
    let named = egl.get_proc_address("eglGetPlatformDisplayEXT").map(|f| {
        // SAFETY: this is the function's type in EGL_EXT_platform_base.
        let get = unsafe { std::mem::transmute::<extern "system" fn(), Get>(f) };
        get(SURFACELESS, egl::DEFAULT_DISPLAY, std::ptr::null())
    });
    let named = named.filter(|d| !d.is_null());
    // SAFETY: a display EGL has just given.
    let named = named.map(|d| unsafe { egl::Display::from_ptr(d) });
    // Asking twice does no harm; the other display must really work.
    named
        .filter(|d| egl.initialize(*d).is_ok())
        // SAFETY: no connection is handed over.
        .or_else(|| unsafe { egl.get_display(egl::DEFAULT_DISPLAY) })
}

impl Gl {
    /// For the windows of this connection, or for pictures in memory.
    pub fn new(connection: Option<&Connection>) -> Result<Gl, String> {
        let egl = Egl::new(egl::Static);
        let display = match connection {
            None => without_desktop(&egl),
            // SAFETY: a live connection.
            Some(c) => unsafe { egl.get_display(c.backend().display_ptr().cast()) },
        };
        let display = display.ok_or_else(|| missing("no display"))?;
        egl.initialize(display).map_err(missing)?;
        let made = Gl::finish(egl, display, connection);
        if made.is_err() {
            let _ = Egl::new(egl::Static).terminate(display);
        }
        made
    }

    fn finish(egl: Egl, display: egl::Display, c: Option<&Connection>) -> Result<Gl, String> {
        egl.bind_api(egl::OPENGL_ES_API).map_err(missing)?;
        let kind = if c.is_some() { egl::WINDOW_BIT } else { 0 };
        let want = [
            egl::RED_SIZE,
            8,
            egl::GREEN_SIZE,
            8,
            egl::BLUE_SIZE,
            8,
            egl::SURFACE_TYPE,
            kind,
            egl::RENDERABLE_TYPE,
            egl::OPENGL_ES3_BIT,
            egl::NONE,
        ];
        let config = egl
            .choose_first_config(display, &want)
            .map_err(missing)?
            .ok_or_else(|| missing("no fitting format"))?;
        let version = [egl::CONTEXT_CLIENT_VERSION, 3, egl::NONE];
        let context = egl
            .create_context(display, config, None, &version)
            .map_err(missing)?;
        egl.make_current(display, None, None, Some(context))
            .map_err(missing)?;
        // SAFETY: the context is current, and stays so while the program is
        // made; attributes and names are what the two shaders declare.
        let (gl, program, per_pixel) = unsafe {
            let gl = glow::Context::from_loader_function(|name| {
                egl.get_proc_address(name)
                    .map_or(std::ptr::null(), |f| f as *const c_void)
            });
            let program = compile(&gl)?;
            gl.use_program(Some(program));
            let per_pixel = gl.get_uniform_location(program, "per_pixel");
            gl.uniform_1_i32(gl.get_uniform_location(program, "front").as_ref(), 0);
            gl.enable(glow::BLEND);
            gl.blend_func(glow::ONE, glow::ONE_MINUS_SRC_ALPHA);
            gl.clear_color(0.0, 0.0, 0.0, 1.0);
            (gl, program, per_pixel)
        };
        Ok(Gl {
            egl,
            display,
            config,
            context,
            gl,
            program,
            per_pixel,
            _connection: c.cloned(),
        })
    }

    /// Makes calls to OpenGL possible, without a window.
    pub fn current(&self) -> Result<&glow::Context, String> {
        self.egl
            .make_current(self.display, None, None, Some(self.context))
            .map_err(missing)?;
        Ok(&self.gl)
    }

    /// The functions, for when the context is current already.
    pub fn functions(&self) -> &glow::Context {
        &self.gl
    }

    /// Starts a picture of this size. From the top down, its rows can be read
    /// in the usual order.
    pub fn begin(&self, size: (u32, u32), top_down: bool) {
        let y = 2.0 / size.1.max(1) as f32;
        // SAFETY: the context is current; the program is the one in use.
        unsafe {
            self.gl.use_program(Some(self.program));
            self.gl.viewport(0, 0, size.0 as i32, size.1 as i32);
            let y = if top_down { -y } else { y };
            let x = 2.0 / size.0.max(1) as f32;
            self.gl.uniform_2_f32(self.per_pixel.as_ref(), x, y);
            self.gl.clear(glow::COLOR_BUFFER_BIT);
        }
    }

    /// Says where in the current buffer the parts of a corner are.
    pub fn describe_corners(&self) {
        let step = size_of::<Vertex>() as i32;
        let floats = |place: u32, offset: usize| {
            // SAFETY: the context is current with a buffer of `Vertex`.
            unsafe {
                self.gl.enable_vertex_attrib_array(place);
                let kind = glow::FLOAT;
                self.gl
                    .vertex_attrib_pointer_f32(place, 2, kind, false, step, offset as i32);
            }
        };
        floats(0, std::mem::offset_of!(Vertex, at));
        floats(1, std::mem::offset_of!(Vertex, local));
        floats(2, std::mem::offset_of!(Vertex, reach));
        // `shape` follows `extra`.
        floats(3, std::mem::offset_of!(Vertex, extra));
        let offset = std::mem::offset_of!(Vertex, colour) as i32;
        // SAFETY: as above.
        unsafe {
            self.gl.enable_vertex_attrib_array(4);
            let kind = glow::UNSIGNED_SHORT;
            self.gl
                .vertex_attrib_pointer_f32(4, 4, kind, true, step, offset);
        }
    }
}

impl Drop for Gl {
    fn drop(&mut self) {
        // Everything made in the context goes with it.
        let _ = self.egl.make_current(self.display, None, None, None);
        let _ = self.egl.destroy_context(self.display, self.context);
        let _ = self.egl.terminate(self.display);
    }
}

/// # Safety
/// A context must be current.
unsafe fn compile(gl: &glow::Context) -> Result<glow::Program, String> {
    // SAFETY: what the caller promises.
    unsafe {
        let program = gl.create_program().map_err(missing)?;
        for (kind, text) in [
            (glow::VERTEX_SHADER, include_str!("scene/corner.glsl")),
            (glow::FRAGMENT_SHADER, include_str!("scene/pixel.glsl")),
        ] {
            let shader = gl.create_shader(kind).map_err(missing)?;
            gl.shader_source(shader, text);
            gl.compile_shader(shader);
            if !gl.get_shader_compile_status(shader) {
                return Err(missing(gl.get_shader_info_log(shader)));
            }
            gl.attach_shader(program, shader);
            gl.delete_shader(shader);
        }
        gl.link_program(program);
        if !gl.get_program_link_status(program) {
            return Err(missing(gl.get_program_info_log(program)));
        }
        Ok(program)
    }
}

/// Where OpenGL draws for one surface of the desktop. Must go before the
/// surface does.
pub(crate) struct Window {
    gl: Rc<Gl>,
    surface: egl::Surface,
    _native: WlEglSurface,
    pub size: (u32, u32),
}

impl Window {
    pub fn new(gl: Rc<Gl>, on: &WlSurface, size: (u32, u32)) -> Result<Window, String> {
        let native = WlEglSurface::new(on.id(), size.0 as i32, size.1 as i32).map_err(missing)?;
        // SAFETY: the native window lives as long as the surface made for it.
        let surface = unsafe {
            gl.egl
                .create_window_surface(gl.display, gl.config, native.ptr() as _, None)
        }
        .map_err(missing)?;
        let window = Window {
            gl,
            surface,
            _native: native,
            size,
        };
        window.current()?;
        // Pictures come when they are due; waiting for the display would stop
        // everything else.
        let gl = &window.gl;
        gl.egl.swap_interval(gl.display, 0).map_err(missing)?;
        Ok(window)
    }

    fn current(&self) -> Result<(), String> {
        let (gl, on) = (&self.gl, Some(self.surface));
        gl.egl
            .make_current(gl.display, on, on, Some(gl.context))
            .map_err(missing)
    }

    /// Draws a picture and hands it to the desktop.
    pub fn draw(&self, paint: impl FnOnce()) -> Result<(), String> {
        self.current()?;
        paint();
        self.gl
            .egl
            .swap_buffers(self.gl.display, self.surface)
            .map_err(missing)
    }
}

impl Drop for Window {
    fn drop(&mut self) {
        let gl = &self.gl;
        let _ = gl.egl.make_current(gl.display, None, None, None);
        let _ = gl.egl.destroy_surface(gl.display, self.surface);
    }
}
