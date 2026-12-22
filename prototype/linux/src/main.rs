//! Throwaway: plays one video on a `layer-shell` background surface, in three
//! ways, to compare their cost.
//!
//! `prototype <sink|gl|direct> <fill|fit|stretch> <video>`

use std::ffi::c_void;
use std::os::fd::{AsFd, AsRawFd, FromRawFd, OwnedFd};
use std::sync::{Arc, Mutex};

use glow::HasContext;
use gstreamer as gst;
use gstreamer::prelude::*;
use gstreamer_app as gst_app;
use gstreamer_video as gst_video;
use gstreamer_video::prelude::*;
use khronos_egl as egl;
use wayland_client::protocol::{
    wl_buffer, wl_compositor, wl_region, wl_registry, wl_shm, wl_shm_pool, wl_surface,
};
use wayland_client::{Connection, Dispatch, Proxy, QueueHandle, delegate_noop};
use wayland_protocols::wp::viewporter::client::{wp_viewport, wp_viewporter};
use wayland_protocols_wlr::layer_shell::v1::client::{zwlr_layer_shell_v1, zwlr_layer_surface_v1};

#[link(name = "EGL")]
unsafe extern "C" {}

#[link(name = "gstwayland-1.0")]
unsafe extern "C" {
    fn gst_wl_display_handle_context_new(display: *mut c_void) -> *mut gst::ffi::GstContext;
}

#[derive(Default)]
struct App {
    compositor: Option<wl_compositor::WlCompositor>,
    shm: Option<wl_shm::WlShm>,
    viewporter: Option<wp_viewporter::WpViewporter>,
    layers: Option<zwlr_layer_shell_v1::ZwlrLayerShellV1>,
    size: Option<(u32, u32)>,
    closed: bool,
}

impl Dispatch<wl_registry::WlRegistry, ()> for App {
    fn event(
        app: &mut Self,
        r: &wl_registry::WlRegistry,
        e: wl_registry::Event,
        _: &(),
        _: &Connection,
        q: &QueueHandle<Self>,
    ) {
        if let wl_registry::Event::Global {
            name,
            interface,
            version,
        } = e
        {
            match interface.as_str() {
                "wl_compositor" => app.compositor = Some(r.bind(name, version.min(4), q, ())),
                "wl_shm" => app.shm = Some(r.bind(name, 1, q, ())),
                "wp_viewporter" => app.viewporter = Some(r.bind(name, 1, q, ())),
                "zwlr_layer_shell_v1" => app.layers = Some(r.bind(name, version.min(4), q, ())),
                _ => {}
            }
        }
    }
}

impl Dispatch<zwlr_layer_surface_v1::ZwlrLayerSurfaceV1, ()> for App {
    fn event(
        app: &mut Self,
        s: &zwlr_layer_surface_v1::ZwlrLayerSurfaceV1,
        e: zwlr_layer_surface_v1::Event,
        _: &(),
        _: &Connection,
        _: &QueueHandle<Self>,
    ) {
        match e {
            zwlr_layer_surface_v1::Event::Configure {
                serial,
                width,
                height,
            } => {
                s.ack_configure(serial);
                app.size = Some((width, height));
            }
            zwlr_layer_surface_v1::Event::Closed => app.closed = true,
            _ => {}
        }
    }
}

/// A buffer's data is whether the compositor still reads it.
type Busy = Arc<Mutex<bool>>;
impl Dispatch<wl_buffer::WlBuffer, Busy> for App {
    fn event(
        _: &mut Self,
        _: &wl_buffer::WlBuffer,
        e: wl_buffer::Event,
        busy: &Busy,
        _: &Connection,
        _: &QueueHandle<Self>,
    ) {
        if let wl_buffer::Event::Release = e {
            *busy.lock().unwrap() = false;
        }
    }
}

delegate_noop!(App: ignore wl_compositor::WlCompositor);
delegate_noop!(App: ignore wl_surface::WlSurface);
delegate_noop!(App: ignore wl_region::WlRegion);
delegate_noop!(App: ignore wl_shm::WlShm);
delegate_noop!(App: ignore wl_shm_pool::WlShmPool);
delegate_noop!(App: ignore wp_viewporter::WpViewporter);
delegate_noop!(App: ignore wp_viewport::WpViewport);
delegate_noop!(App: ignore zwlr_layer_shell_v1::ZwlrLayerShellV1);

/// The part of the video that is shown and the part of the screen it covers,
/// each as x, y, width, height.
fn place(fit: &str, video: (f64, f64), screen: (f64, f64)) -> ([f64; 4], [f64; 4]) {
    let (vw, vh) = video;
    let (sw, sh) = screen;
    match fit {
        "fill" => {
            let s = (sw / vw).max(sh / vh);
            let (w, h) = (sw / s, sh / s);
            ([(vw - w) / 2.0, (vh - h) / 2.0, w, h], [0.0, 0.0, sw, sh])
        }
        "fit" => {
            let s = (sw / vw).min(sh / vh);
            let (w, h) = ((vw * s).round(), (vh * s).round());
            (
                [0.0, 0.0, vw, vh],
                [((sw - w) / 2.0).round(), ((sh - h) / 2.0).round(), w, h],
            )
        }
        _ => ([0.0, 0.0, vw, vh], [0.0, 0.0, sw, sh]),
    }
}

/// Shows frames in shared memory; the compositor scales and crops them.
struct Direct {
    map: *mut u8,
    frame: usize,
    convert: Option<gst_video::VideoConverter>,
    buffers: Vec<(wl_buffer::WlBuffer, Busy)>,
    skipped: u64,
}

impl Direct {
    fn new(shm: &wl_shm::WlShm, q: &QueueHandle<App>, w: i32, h: i32) -> Direct {
        const COUNT: usize = 3;
        let frame = (w * 4 * h) as usize;
        // SAFETY: a new anonymous file of the mapped size, kept to the end.
        let (fd, map) = unsafe {
            let fd = libc::memfd_create(c"frames".as_ptr(), libc::MFD_CLOEXEC);
            assert!(fd >= 0 && libc::ftruncate(fd, (frame * COUNT) as i64) == 0);
            let map = libc::mmap(
                std::ptr::null_mut(),
                frame * COUNT,
                libc::PROT_READ | libc::PROT_WRITE,
                libc::MAP_SHARED,
                fd,
                0,
            );
            assert!(map != libc::MAP_FAILED);
            (OwnedFd::from_raw_fd(fd), map.cast::<u8>())
        };
        let pool = shm.create_pool(fd.as_fd(), (frame * COUNT) as i32, q, ());
        let buffers = (0..COUNT)
            .map(|i| {
                let busy = Busy::default();
                let at = (i * frame) as i32;
                let f = wl_shm::Format::Xrgb8888;
                (
                    pool.create_buffer(at, w, h, w * 4, f, q, busy.clone()),
                    busy,
                )
            })
            .collect();
        Direct {
            map,
            frame,
            convert: None,
            buffers,
            skipped: 0,
        }
    }

    fn show(
        &mut self,
        surface: &wl_surface::WlSurface,
        f: &gst_video::VideoFrameRef<&gst::BufferRef>,
    ) {
        let Some(i) = self.buffers.iter().position(|(_, b)| !*b.lock().unwrap()) else {
            self.skipped += 1;
            return;
        };
        // SAFETY: buffer `i` lies inside the map, the compositor is done with it,
        // and the map stays to the end of the program.
        let to: &'static mut [u8] =
            unsafe { std::slice::from_raw_parts_mut(self.map.add(i * self.frame), self.frame) };
        let info =
            gst_video::VideoInfo::builder(gst_video::VideoFormat::Bgrx, f.width(), f.height())
                .fps(f.info().fps())
                .build()
                .unwrap();
        let mut to =
            gst_video::VideoFrame::from_buffer_writable(gst::Buffer::from_mut_slice(to), &info)
                .unwrap();
        self.convert
            .get_or_insert_with(|| gst_video::VideoConverter::new(f.info(), &info, None).unwrap())
            .frame_ref(f, &mut to.as_mut_video_frame_ref());
        *self.buffers[i].1.lock().unwrap() = true;
        surface.attach(Some(&self.buffers[i].0), 0, 0);
        surface.damage_buffer(0, 0, i32::MAX, i32::MAX);
        surface.commit();
    }
}

/// Draws NV12 frames with OpenGL ES.
struct Gl {
    egl: egl::Instance<egl::Static>,
    display: egl::Display,
    surface: egl::Surface,
    _window: wayland_egl::WlEglSurface,
    gl: glow::Context,
    textures: [glow::Texture; 2],
    program: glow::Program,
    screen: (u32, u32),
}

const VERTEX: &str = "#version 300 es
uniform vec4 crop; out vec2 uv;
void main(){ vec2 p=vec2(gl_VertexID&1,gl_VertexID>>1);
uv=crop.xy+p*crop.zw; gl_Position=vec4(p.x*2.0-1.0,1.0-p.y*2.0,0,1); }";
const PIXEL: &str = "#version 300 es
precision mediump float; uniform sampler2D luma; uniform sampler2D chroma; in vec2 uv; out vec4 c;
void main(){ float y=1.1644*(texture(luma,uv).r-0.0627); vec2 k=texture(chroma,uv).rg-0.502;
c=vec4(y+1.7927*k.y, y-0.2132*k.x-0.5329*k.y, y+2.1124*k.x, 1.0); }";

impl Gl {
    fn new(conn: &Connection, surface: &wl_surface::WlSurface, screen: (u32, u32)) -> Gl {
        let egl = egl::Instance::new(egl::Static);
        // SAFETY: the connection outlives everything made from it here.
        let display = unsafe { egl.get_display(conn.backend().display_ptr().cast()) }.unwrap();
        egl.initialize(display).unwrap();
        egl.bind_api(egl::OPENGL_ES_API).unwrap();
        let want = [
            egl::RED_SIZE,
            8,
            egl::GREEN_SIZE,
            8,
            egl::BLUE_SIZE,
            8,
            egl::RENDERABLE_TYPE,
            egl::OPENGL_ES3_BIT,
            egl::NONE,
        ];
        let config = egl.choose_first_config(display, &want).unwrap().unwrap();
        let context = egl
            .create_context(
                display,
                config,
                None,
                &[egl::CONTEXT_CLIENT_VERSION, 3, egl::NONE],
            )
            .unwrap();
        let window =
            wayland_egl::WlEglSurface::new(surface.id(), screen.0 as i32, screen.1 as i32).unwrap();
        // SAFETY: the window is kept beside the surface made from it.
        let target =
            unsafe { egl.create_window_surface(display, config, window.ptr() as _, None) }.unwrap();
        egl.make_current(display, Some(target), Some(target), Some(context))
            .unwrap();
        egl.swap_interval(display, 0).unwrap();
        // SAFETY: the context is current on this thread, the only one drawing.
        unsafe {
            let gl = glow::Context::from_loader_function(|n| {
                egl.get_proc_address(n)
                    .map_or(std::ptr::null(), |f| f as *const c_void)
            });
            println!("renderer: {}", gl.get_parameter_string(glow::RENDERER));
            let program = gl.create_program().unwrap();
            for (kind, text) in [
                (glow::VERTEX_SHADER, VERTEX),
                (glow::FRAGMENT_SHADER, PIXEL),
            ] {
                let s = gl.create_shader(kind).unwrap();
                gl.shader_source(s, text);
                gl.compile_shader(s);
                assert!(
                    gl.get_shader_compile_status(s),
                    "{}",
                    gl.get_shader_info_log(s)
                );
                gl.attach_shader(program, s);
            }
            gl.link_program(program);
            gl.use_program(Some(program));
            gl.bind_vertex_array(Some(gl.create_vertex_array().unwrap()));
            let textures = [gl.create_texture().unwrap(), gl.create_texture().unwrap()];
            for (i, t) in textures.iter().enumerate() {
                gl.active_texture(glow::TEXTURE0 + i as u32);
                gl.bind_texture(glow::TEXTURE_2D, Some(*t));
                for (k, v) in [
                    (glow::TEXTURE_MIN_FILTER, glow::LINEAR),
                    (glow::TEXTURE_MAG_FILTER, glow::LINEAR),
                    (glow::TEXTURE_WRAP_S, glow::CLAMP_TO_EDGE),
                    (glow::TEXTURE_WRAP_T, glow::CLAMP_TO_EDGE),
                ] {
                    gl.tex_parameter_i32(glow::TEXTURE_2D, k, v as i32);
                }
            }
            gl.uniform_1_i32(gl.get_uniform_location(program, "luma").as_ref(), 0);
            gl.uniform_1_i32(gl.get_uniform_location(program, "chroma").as_ref(), 1);
            Gl {
                egl,
                display,
                surface: target,
                _window: window,
                gl,
                textures,
                program,
                screen,
            }
        }
    }

    fn show(&mut self, fit: &str, f: &gst_video::VideoFrameRef<&gst::BufferRef>) {
        let (w, h) = (f.width() as i32, f.height() as i32);
        let (c, s) = place(
            fit,
            (w as f64, h as f64),
            (self.screen.0 as f64, self.screen.1 as f64),
        );
        let gl = &self.gl;
        // SAFETY: as in `new`; the planes are as large as the strides say.
        unsafe {
            for (i, (inner, kind, tw, th, bytes)) in [
                (glow::R8, glow::RED, w, h, 1),
                (glow::RG8, glow::RG, w / 2, h / 2, 2),
            ]
            .into_iter()
            .enumerate()
            {
                gl.active_texture(glow::TEXTURE0 + i as u32);
                gl.bind_texture(glow::TEXTURE_2D, Some(self.textures[i]));
                gl.pixel_store_i32(glow::UNPACK_ROW_LENGTH, f.plane_stride()[i] / bytes);
                let data = glow::PixelUnpackData::Slice(Some(f.plane_data(i as u32).unwrap()));
                gl.tex_image_2d(
                    glow::TEXTURE_2D,
                    0,
                    inner as i32,
                    tw,
                    th,
                    0,
                    kind,
                    glow::UNSIGNED_BYTE,
                    data,
                );
            }
            gl.clear(glow::COLOR_BUFFER_BIT);
            gl.viewport(s[0] as i32, s[1] as i32, s[2] as i32, s[3] as i32);
            gl.uniform_4_f32(
                gl.get_uniform_location(self.program, "crop").as_ref(),
                (c[0] / w as f64) as f32,
                (c[1] / h as f64) as f32,
                (c[2] / w as f64) as f32,
                (c[3] / h as f64) as f32,
            );
            gl.draw_arrays(glow::TRIANGLE_STRIP, 0, 4);
        }
        self.egl.swap_buffers(self.display, self.surface).unwrap();
    }
}

fn main() {
    let args: Vec<String> = std::env::args().skip(1).collect();
    let [mode, fit, video] = &args[..] else {
        panic!("sink|gl|direct fill|fit|stretch video")
    };

    let conn = Connection::connect_to_env().unwrap();
    let mut queue = conn.new_event_queue::<App>();
    let q = queue.handle();
    conn.display().get_registry(&q, ());
    let mut app = App::default();
    queue.roundtrip(&mut app).unwrap();

    let compositor = app.compositor.clone().unwrap();
    let surface = compositor.create_surface(&q, ());
    let layers = app.layers.clone().expect("no layer-shell");
    let layer = layers.get_layer_surface(
        &surface,
        None,
        if std::env::var("LAYER").as_deref() == Ok("background") {
            zwlr_layer_shell_v1::Layer::Background
        } else {
            // Above the background another program may show, below all windows.
            zwlr_layer_shell_v1::Layer::Bottom
        },
        "wallpaper".into(),
        &q,
        (),
    );
    layer.set_anchor(zwlr_layer_surface_v1::Anchor::all());
    layer.set_exclusive_zone(-1);
    // An empty region: the mouse goes through.
    surface.set_input_region(Some(&compositor.create_region(&q, ())));
    surface.commit();
    while app.size.is_none() {
        queue.blocking_dispatch(&mut app).unwrap();
    }
    let screen = app.size.unwrap();
    println!("screen: {screen:?}");

    gst::init().unwrap();
    let decoder = std::env::var("DECODER").unwrap_or("avdec_h264 max-threads=2".into());
    let head = format!("filesrc location=\"{video}\" ! qtdemux ! h264parse ! {decoder} !");
    let tail = match mode.as_str() {
        "sink" => "waylandsink name=out".to_string(),
        "gl" => "videoconvert ! video/x-raw,format=NV12 ! appsink name=out max-buffers=1 drop=true"
            .into(),
        _ => "video/x-raw ! appsink name=out max-buffers=1 drop=true".into(),
    };
    let pipeline = gst::parse::launch(&format!("{head} {tail}"))
        .unwrap()
        .downcast::<gst::Pipeline>()
        .unwrap();
    let out = pipeline.by_name("out").unwrap();

    // SAFETY: an eventfd of our own, closed at the end of the program.
    let wake =
        unsafe { OwnedFd::from_raw_fd(libc::eventfd(0, libc::EFD_NONBLOCK | libc::EFD_CLOEXEC)) };
    let ring = wake.as_raw_fd();
    let latest: Arc<Mutex<Option<gst::Sample>>> = Arc::default();
    let ping = move || {
        // SAFETY: eight bytes to an eventfd that lives as long as the program.
        unsafe { libc::write(ring, (&1u64 as *const u64).cast(), 8) };
    };
    if mode == "sink" {
        // SAFETY: the display outlives the pipeline; the context is ours to own.
        let context: gst::Context = unsafe {
            gst::glib::translate::from_glib_full(gst_wl_display_handle_context_new(
                conn.backend().display_ptr().cast(),
            ))
        };
        out.set_context(&context);
        let overlay = out.dynamic_cast_ref::<gst_video::VideoOverlay>().unwrap();
        // SAFETY: the surface outlives the pipeline.
        unsafe { overlay.set_window_handle(surface.id().as_ptr() as usize) };
        overlay
            .set_render_rectangle(0, 0, screen.0 as i32, screen.1 as i32)
            .unwrap();
    } else {
        let latest = latest.clone();
        out.downcast_ref::<gst_app::AppSink>()
            .unwrap()
            .set_callbacks(
                gst_app::AppSinkCallbacks::builder()
                    .new_sample(move |s| {
                        *latest.lock().unwrap() =
                            Some(s.pull_sample().map_err(|_| gst::FlowError::Eos)?);
                        ping();
                        Ok(gst::FlowSuccess::Ok)
                    })
                    .build(),
            );
    }

    let bus = pipeline.bus().unwrap();
    bus.set_sync_handler(move |_, _| {
        ping();
        gst::BusSyncReply::Pass
    });
    pipeline.set_state(gst::State::Paused).unwrap();
    pipeline.state(gst::ClockTime::from_seconds(10)).0.unwrap();
    let from = |flags| {
        pipeline.seek(
            1.0,
            flags,
            gst::SeekType::Set,
            gst::ClockTime::ZERO,
            gst::SeekType::None,
            gst::ClockTime::NONE,
        )
    };
    from(gst::SeekFlags::FLUSH | gst::SeekFlags::SEGMENT).unwrap();
    pipeline.set_state(gst::State::Playing).unwrap();

    let mut gl = (mode == "gl").then(|| Gl::new(&conn, &surface, screen));
    let mut direct: Option<Direct> = None;
    let (mut frames, mut loops, mut since) = (0u64, 0u32, std::time::Instant::now());
    while !app.closed {
        queue.dispatch_pending(&mut app).unwrap();
        conn.flush().unwrap();
        let Some(read) = conn.prepare_read() else {
            continue;
        };
        let mut fds = [
            libc::pollfd {
                fd: read.connection_fd().as_raw_fd(),
                events: libc::POLLIN,
                revents: 0,
            },
            libc::pollfd {
                fd: ring,
                events: libc::POLLIN,
                revents: 0,
            },
        ];
        // SAFETY: two valid entries; both files stay open.
        unsafe { libc::poll(fds.as_mut_ptr(), 2, -1) };
        if fds[0].revents != 0 {
            let _ = read.read();
        } else {
            drop(read);
        }
        let mut count = 0u64;
        // SAFETY: eight bytes into a local.
        unsafe { libc::read(ring, (&mut count as *mut u64).cast(), 8) };

        while let Some(m) = bus.pop() {
            match m.view() {
                gst::MessageView::SegmentDone(_) => {
                    loops += 1;
                    from(gst::SeekFlags::SEGMENT).unwrap();
                }
                gst::MessageView::Error(e) => panic!("{} {:?}", e.error(), e.debug()),
                _ => {}
            }
        }
        let sample = latest.lock().unwrap().take();
        if let Some(sample) = sample {
            let info = gst_video::VideoInfo::from_caps(sample.caps().unwrap()).unwrap();
            let f =
                gst_video::VideoFrameRef::from_buffer_ref_readable(sample.buffer().unwrap(), &info)
                    .unwrap();
            if let Some(gl) = &mut gl {
                gl.show(fit, &f);
            } else {
                let d = direct.get_or_insert_with(|| {
                    let port = app
                        .viewporter
                        .as_ref()
                        .unwrap()
                        .get_viewport(&surface, &q, ());
                    let size = (info.width() as f64, info.height() as f64);
                    let (c, s) = place(fit, size, (screen.0 as f64, screen.1 as f64));
                    port.set_source(c[0], c[1], c[2], c[3]);
                    port.set_destination(s[2] as i32, s[3] as i32);
                    Direct::new(
                        app.shm.as_ref().unwrap(),
                        &q,
                        info.width() as i32,
                        info.height() as i32,
                    )
                });
                d.show(&surface, &f);
            }
            frames += 1;
        }
        if since.elapsed().as_secs() >= 5 {
            let skipped = direct.as_ref().map_or(0, |d| d.skipped);
            println!(
                "{:.1} frames a second, {loops} loops, {skipped} skipped",
                frames as f64 / since.elapsed().as_secs_f64()
            );
            (frames, since) = (0, std::time::Instant::now());
        }
    }
}
