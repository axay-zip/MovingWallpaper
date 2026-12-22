//! The connection to the desktop, its displays, and one wallpaper surface on
//! each.

use std::cell::Cell;
use std::collections::BTreeMap;
use std::fmt;
use std::fs::File;
use std::io::Write;
use std::os::fd::{AsFd, BorrowedFd};
use std::rc::{Rc, Weak};
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};
use std::time::{Duration, Instant};

use engine::pause::Area;
use engine::{Display, Fit};
use rustix::fs::{MemfdFlags, memfd_create};
use wayland_client::backend::WaylandError;
use wayland_client::protocol::{
    wl_buffer, wl_callback, wl_compositor, wl_output, wl_pointer, wl_region, wl_registry, wl_seat,
    wl_shm, wl_shm_pool, wl_subcompositor, wl_subsurface, wl_surface,
};
use wayland_client::{Connection, Dispatch, EventQueue, Proxy, QueueHandle, WEnum, delegate_noop};
use wayland_protocols::wp::cursor_shape::v1::client::{
    wp_cursor_shape_device_v1::{Shape, WpCursorShapeDeviceV1},
    wp_cursor_shape_manager_v1::WpCursorShapeManagerV1,
};
use wayland_protocols::wp::single_pixel_buffer::v1::client::wp_single_pixel_buffer_manager_v1::WpSinglePixelBufferManagerV1;
use wayland_protocols::wp::viewporter::client::{wp_viewport, wp_viewporter};
use wayland_protocols::xdg::xdg_output::zv1::client::{zxdg_output_manager_v1, zxdg_output_v1};
use wayland_protocols_wlr::layer_shell::v1::client::{
    zwlr_layer_shell_v1::{Layer, ZwlrLayerShellV1},
    zwlr_layer_surface_v1::{self, Anchor, ZwlrLayerSurfaceV1},
};

use crate::gl::{Gl, Window};
use crate::heads::{self, Head};
use crate::place::place;
use crate::windows::Space;

/// Why the wallpaper cannot be shown.
#[derive(Debug)]
pub enum Problem {
    /// No Wayland desktop is running.
    NoDesktop,
    /// The desktop lacks something the wallpaper needs, as GNOME does.
    Missing(&'static str),
    /// The desktop ended or broke off.
    Lost(String),
}

impl fmt::Display for Problem {
    fn fmt(&self, f: &mut fmt::Formatter) -> fmt::Result {
        match self {
            Problem::NoDesktop => write!(f, "No Wayland desktop is running."),
            Problem::Missing(what) => {
                write!(
                    f,
                    "This desktop is not supported: it does not offer {what}."
                )
            }
            Problem::Lost(why) => write!(f, "The connection to the desktop was lost: {why}"),
        }
    }
}

impl std::error::Error for Problem {}

fn lost(why: impl fmt::Display) -> Problem {
    Problem::Lost(why.to_string())
}

/// A desktop asks for the next picture right after it has shown one. When it
/// has not for this long, nobody sees the wallpaper: the screen is locked or
/// off, or on some desktops, windows cover it.
const UNSEEN: Duration = Duration::from_secs(1);

/// Whether the desktop may still be reading a buffer.
type Busy = Arc<AtomicBool>;

/// A buffer that is given back when nothing uses it any more.
pub struct Buffer {
    buffer: wl_buffer::WlBuffer,
    busy: Busy,
}

impl Buffer {
    pub fn is_busy(&self) -> bool {
        self.busy.load(Ordering::Acquire)
    }
}

impl Drop for Buffer {
    fn drop(&mut self) {
        self.buffer.destroy();
    }
}

/// A picture for a surface.
#[derive(Clone)]
pub struct Picture {
    pub buffer: Rc<Buffer>,
    /// In pixels.
    pub size: (u32, u32),
    pub fit: Fit,
    /// What the picture is spread over when it covers several displays, in
    /// the desktop's units like the displays' areas.
    pub span: Option<Area>,
}

/// Where the mouse is, in the desktop's units. Only known while it is over a
/// wallpaper that listens, see [`Wayland::listen`].
#[derive(Clone, Default)]
pub struct Mouse(Rc<Cell<Option<(i32, i32)>>>);

impl Mouse {
    pub fn get(&self) -> Option<(i32, i32)> {
        self.0.get()
    }
}

/// Memory that the desktop reads pictures from.
pub struct SharedMemory {
    file: File,
    pool: wl_shm_pool::WlShmPool,
}

impl SharedMemory {
    pub fn file(&self) -> &File {
        &self.file
    }
}

impl Drop for SharedMemory {
    fn drop(&mut self) {
        // What buffers use of it stays until they are gone too.
        self.pool.destroy();
    }
}

struct Output {
    output: wl_output::WlOutput,
    place: Option<zxdg_output_v1::ZxdgOutputV1>,
    head: Head,
    room: Option<Room>,
}

/// A surface that is never shown. The desktop tells it how much space the bars
/// leave.
struct Room {
    surface: wl_surface::WlSurface,
    layer: ZwlrLayerSurfaceV1,
    size: Option<(i32, i32)>,
}

impl Drop for Room {
    fn drop(&mut self) {
        self.layer.destroy();
        self.surface.destroy();
    }
}

/// Whether the desktop still shows what it is given.
#[derive(Default)]
struct Sight {
    /// For the black surface and the picture: asked, and no answer yet.
    waits: [bool; 2],
    /// Since when neither has been answered.
    since: Option<Instant>,
    last: Option<Instant>,
}

/// The wallpaper on one display: black, with the picture on top of it.
struct Panel {
    base: wl_surface::WlSurface,
    layer: ZwlrLayerSurfaceV1,
    base_port: wp_viewport::WpViewport,
    picture: wl_surface::WlSurface,
    sub: wl_subsurface::WlSubsurface,
    port: wp_viewport::WpViewport,
    /// Known once the desktop has answered; nothing is shown before.
    size: Option<(u32, u32)>,
    /// The desktop's newest request for a size, until it is answered.
    asked: Option<u32>,
    /// OpenGL has a new size here that the next picture brings.
    moved: bool,
    shown: Option<Picture>,
    /// Shown instead when OpenGL draws here.
    window: Option<Window>,
    listens: bool,
    sight: Sight,
    /// Where the picture is spread, from this display's own corner.
    span: Option<Area>,
}

impl Panel {
    /// Asks to be told when the next picture is on the screen. Once a second is
    /// enough, unless `now` asks for it.
    fn ask_sight(&mut self, q: &QueueHandle<State>, number: u32, now: bool) {
        let time = Instant::now();
        let recent = |last: Instant| time.duration_since(last) < UNSEEN;
        if self.sight.last.is_some_and(recent) && !now {
            return;
        }
        self.sight.last = Some(time);
        for (i, surface) in [&self.base, &self.picture].into_iter().enumerate() {
            if !self.sight.waits[i] {
                surface.frame(q, (number, i));
                self.sight.waits[i] = true;
            }
        }
        self.sight.since.get_or_insert(time);
    }

    /// Shows the whole panel again, after a new size or picture.
    fn lay_out(&self, black: &Buffer) {
        let Some(size) = self.size else { return };
        self.base_port.set_destination(size.0 as i32, size.1 as i32);
        self.base.attach(Some(&black.buffer), 0, 0);
        self.base.damage_buffer(0, 0, 1, 1);
        if self.moved {
            // Its first picture is still to come.
            self.base.commit();
            return;
        }
        let window = self.window.as_ref().map(|w| (Fit::Fill, w.size));
        let picture = self.shown.as_ref().map(|p| (p.fit, p.size));
        if let Some((fit, pixels)) = window.or(picture) {
            match place(fit, pixels, size, self.span) {
                Some(at) => {
                    let [x, y, w, h] = at.source;
                    self.port.set_source(x, y, w, h);
                    self.port.set_destination(at.size.0, at.size.1);
                    self.sub.set_position(at.corner.0, at.corner.1);
                    match &self.shown {
                        Some(p) if window.is_none() => self.attach(p),
                        _ => self.picture.commit(),
                    }
                }
                // Spread, and none of it lies here.
                None => self.blank(),
            }
        } else {
            self.blank();
        }
        // The position of the picture counts from this commit on.
        self.base.commit();
    }

    fn blank(&self) {
        self.picture.attach(None, 0, 0);
        self.picture.commit();
    }

    fn attach(&self, p: &Picture) {
        p.buffer.busy.store(true, Ordering::Release);
        self.picture.attach(Some(&p.buffer.buffer), 0, 0);
        let (width, height) = (p.size.0 as i32, p.size.1 as i32);
        self.picture.damage_buffer(0, 0, width, height);
        self.picture.commit();
    }
}

impl Drop for Panel {
    fn drop(&mut self) {
        self.window = None;
        self.port.destroy();
        self.sub.destroy();
        self.picture.destroy();
        self.base_port.destroy();
        self.layer.destroy();
        self.base.destroy();
    }
}

#[derive(Default)]
struct State {
    compositor: Option<wl_compositor::WlCompositor>,
    subcompositor: Option<wl_subcompositor::WlSubcompositor>,
    shm: Option<wl_shm::WlShm>,
    /// Not on every desktop.
    plain: Option<WpSinglePixelBufferManagerV1>,
    viewporter: Option<wp_viewporter::WpViewporter>,
    layers: Option<ZwlrLayerShellV1>,
    places: Option<zxdg_output_manager_v1::ZxdgOutputManagerV1>,
    black: Option<Rc<Buffer>>,
    /// By the number the desktop gives each while it is connected.
    outputs: BTreeMap<u32, Output>,
    panels: BTreeMap<u32, Panel>,
    displays_changed: bool,
    seat: Option<wl_seat::WlSeat>,
    pointer: Option<wl_pointer::WlPointer>,
    /// Without it, the mouse could keep a wrong look over the wallpaper.
    shapes: Option<WpCursorShapeManagerV1>,
    /// The display whose wallpaper the mouse is over.
    over: Option<u32>,
    mouse: Mouse,
}

impl State {
    fn heads(&self) -> Vec<Head> {
        self.outputs.values().map(|o| o.head.clone()).collect()
    }

    /// Lays out the panels whose size has changed. A display that is turned
    /// asks for several sizes in a row; only the last one counts.
    fn answer(&mut self) {
        let Some(black) = &self.black else { return };
        for panel in self.panels.values_mut() {
            if let Some(serial) = panel.asked.take() {
                panel.layer.ack_configure(serial);
                panel.lay_out(black);
            }
        }
    }

    /// The desktop's number of a display.
    fn number(&self, id: &str) -> Option<u32> {
        let heads = self.heads();
        let mut outputs = self.outputs.iter();
        let found = outputs.find(|(_, o)| heads::id(&o.head, &heads) == id);
        found.map(|(number, _)| *number)
    }
}

/// The connection. Everything on it happens on the thread that owns it.
pub struct Wayland {
    connection: Connection,
    queue: EventQueue<State>,
    state: State,
    /// Kept only while a scene uses it: it takes a lot of memory.
    gl: Weak<Gl>,
}

impl Wayland {
    pub fn connect() -> Result<Wayland, Problem> {
        let connection = Connection::connect_to_env().map_err(|_| Problem::NoDesktop)?;
        let mut queue = connection.new_event_queue::<State>();
        let handle = queue.handle();
        connection.display().get_registry(&handle, ());
        let mut state = State::default();
        queue.roundtrip(&mut state).map_err(lost)?;
        let needs = [
            (state.layers.is_some(), "layer-shell"),
            (state.compositor.is_some(), "wl_compositor"),
            (state.subcompositor.is_some(), "wl_subcompositor"),
            (state.viewporter.is_some(), "viewporter"),
            (state.places.is_some(), "xdg-output"),
            (state.shm.is_some(), "wl_shm"),
        ];
        if let Some((_, what)) = needs.iter().find(|(there, _)| !there) {
            return Err(Problem::Missing(what));
        }
        let mut wayland = Wayland {
            connection,
            queue,
            state,
            gl: Weak::new(),
        };
        wayland.state.black = Some(wayland.colour([0, 0, 0])?);
        // The displays answer to requests made while reading the first reply.
        wayland.settle()?;
        wayland.state.displays_changed = false;
        Ok(wayland)
    }

    /// Waits until the desktop has answered everything asked so far.
    pub fn settle(&mut self) -> Result<(), Problem> {
        self.queue.roundtrip(&mut self.state).map_err(lost)?;
        self.state.answer();
        self.flush()
    }

    /// Whether the desktop ended the connection because of a mistake here.
    pub fn is_thrown_out(&self) -> bool {
        self.connection.protocol_error().is_some()
    }

    /// Readable when [`Wayland::read`] has something to do.
    pub fn fd(&self) -> BorrowedFd<'_> {
        self.connection.as_fd()
    }

    /// Handles what the desktop has sent, without waiting, and sends what is
    /// due. To be the last call before waiting for [`Wayland::fd`]: drawing a
    /// scene can take in messages that are handled only here. True when the
    /// displays have changed.
    pub fn read(&mut self) -> Result<bool, Problem> {
        self.queue.dispatch_pending(&mut self.state).map_err(lost)?;
        if let Some(guard) = self.connection.prepare_read() {
            match guard.read() {
                Ok(_) => {}
                Err(WaylandError::Io(e)) if e.kind() == std::io::ErrorKind::WouldBlock => {}
                Err(e) => return Err(lost(e)),
            }
        }
        self.queue.dispatch_pending(&mut self.state).map_err(lost)?;
        self.state.answer();
        self.flush()?;
        Ok(std::mem::take(&mut self.state.displays_changed))
    }

    fn flush(&self) -> Result<(), Problem> {
        match self.connection.flush() {
            // The desktop is slow to read; the rest goes with the next call.
            Err(WaylandError::Io(e)) if e.kind() == std::io::ErrorKind::WouldBlock => Ok(()),
            other => other.map_err(lost),
        }
    }

    pub fn displays(&self) -> Vec<Display> {
        heads::displays(&self.state.heads())
    }

    /// A picture of one plain colour, one pixel in size.
    pub fn colour(&self, [r, g, b]: [u8; 3]) -> Result<Rc<Buffer>, Problem> {
        if let Some(plain) = &self.state.plain {
            let part = |v: u8| u32::from(v) * (u32::MAX / 255);
            let handle = self.queue.handle();
            let busy = Busy::default();
            let (r, g, b) = (part(r), part(g), part(b));
            let buffer = plain.create_u32_rgba_buffer(r, g, b, u32::MAX, &handle, busy.clone());
            return Ok(Rc::new(Buffer { buffer, busy }));
        }
        self.pixels((1, 1), &[b, g, r, 255])
    }

    /// A picture from pixels: blue, green, red and an unused byte each.
    pub fn pixels(&self, size: (u32, u32), bgrx: &[u8]) -> Result<Rc<Buffer>, Problem> {
        assert_eq!(u64::from(size.0) * u64::from(size.1) * 4, bgrx.len() as u64);
        let memory = self.memory(bgrx.len())?;
        memory.file().write_all(bgrx).map_err(lost)?;
        Ok(self.buffer(&memory, 0, size))
    }

    /// New memory of this many bytes, all zero.
    pub fn memory(&self, bytes: usize) -> Result<SharedMemory, Problem> {
        let size = i32::try_from(bytes).map_err(lost)?;
        let name = c"moving-wallpaper";
        let file = File::from(memfd_create(name, MemfdFlags::CLOEXEC).map_err(lost)?);
        file.set_len(bytes as u64).map_err(lost)?;
        let shm = self.state.shm.as_ref().expect("checked when connecting");
        let pool = shm.create_pool(file.as_fd(), size, &self.queue.handle(), ());
        Ok(SharedMemory { file, pool })
    }

    /// A picture of blue, green, red and an unused byte per pixel, that starts
    /// `at` bytes into the memory.
    pub fn buffer(&self, memory: &SharedMemory, at: usize, size: (u32, u32)) -> Rc<Buffer> {
        let (w, h) = (size.0 as i32, size.1 as i32);
        let busy = Busy::default();
        let (handle, kind) = (self.queue.handle(), wl_shm::Format::Xrgb8888);
        let pool = &memory.pool;
        let buffer = pool.create_buffer(at as i32, w, h, w * 4, kind, &handle, busy.clone());
        Rc::new(Buffer { buffer, busy })
    }

    /// Shows a picture on a display, black where it does not reach. False if
    /// there is no such display.
    pub fn show(&mut self, display: &str, picture: Picture) -> Result<bool, Problem> {
        let Some((number, span)) = self.ready(display, picture.span) else {
            return Ok(false);
        };
        let panel = self.state.panels.get_mut(&number).expect("just made");
        panel.ask_sight(&self.queue.handle(), number, false);
        // Goes at the end, when the new picture is up.
        let old = panel.window.take();
        panel.moved = false;
        let same_place = panel
            .shown
            .as_ref()
            .is_some_and(|old| old.size == picture.size && old.fit == picture.fit)
            && panel.span == span
            && old.is_none();
        panel.span = span;
        panel.shown = Some(picture);
        if same_place && panel.size.is_some() {
            panel.attach(panel.shown.as_ref().expect("just set"));
            // The picture waits for its parent, so the two always match.
            panel.base.commit();
        } else if let Some(black) = self.state.black.clone() {
            panel.lay_out(&black);
        }
        drop(old);
        self.flush()?;
        Ok(true)
    }

    /// Makes sure a display has a panel, and moves `span` to its own corner.
    fn ready(&mut self, display: &str, span: Option<Area>) -> Option<(u32, Option<Area>)> {
        let number = self.state.number(display)?;
        let (left, top) = self.state.outputs[&number].head.position;
        if !self.state.panels.contains_key(&number) {
            let panel = self.panel(number);
            self.state.panels.insert(number, panel);
        }
        let span = span.map(|s| Area {
            left: s.left - left,
            top: s.top - top,
            right: s.right - left,
            bottom: s.bottom - top,
        });
        Some((number, span))
    }

    /// OpenGL for this desktop, shared by all who hold it.
    pub(crate) fn gl(&mut self) -> Result<Rc<Gl>, String> {
        if let Some(gl) = self.gl.upgrade() {
            return Ok(gl);
        }
        let gl = Rc::new(Gl::new(Some(&self.connection))?);
        self.gl = Rc::downgrade(&gl);
        Ok(gl)
    }

    /// Where OpenGL draws pictures of this size for a display. `None` if there
    /// is no such display. [`Wayland::drawn`] then shows what was drawn.
    pub(crate) fn window(
        &mut self,
        display: &str,
        size: (u32, u32),
        span: Option<Area>,
    ) -> Result<Option<&Window>, String> {
        let Some((number, span)) = self.ready(display, span) else {
            return Ok(None);
        };
        let gl = self.gl()?;
        let panel = self.state.panels.get_mut(&number).expect("just made");
        if panel.window.as_ref().is_none_or(|w| w.size != size) || panel.span != span {
            // The old one first: a surface can have only one.
            panel.window = None;
            panel.window = Some(Window::new(gl, &panel.picture, size)?);
            panel.span = span;
            panel.moved = true;
            // The part of the picture before may not lie within this one, which
            // would end the connection.
            panel.port.set_source(-1.0, -1.0, -1.0, -1.0);
            panel.port.set_destination(-1, -1);
        }
        // Goes with the picture that is drawn next.
        panel.ask_sight(&self.queue.handle(), number, false);
        Ok(panel.window.as_ref())
    }

    pub(crate) fn drawn(&mut self, display: &str) -> Result<(), Problem> {
        let number = self.state.number(display);
        let panel = number.and_then(|n| self.state.panels.get_mut(&n));
        if let (Some(panel), Some(black)) = (panel, &self.state.black)
            && panel.size.is_some()
        {
            if std::mem::take(&mut panel.moved) {
                panel.shown = None;
                panel.lay_out(black);
            } else {
                panel.base.commit();
            }
        }
        self.flush()
    }

    pub fn mouse(&self) -> Mouse {
        self.state.mouse.clone()
    }

    /// Whether the wallpaper of a display takes the mouse, to know where it is.
    /// Otherwise clicks go to whatever lies behind it.
    pub fn listen(&mut self, display: &str, listens: bool) -> Result<(), Problem> {
        let able = self.state.shapes.is_some();
        let number = self.state.number(display);
        if let Some(panel) = number.and_then(|n| self.state.panels.get_mut(&n))
            && panel.listens != (listens && able)
        {
            panel.listens = listens && able;
            let compositor = self.state.compositor.as_ref();
            let region = compositor
                .expect("checked when connecting")
                .create_region(&self.queue.handle(), ());
            if panel.listens {
                region.add(0, 0, i32::MAX, i32::MAX);
            }
            panel.base.set_input_region(Some(&region));
            region.destroy();
            panel.base.commit();
        }
        self.flush()
    }

    /// Takes the wallpaper off a display, so the desktop's own background
    /// shows.
    pub fn hide(&mut self, display: &str) -> Result<(), Problem> {
        if let Some(number) = self.state.number(display) {
            self.state.panels.remove(&number);
        }
        self.flush()
    }

    /// Frees the picture and leaves black, for when nobody can see it. Unlike
    /// after [`Wayland::hide`], [`Wayland::unseen`] still says when that ends.
    pub fn rest(&mut self, display: &str) -> Result<(), Problem> {
        let number = self.state.number(display);
        if let Some(number) = number
            && let Some(panel) = self.state.panels.get_mut(&number)
            && let Some(black) = &self.state.black
        {
            panel.window = None;
            panel.moved = false;
            panel.shown = None;
            panel.ask_sight(&self.queue.handle(), number, true);
            panel.lay_out(black);
        }
        self.flush()
    }

    fn areas(&self) -> impl Iterator<Item = (u32, &Output, Area)> {
        self.state.outputs.iter().map(|(number, o)| {
            let ((left, top), (width, height)) = (o.head.position, o.head.size);
            let area = Area {
                left,
                top,
                right: left + width,
                bottom: top + height,
            };
            (*number, o, area)
        })
    }

    /// The areas of the displays on which nobody sees the wallpaper now, as
    /// far as the desktop tells. Only known while something is played there.
    pub fn unseen(&self) -> Vec<Area> {
        let unseen = |number: &u32| {
            let panel = self.state.panels.get(number);
            let since = panel.and_then(|p| p.sight.since);
            since.is_some_and(|t| t.elapsed() >= UNSEEN)
        };
        let areas = self.areas().filter(|(number, ..)| unseen(number));
        areas.map(|(.., area)| area).collect()
    }

    /// How long until [`Wayland::unseen`] may change without a message.
    pub fn unseen_wait(&self) -> Option<Duration> {
        let since = self.state.panels.values().filter_map(|p| p.sight.since);
        since
            .filter_map(|t| UNSEEN.checked_sub(t.elapsed()))
            .filter(|left| !left.is_zero())
            .min()
    }

    /// For each display, how much space its bars leave, once that is known.
    pub fn rooms(&mut self) -> Result<Vec<Space>, Problem> {
        let handle = self.queue.handle();
        let s = &mut self.state;
        let (Some(compositor), Some(layers)) = (&s.compositor, &s.layers) else {
            return Ok(Vec::new());
        };
        for (number, o) in s.outputs.iter_mut().filter(|(_, o)| o.room.is_none()) {
            let surface = compositor.create_surface(&handle, ());
            let name = "moving-wallpaper-room".into();
            let (output, kind) = (Some(&o.output), Layer::Bottom);
            let layer = layers.get_layer_surface(&surface, output, kind, name, &handle, *number);
            layer.set_anchor(Anchor::all());
            surface.commit();
            o.room = Some(Room {
                surface,
                layer,
                size: None,
            });
        }
        self.flush()?;
        let known = |o: &Output| o.room.as_ref().and_then(|r| r.size);
        let rooms = self
            .areas()
            .filter_map(|(_, o, area)| Some((area, known(o)?)));
        Ok(rooms.collect())
    }

    fn panel(&self, number: u32) -> Panel {
        const CHECKED: &str = "checked when connecting";
        let handle = self.queue.handle();
        let s = &self.state;
        let compositor = s.compositor.as_ref().expect(CHECKED);
        let ports = s.viewporter.as_ref().expect(CHECKED);
        let base = compositor.create_surface(&handle, ());
        // Above the background another program may show, which can cover a
        // newer surface on its own layer, and below all windows.
        let layer = s.layers.as_ref().expect(CHECKED).get_layer_surface(
            &base,
            Some(&s.outputs[&number].output),
            Layer::Bottom,
            "moving-wallpaper".into(),
            &handle,
            number,
        );
        layer.set_anchor(Anchor::all());
        // Under the bars too.
        layer.set_exclusive_zone(-1);
        let picture = compositor.create_surface(&handle, ());
        let subs = s.subcompositor.as_ref().expect(CHECKED);
        let sub = subs.get_subsurface(&picture, &base, &handle, ());
        // Empty regions: the mouse goes through.
        let nowhere = compositor.create_region(&handle, ());
        base.set_input_region(Some(&nowhere));
        picture.set_input_region(Some(&nowhere));
        nowhere.destroy();
        // Asks for the size; the picture follows with the answer.
        base.commit();
        Panel {
            base_port: ports.get_viewport(&base, &handle, ()),
            port: ports.get_viewport(&picture, &handle, ()),
            base,
            layer,
            picture,
            sub,
            size: None,
            asked: None,
            moved: false,
            window: None,
            listens: false,
            sight: Sight::default(),
            shown: None,
            span: None,
        }
    }
}

impl Dispatch<wl_registry::WlRegistry, ()> for State {
    fn event(
        s: &mut Self,
        registry: &wl_registry::WlRegistry,
        event: wl_registry::Event,
        _: &(),
        _: &Connection,
        q: &QueueHandle<Self>,
    ) {
        match event {
            wl_registry::Event::Global {
                name,
                interface,
                version,
            } => match interface.as_str() {
                "wl_compositor" if version >= 4 => {
                    s.compositor = Some(registry.bind(name, 4, q, ()));
                }
                "wl_subcompositor" => s.subcompositor = Some(registry.bind(name, 1, q, ())),
                "wl_shm" => s.shm = Some(registry.bind(name, 1, q, ())),
                "wp_single_pixel_buffer_manager_v1" => {
                    s.plain = Some(registry.bind(name, 1, q, ()));
                }
                "wl_seat" if s.seat.is_none() => {
                    s.seat = Some(registry.bind(name, 1, q, ()));
                }
                "wp_cursor_shape_manager_v1" => {
                    s.shapes = Some(registry.bind(name, 1, q, ()));
                }
                "wp_viewporter" => s.viewporter = Some(registry.bind(name, 1, q, ())),
                "zwlr_layer_shell_v1" => {
                    s.layers = Some(registry.bind(name, version.min(4), q, ()));
                }
                "zxdg_output_manager_v1" => {
                    let places = registry.bind(name, version.min(3), q, ());
                    // Displays may have been listed before this.
                    for (number, o) in &mut s.outputs {
                        o.place = Some(manager_place(&places, &o.output, q, *number));
                    }
                    s.places = Some(places);
                }
                "wl_output" => {
                    let output: wl_output::WlOutput = registry.bind(name, version.min(4), q, name);
                    let places = s.places.as_ref();
                    s.outputs.insert(
                        name,
                        Output {
                            place: places.map(|p| manager_place(p, &output, q, name)),
                            output,
                            head: Head::default(),
                            room: None,
                        },
                    );
                }
                _ => {}
            },
            wl_registry::Event::GlobalRemove { name } => {
                s.panels.remove(&name);
                if let Some(mut gone) = s.outputs.remove(&name) {
                    gone.room = None;
                    if let Some(place) = gone.place {
                        place.destroy();
                    }
                    if gone.output.version() >= 3 {
                        gone.output.release();
                    }
                    s.displays_changed = true;
                }
            }
            _ => {}
        }
    }
}

fn manager_place(
    places: &zxdg_output_manager_v1::ZxdgOutputManagerV1,
    output: &wl_output::WlOutput,
    q: &QueueHandle<State>,
    number: u32,
) -> zxdg_output_v1::ZxdgOutputV1 {
    places.get_xdg_output(output, q, number)
}

impl Dispatch<wl_output::WlOutput, u32> for State {
    fn event(
        s: &mut Self,
        _: &wl_output::WlOutput,
        event: wl_output::Event,
        number: &u32,
        _: &Connection,
        _: &QueueHandle<Self>,
    ) {
        let Some(o) = s.outputs.get_mut(number) else {
            return;
        };
        match event {
            wl_output::Event::Geometry {
                transform: WEnum::Value(t),
                ..
            } => {
                use wl_output::Transform as T;
                o.head.sideways = matches!(t, T::_90 | T::_270 | T::Flipped90 | T::Flipped270);
            }
            wl_output::Event::Mode {
                flags: WEnum::Value(flags),
                width,
                height,
                refresh,
            } if flags.contains(wl_output::Mode::Current) => {
                o.head.mode = (width, height);
                o.head.refresh = refresh;
            }
            wl_output::Event::Name { name } => o.head.name = name,
            wl_output::Event::Description { description } => o.head.description = description,
            wl_output::Event::Done => s.displays_changed = true,
            _ => {}
        }
    }
}

impl Dispatch<zxdg_output_v1::ZxdgOutputV1, u32> for State {
    fn event(
        s: &mut Self,
        _: &zxdg_output_v1::ZxdgOutputV1,
        event: zxdg_output_v1::Event,
        number: &u32,
        _: &Connection,
        _: &QueueHandle<Self>,
    ) {
        let Some(o) = s.outputs.get_mut(number) else {
            return;
        };
        match event {
            zxdg_output_v1::Event::LogicalPosition { x, y } => o.head.position = (x, y),
            zxdg_output_v1::Event::LogicalSize { width, height } => o.head.size = (width, height),
            // Older desktops say these only here.
            zxdg_output_v1::Event::Name { name } => o.head.name = name,
            zxdg_output_v1::Event::Description { description } => o.head.description = description,
            zxdg_output_v1::Event::Done => s.displays_changed = true,
            _ => {}
        }
    }
}

impl Dispatch<wl_seat::WlSeat, ()> for State {
    fn event(
        s: &mut Self,
        seat: &wl_seat::WlSeat,
        event: wl_seat::Event,
        _: &(),
        _: &Connection,
        q: &QueueHandle<Self>,
    ) {
        if let wl_seat::Event::Capabilities {
            capabilities: WEnum::Value(has),
        } = event
        {
            let mouse = has.contains(wl_seat::Capability::Pointer);
            if mouse && s.pointer.is_none() {
                s.pointer = Some(seat.get_pointer(q, ()));
            } else if !mouse {
                s.pointer = None;
                s.over = None;
                s.mouse.0.set(None);
            }
        }
    }
}

impl Dispatch<wl_pointer::WlPointer, ()> for State {
    fn event(
        s: &mut Self,
        pointer: &wl_pointer::WlPointer,
        event: wl_pointer::Event,
        _: &(),
        _: &Connection,
        q: &QueueHandle<Self>,
    ) {
        let (x, y) = match event {
            wl_pointer::Event::Enter {
                serial,
                surface,
                surface_x,
                surface_y,
            } => {
                let mut panels = s.panels.iter();
                s.over = panels.find(|(_, p)| p.base == surface).map(|(n, _)| *n);
                if let Some(shapes) = &s.shapes {
                    let device = shapes.get_pointer(pointer, q, ());
                    device.set_shape(serial, Shape::Default);
                    device.destroy();
                }
                (surface_x, surface_y)
            }
            wl_pointer::Event::Motion {
                surface_x,
                surface_y,
                ..
            } => (surface_x, surface_y),
            wl_pointer::Event::Leave { .. } => {
                s.over = None;
                s.mouse.0.set(None);
                return;
            }
            _ => return,
        };
        let output = s.over.and_then(|number| s.outputs.get(&number));
        let at = output.map(|o| {
            let (left, top) = o.head.position;
            (left + x.floor() as i32, top + y.floor() as i32)
        });
        s.mouse.0.set(at);
    }
}

impl Dispatch<wl_buffer::WlBuffer, Busy> for State {
    fn event(
        _: &mut Self,
        _: &wl_buffer::WlBuffer,
        event: wl_buffer::Event,
        busy: &Busy,
        _: &Connection,
        _: &QueueHandle<Self>,
    ) {
        if let wl_buffer::Event::Release = event {
            busy.store(false, Ordering::Release);
        }
    }
}

impl Dispatch<ZwlrLayerSurfaceV1, u32> for State {
    fn event(
        s: &mut Self,
        layer: &ZwlrLayerSurfaceV1,
        event: zwlr_layer_surface_v1::Event,
        number: &u32,
        _: &Connection,
        _: &QueueHandle<Self>,
    ) {
        let output = s.outputs.get_mut(number);
        if let Some(room) = output.and_then(|o| o.room.as_mut())
            && room.layer == *layer
        {
            // Stays when closed: another would be closed as well.
            if let zwlr_layer_surface_v1::Event::Configure {
                serial,
                width,
                height,
            } = event
            {
                layer.ack_configure(serial);
                room.size = Some((width as i32, height as i32));
            }
            return;
        }
        match event {
            zwlr_layer_surface_v1::Event::Configure {
                serial,
                width,
                height,
            } => {
                if let Some(panel) = s.panels.get_mut(number) {
                    panel.size = Some((width, height));
                    panel.asked = Some(serial);
                }
            }
            // The display is gone, or the desktop wants the surface gone.
            zwlr_layer_surface_v1::Event::Closed => {
                s.panels.remove(number);
            }
            _ => {}
        }
    }
}

impl Dispatch<wl_callback::WlCallback, (u32, usize)> for State {
    fn event(
        s: &mut Self,
        _: &wl_callback::WlCallback,
        event: wl_callback::Event,
        (number, which): &(u32, usize),
        _: &Connection,
        _: &QueueHandle<Self>,
    ) {
        if let wl_callback::Event::Done { .. } = event
            && let Some(panel) = s.panels.get_mut(number)
        {
            panel.sight.waits[*which] = false;
            panel.sight.since = None;
        }
    }
}

delegate_noop!(State: ignore wl_compositor::WlCompositor);
delegate_noop!(State: ignore wl_region::WlRegion);
delegate_noop!(State: ignore wl_shm::WlShm);
delegate_noop!(State: ignore wl_shm_pool::WlShmPool);
delegate_noop!(State: ignore wl_subcompositor::WlSubcompositor);
delegate_noop!(State: ignore wl_subsurface::WlSubsurface);
delegate_noop!(State: ignore wl_surface::WlSurface);
delegate_noop!(State: ignore WpCursorShapeDeviceV1);
delegate_noop!(State: ignore WpCursorShapeManagerV1);
delegate_noop!(State: ignore WpSinglePixelBufferManagerV1);
delegate_noop!(State: ignore wp_viewport::WpViewport);
delegate_noop!(State: ignore wp_viewporter::WpViewporter);
delegate_noop!(State: ignore zxdg_output_manager_v1::ZxdgOutputManagerV1);
delegate_noop!(State: ignore ZwlrLayerShellV1);
